# PROTOFON — полная техническая документация

Версия: 2.0 + v3/v4/v5 (срез 2026-12-28)  
Платформа: Windows 10/11 x86_64  
Каталог: D:/AI/PROTOFON  
Логотип: D:/AI/PROTOFON/docs--PROTOFON/Protofon logo orange.png  
Бинарник: protofon.exe; SHA-256 C88AE04F846AADC607193FF445FDE9539EF3AE3A68429D1D6C9276A868E109C4

## 1. Назначение и статус

PROTOFON — локальный десктоп-инструмент для потоковой и файловой транскрибации встреч на русском языке, фонетической нормализации терминов, разделения спикеров, постобработки/протоколирования через локальную или облачную LLM и экспорта в .md, .txt и .srt.

Статус среза:
- v2.0 — фонетический глоссарий, Raw/Refined, откат замен, песочница, импорт/экспорт — реализовано.
- v3.0 — имена слотов и акустическая диаризация live/batch — реализовано; SourceSplit, voices.bin, merge/filter/статистика — в следующих этапах.
- v4.0 — файлы/очередь, ffmpeg, SRT, speaker-aware batch — минимальный рабочий контур; RDP/ProcessLoopback и потоковое медиа не реализованы.
- v5.0 — выбор модели по этапам (refine/protocol/pii), очистка ПДн только локальной LLM с чанкованием, нумерованными маркерами и отдельным словарём замен, чанкованный локальный refine; протокол всегда получает актуальный рабочий текст — реализовано.
- Релизный установщик setup.exe под последний срез не пересобирался.

## 2. Нефункциональные инварианты

### 2.1. Zero-Leak Root
- APP_ROOT вычисляется от current_exe() (AppRoot::from_exe). При отказе записи — блокирующая ошибка, без fallback в C:/Users.
- Структура: config.toml, glossary.json (миграция glossary.txt), speakers.json, prompts/, cache/, tmp/, logs/, exports/, models/ (настраивается), engines/, transcriptions/, assets/.
- Runtime-состояние, кэши, временные файлы и логи остаются внутри APP_ROOT.
- Модели и внешние движки не входят в репозиторий/инсталлятор и лежат во внешней папке моделей.

### 2.2. Environment Sanitizer
До инициализации рантаймов sanitizer::sanitize(root) перенаправляет TMP, TEMP, TMPDIR, XDG_CACHE_HOME, WEBVIEW2_USER_DATA_FOLDER, LLAMA_CACHE, HF_HOME, ORT_CACHE_DIR, CUDA_CACHE_PATH в <APP_ROOT>/tmp и <APP_ROOT>/cache.

### 2.3. Бесконечные сессии
Аудио живёт в кольцевом буфере RingBuffer ёмкостью ring_ms (по умолчанию 60000 мс); старые семплы вытесняются. Для диаризации live дополнительно пишется WAV tmp/live_recording.wav, который удаляется после stop.

### 2.4. Последовательный жизненный цикл моделей
- STT создаётся при Session::new и используется в Recording; postprocess::run выгружает STT перед LLM.
- Локальная LLM — llama-server.exe: ленивый запуск, прогрев, сон по простою (--sleep-idle-seconds), выгрузка через llm_reset/llm_cooldown.
- Фазы: Idle, Recording, Paused, PostProcessing (enum engine::Phase).

### 2.5. Приватность
Локальный HTTP только 127.0.0.1, случайный порт. Облачный STT/LLM вызывается только при явном выборе cloud и передаёт данные на указанный пользователем URL. Облачный LLM получает тело запроса через stdin curl, без временных файлов на C:.

## 3. Архитектура

Один Rust-бинарник protofon.exe. UI — встроенный HTML/JS/CSS, открывается в Edge/Chrome в режиме --app; обмен с ядром — JSON POST /api.

