# Live-стриминг GigaAM и доступность LLM — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (or subagent-driven-development). Steps use checkbox (`- [ ]`) syntax.

**Goal:** Сделать live-транскрибацию GigaAM быстрой (ClickFlow-подобной) с пустой строкой-заготовкой и наполнением текстом, вернуть «Загрузить LLM» с учётом локальных моделей этапов и переименовать кнопку в «Формализовать текст».

**Architecture:** GPU-сборка sherpa-onnx v2.0.4 CUDA + потоковый PCM-декодер в Rust (rolling window, tokens/timestamps, LiveCommitter) + live-черновик в состоянии и UI. LLM-часть — резолвер локальной модели этапа для warm/status/load и правки UI.

**Tech Stack:** Rust (serde_json, std::net/WebSocket), sherpa-onnx CUDA 12, ванильный JS/HTML UI.

**Spec:** docs/superpowers/specs/2026-12-28-live-streaming-and-llm-load-design.md

## Global Constraints
- Не менять облачный STT и поведение архивов/SRT.
- Все изменения — внутри D:\AI\PROTOFON; engines/ — внешние runtime-файлы.
- После правок: `cargo test` зелёный, UI JS валиден, обновлены FULL_TECH_DOC/ADR, собран и задеплоен `dist/protofon.exe`.

## Файлы
- Modify: `src/llm.rs`, `src/postprocess.rs`, `src/ipc.rs`, `src/ui/index.html`
- Modify: `src/stt.rs`, `src/engine.rs`
- Create: `src/live.rs`
- Runtime: `engines/sherpa` (v2.0.4 CUDA 12 + CUDA DLL).
- Docs: FULL_TECH_DOC.md, docs/superpowers/specs/..., docs/superpowers/plans/...

## Task 1: LLM-резолвер и кнопка «Загрузить LLM»
**Files:** `src/llm.rs`, `src/postprocess.rs`, `src/ipc.rs`, `src/ui/index.html`
**Interfaces:** `llm::local_stage_model(cfg, models_dir) -> Result<Option<PathBuf>, String>`; `postprocess::{warm_llm,prewarm_llm,llm_server_status}` используют его.
- [ ] Тест в `src/llm.rs`: main cloud + PII локальная (llm_model_path задан) → резолвер возвращает путь PII/локальной модели; main cloud + все этапы cloud невозможно (PII) → ошибка; main local → путь main.
- [ ] Реализовать резолвер через `resolve_stage` для Refine, Protocol, Pii; кэшировать не нужно.
- [ ] Обновить `postprocess::{prewarm_llm,warm_llm,llm_server_status}`: локальный путь этапа → warm/status; None → cloud; Err → stopped/error detail.
- [ ] `ipc.rs`: `llm_load`/`llm_warm` через `warm_llm` без раннего `llm_engine=="cloud"`.
- [ ] UI: заменить «Обработать текст LLM» → «Формализовать текст» (2 места); `updateHeaderButtons` не скрывает `btnLoadLlm` в cloud; текст/статус из `llm_server`; `updateSettingsAvailability` не пишет «локальная модель не требуется» при наличии локальных этапов.
- [ ] `cargo test`, node --check извлечённого JS, commit.

## Task 2: GPU runtime и PCM-протокол STT
**Files:** `engines/sherpa/*`, `src/stt.rs`
- [ ] Развернуть в `engines/sherpa` файлы `bin` из `tmp/sherpa-cuda12/...`: exes + DLL (onnxruntime*, providers*), плюс CUDA 12 DLL из venv (cublas64_12, cublasLt64_12, cudart64_12, cudnn*64_9). Сохранить `stt_stage`.
- [ ] `stt.rs`: `SttResult { text, engine, tokens, timestamps }`; `ws_transcribe_json(port, samples)` парсит JSON (text/tokens/timestamps); `SherpaEngine::transcribe` использует его; `transcribe_pcm` в трейте (default Err) + реализация для SherpaEngine; cloud возвращает прежний текст.
- [ ] `prepare`: при provider==cuda выбирать fp32 encoder/decoder/joiner и `--decoding-method=greedy_search`; при cpu — int8 первым и `modified_beam_search` (совместимо с прежними тестами).
- [ ] Прогнать unit-тесты и ручной websocket-замер (4 с ≤ 1 с). Commit.

## Task 3: `src/live.rs` — слова, LiveCommitter, конфиг
**Files:** `src/live.rs`
- [ ] Тесты: порт `test_stream_commit.py` (коммит по горизонту, без дублей, small shift, tail guard, force, empty, window_start, force при >20 с, step, reset) + `words_from_tokens` (пробелы, пунктуация, оценка конца последнего слова).
- [ ] Реализовать `Word { start, end, text }` (абсолютные секунды), `words_from_tokens(tokens, timestamps, window_start, duration)`, `LiveCommitter` (методы `should_decode`, `window_start`, `accept`, `pending`, `reset`, поле `committed_until`), `LiveConfig::for_provider("cuda"|"cpu")`.
- [ ] `cargo test live::`, commit.

## Task 4: Интеграция потокового worker и live-состояния
**Files:** `src/engine.rs`, `src/stt.rs`
- [ ] `LiveDraft`/`LiveState.live`/`Session.live`/`Session.worker_running`; `clear_session` чистит live.
- [ ] `streaming_worker_loop` для `stt_engine=="gigaam"` (и локального STT): чтение новых сэмплов из ring, буфер ≤24 с, энергогейт, декод окна по `step_ms`, `accept`, обновление `live` (создаётся пустым при речи; raw = слова фразы + pending; refined через `normalize_text`), финализация на паузе (silence 700 мс), stop, force 20 с; финальный сегмент через `normalize_text`, push в segments.
- [ ] `stop_recording`/`pause_recording`: для стриминга дождаться worker_running=false (worker сам финализирует), не запускать legacy-остаток `process_chunk`; `start_recording` ставит worker_running=true.
- [ ] `postprocess::unload_stt` вызывает `stt::stop_server()` (освобождение VRAM), не ломая повторный старт STT.
- [ ] Тест: сценарий с fake-декодером/буфером — появление пустого live, наполнение, финализация на паузе/стопе; `cargo test`. Commit.

## Task 5: UI live-черновика и частый опрос
**Files:** `src/ui/index.html`
- [ ] `renderRecord`: включать `st.live` в сигнатуру; рендерить `.seg.live` (пустой txt допустим, статус «распознаётся»), refined-вид по `live.refined`; при пустых segs + live не показывать заглушку.
- [ ] Опрос состояния: дополнительный `setInterval(..., 250)` при `phase==="recording"`; в покое 1 с.
- [ ] Проверить JS (node --check), commit.

## Task 6: Проверка, документация, деплой
- [ ] `cargo test`; ручной smoke GigaAM GPU (файл/микрофон через websocket/Rust), замер времени до пустого live и интервала обновлений; проверить кнопки/LLM cloud+local stage.
- [ ] Обновить FULL_TECH_DOC, ADR; `cargo build --release`; деплой `dist/protofon.exe` + SHA256 (как в предыдущих релизах).
