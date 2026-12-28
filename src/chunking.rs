//! Нарезка текста на чанки под контекстное окно локальной LLM.
use crate::config::Config;

/// Консервативная оценка числа символов на токен для русского текста.
pub const CHARS_PER_TOKEN: f32 = 2.0;
pub const MIN_MAX_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// Текст, который уходит в модель и попадает в результат.
    pub body: String,
    /// Хвост предыдущего чанка — только контекст, в результат не входит.
    pub context: String,
    /// Разделитель между этим чанком и следующим в исходном тексте.
    pub join_with_next: String,
}

/// Максимальная длина чанка в символах по размеру контекста и доле.
pub fn max_chars(ctx_size: u32, ratio: f32) -> usize {
    let ratio = if ratio.is_finite() { ratio.clamp(0.05, 0.9) } else { 0.5 };
    let raw = (ctx_size as f32 * ratio * CHARS_PER_TOKEN).floor() as usize;
    raw.max(MIN_MAX_CHARS)
}

pub fn effective_max_chars(cfg: &Config) -> usize {
    max_chars(cfg.llm_ctx_size, cfg.llm_chunk_ratio)
}

pub fn chunk_text(text: &str, max_chars: usize, overlap_chars: usize) -> Vec<Chunk> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim().is_empty() { return Vec::new(); }
    let chars: Vec<char> = normalized.chars().collect();
    let max_chars = max_chars.max(1);
    let overlap_chars = overlap_chars.min(max_chars / 2);

    // 1. Диапазоны чанков по границам строк/предложений/слов.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        if chars.len() - start <= max_chars {
            ranges.push((start, chars.len()));
            break;
        }
        let limit = start + max_chars;
        let mut end = 0usize;
        if let Some(pos) = (start..limit).rev().find(|&i| chars[i] == '\n') {
            // Не отрезаем короткую строку-заголовок, если дальше в окне начинается
            // длинная строка: заполняем чанк до лимита по предложениям/словам.
            if pos + 1 >= start + max_chars / 2 {
                end = pos + 1;
            }
        }
        if end == 0 {
            if let Some(pos) = (start..limit.saturating_sub(1)).rev().find(|&i| {
                matches!(chars[i], '.' | '!' | '?' | ';') && chars.get(i + 1).map(|c| c.is_whitespace()).unwrap_or(false)
            }) {
                end = (pos + 2).min(limit);
            }
        }
        if end == 0 {
            if let Some(pos) = (start..limit).rev().find(|&i| chars[i].is_whitespace()) {
                end = pos + 1;
            }
        }
        if end == 0 || end <= start { end = limit; }
        ranges.push((start, end));
        start = end;
    }

    // 2. Отделяем хвостовые разделители от тел чанков.
    struct RawChunk { body: String, sep: String }
    let mut raw: Vec<RawChunk> = Vec::new();
    let mut pending_prefix = String::new();
    for (start, end) in ranges {
        let slice: String = chars[start..end].iter().collect();
        let trimmed = slice.trim_end_matches(char::is_whitespace);
        let sep = slice[trimmed.len()..].to_string();
        let mut body = trimmed.to_string();
        if !pending_prefix.is_empty() {
            body.insert_str(0, &pending_prefix);
            pending_prefix.clear();
        }
        if body.is_empty() {
            if let Some(prev) = raw.last_mut() { prev.sep.push_str(&sep); }
            else { pending_prefix.push_str(&sep); }
            continue;
        }
        raw.push(RawChunk { body, sep });
    }
    if !pending_prefix.is_empty() {
        if let Some(prev) = raw.last_mut() { prev.sep.push_str(&pending_prefix); }
    }
    if raw.is_empty() { return Vec::new(); }
    if let Some(last) = raw.last_mut() {
        if !last.sep.is_empty() {
            let sep = std::mem::take(&mut last.sep);
            last.body.push_str(&sep);
        }
    }

    // 3. Собираем чанки с контекстом и разделителями.
    let mut out: Vec<Chunk> = Vec::with_capacity(raw.len());
    for (i, rc) in raw.iter().enumerate() {
        let context = if i == 0 { String::new() } else { overlap_context(&raw[i - 1].body, overlap_chars) };
        let join = if i + 1 < raw.len() { rc.sep.clone() } else { String::new() };
        out.push(Chunk { body: rc.body.clone(), context, join_with_next: join });
    }
    out
}

fn overlap_context(prev_body: &str, overlap_chars: usize) -> String {
    if overlap_chars == 0 { return String::new(); }
    let chars: Vec<char> = prev_body.chars().collect();
    if chars.len() <= overlap_chars { return prev_body.trim().to_string(); }
    let start = chars.len() - overlap_chars;
    let mut cut = start;
    if cut < chars.len() && !chars[cut].is_whitespace() {
        while cut < chars.len() && !chars[cut].is_whitespace() { cut += 1; }
        while cut < chars.len() && chars[cut].is_whitespace() { cut += 1; }
    }
    if cut >= chars.len() { return String::new(); }
    chars[cut..].iter().collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_single_chunk_without_context() {
        let chunks = chunk_text("Привет, мир!", 100, 20);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].body, "Привет, мир!");
        assert_eq!(chunks[0].context, "");
        assert_eq!(chunks[0].join_with_next, "");
    }

    #[test]
    fn long_multiline_text_reconstructs_and_splits_by_lines() {
        let input = "[00:01] Спикер 1: первая реплика.\n[00:05] Спикер 2: вторая реплика, довольно длинная.\n[00:10] Спикер 1: третья.";
        let chunks = chunk_text(input, 45, 10);
        assert!(chunks.len() >= 2, "expected multiple chunks, got {}", chunks.len());
        let rebuilt: String = chunks.iter().map(|c| format!("{}{}", c.body, c.join_with_next)).collect();
        assert_eq!(rebuilt, input);
        assert!(chunks.iter().all(|c| c.body.chars().count() <= 45));
        assert!(chunks[1].context.chars().count() <= 10);
    }

    #[test]
    fn long_single_line_splits_by_words_without_loss() {
        let input = "слово ".repeat(40);
        let input = input.trim();
        let chunks = chunk_text(input, 30, 8);
        assert!(chunks.len() > 1);
        let rebuilt: String = chunks.iter().map(|c| format!("{}{}", c.body, c.join_with_next)).collect();
        assert_eq!(rebuilt, input);
        assert!(chunks.iter().all(|c| c.body.chars().count() <= 30));
    }

    #[test]
    fn empty_text_gives_no_chunks() {
        assert!(chunk_text("   \n\n ", 100, 10).is_empty());
    }

    #[test]
    fn max_chars_respects_ratio_and_ctx() {
        assert_eq!(max_chars(8192, 0.5), 8192);
        assert_eq!(max_chars(1000, 0.05), MIN_MAX_CHARS);
        assert_eq!(max_chars(8192, 5.0), (8192.0 * 0.9 * 2.0) as usize);
    }

    #[test]
    fn short_heading_before_long_line_is_packed_greedily() {
        let input = format!("Заголовок\n{}", "слово ".repeat(40));
        let input = input.trim();
        let chunks = chunk_text(input, 100, 10);
        assert!(chunks.len() > 1);
        assert!(chunks[0].body.chars().count() >= 50, "first chunk too small: {:?}", chunks[0].body);
        let rebuilt: String = chunks.iter().map(|c| format!("{}{}", c.body, c.join_with_next)).collect();
        assert_eq!(rebuilt, input);
    }
}