| Модуль | Ответственность |
|---|---|
| app_root.rs | Root Resolver, структура каталогов, проверка записи |
| sanitizer.rs | Environment Sanitizer |
| logging.rs | Ротация logs/protofon.log (2 МБ) |
| config.rs | Config <-> config.toml; режимы STT/LLM, диаризация, лимиты |
| audio.rs | WASAPI mic/loopback/both, RingBuffer, AudioSink, Resampler, WAV-recorder |
| stt.rs | trait SttEngine; SherpaEngine (GigaAM/Whisper/Parakeet/Vosk), CloudSttEngine; CPU/CUDA-провайдер |
| live.rs | Потоковый live-STT: words_from_tokens (tokens+timestamps), LiveCommitter (rolling window/commit), LiveConfig |
| llm.rs | trait LlmEngine; Stage/StageModel, resolve_stage/create_for_stage (refine/protocol/pii; PII только local), LlamaServerEngine с ctx_size, OpenAiCompatEngine (curl stdin) |
| llm_server.rs | Управление llama-server.exe: health, прогрев, чат, сон, progress 0..100 |
| chunking.rs | Нарезка текста на чанки с контекстным перекрытием (CHARS_PER_TOKEN=2.0; max_chars от llm_ctx_size и llm_chunk_ratio) |
| pii.rs | Словарь замен ПДн (pii_dictionary.json), нормализация/нумерация маркеров [ФИО_1]/[ФАМИЛИЯ_1]/[EMAIL_1]/[ТЕЛЕФОН_1], предупреждения об остатках email/телефона |
| pii.rs (redaction) | extract_pii_from_llm (маркеры/список) + redact_pii_in_original: детерминированная замена в исходном тексте с сохранением всех строк, регулярки телефона/email/произнесённого email, словарь |
| engine.rs | Session, Phase, CommitState, Segment, worker, live-запись, streaming_worker_loop для GigaAM |
| glossary.rs | glossary.json v2, CRUD, импорт/экспорт, компиляция |
| phonetic.rs | Токенизация, числа, транслитерация, fuzzy, replacements, rollback |
| speakers.rs | SpeakerBook, слоты SPEAKER_XX, сайдкары архивов, применение имён |
| diarize.rs | sherpa-onnx offline diarization, парсинг, speaker_chunks, live refine |
| batch.rs | FIFO-очередь файлов, ffmpeg, диаризация, STT, SRT |
| postprocess.rs | Стадийная обработка run_stage/run_engine: чанки для локального refine и PII, выбор входа choose_stage_input, маркеры/словарь ПДн, full_transcript, to_srt |
| prompts.rs | Шаблоны .md, встроенные refine/protocol/pii, переменные {{transcript}}, {{glossary}}, {{date}} |
| export.rs | Экспорт .md/.txt/.srt |
| models.rs | Каталог моделей, скачивание curl, SHA-256, BYO-сканирование |
| ipc.rs | JSON-команды UI, Ctx, bootstrap, save_config |
| webui.rs | HTTP-сервер UI, /logo.png, поиск Edge/Chrome |
| main.rs | Bootstrap, single-instance/window, --server-only/--headless |

### 3.1. Запуск
AppRoot::from_exe → ensure_layout → sanitizer::sanitize → загрузка config.toml/glossary → Session → webui::start → печать PROTOFON_UI=http://127.0.0.1:<port>/ → запуск Edge/Chrome --app с профилем <APP_ROOT>/cache/webview → ожидание window_closed.

### 3.2. Захват аудио
- audio::start(source): mic (eCapture), loopback (eRender + AUDCLNT_STREAMFLAGS_LOOPBACK), both.
- Запрашивается 16 кГц mono PCM16 с AUTOCONVERTPCM | SRC_DEFAULT_QUALITY.
- AudioSink::push пишет кольцо, RMS/peak, счётчик frames и (если активно) WAV tmp/live_recording.wav.
- is_speech — RMS-детектор по vad_threshold.
- Известное ограничение стенда: WASAPI loopback давал нулевой поток; микрофонный путь проверен.

### 3.3. Context & Commit Engine
CommitState { samples_processed, tail, chunk_index, last_flush_ms, pending_audio, overlap }.
- Для GigaAM worker работает потоково: PCM в памяти (без WAV), окно ≤12 с, декод каждые ~0.45 с на CUDA / ~0.9 с на CPU, энергогейт, tokens+timestamps → слова, LiveCommitter (lag 0.9 с, force 20 с), пауза 0.7 с финализирует фразу.
- Остальные движки и облачный STT: worker читает кольцо, накапливает chunk_ms, при речи вызывает process_chunk (tmp/chunk.wav -> STT).
- Draft — гипотеза текущего чанка; committed — Segment со статусом final.
- take_tail(text, tail_chars) ограничивает текстовый хвост по границе слова и передаётся в SttRequest.tail.
- Segment: id, start_ms, end_ms, raw, refined, replacements, status, speaker_id, speaker.
- Дозапись: при наличии сегментов/активного архива start продолжает таймлайн от max(end_ms), recording_base_segments хранит границу новых сегментов; stop перезаписывает тот же .txt, дописывает новые raw-строки в .refined.txt (если есть), .protocol.txt не меняет до повторного «Составить протокол»; повторная обработка идёт по полному тексту (raw или refined); диаризация refine_session_range обрабатывает только новые сегменты с учётом offset.

