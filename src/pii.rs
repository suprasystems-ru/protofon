//! Очистка ПДн: словарь замен, нормализация/нумерация маркеров, проверка остатков.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PiiDictEntry {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool { true }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PiiDictionary {
    pub version: u32,
    pub entries: Vec<PiiDictEntry>,
}

impl Default for PiiDictionary {
    fn default() -> Self { Self { version: 1, entries: Vec::new() } }
}

impl PiiDictionary {
    pub fn path(root: &Path) -> PathBuf { root.join("pii_dictionary.json") }

    pub fn load(root: &Path) -> Result<Self, String> {
        let path = Self::path(root);
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str::<PiiDictionary>(&s).map_err(|e| format!("Некорректный JSON словаря ПДн: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Не удалось прочитать словарь ПДн: {e}")),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let path = Self::path(root);
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, s).map_err(|e| format!("Не удалось сохранить словарь ПДн: {e}"))
    }

    pub fn add(&mut self, from: &str, to: &str, enabled: bool) -> Result<PiiDictEntry, String> {
        let from = from.trim();
        let to = to.trim();
        if from.is_empty() || to.is_empty() { return Err("Заполните исходное слово и маркер замены".into()); }
        let entry = PiiDictEntry { id: unique_id(self, from), from: from.to_string(), to: to.to_string(), enabled };
        self.entries.push(entry.clone());
        Ok(entry)
    }

    pub fn update(&mut self, id: &str, from: Option<&str>, to: Option<&str>, enabled: Option<bool>) -> Result<(), String> {
        let entry = self.entries.iter_mut().find(|e| e.id == id).ok_or_else(|| "Запись словаря ПДн не найдена".to_string())?;
        if let Some(v) = from {
            let v = v.trim();
            if v.is_empty() { return Err("Исходное слово не может быть пустым".into()); }
            entry.from = v.to_string();
        }
        if let Some(v) = to {
            let v = v.trim();
            if v.is_empty() { return Err("Маркер замены не может быть пустым".into()); }
            entry.to = v.to_string();
        }
        if let Some(v) = enabled { entry.enabled = v; }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        if self.entries.len() == before { return Err("Запись словаря ПДн не найдена".into()); }
        Ok(())
    }
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() { out.extend(c.to_lowercase()); }
        else if !out.ends_with('_') { out.push('_'); }
    }
    out.trim_matches('_').to_string()
}

fn unique_id(dict: &PiiDictionary, from: &str) -> String {
    let base = slugify(from);
    let base = if base.is_empty() { "entry".to_string() } else { base };
    if !dict.entries.iter().any(|e| e.id == base) { return base; }
    for i in 2..10_000 {
        let id = format!("{base}-{i}");
        if !dict.entries.iter().any(|e| e.id == id) { return id; }
    }
    format!("{base}-{}", crate::util::now_unix())
}

