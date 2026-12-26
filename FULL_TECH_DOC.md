# PROTOFON — полная техническая документация (v2.0 + частично v3/v4)

## 1. Назначение
PROTOFON — локальный десктоп-транскрибатор встреч с постобработкой и протоколированием через LLM.
Интерфейс и документация — на русском языке. Платформа: Windows 10/11 x86_64. Поставка: `setup.exe`.

## 2. Нефункциональные инварианты
### 2.1. Zero-Leak Root
* `APP_ROOT` вычисляется от `current_exe()` (`AppRoot::from_exe`).
* На старте выполняется проба записи `<APP_ROOT>\.write_check`; при отказе — блокирующая ошибка (`MessageBoxW` + stderr) и `exit(2)`, без тихого fallback в `C:\Users`.
* Структура каталогов: `config.toml`, `glossary.txt`, `prompts/`, `cache/`, `tmp/`, `logs/`, `exports/`. Каталог моделей по умолчанию — `<APP_ROOT>\models` (настраивается).
### 2.2. Environment Sanitizer
`sanitizer::sanitize(root)` до инициализации рантаймов перенаправляет `TMP`, `TEMP`, `TMPDIR`, `XDG_CACHE_HOME`, `WEBVIEW2_USER_DATA_FOLDER`, `LLAMA_CACHE`, `HF_HOME`, `ORT_CACHE_DIR`, `CUDA_CACHE_PATH` в `<APP_ROOT>\tmp` и `<APP_ROOT>\cache`.
### 2.3. Бесконечные сессии
Аудио хранится только в `RingBuffer` ёмкостью `ring_ms` (по умолчанию 60 000 мс). При переполнении старые семплы вытесняются (`VecDeque::pop_front`). Полная аудиодорожка не накапливается.
### 2.4. Последовательный жизненный цикл моделей
* STT создаётся при `Session::new`, но реально используется только в фазе `Recording`.
* `postprocess::run` переводит фазу в `PostProcessing`, вызывает `unload_stt` (обнуляет `Option<Box<dyn SttEngine>>`), затем создаёт LLM-движок; после ответа LLM освобождается.
* `start_recording` вызывает `unload_llm` и при необходимости пересоздаёт STT.
* Фазы: `Idle`, `Recording`, `Paused`, `PostProcessing` (enum `engine::Phase`).
### 2.5. Режимы инференса
`GPU` (`llm_gpu_layers = 999`), `CPU` (`0`), `Hybrid` (частичное число слоёв). Значение передаётся в llama.cpp как `-ngl`.

## 3. Архитектура (Rust, single binary `protofon.exe`)
| Модуль | Назначение |
|---|---|
| `app_root` | Root Resolver, создание структуры каталогов |
| `sanitizer` | Environment Sanitizer |
| `logging` | Ротация `logs/protofon.log` (2 МБ) |
| `config` | `Config` (serde) ↔ `config.toml`; значения по умолчанию от `current_exe()` |
| `glossary` | Словарь, импорт/экспорт, детерминированная пост-замена |
| `prompts` | Шаблоны `.md`, переменные `{{transcript}}`, `{{glossary}}`, `{{date}}` |
| `export` | Экспорт `.md` / `.txt` с метаданными |
| `audio` | WASAPI capture (raw-dylib COM-виртуальные таблицы), `RingBuffer`, `AudioSink`, `Resampler` |
| `stt` | `trait SttEngine`; `SherpaEngine` (GigaAM v4 / Whisper / Parakeet / Vosk через `sherpa-onnx-offline.exe`), `CloudSttEngine` (curl HTTP) |
| `llm` | `trait LlmEngine`; `LlamaCppEngine` (`llama-cli.exe`), `OpenAiCompatEngine` (curl) |
| `engine` | `Session`, Phase Manager, Context & Commit Engine, VAD, worker-цикл чанков |
| `postprocess` | Переход в PostProcessing, сборка запроса по шаблону, выгрузка STT |
| `models` | Каталог моделей, скачивание (curl `--continue-at -`), SHA-256, BYO-сканирование |
| `ipc` | JSON-команды от UI (`boot`, `state`, `start/stop/pause/resume`, `save_config`, `glossary_*`, `prompts_*`, `postprocess`, `export`, `models_*`, `devices`) |
| `webui` | Локальный HTTP-сервер UI (127.0.0.1, случайный порт), поиск Edge/Chrome |
| `main` | Порядок запуска: AppRoot → sanitizer → config → webui → окно `--app` |

