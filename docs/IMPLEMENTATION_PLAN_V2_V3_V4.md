# PROTOFON 2.0 → 3.0 → 4.0: мастер-план реализации и самостоятельного UAT

> **Для исполнителей:** выполнять задачи по порядку, не перескакивая через этапы. Каждая задача заканчивается тестом, проверкой и коммитом. UAT в конце выполняет агент самостоятельно, пользователь только принимает отчёт.

**Цель:** реализовать все требования ТЗ v2.0, v3.0 и v4.0 в одном приложении PROTOFON и самостоятельно провести финальный UAT на тестовом файле `tmp/test16k.wav` и скачанном из интернета многоголосом русском файле.

**Архитектура:** сохранить существующее ядро v1 (Rust, zero-leak `APP_ROOT`, WASAPI, кольцевой буфер, последовательный жизненный цикл STT → LLM) и надстроить три слоя: (1) фонетический нормализатор глоссария с `Raw`/`Refined`; (2) трёхуровневый `SpeakerEngine` с VAD-сегментацией и внешней ONNX-моделью; (3) единый `AudioCapture` с профилями `LocalCall`/`RdpCall` и пакетный `MediaBatchEngine`. Все новые тяжёлые зависимости — внешние: sherpa-onnx C API, ONNX Runtime, ffmpeg; модели скачиваются в `D:\AI\Локальные модели`, а не вшиваются в `setup.exe`.

**Технологический стек:** Rust 2021 + `windows-sys`/raw-dylib FFI, WASAPI, sherpa-onnx C API 2.0.4, ONNX Runtime 1.32 (из комплекта sherpa), llama.cpp/llama-server, ffmpeg LGPL 9.1 (внешний бинарник), встроенный HTTP/JSON API + Edge `--app` UI.

**ТЗ и правила:**
- `docs--PROTOFON/Техническое задание — v 2.0 PROD.md`
- `docs--PROTOFON/Техническое задание - v. 3.0 - PROD - Распознание спикеров.md`
- `docs--PROTOFON/Техническое задание - v. 4.0 - Запись звукового потока с RDP + транскрибация предзагруженного аудио-видео.md`
- `docs--PROTOFON/Правила работы на проекте.md`

---

## 0. Жёсткие ограничения (Global Constraints)

Эти требования действуют для каждой задачи ниже.

1. **Zero-Leak Root.** Ни одного байта на диске `C:`. Конфиги, кэши, логи, временные файлы, WebView-профиль, декодированный PCM, профили спикеров и очередь пакетной обработки — только внутри `<APP_ROOT>` (сейчас `D:\AI\PROTOFON`; на другом ПК — путь из `setup.exe`). Единственное исключение — настраиваемая папка моделей `D:\AI\Локальные модели`.
2. **Файлы проекта — только в папке проекта.** Тестовые аудио/видео, скрипты, отчёты, скриншоты — в `D:\AI\PROTOFON\assets\uat` и `D:\AI\PROTOFON\docs\uat`. Модели — только в `D:\AI\Локальные модели`.
3. **Техническая документация — строго в одном файле `FULL_TECH_DOC.md`.** После каждого этапа обновлять его, а не создавать отдельные технические описания. Продающий `README.md` — на русском, позиционирование «транскрибатор и протоколёр встреч на русском».
4. **Лицензии и внешние зависимости.** Веса моделей не входят в `setup.exe`. Все внешние компоненты (GigaAM v4 — MIT, Whisper — MIT, Parakeet — CC-BY-4.0, Vosk — Apache-2.0, sherpa-onnx — Apache-2.0, llama.cpp — MIT, WeSpeaker — Apache-2.0, ffmpeg — LGPL) перечислять в `THIRD_PARTY_NOTICES.md`; для UAT-датасета `mexus/ru-book-mix-10h` указать CC-BY-4.0 и ссылку.
5. **Локальный git + GitHub.** Коммиты после каждой задачи, теги после этапов, финальный релиз и исходники — в `https://github.com/suprasystems-ru/protofon`.
6. **Явный поток моделей.** В шапке: «Загрузить STT» / «Сбросить STT», «Загрузить LLM» / «Сбросить LLM». Запись без STT и LLM-действия без LLM — понятное уведомление, без скрытой автозагрузки. Один экземпляр приложения; перед запуском новой сборки закрывать старые `protofon.exe` и `msedge.exe` с профилем `PROTOFON\cache\webview`. После release-сборки обновлять ярлык `C:\Users\balin\Desktop\PROTOFON.lnk` и проверять `TargetPath`/`WorkingDirectory`.
7. **Последовательный жизненный цикл.** STT и LLM не работают одновременно. При переходе в `PostProcessing` выгружать STT; при возврате к записи — останавливать/усыплять LLM. Для v3 перед LLM выгружать и модели диаризации.
8. **Бесконечные сессии и файлы.** Аудио — только кольцевой буфер; текст — скользящее окно; эмбеддинги спикеров — ограниченный пул с выгрузкой неактивных на диск внутри `APP_ROOT`. Полная аудиодорожка и все эмбеддинги в RAM не накапливаются.
9. **Производительность нормализатора.** Обработка зафиксированного чанка — **менее 1–2 мс на CPU**, без блокировки захвата и без вызова LLM.
10. **Режимы инференса.** `GPU`, `CPU`, `Hybrid`; для ONNX-эмбеддингов по умолчанию CPU, GPU — только если провайдер доступен, иначе понятное сообщение и откат на CPU.
11. **Сборка стенда.** `rust-lld`, `D:\AI\Rust\libs`, `tools\rust-shim\cpp_shim.obj`, `ucrtbase.lib`, без MSVC. Новые зависимости — только те, что собираются в этом окружении; для ONNX/COM использовать raw-dylib/`LoadLibraryW`/`GetProcAddress`, а не нативные crates с C++-сборкой.
12. **Версии.** Промежуточные теги `v2.0.0`, `v3.0.0`, финальный `v4.0.0`. `Cargo.toml` версия — 4.0.0 к финалу.

---

## 1. Текущее состояние и разрывы

| Область | Сейчас (v1) | Нужно по ТЗ | Разрыв |
|---|---|---|---|
| Захват аудио | `mic` / `loopback` / `both`, оба потока сводятся в один `AudioSink`; WASAPI loopback всего устройства | v3 `SourceSplit`; v4 `ProcessLoopback`, `StereoSplit`, `VirtualCableRouting`, диагностика RDP, анти-эхо | нет раздельных потоков, нет фильтра по процессу, нет профилей |
| STT | `SherpaEngine` через websocket-сервер, модели GigaAM/Whisper/Parakeet/Vosk | без изменений + пакетный режим | нет файлового входа |
| Текст | `Segment.raw` уже содержит результат `apply_glossary`; `refined` пустой | v2: `Raw` — чистый STT, `Refined` — фонетический нормализатор, замены и откат | семантика Raw нарушена, нет offsets/замен |
| Глоссарий | `glossary.txt`, простая замена по Левенштейну | v2: `glossary.json`, алиасы, пороги, числа, транслитерация, песочница, импорт/экспорт | нет 80% функциональности v2 |
| Спикеры | `Segment.speaker` жёстко `"Спикер 1"` | v3: `SourceSplit`, `AcousticHeuristic`, `OnnxEmbedding`, реестр, rename/merge/filter, `OfflineRefinement`, `voices.bin`; **ручные имена слотов спикеров в шапке транскрибации и в архиве** | модуля нет |
| Пакетная обработка | нет | v4: форматы, очередь, VAD/таймкоды, экспорт `.md/.txt/.srt`, LLM-протокол | модуля нет |
| Экспорт | `.md/.txt` | v4: `.srt`, метки спикеров, тайминги, статистика речи | нет `.srt` и статистики |
| UI | 6 экранов: Транскрибация, Архивы, Словарь, Промпты, Модели/Настройки | v2 таблица терминов/песочница; v3 «Спикеры»; v4 «Файлы / Очередь», пресеты `LocalCall`/`RdpCall` | нет трёх разделов и настроек |
| Модели | каталог STT/LLM, SHA-256, докачка | + WeSpeaker/ECAPA ONNX, ffmpeg, sherpa C API | нет карточек и загрузки |

**Вывод:** v1 — крепкая база, но v2 требует изменить контракт `Raw/Refined` (это ломает текущий `apply_glossary` в `engine::process_chunk`), v3 — разделить аудиопотоки и добавить сегментацию, v4 — добавить два независимых контура (RDP-захват и пакетные файлы). Поэтому порядок строго v2 → v3 → v4, а не «сначала UI».

---

## 2. Архитектурные решения

### 2.1. Модель текста и замен

- `Segment.raw` — **всегда** нетронутый вывод STT. Никакой глоссарий в него не пишется.
- `Segment.refined` — результат `phonetic_matcher` над `raw`; может быть пустым, если замен нет (тогда UI показывает raw).
- `Segment.replacements: Vec<Replacement>` — список замен с `start`, `end`, `from`, `to`, `term_id`, `score`. Нужен для подсветки и отката конкретной замены.
- `Segment.speaker_id`, `speaker_name`, `source` (`mic`/`loopback`/`mixed`/`file`) — для v3/v4.
- `full_transcript(view)` собирает либо raw, либо refined; экспорт и LLM используют выбранное представление.
- Текст в STT-tail и hotwords — **только raw/термины**, без refined, чтобы не зацикливать замены.