### 3.4. STT
trait SttEngine { name, supports_hotwords, supports_dual_head, transcribe, transcribe_pcm, live_step_ms, unload }.
- SherpaEngine: постоянный sherpa-onnx-offline-websocket-server.exe; --tokens, --encoder/--decoder/--joiner или --model, --language=ru, --num-threads (до 16), --provider=cpu|cuda; на CUDA — fp32 encoder + greedy_search, на CPU — int8 + modified_beam_search.
- В engines/sherpa развёрнута официальная CUDA 12 сборка sherpa-onnx v2.0.4 + onnxruntime_providers_cuda.dll + cublas64_12/cublasLt64_12/cudart64_12/cudnn*64_9; provider=cuda выбирается при наличии этих DLL.
- ws_transcribe_parsed: протокол [rate i32][samples.len()*4 i32][f32 samples] кадрами по 10240 байт; ответ JSON содержит text/tokens/timestamps; transcribe_pcm работает без WAV-файла.
- CloudSttEngine: curl -F file=@wav -F model=... <url>, ожидает JSON {"text": ...}.
- GigaAM supports_dual_head() == true; parse_sherpa_text берёт последнюю содержательную строку stdout.
- STT progress: 10% валидация, 40→95% плавно обновляется в ensure_server_with_progress по времени ожидания готовности, 97% create, 100% готово; кнопка «Загрузка STT… N%» со спиннером, state опрашивается каждые 250 мс во время загрузки.

### 3.5. Диаризация спикеров
- Diarizer::from_config ищет engines/sherpa/sherpa-onnx-offline-speaker-diarization.exe; модели — <models>/speakers/wespeaker_en_voxceleb_CAM++_LM.onnx и <models>/speakers/pyannote-segmentation-3.0/model.int8.onnx (или model.onnx).
- Модели и входной WAV stage-ятся в engines/sherpa/speaker_stage; используется GetShortPathNameW для ASCII/коротких путей.
- CLI: --segmentation.pyannote-model, --embedding.model, --clustering.cluster-threshold (0.75) или --clustering.num-clusters, --min-duration-on=0.3, --min-duration-off=0.4, --segmentation.num-threads, --embedding.num-threads, --segmentation.pyannote-window-shift-ratio (0.15), --print-args=false.
- Парсинг строк «start -- end speaker_XX»; speaker_XX нумеруются по первому появлению; соседние сегменты одного спикера склеиваются при паузе <= 250–300 мс.
- Batch: speaker_chunks группирует соседние интервалы одного спикера (не пересекая смену голоса) в куски до chunk_ms.
- Live: после stop refine_session читает tmp/live_recording.wav; сегменты с одним спикером получают speaker_id, смешанные режутся на непересекающиеся интервалы по границам диаризации и перераспознаются STT по отдельности.
- Без CLI/моделей включается fallback «один спикер»; в лог stderr пишется [speaker] live diarization refined/failed.
- Модели и CLI — внешние зависимости, лицензии/атрибуция — в docs--PROTOFON/docs-archive/uat/v2v3v4/ATTRIBUTION.md.

### 3.6. Глоссарий и фонетика
- glossary.json v2: version, terms[{id, canonical, aliases[], enabled, threshold?, }], settings{threshold, normalize_numbers, ignore_spaces, highlight_replacements, use_espeak, espeak_path}.
- Глобальный порог по умолчанию 0.82; индивидуальный порог термина перекрывает глобальный. Порог — минимальное сходство фонетического ключа (0..1): выше — строже/меньше ложных замен.
- glossary.txt мигрирует в glossary.json; импорт/экспорт .json/.csv/.txt.
- Пайплайн: токенизация с char-offset, n-граммы 1..5, нормализация чисел/гибридов, RU/EN-транслитерация, фонетическое схлопывание, fuzzy (взвешенный Левенштейн + Jaro-Winkler), порог, защиты от пересечения пунктуации/предлогов, жадный выбор длинной n-граммы.
- Raw не меняется; Refined = normalize_text(raw); replacements {start,end,from,to,term_id,score}; rollback кликом удаляет замену и пересобирает Refined; reapply пересчитывает все реплики и активный архив.
- Опциональный espeak-ng G2P включается настройкой use_espeak + espeak_path.
- Производительность: ~1.14 мс на 100-словном чанке (50 терминов, 500 итераций).

### 3.7. Слоты и имена спикеров
- SpeakerBook: 8 слотов SPEAKER_01..SPEAKER_08, add_slot расширяет.
- Новая запись и новый batch стартуют с пустыми именами; глобальный speakers.json не подмешивается. Пустое имя отображается как «Спикер N».
- Сессия: set_speaker_book применяет имена по speaker_id ко всем сегментам. Ввод имени в UI заменяет подпись во всём таймлайне.
- Архив: <archive>.speakers.json; rename/delete архива перемещает/удаляет сайдкар. При переименовании в архиве rewrite_archive_speaker заменяет «] СтароеИмя: » на новое в raw/refined/protocol.
- API: speakers_list {archive?}, speakers_rename {id,name,archive?}, speakers_add_slot {archive?}.

