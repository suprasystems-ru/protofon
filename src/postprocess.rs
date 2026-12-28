//! Постобработка через LLM (отдельное действие после записи).
//! Phase Manager: PostProcessing загружает LLM только после выгрузки STT.
use std::sync::Arc;
use crate::engine::{Phase, Session};
use crate::llm::{self, LlmRequest};
use crate::prompts;
use crate::chunking;

/// Выгружает локальный STT (вызывается при переходе в PostProcessing).
pub fn unload_stt(session: &Arc<Session>) {
    *session.stt.lock().unwrap() = None;
}

/// Освобождает локальную LLM (вызывается при возврате к записи).
pub fn unload_llm(_session: &Arc<Session>) {
    // Сервер llama-server живёт постоянно и сам уходит в сон по простою
    // (--sleep-idle-seconds), выгружая модель из видеопамяти.
}

/// Предпрогрев LLM: запускает llama-server и загружает модель в память.
pub fn prewarm_llm(session: &Arc<Session>) {
    let exe = crate::llm::resolve_server_exe(&session.cfg);
    let model = match crate::llm::local_stage_model(&session.cfg, &session.model_dir) { Ok(Some(m)) => m, _ => return };
    let port = session.cfg.llm_server_port;
    let gpu_layers = session.cfg.llm_gpu_layers;
    let idle = session.cfg.llm_idle_seconds;
    let ctx = session.cfg.llm_ctx_size;
    std::thread::spawn(move || { let _ = crate::llm_server::warm(&exe, &model, port, gpu_layers, idle, ctx); });
}

pub fn warm_llm(session: &Arc<Session>) -> Result<crate::llm_server::LlmServerStatus, String> {
    let exe = crate::llm::resolve_server_exe(&session.cfg);
    match crate::llm::local_stage_model(&session.cfg, &session.model_dir)? {
        Some(model) => {
            if *session.phase.lock().unwrap() != Phase::Recording { crate::stt::stop_server(); }
            crate::llm_server::warm(&exe, &model, session.cfg.llm_server_port, session.cfg.llm_gpu_layers, session.cfg.llm_idle_seconds, session.cfg.llm_ctx_size)
        },
        None => Ok(crate::llm_server::LlmServerStatus { state: "cloud".into(), port: session.cfg.llm_server_port, model: session.cfg.llm_cloud_model.clone(), detail: "облачная LLM: загрузка не требуется".into(), progress: 100 }),
    }
}

/// Статус сервера LLM для интерфейса.
pub fn llm_server_status(session: &Arc<Session>) -> crate::llm_server::LlmServerStatus {
    match crate::llm::local_stage_model(&session.cfg, &session.model_dir) {
        Ok(Some(model)) => crate::llm_server::status(session.cfg.llm_server_port, &model).unwrap_or(crate::llm_server::LlmServerStatus {
            state: "stopped".into(), port: session.cfg.llm_server_port, model: model.display().to_string(), detail: "сервер не запущен".into(), progress: 0,
        }),
        Ok(None) => crate::llm_server::LlmServerStatus { state: "cloud".into(), port: session.cfg.llm_server_port, model: session.cfg.llm_cloud_model.clone(), detail: "облачная LLM: загрузка не требуется".into(), progress: 100 },
        Err(e) => crate::llm_server::LlmServerStatus { state: "stopped".into(), port: session.cfg.llm_server_port, model: String::new(), detail: e, progress: 0 },
    }
}

/// Остывание: остановить сервер и освободить видеопамять.
pub fn cooldown_llm(_session: &Arc<Session>) -> Result<(), String> { crate::llm_server::stop() }

pub struct PostprocessOutput {
    pub text: String,
    pub prompt_id: String,
    pub warnings: Vec<String>,
}

const PROTOCOL_SYSTEM: &str = "Ты — помощник по протоколированию встреч. Отвечай на русском языке.";
const PII_SYSTEM: &str = "Ты — детектор персональных данных. Не переписывай и не сокращай текст. Верни только список найденных персональных данных, по одному значению на строку, в формате: ФИО: значение / ФАМИЛИЯ: значение / EMAIL: значение / ТЕЛЕФОН: значение. Если персональных данных нет — верни пустой ответ. Ничего не придумывай.";

pub fn stage_for_prompt(prompt_id: &str) -> llm::Stage {
    match prompt_id {
        "protocol" => llm::Stage::Protocol,
        "pii" => llm::Stage::Pii,
        _ => llm::Stage::Refine,
    }
}