/// Детерминированная замена слов словаря: длинные фразы раньше коротких,
/// регистронезависимо, по границам слов, без интерпретации `$` в маркере.
fn is_word_char(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// Границы `\b` добавляются только с той стороны, где край слова — буква/цифра/`_`,
/// иначе `@ivan`, `+7 ...`, `C++` не заменялись бы из-за отсутствия word boundary.
fn dictionary_pattern(from: &str) -> String {
    let mut p = String::from("(?i)");
    if from.chars().next().map(is_word_char).unwrap_or(false) { p.push_str(r"\b"); }
    p.push_str(&regex::escape(from));
    if from.chars().last().map(is_word_char).unwrap_or(false) { p.push_str(r"\b"); }
    p
}

pub fn apply_dictionary(text: &str, dict: &PiiDictionary) -> String {
    let mut out = text.to_string();
    let mut entries: Vec<&PiiDictEntry> = dict.entries.iter()
        .filter(|e| e.enabled && !e.from.trim().is_empty() && !e.to.trim().is_empty())
        .collect();
    entries.sort_by(|a, b| b.from.trim().chars().count().cmp(&a.from.trim().chars().count()));
    for e in entries {
        let pattern = dictionary_pattern(e.from.trim());
        let Ok(re) = regex::Regex::new(&pattern) else { continue; };
        let to = e.to.trim().to_string();
        out = re.replace_all(&out, move |_: &regex::Captures| to.clone()).into_owned();
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PiiCategory { Fio, Familiya, Email, Telefon }

impl PiiCategory {
    fn canonical(self) -> &'static str {
        match self {
            PiiCategory::Fio => "ФИО",
            PiiCategory::Familiya => "ФАМИЛИЯ",
            PiiCategory::Email => "EMAIL",
            PiiCategory::Telefon => "ТЕЛЕФОН",
        }
    }
    fn from_token(s: &str) -> Option<Self> {
        match s.trim().to_uppercase().as_str() {
            "ФИО" => Some(PiiCategory::Fio),
            "ФАМИЛИЯ" => Some(PiiCategory::Familiya),
            "EMAIL" => Some(PiiCategory::Email),
            "ТЕЛЕФОН" => Some(PiiCategory::Telefon),
            _ => None,
        }
    }
}

fn normalize_key(cat: PiiCategory, value: &str) -> String {
    let trimmed = value.trim();
    let key = match cat {
        PiiCategory::Telefon => {
            let mut out = String::new();
            for c in trimmed.chars() {
                if c.is_ascii_digit() { out.push(c); }
                else if c == '+' && out.is_empty() { out.push('+'); }
            }
            out
        }
        _ => trimmed.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase(),
    };
    if key.is_empty() { trimmed.to_lowercase() } else { key }
}

fn marker_regex() -> regex::Regex {
    regex::Regex::new(r"(?i)\[\s*(ФИО|ФАМИЛИЯ|EMAIL|ТЕЛЕФОН)\s*(?:_\s*(\d+)|:\s*([^\]\r\n]+?)\s*)\]").expect("валидный regex маркеров ПДн")
}

/// Превращает `[ФИО:Иван Иванов]` в `[ФИО_1]` и нормализует готовые `[КАТЕГОРИЯ_N]`.
pub fn normalize_markers(text: &str) -> String {
    let re = marker_regex();
    let mut used: HashMap<PiiCategory, HashSet<u32>> = HashMap::new();
    let mut max_reserved: HashMap<PiiCategory, u32> = HashMap::new();
    for caps in re.captures_iter(text) {
        let token = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let Some(cat) = PiiCategory::from_token(token) else { continue; };
        if let Some(n) = caps.get(2) {
            if let Ok(num) = n.as_str().parse::<u32>() {
                used.entry(cat).or_default().insert(num);
                let cur = max_reserved.entry(cat).or_insert(0);
                if num > *cur { *cur = num; }
            }
        }
    }
    let mut assigned: HashMap<(PiiCategory, String), u32> = HashMap::new();
    let mut next_by_cat: HashMap<PiiCategory, u32> = HashMap::new();
    for (&cat, &max) in &max_reserved { next_by_cat.insert(cat, max.saturating_add(1)); }
    re.replace_all(text, |caps: &regex::Captures| -> String {
        let token = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let Some(cat) = PiiCategory::from_token(token) else { return caps[0].to_string(); };
        if let Some(n) = caps.get(2) {
            let num = n.as_str().parse::<u32>().unwrap_or(1);
            return format!("[{}_{}]", cat.canonical(), num);
        }
        let raw = caps.get(3).map(|m| m.as_str()).unwrap_or("");
        let key = normalize_key(cat, raw);
        if let Some(&num) = assigned.get(&(cat, key.clone())) {
            return format!("[{}_{}]", cat.canonical(), num);
        }
        let next = next_by_cat.entry(cat).or_insert(1);
        let mut num = *next;
        while used.get(&cat).map(|s| s.contains(&num)).unwrap_or(false) { num += 1; }
        *next = num.saturating_add(1);
        used.entry(cat).or_default().insert(num);
        assigned.insert((cat, key), num);
        format!("[{}_{}]", cat.canonical(), num)
    }).into_owned()
}

pub fn remaining_sensitive_warnings(text: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    // Маркеры, которые мы сами вставили, не должны давать ложных срабатываний.
    let marker_re = regex::Regex::new(r"(?i)\[(?:ФИО|ФАМИЛИЯ|EMAIL|ТЕЛЕФОН)_\s*\d+\]").expect("marker mask regex");
    let scan = marker_re.replace_all(text, " ").into_owned();
    let email_re = regex::Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}").expect("email regex");
    let email_count = email_re.find_iter(&scan).count();
    if email_count > 0 { warnings.push(format!("В тексте остались фрагменты, похожие на email: {email_count}")); }
    let phone_re = regex::Regex::new(r"\+?\d[\d\s()\-]{8,}\d").expect("phone regex");
    let phone_count = phone_re.find_iter(&scan).filter(|m| {
        let digits = m.as_str().chars().filter(|c| c.is_ascii_digit()).count();
        (10..=11).contains(&digits)
    }).count();
    if phone_count > 0 { warnings.push(format!("В тексте остались фрагменты, похожие на телефон: {phone_count}")); }
    warnings
}

pub fn postprocess_pii_output(text: &str, dict: &PiiDictionary) -> (String, Vec<String>) {
    let normalized = normalize_markers(text);
    let replaced = apply_dictionary(&normalized, dict);
    let warnings = remaining_sensitive_warnings(&replaced);
    (replaced, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_tags_are_numbered_consistently_and_by_category() {
        let text = "Первый: [ФИО:Иван Петров], почта [EMAIL:ivan@example.com]. Потом снова [ФИО:иван  петров] и [ФИО:Мария Иванова].";
        let out = normalize_markers(text);
        assert_eq!(out.matches("[ФИО_1]").count(), 2);
        assert!(out.contains("[EMAIL_1]"));
        assert!(out.contains("[ФИО_2]"));
        assert!(!out.contains("Петров"));
    }

    #[test]
    fn explicit_numbered_markers_are_preserved_and_avoid_collision() {
        let text = "Уже была [ФИО_2], теперь [ФИО:Новый Человек].";
        let out = normalize_markers(text);
        assert!(out.contains("[ФИО_2]"));
        assert!(out.contains("[ФИО_3]"));
    }

    #[test]
    fn phone_key_is_normalized_by_digits() {
        let text = "[ТЕЛЕФОН:+7 (999) 123-45-67] и [ТЕЛЕФОН:+7-999-123-45-67] и [ТЕЛЕФОН:8 999 000 00 00]";
        let out = normalize_markers(text);
        assert_eq!(out.matches("[ТЕЛЕФОН_1]").count(), 2);
        assert!(out.contains("[ТЕЛЕФОН_2]"));
    }

    #[test]
    fn marker_numbers_allow_spaces_around_underscore() {
        let out = normalize_markers("Уже [ФИО _ 2], новый [ФИО:Новый Человек].");
        assert!(out.contains("[ФИО_2]"));
        assert!(out.contains("[ФИО_3]"));
    }

    #[test]
    fn dictionary_replaces_case_insensitive_longest_first_and_skips_disabled() {
        let mut d = PiiDictionary::default();
        d.add("Проект Альфа", "[ПРОЕКТ]", true).unwrap();
        d.add("Альфа", "[АЛЬФА]", true).unwrap();
        d.add("выкл", "[НЕЛЬЗЯ]", false).unwrap();
        let out = apply_dictionary("проект альфа и альфа, выкл и альфатик", &d);
        assert_eq!(out, "[ПРОЕКТ] и [АЛЬФА], выкл и альфатик");
    }

    #[test]
    fn dictionary_is_literal_and_does_not_touch_numbered_markers() {
        let mut d = PiiDictionary::default();
        d.add("ФИО", "[ФИО]", true).unwrap();
        d.add("Иван", "$1", true).unwrap();
        let out = apply_dictionary("[ФИО_1] сказал: Иван", &d);
        assert_eq!(out, "[ФИО_1] сказал: $1");
    }

    #[test]
    fn dictionary_boundaries_work_for_non_word_edges() {
        let mut d = PiiDictionary::default();
        d.add("@ivan", "[ЛОГИН]", true).unwrap();
        d.add("+7 999 123-45-67", "[ТЕЛ]", true).unwrap();
        d.add("C++", "[ЯЗЫК]", true).unwrap();
        let out = apply_dictionary("пишите @ivan, звоните +7 999 123-45-67, учим C++", &d);
        assert_eq!(out, "пишите [ЛОГИН], звоните [ТЕЛ], учим [ЯЗЫК]");
    }

    #[test]
    fn dictionary_round_trip_and_validation() {
        let root = std::env::temp_dir().join(format!("protofon-pii-dict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut d = PiiDictionary::load(&root).unwrap();
        assert!(d.entries.is_empty());
        assert!(d.add("  ", "[X]", true).is_err());
        d.add("Секрет", "[СКРЫТО]", true).unwrap();
        d.save(&root).unwrap();
        let mut loaded = PiiDictionary::load(&root).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].to, "[СКРЫТО]");
        let id = loaded.entries[0].id.clone();
        loaded.update(&id, None, None, Some(false)).unwrap();
        assert!(!loaded.entries[0].enabled);
        loaded.remove(&id).unwrap();
        assert!(loaded.entries.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn warnings_detect_remaining_email_and_phone() {
        let w = remaining_sensitive_warnings("Пишите на a@b.ru, звоните +7 999 123-45-67");
        assert!(w.iter().any(|x| x.contains("email")));
        assert!(w.iter().any(|x| x.contains("телефон")));
        assert!(remaining_sensitive_warnings("[ФИО_1] говорит [ТЕЛЕФОН_1]").is_empty());
    }

    #[test]
    fn warnings_ignore_canonical_markers_with_numeric_suffix() {
        assert!(remaining_sensitive_warnings("[ТЕЛЕФОН_89991234567] и [EMAIL_1]").is_empty());
    }
}
