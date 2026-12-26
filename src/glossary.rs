//! Словарь терминов v2: glossary.json (эталоны, алиасы, пороги, настройки).
//! glossary.txt поддерживается как формат импорта/экспорта и миграции.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryTerm {
    pub id: String,
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub threshold: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossarySettings {
    pub threshold: f32,
    pub normalize_numbers: bool,
    pub ignore_spaces: bool,
    pub highlight_replacements: bool,
    pub use_espeak: bool,
    pub espeak_path: String,
}

impl Default for GlossarySettings {
    fn default() -> Self {
        Self {
            threshold: 0.82,
            normalize_numbers: true,
            ignore_spaces: true,
            highlight_replacements: true,
            use_espeak: false,
            espeak_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Glossary {
    pub version: u32,
    pub terms: Vec<GlossaryTerm>,
    pub settings: GlossarySettings,
}

impl Default for Glossary {
    fn default() -> Self {
        Self { version: 2, terms: Vec::new(), settings: GlossarySettings::default() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Replacement {
    pub start: usize,
    pub end: usize,
    pub from: String,
    pub to: String,
    pub term_id: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NormalizedText {
    pub text: String,
    pub replacements: Vec<Replacement>,
}

#[derive(Debug, Clone)]
pub struct CompiledTerm {
    pub id: String,
    pub canonical: String,
    pub keys: Vec<String>,
    pub threshold: f32,
}

#[derive(Debug, Clone, Default)]
pub struct CompiledGlossary {
    pub settings: GlossarySettings,
    pub terms: Vec<CompiledTerm>,
    pub by_first: std::collections::HashMap<char, Vec<usize>>,
}

impl CompiledGlossary {
    pub fn new(g: &Glossary) -> Self {
        let mut terms = Vec::new();
        for t in g.terms.iter().filter(|t| t.enabled) {
            let canonical = t.canonical.trim();
            if canonical.is_empty() {
                continue;
            }
            let mut keys: Vec<String> = Vec::new();
            for source in std::iter::once(canonical.to_string()).chain(t.aliases.iter().cloned()) {
                for key in crate::phonetic::term_keys(&source, &g.settings) {
                    let key = key.trim().to_string();
                    if !key.is_empty() && !keys.iter().any(|k| k == &key) {
                        keys.push(key);
                    }
                }
                for key in crate::phonetic::espeak_keys(&source, &g.settings) {
                    let key = key.trim().to_string();
                    if !key.is_empty() && !keys.iter().any(|k| k == &key) {
                        keys.push(key);
                    }
                }
            }
            if keys.is_empty() {
                continue;
            }
            let mut threshold = t.threshold.unwrap_or(g.settings.threshold).clamp(0.0, 1.0);
            let canonical_key_len = crate::phonetic::term_keys(canonical, &g.settings).first().map(|k| k.chars().count()).unwrap_or(0);
            if canonical_key_len <= 4 {
                threshold = (threshold + 0.08).min(0.98);
            } else if canonical_key_len >= 8 {
                threshold = (threshold - 0.03).max(0.5);
            }
            terms.push(CompiledTerm { id: t.id.clone(), canonical: canonical.to_string(), keys, threshold });
        }
        let mut by_first: std::collections::HashMap<char, Vec<usize>> = std::collections::HashMap::new();
        for (idx, t) in terms.iter().enumerate() {
            for key in &t.keys {
                if let Some(c) = key.chars().next() {
                    let bucket = by_first.entry(c).or_default();
                    if !bucket.contains(&idx) { bucket.push(idx); }
                }
            }
        }
        Self { settings: g.settings.clone(), terms, by_first }
    }

    pub fn is_empty(&self) -> bool { self.terms.is_empty() }
}

impl Glossary {
    fn default_version() -> u32 { 2 }

    pub fn load(root: &Path) -> Glossary {
        let json = root.join("glossary.json");
        if let Ok(s) = std::fs::read_to_string(&json) {
            if let Ok(g) = serde_json::from_str::<Glossary>(&s) {
                return g;
            }
        }
        let txt = root.join("glossary.txt");
        if let Ok(s) = std::fs::read_to_string(&txt) {
            let terms = parse_terms(&s);
            let g = Glossary { version: 2, terms, settings: GlossarySettings::default() };
            let _ = g.save(root);
            return g;
        }
        Glossary::default()
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let path = root.join("glossary.json");
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, s).map_err(|e| format!("Не удалось сохранить {}: {e}", path.display()))
    }

    pub fn compile(&self) -> CompiledGlossary { CompiledGlossary::new(self) }

    pub fn is_empty(&self) -> bool { self.terms.iter().all(|t| !t.enabled || t.canonical.trim().is_empty()) }

    pub fn term_strings(&self) -> Vec<String> {
        self.terms.iter().filter(|t| t.enabled).map(|t| t.canonical.clone()).filter(|t| !t.trim().is_empty()).collect()
    }

    pub fn to_glossary_text(&self) -> String {
        let mut parts = Vec::new();
        for t in self.terms.iter().filter(|t| t.enabled) {
            if t.canonical.trim().is_empty() { continue; }
            if t.aliases.is_empty() {
                parts.push(t.canonical.clone());
            } else {
                parts.push(format!("{} (алиасы: {})", t.canonical, t.aliases.join(", ")));
            }
        }
        if parts.is_empty() { String::new() } else {
            format!("Словарь терминов и имён собственных (используй эти написания дословно): {}", parts.join("; "))
        }
    }

    pub fn add_term(&mut self, canonical: &str, aliases: Vec<String>, threshold: Option<f32>, enabled: bool) -> bool {
        let canonical = canonical.trim();
        if canonical.is_empty() { return false; }
        if let Some(t) = self.terms.iter_mut().find(|t| t.canonical.eq_ignore_ascii_case(canonical)) {
            for a in aliases {
                let a = a.trim().to_string();
                if !a.is_empty() && !t.aliases.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                    t.aliases.push(a);
                }
            }
            if threshold.is_some() { t.threshold = threshold; }
            t.enabled = enabled || t.enabled;
            return true;
        }
        let id = unique_id(self, canonical);
        self.terms.push(GlossaryTerm { id, canonical: canonical.to_string(), aliases, enabled, threshold });
        true
    }

    pub fn update_term(&mut self, id_or_canonical: &str, canonical: Option<String>, aliases: Option<Vec<String>>, threshold: Option<Option<f32>>, enabled: Option<bool>) -> bool {
        let Some(t) = self.terms.iter_mut().find(|t| t.id == id_or_canonical || t.canonical.eq_ignore_ascii_case(id_or_canonical)) else { return false; };
        if let Some(c) = canonical {
            let c = c.trim().to_string();
            if !c.is_empty() { t.canonical = c; }
        }
        if let Some(a) = aliases {
            t.aliases = a.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        }
        if let Some(th) = threshold { t.threshold = th; }
        if let Some(e) = enabled { t.enabled = e; }
        true
    }

    pub fn remove_term(&mut self, id_or_canonical: &str) -> bool {
        let before = self.terms.len();
        self.terms.retain(|t| t.id != id_or_canonical && !t.canonical.eq_ignore_ascii_case(id_or_canonical));
        self.terms.len() != before
    }

    pub fn find_term(&self, id_or_canonical: &str) -> Option<&GlossaryTerm> {
        self.terms.iter().find(|t| t.id == id_or_canonical || t.canonical.eq_ignore_ascii_case(id_or_canonical))
    }

    pub fn import_file(path: &Path) -> Result<Vec<GlossaryTerm>, String> {
        let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        match ext.as_str() {
            "json" => import_json(&s),
            "csv" => Ok(import_csv(&s)),
            _ => Ok(parse_terms(&s)),
        }
    }

    pub fn merge_terms(&mut self, terms: Vec<GlossaryTerm>) {
        for t in terms {
            let aliases = t.aliases.clone();
            self.add_term(&t.canonical, aliases, t.threshold, t.enabled);
        }
    }

    pub fn export_txt(&self, path: &Path) -> Result<(), String> {
        let mut out = String::new();
        for t in self.terms.iter().filter(|t| t.enabled) {
            out.push_str(&t.canonical);
            for a in &t.aliases { out.push('|'); out.push_str(a); }
            out.push('\n');
        }
        std::fs::write(path, out).map_err(|e| e.to_string())
    }

    pub fn export_csv(&self, path: &Path) -> Result<(), String> {
        let mut out = String::from("canonical,aliases,enabled,threshold\n");
        for t in &self.terms {
            let aliases = t.aliases.join(";").replace('"', "\"\"");
            out.push_str(&format!("\"{}\",\"{}\",{},{}\n", t.canonical.replace('"', "\"\""), aliases, t.enabled, t.threshold.map(|x| format!("{x}")).unwrap_or_default()));
        }
        std::fs::write(path, out).map_err(|e| e.to_string())
    }

    pub fn export_json(&self, path: &Path) -> Result<(), String> {
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| e.to_string())
    }
}

fn default_true() -> bool { true }

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() { out.extend(c.to_lowercase()); }
        else if !out.ends_with('_') { out.push('_'); }
    }
    out.trim_matches('_').to_string()
}

fn unique_id(g: &Glossary, canonical: &str) -> String {
    let base = slugify(canonical);
    let base = if base.is_empty() { "term".to_string() } else { base };
    if !g.terms.iter().any(|t| t.id == base) { return base; }
    for i in 2..10_000 {
        let id = format!("{base}-{i}");
        if !g.terms.iter().any(|t| t.id == id) { return id; }
    }
    format!("{base}-{}", crate::util::now_unix())
}

/// Legacy glossary.txt: one line per term; optional aliases after | or ;.
pub fn parse_terms(s: &str) -> Vec<GlossaryTerm> {
    let mut out: Vec<GlossaryTerm> = Vec::new();
    let mut temp = Glossary::default();
    for raw in s.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.eq_ignore_ascii_case("term") || line.eq_ignore_ascii_case("canonical") { continue; }
        let first = line.split('|').next().unwrap_or(line).split(';').next().unwrap_or(line).trim().trim_matches('"').trim();
        if first.is_empty() { continue; }
        if temp.terms.iter().any(|t| t.canonical.eq_ignore_ascii_case(first)) { continue; }
        let aliases: Vec<String> = line.split('|').skip(1).flat_map(|x| x.split(';')).map(|x| x.trim().to_string()).filter(|x| !x.is_empty() && !x.eq_ignore_ascii_case(first)).collect();
        let id = unique_id(&temp, first);
        temp.terms.push(GlossaryTerm { id, canonical: first.to_string(), aliases, enabled: true, threshold: None });
    }
    out.append(&mut temp.terms);
    out
}

fn import_json(s: &str) -> Result<Vec<GlossaryTerm>, String> {
    if let Ok(g) = serde_json::from_str::<Glossary>(s) {
        return Ok(g.terms);
    }
    let v: serde_json::Value = serde_json::from_str(s).map_err(|e| format!("Некорректный JSON словаря: {e}"))?;
    let arr = v.as_array().ok_or_else(|| "JSON словаря должен быть объектом или массивом".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        if let Some(text) = item.as_str() {
            let mut g = Glossary::default();
            if g.add_term(text, Vec::new(), None, true) { out.extend(g.terms); }
        } else if let Ok(t) = serde_json::from_value::<GlossaryTerm>(item.clone()) {
            out.push(t);
        } else if let Some(text) = item.get("canonical").and_then(|x| x.as_str()).or_else(|| item.get("term").and_then(|x| x.as_str())) {
            let aliases = item.get("aliases").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let mut g = Glossary::default();
            if g.add_term(text, aliases, None, true) { out.extend(g.terms); }
        }
    }
    Ok(out)
}

fn import_csv(s: &str) -> Vec<GlossaryTerm> {
    let mut out = Vec::new();
    let mut g = Glossary::default();
    for (i, line) in s.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() { continue; }
        let cells = split_csv(line);
        if i == 0 && cells.first().map(|x| x.to_lowercase().contains("canonical") || x.to_lowercase() == "term").unwrap_or(false) { continue; }
        let canonical = cells.first().cloned().unwrap_or_default();
        if canonical.trim().is_empty() { continue; }
        let aliases = cells.get(1).map(|x| x.split(';').map(|y| y.trim().to_string()).filter(|y| !y.is_empty()).collect()).unwrap_or_default();
        let enabled = cells.get(2).map(|x| !matches!(x.trim().to_lowercase().as_str(), "false" | "0" | "no" | "off")).unwrap_or(true);
        let threshold = cells.get(3).and_then(|x| x.trim().parse::<f32>().ok());
        let id = unique_id(&g, canonical.trim());
        g.terms.push(GlossaryTerm { id, canonical: canonical.trim().to_string(), aliases, enabled, threshold });
    }
    out.append(&mut g.terms);
    out
}

fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if quoted && chars.peek() == Some(&'"') { cur.push('"'); let _ = chars.next(); }
                else { quoted = !quoted; }
            }
            ',' if !quoted => { out.push(std::mem::take(&mut cur)); }
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        let root = std::path::PathBuf::from("tmp").join(format!("test-glossary-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn glossary_v2_round_trip() {
        let root = test_root("roundtrip");
        let mut g = Glossary::default();
        assert!(g.add_term("Битрикс24", vec!["би трикс".into(), "b3x".into()], Some(0.9), true));
        g.settings.threshold = 0.77;
        g.save(&root).unwrap();
        let loaded = Glossary::load(&root);
        assert_eq!(loaded.terms.len(), 1);
        assert_eq!(loaded.terms[0].canonical, "Битрикс24");
        assert_eq!(loaded.terms[0].aliases.len(), 2);
        assert_eq!(loaded.settings.threshold, 0.77);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_txt_migrates_to_json() {
        let root = test_root("legacy");
        std::fs::write(root.join("glossary.txt"), "GigaAM\nБитрикс24|би трикс\n").unwrap();
        let g = Glossary::load(&root);
        assert_eq!(g.terms.len(), 2);
        assert!(g.find_term("Битрикс24").is_some());
        assert!(root.join("glossary.json").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn import_export_txt_csv_json() {
        let root = test_root("formats");
        let mut g = Glossary::default();
        g.add_term("PROTOFON", vec!["прото фон".into()], None, true);
        g.add_term("1С", vec!["один эс".into()], Some(0.8), true);
        for ext in ["txt", "csv", "json"] {
            let p = root.join(format!("glossary.{ext}"));
            match ext {
                "txt" => g.export_txt(&p).unwrap(),
                "csv" => g.export_csv(&p).unwrap(),
                _ => g.export_json(&p).unwrap(),
            }
            let terms = Glossary::import_file(&p).unwrap();
            assert!(terms.iter().any(|t| t.canonical == "PROTOFON"), "{ext} потерял PROTOFON");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn disabled_term_is_not_compiled() {
        let mut g = Glossary::default();
        g.add_term("PROTOFON", vec![], None, true);
        g.add_term("Секрет", vec![], None, false);
        let c = g.compile();
        assert_eq!(c.terms.len(), 1);
        assert_eq!(c.terms[0].canonical, "PROTOFON");
    }

    #[test]
    fn per_term_threshold_overrides_global() {
        let mut g = Glossary::default();
        g.settings.threshold = 0.9;
        g.add_term("PROTOFON", vec![], Some(0.6), true);
        let c = g.compile();
        assert!(c.terms[0].threshold < 0.9);
    }
}
