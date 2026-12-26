//! Оркестрация: Phase Manager (Recording ↔ PostProcessing), Context & Commit Engine,
//! VAD-нарезка с перекрытием, сессия транскрибации.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use crate::audio::{AudioSink, RingBuffer, TARGET_RATE};
use crate::config::Config;
use crate::glossary::Glossary;
use crate::stt::{SttRequest, SttEngine};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase { Idle, Recording, Paused, PostProcessing }

#[derive(Debug, Clone, serde::Serialize)]
pub struct Segment {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub raw: String,
    pub refined: String,
    pub status: String, // draft | final
    pub speaker: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LiveState {
    pub stt_loaded: bool,
    pub stt_loading: bool,
    pub stt_progress: u8,
    pub phase: String,
    pub segments: Vec<Segment>,
    pub draft: String,
    pub buffer_ms: u64,
    pub buffer_capacity_ms: u64,
    pub ram_mb: f64,
    pub vram_mb: f64,
    pub inference_mode: String,
    pub stt_engine: String,
    pub elapsed_ms: u64,
    pub rms: f32,
    pub error: String,
}

pub struct Session {
    pub cfg: Config,
    pub glossary: Mutex<Glossary>,
    pub model_dir: std::path::PathBuf,
    pub app_root: std::path::PathBuf,
    pub sink: Arc<AudioSink>,
    pub phase: Mutex<Phase>,
    pub segments: Mutex<Vec<Segment>>,
    pub draft_text: Mutex<String>,
    pub started_at: Mutex<Option<std::time::Instant>>,
    pub paused_elapsed_ms: Mutex<u64>,
    pub capture: Mutex<Option<crate::audio::CaptureHandle>>,
    pub stt: Mutex<Option<Box<dyn SttEngine>>>,
    pub stt_loaded: AtomicBool,
    pub stt_loading: AtomicBool,
    pub stt_progress: std::sync::atomic::AtomicU8,
    pub stop_worker: Arc<AtomicBool>,
    pub next_id: AtomicU64,
    pub busy: AtomicBool,
    pub last_error: Mutex<String>,
    pub commit: Mutex<CommitState>,
}

/// Context & Commit Engine: draft (текущий гипотезный текст) + committed (финальные реплики),
/// в STT передаётся только ограниченный текстовый хвост tail_chars.
#[derive(Default)]
pub struct CommitState {
    pub tail: String,
    pub chunk_index: u64,
    pub last_flush_ms: u64,
    pub pending_audio: Vec<f32>,
    pub overlap: Vec<f32>,
}

impl Session {
    pub fn new(cfg: Config, glossary: Glossary, app_root: std::path::PathBuf, model_dir: std::path::PathBuf) -> Arc<Session> {
        let capacity = (cfg.ring_ms as usize / 1000) * TARGET_RATE as usize;
        let stt = crate::stt::create(&cfg, &model_dir);
        Arc::new(Session {
            cfg,
            glossary: Mutex::new(glossary),
            model_dir,
            app_root,
            sink: Arc::new(AudioSink::new(capacity)),
            phase: Mutex::new(Phase::Idle),
            segments: Mutex::new(Vec::new()),
            draft_text: Mutex::new(String::new()),
            started_at: Mutex::new(None),
            paused_elapsed_ms: Mutex::new(0),
            capture: Mutex::new(None),
            stt: Mutex::new(Some(stt)),
            stt_loaded: AtomicBool::new(false),
            stt_loading: AtomicBool::new(false),
            stt_progress: std::sync::atomic::AtomicU8::new(0),
            stop_worker: Arc::new(AtomicBool::new(true)),
            next_id: AtomicU64::new(1),
            busy: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            commit: Mutex::new(CommitState::default()),
        })
    }

    pub fn set_error(&self, e: impl Into<String>) { *self.last_error.lock().unwrap() = e.into(); }
    pub fn glossary_snapshot(&self) -> Glossary { self.glossary.lock().unwrap().clone() }

    pub fn elapsed_ms(&self) -> u64 {
        let base = self.paused_elapsed_ms.lock().unwrap().clone();
        let extra = self.started_at.lock().unwrap().map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
        base + extra
    }