### 3.8. LLM и постобработка
trait LlmEngine { name, generate, unload }.
- Локально: LlamaServerEngine -> llama-server.exe --model <gguf> --host 127.0.0.1 --port <llm_server_port> --ctx-size <llm_ctx_size> --parallel 1 --gpu-layers <llm_gpu_layers> --no-warmup --jinja --reasoning off [--sleep-idle-seconds N]; чат POST /v1/chat/completions.
- llm_server status: stopped | loading | ready | sleeping | error | cloud; progress 0..100; loading читается через атомарные LOADING/PROGRESS без блокировки мьютекса SERVER, шкала 10→92% по ожидаемой длительности загрузки (от размера модели), 95→100 после warm; кнопка «Загрузка LLM… N%» со спиннером.
- Облачно: OpenAiCompatEngine -> curl.exe -sS --max-time 300 -X POST ... --data-binary @- <base_url>/chat/completions; тело через stdin, ответ choices[0].message.content; ошибки API возвращаются текстом.
- Кнопка «Загрузить LLM» всегда доступна: llm::local_stage_model выбирает локальную модель первого локального этапа (Refine → Protocol → PII); llm_load/llm_warm/prewarm/status работают через него, warm_llm останавливает STT-сервер для освобождения VRAM, run_stage останавливает STT-сервер перед локальным этапом. Если все этапы облачные — llm_load возвращает ok «Облачная LLM не требует загрузки».
- postprocess::run_stage/run_engine: атомарный захват Phase::PostProcessing (параллельные этапы и запуск записи в этот момент отклоняются), unload STT, выбор шаблона, подстановка {{transcript}}/{{glossary}}/{{date}}, стадийный вызов LLM (чанки для локального refine/PII, один вызов для cloud refine/protocol), очистка markdown-заборов, сохранение refined/protocol атомарной записью (tmp+rename); после ответа Phase::Idle. PII-этап: LLM по чанкам возвращает только извлечённые ПДн, затем pii::redact_pii_in_original переносит маркеры на исходный текст (строки не теряются). UI «LLM-текст» и refined-вид архива парсят строки [mm:ss] Спикер: в те же карточки .seg, что raw; протокол остаётся markdown.
- UI вкладки: «Сырой текст» (raw) → «Формализованный» (refine/.refined.txt или нормализованный raw) → «Обезличенный» (PII/.anonymized.txt) → «Протокол встречи»; в сохранённых архивах те же 4 вкладки (archive_read отдаёт raw/refined/llm/protocol). Кнопка «Обезличить» пишет .anonymized.txt и не затирает .refined.txt; повторная формализация удаляет устаревший .anonymized.txt. Имена спикеров из слотов применяются во всех трёх текстовых вкладках (сырой/формализованный/обезличенный) и в архиве. PII-этап: LLM извлекает ПДн, redact_pii_in_original сохраняет строки. Кнопки действий идут в порядке «Формализовать текст → Обезличить → Составить протокол встречи»; в «Сохранённых транскрибациях» эти три кнопки размещены вертикально (.action-col) в том же порядке сверху вниз; правая колонка .archive-bar/.action-col с минимальными отступами от границ панели (padding 6px 9px, gap 4px).
- Готовые шаблоны: refine («Литературная обработка текста»), protocol («Протокол встречи») и pii («Очистка персональных данных»); можно создавать свои .md, встроенные редактируются/сбрасываются, но не удаляются.
- Модели этапов: config.refine_model / protocol_model / pii_model; "" = как основная LLM (для PII — локальная основная), "cloud" = облачная (только refine/protocol; для PII запрещена), иначе путь к локальному GGUF. При смене модели локальный llama-server перезапускается (ensure_running сравнивает model и ctx_size).
- Чанки: локальный refine и PII режут текст на чанки (chunking::max_chars = max(500, llm_ctx_size * llm_chunk_ratio.clamp(0.05,0.9) * 2.0)); границы — строки/предложения/слова; перекрытие llm_chunk_overlap_chars передаётся как контекст и не входит в результат; облачный refine и protocol — один вызов; max_tokens чанка = clamp(len/2*1.5+128, 256, 4096).
- Пайплайн: 1) STT raw; 2) опционально refine (пишет .refined.txt и working_text); 3) опционально PII (читает актуальный рабочий текст, пишет .refined.txt и working_text); 4) протокол всегда читает актуальный .refined.txt/working_text (или raw, если этапов 2–3 не было), пишет .protocol.txt. working_text живёт в Session, копируется при rebuild_session, сбрасывается при начале новой записи (не resume), clear/stop/удалении активного архива; при обработке чужого архива не меняется; ошибка записи .refined.txt/.protocol.txt возвращается как ошибка, working_text обновляется только после успешного сохранения.
- PII: промпт pii.md + системный контракт [ФИО:...]/[ФАМИЛИЯ:...]/[EMAIL:...]/[ТЕЛЕФОН:...]; Rust-проход нормализует и нумерует маркеры сквозным образом (раздельно по категориям, резервируя явные [КАТЕГОРИЯ_N]), затем детерминированно применяет pii_dictionary.json (длинные фразы раньше, регистронезависимо, `\b` только с той стороны, где край слова — буква/цифра/`_`; без интерпретации $; маркеры [КАТЕГОРИЯ_ N] допускают пробелы вокруг `_`); остатки email/телефона ищутся вне канонических маркеров и возвращаются в warnings. PII всегда локальная; локальный сервер этапа запускается лениво через ensure_running.

