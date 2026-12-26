//! Экспорт транскрибации и протокола в .md / .txt.
use std::path::Path;

pub fn export(path: &Path, title: &str, body: &str, meta: &str, format: &str) -> Result<(), String> {
    let content = if format == "srt" {
        body.to_string()
    } else if format == "md" {
        format!("# {}\n\n_{}_\n\n{}\n", title, meta, body)
    } else {
        format!("{}\n{}\n\n{}\n", title, meta, body)
    };
    if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::write(path, content).map_err(|e| format!("Не удалось записать {}: {e}", path.display()))
}

pub fn safe_filename(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let trimmed = cleaned.trim_matches('_').to_string();
    if trimmed.is_empty() { "protofon".into() } else { trimmed.chars().take(64).collect() }
}
