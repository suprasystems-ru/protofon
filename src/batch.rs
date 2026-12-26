//! MediaBatchEngine: пакетная обработка файлов (v4, минимальный рабочий контур).
//! Декодирование — внешний ffmpeg; STT — существующий trait SttEngine; глоссарий — v2.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJob {
    pub id: u64,
    pub source: String,
    pub title: String,
    pub status: String,
    pub progress: u8,
    pub message: String,
    pub archive: String,
    pub srt: String,
}

#[derive(Debug, Default)]
pub struct BatchState {
    pub next_id: u64,
    pub running: bool,
    pub cancel: bool,
    pub jobs: Vec<BatchJob>,
}

impl BatchState {
    pub fn add(&mut self, path: &Path) -> Result<u64, String> {
        if !path.is_file() { return Err(format!("Файл не найден: {}", path.display())); }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let allowed = ["wav", "mp3", "m4a", "aac", "ogg", "opus", "flac", "wma", "mp4", "mkv", "webm", "mov", "avi"];
        if !allowed.contains(&ext.as_str()) { return Err(format!("Формат .{ext} не поддерживается")); }
        self.next_id += 1;
        let title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("batch").to_string();
        self.jobs.push(BatchJob {
            id: self.next_id, source: path.display().to_string(), title,
            status: "queued".into(), progress: 0, message: "В очереди".into(),
            archive: String::new(), srt: String::new(),
        });
        Ok(self.next_id)
    }

    pub fn snapshot(&self) -> Vec<BatchJob> { self.jobs.clone() }
    pub fn set(&mut self, id: u64, status: &str, progress: u8, message: &str) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = status.into(); j.progress = progress; j.message = message.into();
        }
    }
    pub fn finish(&mut self, id: u64, archive: &str, srt: &str) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = "done".into(); j.progress = 100; j.message = "Готово".into();
            j.archive = archive.into(); j.srt = srt.into();
        }
    }
}

fn find_ffmpeg(cfg: &crate::config::Config) -> Option<PathBuf> {
    let dir = PathBuf::from(&cfg.engines_dir);
    for name in ["ffmpeg.exe", "ffmpeg"] {
        let p = dir.join(name);
        if p.is_file() { return Some(p); }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            for name in ["ffmpeg.exe", "ffmpeg"] {
                let p = d.join(name);
                if p.is_file() { return Some(p); }
            }
        }
    }
    None
}