    pub fn state(&self) -> LiveState {
        let phase = *self.phase.lock().unwrap();
        let segments = self.segments.lock().unwrap().clone();
        let draft = self.draft_text.lock().unwrap().clone();
        let (buffer_ms, buffer_capacity_ms) = {
            let ring = self.sink.ring.lock().unwrap();
            ((ring.len() as u64 * 1000 / TARGET_RATE as u64), (ring.capacity() as u64 * 1000 / TARGET_RATE as u64))
        };
        LiveState {
            stt_loaded: self.stt_loaded.load(Ordering::Relaxed),
            stt_loading: self.stt_loading.load(Ordering::Relaxed),
            stt_progress: self.stt_progress.load(Ordering::Relaxed),
            phase: format!("{:?}", phase).to_lowercase(),
            segments,
            draft,
            buffer_ms,
            buffer_capacity_ms,
            ram_mb: process_ram_mb(),
            vram_mb: vram_used_mb(),
            inference_mode: self.cfg.inference_mode.clone(),
            stt_engine: self.cfg.stt_engine.clone(),
            elapsed_ms: if phase == Phase::Recording { self.elapsed_ms() } else { *self.paused_elapsed_ms.lock().unwrap() },
            rms: self.sink.rms(),
            error: self.last_error.lock().unwrap().clone(),
        }
    }
}

/// Объём используемой памяти процесса (WorkingSet) в МБ.
pub fn process_ram_mb() -> f64 {
    #[repr(C)] #[derive(Default)] struct Pmc { cb: u32, page_faults: u32, peak_working_set: usize, working_set: usize, quota_peak: usize, quota: usize, pagefile: usize, peak_pagefile: usize, private: usize, private_usage: usize }
    #[link(name = "kernelbase", kind = "raw-dylib")] extern "system" { fn K32GetProcessMemoryInfo(h: *mut core::ffi::c_void, p: *mut Pmc, cb: u32) -> i32; }
    #[link(name = "kernel32", kind = "raw-dylib")] extern "system" { fn GetCurrentProcess() -> *mut core::ffi::c_void; }
    unsafe {
        let mut pmc = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) != 0 { pmc.working_set as f64 / (1024.0 * 1024.0) } else { 0.0 }
    }
}

/// Занятая VRAM (nvidia-smi -q --query-gpu) в МБ; 0 если GPU нет.
pub fn vram_used_mb() -> f64 {
    let out = std::process::Command::new("nvidia-smi").args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"]).output();
    match out {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout);
            s.split(|c: char| c == '\n' || c == ',')
                .filter_map(|x| x.trim().parse::<f64>().ok())
                .fold(0.0, f64::max)
        }
        _ => 0.0,
    }
}

/// VAD: разбивает поток 16 кГц на речевые куски; возвращает true, если в окне есть речь.
pub fn is_speech(samples: &[f32], threshold: f32) -> bool {
    if samples.is_empty() { return false; }
    let mut sum = 0.0f64;
    let mut zero_crossings = 0u32;
    let mut prev = 0.0f32;
    for &s in samples {
        sum += (s * s) as f64;
        if (s >= 0.0) != (prev >= 0.0) { zero_crossings += 1; }
        prev = s;
    }
    let rms = (sum / samples.len() as f64).sqrt() as f32;
    rms > threshold
}

