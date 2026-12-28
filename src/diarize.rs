//! Диаризация спикеров через внешний sherpa-onnx CLI (v3/v4).
//! Модели не входят в дистрибутив; stage-каталог ASCII внутри engines.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct DiarSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// 1-based номер спикера (SPEAKER_01 -> 1).
    pub speaker: usize,
}

pub fn speaker_id(n: usize) -> String { format!("SPEAKER_{n:02}") }

pub fn parse_cli_output(s: &str) -> Vec<DiarSegment> {
    let mut raw: Vec<(u64, u64, String)> = Vec::new();
    for line in s.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() < 4 || t[1] != "--" || !t[3].starts_with("speaker_") { continue; }
        let (Ok(a), Ok(b)) = (t[0].parse::<f64>(), t[2].parse::<f64>()) else { continue; };
        if b <= a { continue; }
        raw.push(((a * 1000.0).round() as u64, (b * 1000.0).round() as u64, t[3].to_string()));
    }
    raw.sort_by_key(|x| x.0);
    let mut map: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (start, end, label) in raw {
        let next = map.len() + 1;
        let n = *map.entry(label).or_insert(next);
        out.push(DiarSegment { start_ms: start, end_ms: end, speaker: n });
    }
    merge_adjacent(&out, 250)
}

pub fn merge_adjacent(segs: &[DiarSegment], gap_ms: u64) -> Vec<DiarSegment> {
    let mut out: Vec<DiarSegment> = Vec::new();
    for s in segs {
        if let Some(last) = out.last_mut() {
            if last.speaker == s.speaker && s.start_ms <= last.end_ms + gap_ms {
                last.end_ms = last.end_ms.max(s.end_ms);
                continue;
            }
        }
        out.push(s.clone());
    }
    out
}

/// Группировка соседних DiarSegment одного спикера в куски не длиннее max_ms.
pub fn speaker_chunks(segs: &[DiarSegment], max_ms: u64) -> Vec<DiarSegment> {
    let merged = merge_adjacent(segs, 300);
    let mut out = Vec::new();
    let mut cur: Option<DiarSegment> = None;
    for s in merged {
        match cur.as_mut() {
            Some(c) if c.speaker == s.speaker && s.start_ms <= c.end_ms + 300 && s.end_ms - c.start_ms <= max_ms => {
                c.end_ms = s.end_ms;
            }
            _ => {
                if let Some(c) = cur.take() { out.push(c); }
                cur = Some(s);
            }
        }
    }
    if let Some(c) = cur { out.push(c); }
    out
}

pub struct Diarizer {
    pub exe: PathBuf,
    pub segmentation: PathBuf,
    pub embedding: PathBuf,
    pub stage: PathBuf,
    pub threshold: f32,
    pub max_speakers: usize,
    pub threads: u32,
    pub window_shift_ratio: f32,
}

impl Diarizer {
    pub fn from_config(cfg: &crate::config::Config, models_dir: &Path) -> Option<Diarizer> {
        if !cfg.speaker_diarization { return None; }
        let exe = find_exe(Path::new(&cfg.engines_dir))?;
        let speakers = models_dir.join("speakers");
        let embedding = if cfg.speaker_embedding_model.trim().is_empty() {
            speakers.join("wespeaker_en_voxceleb_CAM++_LM.onnx")
        } else { PathBuf::from(cfg.speaker_embedding_model.trim()) };
        let segmentation = if cfg.speaker_segmentation_model.trim().is_empty() {
            let dir = speakers.join("pyannote-segmentation-3.0");
            let int8 = dir.join("model.int8.onnx");
            if int8.is_file() { int8 } else { dir.join("model.onnx") }
        } else { PathBuf::from(cfg.speaker_segmentation_model.trim()) };
        if !embedding.is_file() || !segmentation.is_file() { return None; }
        let stage = exe.parent().unwrap_or(Path::new(".")).join("speaker_stage");
        Some(Diarizer {
            exe, segmentation, embedding, stage,
            threshold: if cfg.speaker_cluster_threshold > 0.0 { cfg.speaker_cluster_threshold } else { 0.75 },
            max_speakers: cfg.speaker_max_speakers,
            threads: std::thread::available_parallelism().map(|n| (n.get() as u32).min(8)).unwrap_or(2),
            window_shift_ratio: if cfg.speaker_window_shift_ratio > 0.0 { cfg.speaker_window_shift_ratio } else { 0.15 },
        })
    }

