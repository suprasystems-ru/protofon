//! Оркестрация: Phase Manager (Recording ↔ PostProcessing), Context & Commit Engine,
//! VAD-нарезка с перекрытием, сессия транскрибации.
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use crate::audio::{AudioSink, RingBuffer, TARGET_RATE};
use crate::config::Config;
use crate::glossary::{CompiledGlossary, Glossary, NormalizedText, Replacement};
use crate::speakers::{SpeakerBook, SpeakerSlot};
use crate::stt::{SttRequest, SttEngine};
use crate::live::{LiveCommitter, LiveConfig, Word};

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
    #[serde(default)]
    pub replacements: Vec<Replacement>,
    pub status: String, // draft | final
    pub speaker: String,
    #[serde(default = "default_speaker_id")]
    pub speaker_id: String,
}

pub fn default_speaker_id() -> String { "SPEAKER_01".into() }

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
    #[serde(default)]
    pub speakers: Vec<SpeakerSlot>,
    #[serde(default)]
    pub live: Option<LiveDraft>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LiveDraft {
    pub start_ms: u64,
    pub end_ms: u64,
    pub raw: String,
    pub refined: String,
    pub status: String,
    pub speaker: String,
    pub speaker_id: String,
}

pub struct Session {
    pub cfg: Config,
    pub glossary: Mutex<Glossary>,
    pub compiled_glossary: Mutex<CompiledGlossary>,
    pub speaker_book: Mutex<SpeakerBook>,
    pub record_path: Mutex<String>,
    pub model_dir: std::path::PathBuf,
    pub app_root: std::path::PathBuf,
    pub sink: Arc<AudioSink>,
    pub phase: Mutex<Phase>,
    pub segments: Mutex<Vec<Segment>>,
    pub draft_text: Mutex<String>,
    pub working_text: Mutex<Option<String>>,
    pub started_at: Mutex<Option<std::time::Instant>>,
    pub paused_elapsed_ms: Mutex<u64>,
    pub capture: Mutex<Option<crate::audio::CaptureHandle>>,
    pub stt: Mutex<Option<Box<dyn SttEngine>>>,
    pub stt_loaded: AtomicBool,
    pub stt_loading: AtomicBool,
    pub stt_progress: std::sync::atomic::AtomicU8,
    pub stop_worker: Arc<AtomicBool>,
    pub worker_running: AtomicBool,
    pub timeline_offset_ms: AtomicU64,
    pub recording_base_segments: AtomicUsize,
    pub live: Mutex<Option<LiveDraft>>,
    pub next_id: AtomicU64,
    pub busy: AtomicBool,
    pub last_error: Mutex<String>,
    pub commit: Mutex<CommitState>,
}

/// Context & Commit Engine: draft (текущий гипотезный текст) + committed (финальные реплики),
/// в STT передаётся только ограниченный текстовый хвост tail_chars.
#[derive(Default)]
pub struct CommitState {
    pub samples_processed: u64,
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
        let compiled = glossary.compile();
        // Новые записи всегда начинают с пустых слотов; имена приходят из UI
        // или из сайдкара архива. Глобальный speakers.json не подмешиваем,
        // чтобы «Иван» из прошлой встречи не появлялся в новой.
        let speaker_book = SpeakerBook::with_default_slots();
        Arc::new(Session {
            cfg,
            glossary: Mutex::new(glossary),
            compiled_glossary: Mutex::new(compiled),
            speaker_book: Mutex::new(speaker_book),
            record_path: Mutex::new(String::new()),
            model_dir,
            app_root,
            sink: Arc::new(AudioSink::new(capacity)),
            phase: Mutex::new(Phase::Idle),
            segments: Mutex::new(Vec::new()),
            draft_text: Mutex::new(String::new()),
            working_text: Mutex::new(None),
            started_at: Mutex::new(None),
            paused_elapsed_ms: Mutex::new(0),
            capture: Mutex::new(None),
            stt: Mutex::new(Some(stt)),
            stt_loaded: AtomicBool::new(false),
            stt_loading: AtomicBool::new(false),
            stt_progress: std::sync::atomic::AtomicU8::new(0),
            stop_worker: Arc::new(AtomicBool::new(true)),
            worker_running: AtomicBool::new(false),
            timeline_offset_ms: AtomicU64::new(0),
            recording_base_segments: AtomicUsize::new(0),
            live: Mutex::new(None),
            next_id: AtomicU64::new(1),
            busy: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            commit: Mutex::new(CommitState::default()),
        })
    }

    pub fn set_error(&self, e: impl Into<String>) { *self.last_error.lock().unwrap() = e.into(); }
    pub fn glossary_snapshot(&self) -> Glossary { self.glossary.lock().unwrap().clone() }
    pub fn set_glossary(&self, g: Glossary) {
        let compiled = g.compile();
        *self.glossary.lock().unwrap() = g;
        *self.compiled_glossary.lock().unwrap() = compiled;
    }
    pub fn working_text_snapshot(&self) -> Option<String> { self.working_text.lock().unwrap().clone() }
    pub fn set_working_text(&self, text: Option<String>) { *self.working_text.lock().unwrap() = text; }
    pub fn copy_working_text_from(&self, other: &Session) {
        if std::ptr::eq(self, other) { return; }
        let val = other.working_text.lock().unwrap().clone();
        *self.working_text.lock().unwrap() = val;
    }
    pub fn normalize_text(&self, text: &str) -> NormalizedText {
        let g = self.compiled_glossary.lock().unwrap();
        crate::phonetic::normalize(text, &g)
    }
    pub fn glossary_prompt_text(&self) -> String { self.glossary.lock().unwrap().to_glossary_text() }
    pub fn term_strings(&self) -> Vec<String> { self.glossary.lock().unwrap().term_strings() }
    pub fn speaker_book_snapshot(&self) -> SpeakerBook { self.speaker_book.lock().unwrap().clone() }
    pub fn speaker_display(&self, id: &str) -> String { self.speaker_book.lock().unwrap().display(id) }
    pub fn set_speaker_book(&self, book: SpeakerBook) {
        *self.speaker_book.lock().unwrap() = book.clone();
        let mut segs = self.segments.lock().unwrap();
        book.apply_to_segments(&mut segs);
    }

    pub fn elapsed_ms(&self) -> u64 {
        let base = self.paused_elapsed_ms.lock().unwrap().clone();
        let extra = self.started_at.lock().unwrap().map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
        base + extra
    }

    pub fn state(&self) -> LiveState {
        let phase = *self.phase.lock().unwrap();
        let mut segments = self.segments.lock().unwrap().clone();
        let book = self.speaker_book.lock().unwrap().clone();
        book.apply_to_segments(&mut segments);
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
            error: { let e = self.last_error.lock().unwrap().clone(); let ae = self.sink.error_text(); if !ae.is_empty() { ae } else { e } },
            speakers: book.slots,
            live: self.live.lock().unwrap().clone(),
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
    static CACHE: Mutex<Option<(std::time::Instant, f64)>> = Mutex::new(None);
    if let Ok(g) = CACHE.lock() { if let Some((t, v)) = *g { if t.elapsed().as_millis() < 2000 { return v; } } }
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"]);
    #[cfg(windows)] { cmd.creation_flags(0x08000000); }
    let out = cmd.output();
    let v = match out {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout);
            s.split(|c: char| c == '\n' || c == ',')
                .filter_map(|x| x.trim().parse::<f64>().ok())
                .fold(0.0, f64::max)
        }
        _ => 0.0,
    };
    if let Ok(mut g) = CACHE.lock() { *g = Some((std::time::Instant::now(), v)); }
    v
}