### 3.1. Запуск
1. `AppRoot::from_exe()` + проверка записи.
2. `ensure_layout()`.
3. `sanitizer::sanitize()`.
4. Загрузка `config.toml`, `glossary.txt`; создание `Session`.
5. `webui::start` — HTTP-сервер; печать `PROTOFON_UI=http://127.0.0.1:<port>/`.
6. Запуск браузера: `msedge.exe --app=<url> --user-data-dir=<APP_ROOT>\cache\webview ...`.
7. Ожидание сигнала завершения от UI (`pagehide` → `navigator.sendBeacon('/api', {cmd:'window_closed'})`).

### 3.2. Захват аудио
* `audio::start(source)` запускает потоки: `mic` (eCapture), `loopback` (eRender + `AUDCLNT_STREAMFLAGS_LOOPBACK`), `both`.
* Формат запрашивается 16 кГц mono PCM16 с `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`; WASAPI сам делает ресемплинг.
* `RingBuffer::push_slice` — скользящее окно; счётчик `sink.frames`.
* `is_speech` — RMS-детектор по порогу `vad_threshold`.
* `Resampler` (линейный) и `resample_to_16k` — вспомогательные для офлайн-пути.

### 3.3. Context & Commit Engine
`CommitState { tail, chunk_index, last_flush_ms, pending_audio, overlap }`.
* `draft` — гипотеза текущего чанка (`draft_text`), `committed` — список `Segment` со статусом `final`.
* `take_tail(text, tail_chars)` ограничивает хвост по границе слова и передаётся в `SttRequest.tail`.
* Worker (`worker_loop`) читает кольцо раз в 200 мс, накапливает `chunk_ms`, при наличии речи вызывает `process_chunk`, который пишет `tmp/chunk.wav` и запускает STT.

### 3.4. STT
`trait SttEngine { name, supports_hotwords, supports_dual_head, transcribe, unload }`.
* `SherpaEngine`: `--tokens`, `--encoder/--decoder/--joiner` (трансдьюсер) или `--model` (CTC/Whisper), `--language=ru`, `--num-threads`, `--provider=cpu`.
* `CloudSttEngine`: `curl -F file=@wav -F model=... <url>`, ожидает JSON `{"text": ...}`.
* Dual-head: `supports_dual_head() == true` для GigaAM (raw/refined).
* `parse_sherpa_text` извлекает последнюю содержательную строку stdout.

### 3.5. LLM
`trait LlmEngine { name, generate, unload }`.
* `LlamaCppEngine`: `llama-cli -m <gguf> -ngl <N> -t <threads> -n <max_tokens> --temp 0.2 --no-display-prompt -e --simple-io -p <prompt>`.
* `OpenAiCompatEngine`: `POST {base_url}/chat/completions` через `curl --data-binary @tmpfile`, парсинг `choices[0].message.content`.
* `clean_llama_output` отрезает служебные строки (`llama_*`, `ggml_*`).

### 3.6. Модели
* `models::catalog()` — карточки: GigaAM v4 (MIT, внешняя зависимость), Whisper small/medium, Parakeet, Vosk small-ru, LFM3-1.7B (Q8_0, Q4_0), Qwen2.5-1.5B.
* `download_file` — `curl -L --retry 3 -o <dest>.part --continue-at -`, затем rename.
* `sha256_file` — потоковый SHA-256 (crate `sha2`).
* `scan_models_dir` — BYO-режим: произвольная папка/файл.

### 3.7. UI (WebView, дизайн-система CONSUMO + «Эпоха»)
* Файл `src/ui/index.html` встроен в бинарник (`include_str!`).
* Токены: `--bg-canvas #1d2021`, `--bg-crust #17191a`, `--bg-panel #282828`, `--bg-surface #32302f`, `--bg-elevated #3c3836`, `--border-subtle #3c3836`, `--border-strong #504945`, `--text-primary #ebdbb2`, `--accent-amber #fe8019`, `--accent-gold #fabd2f`, `--accent-danger #fb4934`, моно-шрифт `Cascadia Code`.
* Экраны: Транскрибация (лента сегментов, RAW/REFINED, управление, источник аудио, чанк/перекрытие), Постобработка LLM, Словарь, Промпты, Модели, Настройки.
* Связь с ядром: `fetch('/api', {method:'POST', body:{cmd, args}})`.
* Опрос состояния: 500 мс (`state`).

