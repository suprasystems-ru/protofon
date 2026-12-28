//! Потоковое live-распознавание: склейка токенов в слова и логика коммита
//! (порт подхода ClickFlow: rolling window + tokens/timestamps + LiveCommitter).

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
pub struct LiveConfig {
    pub window_s: f64,
    pub step_ms: u64,
    pub lag_s: f64,
    pub force_s: f64,
    pub tolerance_s: f64,
    pub tail_guard_s: f64,
    pub silence_ms: u64,
    pub min_phrase_ms: u64,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self { window_s: 12.0, step_ms: 450, lag_s: 0.9, force_s: 20.0, tolerance_s: 0.15, tail_guard_s: 0.25, silence_ms: 700, min_phrase_ms: 400 }
    }
}

impl LiveConfig {
    pub fn for_provider(provider: &str) -> Self {
        let mut c = Self::default();
        if provider == "cuda" { c.step_ms = 450; } else { c.step_ms = 900; }
        c
    }
}

fn round3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }

fn last_word_end_offset(timestamps: &[f32]) -> f64 {
    let mut gaps: Vec<f64> = timestamps.windows(2).filter_map(|w| {
        let d = (w[1] - w[0]) as f64;
        if d > 0.0 { Some(d) } else { None }
    }).collect();
    if gaps.is_empty() { return 0.15; }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let middle = gaps[gaps.len() / 2];
    middle.clamp(0.08, 0.35)
}

/// Преобразует токены sherpa-onnx с таймкодами (относительно начала окна) в слова.
pub fn words_from_tokens(tokens: &[String], timestamps: &[f32], duration: f64) -> Vec<Word> {
    if tokens.is_empty() || timestamps.is_empty() { return Vec::new(); }
    let pairs: Vec<(&String, f32)> = tokens.iter().zip(timestamps.iter().copied()).collect();
    let mut words: Vec<Word> = Vec::new();
    let mut current = String::new();
    let mut current_start: Option<f64> = None;
    for (token, ts) in &pairs {
        let text = token.as_str();
        let start = *ts as f64;
        if text.starts_with(' ') || current_start.is_none() {
            if !current.trim().is_empty() {
                if let Some(cs) = current_start {
                    words.push(Word { start: round3(cs), end: round3(start.min(duration)), text: current.trim().to_string() });
                }
            }
            current = text.trim().to_string();
            current_start = Some(start);
        } else {
            current.push_str(text);
        }
    }
    if !current.trim().is_empty() {
        if let Some(cs) = current_start {
            let last_ts = pairs.last().map(|(_, t)| *t as f64).unwrap_or(cs);
            let estimate = last_ts + last_word_end_offset(timestamps);
            let end = duration.min(cs.max(estimate));
            words.push(Word { start: round3(cs), end: round3(end), text: current.trim().to_string() });
        }
    }
    words
}

#[derive(Debug, Clone)]
pub struct LiveCommitter {
    pub committed_until: f64,
    pub last_decode_time: f64,
    pending: Vec<Word>,
    pub window_s: f64,
    pub step_s: f64,
    pub lag_s: f64,
    pub force_s: f64,
    pub tolerance_s: f64,
    pub tail_guard_s: f64,
}

