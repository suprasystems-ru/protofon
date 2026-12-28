//! Менеджер промптов: шаблоны .md в <APP_ROOT>/prompts с переменными
//! {{transcript}}, {{glossary}}, {{date}}.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub body: String,
    pub builtin: bool,
}

pub const DEFAULT_REFINE_ID: &str = "refine";
pub const DEFAULT_PROTOCOL_ID: &str = "protocol";
pub const DEFAULT_PII_ID: &str = "pii";

pub const BUILTIN_REFINE: &str = "Ты — редактор расшифровок встреч на русском языке.\nИсправь пунктуацию, заглавные буквы, разбей на абзацы и убери слова-паразиты, не меняя смысл.\nВерни только отредактированный текст без пояснений.\n\nДата: {{date}}\n{{glossary}}\n\nРасшифровка:\n{{transcript}}";

pub const BUILTIN_PROTOCOL: &str = "Ты — секретарь встречи. Составь протокол встречи на русском языке по расшифровке.\nСтруктура:\n# Протокол встречи\n## Краткое резюме\n## Участники (если упоминаются)\n## Обсуждённые вопросы и решения\n## Задачи и ответственные\n## Договорённости и сроки\n\nПиши только факты из расшифровки, не придумывай.\nДата: {{date}}\n{{glossary}}\n\nРасшифровка:\n{{transcript}}";
pub const BUILTIN_PII: &str = "Ты — специалист по защите персональных данных.\nНайди в тексте персональные данные и разметь их строго по правилам:\n- ФИО целиком (имя, отчество, фамилия) → [ФИО:исходное значение]\n- отдельная фамилия → [ФАМИЛИЯ:исходное значение]\n- адрес электронной почты → [EMAIL:исходное значение]\n- телефонный номер → [ТЕЛЕФОН:исходное значение]\nОстальной текст не меняй, не сокращай и не перефразируй.\nВерни только обработанный текст без пояснений.\n\nДата: {{date}}\n\nТекст:\n{{transcript}}";

pub fn default_templates() -> Vec<PromptTemplate> {
    vec![
        PromptTemplate { id: DEFAULT_REFINE_ID.into(), name: "Литературная обработка текста".into(), body: BUILTIN_REFINE.into(), builtin: true },
        PromptTemplate { id: DEFAULT_PROTOCOL_ID.into(), name: "Протокол встречи".into(), body: BUILTIN_PROTOCOL.into(), builtin: true },
        PromptTemplate { id: DEFAULT_PII_ID.into(), name: "Очистка персональных данных".into(), body: BUILTIN_PII.into(), builtin: true },
    ]
}

pub fn load_all(dir: &Path) -> Vec<PromptTemplate> {
    let _ = std::fs::create_dir_all(dir);
    let mut out = Vec::new();
    for t in default_templates() {
        let p = dir.join(format!("{}.md", t.id));
        if !p.exists() { let _ = std::fs::write(&p, &t.body); }
        let body = std::fs::read_to_string(&p).unwrap_or(t.body.clone());
        out.push(PromptTemplate { body, ..t });
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut extras: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md")).collect();
        extras.sort();
        for p in extras {
            let id = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if id.is_empty() || out.iter().any(|t| t.id == id) { continue; }
            let body = std::fs::read_to_string(&p).unwrap_or_default();
            let name = body.lines().next().and_then(|l| l.strip_prefix("# ")).unwrap_or(&id).trim().to_string();
            out.push(PromptTemplate { id, name, body, builtin: false });
        }
    }
    out
}

pub fn save(dir: &Path, t: &PromptTemplate) -> Result<(), String> {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(format!("{}.md", sanitize_id(&t.id)));
    std::fs::write(path, &t.body).map_err(|e| e.to_string())
}

pub fn delete(dir: &Path, id: &str) -> Result<(), String> {
    if id == DEFAULT_REFINE_ID || id == DEFAULT_PROTOCOL_ID || id == DEFAULT_PII_ID { return Err("Встроенный шаблон удалить нельзя".into()); }
    let path = dir.join(format!("{}.md", sanitize_id(id)));
    match std::fs::remove_file(path) { Ok(_) => Ok(()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), Err(e) => Err(e.to_string()) }
}

pub fn sanitize_id(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' }).collect()
}

pub fn render(template: &str, transcript: &str, glossary: &str, date: &str) -> String {
    template.replace("{{transcript}}", transcript).replace("{{glossary}}", glossary).replace("{{date}}", date)
}

pub fn reset_default(dir: &std::path::Path, id: &str) -> Result<(), String> {
    let tpl = default_templates().into_iter().find(|x| x.id == id).ok_or_else(|| "Встроенный шаблон не найден".to_string())?;
    save(dir, &tpl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_all_always_includes_builtins_and_reads_customized_bodies() {
        let dir = std::env::temp_dir().join(format!("protofon-prompts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("protocol.md"), "custom protocol").unwrap();

        let templates = load_all(&dir);
        assert_eq!(templates.iter().filter(|t| t.builtin).count(), 3);
        assert_eq!(templates[0].id, DEFAULT_REFINE_ID);
        assert_eq!(templates[1].id, DEFAULT_PROTOCOL_ID);
        assert_eq!(templates[2].id, DEFAULT_PII_ID);
        assert_eq!(templates[1].body, "custom protocol");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_default_restores_builtin_body() {
        let dir = std::env::temp_dir().join(format!("protofon-prompts-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("refine.md"), "custom refine").unwrap();

        reset_default(&dir, DEFAULT_REFINE_ID).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("refine.md")).unwrap(), BUILTIN_REFINE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_default_restores_builtin_pii_body() {
        let dir = std::env::temp_dir().join(format!("protofon-prompts-pii-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pii.md"), "custom pii").unwrap();

        reset_default(&dir, DEFAULT_PII_ID).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("pii.md")).unwrap(), BUILTIN_PII);
        assert!(delete(&dir, DEFAULT_PII_ID).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_pii_contains_transcript_and_date_variables() {
        assert!(BUILTIN_PII.contains("{{transcript}}"));
        assert!(BUILTIN_PII.contains("{{date}}"));
    }
}