    pub fn diarize(&self, wav: &Path) -> Result<Vec<DiarSegment>, String> {
        std::fs::create_dir_all(&self.stage).map_err(|e| format!("Не удалось создать stage диаризации: {e}"))?;
        let seg = self.stage.join("segmentation.onnx");
        let emb = self.stage.join("embedding.onnx");
        stage_file(&self.segmentation, &seg)?;
        stage_file(&self.embedding, &emb)?;
        let input = self.stage.join("input.wav");
        stage_file(wav, &input)?;
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
        cmd.current_dir(&self.stage);
        cmd.arg(format!("--segmentation.pyannote-model={}", short_path(&seg)));
        cmd.arg(format!("--embedding.model={}", short_path(&emb)));
        if self.max_speakers > 0 {
            cmd.arg(format!("--clustering.num-clusters={}", self.max_speakers));
        } else {
            cmd.arg(format!("--clustering.cluster-threshold={:.3}", self.threshold));
        }
        cmd.arg("--min-duration-on=0.3");
        cmd.arg("--min-duration-off=0.4");
        cmd.arg(format!("--segmentation.num-threads={}", self.threads));
        cmd.arg(format!("--embedding.num-threads={}", self.threads));
        cmd.arg(format!("--segmentation.pyannote-window-shift-ratio={:.3}", self.window_shift_ratio));
        cmd.arg("--print-args=false");
        cmd.arg(short_path(&input));
        let out = cmd.output().map_err(|e| format!("Не удалось запустить диаризацию: {e}"))?;
        let _ = std::fs::remove_file(&input);
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.chars().rev().take(600).collect::<String>().chars().rev().collect();
            return Err(format!("Диаризация завершилась с ошибкой: {tail}"));
        }
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let segs = parse_cli_output(&text);
        if segs.is_empty() { return Err("Диаризация не вернула сегментов".into()); }
        Ok(segs)
    }
}

fn find_exe(engines: &Path) -> Option<PathBuf> {
    for p in [
        engines.join("sherpa").join("sherpa-onnx-offline-speaker-diarization.exe"),
        engines.join("sherpa-onnx-offline-speaker-diarization.exe"),
        engines.join("bin").join("sherpa-onnx-offline-speaker-diarization.exe"),
    ] { if p.is_file() { return Some(p); } }
    None
}

fn stage_file(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() && std::fs::metadata(dst).ok().map(|m| m.len()) == std::fs::metadata(src).ok().map(|m| m.len()) { return Ok(()); }
    let _ = std::fs::remove_file(dst);
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).map_err(|e| format!("Не удалось подготовить {}: {e}", src.display()))?;
    }
    Ok(())
}

#[cfg(windows)]
fn short_path(p: &Path) -> String {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[link(name = "kernel32", kind = "raw-dylib")]
    extern "system" { fn GetShortPathNameW(long: *const u16, short: *mut u16, cch: u32) -> u32; }
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut buf = vec![0u16; 4096];
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize >= buf.len() { p.to_string_lossy().to_string() }
    else { buf.truncate(n as usize); std::ffi::OsString::from_wide(&buf).to_string_lossy().to_string() }
}
#[cfg(not(windows))]
fn short_path(p: &Path) -> String { p.to_string_lossy().to_string() }

/// Переразмечает уже готовые live-сегменты: одиночные спикеры получают метку,
/// смешанные режутся по границам диаризации и перераспознаются.
pub fn refine_session(session: &Arc<crate::engine::Session>, wav: &Path) -> Result<usize, String> {
    refine_session_range(session, wav, 0, 0)
}