impl LiveCommitter {
    pub fn new(window_s: f64, step_s: f64, lag_s: f64, force_s: f64, tolerance_s: f64, tail_guard_s: f64) -> Self {
        Self { committed_until: 0.0, last_decode_time: -1e9, pending: Vec::new(), window_s, step_s, lag_s, force_s, tolerance_s, tail_guard_s }
    }
    pub fn from_config(cfg: &LiveConfig) -> Self {
        Self::new(cfg.window_s, cfg.step_ms as f64 / 1000.0, cfg.lag_s, cfg.force_s, cfg.tolerance_s, cfg.tail_guard_s)
    }
    pub fn reset(&mut self) {
        self.committed_until = 0.0;
        self.last_decode_time = -1e9;
        self.pending.clear();
    }
    pub fn should_decode(&self, stream_end: f64) -> bool {
        stream_end - self.last_decode_time >= self.step_s - 1e-9
    }
    pub fn window_start(&self, stream_end: f64) -> f64 {
        ((stream_end - self.window_s).min(self.committed_until)).max(0.0)
    }
    pub fn pending(&self) -> &[Word] { &self.pending }
    pub fn pending_text(&self) -> String {
        self.pending.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }
    /// Принимает слова окна (относительные таймкоды + window_start) и возвращает новые
    /// стабильные слова (абсолютные таймкоды), готовые к добавлению в фразу.
    pub fn accept(&mut self, stream_end: f64, window_start: f64, words: &[Word], force: bool) -> Vec<Word> {
        self.last_decode_time = stream_end;
        let mut horizon = if force { stream_end } else { stream_end - self.lag_s };
        if stream_end - self.committed_until >= self.force_s { horizon = stream_end; }
        let mut sorted: Vec<&Word> = words.iter().collect();
        sorted.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
        for item in sorted {
            let abs_start = window_start + item.start;
            let abs_end = window_start + item.end;
            if abs_start < self.committed_until - self.tolerance_s { continue; }
            if abs_start > horizon + 1e-6 { break; }
            if !force && abs_end > stream_end - self.tail_guard_s { continue; }
            self.pending.push(Word { start: round3(abs_start), end: round3(abs_end), text: item.text.clone() });
            self.committed_until = self.committed_until.max(abs_end);
        }
        if self.pending.is_empty() { return Vec::new(); }
        let text = self.pending.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let waited = horizon - self.pending[0].start;
        if !(force || self.pending.len() >= 2 || text.chars().count() >= 18 || waited >= 1.0) { return Vec::new(); }
        std::mem::take(&mut self.pending)
    }
    /// Принудительно забирает накопленные pending-слова (например, при паузе/остановке).
    pub fn flush(&mut self) -> Vec<Word> { std::mem::take(&mut self.pending) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(text: &str, start: f64, end: f64) -> Word { Word { text: text.to_string(), start, end } }
    fn joined(ws: &[Word]) -> String { ws.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(" ") }
    fn committer() -> LiveCommitter { LiveCommitter::new(12.0, 0.5, 0.9, 20.0, 0.15, 0.25) }

    #[test]
    fn commits_words_before_horizon() {
        let mut c = committer();
        let words = vec![w("привет",0.2,0.5), w("мир",0.5,0.8), w("как",3.8,4.0), w("дела",4.0,4.2)];
        let emitted = c.accept(4.0, 0.0, &words, false);
        assert_eq!(joined(&emitted), "привет мир");
        assert_eq!((emitted[0].start, emitted[emitted.len()-1].end), (0.2, 0.8));
        assert!((c.committed_until - 0.8).abs() < 1e-9);
    }
    #[test]
    fn second_tick_does_not_duplicate() {
        let mut c = committer();
        let words = vec![w("привет",0.2,0.5), w("мир",0.5,0.8), w("как",3.8,4.0), w("дела",4.0,4.2)];
        c.accept(4.0, 0.0, &words, false);
        assert!(c.accept(4.5, 0.0, &words, false).is_empty());
        let emitted = c.accept(5.0, 0.0, &words, false);
        assert_eq!(joined(&emitted), "как дела");
    }
    #[test]
    fn small_time_shift_does_not_duplicate() {
        let mut c = committer();
        c.accept(4.0, 0.0, &[w("привет",0.2,0.5), w("мир",0.5,0.8)], false);
        let shifted = vec![w("привет",0.15,0.45), w("мир",0.45,0.75), w("новое",2.0,2.3)];
        let emitted = c.accept(4.5, 0.0, &shifted, false);
        assert_eq!(joined(&emitted), "новое");
    }
    #[test]
    fn last_word_touching_audio_end_is_held() {
        let mut c = committer();
        let words = vec![w("привет",0.2,0.5), w("синхрониза",3.5,4.0)];
        let emitted = c.accept(4.0, 0.0, &words, false);
        assert_eq!(joined(&emitted), "привет");
        assert!((c.committed_until - 0.5).abs() < 1e-9);
        let full = vec![w("привет",0.2,0.5), w("синхронизация",3.5,4.0), w("и",4.0,4.3)];
        assert!(c.accept(4.7, 0.0, &full, false).is_empty());
        let emitted = c.accept(5.0, 0.0, &full, false);
        assert_eq!(joined(&emitted), "синхронизация и");
    }
    #[test]
    fn tail_word_commits_after_trailing_silence() {
        let mut c = committer();
        let emitted = c.accept(4.6, 0.0, &[w("привет",0.2,0.5), w("синхронизация",3.5,4.0)], false);
        assert_eq!(joined(&emitted), "привет синхронизация");
    }
    #[test]
    fn force_commit_takes_tail() {
        let mut c = committer();
        let emitted = c.accept(4.0, 0.0, &[w("привет",0.2,0.5), w("мир",3.0,3.2)], true);
        assert_eq!(joined(&emitted), "привет мир");
    }
    #[test]
    fn empty_words_emit_nothing() {
        let mut c = committer();
        assert!(c.accept(4.0, 0.0, &[], false).is_empty());
    }
    #[test]
    fn window_start_covers_uncommitted_audio() {
        let mut c = committer();
        assert_eq!(c.window_start(5.0), 0.0);
        c.committed_until = 30.0;
        assert!((c.window_start(31.0) - 19.0).abs() < 1e-9);
        c.committed_until = 5.0;
        assert_eq!(c.window_start(30.0), 5.0);
        c.committed_until = 10.0;
        assert_eq!(c.window_start(12.0), 0.0);
    }
    #[test]
    fn force_commit_when_uncommitted_is_too_long() {
        let mut c = committer();
        let emitted = c.accept(25.0, 15.0, &[w("далекое",2.0,2.5)], false);
        assert_eq!(joined(&emitted), "далекое");
    }
    #[test]
    fn should_decode_respects_step() {
        let mut c = committer();
        c.last_decode_time = 0.5;
        assert!(!c.should_decode(0.7));
        assert!(c.should_decode(1.0));
    }
    #[test]
    fn reset_clears_state() {
        let mut c = committer();
        c.accept(4.0, 0.0, &[w("привет",0.2,0.5)], false);
        c.reset();
        assert_eq!(c.committed_until, 0.0);
        assert_eq!(c.last_decode_time, -1e9);
        assert!(c.pending().is_empty());
    }
    #[test]
    fn words_from_tokens_groups_by_leading_space() {
        let tokens: Vec<String> = [" Не"," у","с","пе","л"," он"].iter().map(|s| s.to_string()).collect();
        let ts = vec![0.68f32,0.88,0.96,1.12,1.24,1.44];
        let words = words_from_tokens(&tokens, &ts, 4.0);
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].text, "Не");
        assert!((words[0].start - 0.68).abs() < 1e-6 && (words[0].end - 0.88).abs() < 1e-6);
        assert_eq!(words[1].text, "успел");
        assert!((words[1].start - 0.88).abs() < 1e-6);
        assert!(words[1].end > 1.44 - 1e-6);
        assert_eq!(words[2].text, "он");
    }
    #[test]
    fn words_from_tokens_attaches_punctuation() {
        let tokens: Vec<String> = [" па","ра","гра","ф",","," как"].iter().map(|s| s.to_string()).collect();
        let ts = vec![0.1f32,0.2,0.3,0.4,0.45,0.6];
        let words = words_from_tokens(&tokens, &ts, 2.0);
        assert_eq!(words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), vec!["параграф,", "как"]);
    }
}