### 2.2. Глоссарий v2: `glossary.json`

```json
{
  "version": 2,
  "terms": [
    {
      "id": "bitrix24",
      "canonical": "Битрикс24",
      "aliases": ["би трикс", "b3x", "битрикс двадцать четыре"],
      "enabled": true,
      "threshold": null
    }
  ],
  "settings": {
    "threshold": 0.82,
    "normalize_numbers": true,
    "ignore_spaces": true,
    "highlight_replacements": true,
    "use_espeak": false,
    "espeak_path": ""
  }
}
```

- `glossary.txt` остаётся форматом импорта/экспорта и мигрирует в `glossary.json` при первом старте. В `APP_ROOT` канонический файл — `glossary.json`; `glossary.txt` можно оставить как совместимый экспорт.
- `CompiledGlossary` кэширует фонетические ключи терминов/алиасов; пересобирается при изменении глоссария. Espeak-ng (если включён) используется **только при компиляции терминов**, не на каждый чанк.

### 2.3. Аудио: шина источников и VAD-сегменты

- `CaptureBus { mic: Arc<AudioSink>, loopback: Arc<AudioSink>, mixed: Arc<AudioSink> }`. Каждый поток пишет в свой sink; `mixed` — сумма для режимов, которым нужен один поток. `AudioSink` уже потокобезопасен.
- `SourceSplit` транскрибирует каждый источник отдельно; подпись берётся из источника (`Я (Mic)` / `Собеседники (Loopback)`), без ML.
- `SpeechSegmenter` режет аудио по VAD: минимум речи 300 мс, минимум тишины 350 мс, pre-roll 200 мс, максимум сегмента 15 с; `chunk_ms` становится верхней границей, `overlap_ms` — pre-roll. Это единый источник сегментов и для STT, и для эмбеддингов.
- Сегменты получают `SpeechSegment { start_ms, end_ms, samples, source }`; STT возвращает текст, спикер — метку. Для длинной тишины/шума сегмент не создаётся.
- Длинные сессии: сегменты хранятся только в сессионном индексе; аудио после обработки освобождается.

### 2.4. Спикеры: три движка и внешняя модель

```rust
pub enum SpeakerMode { SourceSplit, AcousticHeuristic, OnnxEmbedding }

pub trait SpeakerEngine: Send {
    fn name(&self) -> &str;
    fn mode(&self) -> SpeakerMode;
    fn embed(&mut self, segment: &SpeechSegment) -> Result<Option<Vec<f32>>, String>;
    fn assign(&mut self, segment: &SpeechSegment, embedding: Option<&[f32]>) -> Result<SpeakerLabel, String>;
    fn refine(&mut self, segments: &mut [Segment]) -> Result<(), String>;
    fn unload(&mut self);
}
```

- `SourceSplit` — без ML, по источнику.
- `AcousticHeuristic` — MFCC(13) + F0 (автокорреляция 60–400 Гц) + спектральный центроид, онлайн-центроиды спикеров, экспериментальный режим.
- `OnnxEmbedding` — sherpa-onnx C API: `SherpaOnnxCreateSpeakerEmbeddingExtractor` → `...CreateStream` → `SherpaOnnxOnlineStreamAcceptWaveform` → `...IsReady` → `...ComputeEmbedding`; 1 эмбеддинг на VAD-сегмент.
- Модель по умолчанию: `wespeaker_en_voxceleb_CAM++_LM.onnx`, 29 281 678 байт, SHA-256 `0be5daa2973ccf935ff75016ac908e78a2b8bba6b0d92a4d51474a6f4e767704`, Apache-2.0. Скачивается в `D:\AI\Локальные модели\speakers\`, не входит в `setup.exe`; BYO-путь поддержать.
- Трекер: косинусное сходство; `merge_threshold` (старт 0.72) и `new_speaker_threshold` (старт 0.55) калибруются на фикстурах; EMA-обновление центроида; новый `SPEAKER_XX` только если сегмент ≥ `min_segment_ms` (старт 1200 мс), речь не шум; `max_speakers` (старт 8); защита от кашля/смеха по длительности/энергии/речевой активности.
- `OfflineRefinement` пересчитывает кластеризацию по сохранённым эмбеддингам (агломеративная, косинус), без повторного STT.
- Реестр `<APP_ROOT>\speakers\speakers.json` + опционально `voices.bin` (magic + version + центроиды). Имена/роли/цвета/статистика речи; `remember_voices` — чекбокс.
- GPU: `provider="cpu"` по умолчанию; если GPU-провайдер ONNX Runtime недоступен, UI показывает «GPU недоступен, используется CPU», без падения.
- **Имена слотов спикеров (ручное назначение).** Стабильный слот — `SPEAKER_01`, `SPEAKER_02`, …; пользователь задаёт имя слота в шапке страницы транскрибации (до/во время записи) и в шапке детальной страницы архива. Слоты предзаполнены (1..8) и расширяются кнопкой «+ слот». Имя — это алиас поверх стабильного id; оно применяется ко всем сегментам с этим `speaker_id`, к экспорту, SRT и LLM-промпту. Приоритет отображения: **ручное имя слота > имя из `voices.bin` > `Спикер N`**. Имена слотов хранятся в `speakers.json` (глобально) и в сайдкаре архива `<archive>.speakers.json` (для конкретной транскрибации), поэтому переименование в архиве не ломает другие записи; после перезапуска имена восстанавливаются. Переименование в шапке работает и до появления сегментов: когда движок впервые назначает `SPEAKER_01`, сегмент сразу получает заданное имя.

### 2.5. Пакетная обработка: ffmpeg как внешний декодер

- Добавить `engines/ffmpeg` (LGPL shared build, версия 9.1): `ffmpeg.exe`, `ffprobe.exe`, DLL-зависимости, лицензии. Не писать на `C:`.
- `ffprobe -show_streams -of json` — выбор аудиодорожки; `ffmpeg -i <file> -map 0:<track> -f s16le -ac 1 -ar 16000 pipe:1` — потоковый PCM в `16 kHz mono` без полной расшифровки в память.
- Промежуточные файлы — только `<APP_ROOT>\tmp\batch_<job_id>\`; автоочистка после успеха/отмены/ошибки; при старте подчищать `batch_*` старше 24 часов.
- Очередь FIFO в памяти: `Queued → Running → Done | Error | Canceled`, с `Paused`. Отдельный worker-поток; UI опрашивает состояние.
- Модели последовательно: STT (и диаризация) → выгрузка → LLM; для очереди это означает «задача за задачей», без одновременного STT и LLM.

### 2.6. RDP: process loopback и диагностика

- Локальный профиль: `Mic + Loopback` раздельно, опционально `StereoSplit`.
- RDP-профиль: `ActivateAudioInterfaceAsync` + `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { target_process_id, ProcessLoopbackMode::IncludeProcessTree }` для `mstsc.exe`/`msrdc.exe`; отдельный поток микрофона.
- `StereoSplitRdp` — разводка mic/RDP по каналам; `VirtualCableRouting` — выбор виртуального кабеля как устройства; `SingleMix` — только совместимость.
- Диагностика: процесс RDP найден, но RMS процесса < порога 3 с → предупреждение «аудиоперенаправление отключено или звук уходит на удалённую сторону»; отдельно — «процесс не найден».
- Анти-эхо: кросс-корреляция mic vs loopback в окне 0–800 мс; при коэффициенте > 0.6 и задержке — помечать сегмент как «эхо» и опционально подавлять; не трогать неэховые сегменты.
- Высокий риск: на старых сборках Windows process loopback недоступен. Fallback: `VirtualCableRouting` + полный loopback с диагностикой; в отчёте UAT явно фиксировать, что проверено, а что нет.

### 2.7. Экспорт, LLM и статистика

- `.md`, `.txt`, `.srt`; опции: метки спикеров, тайминги, сводка времени речи (минуты и %).
- LLM-промпт: `[Имя/SPEAKER_01 | 00:12:04]: текст...`; глоссарий — канонические термины + алиасы; `{{transcript}}`, `{{glossary}}`, `{{date}}` сохраняются.
- SRT: `HH:MM:SS,mmm --> HH:MM:SS,mmm`, текст с префиксом спикера при включённой опции; пустые/шумовые сегменты пропускаются.

### 2.8. Версии и совместимость

- v2: `Cargo.toml` 2.0.0, миграция `glossary.txt` → `glossary.json`; v1-архивы читаются, refined пересчитывается при открытии.
- v3: 3.0.0, `speakers/`, старые архивы без спикеров получают `Спикер 1` или `—` (не падают).
- v4: 4.0.0, `tmp/batch_*`, `.srt`; старые настройки без новых полей получают `#[serde(default)]`.

---

## 3. Фикстуры UAT и внешние артефакты

### 3.1. Тестовый файл пользователя

- Исходник: `D:\AI\PROTOFON\tmp\test16k.wav` (выбран пользователем: 1.0 с, 16 кГц, mono, PCM16).
- Копия для UAT: `D:\AI\PROTOFON\assets\uat\test_16k.wav`; SHA-256 в `assets/uat/SHA256SUMS.txt`.
- Если в нём нет терминов v2, дополнительно синтезировать `assets/uat/glossary_phrase.wav` через Windows SAPI TTS с фразой: «Поставили B3x два четыре, прото фон, гига эм и один эс». Это не отменяет обязательный прогон test_16k.wav.