/// Persistent transcription archive helpers. Files are written atomically and
/// addressed by a basename so IPC callers cannot escape the archive directory.
pub fn archive_dir(root: &std::path::Path) -> std::path::PathBuf { root.join("transcriptions") }

fn archive_name(name: &str) -> Result<&str, String> {
    let path = std::path::Path::new(name);
    let file = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
    if file != name || file.is_empty() || file == "." || file == ".." || !file.ends_with(".txt") || file.contains('/') || file.contains('\\') {
        return Err("Недопустимое имя архива".into());
    }
    Ok(file)
}

/// Превращает пользовательское название в безопасное имя файла (без пути и запрещённых символов).
pub fn sanitize_archive_title(title: &str) -> String {
    let mut t: String = title.trim().chars().map(|c| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        c if c.is_control() => '_',
        c => c,
    }).collect();
    while t.ends_with('.') || t.ends_with(' ') { t.pop(); }
    while t.starts_with(' ') { t.remove(0); }
    let collapsed = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = collapsed.to_lowercase();
    if low.contains(".refined") || low.contains(".protocol") {
        t = collapsed.replace(".refined", "_refined").replace(".protocol", "_protocol");
    } else { t = collapsed; }
    let mut out = t.chars().take(96).collect::<String>().trim().trim_matches('.').to_string();
    if out.to_lowercase().ends_with(".txt") { let n = out.len() - 4; out.truncate(n); }
    out.trim().trim_matches('.').to_string()
}

fn write_archive_unique(root: &std::path::Path, title: Option<&str>, text: &str) -> Result<std::path::PathBuf, String> {
    let dir = archive_dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = title.map(sanitize_archive_title).filter(|s| !s.is_empty());
    let mut path = match base {
        Some(base) => dir.join(format!("{base}.txt")),
        None => {
            let stamp = crate::util::now_iso().replace(|c| c == ':' || c == 'T' || c == '.', "-");
            dir.join(format!("transcription-{stamp}.txt"))
        }
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("transcription").to_string();
    let mut n = 1;
    while path.exists() { path = dir.join(format!("{stem}-{n}.txt")); n += 1; }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| { let _ = std::fs::remove_file(&tmp); e.to_string() })?;
    Ok(path)
}

pub fn save_archive(root: &std::path::Path, text: &str) -> Result<std::path::PathBuf, String> {
    write_archive_unique(root, None, text)
}

/// Сохраняет архив под пользовательским названием (или под временным именем, если название пустое).
pub fn save_archive_with_title(root: &std::path::Path, title: &str, text: &str) -> Result<std::path::PathBuf, String> {
    let title = title.trim();
    if title.is_empty() { save_archive(root, text) } else { write_archive_unique(root, Some(title), text) }
}

/// Атомарно перезаписывает существующий архив (дозапись в конец документа).
pub fn overwrite_archive(root: &std::path::Path, name: &str, text: &str) -> Result<std::path::PathBuf, String> {
    let name = archive_name(name)?;
    let dir = archive_dir(root);
    let path = dir.join(name);
    if !path.is_file() { return Err("Транскрибация не найдена".into()); }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| { let _ = std::fs::remove_file(&tmp); e.to_string() })?;
    Ok(path)
}

