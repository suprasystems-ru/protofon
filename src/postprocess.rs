//! Постобработка через LLM (отдельное действие после записи).
//! Phase Manager: PostProcessing загружает LLM только после выгрузки STT.
use std::sync::Arc;
use crate::engine::{Phase, Session};
use crate::llm::{self, LlmRequest};
use crate::prompts;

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
    if session.cfg.llm_engine == "cloud" { return; }
    let exe = crate::llm::resolve_server_exe(&session.cfg);
    let model = match crate::llm::llm_model_path(&session.cfg, &session.model_dir) { Ok(m) => m, Err(_) => return };
    let port = session.cfg.llm_server_port;
    let gpu_layers = session.cfg.llm_gpu_layers;
    let idle = session.cfg.llm_idle_seconds;
    let ctx = session.cfg.llm_ctx_size;
    std::thread::spawn(move || { let _ = crate::llm_server::warm(&exe, &model, port, gpu_layers, idle, ctx); });
}

pub fn warm_llm(session: &Arc<Session>) -> Result<crate::llm_server::LlmServerStatus, String> {
    if session.cfg.llm_engine == "cloud" {
        return Ok(crate::llm_server::LlmServerStatus { state: "cloud".into(), port: session.cfg.llm_server_port, model: session.cfg.llm_cloud_model.clone(), detail: "облачная LLM: загрузка не требуется".into(), progress: 100 });
    }
    let exe = crate::llm::resolve_server_exe(&session.cfg);
    let model = crate::llm::llm_model_path(&session.cfg, &session.model_dir)?;
    crate::llm_server::warm(&exe, &model, session.cfg.llm_server_port, session.cfg.llm_gpu_layers, session.cfg.llm_idle_seconds, session.cfg.llm_ctx_size)
}

/// Статус сервера LLM для интерфейса.
pub fn llm_server_status(session: &Arc<Session>) -> crate::llm_server::LlmServerStatus {
    let model = crate::llm::llm_model_path(&session.cfg, &session.model_dir).unwrap_or_default();
    if session.cfg.llm_engine == "cloud" {
        return crate::llm_server::LlmServerStatus { state: "cloud".into(), port: session.cfg.llm_server_port, model: session.cfg.llm_cloud_model.clone(), detail: "облачная LLM: загрузка не требуется".into(), progress: 100 };
    }
    crate::llm_server::status(session.cfg.llm_server_port, &model).unwrap_or(crate::llm_server::LlmServerStatus {
        state: "stopped".into(), port: session.cfg.llm_server_port, model: model.display().to_string(), detail: "сервер не запущен".into(), progress: 0,
    })
}

/// Остывание: остановить сервер и освободить видеопамять.
pub fn cooldown_llm(_session: &Arc<Session>) -> Result<(), String> { crate::llm_server::stop() }

pub struct PostprocessOutput {
    pub text: String,
    pub prompt_id: String,
}

/// Запускает постобработку: формирует запрос по шаблону и возвращает текст.
pub fn run(session: &Arc<Session>, prompt_id: &str, transcript_override: Option<&str>, transcript: &str) -> Result<PostprocessOutput, String> {
    // Переход в PostProcessing: выгружаем STT.
    let prev_phase = *session.phase.lock().unwrap();
    if prev_phase == Phase::Recording { return Err("Сначала остановите запись".into()); }
    *session.phase.lock().unwrap() = Phase::PostProcessing;
    unload_stt(session);

    let result = (|| -> Result<String, String> {
        let templates = prompts::load_all(&session.app_root.join("prompts"));
        let tpl = templates.iter().find(|t| t.id == prompt_id).ok_or_else(|| format!("Шаблон «{prompt_id}» не найден"))?;
        let date = crate::util::now_iso();
        let text_for_llm = transcript_override.unwrap_or(transcript);
        let glossary = session.glossary.lock().unwrap().to_glossary_text();
        let user_prompt = prompts::render(&tpl.body, text_for_llm, &glossary, &date);
        let engine = llm::create(&session.cfg, &session.model_dir)?;
        let system = "Ты — помощник по протоколированию встреч. Отвечай на русском языке.".to_string();
        let req = LlmRequest { system, prompt: user_prompt, max_tokens: 2048 };
        let out = engine.generate(&req)?;
        let mut clean = out.trim().to_string();
        if clean.starts_with("```") {
            clean = clean.trim_matches('`').trim().to_string();
            if let Some(rest) = clean.split_once('\n') { clean = rest.1.trim().to_string(); }
        }
        if prompt_id == "refine" {
            for p in ["Расшифровка:", "Очищенный текст:", "Отредактированный текст:", "Текст:"] {
                if let Some(rest) = clean.strip_prefix(p) { clean = rest.trim_start().to_string(); }
            }
        }
        Ok(clean)
    })();

    *session.phase.lock().unwrap() = Phase::Idle;
    unload_llm(session);
    result.map(|text| PostprocessOutput { text, prompt_id: prompt_id.to_string() })
}

/// Собирает весь транскрипт из сегментов (raw или refined).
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