### 3.2. Скачанный многоголосый русский файл

Датасет: `mexus/ru-book-mix-10h`, лицензия **CC-BY-4.0**, 60-секундные FLAC 16 kHz mono, с RTTM-разметкой.

| Файл | Shard | Спикеров | Спикеры | Назначение |
|---|---|---|---|---|
| `rec_0055` | `data/shard-0000.tar` | 2 | dmitrii_shabrov, gennadii_korshunov | основной UAT v3/v4 |
| `rec_0460` | `data/shard-0003.tar` | 4 | aleksandr_kotov, yurii_mironenko, aleksandra_nizhegorodova, smelova_s | проверка `max_speakers`/4 спикера |
| `rec_0012` | `data/shard-0000.tar` | 1 | dmitrii_shabrov | проверка `voices.bin` (тот же голос, что в rec_0055) |

Источники:
- `https://huggingface.co/datasets/mexus/ru-book-mix-10h/resolve/main/manifest.jsonl`
- `https://huggingface.co/datasets/mexus/ru-book-mix-10h/resolve/main/data/shard-0000.tar`
- `https://huggingface.co/datasets/mexus/ru-book-mix-10h/resolve/main/data/shard-0003.tar`

Способ: `scripts/uat/fetch_fixtures.py` делает HTTP Range-запрос к shard, читает tar последовательно (Python `tarfile` поверх частичного потока), извлекает только нужные `.flac`, `.rttm`, `.json`; полные shard’ы не сохраняются. Проверить: `duration == 60.0`, `n_speakers`, `ffprobe` → 16 kHz mono; записать SHA-256 и атрибуцию в `docs/uat/v2v3v4/ATTRIBUTION.md`.

### 3.3. Модель эмбеддингов спикеров

- Файл: `wespeaker_en_voxceleb_CAM++_LM.onnx`
- URL: `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_CAM%2B%2B_LM.onnx`
- Размер: 29 281 678 байт; SHA-256: `0be5daa2973ccf935ff75016ac908e78a2b8bba6b0d92a4d51474a6f4e767704`
- Лицензия: Apache-2.0 (WeSpeaker); карточка модели с MIT/Apache-2.0 и ссылкой на источник.
- Цель: `D:\AI\Локальные модели\speakers\wespeaker_en_voxceleb_CAM++_LM.onnx`; скачивание через GUI/`models` с докачкой и SHA-256.
- Резервная модель: `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx`, 29 596 979 байт, SHA-256 `98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5`, если качество на русских голосах окажется лучше.

### 3.4. sherpa-onnx C API и ONNX Runtime

- Пакет: `sherpa-onnx-nightly-windows-x64-shared.tar.bz2`, 49 019 922 байт, SHA-256 `E4B8422F6BBD6C0F994ADF1283A9702B55825C011F18DB1645829215952D0466`, версия 2.0.4 (git `a6201488`, ONNX Runtime 1.32.0).
- Извлечь в `engines\sherpa`: `lib\sherpa-onnx-c-api.dll`, `lib\onnxruntime.dll`, `lib\onnxruntime_providers_shared.dll`; лицензия Apache-2.0.
- Проверка перед кодом: `LoadLibraryW` + `GetProcAddress` для `SherpaOnnxCreateSpeakerEmbeddingExtractor`, `...CreateStream`, `...IsReady`, `...ComputeEmbedding`; загрузить модель, получить эмбеддинг ненулевой размерности на тестовом WAV. Если C API не поднимается — fallback на `sherpa-onnx-offline-speaker-diarization.exe` для batch/offline и прямой ONNX Runtime для live; решение фиксировать в ADR/`FULL_TECH_DOC.md`.

### 3.5. ffmpeg

- Пакет: `ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip`, 84 696 600 байт, SHA-256 `64b91ac640c1e6130f3c5ee42f4afdf2275f18e063091594945a1a1fb31fb81f`, LGPL.
- URL: `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip`
- Цель: `D:\AI\PROTOFON\engines\ffmpeg` (`ffmpeg.exe`, `ffprobe.exe`, DLL, `LICENSE`); `setup.exe`/payload включает `engines/ffmpeg`; модель-каталог не нужен.

### 3.6. Артефакты отчёта

- `docs/uat/v2v3v4/` — скриншоты, JSON состояния, экспортированные `.md/.txt/.srt`, логи, `UAT_REPORT.md`, `SHA256SUMS.txt`, `ATTRIBUTION.md`.
- `scripts/uat/` — `fetch_fixtures.py`, `score_rttm.py`, `run_server_only.ps1`, `stop_protofon.ps1`, `make_format_fixtures.ps1`.

---

## 4. Этапы и задачи

### M0. Базовая линия, фикстуры и UAT-обвязка

#### Задача 0.1. Зафиксировать v1 и подготовить фикстуры

**Файлы:** `assets/uat/`, `scripts/uat/fetch_fixtures.py`, `docs/uat/v2v3v4/ATTRIBUTION.md`, `docs/uat/v2v3v4/baseline/`.

**Шаги:**
- [ ] Собрать baseline: `cargo test`, `cargo build --release`; записать версии Rust/Windows/ONNX/sherpa/моделей в `docs/uat/v2v3v4/baseline/environment.txt`.
- [ ] Скопировать `tmp/test16k.wav` → `assets/uat/test_16k.wav`; проверить `ffprobe`: 1.0 с, 16000 Гц, 1 канал; записать SHA-256.
- [ ] Скачать `manifest.jsonl`; реализовать `fetch_fixtures.py` с Range+tarfile; извлечь `rec_0055`, `rec_0460`, `rec_0012` и их `.rttm/.json` в `assets/uat/`.
- [ ] Проверить длительность 60.0 с, число спикеров, 16 kHz mono; записать URL, SHA-256, CC-BY-4.0 в `ATTRIBUTION.md`.
- [ ] Запустить `protofon.exe --server-only`, сохранить `boot`, `state`, `models_catalog` в `baseline/`; закрыть процесс.
- [ ] Сделать baseline-скриншоты текущего UI (6 экранов) в `baseline/screens/`; проверить 0 ошибок консоли.

**Проверка:** `Get-FileHash assets/uat/test_16k.wav`; `ffprobe` для FLAC; `python scripts/uat/score_rttm.py --selftest`; baseline-тесты зелёные.

**Коммит:** `test(uat): add v2-v4 fixtures and v1 baseline`.

#### Задача 0.2. RTTM-скоринг и API-обвязка

**Файлы:** `scripts/uat/score_rttm.py`, `scripts/uat/test_score_rttm.py`, `scripts/uat/run_server_only.ps1`, `scripts/uat/stop_protofon.ps1`.

**Шаги:**
- [ ] `score_rttm.py`: парсинг RTTM и JSON сегментов PROTOFON; сопоставление спикеров (перебор/венгерский алгоритм для ≤8), DER, доля верных сегментов, число спикеров; вывод JSON + Markdown.
- [ ] `test_score_rttm.py`: идеальное совпадение → DER 0, одна перепутанная метка → ожидаемый DER; тест на 2 и 4 спикерах.
- [ ] `run_server_only.ps1`: остановить старые `protofon`/Edge-профиль, запустить `protofon.exe --server-only`, дождаться `PROTOFON_UI=http://127.0.0.1:<port>/`, вернуть URL; `stop_protofon.ps1` — корректно завершить.
- [ ] `run_server_only.ps1` не должен оставлять процессы и файлы вне `APP_ROOT`; проверить `Get-Process protofon` = 0 после stop.

**Проверка:** `python -m unittest scripts/uat/test_score_rttm.py`; smoke `run_server_only.ps1` → `POST /api {"cmd":"ping"}` = `pong`.

**Коммит:** `test(uat): add RTTM scorer and server-only harness`.

#### Задача 0.3. Чек-лист UAT и правило «одно окно»

**Файлы:** `docs/uat/v2v3v4/CHECKLIST.md`, `scripts/uat/stop_protofon.ps1`.

**Шаги:**
- [ ] Зафиксировать в чек-листе: остановка старых окон, запуск через ярлык, проверка 1 процесса/1 видимого окна, закрытие после теста, обновление ярлыка после release.
- [ ] Добавить скрипт проверки: `Get-Process protofon`, `EnumWindows`/`Get-Process MainWindowTitle`; считать ошибкой >1 процесса или >1 окна.
- [ ] Проверить на текущей сборке: закрыть всё, запустить ярлык, получить ровно 1 процесс/1 окно, закрыть.

**Проверка:** вывод скрипта `ok: processes=1 windows=1`.

**Коммит:** `test(uat): enforce single-window preflight`.

---

### M1. v2.0 — фонетический глоссарий

#### Задача 1.1. Модель глоссария v2, миграция и импорт/экспорт

**Файлы:** `src/glossary.rs`, `src/config.rs`, `src/ipc.rs`, `src/engine.rs`, `src/app_root.rs`, `src/main.rs`.

**Интерфейсы:**
```rust
pub struct GlossaryTerm { pub id: String, pub canonical: String, pub aliases: Vec<String>, pub enabled: bool, pub threshold: Option<f32> }
pub struct GlossarySettings { pub threshold: f32, pub normalize_numbers: bool, pub ignore_spaces: bool, pub highlight_replacements: bool, pub use_espeak: bool, pub espeak_path: String }
pub struct Glossary { pub version: u32, pub terms: Vec<GlossaryTerm>, pub settings: GlossarySettings }
pub struct Replacement { pub start: usize, pub end: usize, pub from: String, pub to: String, pub term_id: String, pub score: f32 }
pub struct NormalizedText { pub text: String, pub replacements: Vec<Replacement> }
```