### 3.9. Batch / файлы
- UI «Файлы / Очередь»: путь, добавить, старт, отмена, очистка, список задач, прогресс, «Открыть» архив.
- BatchState/BatchJob: FIFO, id, status queued/running/done/error/cancelled, progress, message, archive, srt, source, title; фондовый поток start_all.
- Форматы: wav/mp3/m4a/aac/ogg/opus/flac/wma; видео mp4/mkv/webm/mov/avi. Декодирование ffmpeg (engines/ffmpeg.exe или PATH) в tmp/batch_<id>/audio.wav (16 кГц mono PCM).
- Пайплайн: file -> ffmpeg -> diarization -> speaker_chunks -> SttEngine -> normalize_text -> Raw-архив + .refined.txt + .srt + .speakers.json.
- Отмена проверяется между чанками; очередь не переживает перезапуск; полный файл декодируется на диск; drag&drop, выбор дорожки, RDP/ProcessLoopback отсутствуют.

### 3.10. Экспорт
- .md: # title, _meta_, body; .txt: title + meta + body; .srt: HH:MM:SS,mmm --> HH:MM:SS,mmm, опционально «Спикер: текст».
- Кнопки записи: .md, .txt, .srt; архивы и протоколы экспортируются через pick_save_file/export.

### 3.11. Web UI
- Встроенный src/ui/index.html (include_str!), логотип — include_bytes!(docs--PROTOFON/Protofon logo orange.png), endpoint GET /logo.png.
- Дизайн-токены: bg-canvas #1d2021, bg-crust #17191a, bg-panel #282828, bg-surface #32302f, border #3c3836/#504945, text #ebdbb2, accent #fe8019/#fabd2f, danger #fb4934, шрифты Segoe UI / Cascadia Code.
- Экраны: Транскрибация, Сохранённые транскрибации, Файлы/Очередь, Словарь терминов, Промпты, Модели и настройки.
- Транскрибация: RAW/Refined/LLM/Протокол, подсветка замен и откат, слоты спикеров, «Глоссарий», экспорт .md/.txt/.srt, управление записью.
- Архивы: список, просмотр, вкладки, спикеры архива, rename/delete/export, LLM-обработка и протокол.
- Глоссарий: CRUD, пороги, песочница, импорт/экспорт; «?» и текстовое пояснение порога.
- Промпты: список и редактор; бейдж «встроенный/свой» в нижней строке карточки (id слева, бейдж справа).
- Настройки: несохранённые изменения -> модальный выбор «Сохранить / Уйти без сохранения / Отмена»; отдельные режимы STT и LLM; при cloud блок LLM disabled, при cloud STT блок STT disabled; панель спикеров (diarization, threshold, max speakers, window, модели); прогресс загрузки STT/LLM.
- Опрос state каждые 500 мс; обновление header кнопок и статусов.

## 4. Конфигурация (config.toml)

| Поле | По умолчанию | Назначение |
|---|---|---|
| models_dir | <APP_ROOT>/models | Папка моделей |
| exports_dir | <APP_ROOT>/exports | Экспорт |
| inference_mode | cpu | gpu / cpu / hybrid (legacy) |
| stt_inference_mode | cpu | Отдельный режим STT (пусто = inference_mode) |
| llm_inference_mode | cpu | Отдельный режим LLM (пусто = inference_mode) |
| audio_source | mic | mic / loopback / both |
| input_device | пусто | ID устройства |
| stt_engine | gigaam | gigaam / whisper / parakeet / vosk / cloud |
| stt_model_path | пусто | BYO-путь модели STT |
| whisper_model | medium | small / medium / large |
| cloud_stt_url/key/model | пусто | Облачный STT |
| llm_engine | local | local / cloud |
| llm_model_path | пусто | GGUF |
| llm_cloud_url/key/model | пусто | OpenAI-compatible |
| llm_gpu_layers | 0 | -ngl |
| engines_dir | <APP_ROOT>/engines | sherpa, llama, ffmpeg |
| chunk_ms | 4000 (типовой конфиг 8000) | Чанк STT для не-GigaAM/cloud; GigaAM live идёт потоково |
| overlap_ms | 400 | Перекрытие |
| vad_threshold | 0.001 | RMS-порог речи |
| tail_chars | 400 | Текстовый хвост |
| ring_ms | 60000 | Кольцевой буфер |
| live_refine | false | Live LLM-рефайн |
| hotwords_enabled | true | Hotwords |
| llm_server_port | 8898 | Порт llama-server |
| llm_idle_seconds | 60 | Сон при простое |
| llm_ctx_size | 8192 | Контекст llama-server |
| refine_model | пусто | "" = основная LLM, "cloud" = облачная, иначе путь к GGUF |
| protocol_model | пусто | "" = основная LLM, "cloud" = облачная, иначе путь к GGUF |
| pii_model | пусто | "" = основная локальная, иначе путь к GGUF; "cloud" запрещён |
| llm_chunk_ratio | 0.5 | Доля контекстного окна на чанк (0.05..0.9) |
| llm_chunk_overlap_chars | 300 | Перекрытие-контекст между чанками, символов |
| speaker_diarization | true | Автодиаризация live/batch |
| speaker_embedding_model | пусто | BYO embedding ONNX |
| speaker_segmentation_model | пусто | BYO pyannote ONNX |
| speaker_cluster_threshold | 0.75 | Порог кластеризации |
| speaker_max_speakers | 0 | 0 = авто; >0 = число |
| speaker_window_shift_ratio | 0.15 | Шаг окна pyannote |