fn hms(ms: u64) -> String {
    let h = ms / 3_600_000; let m = (ms / 60_000) % 60; let s = (ms / 1000) % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn srt_time(ms: u64) -> String {
    let h = ms / 3_600_000; let m = (ms / 60_000) % 60; let s = (ms / 1000) % 60; let milli = ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{milli:03}")
}

pub fn start_all(ctx: Arc<crate::ipc::Ctx>) {
    let ids: Vec<u64> = {
        let mut st = ctx.batch.lock().unwrap();
        if st.running { return; }
        let ids = st.jobs.iter().filter(|j| j.status == "queued").map(|j| j.id).collect::<Vec<_>>();
        if ids.is_empty() { return; }
        st.running = true; st.cancel = false;
        ids
    };
    std::thread::spawn(move || {
        for id in ids {
            if ctx.batch.lock().unwrap().cancel { break; }
            if let Err(e) = run_job(&ctx, id) {
                let mut st = ctx.batch.lock().unwrap();
                if let Some(j) = st.jobs.iter_mut().find(|j| j.id == id) {
                    j.status = "error".into(); j.progress = 100; j.message = e;
                }
            }
        }
        let mut st = ctx.batch.lock().unwrap();
        st.running = false;
        let cancel = st.cancel;
        for j in st.jobs.iter_mut() { if j.status == "queued" && cancel { j.status = "cancelled".into(); j.message = "Отменено".into(); } }
    });
}

fn run_job(ctx: &Arc<crate::ipc::Ctx>, id: u64) -> Result<(), String> {
    let job = { ctx.batch.lock().unwrap().jobs.iter().find(|j| j.id == id).cloned().ok_or("Задача не найдена")? };
    let cfg = ctx.cfg.lock().unwrap().clone();
    let model_dir = ctx.model_dir.lock().unwrap().clone();
    let session = ctx.session();
    let work = ctx.app_root.join("tmp").join(format!("batch_{id}"));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let wav = work.join("audio.wav");
    let ff = find_ffmpeg(&cfg).ok_or("ffmpeg не найден: положите ffmpeg.exe в engines/ или добавьте в PATH")?;
    ctx.batch.lock().unwrap().set(id, "running", 2, "Декодирование аудио…");
    let mut cmd = std::process::Command::new(ff);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i", &job.source, "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"]).arg(&wav);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
    let out = cmd.output().map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let samples = crate::stt::read_wav_samples(&wav)?;
    if samples.is_empty() { return Err("В файле нет аудио".into()); }
    let mut engine = crate::stt::create(&cfg, &model_dir);
    let mut raw_lines: Vec<String> = Vec::new();
    let mut refined_lines: Vec<String> = Vec::new();
    let mut srt = String::new();
    let mut tail = String::new();
    let book = crate::speakers::SpeakerBook::with_default_slots();
    let duration_ms = samples.len() as u64 * 1000 / 16000;
    let max_chunk = cfg.chunk_ms.max(4000) as u64;
    let chunks = match crate::diarize::Diarizer::from_config(&cfg, &model_dir) {
        Some(d) => {
            ctx.batch.lock().unwrap().set(id, "running", 4, "Разметка спикеров…");
            match d.diarize(&wav) {
                Ok(ds) => crate::diarize::speaker_chunks(&ds, max_chunk),
                Err(e) => {
                    ctx.batch.lock().unwrap().set(id, "running", 5, &format!("Диаризация недоступна: {e}; один спикер"));
                    let mut v = Vec::new();
                    let mut p = 0u64;
                    while p < duration_ms { let e = (p + max_chunk).min(duration_ms); v.push(crate::diarize::DiarSegment { start_ms: p, end_ms: e, speaker: 1 }); p = e; }
                    v
                }
            }
        }
        None => {
            let mut v = Vec::new();
            let mut p = 0u64;
            while p < duration_ms { let e = (p + max_chunk).min(duration_ms); v.push(crate::diarize::DiarSegment { start_ms: p, end_ms: e, speaker: 1 }); p = e; }
            v
        }
    };
    let mut i = 0usize;
    let mut srt_idx = 1usize;
    for ds in chunks {
        if ctx.batch.lock().unwrap().cancel { return Err("Отменено".into()); }
        if ds.end_ms <= ds.start_ms + 150 { continue; }
        let s0 = (ds.start_ms as usize * 16000 / 1000).min(samples.len());
        let s1 = (ds.end_ms as usize * 16000 / 1000).min(samples.len());
        if s1 <= s0 { continue; }
        let part_wav = work.join(format!("chunk_{i}.wav"));
        crate::util::write_wav(&part_wav, &samples[s0..s1], 16000).map_err(|e| e.to_string())?;
        let req = crate::stt::SttRequest { audio_path: part_wav.clone(), tail: tail.clone(), hotwords: session.term_strings(), language: "ru".into() };
        let res = engine.transcribe(&req)?;
        let _ = std::fs::remove_file(&part_wav);
        let raw = res.text.trim().to_string();
        if !raw.is_empty() {
            let n = session.normalize_text(&raw);
            let sid = crate::diarize::speaker_id(ds.speaker);
            let speaker = book.display(&sid);
            raw_lines.push(format!("[{}] {}: {}", hms(ds.start_ms), speaker, raw));
            refined_lines.push(format!("[{}] {}: {}", hms(ds.start_ms), speaker, n.text));
            srt.push_str(&format!("{}\n{} --> {}\n{}: {}\n\n", srt_idx, srt_time(ds.start_ms), srt_time(ds.end_ms), speaker, n.text.trim()));
            srt_idx += 1;
            tail = crate::engine::take_tail(&format!("{} {}", tail, raw), cfg.tail_chars);
        }
        i += 1;
        let pct = ((ds.end_ms * 100 / duration_ms.max(1)).min(99)) as u8;
        ctx.batch.lock().unwrap().set(id, "running", pct, &format!("Распознано {} из {} сек", ds.end_ms / 1000, duration_ms / 1000));
    }
    if raw_lines.is_empty() { return Err("Речь не распознана".into()); }
    let raw_text = raw_lines.join("\n");
    let refined_text = refined_lines.join("\n");
    let path = crate::engine::save_archive_with_title(&ctx.app_root, &job.title, &raw_text)?;
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let _ = crate::engine::save_archive_processed(&ctx.app_root, &name, "refined", &refined_text);
    let srt_path = path.with_extension("srt");
    let _ = std::fs::write(&srt_path, srt);
    let _ = book.save_archive(&path);
    let srt_name = srt_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let _ = std::fs::remove_dir_all(&work);
    ctx.batch.lock().unwrap().finish(id, &name, &srt_name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_rejects_bad_format_and_accepts_wav() {
        let root = std::path::PathBuf::from("tmp").join(format!("test-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let p = root.join("a.wav"); std::fs::write(&p, b"RIFF").unwrap();
        let mut st = BatchState::default();
        let id = st.add(&p).unwrap();
        assert_eq!(st.jobs.len(), 1);
        assert_eq!(st.jobs[0].id, id);
        let bad = root.join("a.xyz"); std::fs::write(&bad, b"x").unwrap();
        assert!(st.add(&bad).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