**Шаги:**
- [ ] Тесты: `glossary_v2_round_trip`, `legacy_txt_migrates_to_json`, `import_export_txt_csv_json`, `disabled_term_is_not_applied`, `per_term_threshold_overrides_global`.
- [ ] Реализовать загрузку/сохранение `glossary.json`; при отсутствии — прочитать `glossary.txt` и записать JSON; `AppRoot::ensure_layout` создаёт `glossary.json`, `speakers/`.
- [ ] Сохранить IPC-совместимость: `glossary_list/add/remove/import/export`; добавить `format=json|csv|txt`, `enabled`, `aliases`, `threshold`.
- [ ] `CompiledGlossary` с предвычисленными ключами; пересборка при изменении; потокобезопасная замена `Mutex<Glossary>`.
- [ ] `Glossary::to_prompt_text()` — канонические термины + алиасы для LLM.

**Проверка:** `cargo test glossary::`; `glossary.json` валиден; импорт старого `glossary.txt` не теряет термины.

**Коммит:** `feat(glossary): add v2 schema and legacy migration`.

#### Задача 1.2. Фонетическое ядро

**Файлы:** `src/phonetic.rs` (новый), `src/glossary.rs`, `src/lib.rs`/`main.rs` (модуль).

**Интерфейсы:**
```rust
pub fn match_terms(text: &str, glossary: &CompiledGlossary) -> NormalizedText;
pub fn phonetic_key(text: &str, settings: &GlossarySettings) -> String;
pub fn similarity(a: &str, b: &str) -> f32;
```

**Шаги:**
- [ ] Тесты сначала (ожидаемо падают):
  - `"би трикс двадцать четыре"` → содержит `"Битрикс24"`;
  - `"поставили B3x два четыре и прото фон"` → `"поставили Битрикс24 и PROTOFON"`;
  - `"гига эм"` → `"GigaAM"`; `"один эс"` и `"один ц"` → `"1С"`;
  - `"b3x"` → фонетический ключ `"битрикс"`;
  - `"привет"` и `"бит"` не заменяются;
  - `"текст, прото фон!"` → `"текст, PROTOFON!"` (пунктуация/пробелы сохранены);
  - `"прото фон и гига эм"` → обе замены; длинная n-грамма выигрывает у короткой.
- [ ] Токенизация с offset map: карта исходных индексов, пунктуация на границах не входит в ключ, но сохраняется при замене.
- [ ] Bidirectional numbers: слова→цифры (`два четыре`→`24`, `двадцать четыре`→`24`, `один`→`1`), цифры→слова/гибриды (`3`→`з`/`три`, `b3x`→`bтрикс`→`битрикс`).
- [ ] Транслитерация RU/EN: `ph→ф`, `x→кс`, `sh→ш`, `ch→ч`, `bitrix→битрикс`; числа/гибриды; опциональный espeak-ng только при компиляции терминов.
- [ ] Фонетическое схлопывание: оглушение/озвончение (`б/п→п`, `в/ф→ф`, `г/к→к`, `д/т→т`, `з/с→с`, `ж/ш→ш`), редукция (`о/а→а`, `и/е/я/э→и`, `у/ю→у`), удаление дублей согласных, `ь`, `ъ`.
- [ ] Fuzzy: взвешенный Левенштейн + Jaro-Winkler; порог зависит от длины (2–4 строже, 8+ мягче); обязательное отсечение; жадный выбор самой длинной n-граммы 1..5; непересекающиеся замены.
- [ ] Бенчмарк: 200 слов, 50 терминов, 1000 итераций; среднее < 2 мс в release.

**Проверка:** `cargo test phonetic::`; `cargo test --release phonetic_perf`; все кейсы из ТЗ v2 (раздел 3.1) зелёные.

**Коммит:** `feat(phonetic): implement glossary matcher core`.

#### Задача 1.3. Интеграция Raw/Refined, замены и откат

**Файлы:** `src/engine.rs`, `src/postprocess.rs`, `src/ipc.rs`, `src/ui/index.html`.

**Шаги:**
- [ ] Добавить `Segment.replacements` и `Segment.refined`; `process_chunk` сохраняет **чистый** `res.text` в `raw`; `refined = match_terms(raw)`; `replacements` — из результата.
- [ ] `full_transcript(view)` и `postprocess::run` используют `raw` или `refined`; tail/hotwords — только raw/термины.
- [ ] IPC: `glossary_test` (текст → замены + скоры), `glossary_reapply` (пересчитать refined всех сегментов и активного архива), `glossary_rollback` (откат одной замены в сегменте по `term_id`/span).
- [ ] При откате замена удаляется из `replacements`, `refined` пересобирается из raw с исключением; raw не меняется.
- [ ] Архив: сохранять/читать `refined` и `replacements` (JSON-сайдкар рядом с `.txt` или в `.refined.txt`; выбрать один формат и покрыть тестом).
- [ ] Тесты: `raw_v2_is_untouched`, `refined_applies_phonetic`, `rollback_restores_fragment`, `reapply_recomputes_without_stt`.

**Проверка:** unit-тесты; API `glossary_test` возвращает ожидаемые замены и скоры; raw в `state` не содержит замен.

**Коммит:** `feat(engine): separate raw and refined with replacement metadata`.

#### Задача 1.4. UI «Глоссарий / Термины»

**Файлы:** `src/ui/index.html`, `src/ipc.rs`.

**Шаги:**
- [ ] Таблица: «Эталон», «Алиасы», «Вкл/выкл», «Порог» (пусто = глобальный), кнопки «Протестировать», «Удалить».
- [ ] CRUD термина/алиаса; сохранение в `glossary.json`; перезагрузка после сохранения.
- [ ] Глобальные настройки: ползунок порога, чекбоксы «Учитывать числа словами», «Игнорировать пробелы», «Подсвечивать замены», «Использовать espeak-ng (если установлен)».
- [ ] Песочница: textarea + результат: итоговый текст и список `from → to`, score, порог; подсветка уверенных замен.
- [ ] Импорт/экспорт `.txt/.csv/.json`; кнопка «Переприменить глоссарий» на ленте и в архиве.
- [ ] В `Refined` — подсветка замен; клик по замене откатывает её; после отката текст и подсветка обновляются.

**Проверка:** браузерный сценарий (web-rastrum): добавить `Битрикс24` с алиасами, открыть песочницу, увидеть замену и скор; импорт/экспорт; 0 ошибок консоли; скриншоты.

**Коммит:** `feat(ui): add glossary v2 editor and sandbox`.

#### Задача 1.5. LLM, экспорт и архив

**Файлы:** `src/postprocess.rs`, `src/export.rs`, `src/prompts.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] `{{glossary}}` содержит канонические термины и алиасы; проверить, что протокол/рефайн получают их.
- [ ] Экспорт `.md/.txt` из Raw и Refined; в архив сохранять оба; при открытии архива Raw не перезаписывать.
- [ ] Тесты: `export_refined_contains_replacements`, `prompt_contains_glossary_aliases`, `archive_preserves_raw_and_refined`.

**Проверка:** экспорт из UI и API; открыть файлы, проверить кодировку/строки.

**Коммит:** `feat(export): support refined transcript and glossary aliases`.

#### Задача 1.6. Опциональный espeak-ng

**Файлы:** `src/phonetic.rs`, `src/config.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] Определять `espeak-ng.exe` по PATH и `espeak_path`; тестовая команда `espeak-ng --version`.
- [ ] При включении — строить IPA-ключи терминов один раз при компиляции глоссария, кэшировать; ошибки/отсутствие — fallback на графемный ключ, без падения.
- [ ] Запретить вызов espeak-ng на каждый чанк (проверить тестом-счётчиком/логом).

**Проверка:** при отсутствии espeak-ng — те же результаты, что без него; UI показывает «не найден»; при наличии — ключи отличаются, замена работает.

**Коммит:** `feat(phonetic): add optional espeak-ng G2P backend`.

#### Задача 1.7. Приёмка v2 и документация

**Файлы:** `FULL_TECH_DOC.md`, `README.md`, `docs/uat/v2v3v4/v2/`.

**Шаги:**
- [ ] `cargo test`, `cargo build --release`; прогнать test_16k.wav и glossary_phrase.wav через live/loopback или unit-пайплайн; сохранить raw/refined.
- [ ] Проверить 5 кейсов ТЗ v2 и перф <2 мс; сохранить результаты в `v2/UAT.md` + скриншоты.
- [ ] Обновить `FULL_TECH_DOC.md` разделом v2 (схема, пайплайн, API, UI, ограничения); `README.md` — раздел о глоссарии; `THIRD_PARTY_NOTICES.md` — espeak (если используется).
- [ ] Коммит и тег `v2.0.0`; push в GitHub.

**Приёмка:** все тесты v2 зелёные; raw неизменен; refined корректен; перф <2 мс; UI без ошибок; документация обновлена.

---

### M2. v3.0 — распознавание спикеров

#### Задача 2.1. Шина источников аудио

**Файлы:** `src/audio.rs`, `src/engine.rs`, `src/config.rs`.

