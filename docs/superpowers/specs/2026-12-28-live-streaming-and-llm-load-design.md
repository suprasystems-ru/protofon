# Live-стриминг STT и доступность LLM — дизайн

Дата: 2026-12-28. Статус: одобрено пользователем в чате.

## Задача
1. Переименовать кнопку «Обработать текст LLM» → «Формализовать текст» (запись и архив).
2. Вернуть кнопку «Загрузить LLM» независимо от основной LLM; учитывать локальные модели этапов (refine/protocol/PII). Сделать кнопки обработки доступными при облачной основной LLM.
3. Ускорить live-транскрибацию как в ClickFlow и показывать новый фрагмент как пустой элемент, наполняющийся текстом в реальном времени.

## Диагноз
- `config.toml`: `chunk_ms = 8000`; `src/stt.rs` выбирает fp32 `encoder.onnx` и CPU-сборку sherpa; каждый чанк пишется в `tmp/chunk.wav`; UI опрашивает состояние раз в 1 с и не рисует `draft`.
- ClickFlow использует ту же GigaAM-v4 через `sherpa-onnx v2.0.4` CUDA: 250 мс кадры, скользящее окно до 12 с, декод каждые 0.5 с, `tokens+timestamps` → слова, `LiveCommitter` (lag 0.9 с, tolerance 0.15 с, tail_guard 0.25 с, force 20 с).
- Замеры на этой машине: ClickFlow HTTP 4 с — 0.49 с, 12 с — 0.39 с; официальная sherpa v2.0.4 CUDA 12 сборка (GigaAM-v4, fp32, greedy): CLI 4 с — 0.495 с, 12 с — 0.424 с; websocket-сервер 4 с — 0.33 с, 12 с — 0.22 с; ответ JSON содержит `tokens`/`timestamps`. Загрузка recognizer ~17–19 с.
- Протокол sherpa WS: `[rate i32][samples.len()*4 i32][f32 samples]`, payload кадрами по 10240 байт.

## Решения
### LLM (bounded)
- В `llm.rs` добавить резолвер `local_stage_model(cfg, models_dir) -> Result<Option<PathBuf>, String>`: перебирает этапы Refine → Protocol → PII через `resolve_stage`; возвращает первый локальный путь, иначе `None` (все облачные), либо первую ошибку, если локальных путей нет.
- `postprocess::warm_llm/prewarm_llm/llm_server_status` используют этот резолвер, а не только `cfg.llm_engine`. `llm_load`/`llm_warm` в `ipc.rs` — через `warm_llm`.
- UI: `btnLoadLlm` всегда видна; статус/подпись берутся из `st.llm_server`; кнопки обработки зависят только от фазы и наличия текста.

### Live-стриминг (архитектурный)
- Runtime: заменить содержимое `engines/sherpa` на официальную сборку `sherpa-onnx v2.0.4 CUDA 12` (+ CUDA 12/cuDNN 9 DLL: cublas64_12, cublasLt64_12, cudart64_12, cudnn*64_9). `provider_for` уже выбирает `cuda` при наличии `onnxruntime_providers_cuda.dll`.
- `src/stt.rs`: `SttResult` получает `tokens: Vec<String>` и `timestamps: Vec<f32>`; `ws_transcribe_json` возвращает их из JSON; `SttEngine::transcribe_pcm(&[f32], language)` (default Err; SherpaEngine реализует); при `provider=cpu` выбирать `*.int8.onnx`, при `cuda` — fp32; для GigaAM greedy_search.
- Новый модуль `src/live.rs`: `words_from_tokens`, `LiveCommitter` (порт ClickFlow), `LiveConfig` (GPU step 450 мс, CPU 900 мс; window 12 с; lag 0.9 с; force 20 с; silence 700 мс). Чистые функции покрываются unit-тестами.
- `src/engine.rs`: `LiveState.live: Option<LiveDraft>`, `Session.live: Mutex<Option<LiveDraft>>`, `Session.worker_running: AtomicBool`. Для `stt_engine == "gigaam"` worker использует потоковый цикл: накопление PCM в памяти (без WAV), энергогейт (порог VAD / max amp), декод окна через `transcribe_pcm`, группировка токенов в слова, коммит стабильных слов. Черновик создаётся пустым при начале речи и обновляется текстом; на паузе/стопе/лимите фразы черновик фиксируется как финальный сегмент (`normalize_text`, replacements) и очищается. Другие движки и cloud STT используют прежний чанковый цикл.
- UI: рендер `st.live` после финальных сегментов как `.seg.live` (пустой текст допустим), обновление на месте; опрос `state` каждые 250 мс во время записи (в покое 1 с).

## Ограничения и края
- Пауза/стоп: дождаться завершения потокового worker, финализировать черновик, очистить live; при возобновлении начать новый черновик.
- При наличии локальной LLM и GPU STT учитывать VRAM: `postprocess::unload_stt` останавливает STT-сервер (`stt::stop_server`), освобождая GPU; при следующей записи сервер поднимется автоматически.
- Облачный STT не становится потоковым; для не-GigaAM локальных движков сохраняется прежний путь.
- Если CUDA недоступна/выбран CPU — потоковый режим работает медленнее (int8, шаг ~0.9 с).

## Проверка
- Unit: words_from_tokens, LiveCommitter (кейсы ClickFlow), окно/энергогейт/live-черновик, резолвер локальных моделей LLM.
- `cargo test`, синтаксис JS UI, ручной smoke с GigaAM (вебсокет + микрофон/файл), release-сборка и деплой `dist/protofon.exe`.