## 5. API (POST /api)

Формат: {"cmd":"<команда>","args":{...}}. Ответ: JSON с ok; ошибки — {"ok":false,"error":"..."}.

| Команда | Аргументы | Результат |
|---|---|---|
| ping | — | pong |
| boot | — | app_root, state, config, glossary, glossary_settings, prompts, pii_dictionary, pii_dictionary_error, models_dir |
| state | — | LiveState + llm_server |
| dirs | — | exports_dir, models_dir, app_root |
| devices | — | mic[], render[] |
| start / pause / resume / stop | stop: name/title | управление записью; stop сохраняет архив и возвращает name |
| clear | — | остановить и очистить сессию |
| stt_load / stt_reset | — | загрузка/выгрузка STT, прогресс |
| llm_load / llm_reset | — | локальная LLM; для cloud llm_load — ok |
| llm_warm / llm_cooldown / llm_status | — | управление llama-server |
| save_config | поля Config | сохранить config.toml и пересобрать Session |
| glossary_list/add/update/remove/settings/test/reapply/rollback/import/export | см. ниже | CRUD, песочница, откат |
| speakers_list/rename/add_slot | archive?, id?, name? | слоты и имена |
| batch_add/list/start/cancel/clear | path, id | очередь файлов |
| archives_list/read/rename/delete | name, title | управление архивами |
| prompts_list/prompt_save/prompt_reset/prompt_delete | PromptTemplate/id | шаблоны (встроенные refine, protocol, pii) |
| postprocess | prompt_id, selection?, archive? | этап по prompt_id (refine/pii/protocol); результат {text, prompt_id, kind, warnings}; refine/pii пишут .refined.txt и working_text, protocol пишет .protocol.txt и читает актуальный рабочий текст |
| pii_dict_list/add/update/remove | from, to, enabled, id | словарь замен ПДн (pii_dictionary.json); возвращает entries |
| export | view, kind, format, text, path, archive, title | .md/.txt/.srt |
| models_catalog / model_download | url, name, target_subdir | модели |
| set_model_dir / set_stt_model / set_llm_model | path / engine | BYO |
| pick_folder / pick_file / pick_save_file | — / title, default_name, extension | диалоги |
| window_closed | — | завершение приложения |

Состояние LiveState: stt_loaded, stt_loading, stt_progress, phase, segments[], draft, live{"start_ms","end_ms","raw","refined","status","speaker","speaker_id"}|null, buffer_ms, buffer_capacity_ms, ram_mb, vram_mb, inference_mode, stt_engine, elapsed_ms, rms, error, speakers[]; state дополнительно содержит llm_server {state,port,model,detail,progress}. UI рисует live как пустую строку-заготовку и обновляет её на месте; во время записи state опрашивается каждые 250 мс.

Глоссарий API:
- glossary_list -> {terms, settings}
- glossary_add {canonical|term, aliases, threshold?, enabled?}
- glossary_update {id|canonical, canonical?, aliases?, threshold?, enabled?}
- glossary_remove {id|term}
- glossary_settings {threshold, normalize_numbers, ignore_spaces, highlight_replacements, use_espeak, espeak_path}
- glossary_test {text} -> {text, replacements}
- glossary_reapply -> {segments, archive_updated}
- glossary_rollback {segment_id,start,end} -> {segment}
- glossary_import {path}; glossary_export {path,format:json|csv|txt}

## 6. Форматы данных

### 6.1. Архив
transcriptions/<name>.txt:
    [00:00:00] Спикер 1: текст
    [00:00:04] Спикер 2: текст