### 3.8. Инсталлятор
* `setup.exe` (bin `setup`): argv[1] — каталог установки; `--silent` — без вопросов.
* Копирует каталог `payload/` в выбранный каталог, создаёт `cache`, `tmp`, `logs`, `exports`, `models`, `prompts` с шаблонами по умолчанию.

## 4. Конфигурация (`config.toml`)
| Поле | По умолчанию | Описание |
|---|---|---|
| `models_dir` | `<APP_ROOT>\models` | Папка моделей |
| `exports_dir` | `<APP_ROOT>\exports` | Папка экспорта |
| `inference_mode` | `cpu` | `gpu` / `cpu` / `hybrid` |
| `audio_source` | `mic` | `mic` / `loopback` / `both` |
| `input_device` | пусто | ID устройства (пусто — по умолчанию) |
| `stt_engine` | `gigaam` | `gigaam` / `whisper` / `parakeet` / `vosk` / `cloud` |
| `stt_model_path` | пусто | BYO-путь |
| `whisper_model` | `medium` | `small` / `medium` / `large` |
| `cloud_stt_url/key/model` | пусто | HTTP-адаптер |
| `llm_engine` | `local` | `local` / `cloud` |
| `llm_model_path` | пусто | GGUF-файл |
| `llm_cloud_url/key/model` | пусто | OpenAI-compatible |
| `llm_gpu_layers` | `0` | `-ngl` |
| `engines_dir` | `<APP_ROOT>\engines` | Каталог `sherpa-onnx-offline.exe` и `llama-cli.exe` |
| `chunk_ms` | `8000` | Длина чанка |
| `overlap_ms` | `800` | Перекрытие |
| `vad_threshold` | `0.012` | Порог RMS |
| `tail_chars` | `400` | Размер текстового хвоста |
| `ring_ms` | `60000` | Ёмкость кольцевого буфера |
| `hotwords_enabled` | `true` | Нативные hotwords |

## 5. API (JSON, `POST /api`)
Формат запроса: `{"cmd":"<команда>","args":{...}}`; ответ — JSON с полем `ok`.
Команды: `ping`, `boot`, `state`, `dirs`, `devices`, `start`, `pause`, `resume`, `stop`, `clear`, `save_config`, `glossary_list/add/remove/import/export`, `prompts_list/prompt_save/prompt_delete`, `postprocess`, `export`, `models_catalog`, `model_download`, `set_model_dir`, `set_stt_model`, `set_llm_model`, `window_closed`.

### 5.1. Примеры
```json
{"cmd":"state","args":{}}
→ {"phase":"recording","segments":[...],"buffer_ms":4028,"ram_mb":..,"vram_mb":..}
```

## 6. Сборка
Особенность стенда: используется `rust-lld` + `crt_compat.lib` + `ucrtbase.lib` + `cpp_shim.obj`, без MSVC CRT.
```powershell
$env:CARGO_HOME='D:\AI\Rust\.cargo'; $env:RUSTUP_HOME='D:\AI\Rust\.rustup'
$env:Path='D:\AI\Rust\.cargo\bin;'+$env:Path
cd D:\AI\PROTOFON
cargo build --release
```
Конфигурация линкера — в `.cargo/config.toml`; shims — в `tools/rust-shim/`.

## 7. Тестирование (UAT)
* Запуск: `protofon.exe` → окно `PROTOFON` в Edge `--app`, сервер `127.0.0.1:<port>`.
* Режим `--server-only` — только API (для автотестов).
* API-проверки: `ping`, `boot`, `state`, `glossary_add/list`, `models_catalog`, `export`, `start/stop` (запись с микрофона: `buffer_ms` растёт, `rms` > 0).
* Скриншоты экранов: `docs/uat/*.png`.