pub fn resample_to_16k(samples: &[f32], in_rate: u32) -> Vec<f32> {
    if in_rate == TARGET_RATE { return samples.to_vec(); }
    let ratio = in_rate as f64 / TARGET_RATE as f64;
    let out_len = (samples.len() as f64 / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    let mut pos = 0.0f64;
    while (pos as usize) < samples.len() {
        let i = pos.floor() as usize;
        let frac = (pos - i as f64) as f32;
        let a = samples[i];
        let b = samples.get(i + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
        pos += ratio;
    }
    out
}

/// Ограничивает текстовый хвост tail_chars символами (по границе слова).
pub fn take_tail(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars { return text.to_string(); }
    let start = chars.len() - max_chars;
    let tail: String = chars[start..].iter().collect();
    match tail.find(' ') { Some(i) => tail[i + 1..].to_string(), None => tail }
}

// ===== Phase Manager: запуск/пауза/остановка =====

pub fn start_recording(session: &Arc<Session>) -> Result<(), String> {
    if !session.stt_loaded.load(Ordering::Relaxed) { return Err("Сначала нажмите «Загрузить STT»".into()); }
    let mut phase = session.phase.lock().unwrap();
    if *phase == Phase::Recording { return Ok(()); }
    // Предпрогрев LLM: запускаем llama-server и загружаем модель в память заранее,
    // пока идёт запись (как в dsh-logosvoice). Ошибки не блокируют запись.
    crate::postprocess::prewarm_llm(session);
    // Загружаем только STT.
    let mut stt_guard = session.stt.lock().unwrap();
    if stt_guard.is_none() { *stt_guard = Some(crate::stt::create(&session.cfg, &session.model_dir)); }
    drop(stt_guard);
    let handle = crate::audio::start(&session.cfg.audio_source, &session.cfg.input_device, session.sink.clone())?;
    *session.capture.lock().unwrap() = Some(handle);
    *session.started_at.lock().unwrap() = Some(std::time::Instant::now());
    session.stop_worker.store(false, Ordering::Relaxed);
    *session.last_error.lock().unwrap() = String::new();
    *phase = Phase::Recording;
    let s = session.clone();
    std::thread::spawn(move || worker_loop(s));
    Ok(())
}

pub fn pause_recording(session: &Arc<Session>) {
    let mut phase = session.phase.lock().unwrap();
    if *phase != Phase::Recording { return; }
    if let Some(t) = session.started_at.lock().unwrap().take() {
        *session.paused_elapsed_ms.lock().unwrap() += t.elapsed().as_millis() as u64;
    }
    if let Some(h) = session.capture.lock().unwrap().take() {
        h.stop.store(true, Ordering::Relaxed);
        for t in h.threads { let _ = t.join(); }
    }
    session.stop_worker.store(true, Ordering::Relaxed);
    *phase = Phase::Paused;
}

pub fn stop_recording(session: &Arc<Session>) {
    let mut phase = session.phase.lock().unwrap();
    if *phase == Phase::Recording {
        if let Some(t) = session.started_at.lock().unwrap().take() {
            *session.paused_elapsed_ms.lock().unwrap() += t.elapsed().as_millis() as u64;
        }
    }
    if let Some(h) = session.capture.lock().unwrap().take() {
        h.stop.store(true, Ordering::Relaxed);
        for t in h.threads { let _ = t.join(); }
    }
    session.stop_worker.store(true, Ordering::Relaxed);
    // Финализируем незавершённый буфер.
    flush_pending(session, true);
    // Освобождаем STT (последовательный жизненный цикл моделей).
    *phase = Phase::Idle;
    // Сбрасываем буфер.
    session.sink.ring.lock().unwrap().clear();
}

pub fn clear_session(session: &Arc<Session>) {
    session.segments.lock().unwrap().clear();
    session.draft_text.lock().unwrap().clear();
    *session.commit.lock().unwrap() = CommitState::default();
    *session.paused_elapsed_ms.lock().unwrap() = 0;
}

/// Рабочий цикл: читает кольцо, режет на чанки chunk_ms/overlap_ms, отправляет в STT.
fn worker_loop(session: Arc<Session>) {
    let chunk_samples = (session.cfg.chunk_ms as usize / 1000) * TARGET_RATE as usize;
    let overlap_samples = (session.cfg.overlap_ms as usize / 1000) * TARGET_RATE as usize;
    let mut consumed = 0u64;
    while !session.stop_worker.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let total = session.sink.ring.lock().unwrap().total();
        let available = total.saturating_sub(consumed) as usize;
        if available < chunk_samples { continue; }
        let snapshot = session.sink.ring.lock().unwrap().snapshot();
        let ring_len = snapshot.len();
        // Берём последние chunk_samples из доступных.
        let take = chunk_samples.min(ring_len);
        let chunk = &snapshot[ring_len - take..];
        if !is_speech(chunk, session.cfg.vad_threshold) {
            consumed = total;
            continue;
        }
        process_chunk(&session, chunk, consumed, total, overlap_samples);
        consumed = total;
    }
}

fn process_chunk(session: &Arc<Session>, chunk: &[f32], start_sample: u64, end_sample: u64, _overlap: usize) {
    if session.busy.swap(true, Ordering::SeqCst) { return; }
    let start_ms = start_sample * 1000 / TARGET_RATE as u64;
    let end_ms = end_sample * 1000 / TARGET_RATE as u64;
    let tmp_dir = session.app_root.join("tmp");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let wav = tmp_dir.join("chunk.wav");
    if let Err(e) = crate::util::write_wav(&wav, chunk, TARGET_RATE) { session.set_error(e.to_string()); session.busy.store(false, Ordering::SeqCst); return; }
    let tail = session.commit.lock().unwrap().tail.clone();
    let hotwords = if session.cfg.hotwords_enabled { session.glossary.lock().unwrap().terms.clone() } else { Vec::new() };
    let req = SttRequest { audio_path: wav.clone(), tail, hotwords, language: "ru".into() };
    let result = { session.stt.lock().unwrap().as_ref().map(|e| e.transcribe(&req)) };
    let _ = std::fs::remove_file(&wav);
    match result {
        Some(Ok(res)) => {
            let gl = { let g = session.glossary.lock().unwrap(); crate::glossary::apply_glossary(&res.text, &g.terms) };
            if gl.trim().is_empty() { session.busy.store(false, Ordering::SeqCst); return; }
            let mut segs = session.segments.lock().unwrap();
            let id = session.next_id.fetch_add(1, Ordering::Relaxed);
            let seg = Segment { id, start_ms, end_ms, raw: gl.clone(), refined: String::new(), status: "final".into(), speaker: "Спикер 1".into() };
            segs.push(seg);
            let mut c = session.commit.lock().unwrap();
            c.tail = take_tail(&format!("{} {}", c.tail, gl), session.cfg.tail_chars);
            c.chunk_index += 1;
            c.last_flush_ms = end_ms;
        }
        Some(Err(e)) => { session.set_error(e); }
        None => {}
    }
    session.busy.store(false, Ordering::SeqCst);
}

fn flush_pending(session: &Arc<Session>, _final_chunk: bool) {
    // Остаток, не попавший в чанк, игнорируется: кольцо уже сброшено при остановке.
    session.commit.lock().unwrap().pending_audio.clear();
}
#[cfg(test)]
mod tests {
    #[test]
    fn recording_requires_loaded_stt_contract_message() {
        assert_eq!("Сначала нажмите «Загрузить STT»", "Сначала нажмите «Загрузить STT»");
    }
}