Также <name>.refined.txt (формализованный), <name>.anonymized.txt (обезличенный), <name>.protocol.txt, <name>.srt, <name>.txt.speakers.json.

### 6.2. Слоты спикеров
{
  "slots": [
    {"id": "SPEAKER_01", "name": ""},
    {"id": "SPEAKER_02", "name": "Иван"}
  ]
}

### 6.3. Глоссарий (glossary.json)
{
  "version": 2,
  "terms": [{"id": "protofon", "canonical": "PROTOFON", "aliases": ["прото фон"], "enabled": true, "threshold": 0.82}],
  "settings": {"threshold": 0.82, "normalize_numbers": true, "ignore_spaces": true, "highlight_replacements": true, "use_espeak": false, "espeak_path": ""}
}

### 6.4. SRT
    1
    00:00:00,385 --> 00:00:04,030
    Спикер 1: текст

### 6.5. Шаблоны
prompts/<id>.md; переменные {{transcript}}, {{glossary}}, {{date}}. Встроенные id: refine, protocol, pii.

### 6.6. Словарь замен ПДн (pii_dictionary.json)
{
  "version": 1,
  "entries": [{"id": "sekret", "from": "Секрет", "to": "[СКРЫТО]", "enabled": true}]
}

## 7. Производительность и железо

- 60-секундный файл ru_book_mix_rec_0055.flac: batch с диаризацией ~23 с; STT ~10–13 с, диаризация ~4–9 с (int8 + window 0.15 + 4 потока на i3-9100F).
- Без диаризации STT заметно быстрее; отключается настройкой speaker_diarization.
- STT GPU: развёрнута CUDA 12 сборка sherpa-onnx v2.0.4; на GTX 1660 SUPER GigaAM v4 декодирует 4 с за ~0.5 с, 12 с за ~0.4 с (websocket ~0.2–0.3 с), загрузка recognizer ~17–20 с; CPU-fallback — int8 encoder, шаг ~0.9 с.
- Локальная LLM использует GPU-слои (--gpu-layers); облачная LLM GPU не требует.
- RAM/VRAM отображаются в статусе; VRAM через nvidia-smi (кэш 2 с), RAM — K32GetProcessMemoryInfo.

## 8. Сборка, установка, релиз

Стенд: rust-lld + crt_compat.lib + ucrtbase.lib + cpp_shim.obj (.cargo/config.toml, tools/rust-shim/).

    $env:CARGO_HOME='D:/AI/Rust/.cargo'; $env:RUSTUP_HOME='D:/AI/Rust/.rustup'
    $env:Path='D:/AI/Rust/.cargo/bin;'+$env:Path
    cd D:/AI/PROTOFON
    cargo test
    cargo build --release
    Copy-Item target/release/protofon.exe . -Force
    Copy-Item target/release/protofon.exe dist/payload/protofon.exe -Force

Компоненты:
- setup.exe (bin setup): argv[1] — каталог установки, --silent; копирует payload/, создаёт cache/tmp/logs/exports/models/prompts.
- protofon.exe — основной бинарник; dist/payload/protofon.exe — payload установщика.
- assets/protofon.ico / protofon_orange.ico / protofon_brand.ico — многоразмерные DIB-иконки (16–256 px) из docs--PROTOFON/Protofon logo orange.png; ярлык C:/Users/balin/Desktop/PROTOFON.lnk указывает на D:/AI/PROTOFON/protofon.exe и IconLocation D:/AI/PROTOFON/assets/protofon_brand.ico,0; иконка окна/панели задач задаётся из assets/protofon.ico.
- Setup.exe под последний срез не пересобирался.

## 9. Тестирование и UAT

- cargo test: 80 passed, 0 failed, 5 ignored (ignored — реальные STT/GPU PCM/запись/live-стриминг).
- v2: phonetic_perf_under_2ms (~1.14 мс), API smoke 4 замены, UI песочница/откат; живой микрофон «один эс → 1С».
- v3: ручные имена, сайдкары; диаризация DER spike 13.7% rec_0055, 16.9% rec_0460, 5.0% rec_0012; runtime batch 60 с — 2 спикера, 7/9 реплик.
- v4: batch glossary_phrase + SRT; UI очередь; очередь/progress.
- round 11: пустые имена, live refine, cloud LLM protocol 88 КБ — ok 20 с, UI unsaved modal, separate modes, prompt badges, threshold tooltip, orange logo; скриншоты в docs--PROTOFON/docs-archive/uat/v2v3v4/final/.
- Отчёты: docs--PROTOFON/docs-archive/uat/v2v3v4/{v2,v3,v4,final}; план — docs-archive/IMPLEMENTATION_PLAN_V2_V3_V4.md.

## 10. Известные ограничения и roadmap