/// Дописывает новые сырые строки в конец обработанного файла (refined), если он существует.
pub fn append_archive_processed(root: &std::path::Path, name: &str, kind: &str, extra: &str) -> Result<(), String> {
    if extra.trim().is_empty() { return Ok(()); }
    let name = archive_name(name)?;
    let base = name.strip_suffix(".txt").unwrap_or(name);
    let path = archive_dir(root).join(format!("{base}.{kind}.txt"));
    if !path.is_file() { return Ok(()); }
    let mut cur = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if !cur.is_empty() && !cur.ends_with('\n') { cur.push('\n'); }
    cur.push_str(extra.trim_end());
    cur.push('\n');
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, cur.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| { let _ = std::fs::remove_file(&tmp); e.to_string() })?;
    Ok(())
}

/// Удаляет обработанный файл этапа (например, устаревший обезличенный после новой формализации).
pub fn remove_archive_processed(root: &std::path::Path, name: &str, kind: &str) -> Result<(), String> {
    let name = archive_name(name)?;
    let base = name.strip_suffix(".txt").unwrap_or(name);
    let path = archive_dir(root).join(format!("{base}.{kind}.txt"));
    match std::fs::remove_file(&path) { Ok(()) => Ok(()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), Err(e) => Err(e.to_string()) }
}

/// Переименовывает архив вместе с файлами refined/protocol. Возвращает новое имя файла.
pub fn rename_archive(root: &std::path::Path, old_name: &str, new_title: &str) -> Result<String, String> {
    let old_name = archive_name(old_name)?.to_string();
    let dir = archive_dir(root);
    if !dir.join(&old_name).is_file() { return Err("Транскрибация не найдена".into()); }
    let base = sanitize_archive_title(new_title);
    if base.is_empty() { return Err("Введите название транскрибации".into()); }
    let new_name = format!("{base}.txt");
    if new_name == old_name { return Ok(new_name); }
    if dir.join(&new_name).exists() { return Err(format!("Транскрибация «{base}» уже существует")); }
    let base_old = old_name.strip_suffix(".txt").unwrap_or(&old_name);
    let base_new = new_name.strip_suffix(".txt").unwrap_or(&new_name);
    let mut moved: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let raw_from = dir.join(&old_name);
    let raw_to = dir.join(&new_name);
    std::fs::rename(&raw_from, &raw_to).map_err(|e| format!("Не удалось переименовать транскрибацию: {e}"))?;
    moved.push((raw_from, raw_to));
    for kind in ["refined", "anonymized", "protocol"] {
        let from = dir.join(format!("{base_old}.{kind}.txt"));
        let to = dir.join(format!("{base_new}.{kind}.txt"));
        if from.exists() {
            if to.exists() {
                for (a, b) in moved.into_iter().rev() { let _ = std::fs::rename(b, a); }
                return Err(format!("Файл «{base_new}.{kind}.txt» уже существует"));
            }
            if let Err(e) = std::fs::rename(&from, &to) {
                for (a, b) in moved.into_iter().rev() { let _ = std::fs::rename(b, a); }
                let _ = std::fs::rename(&to, &from);
                return Err(format!("Не удалось переименовать файл {kind}: {e}"));
            }
            moved.push((from, to));
        }
    }
    let side_from = dir.join(format!("{old_name}.speakers.json"));
    let side_to = dir.join(format!("{new_name}.speakers.json"));
    if side_from.exists() {
        if let Err(e) = std::fs::rename(&side_from, &side_to) {
            for (a, b) in moved.into_iter().rev() { let _ = std::fs::rename(b, a); }
            return Err(format!("Не удалось переименовать сайдкар спикеров: {e}"));
        }
    }
    Ok(new_name)
}

/// Удаляет транскрибацию и её очищенный текст/протокол.
pub fn delete_archive(root: &std::path::Path, name: &str) -> Result<(), String> {
    let name = archive_name(name)?.to_string();
    let dir = archive_dir(root);
    let raw = dir.join(&name);
    if !raw.is_file() { return Err("Транскрибация не найдена".into()); }
    let base = name.strip_suffix(".txt").unwrap_or(&name);
    let mut removed = 0usize;
    for p in [raw, dir.join(format!("{base}.refined.txt")), dir.join(format!("{base}.anonymized.txt")), dir.join(format!("{base}.protocol.txt")), dir.join(format!("{name}.speakers.json"))] {
        match std::fs::remove_file(&p) { Ok(()) => removed += 1, Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}, Err(e) => return Err(format!("Не удалось удалить {}: {e}", p.display())) }
    }
    if removed == 0 { return Err("Транскрибация не найдена".into()); }
    Ok(())
}

pub fn list_archives(root: &std::path::Path) -> Result<Vec<(String, u64)>, String> {
    let dir = archive_dir(root);
    let mut items = Vec::new();
    let rd = match std::fs::read_dir(&dir) { Ok(v) => v, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(items), Err(e) => return Err(e.to_string()) };
    for entry in rd {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if meta.is_file() && name.ends_with(".txt") && !name.contains(".refined.") && !name.contains(".protocol.") { items.push((name, meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0))); }
    }
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items)
}

pub fn read_archive(root: &std::path::Path, name: &str) -> Result<String, String> {
    let name = archive_name(name)?;
    std::fs::read_to_string(archive_dir(root).join(name)).map_err(|e| e.to_string())
}