/// Диаризация только новых сегментов (начиная с `from_index`) с тайм-оффсетом новой записи.
pub fn refine_session_range(session: &Arc<crate::engine::Session>, wav: &Path, from_index: usize, offset_ms: u64) -> Result<usize, String> {
    let d = Diarizer::from_config(&session.cfg, &session.model_dir).ok_or("Диаризация недоступна: нет sherpa CLI или моделей спикеров")?;
    let ds = d.diarize(wav)?;
    let samples = crate::stt::read_wav_samples(wav)?;
    let book = session.speaker_book_snapshot();
    let old_segs = session.segments.lock().unwrap().clone();
    let mut out: Vec<crate::engine::Segment> = Vec::new();
    let hotwords = session.term_strings();
    for (idx, old) in old_segs.into_iter().enumerate() {
        if idx < from_index { out.push(old); continue; }
        let rel_start = old.start_ms.saturating_sub(offset_ms);
        let rel_end = old.end_ms.saturating_sub(offset_ms);
        let overlaps: Vec<&DiarSegment> = ds.iter().filter(|d| d.end_ms > rel_start && d.start_ms < rel_end).collect();
        if overlaps.is_empty() {
            out.push(old);
            continue;
        }
        let mut uniq = overlaps.iter().map(|d| d.speaker).collect::<Vec<_>>();
        uniq.sort_unstable(); uniq.dedup();
        if uniq.len() <= 1 {
            let mut seg = old;
            seg.speaker_id = speaker_id(uniq.first().copied().unwrap_or(1));
            seg.speaker = book.display(&seg.speaker_id);
            out.push(seg);
            continue;
        }
        // Смешанный фрагмент: режем на непересекающиеся интервалы по границам диаризации.
        let mut cuts = vec![rel_start, rel_end];
        for d in overlaps.iter() {
            if d.start_ms > rel_start && d.start_ms < rel_end { cuts.push(d.start_ms); }
            if d.end_ms > rel_start && d.end_ms < rel_end { cuts.push(d.end_ms); }
        }
        cuts.sort_unstable(); cuts.dedup();
        let mut intervals: Vec<(u64, u64, usize)> = Vec::new();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b <= a + 250 { continue; }
            // Какой диар-сегмент покрывает этот интервал лучше всего.
            let mut best: Option<(u64, usize)> = None;
            for d in overlaps.iter() {
                let ov = b.min(d.end_ms).saturating_sub(a.max(d.start_ms));
                if ov > 0 && best.map(|x| ov > x.0).unwrap_or(true) { best = Some((ov, d.speaker)); }
            }
            let Some((_, spk)) = best else { continue; };
            if let Some(last) = intervals.last_mut() {
                if last.2 == spk && last.1 == a { last.1 = b; continue; }
            }
            intervals.push((a, b, spk));
        }
        let mut produced: Vec<crate::engine::Segment> = Vec::new();
        for (a, b, spk) in intervals {
            let s0 = (a as usize * 16000 / 1000).min(samples.len());
            let s1 = (b as usize * 16000 / 1000).min(samples.len());
            if s1 <= s0 { continue; }
            let tmp = session.app_root.join("tmp").join(format!("speaker_{}.wav", old.id));
            let _ = std::fs::create_dir_all(session.app_root.join("tmp"));
            if crate::util::write_wav(&tmp, &samples[s0..s1], 16000).is_err() { continue; }
            let req = crate::stt::SttRequest { audio_path: tmp.clone(), tail: String::new(), hotwords: hotwords.clone(), language: "ru".into() };
            let res = { session.stt.lock().unwrap().as_ref().map(|e| e.transcribe(&req)) };
            let _ = std::fs::remove_file(&tmp);
            if let Some(Ok(r)) = res {
                let raw = r.text.trim().to_string();
                if raw.is_empty() { continue; }
                let n = session.normalize_text(&raw);
                let id = session.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let sid = speaker_id(spk);
                produced.push(crate::engine::Segment { id, start_ms: a + offset_ms, end_ms: b + offset_ms, raw, refined: n.text, replacements: n.replacements, status: "final".into(), speaker: book.display(&sid), speaker_id: sid });
            }
        }
        if produced.is_empty() { out.push(old); } else { out.extend(produced); }
    }
    out.sort_by_key(|s| s.start_ms);
    let count = out.len();
    *session.segments.lock().unwrap() = out;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sherpa_output_and_numbers_speakers() {
        let text = "0.385 -- 4.030 speaker_00\n4.030 -- 10.814 speaker_01\n11.000 -- 16.147 speaker_00\n";
        let s = parse_cli_output(text);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].speaker, 1);
        assert_eq!(s[1].speaker, 2);
        assert_eq!(s[2].speaker, 1);
    }

    #[test]
    fn speaker_chunks_do_not_merge_different_speakers() {
        let s = vec![
            DiarSegment { start_ms: 0, end_ms: 3000, speaker: 1 },
            DiarSegment { start_ms: 3000, end_ms: 5000, speaker: 2 },
            DiarSegment { start_ms: 5000, end_ms: 9000, speaker: 1 },
        ];
        let c = speaker_chunks(&s, 8000);
        assert_eq!(c.len(), 3);
        assert!(c.iter().all(|x| x.start_ms < x.end_ms));
    }

    #[test]
    fn short_path_does_not_break_ascii() {
        let p = std::path::Path::new("tmp");
        assert!(!short_path(p).is_empty());
    }
}