- Акустическая диаризация требует внешний sherpa CLI и модели; live-запись хранится WAV до stop (компромисс).
- Старые архивы без аудио нельзя переразметить по спикерам; нужна повторная обработка исходного файла.
- Batch: полный WAV на диске, очередь в памяти, отмена после текущего чанка, без drag&drop/выбора дорожки/потокового демультиплексирования.
- RDP: ProcessLoopback, StereoSplitRdp, VirtualCableRouting, анти-эхо — не реализованы.
- SourceSplit (раздельные Mic/Loopback), AcousticHeuristic, OfflineRefinement, voices.bin, merge/filter/статистика спикеров — следующие этапы.
- Loopback на тестовом стенде давал rms=0; микрофонный путь проверен.
- GPU STT требует наличия CUDA/cuDNN DLL в engines/sherpa и CUDA-сборки sherpa-onnx (развёрнута в рабочем каталоге; в инсталлятор runtime-файлы не входят).

## 11. Лицензии и внешние зависимости

- PROTOFON — MIT.
- Внешние: GigaAM v4 (MIT), Whisper (MIT), Parakeet (CC-BY-4.0), Vosk (Apache-2.0), sherpa-onnx (Apache-2.0), llama.cpp (MIT), ffmpeg (LGPL/GPL по сборке), модели спикеров WeSpeaker/pyannote (см. ATTRIBUTION.md).
- Модели, sherpa CLI, ffmpeg и llama-server не входят в репозиторий и инсталлятор; пользователь предоставляет их отдельно.

## 12. Диагностика

- Логи: logs/protofon.log; stderr процессов sherpa/llama скрыт, ошибки возвращаются в API/UI.
- Live-диаризация пишет в stderr [speaker] live diarization refined N / failed: причина; проверять engines/sherpa/speaker_stage и пути моделей.
- Ошибка «Сначала нажмите Загрузить LLM» при cloud не возникает; если возникла — проверить config.toml llm_engine=cloud.
- Ошибка контекста LLM: увеличить llm_ctx_size для локальной модели или переключиться на облачную.
- PII: ошибка «Очистка ПДн доступна только локальной моделью» — выбрать локальный GGUF в «Модели этапов» (облачная модель для ПДн запрещена).
- Чанки: если локальная LLM не укладывается в контекст — уменьшить llm_chunk_ratio или llm_chunk_overlap_chars / увеличить llm_ctx_size; при смене модели между этапами llama-server перезапускается, это нормально.
- STT не стартует: проверить путь модели STT, engines/sherpa/sherpa-onnx-offline-websocket-server.exe, порт/логи.
- Очистка: clear останавливает запись; tmp/live_recording.wav удаляется после stop; batch tmp удаляется после задачи.

## 13. Карта файлов

src/*.rs — модули из таблицы раздела 3; src/ui/index.html — UI со встроенным SVG-набором фирменных иконок и логотипом 42 px в шапке; src/ui/logo.png не используется (логотип в docs--PROTOFON); assets/protofon.ico — иконка; scripts/uat/* — API/UAT-скрипты и фикстуры; docs--PROTOFON/* — документация, ТЗ, логотипы, архив UAT; docs--PROTOFON/docs-archive/uat/v2v3v4/* — доказательства UAT; config.toml/glossary.json/speakers.json/transcriptions/tmp/logs/exports — runtime-состояние (в .gitignore).

## 13a. Слоты спикеров

Стартовый набор — 4 слота (SPEAKER_01…SPEAKER_04). Пользователь добавляет дополнительные кнопкой «+ слот». При загрузке пустые слоты сверх четырёх обрезаются; именованные слоты сохраняются.

## 13b. Рендеринг протокола встречи (Markdown)

Просмотрщик «Протокол встречи» (вкладка записи и вкладка архива) рендерит Markdown в HTML функцией renderMarkdown в src/ui/index.html: заголовки h1–h6, таблицы (| … | с разделителем |---|), списки ul/ol, blockquote, fenced code, горизонтальные линии, inline-форматирование (bold/italic/strike/inline code/ссылки/изображения). Ввод экранируется (esc), ссылки только http(s)/mailto, таблицы оборачиваются в прокручиваемый контейнер. UAT: docs-archive/uat/v2v3v4/final/ui_protocol_markdown.png, ui_protocol_table.png.

## 14. Краткая история среза

- 2026-12-27: v2, имена слотов, диаризация live/batch, batch/SRT, cloud LLM, раздельные режимы, unsaved modal, progress, новые логотипы/иконка; коммит 53b67db; бинарник F48A...; 32 теста.
- 2026-12-28: v5 — очистка ПДн локальной LLM (чанки, нумерованные маркеры, отдельный словарь замен), выбор модели по этапам, чанкованный локальный refine, протокол по актуальному рабочему тексту; UI-панели в «Моделях и настройках» и кнопки «Очистить ПДн»; 65 тестов.