**Шаги:**
- [ ] `CaptureBus` с `mic`, `loopback`, `mixed`; `audio::start_profile` возвращает `CaptureHandle` с шиной; каждый capture-поток пишет в свой sink, `mixed` получает сумму.
- [ ] `source` в `SpeechSegment`/`Segment`: `mic`, `loopback`, `mixed`, `file`.
- [ ] Сохранить обратную совместимость `audio_source=mic|loopback|both`; `both` теперь не смешивает для `SourceSplit`, а заполняет оба sink.
- [ ] Тесты: synthetic samples в каждый sink; `mixed` = сумма; остановка не оставляет потоков.

**Проверка:** `cargo test audio::`; live loopback даёт рост `buffer_ms`; mic-поток не блокирует loopback.

**Коммит:** `feat(audio): add per-source capture bus`.

#### Задача 2.2. VAD-сегментатор и переход STT на сегменты

**Файлы:** `src/segmenter.rs` (новый), `src/engine.rs`, `src/config.rs`.

**Шаги:**
- [ ] `SpeechSegmenter`: min_speech 300 мс, min_silence 350 мс, pre_roll 200 мс, max_segment 15 000 мс; выдаёт `SpeechSegment` с `source`.
- [ ] `worker_loop` потребляет сегменты, а не фиксированные чанки; `chunk_ms` — максимум, `overlap_ms` — pre-roll; tail/commit сохраняются.
- [ ] Тесты: тишина → 0 сегментов; короткий шум <300 мс → 0; две реплики с паузой → 2; длинная речь → нарезка ≤15 с; границы не теряют начало слова.
- [ ] Регрессия v1/v2: test_16k.wav, live loopback, архив, экспорт.

**Проверка:** `cargo test segmenter::`; `cargo test engine::`; live-тест не теряет реплики; память не растёт на 10-минутном прогоне.

**Коммит:** `feat(engine): switch to VAD speech segments`.

#### Задача 2.3. SpeakerEngine: SourceSplit

**Файлы:** `src/speakers/mod.rs` (новый), `src/engine.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] `SpeakerMode`, `SpeakerLabel`, `SpeakerEngine`; `SourceSplitEngine` возвращает `Я (Mic)`/`Собеседники (Loopback)` по `segment.source`.
- [ ] Для `mixed`/`file` — `Спикер 1` (пока нет ML).
- [ ] UI: бейдж спикера у реплики, цвет; фильтр по спикеру; экспорт с метками.
- [ ] Тесты: mic/loopback дают разные метки; `mixed` — нейтральная; старые сегменты не падают.

**Проверка:** live loopback + mic; в ленте две метки; фильтр работает; экспорт содержит метки.

**Коммит:** `feat(speakers): add SourceSplit engine`.

#### Задача 2.4. Реестр спикеров и `speakers.json`

**Файлы:** `src/speakers/registry.rs`, `src/engine.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] `SpeakerRecord { id, name, role, color, total_ms }`; `speakers.json` с версией; миграция при отсутствии.
- [ ] `rename(id,name)`, `merge(from,into)`, `filter`, `talk_stats`; при merge все сегменты и статистика пересчитываются.
- [ ] `voices.bin`: magic/version/центроиды; опционально, по чекбоксу `remember_voices`; валидация длины.
- [ ] Тесты: round-trip, rename обновляет все сегменты, merge не теряет время, повреждённый `voices.bin` не падает.

**Проверка:** `cargo test speakers::registry`; после перезапуска имена/цвета сохраняются.

**Коммит:** `feat(speakers): add persistent speaker registry`.

#### Задача 2.5. AcousticHeuristic (DSP, без ML)

**Файлы:** `src/speakers/acoustic.rs`, `src/speakers/tracker.rs`.

**Шаги:**
- [ ] 25 мс окно/10 мс шаг, pre-emphasis, Hamming, radix-2 FFT, 26 mel-фильтров, 13 MFCC, F0 автокорреляцией 60–400 Гц, спектральный центроид.
- [ ] Онлайн-центроиды; расстояние; порог; метка `Спикер N`; режим помечен в UI как «экспериментальный (2 заметно разных голоса)».
- [ ] Тесты: два синтетических тона/форманта → 2 кластера; шум → не создаёт спикера; один голос → 1 кластер.

**Проверка:** на rec_0055 (2 спикера) — 2 кластера или явное предупреждение; UI не падает; скриншот.

**Коммит:** `feat(speakers): add acoustic heuristic engine`.

#### Задача 2.6. OnnxEmbedding через sherpa C API

**Файлы:** `src/speakers/sherpa_ffi.rs`, `src/speakers/embedding.rs`, `src/models.rs`, `src/ipc.rs`, `engines/sherpa/*`.

**Шаги:**
- [ ] Скопировать `sherpa-onnx-c-api.dll`, `onnxruntime.dll`, `onnxruntime_providers_shared.dll` из пакета 2.0.4 в `engines/sherpa`; добавить в `dist/payload/engines/sherpa`; лицензия.
- [ ] `LoadLibraryW`/`GetProcAddress` для 6 функций; структура `SherpaOnnxSpeakerEmbeddingExtractorConfig { model, num_threads, debug, provider }`; RAII-обёртки.
- [ ] Модель: карточка `speaker-wespeaker-campplus-lm` с URL/размером/SHA-256/Apache-2.0; скачивание в `D:\AI\Локальные модели\speakers`; BYO; проверка SHA-256; докачка.
- [ ] `embed(segment)`: принимает 16 kHz mono, `AcceptWaveform`, `InputFinished`, `IsReady`, `ComputeEmbedding`; пустой/короткий сегмент → `None`.
- [ ] CPU по умолчанию; GPU — проверить доступность провайдера, иначе `cpu` + сообщение.
- [ ] Тесты: загрузка модели, размерность >0, одинаковый голос (rec_0055/rec_0012) cosine > разных (rec_0055/rec_0460); отсутствие DLL/модели → понятная ошибка, не паника.

**Проверка:** `cargo test speakers::embedding`; на rec_0055 2 кластера; в логе нет утечек/падений.

**Коммит:** `feat(speakers): add ONNX embeddings via sherpa c-api`.

#### Задача 2.7. Трекер спикеров (cosine/EMA/пороги)

**Файлы:** `src/speakers/tracker.rs`, `src/config.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] Конфиг: `speaker_mode`, `speaker_model_path`, `speaker_device`, `merge_threshold`, `new_speaker_threshold`, `min_segment_ms`, `max_speakers`, `remember_voices`.
- [ ] Нормализация эмбеддинга; косинус; merge/new; EMA; `max_speakers`; отсев коротких/шумовых сегментов; `SPEAKER_01..`.
- [ ] Калибровка на rec_0055/rec_0460: подобрать пороги, зафиксировать в `docs/uat/v2v3v4/v3/CALIBRATION.md`; значения по умолчанию обновить.
- [ ] Тесты: synthetic embeddings (два кластера, шум, max_speakers), EMA не «улетает», merge/new на границах.

**Проверка:** `score_rttm.py` на rec_0055: число спикеров 2, DER/accuracy зафиксированы; rec_0460 — 4.

**Коммит:** `feat(speakers): add cosine tracker with calibrated thresholds`.

#### Задача 2.8. OfflineRefinement и ограниченный пул эмбеддингов

**Файлы:** `src/speakers/refine.rs`, `src/engine.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] Хранить эмбеддинги сегментов в сессионном индексе; лимит (например, 20 000 сегментов / 32 МБ); неактивные центроиды — на диск в `<APP_ROOT>\cache\speaker_sessions\<id>.bin`; при переполнении вытеснять старые с сохранением меток.
- [ ] `refine`: агломеративная кластеризация по косинусу, порог; пересчёт меток без STT; кнопка «Уточнить спикеров».
- [ ] Тесты: refine на сохранённых эмбеддингах меняет метки; память не растёт при 10k сегментов; индекс читается после перезапуска.

**Проверка:** на rec_0055 refine не ухудшает accuracy >2 п.п.; UI-кнопка работает; файл индекса внутри APP_ROOT.

**Коммит:** `feat(speakers): add offline refinement and bounded embedding index`.

#### Задача 2.9. UI «Спикеры» и лента

**Файлы:** `src/ui/index.html`, `src/ipc.rs`.

**Шаги:**
- [ ] Настройки: режим (`SourceSplit`/`AcousticHeuristic`/`OnnxEmbedding`), устройство CPU/GPU, пороги, `min_segment_ms`, `max_speakers`, модель (скачать/BYO), чекбокс «Запоминать голоса».
- [ ] **Шапка страницы транскрибации:** панель «Спикеры» со слотами `Спикер 1…N`; каждому слоту можно задать имя (input/chip), добавить слот кнопкой «+ слот», сбросить имя. Панель доступна до старта записи и во время неё; имена сохраняются в `speakers.json` и применяются к сегментам по `speaker_id`.
- [ ] **Шапка детальной страницы архива:** та же панель слотов; переименование обновляет все сегменты архива, экспорт, SRT и LLM-промпт; имена хранятся в сайдкаре `<archive>.speakers.json`, не влияя на другие архивы.
- [ ] Лента: цветной бейдж, быстрое переименование из ленты, слияние, фильтр, статистика времени речи.
- [ ] Экран «Спикеры»: список, имена/роли/цвета, время и %, merge, сброс; предупреждение для экспериментального режима.
- [ ] Состояние `state` расширить спикерами/слотами/режимом/прогрессом модели; UI опрашивает без ошибок.
- [ ] Тесты: имя слота до первого сегмента применяется к новому сегменту; переименование в шапке обновляет все сегменты; имя архива не протекает в другой архив; после перезапуска имена на месте; слот без имени показывает «Спикер N».