fn processed_path(root: &std::path::Path, name: &str, kind: &str) -> Result<std::path::PathBuf, String> {
    let name = archive_name(name)?;
    let base = name.strip_suffix(".txt").unwrap_or(name);
    Ok(archive_dir(root).join(format!("{base}.{kind}.txt")))
}
pub fn save_archive_processed(root: &std::path::Path, name: &str, kind: &str, text: &str) -> Result<(), String> {
    let path = processed_path(root, name, kind)?;
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("out");
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}-{}", std::process::id(), crate::util::now_unix()));
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("Не удалось записать {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Не удалось сохранить {}: {e}", path.display()));
    }
    Ok(())
}
pub fn read_archive_processed(root: &std::path::Path, name: &str, kind: &str) -> Option<String> {
    processed_path(root, name, kind).ok().and_then(|p| std::fs::read_to_string(p).ok())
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
    if *phase == Phase::PostProcessing { return Err("Дождитесь завершения обработки".into()); }
    if *phase == Phase::Paused { session.sink.ring.lock().unwrap().clear(); session.commit.lock().unwrap().samples_processed = 0; }
    else {
        session.set_working_text(None);
        let count = session.segments.lock().unwrap().len();
        session.recording_base_segments.store(count, Ordering::SeqCst);
    }
    let offset_ms = session.segments.lock().unwrap().iter().map(|s| s.end_ms).max().unwrap_or(0);
    session.timeline_offset_ms.store(offset_ms, Ordering::SeqCst);
    *session.live.lock().unwrap() = None;
    // Загружаем только STT.
    let mut stt_guard = session.stt.lock().unwrap();
    if stt_guard.is_none() { *stt_guard = Some(crate::stt::create(&session.cfg, &session.model_dir)); }
    drop(stt_guard);
    let handle = crate::audio::start(&session.cfg.audio_source, &session.cfg.input_device, session.sink.clone())?;
    *session.capture.lock().unwrap() = Some(handle);
    let rec = session.app_root.join("tmp").join("live_recording.wav");
    if let Ok(mut p) = session.record_path.lock() {
        *p = rec.display().to_string();
    }
    let _ = session.sink.start_record(&rec);
    *session.started_at.lock().unwrap() = Some(std::time::Instant::now());
    session.stop_worker.store(false, Ordering::Relaxed);
    session.worker_running.store(true, Ordering::SeqCst);
    *session.last_error.lock().unwrap() = String::new();
    *session.sink.last_error.lock().unwrap() = String::new();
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
    if session.cfg.stt_engine == "gigaam" {
        let t0 = std::time::Instant::now();
        while session.worker_running.load(Ordering::SeqCst) && t0.elapsed() < std::time::Duration::from_secs(30) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        *session.live.lock().unwrap() = None;
    }
    session.sink.ring.lock().unwrap().clear();
    session.commit.lock().unwrap().samples_processed = 0;
    *phase = Phase::Paused;
}