pub fn choose_stage_input(stage: llm::Stage, selection: Option<&str>, raw: &str, formalized: Option<&str>, anonymized: Option<&str>, working: Option<&str>) -> String {
    if let Some(sel) = selection { return sel.to_string(); }
    match stage {
        llm::Stage::Refine => raw.to_string(),
        llm::Stage::Pii => {
            if let Some(f) = formalized { f.to_string() }
            else if let Some(w) = working { w.to_string() }
            else { raw.to_string() }
        },
        llm::Stage::Protocol => {
            if let Some(a) = anonymized { a.to_string() }
            else if let Some(f) = formalized { f.to_string() }
            else if let Some(w) = working { w.to_string() }
            else { raw.to_string() }
        },
    }
}

fn max_tokens_for(body: &str) -> u32 {
    let tokens = body.chars().count() as f32 / chunking::CHARS_PER_TOKEN;
    (tokens * 1.5 + 128.0).round().clamp(256.0, 4096.0) as u32
}

pub fn clean_llm_output(raw: &str, prompt_id: &str) -> String {
    let mut clean = raw.trim().to_string();
    if clean.starts_with("```") {
        clean = clean.trim_matches('`').trim().to_string();
        if let Some(rest) = clean.split_once('\n') { clean = rest.1.trim().to_string(); }
    }
    let prefixes: &[&str] = if prompt_id == "pii" {
        &["Обработанный текст:", "Очищенный текст:", "Текст:"]
    } else if prompt_id == "refine" {
        &["Расшифровка:", "Очищенный текст:", "Отредактированный текст:", "Текст:"]
    } else { &[] };
    for p in prefixes {
        if let Some(rest) = clean.strip_prefix(p) { clean = rest.trim_start().to_string(); }
    }
    clean
}