**Проверка:** web-rastrum: переименовать, слить, отфильтровать; все реплики обновились; 0 ошибок консоли; скриншоты.

**Коммит:** `feat(ui): add speakers page and transcript badges`.

#### Задача 2.10. Экспорт, LLM и приёмка v3

**Файлы:** `src/export.rs`, `src/postprocess.rs`, `src/prompts.rs`, `FULL_TECH_DOC.md`, `README.md`, `docs/uat/v2v3v4/v3/`.

**Шаги:**
- [ ] Экспорт `.md/.txt` с метками/таймингами/сводкой речи (минуты, %); формат LLM `[Имя/SPEAKER_01 | 00:12:04]: текст`.
- [ ] `protocol.md` обновить: фиксировать договорённости/задачи по ответственным; проверить на rec_0055 + LFM.
- [ ] UAT v3: SourceSplit, AcousticHeuristic, OnnxEmbedding на rec_0055/rec_0460, rename/merge/filter, refine, voices, экспорт, LLM; скриншоты/JSON/отчёт.
- [ ] `FULL_TECH_DOC.md` — раздел v3; `README.md` — спикеры; `THIRD_PARTY_NOTICES.md` — WeSpeaker/sherpa; тег `v3.0.0`, push.

**Приёмка:** SourceSplit — разные метки; Onnx — 2/4 спикера, DER/accuracy в отчёте; rename/merge/filter; refine; voices; LLM/экспорт; UI без ошибок.

---

### M3. v4.0 — RDP и пакетная обработка

#### Задача 3.1. ffmpeg-движок и медиа-проба

**Файлы:** `src/media.rs` (новый), `src/ffmpeg.rs` (новый), `src/models.rs`/`src/ipc.rs`, `engines/ffmpeg/*`.

**Шаги:**
- [ ] Скачать LGPL shared 9.1 в `engines/ffmpeg`; проверить `ffmpeg -version`/`ffprobe -version`; добавить лицензию и `ENGINES.lock.json` с SHA-256.
- [ ] `ffprobe` JSON: список аудиопотоков, кодек, sample rate, channels, duration; выбор дорожки по индексу.
- [ ] `decode_stream(path, track)`: `ffmpeg -i ... -map 0:<track> -vn -f s16le -ac 1 -ar 16000 pipe:1`, чтение блоками, конвертация i16→f32; stderr в лог, ошибки — понятные.
- [ ] Тесты: WAV/FLAC/MP3/MP4 (сгенерировать ffmpeg), 16 kHz mono, длительность ±20 мс; отсутствие ffmpeg → ошибка с инструкцией.

**Проверка:** `cargo test media::`; `ffmpeg` не пишет вне APP_ROOT/проекта.

**Коммит:** `feat(media): add ffmpeg probe and streaming decode`.

#### Задача 3.2. Очередь `MediaBatchEngine`

**Файлы:** `src/batch.rs` (новый), `src/ipc.rs`, `src/config.rs`.

**Интерфейсы:**
```rust
pub struct BatchJob { pub id: String, pub path: PathBuf, pub track: Option<u32>, pub status: BatchStatus, pub progress: u8, pub stage: String, pub outputs: Vec<PathBuf>, pub error: String }
pub enum BatchStatus { Queued, Running, Paused, Canceled, Done, Error }
```

**Шаги:**
- [ ] FIFO-очередь, worker-поток; `add`, `list`, `pause`, `resume`, `cancel`, `restart`; `progress/stage`; один активный job.
- [ ] `tmp/batch_<job_id>/`, автоочистка; при старте — удалять `batch_*` старше 24 ч.
- [ ] IPC: `batch_add`, `batch_list`, `batch_pause`, `batch_resume`, `batch_cancel`, `batch_restart`, `media_probe`.
- [ ] Тесты: FIFO, pause/resume, cancel, restart, ошибка одного job не ломает очередь, очистка tmp.

**Проверка:** state machine тесты; после cancel в tmp не остаётся `batch_*`; UI/API видят прогресс.

**Коммит:** `feat(batch): add FIFO media batch queue`.

#### Задача 3.3. Пакетный пайплайн v2+v3

**Файлы:** `src/batch.rs`, `src/segmenter.rs`, `src/engine.rs`, `src/postprocess.rs`, `src/export.rs`.

**Шаги:**
- [ ] Job: decode → VAD/сегменты → STT → raw → phonetic glossary → SpeakerEngine (Onnx/Acoustic/SourceSplit=file) → optional `refine` → экспорт STT → LLM-протокол → экспорт.
- [ ] Последовательность моделей: STT загружен на время транскрибации, перед LLM выгрузить; после job — cleanup.
- [ ] Флаги job: `make_protocol`, `export_srt`, `speaker_mode`, `track`; если LLM недоступна — job завершает транскрибацию с предупреждением, не теряет результат.
- [ ] Тесты: test_16k.wav → 1 job Done; rec_0055 → спикеры; ошибка LLM не удаляет STT-экспорт.

**Проверка:** `cargo test batch::`; `tmp/batch_*` пусто после успеха; экспорт на месте.

**Коммит:** `feat(batch): run glossary and speakers over media files`.

#### Задача 3.4. `.srt`, статистика речи и экспорт

**Файлы:** `src/export.rs`, `src/ipc.rs`, `src/ui/index.html`.

**Шаги:**
- [ ] `export_srt`: таймкоды `HH:MM:SS,mmm`, метка спикера при опции, пропуск пустых; UTF-8 BOM? (решить и покрыть тестом).
- [ ] Статистика: время речи по спикерам (минуты, % от общего), число реплик; в `.md` и UI.
- [ ] Экспорт `.md/.txt/.srt` из ленты, архива и batch; тесты формата/таймкодов/суммы времени.

**Проверка:** открыть `.srt` в плеере/валидаторе; сумма % = 100 ± 0.1; таймкоды монотонны.

**Коммит:** `feat(export): add srt and speaker talk stats`.

#### Задача 3.5. Профили захвата `LocalCall`/`RdpCall`

**Файлы:** `src/audio.rs`, `src/capture_profile.rs` (новый), `src/config.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] `SourceProfile`: `LocalCall { Mic, MicPlusLoopback, StereoSplit }`, `RdpCall { ProcessLoopback, StereoSplitRdp, VirtualCableRouting, SingleMix }`.
- [ ] `audio::start_profile` маршрутизирует в `CaptureBus`; для `VirtualCableRouting` — выбор устройства; для `StereoSplit` — L/R без downmix.
- [ ] UI: пресеты `LocalCall`/`RdpCall`, список устройств, индикаторы уровня mic/loopback; переключение без перезапуска (или с явным stop/start).
- [ ] Тесты: маршрутизация, split L/R, ошибки устройств, отсутствие утечек.

**Проверка:** live loopback/mic; каждый источник в своём sink; уровни отображаются.

**Коммит:** `feat(audio): add local and rdp capture profiles`.

#### Задача 3.6. Process loopback (spike → реализация)

**Файлы:** `src/audio_process.rs` (новый), `src/audio.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] Spike: `ActivateAudioInterfaceAsync` с `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` для тестового процесса (ffplay/Edge), получить PCM и RMS > 0; зафиксировать результат в `docs/uat/v2v3v4/v4/PROCESS_LOOPBACK_SPIKE.md`.
- [ ] Реализация: COM completion handler, `target_process_id`, `IncludeProcessTree`; отдельный capture-поток; остановка/освобождение.
- [ ] Fallback: если API/ОС не поддерживает — `VirtualCableRouting` + полный loopback, понятное сообщение; не ломать приложение.
- [ ] Тесты: процесс найден/не найден; нулевой звук; stop без зависаний; на поддерживаемой ОС — реальный PCM.

**Проверка:** spike-документ с evidence; live RDP-профиль захватывает звук тестового процесса; fallback работает.

**Коммит:** `feat(audio): add process loopback for rdp calls`.

#### Задача 3.7. RDP-диагностика и анти-эхо

**Файлы:** `src/rdp.rs` (новый), `src/audio.rs`, `src/engine.rs`, `src/ipc.rs`.

**Шаги:**
- [ ] Поиск `mstsc.exe`/`msrdc.exe`; статус `process_found`, `audio_flowing`, `rms`, `last_packet_ms`; warning при найденном процессе и нулевом RMS 3 с.
- [ ] Анти-эхо: кросс-корреляция mic/loopback, лаг 0–800 мс; порог 0.6; маркировка/подавление; настройка вкл/выкл.
- [ ] Тесты: synthetic echo (задержанная копия) → подавление/метка; независимые сигналы → не трогать; тишина → нет ложных срабатываний.

**Проверка:** UI показывает диагностику; на синтетике echo-сегменты помечены; речь без эха сохраняется.

**Коммит:** `feat(rdp): add diagnostics and echo guard`.

#### Задача 3.8. UI «Файлы / Очередь»

**Файлы:** `src/ui/index.html`, `src/ipc.rs`.

