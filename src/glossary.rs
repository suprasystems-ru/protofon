//! Словарь терминов: glossary.txt (по одному термину на строку; опционально «термин|подсказка»).
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct Glossary {
    pub terms: Vec<String>,
}

impl Glossary {
    pub fn load(path: &Path) -> Glossary {
        match std::fs::read_to_string(path) {
            Ok(s) => Glossary { terms: parse_terms(&s) },
            Err(_) => Glossary { terms: Vec::new() },
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let content = self.terms.join("\n");
        std::fs::write(path, content).map_err(|e| format!("Не удалось сохранить glossary.txt: {e}"))
    }
    pub fn to_glossary_text(&self) -> String {
        if self.terms.is_empty() { return String::new(); }
        format!("Словарь терминов и имён собственных (используй эти написания дословно): {}", self.terms.join(", "))
    }
    pub fn import_file(path: &Path) -> Result<Vec<String>, String> {
        let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok(parse_terms(&s))
    }
    pub fn export_txt(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.terms.join("\n")).map_err(|e| e.to_string())
    }
    pub fn export_csv(&self, path: &Path) -> Result<(), String> {
        let mut out = String::from("term\n");
        for t in &self.terms {
            out.push_str(t);
            out.push('\n');
        }
        std::fs::write(path, out).map_err(|e| e.to_string())
    }
}

pub fn parse_terms(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in s.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.eq_ignore_ascii_case("term") { continue; }
        let first = line.split('|').next().unwrap_or(line).split(';').next().unwrap_or(line).trim().trim_matches('"').trim().to_string();
        if !first.is_empty() && !out.iter().any(|t| t.eq_ignore_ascii_case(&first)) {
            out.push(first);
        }
    }
    out
}

/// Детерминированная пост-замена по словарю с защитой от ложных срабатываний.
pub fn apply_glossary(text: &str, terms: &[String]) -> String {
    if terms.is_empty() || text.is_empty() { return text.to_string(); }
    let mut result = String::with_capacity(text.len());
    let mut token = String::new();
    for ch in text.chars() {
        if ch.is_alphabetic() || ch.is_ascii_digit() {
            token.push(ch);
        } else {
            if !token.is_empty() {
                result.push_str(&replace_token(&token, terms));
                token.clear();
            }
            result.push(ch);
        }
    }
    if !token.is_empty() { result.push_str(&replace_token(&token, terms)); }
    result
}

fn replace_token(token: &str, terms: &[String]) -> String {
    if token.chars().count() < 4 { return token.to_string(); }
    for t in terms {
        let tt = t.trim();
        if tt.chars().count() < 4 { continue; }
        if token == tt { return token.to_string(); }
        if token.to_lowercase() == tt.to_lowercase() { return tt.to_string(); }
        let tok_lat = token.chars().all(|c| c.is_ascii_alphabetic());
        let term_lat = tt.chars().all(|c| c.is_ascii_alphabetic());
        let tok_cyr = token.chars().all(|c| c.is_alphabetic() && !c.is_ascii());
        let term_cyr = tt.chars().all(|c| c.is_alphabetic() && !c.is_ascii());
        let same_script = (tok_lat && term_lat) || (tok_cyr && term_cyr);
        if !same_script { continue; }
        let a = token.to_lowercase();
        let b = tt.to_lowercase();
        let max_d = if b.chars().count() >= 10 { 2 } else { 1 };
        if levenshtein(&a, &b) <= max_d { return tt.to_string(); }
    }
    token.to_string()
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}