fn rendered_chunk_prompt(template: &str, body: &str, context: &str, glossary: &str, date: &str) -> String {
    let base = crate::prompts::render(template, body, glossary, date);
    if context.trim().is_empty() { base } else {
        format!("Контекст предыдущего фрагмента (только для связности, НЕ включай его в ответ):\n{context}\n\n{base}")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_engine(
    prompt_id: &str,
    input: &str,
    template_body: &str,
    glossary: &str,
    date: &str,
    engine: &dyn llm::LlmEngine,
    local: bool,
    ctx_size: u32,
    chunk_ratio: f32,
    chunk_overlap_chars: usize,
    dict: &crate::pii::PiiDictionary,
) -> Result<PostprocessOutput, String> {
    let stage = stage_for_prompt(prompt_id);
    let system = if stage == llm::Stage::Pii { PII_SYSTEM } else { PROTOCOL_SYSTEM };
    if stage == llm::Stage::Pii {
        let max_chars = chunking::max_chars(ctx_size, chunk_ratio);
        let chunks = chunking::chunk_text(input, max_chars, chunk_overlap_chars);
        if chunks.is_empty() { return Err("Нет текста для обработки".into()); }
        let total = chunks.len();
        let mut extracted: Vec<(String, String)> = Vec::new();
        for (idx, ch) in chunks.iter().enumerate() {
            let prompt = rendered_chunk_prompt(template_body, &ch.body, &ch.context, glossary, date);
            let req = LlmRequest { system: system.to_string(), prompt, max_tokens: max_tokens_for(&ch.body) };
            let raw = engine.generate(&req).map_err(|e| format!("Ошибка LLM на чанке {} из {}: {e}", idx + 1, total))?;
            let clean = clean_llm_output(&raw, prompt_id);
            for (cat, val) in crate::pii::extract_pii_from_llm(&clean) {
                if !extracted.iter().any(|(c, v): &(String, String)| c == &cat && v.eq_ignore_ascii_case(&val)) { extracted.push((cat, val)); }
            }
        }
        let (text, warnings) = crate::pii::redact_pii_in_original(input, &extracted, dict);
        return Ok(PostprocessOutput { text, prompt_id: prompt_id.to_string(), warnings });
    }
    let chunked = match stage {
        llm::Stage::Pii => true,
        llm::Stage::Refine => local,
        llm::Stage::Protocol => false,
    };
    let mut text = if chunked {
        let max_chars = chunking::max_chars(ctx_size, chunk_ratio);
        let chunks = chunking::chunk_text(input, max_chars, chunk_overlap_chars);
        if chunks.is_empty() { return Err("Нет текста для обработки".into()); }
        let total = chunks.len();
        let mut out = String::new();
        for (idx, ch) in chunks.iter().enumerate() {
            let prompt = rendered_chunk_prompt(template_body, &ch.body, &ch.context, glossary, date);
            let req = LlmRequest { system: system.to_string(), prompt, max_tokens: max_tokens_for(&ch.body) };
            let raw = engine.generate(&req).map_err(|e| format!("Ошибка LLM на чанке {} из {}: {e}", idx + 1, total))?;
            out.push_str(&clean_llm_output(&raw, prompt_id));
            if idx + 1 < total { out.push_str(&ch.join_with_next); }
        }
        out
    } else {
        let prompt = crate::prompts::render(template_body, input, glossary, date);
        let max_tokens = if stage == llm::Stage::Protocol { 2048 } else { max_tokens_for(input) };
        let req = LlmRequest { system: system.to_string(), prompt, max_tokens };
        let raw = engine.generate(&req)?;
        clean_llm_output(&raw, prompt_id)
    };
    let warnings = Vec::new();
    Ok(PostprocessOutput { text, prompt_id: prompt_id.to_string(), warnings })
}

/// Атомарно занимает фазу PostProcessing: параллельные этапы отклоняются.
fn begin_stage(session: &Arc<Session>) -> Result<(), String> {
    let mut phase = session.phase.lock().unwrap();
    if *phase == Phase::Recording { return Err("Сначала остановите запись".into()); }
    if *phase == Phase::PostProcessing { return Err("Дождитесь завершения текущей обработки".into()); }
    *phase = Phase::PostProcessing;
    Ok(())
}

pub fn run_stage(session: &Arc<Session>, prompt_id: &str, input: &str) -> Result<PostprocessOutput, String> {
    begin_stage(session)?;
    unload_stt(session);
    if crate::llm::resolve_stage(&session.cfg, &session.model_dir, stage_for_prompt(prompt_id)).map(|m| m.is_local()).unwrap_or(false) {
        crate::stt::stop_server();
    }
    let result = (|| -> Result<PostprocessOutput, String> {
        let templates = prompts::load_all(&session.app_root.join("prompts"));
        let tpl = templates.iter().find(|t| t.id == prompt_id).ok_or_else(|| format!("Шаблон «{prompt_id}» не найден"))?;
        let stage = stage_for_prompt(prompt_id);
        let (engine, local) = llm::create_for_stage(&session.cfg, &session.model_dir, stage)?;
        let glossary = session.glossary.lock().unwrap().to_glossary_text();
        let dict = if stage == llm::Stage::Pii { crate::pii::PiiDictionary::load(&session.app_root)? } else { crate::pii::PiiDictionary::default() };
        let date = crate::util::now_iso();
        run_engine(prompt_id, input, &tpl.body, &glossary, &date, engine.as_ref(), local, session.cfg.llm_ctx_size, session.cfg.llm_chunk_ratio, session.cfg.llm_chunk_overlap_chars, &dict)
    })();
    *session.phase.lock().unwrap() = Phase::Idle;
    unload_llm(session);
    result
}

pub fn run(session: &Arc<Session>, prompt_id: &str, transcript_override: Option<&str>, transcript: &str) -> Result<PostprocessOutput, String> {
    let input = transcript_override.unwrap_or(transcript);
    run_stage(session, prompt_id, input)
}

/// Собирает весь транскрипт из сегментов (raw или refined).
pub fn format_raw_segments(segments: &[crate::engine::Segment]) -> String {
    let mut out = String::new();
    for s in segments {
        if !out.is_empty() { out.push('\n'); }
        out.push_str(&format!("[{}] {}: {}", crate::util::fmt_hms(s.start_ms), s.speaker, s.raw));
    }
    out
}

pub fn full_transcript(session: &Arc<Session>, view: &str) -> String {
    let segs = session.segments.lock().unwrap();
    let mut out = String::new();
    for s in segs.iter() {
        let text = if view == "refined" && !s.refined.is_empty() { &s.refined } else { &s.raw };
        if !out.is_empty() { out.push('\n'); }
        out.push_str(&format!("[{}] {}: {}", crate::util::fmt_hms(s.start_ms), s.speaker, text));
    }
    out
}

fn srt_time(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms / 60_000) % 60;
    let s = (ms / 1000) % 60;
    let milli = ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{milli:03}")
}

/// Экспорт сегментов в SRT (v4): таймкоды и, по желанию, метка спикера.
pub fn to_srt(session: &Arc<Session>, view: &str, include_speaker: bool) -> String {
    let segs = session.segments.lock().unwrap();
    let mut out = String::new();
    let mut idx = 1usize;
    for s in segs.iter() {
        let text = if view == "refined" && !s.refined.is_empty() { &s.refined } else { &s.raw };
        if text.trim().is_empty() { continue; }
        let start = s.start_ms;
        let end = s.end_ms.max(start + 1);
        out.push_str(&format!("{idx}\n{} --> {}\n", srt_time(start), srt_time(end)));
        if include_speaker && !s.speaker.trim().is_empty() {
            out.push_str(&format!("{}: {}\n\n", s.speaker.trim(), text.trim()));
        } else {
            out.push_str(&format!("{}\n\n", text.trim()));
        }
        idx += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeEngine {
        calls: Arc<Mutex<Vec<LlmRequest>>>,
        reply: Box<dyn Fn(&LlmRequest) -> String + Send + Sync>,
    }
    impl llm::LlmEngine for FakeEngine {
        fn name(&self) -> &str { "fake" }
        fn generate(&self, req: &LlmRequest) -> Result<String, String> {
            self.calls.lock().unwrap().push(req.clone());
            Ok((self.reply)(req))
        }
    }
    fn fake(calls: &Arc<Mutex<Vec<LlmRequest>>>, reply: impl Fn(&LlmRequest) -> String + Send + Sync + 'static) -> FakeEngine {
        FakeEngine { calls: calls.clone(), reply: Box::new(reply) }
    }

    #[test]
    fn local_refine_splits_long_text_into_chunks() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "ОТВЕТ".to_string());
        let input = "строка\n".repeat(300);
        let out = run_engine("refine", &input, "{{transcript}}", "", "2026", &engine, true, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        assert!(calls.lock().unwrap().len() > 1);
        assert!(out.text.contains("ОТВЕТ"));
    }

    #[test]
    fn cloud_refine_and_protocol_are_single_calls() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "ОК".to_string());
        let input = "строка\n".repeat(300);
        run_engine("refine", &input, "{{transcript}}", "", "2026", &engine, false, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        run_engine("protocol", "АКТУАЛЬНЫЙ ТЕКСТ", "{{transcript}}", "", "2026", &engine, false, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        let calls_guard = calls.lock().unwrap();
        assert_eq!(calls_guard.len(), 2);
        assert!(calls_guard[1].prompt.contains("АКТУАЛЬНЫЙ ТЕКСТ"));
    }

    #[test]
    fn pii_runs_chunks_numbers_markers_and_applies_dictionary() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "ФИО: Иван Петров\nEMAIL: ivan@example.com".to_string());
        let mut dict = crate::pii::PiiDictionary::default();
        dict.add("секрет", "[СКРЫТО]", true).unwrap();
        let input = format!("{}Иван Петров звонил, почта ivan@example.com, секрет\n{}", "строка\n".repeat(150), "строка\n".repeat(150));
        let out = run_engine("pii", &input, "{{transcript}}", "", "2026", &engine, true, 1000, 0.5, 10, &dict).unwrap();
        assert!(calls.lock().unwrap().len() > 1);
        assert_eq!(out.text.matches("[ФИО_1]").count(), 1);
        assert!(out.text.contains("[EMAIL_1]"));
        assert!(out.text.contains("[СКРЫТО]"));
        assert_eq!(out.text.lines().count(), input.lines().count());
        assert!(out.text.contains("строка"));
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    #[test]
    fn choose_stage_input_prefers_latest_working_text() {
        assert_eq!(choose_stage_input(llm::Stage::Refine, None, "RAW", Some("REF"), Some("ANON"), Some("WORK")), "RAW");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, "RAW", Some("REF"), Some("ANON"), Some("WORK")), "ANON");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, "RAW", Some("REF"), None, Some("WORK")), "REF");
        assert_eq!(choose_stage_input(llm::Stage::Pii, None, "RAW", None, None, Some("WORK")), "WORK");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, "RAW", None, None, None), "RAW");
        assert_eq!(choose_stage_input(llm::Stage::Pii, Some("SEL"), "RAW", Some("REF"), Some("ANON"), None), "SEL");
    }

    #[test]
    fn refined_file_overwrite_is_seen_by_protocol_input() {
        let root = std::env::temp_dir().join(format!("protofon-stage-input-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let raw = "RAW";
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, None, None, None), "RAW");
        crate::engine::save_archive_processed(&root, "a.txt", "refined", "REFINE").unwrap();
        let refined = crate::engine::read_archive_processed(&root, "a.txt", "refined");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, refined.as_deref(), None, None), "REFINE");
        crate::engine::save_archive_processed(&root, "a.txt", "anonymized", "PII").unwrap();
        let anonymized = crate::engine::read_archive_processed(&root, "a.txt", "anonymized");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, refined.as_deref(), anonymized.as_deref(), None), "PII");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn clean_llm_output_strips_fences_and_prefixes() {
        assert_eq!(clean_llm_output("```text\nПривет\n```", "refine"), "Привет");
        assert_eq!(clean_llm_output("Очищенный текст: Привет", "pii"), "Привет");
    }

    #[test]
    fn stage_runs_are_serialized_by_phase() {
        let s = Session::new(crate::config::Config::default(), crate::glossary::Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        assert!(begin_stage(&s).is_ok());
        assert_eq!(*s.phase.lock().unwrap(), Phase::PostProcessing);
        assert!(begin_stage(&s).unwrap_err().contains("Дождитесь"));
        *s.phase.lock().unwrap() = Phase::Recording;
        assert!(begin_stage(&s).unwrap_err().contains("остановите"));
    }
}