**Шаги:**
- [ ] Новый пункт «Файлы / Очередь»: drag-and-drop, выбор файлов/папки, таблица (файл, статус, прогресс, этап, ошибка), pause/resume/cancel/restart.
- [ ] Диалог выбора аудиодорожки для MP4/MKV с несколькими дорожками; опции: протокол LLM, `.srt`, режим спикеров.
- [ ] Прогресс/статус в `state`; не блокировать UI; 0 ошибок консоли.
- [ ] Скриншоты всех новых экранов; проверить клавиатуру/фокус.

**Проверка:** web-rastrum: добавить 2 файла, поставить на паузу, отменить, перезапустить; статусы корректны.

**Коммит:** `feat(ui): add batch queue and media page`.

#### Задача 3.9. Приёмка v4 и документация

**Файлы:** `FULL_TECH_DOC.md`, `README.md`, `THIRD_PARTY_NOTICES.md`, `docs/uat/v2v3v4/v4/`.

**Шаги:**
- [ ] Матрица форматов: test_16k.wav → wav/mp3/m4a/ogg/opus/flac/wma/mp4/webm/mkv/mov/avi; все декодируются/транскрибируются; multi-track MP4 — выбор дорожки.
- [ ] Очередь: pause/cancel/restart/FIFO; tmp cleanup; `.srt`; протокол LLM; статистика.
- [ ] RDP: process loopback (spike evidence), диагностика, анти-эхо; если реальный RDP недоступен — явно указать в отчёте, что проверено на тестовом процессе.
- [ ] `FULL_TECH_DOC.md` — v4; `README.md` — файлы/RDP; `THIRD_PARTY_NOTICES.md` — ffmpeg/датасет; тег `v4.0.0`, push.

**Приёмка:** все форматы; очередь; srt; RDP/диагностика; анти-эхо; tmp cleanup; UI без ошибок.

---

### M4. Интеграция, документация и релиз

#### Задача 4.1. Полная регрессия и длинная сессия

- [ ] `cargo test`, `cargo build --release`; прогнать v1/v2/v3/v4 UAT-наборы.
- [ ] 10-минутный live-прогон (loopback, повторяющийся файл) без роста RAM > 10%; 30-минутный batch-прогон с 10 файлами; проверить кольцевой буфер/индекс.
- [ ] Проверить переключение фаз STT→LLM→STT, `llm_server` sleeping, отсутствие висящих процессов.

#### Задача 4.2. Документация и лицензии

- [ ] `FULL_TECH_DOC.md` — все модули, API, схемы, потоки данных, ограничения, команды сборки/UAT; не дробить на отдельные техдоки.
- [ ] `README.md` — продающий русский текст, новые возможности v2/v3/v4, скриншоты, требования, установка.
- [ ] `THIRD_PARTY_NOTICES.md` — WeSpeaker, sherpa c-api, ffmpeg, ru-book-mix (UAT), лицензии; `LICENSE` не менять.
- [ ] В `dist`/`setup` — новые engines; `setup.exe` не содержит весов моделей.

#### Задача 4.3. Сборка, публикация, ярлык

- [ ] Остановить старые процессы/окна; `cargo build --release`; проверить `protofon.exe` версии 4.0.0.
- [ ] Обновить `protofon.exe`, `dist/payload/protofon.exe`, `dist/setup.exe`, `dist/payload/engines/*`; проверить SHA-256 совпадение.
- [ ] Обновить ярлык `C:\Users\balin\Desktop\PROTOFON.lnk` (`TargetPath`, `WorkingDirectory`); запустить, проверить 1 процесс/1 окно.
- [ ] Коммит, тег `v4.0.0`, push; GitHub Release с `setup.exe` и исходниками; проверить ссылку.

---

### M5. Финальный самостоятельный UAT (выполняет агент)

> Пользователь не выполняет ручных шагов. Агент запускает приложение, готовит фикстуры, прогоняет API и UI, сохраняет доказательства и присылает отчёт. Если микрофон/RDP-сессия недоступны, это фиксируется как ограничение, а не маскируется.

#### 5.1. Preflight

- [ ] `scripts/uat/stop_protofon.ps1`: остановить `protofon.exe`, закрыть `msedge.exe` с `PROTOFON\cache\webview`; проверить 0 процессов.
- [ ] Запустить release через ярлык; дождаться UI; проверить ровно 1 процесс/1 видимое окно; `boot` → `APP_ROOT`, `config`, `models_dir`, `exports_dir`.
- [ ] Проверить, что `config.toml`, `cache/`, `tmp/`, `logs/`, `exports/`, `glossary.json`, `speakers/` — внутри `APP_ROOT`; `TMP/TEMP/WEBVIEW2_USER_DATA_FOLDER` указывают внутрь; новых файлов на `C:` нет.
- [ ] Проверить, что `tmp/test16k.wav` → `assets/uat/test_16k.wav`, а многоголосые фикстуры скачаны и их SHA-256 совпадают.

#### 5.2. v2 UAT

- [ ] Добавить термины: `Битрикс24` (алиасы `би трикс`, `b3x`), `PROTOFON` (`прото фон`), `GigaAM v4` (`гига эм`), `1С` (`один эс`).
- [ ] Песочница: `"поставили B3x два четыре и прото фон, гига эм и один эс"` → `Битрикс24`, `PROTOFON`, `GigaAM v4`, `1С`; скоры выше порога.
- [ ] Прогнать test_16k.wav (и glossary_phrase.wav) через batch/live; raw не содержит замен; refined содержит; подсветка; откат одной замены; `Переприменить глоссарий` после добавления термина.
- [ ] Экспорт Raw/Refined `.md/.txt`; проверить содержимое; импорт/экспорт `.json/.csv/.txt`.
- [ ] Перф: `cargo test --release phonetic_perf` → среднее < 2 мс; записать.
- [ ] Доказательства: `docs/uat/v2v3v4/final/v2/` (JSON, экспорт, скриншоты, `RESULT.md`).

#### 5.3. v3 UAT

- [ ] SourceSplit: воспроизвести test_16k.wav/rec_0055 через loopback; при доступном микрофоне — короткая live-запись; проверить метки `Я (Mic)`/`Собеседники (Loopback)`, фильтр, экспорт.
- [ ] OnnxEmbedding: скачать/указать `wespeaker_en_voxceleb_CAM++_LM.onnx`; batch `rec_0055` → 2 спикера; `score_rttm.py` → DER/accuracy; batch `rec_0460` → 4 спикера; сохранить отчёт.
- [ ] Переименовать спикера из ленты, слить двух, отфильтровать; все реплики/статистика обновились; `refine` → метки пересчитаны без STT, accuracy не хуже baseline > 2 п.п.
- [ ] **Слоты спикеров в шапке:** до старта записи задать имена 1..4 («Иван», «Мария», «Сергей», «Анна»); после записи убедиться, что сегменты получили эти имена. Открыть сохранённый архив из списка, переименовать слот в шапке — все реплики/экспорт обновились; имена переживают перезапуск; второй архив сохраняет свои имена.
- [ ] `remember_voices`: `rec_0012` (тот же голос) распознан как известный спикер; `speakers.json`/`voices.bin` переживают перезапуск.
- [ ] AcousticHeuristic: rec_0055 → 2 кластера или явное предупреждение; UI помечает экспериментальный режим; без падений.
- [ ] LLM: протокол по rec_0055 содержит `[Имя/SPEAKER_01 | 00:...]`; экспорт `.md/.txt` с таймингами/статистикой; сумма % ≈ 100.
- [ ] Доказательства: `final/v3/` (RTTM-скор, скриншоты, JSON, экспорт, `RESULT.md`).

#### 5.4. v4 UAT

- [ ] Матрица форматов: test_16k.wav → wav/mp3/m4a/ogg/opus/flac/wma/mp4/webm/mkv/mov/avi; все файлы добавлены в очередь, декодированы, транскрибированы; multi-track MP4 — выбор дорожки.
- [ ] Очередь: 2–3 файла FIFO; пауза/продолжение/отмена/перезапуск; после успеха/отмены `tmp/batch_*` пусто; ошибка одного файла не ломает очередь.
- [ ] Пакетный pipeline на `rec_0055`: STT → глоссарий → Onnx-спикеры → refine → протокол LLM → `.md/.txt/.srt`; проверить `.srt` (таймкоды, метки, монотонность).
- [ ] RDP-профиль: process loopback на тестовом процессе (ffplay/Edge) — RMS > 0, транскрибация; без процесса — диагностика; тишина — warning; `StereoSplitRdp`/`VirtualCableRouting` — UI и маршрутизация.
- [ ] Анти-эхо: synthetic echo unit/integration → эхо помечено/подавлено, неэховая речь сохранена; live-проверка при возможности.
- [ ] UI: скриншоты «Файлы / Очередь», пресеты `LocalCall`/`RdpCall`, «Спикеры», «Глоссарий»; 0 ошибок консоли; закрыть окно, проверить завершение процессов.
- [ ] Доказательства: `final/v4/` (форматы, очередь, srt, RDP, скриншоты, `RESULT.md`).

#### 5.5. Итоговый отчёт и приёмка

- [ ] `docs/uat/v2v3v4/final/UAT_REPORT.md`: таблица «требование → проверка → результат → доказательство»; ограничения (микрофон/RDP/железо); известные дефекты.
- [ ] `SHA256SUMS.txt` для фикстур/сборки; `ATTRIBUTION.md` для датасета; скриншоты; JSON; экспорт.
- [ ] Если дефект блокирующий — создать задачу, исправить, повторить только затронутый сценарий; не объявлять успех без доказательств.
- [ ] Обновить `FULL_TECH_DOC.md`/`README.md`; коммит/тег/push; `memory_store`/`memory_commit_session` с итогом; ссылка на GitHub.