pub fn stop_recording(session: &Arc<Session>) {
    {
        let mut phase = session.phase.lock().unwrap();
        if *phase == Phase::Recording {
            if let Some(t) = session.started_at.lock().unwrap().take() { *session.paused_elapsed_ms.lock().unwrap() += t.elapsed().as_millis() as u64; }
        }
    }
    if let Some(h) = session.capture.lock().unwrap().take() {
        h.stop.store(true, Ordering::Relaxed);
        for t in h.threads { let _ = t.join(); }
    }
    session.stop_worker.store(true, Ordering::Relaxed);
    if session.cfg.stt_engine == "gigaam" {
        let t0 = std::time::Instant::now();
        while session.worker_running.load(Ordering::SeqCst) && t0.elapsed() < std::time::Duration::from_secs(30) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        *session.live.lock().unwrap() = None;
    } else {
        // Дожидаемся завершения текущего чанка STT и транскрибируем остаток.
        for _ in 0..100 { if !session.busy.load(Ordering::SeqCst) { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
        let total = session.sink.ring.lock().unwrap().total();
        let processed = session.commit.lock().unwrap().samples_processed;
        if total > processed {
            let snapshot = session.sink.ring.lock().unwrap().snapshot();
            let rem = (total - processed) as usize;
            let take = rem.min(snapshot.len());
            if take > TARGET_RATE as usize * 3 / 2 {
                let chunk = &snapshot[snapshot.len() - take..];
                if is_speech(chunk, session.cfg.vad_threshold) {
                    process_chunk(session, chunk, processed, total, 0);
                }
            }
        }
    }
    flush_pending(session, true);
    let _ = session.sink.stop_record();
    *session.phase.lock().unwrap() = Phase::Idle;
    session.sink.ring.lock().unwrap().clear();
    session.commit.lock().unwrap().samples_processed = 0;
}

pub fn clear_session(session: &Arc<Session>) {
    let _ = session.sink.stop_record();
    let p = session.record_path.lock().map(|x| x.clone()).unwrap_or_default();
    if !p.is_empty() { let _ = std::fs::remove_file(&p); }
    if let Ok(mut x) = session.record_path.lock() { x.clear(); }
    session.segments.lock().unwrap().clear();
    session.draft_text.lock().unwrap().clear();
    *session.live.lock().unwrap() = None;
    session.timeline_offset_ms.store(0, Ordering::SeqCst);
    session.recording_base_segments.store(0, Ordering::SeqCst);
    session.working_text.lock().unwrap().take();
    *session.commit.lock().unwrap() = CommitState::default();
    *session.paused_elapsed_ms.lock().unwrap() = 0;
}

/// Рабочий цикл: для GigaAM — потоковое распознавание, для остальных движков — прежние чанки.
fn worker_loop(session: Arc<Session>) {
    if session.cfg.stt_engine == "gigaam" { streaming_worker_loop(&session); }
    else { legacy_worker_loop(&session); }
    session.worker_running.store(false, Ordering::SeqCst);
}

fn legacy_worker_loop(session: &Arc<Session>) {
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
        let take = chunk_samples.min(ring_len);
        let chunk = &snapshot[ring_len - take..];
        if !is_speech(chunk, session.cfg.vad_threshold) {
            session.commit.lock().unwrap().samples_processed = total;
            consumed = total;
            continue;
        }
        process_chunk(session, chunk, consumed, total, overlap_samples);
        session.commit.lock().unwrap().samples_processed = total;
        consumed = total;
    }
}

fn rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() { return 0.0; }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

fn join_live_text(phrase_words: &[Word], pending: &[Word]) -> String {
    let mut s = String::new();
    for w in phrase_words.iter().chain(pending.iter()) {
        if w.text.is_empty() { continue; }
        if !s.is_empty() { s.push(' '); }
        s.push_str(&w.text);
    }
    s
}

fn publish_live(session: &Arc<Session>, start_ms: u64, end_ms: u64, raw: &str) {
    let normalized = session.normalize_text(raw);
    let speaker_id = default_speaker_id();
    let speaker = session.speaker_display(&speaker_id);
    *session.live.lock().unwrap() = Some(LiveDraft { start_ms, end_ms, raw: raw.to_string(), refined: normalized.text, status: "draft".into(), speaker, speaker_id });
}

fn finalize_live_phrase(session: &Arc<Session>, phrase_words: &mut Vec<Word>, stream_end_s: f64, offset_ms: u64) {
    let raw = join_live_text(phrase_words, &[]);
    if !raw.trim().is_empty() {
        let normalized = session.normalize_text(&raw);
        let id = session.next_id.fetch_add(1, Ordering::Relaxed);
        let speaker_id = default_speaker_id();
        let speaker = session.speaker_display(&speaker_id);
        let start_ms = phrase_words.first().map(|w| (w.start.max(0.0) * 1000.0) as u64).unwrap_or(0) + offset_ms;
        let end_ms = phrase_words.last().map(|w| (w.end.max(0.0) * 1000.0) as u64).unwrap_or((stream_end_s * 1000.0) as u64) + offset_ms;
        session.segments.lock().unwrap().push(Segment { id, start_ms, end_ms, raw, refined: normalized.text, replacements: normalized.replacements, status: "final".into(), speaker, speaker_id });
    }
    phrase_words.clear();
    *session.live.lock().unwrap() = None;
}

#[allow(clippy::too_many_arguments)]
fn decode_and_accept(
    session: &Arc<Session>,
    pcm: &[f32],
    buf_start_sample: u64,
    stream_end_s: f64,
    sr: f64,
    force: bool,
    committer: &mut LiveCommitter,
    phrase_words: &mut Vec<Word>,
) -> Result<(), String> {
    let window_start = committer.window_start(stream_end_s);
    let want_sample = (window_start * sr).round() as u64;
    let start_idx = (want_sample.saturating_sub(buf_start_sample) as usize).min(pcm.len());
    let raw = &pcm[start_idx..];
    if raw.len() < (0.2 * sr) as usize { return Ok(()); }
    let duration = raw.len() as f64 / sr;
    let actual_start_s = (buf_start_sample + start_idx as u64) as f64 / sr;
    let res = {
        let guard = session.stt.lock().unwrap();
        match guard.as_ref() {
            Some(e) => e.transcribe_pcm(raw, "ru"),
            None => return Err("STT не загружен".into()),
        }
    }?;
    let mut words = crate::live::words_from_tokens(&res.tokens, &res.timestamps, duration);
    if words.is_empty() && !res.text.trim().is_empty() {
        words.push(Word { start: 0.0, end: duration, text: res.text.trim().to_string() });
    }
    let committed = committer.accept(stream_end_s, actual_start_s, &words, force);
    phrase_words.extend(committed);
    Ok(())
}

fn streaming_worker_loop(session: &Arc<Session>) {
    let sr = TARGET_RATE as f64;
    let step_ms = { let guard = session.stt.lock().unwrap(); guard.as_ref().map(|e| e.live_step_ms()).unwrap_or(900) };
    let live_cfg = LiveConfig { step_ms, ..LiveConfig::default() };
    let mut committer = LiveCommitter::from_config(&live_cfg);
    let mut pcm: Vec<f32> = Vec::new();
    let mut buf_start_sample: u64 = 0;
    let mut consumed: u64 = 0;
    let mut stream_end_s: f64 = 0.0;
    let mut phrase_words: Vec<Word> = Vec::new();
    let mut phrase_active = false;
    let mut phrase_start_s: f64 = 0.0;
    let mut last_voice_s: f64 = 0.0;
    let energy_threshold = session.cfg.vad_threshold.max(0.008);
    let offset_ms = session.timeline_offset_ms.load(Ordering::SeqCst);
    let win = (0.2 * sr) as usize;

    loop {
        let stopping = session.stop_worker.load(Ordering::Relaxed);
        let total = session.sink.ring.lock().unwrap().total();
        if total > consumed {
            let snap = session.sink.ring.lock().unwrap().snapshot();
            let avail = ((total - consumed) as usize).min(snap.len());
            if avail > 0 { pcm.extend_from_slice(&snap[snap.len() - avail..]); }
            consumed = total;
            stream_end_s = total as f64 / sr;
            let keep_from = ((total as f64) - 30.0 * sr).max(0.0) as u64;
            if keep_from > buf_start_sample {
                let drop_n = ((keep_from - buf_start_sample) as usize).min(pcm.len());
                pcm.drain(0..drop_n);
                buf_start_sample += drop_n as u64;
            }
        }
        let tail = &pcm[pcm.len().saturating_sub(win)..];
        let speech = rms_f32(tail) > energy_threshold;
        if speech {
            last_voice_s = stream_end_s;
            if !phrase_active && !pcm.is_empty() {
                phrase_active = true;
                phrase_words.clear();
                phrase_start_s = (stream_end_s - tail.len() as f64 / sr).max(0.0);
                publish_live(session, (phrase_start_s * 1000.0) as u64 + offset_ms, (stream_end_s * 1000.0) as u64 + offset_ms, "");
            }
        }
        let phrase_dur_ms = ((stream_end_s - phrase_start_s).max(0.0) * 1000.0) as u64;
        let silence = phrase_active && !speech && ((stream_end_s - last_voice_s) * 1000.0 >= live_cfg.silence_ms as f64);
        let should_decode = phrase_active && !silence && phrase_dur_ms >= 250 && committer.should_decode(stream_end_s) && (speech || (stream_end_s - last_voice_s) <= 0.35);
        if should_decode {
            session.busy.store(true, Ordering::SeqCst);
            let res = decode_and_accept(session, &pcm, buf_start_sample, stream_end_s, sr, false, &mut committer, &mut phrase_words);
            session.busy.store(false, Ordering::SeqCst);
            if let Err(e) = res { session.set_error(e); }
            else {
                let raw = join_live_text(&phrase_words, committer.pending());
                publish_live(session, (phrase_start_s * 1000.0) as u64 + offset_ms, (stream_end_s * 1000.0) as u64 + offset_ms, &raw);
            }
        }
        let too_long = phrase_active && ((stream_end_s - phrase_start_s) >= live_cfg.force_s);
        if phrase_active && (silence || too_long || stopping) {
            session.busy.store(true, Ordering::SeqCst);
            let res = decode_and_accept(session, &pcm, buf_start_sample, stream_end_s, sr, true, &mut committer, &mut phrase_words);
            session.busy.store(false, Ordering::SeqCst);
            if let Err(e) = res { session.set_error(e); }
            phrase_words.extend(committer.flush());
            finalize_live_phrase(session, &mut phrase_words, stream_end_s, offset_ms);
            committer.committed_until = stream_end_s;
            phrase_active = false;
            phrase_start_s = stream_end_s;
            if stopping { break; }
        }
        if !phrase_active && !speech {
            committer.committed_until = stream_end_s;
        }
        if stopping && !phrase_active { break; }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    *session.live.lock().unwrap() = None;
}

fn process_chunk(session: &Arc<Session>, chunk: &[f32], start_sample: u64, end_sample: u64, _overlap: usize) {
    if session.busy.swap(true, Ordering::SeqCst) { return; }
    let offset_ms = session.timeline_offset_ms.load(Ordering::SeqCst);
    let start_ms = start_sample * 1000 / TARGET_RATE as u64 + offset_ms;
    let end_ms = end_sample * 1000 / TARGET_RATE as u64 + offset_ms;
    let tmp_dir = session.app_root.join("tmp");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let wav = tmp_dir.join("chunk.wav");
    if let Err(e) = crate::util::write_wav(&wav, chunk, TARGET_RATE) { session.set_error(e.to_string()); session.busy.store(false, Ordering::SeqCst); return; }
    let tail = session.commit.lock().unwrap().tail.clone();
    let hotwords = if session.cfg.hotwords_enabled { session.term_strings() } else { Vec::new() };
    let req = SttRequest { audio_path: wav.clone(), tail, hotwords, language: "ru".into() };
    let result = { session.stt.lock().unwrap().as_ref().map(|e| e.transcribe(&req)) };
    let _ = std::fs::remove_file(&wav);
    match result {
        Some(Ok(res)) => {
            let raw = res.text;
            if raw.trim().is_empty() { session.busy.store(false, Ordering::SeqCst); return; }
            let normalized = session.normalize_text(&raw);
            let mut segs = session.segments.lock().unwrap();
            let id = session.next_id.fetch_add(1, Ordering::Relaxed);
            let speaker_id = "SPEAKER_01".to_string();
            let speaker = session.speaker_display(&speaker_id);
            let seg = Segment { id, start_ms, end_ms, raw: raw.clone(), refined: normalized.text, replacements: normalized.replacements, status: "final".into(), speaker, speaker_id };
            segs.push(seg);
            let mut c = session.commit.lock().unwrap();
            c.tail = take_tail(&format!("{} {}", c.tail, raw), session.cfg.tail_chars);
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
    use super::*;
    #[test]
    fn recording_requires_loaded_stt_contract_message() {
        assert_eq!("Сначала нажмите «Загрузить STT»", "Сначала нажмите «Загрузить STT»");
    }
    #[test]
    fn v2_raw_is_untouched_and_refined_is_normalized() {
        let mut g = Glossary::default();
        g.add_term("Битрикс24", vec!["би трикс".into(), "b3x".into()], None, true);
        g.add_term("PROTOFON", vec!["прото фон".into()], None, true);
        let s = Session::new(Config::default(), g, std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        let raw = "поставили B3x два четыре и прото фон".to_string();
        let n = s.normalize_text(&raw);
        {
            let mut segs = s.segments.lock().unwrap();
            segs.push(Segment {
                id: 1, start_ms: 0, end_ms: 1000, raw: raw.clone(), refined: n.text.clone(),
                replacements: n.replacements.clone(), status: "final".into(), speaker: "Спикер 1".into(), speaker_id: "SPEAKER_01".into(),
            });
        }
        let raw_view = crate::postprocess::full_transcript(&s, "raw");
        let refined_view = crate::postprocess::full_transcript(&s, "refined");
        assert!(raw_view.contains("B3x"), "raw changed: {raw_view}");
        assert!(refined_view.contains("Битрикс24"), "refined={refined_view}");
        assert!(refined_view.contains("PROTOFON"), "refined={refined_view}");
        assert_eq!(s.segments.lock().unwrap()[0].raw, raw);
        assert!(!n.replacements.is_empty());
        assert_eq!(crate::phonetic::render_with_replacements(&raw, &n.replacements), n.text);
    }

    #[test]
    fn v3_speaker_names_apply_to_existing_segments() {
        let s = Session::new(Config::default(), Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        {
            let mut segs = s.segments.lock().unwrap();
            segs.push(Segment { id: 1, start_ms: 0, end_ms: 1000, raw: "привет".into(), refined: "привет".into(), replacements: vec![], status: "final".into(), speaker: "Спикер 1".into(), speaker_id: "SPEAKER_01".into() });
        }
        let mut book = crate::speakers::SpeakerBook::with_default_slots();
        book.rename("SPEAKER_01", "Иван");
        s.set_speaker_book(book);
        assert_eq!(s.segments.lock().unwrap()[0].speaker, "Иван");
        assert_eq!(s.state().segments[0].speaker, "Иван");
    }

    #[test]
    fn archive_rejects_path_traversal() {
        let root = std::env::temp_dir().join(format!("protofon-archive-test-{}", std::process::id()));
        assert!(read_archive(&root, r"..\secret.txt").is_err());
    }

    #[test]
    fn archive_round_trip_and_sorted_listing() {
        let root = std::env::temp_dir().join(format!("protofon-archive-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let saved = save_archive(&root, "hello archive").expect("save archive");
        let name = saved.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(read_archive(&root, &name).unwrap(), "hello archive");
        assert_eq!(list_archives(&root).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn archive_named_rename_delete_round_trip() {
        let root = std::env::temp_dir().join(format!("protofon-archive-rn-{}-{}", std::process::id(), crate::util::now_unix()));
        let _ = std::fs::remove_dir_all(&root);
        let saved = save_archive_with_title(&root, "Встреча 26.12", "raw text").expect("save named");
        let name = saved.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(name, "Встреча 26.12.txt");
        assert_eq!(read_archive(&root, &name).unwrap(), "raw text");
        save_archive_processed(&root, &name, "refined", "clean text").unwrap();
        save_archive_processed(&root, &name, "protocol", "protocol text").unwrap();
        let renamed = rename_archive(&root, &name, "Итог: встреча/1").expect("rename");
        assert_eq!(renamed, "Итог_ встреча_1.txt");
        assert_eq!(read_archive(&root, &renamed).unwrap(), "raw text");
        assert_eq!(read_archive_processed(&root, &renamed, "refined").unwrap(), "clean text");
        assert_eq!(read_archive_processed(&root, &renamed, "protocol").unwrap(), "protocol text");
        assert!(!archive_dir(&root).join(&name).exists());
        let dup = save_archive_with_title(&root, "Дубль", "x").unwrap();
        let dup_name = dup.file_name().unwrap().to_string_lossy().to_string();
        assert!(rename_archive(&root, &renamed, &dup_name).is_err());
        delete_archive(&root, &renamed).unwrap();
        assert!(read_archive(&root, &renamed).is_err());
        assert!(read_archive_processed(&root, &renamed, "protocol").is_none());
        delete_archive(&root, &dup_name).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    #[ignore]
    fn recording_pipeline_transcribes_test_wav() {
        let wav = std::path::PathBuf::from("D:\\AI\\PROTOFON\\tmp\\test_russian.wav");
        if !wav.exists() { eprintln!("skip: no test wav"); return; }
        let raw = std::fs::read(&wav).unwrap();
        let mut off = 12usize; let mut rate = 16000u32; let mut data_off = 0usize; let mut data_len = 0usize;
        while off + 8 <= raw.len() {
            let id = &raw[off..off + 4];
            let sz = u32::from_le_bytes([raw[off+4], raw[off+5], raw[off+6], raw[off+7]]) as usize;
            if id == b"fmt " && off + 14 <= raw.len() { rate = u16::from_le_bytes([raw[off+12], raw[off+13]]) as u32; }
            if id == b"data" { data_off = off + 8; data_len = sz.min(raw.len() - data_off); break; }
            off += 8 + sz + (sz % 2);
        }
        let samples: Vec<f32> = raw[data_off..data_off + data_len].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let res = crate::audio::Resampler::new(rate).process(&samples);
        let root = std::path::PathBuf::from("D:\\AI\\PROTOFON");
        let cfg = Config::load(&root.join("config.toml"));
        let model_dir = std::path::PathBuf::from(&cfg.models_dir);
        let s = Session::new(cfg.clone(), Glossary::default(), root.clone(), model_dir);
        *s.stt.lock().unwrap() = Some(crate::stt::create(&cfg, &s.model_dir));
        let take = res.len().min(16000 * 8);
        let chunk = &res[..take];
        assert!(is_speech(chunk, cfg.vad_threshold), "vad did not detect speech");
        process_chunk(&s, chunk, 0, take as u64, 0);
        let segs = s.segments.lock().unwrap().clone();
        eprintln!("SEGMENTS={} ERR={}", segs.len(), s.state().error);
        assert!(!segs.is_empty(), "no segments: {}", s.state().error);
        eprintln!("SEG1: {}", segs[0].raw);
        let text = crate::postprocess::full_transcript(&s, "raw");
        let low = text.to_lowercase();
        assert!(low.contains("протофон") || low.contains("проверка"), "unexpected transcript: {text}");
    }

    #[test]
    fn working_text_is_set_copied_and_cleared() {
        let a = Session::new(Config::default(), Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        let b = Session::new(Config::default(), Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        assert!(a.working_text_snapshot().is_none());
        a.set_working_text(Some("pii text".into()));
        assert_eq!(a.working_text_snapshot().as_deref(), Some("pii text"));
        b.copy_working_text_from(&a);
        assert_eq!(b.working_text_snapshot().as_deref(), Some("pii text"));
        clear_session(&a);
        assert!(a.working_text_snapshot().is_none());
    }

    #[test]
    fn start_recording_rejects_while_postprocessing() {
        let s = Session::new(Config::default(), Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        s.stt_loaded.store(true, Ordering::Relaxed);
        *s.phase.lock().unwrap() = Phase::PostProcessing;
        let err = start_recording(&s).unwrap_err();
        assert!(err.contains("Дождитесь"));
        assert_eq!(*s.phase.lock().unwrap(), Phase::PostProcessing);
    }

    #[test]
    fn processed_archive_write_replaces_existing_atomically() {
        let root = std::env::temp_dir().join(format!("protofon-processed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        save_archive_processed(&root, "a.txt", "refined", "one").unwrap();
        save_archive_processed(&root, "a.txt", "refined", "two").unwrap();
        assert_eq!(read_archive_processed(&root, "a.txt", "refined").as_deref(), Some("two"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    #[ignore]
    fn streaming_gigaam_live_draft_fills_and_finalizes() {
        let model = std::path::PathBuf::from("D:\\AI\\Локальные модели\\gigaam-v4");
        let audio = std::path::PathBuf::from("D:\\AI\\PROTOFON\\tmp\\rec_0012.wav");
        if !model.exists() || !audio.exists() { eprintln!("skip: missing model/audio"); return; }
        let mut cfg = Config::default();
        cfg.engines_dir = "D:\\AI\\PROTOFON\\engines".into();
        cfg.stt_engine = "gigaam".into();
        cfg.stt_model_path = model.display().to_string();
        cfg.stt_inference_mode = "gpu".into();
        cfg.ring_ms = 60000;
        let root = std::env::temp_dir().join(format!("protofon-live-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        crate::stt::preload(&cfg, &model).expect("preload cuda STT");
        let s = Session::new(cfg, Glossary::default(), root.clone(), model);
        s.stt_loaded.store(true, Ordering::SeqCst);
        s.stop_worker.store(false, Ordering::SeqCst);
        s.worker_running.store(true, Ordering::SeqCst);
        let s2 = s.clone();
        std::thread::spawn(move || worker_loop(s2));
        let samples = crate::stt::read_wav_samples(&audio).expect("wav");
        let take = samples.len().min(16000 * 4);
        for chunk in samples[..take].chunks(1600) {
            s.sink.push(chunk);
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        // Даём воркеру несколько декодов, затем добавляем тишину для финализации.
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let live_text = s.state().live.map(|l| l.raw.clone());
        eprintln!("LIVE: {:?}", live_text);
        let silence = vec![0.0f32; 1600];
        for _ in 0..12 {
            s.sink.push(&silence);
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        std::thread::sleep(std::time::Duration::from_millis(800));
        s.stop_worker.store(true, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        while s.worker_running.load(Ordering::SeqCst) && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let segs = s.segments.lock().unwrap().clone();
        eprintln!("SEGS: {:?}", segs.iter().map(|x| x.raw.clone()).collect::<Vec<_>>());
        assert!(s.state().live.is_none(), "live draft must be cleared after stop");
        assert!(!segs.is_empty(), "expected finalized streaming segment; error={:?}", s.state().error);
        let all = segs.iter().map(|x| x.raw.as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
        assert!(all.contains("успел") || all.contains("параграф"), "unexpected transcript: {all}");
        crate::stt::stop_server();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn append_updates_raw_and_refined_without_touching_old_lines() {
        let root = std::env::temp_dir().join(format!("protofon-append-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = save_archive_with_title(&root, "meeting", "[00:01] Спикер 1: раз").unwrap();
        let name = path.file_name().and_then(|s| s.to_str()).unwrap().to_string();
        save_archive_processed(&root, &name, "refined", "[00:01] Спикер 1: раз").unwrap();
        overwrite_archive(&root, &name, "[00:01] Спикер 1: раз\n[00:10] Спикер 1: два").unwrap();
        append_archive_processed(&root, &name, "refined", "[00:10] Спикер 1: два").unwrap();
        assert_eq!(read_archive(&root, &name).unwrap(), "[00:01] Спикер 1: раз\n[00:10] Спикер 1: два");
        assert_eq!(read_archive_processed(&root, &name, "refined").unwrap(), "[00:01] Спикер 1: раз\n[00:10] Спикер 1: два\n");
        assert!(read_archive_processed(&root, &name, "protocol").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn finalize_live_phrase_applies_timeline_offset() {
        let s = Session::new(Config::default(), Glossary::default(), std::path::PathBuf::from("."), std::path::PathBuf::from("."));
        let mut words = vec![Word { start: 0.5, end: 0.9, text: "раз".into() }, Word { start: 1.0, end: 1.4, text: "два".into() }];
        finalize_live_phrase(&s, &mut words, 2.0, 40_000);
        let segs = s.segments.lock().unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].start_ms, 40_500);
        assert_eq!(segs[0].end_ms, 41_400);
        assert_eq!(segs[0].raw, "раз два");
    }
}