## 8. Ограничения и известные особенности
* Для STT требуется положить модель в папку моделей или указать BYO-путь; без модели возвращается понятная ошибка.
* `--headless`/`--server-only` — служебные режимы.
* Внешние зависимости (GigaAM v4 — MIT; Whisper, sherpa-onnx, llama.cpp) не входят в инсталлятор.

## 9. Лицензии
PROTOFON — MIT. Внешние модели и движки перечислены в `THIRD_PARTY_NOTICES.md`.

## 10. v2.0 — фонетический глоссарий (Phonetic Glossary Normalizer)

### 10.1. Модель данных и хранение
* Канонический файл — `<APP_ROOT>/glossary.json` (версия 2): `terms[]` с `id`, `canonical`, `aliases[]`, `enabled`, `threshold?`; `settings` с глобальным порогом, `normalize_numbers`, `ignore_spaces`, `highlight_replacements`, `use_espeak`, `espeak_path`.
* `glossary.txt` (старый формат «термин|алиас») читается при первом запуске и автоматически мигрирует в `glossary.json`; `.txt/.csv/.json` поддерживаются для импорта/экспорта.
* Алиасы — это альтернативные написания/произношения; `id` стабилен и используется для подсветки/отката.

### 10.2. Пайплайн нормализации
1. Токенизация с char-offset картой; пунктуация на границах отбрасывается, карта смещений сохраняется для точной замены исходного фрагмента.
2. Склейка n-грамм 1..5 токенов в безпробельный ключ; `ignore_spaces` управляет режимом.
3. Bidirectional digit/word: `два четыре`/`двадцать четыре` → `24`; `один`/`один эс` → `1`/`1с`; встроенные цифры гибридов раскрываются как буква и как слово (`b3x` → `б3кс`/`бтрикс`).
4. RU/EN-транслитерация (`ph→ф`, `x→кс`, `sh→ш`, `ch→ч`, `bitrix→битрикс`) и фонетическое схлопывание: оглушение/озвончение, редукция гласных, удаление `ь/ъ`, повторных согласных.
5. Fuzzy-сравнение с эталонами/алиасами: взвешенный Левенштейн + Jaro-Winkler (0.7/0.3), порог глобальный/индивидуальный; короткие эталоны строже, длинные — мягче.
6. Защиты от ложных срабатываний: запрет пересечения сильной пунктуации, запрет n-грамм с предлогом/союзом на границе, ограничение разницы длин ключей, индекс по первому фонетическому символу.
7. Жадный выбор самой длинной подходящей n-граммы; замена сохраняет окружающий текст и возвращает список `replacements {start,end,from,to,term_id,score}`.

### 10.3. Raw / Refined
* `Segment.raw` — чистый вывод STT, без изменений; используется для аудита, поиска и повторного применения.
* `Segment.refined` — результат `normalize_text(raw)`; `replacements` — массив замен в char-offsets.
* Клик по подсвеченной замене в Refined вызывает `glossary_rollback` и пересобирает Refined из Raw без этой замены; `render_with_replacements` идемпотентен.
* `glossary_reapply` пересчитывает Refined для всех реплик и активного архива; LLM-текст вынесен в отдельное представление `LLM-текст`.

### 10.4. Производительность
* Токенные фонетические варианты кэшируются на чанк; сравнение идёт по бакетам первого символа; Jaro-Winkler вызывается только после порога Левенштейна.
* Замер релизной сборки: **~1.14 мс** на 100-словном чанке (50 терминов, 500 итераций), что укладывается в требование < 1–2 мс; тест `phonetic_perf_under_2ms`.

### 10.5. API (дополнение к разделу 5)
* `glossary_list` → `{ok,terms,settings}`.
* `glossary_add {canonical,aliases,threshold?,enabled?}`; `glossary_update {id,canonical?,aliases?,threshold?,enabled?}`; `glossary_remove {id|term}`; `glossary_settings {threshold,normalize_numbers,ignore_spaces,highlight_replacements,use_espeak,espeak_path}`.
* `glossary_test {text}` → `{ok,text,replacements}` (песочница).
* `glossary_reapply` → `{ok,segments,archive_updated}`; `glossary_rollback {segment_id,start,end}` → `{ok,segment}`.
* `glossary_import {path}`, `glossary_export {path,format:json|csv|txt}`.
* `boot` отдаёт `glossary` (объекты) и `glossary_settings`.