---

## 5. Матрица приёмки

| ID | Требование | Критерий | Доказательство |
|---|---|---|---|
| V2-01 | Схема/алиасы/пороги | CRUD, импорт/экспорт, миграция без потерь | unit + UI |
| V2-02 | Фонетика/числа/гибриды | все 5 кейсов ТЗ + negativ | unit-тесты |
| V2-03 | Raw/Refined | raw без замен; refined с заменами; откат | API/экспорт |
| V2-04 | Перф | среднее < 2 мс/чанк | benchmark |
| V2-05 | UI | таблица, песочница, подсветка, reapply, 0 ошибок | скриншоты/консоль |
| V3-01 | SourceSplit | `Я (Mic)`/`Собеседники (Loopback)` | live/экспорт |
| V3-02 | OnnxEmbedding | rec_0055 = 2, rec_0460 = 4; DER/accuracy в отчёте | score_rttm |
| V3-03 | rename/merge/filter | все реплики/статистика обновились | UI/JSON |
| V3-04 | OfflineRefinement | без STT; accuracy не хуже >2 п.п. | отчёт |
| V3-05 | voices | rec_0012 узнан; persistence | `speakers.json`/`voices.bin` |
| V3-06 | LLM/экспорт | метки/тайминги/статистика; `.md/.txt` | файлы |
| V3-07 | Имена слотов в шапке | задать до записи, применить к сегментам, переименовать в архиве, persistence, изоляция архивов | UI/JSON |
| V4-01 | Форматы | wav/mp3/m4a/ogg/opus/flac/wma/mp4/webm/mkv/mov/avi | матрица |
| V4-02 | Очередь | FIFO/pause/resume/cancel/restart; tmp cleanup | API/UI |
| V4-03 | SRT | таймкоды/метки/монотонность | `.srt` + валидатор |
| V4-04 | RDP | process loopback/диагностика/анти-эхо | spike/логи |
| V4-05 | Zero-leak | всё внутри APP_ROOT; 0 байт на C | аудит |
| DOC-01 | Документация | FULL_TECH_DOC/README/notices | файлы |
| REL-01 | Релиз | setup/ярлык/1 окно/GitHub | SHA/ссылка |

---

## 6. Риски и меры

| Риск | Вероятность | Мера |
|---|---|---|
| Process loopback не поддерживается ОС/драйвером | средняя | spike до UI; fallback `VirtualCableRouting`/полный loopback; честно фиксировать в UAT |
| sherpa C API/DLL не загрузится или модель несовместима | средняя | spike с `GetProcAddress`/эмбеддингом; fallback на `sherpa-onnx-offline-speaker-diarization.exe`/прямой ONNX Runtime |
| VAD-рефактор ломает v1 | средняя | сегментатор отдельно, регрессионные тесты test_16k/live/архив, поэтапный коммит |
| Низкое качество диаризации на русском | средняя | калибровка на rec_0055/rec_0460, WeSpeaker/3D-Speaker fallback, `OfflineRefinement`, пороги в UI |
| ffmpeg раздувает дистрибутив/лицензии | низкая | LGPL shared, только нужные бинарники/DLL, notices, SHA |
| Сборка с новыми зависимостями | средняя | без нативных crates; raw-dylib/LoadLibrary; проверять `cargo build --release` после каждой задачи |
| Долгая сессия/утечки | средняя | кольцо, лимит эмбеддингов, 10/30-мин прогоны, профилирование |
| Файлы на C | низкая | sanitizer, аудит путей, тесты `APP_ROOT`; CI-проверка |

---

## 7. Порядок выполнения и чекпойнты

1. M0 → baseline/fixtures/harness.
2. M1 → v2; `cargo test`, UAT v2; тег `v2.0.0`; обновить документы.
3. M2 → v3; UAT v3 на rec_0055/rec_0460; тег `v3.0.0`.
4. M3 → v4; UAT v4 (форматы/очередь/RDP); тег `v4.0.0`.
5. M4 → релиз, ярлык, GitHub.
6. M5 → финальный самостоятельный UAT, отчёт, память.

**Правило чекпойнта:** не начинать следующий этап, пока не зелёные тесты текущего, не обновлён `FULL_TECH_DOC.md` и не сохранены доказательства UAT. Если обнаружена скрытая сложность (например, process loopback не работает), не маскировать: обновить план/риски и зафиксировать fallback.

---

## 7a. Фактический прогресс (2026-12-27)

| Блок | Статус | Коммит/доказательства |
|---|---|---|
| v2: phonetic glossary, Raw/Refined, rollback, reapply, UI, espeak hook, SRT/README/TECH_DOC | **принято условно** | `2068f10`; 23→29 тестов; `docs/uat/v2v3v4/v2/RESULT.md`; API/UI/sandbox; живой микрофон дал 1 замену и откат, loopback на стенде 0 |
| v3: ручные имена слотов в шапке записи и архива, сайдкары, переписывание имён в архиве | **готово** | `cc262a9`; `src/speakers.rs`; скриншоты `docs/uat/v2v3v4/v3/ui_speaker_slots_*.png`; 28 тестов |
| v3: диаризация (spike) | **spike готов, в рантайм не встроено** | sherpa-onnx CLI + WeSpeaker CAM++/pyannote; DER 13.7% (rec_0055), 16.9% (rec_0460), 5.0% (rec_0012); `docs/uat/v2v3v4/v3/RESULT.md` |
| v4: файлы/очередь, ffmpeg, Raw/Refined, SRT, sidecar спикеров, UI | **минимальный контур готов** | `42341a0`; `docs/uat/v2v3v4/v4/RESULT.md`; UI batch done; 29 тестов |
| v4: RDP/ProcessLoopback, стерео-разводка, анти-эхо, drag&drop, потоковое медиа, batch-диаризация | **не начато** | — |
| Релиз/установщик/ярлык/GitHub/финальный UAT | **не начато** | — |

### Актуальные разрывы

- `SourceSplit` (раздельные Mic/Loopback sink), `AcousticHeuristic`, `OnnxEmbedding`/`trait SpeakerEngine`, `OfflineRefinement`, merge/filter/stats/`voices.bin` — не встроены; live-сегменты пока `SPEAKER_01`.
- Batch читает полный декодированный WAV на диск и не стримит; ffmpeg внешний; диаризация в batch не подключена; RDP-профили отсутствуют.
- Loopback на текущем стенде даёт `rms=0`/`buffer_ms=0`; нужен выбор render endpoint (или виртуальный кабель) и повторный UAT.
- Бинарник в корне не обновлён после последних коммитов; теги `v2.0.0`/`v3.0.0`/`v4.0.0` не созданы; GitHub push и ярлык не выполнены.

---

## 8. Трассировка требований ТЗ → задачи

| Требование | Задачи |
|---|---|
| v2: пайплайн нормализации, offsets, числа, фонетика, fuzzy, порог, жадные n-граммы | 1.2, 1.3 |
| v2: Raw/Refined, подсветка/откат, reapply, LLM | 1.3, 1.4, 1.5 |
| v2: GUI терминов/алиасов/порогов/песочница/импорт-экспорт | 1.1, 1.4 |
| v2: <2 мс, zero-leak, последовательные модели | 0, 1.2, 1.3 |
| v3: SourceSplit/AcousticHeuristic/OnnxEmbedding | 2.3, 2.5, 2.6 |
| v3: VAD-сегментация/эмбеддинги/трекер/пороги | 2.2, 2.7 |
| v3: OfflineRefinement/реестр/voices | 2.4, 2.8 |
| v3: UI спикеров/rename/merge/filter/статистика | 2.3, 2.9 |
| v3: LLM-разметка/экспорт | 2.10 |
| v3: внешняя ONNX-модель, SHA, BYO | 2.6 |
| v4: LocalCall/RdpCall/ProcessLoopback/StereoSplit/VirtualCable | 3.5, 3.6 |
| v4: диагностика RDP/анти-эхо | 3.7 |
| v4: форматы/очередь/пауза/отмена/рестарт | 3.1, 3.2 |
| v4: pipeline STT→глоссарий→спикеры→LLM→экспорт | 3.3 |
| v4: `.srt`, тайминги, статистика | 3.4 |
| v4: UI «Файлы/Очередь», пресеты, уровни | 3.8 |
| Правила: zero-leak, docs, README, GitHub, модели, одно окно | 0, 4, 5 |

---

## 9. Definition of Done

- `cargo test` и `cargo build --release` зелёные; нет новых предупреждений, ломающих сборку.
- Все задачи M1–M3 закрыты; UAT-матрица (раздел 5) заполнена доказательствами.
- `FULL_TECH_DOC.md` описывает v2/v3/v4 до деталей; `README.md` продающий; `THIRD_PARTY_NOTICES.md` полный.
- В `APP_ROOT` нет мусора от тестов; `tmp/batch_*` очищены; на `C:` — 0 новых файлов проекта.
- Релиз `v4.0.0` собран, `setup.exe`/payload/ярлык обновлены и проверены по SHA-256; GitHub push/release.
- Финальный `UAT_REPORT.md` содержит вердикт по каждому требованию; ограничения перечислены явно.
- После UAT старые окна/процессы закрыты; приложение запускается одним окном.