### 10.6. UI
* Раздел «Глоссарий / Термины»: добавление (эталон + алиасы + порог), таблица с редактированием/удалением, импорт/экспорт, настройки нормализатора, песочница со score, кнопка «Переприменить».
* Лента: переключатели **Исходный текст / Очищенный текст / LLM-текст / Протокол**; Refined подсвечивает замены, клик откатывает.
* Кнопка «↻ Глоссарий» в шапке записи переприменяет словарь к уже записанным репликам.

### 10.7. Тесты и UAT v2
* `cargo test`: 23 passed, 3 ignored (реальные STT/запись) на момент среза.
* Released perf: 1.14 ms/100-word chunk.
* API smoke: `docs/uat/v2v3v4/v2/api_smoke.json`; UI screenshots: `ui_glossary_084.png`, `ui_refined_highlight.png`, `ui_refined_rollback.png`.
* Живой тест: микрофон + русский TTS, 3 реплики, Refined отличается от Raw, замена `один эс → 1С` и откат подтверждены. Loopback на тестовом стенде дал нулевой поток (нужен выбор/default render endpoint); это ограничение стенда, не логики глоссария; микрофонный путь проверен.
* Опциональный espeak-ng: настройки и чекбокс присутствуют; G2P-бэкенд подключается только при наличии `espeak-ng` и явном включении; по умолчанию используется собственный графемный кодер.

## 11. v3.0 (частично) — имена слотов спикеров

* Реестр `<APP_ROOT>/speakers.json`: слоты `SPEAKER_01…` с необязательными именами; по умолчанию 8 слотов, кнопка «＋ слот» расширяет список.
* Сайдкар архива `<archive>.speakers.json`: имена конкретной транскрибации; при переименовании/удалении архива сайдкар перемещается/удаляется вместе с ним.
* API: `speakers_list {archive?}`, `speakers_rename {id,name,archive?}`, `speakers_add_slot {archive?}`.
* UI: панель «Спикеры» в шапке страницы транскрибации (до/во время записи) и в шапке детальной страницы архива; пустое имя отображается как «Спикер N».
* `Segment.speaker_id` — стабильный id; `Segment.speaker` — отображаемое имя. При переименовании все сегменты с этим `speaker_id` обновляются; `full_transcript`/экспорт/LLM получают имена.
* Архивный рендер: при переименовании строка `[HH:MM:SS] СтароеИмя: …` заменяется на новое имя в raw/refined/protocol.
* Ограничение среза: акустическая диаризация (`SourceSplit`/`AcousticHeuristic`/`OnnxEmbedding`), слияние спикеров, фильтр по спикеру, статистика речи и `voices.bin` ещё не реализованы; сейчас все live-сегменты получают `SPEAKER_01`, а имена слотов задаются вручную. Это следующий этап v3.

## 12. v4.0 (частично) — файлы / очередь

* Новый раздел UI «Файлы / Очередь»: выбор файла, добавление в FIFO-очередь, старт, отмена, очистка готовых, прогресс, кнопка «Открыть» для готового архива.
* `src/batch.rs`: `BatchState`/`BatchJob`; фоновая обработка в отдельном потоке; декодирование внешним `ffmpeg` в `<APP_ROOT>/tmp/batch_<id>/audio.wav` (16 kHz mono PCM).
* Пайплайн: файл → ffmpeg → нарезка `chunk_ms` → `trait SttEngine` → `Session::normalize_text` (v2) → Raw-архив + `*.refined.txt` + `*.srt` + `*.speakers.json`.
* Модель STT создаётся через `stt::create`; при ошибке/отсутствии модели задача получает понятную ошибку. Для видео берётся первая аудиодорожка средствами ffmpeg.
* API: `batch_add {path}`, `batch_list`, `batch_start`, `batch_cancel`, `batch_clear`.
* `.srt`: `HH:MM:SS,mmm --> HH:MM:SS,mmm`, текст с меткой спикера; экспорт live-транскрипта — кнопка `↓ .srt`.
* Ограничения: полный файл декодируется на диск (не потоковое демультиплексирование), очередь не сохраняется между перезапусками, нет drag&drop, выбора аудиодорожки, процесса RDP/ProcessLoopback и встроенной диаризации; `batch_cancel` останавливает после текущего чанка. Это следующий этап v4.


