# Очистка ПДн локальной LLM и выбор модели по этапам — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Добавить в PROTOFON выбор LLM по этапам (рефайнинг, протокол, очистка ПДн), чанкованный рефайнинг локальной моделью, очистку ПДн только локальной LLM с нумерованными маркерами и отдельным детерминированным словарём замен, а также протокол, который всегда использует актуальный рабочий текст.

**Architecture:** Новые модули `src/chunking.rs` (нарезка с контекстным перекрытием) и `src/pii.rs` (словарь, нумерация маркеров, предупреждения); `src/llm.rs` получает `Stage`/`StageModel`/`resolve_stage`; `src/llm_server.rs` прокидывает реальный `llm_ctx_size`; `src/postprocess.rs` получает `run_engine` с подменным `LlmEngine` и `choose_stage_input`; `src/engine.rs` хранит `working_text`; `src/ipc.rs` связывает стадии, архивы и словарь; UI размещает всё в «Моделях и настройках» и добавляет кнопки «Очистить ПДн».

**Tech Stack:** Rust 2021 (binary crate, unit-тесты `cargo test`), serde/serde_json/toml, regex, локальный llama-server, встроенный HTML/JS UI без сборщика.

**Spec:** docs/superpowers/specs/2026-12-28-pii-redaction-and-stage-models-design.md

## Global Constraints

- Все файлы проекта — только внутри D:/AI/PROTOFON; техническая документация обновляется в FULL_TECH_DOC.md.
- Очистка ПДн использует ТОЛЬКО локальную модель; значение `"cloud"` для `pii_model` запрещено и в UI, и в резолвере.
- PII-маркеры: `[ФИО_1]`, `[ФАМИЛИЯ_1]`, `[EMAIL_1]`, `[ТЕЛЕФОН_1]`; нумерация раздельная по категориям, сквозная по чанкам.
- Словарь замен применяется детерминированно в Rust после нумерации маркеров; длинные фразы раньше коротких, регистронезависимо, по границам слов; `$` в маркере не интерпретируется.
- Один `.refined.txt` в архиве перезаписывается этапами refine→PII; протокол всегда получает актуальный `.refined.txt`/`working_text`, а не raw и не устаревший этап.
- Refine чанкуется только для локальной модели; PII чанкуется всегда; протокол — всегда один вызов.
- Команды сборки/тестов: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test` (cargo не в PATH).
- Коммиты — только файлы текущей задачи; в рабочем дереве есть чужие незакоммиченные изменения (docs--PROTOFON, dist/setup.exe) — их не трогать и не коммитить.

## File Structure

- Create: `src/chunking.rs` — нарезка текста на чанки (чистые функции, без ФС и LLM).
- Create: `src/pii.rs` — словарь замен ПДн, нормализация/нумерация маркеров, проверка остатков (чистые функции + ФС для словаря).
- Modify: `src/config.rs` — новые поля конфигурации и дефолты.
- Modify: `src/prompts.rs` — встроенный шаблон `pii`.
- Modify: `src/llm.rs` — `Stage`, `StageModel`, `resolve_stage`, `create_for_stage`, `ctx_size` в `LlamaServerEngine`.
- Modify: `src/llm_server.rs` — `ctx_size` в `ensure_running`/`warm`/`chat`/`ServerState`.
- Modify: `src/postprocess.rs` — `run_engine`, `run_stage`, `choose_stage_input`, стадии, чанки, предупреждения.
- Modify: `src/engine.rs` — `working_text` в `Session`.
- Modify: `src/ipc.rs` — `postprocess`, команды `pii_dict_*`, `boot`, `save_config`, сброс/копирование `working_text`.
- Modify: `src/main.rs` — `mod chunking; mod pii;`.
- Modify: `src/ui/index.html` — панели настроек, кнопки, JS.
- Modify: `FULL_TECH_DOC.md` — описание новых модулей/полей/команд/пайплайна.

---

### Task 1: Конфигурация этапов и чанкинга

**Files:**
- Modify: `src/config.rs`
- Modify: `src/ipc.rs` (функция `save_config`)
- Test: `src/config.rs` (модуль `tests`)

**Interfaces:**
- Produces: поля `Config.refine_model: String`, `Config.protocol_model: String`, `Config.pii_model: String`, `Config.llm_chunk_ratio: f32`, `Config.llm_chunk_overlap_chars: usize`.
- Consumes: ничего.

- [ ] **Step 1: Написать падающий тест в `src/config.rs`**

В конец `src/config.rs` добавить:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_without_new_fields_gets_defaults() {
        let path = std::env::temp_dir().join(format!("protofon-config-old-{}.toml", std::process::id()));
        std::fs::write(&path, "models_dir = `m`
llm_engine = `local`
").unwrap();
        let cfg = Config::load(&path);
        assert_eq!(cfg.refine_model, "");
        assert_eq!(cfg.protocol_model, "");
        assert_eq!(cfg.pii_model, "");
        assert_eq!(cfg.llm_chunk_ratio, 0.5);
        assert_eq!(cfg.llm_chunk_overlap_chars, 300);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn new_config_fields_round_trip() {
        let path = std::env::temp_dir().join(format!("protofon-config-new-{}.toml", std::process::id()));
        let mut cfg = Config::default();
        cfg.refine_model = "D:/models/a.gguf".into();
        cfg.protocol_model = "cloud".into();
        cfg.pii_model = "D:/models/pii.gguf".into();
        cfg.llm_chunk_ratio = 0.6;
        cfg.llm_chunk_overlap_chars = 450;
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path);
        assert_eq!(loaded.refine_model, "D:/models/a.gguf");
        assert_eq!(loaded.protocol_model, "cloud");
        assert_eq!(loaded.pii_model, "D:/models/pii.gguf");
        assert_eq!(loaded.llm_chunk_ratio, 0.6);
        assert_eq!(loaded.llm_chunk_overlap_chars, 450);
        let _ = std::fs::remove_file(&path);
    }
}
```

- [ ] **Step 2: Убедиться, что тест падает**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test config::tests -- --nocapture`
Expected: FAIL компиляции — у `Config` нет полей `refine_model`, `llm_chunk_ratio` и т.д.

- [ ] **Step 3: Добавить поля и дефолты в `src/config.rs`**

В структуру `Config` после `pub llm_cloud_model: String,` добавить:

```rust
    /// Модель этапа рефайнинга: "" = как основная LLM, "cloud" = облачная, иначе путь к GGUF.
    #[serde(default)]
    pub refine_model: String,
    /// Модель этапа протокола: "" = как основная LLM, "cloud" = облачная, иначе путь к GGUF.
    #[serde(default)]
    pub protocol_model: String,
    /// Локальная модель очистки ПДн: "" = основная локальная, иначе путь к GGUF. "cloud" запрещён.
    #[serde(default)]
    pub pii_model: String,
    /// Доля контекстного окна на один чанк (0.05..0.9).
    #[serde(default = "default_chunk_ratio")]
    pub llm_chunk_ratio: f32,
    /// Перекрытие-контекст между чанками, символов.
    #[serde(default = "default_chunk_overlap_chars")]
    pub llm_chunk_overlap_chars: usize,
```

В `impl Default for Config` после `llm_cloud_model: String::new(),` добавить:

```rust
            refine_model: String::new(),
            protocol_model: String::new(),
            pii_model: String::new(),
            llm_chunk_ratio: 0.5,
            llm_chunk_overlap_chars: 300,
```

Рядом с `fn default_true()` добавить:

```rust
fn default_chunk_ratio() -> f32 { 0.5 }
fn default_chunk_overlap_chars() -> usize { 300 }
```

- [ ] **Step 4: Прокинуть поля в `save_config` (`src/ipc.rs`)**

В функции `save_config`, после строки с `llm_cloud_model`, добавить:

```rust
    if let Some(v) = args.get("refine_model").and_then(|x| x.as_str()) { cfg.refine_model = v.to_string(); }
    if let Some(v) = args.get("protocol_model").and_then(|x| x.as_str()) { cfg.protocol_model = v.to_string(); }
    if let Some(v) = args.get("pii_model").and_then(|x| x.as_str()) { cfg.pii_model = v.to_string(); }
    if let Some(v) = args.get("llm_chunk_ratio").and_then(|x| x.as_f64()) { cfg.llm_chunk_ratio = (v as f32).clamp(0.05, 0.9); }
    if let Some(v) = args.get("llm_chunk_overlap_chars").and_then(|x| x.as_u64()) { cfg.llm_chunk_overlap_chars = v as usize; }
```

- [ ] **Step 5: Запустить тесты и убедиться, что проходят**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test config::tests`
Expected: PASS (2 теста).

- [ ] **Step 6: Коммит**

```powershell
git add -- src/config.rs src/ipc.rs
git commit -m "feat(config): add per-stage LLM model and chunk settings"
```

---

### Task 2: Модуль нарезки на чанки

**Files:**
- Create: `src/chunking.rs`
- Modify: `src/main.rs` (добавить `mod chunking;`)
- Test: `src/chunking.rs`

**Interfaces:**
- Consumes: `crate::config::Config` (`llm_ctx_size`, `llm_chunk_ratio`).
- Produces: `CHARS_PER_TOKEN: f32 = 2.0`, `MIN_MAX_CHARS: usize = 500`, `Chunk { body: String, context: String, join_with_next: String }`, `max_chars(ctx_size: u32, ratio: f32) -> usize`, `effective_max_chars(cfg: &Config) -> usize`, `chunk_text(text: &str, max_chars: usize, overlap_chars: usize) -> Vec<Chunk>`.

- [ ] **Step 1: Создать `src/chunking.rs` с тестами и реализацией**

```rust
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
            end = pos + 1;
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
}
```

- [ ] **Step 2: Добавить модуль в `src/main.rs`**

После `mod batch;` добавить строку:

```rust
mod chunking;
```

- [ ] **Step 3: Запустить тесты чанкинга**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test chunking::tests`
Expected: PASS (5 тестов).

- [ ] **Step 4: Коммит**

```powershell
git add -- src/chunking.rs src/main.rs
git commit -m "feat(chunking): split transcript into context-aware chunks"
```

---

### Task 3: Модуль очистки ПДн (словарь, маркеры, предупреждения)

**Files:**
- Create: `src/pii.rs`
- Modify: `src/main.rs` (добавить `mod pii;`)
- Test: `src/pii.rs`

**Interfaces:**
- Consumes: `crate::util::now_unix()` (для уникального id), `regex`, `serde_json`.
- Produces: `PiiDictEntry { id, from, to, enabled }`, `PiiDictionary { version, entries }` с `path/load/save/add/update/remove`; `apply_dictionary(&str, &PiiDictionary) -> String`; `normalize_markers(&str) -> String`; `remaining_sensitive_warnings(&str) -> Vec<String>`; `postprocess_pii_output(&str, &PiiDictionary) -> (String, Vec<String>)`.

- [ ] **Step 1: Создать `src/pii.rs` с тестами и реализацией**

```rust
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
pub fn apply_dictionary(text: &str, dict: &PiiDictionary) -> String {
    let mut out = text.to_string();
    let mut entries: Vec<&PiiDictEntry> = dict.entries.iter()
        .filter(|e| e.enabled && !e.from.trim().is_empty() && !e.to.trim().is_empty())
        .collect();
    entries.sort_by(|a, b| b.from.trim().chars().count().cmp(&a.from.trim().chars().count()));
    for e in entries {
        let pattern = format!(r"(?i)\b{}\b", regex::escape(e.from.trim()));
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
    regex::Regex::new(r"(?i)\[\s*(ФИО|ФАМИЛИЯ|EMAIL|ТЕЛЕФОН)\s*(?:_(\d+)|:\s*([^\]\r\n]+?)\s*)\]").expect("валидный regex маркеров ПДн")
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
    let email_re = regex::Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}").expect("email regex");
    let email_count = email_re.find_iter(text).count();
    if email_count > 0 { warnings.push(format!("В тексте остались фрагменты, похожие на email: {email_count}")); }
    let phone_re = regex::Regex::new(r"\+?\d[\d\s()\-]{8,}\d").expect("phone regex");
    let phone_count = phone_re.find_iter(text).filter(|m| {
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
}
```

- [ ] **Step 2: Добавить модуль в `src/main.rs`**

После `mod phonetic;` (или рядом с другими `mod`) добавить:

```rust
mod pii;
```

- [ ] **Step 3: Запустить тесты ПДн-модуля**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test pii::tests`
Expected: PASS (7 тестов).

- [ ] **Step 4: Коммит**

```powershell
git add -- src/pii.rs src/main.rs
git commit -m "feat(pii): add redaction dictionary and marker numbering"
```

---

### Task 4: Встроенный промпт `pii`

**Files:**
- Modify: `src/prompts.rs`
- Test: `src/prompts.rs`

**Interfaces:**
- Produces: `DEFAULT_PII_ID = "pii"`, `BUILTIN_PII: &str`; `default_templates()` возвращает 3 встроенных шаблона (refine, protocol, pii); `delete` не удаляет `pii`.
- Consumes: существующий механизм `load_all/save/reset_default`.

- [ ] **Step 1: Обновить/добавить тесты в `src/prompts.rs`**

В существующем тесте `load_all_always_includes_builtins_and_reads_customized_bodies` заменить:

```rust
        assert_eq!(templates.iter().filter(|t| t.builtin).count(), 2);
        assert_eq!(templates[0].id, DEFAULT_REFINE_ID);
        assert_eq!(templates[1].id, DEFAULT_PROTOCOL_ID);
```

на:

```rust
        assert_eq!(templates.iter().filter(|t| t.builtin).count(), 3);
        assert_eq!(templates[0].id, DEFAULT_REFINE_ID);
        assert_eq!(templates[1].id, DEFAULT_PROTOCOL_ID);
        assert_eq!(templates[2].id, DEFAULT_PII_ID);
```

И добавить два теста:

```rust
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
```

- [ ] **Step 2: Убедиться, что тесты падают**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test prompts::tests`
Expected: FAIL компиляции — нет `DEFAULT_PII_ID`/`BUILTIN_PII`.

- [ ] **Step 3: Реализовать в `src/prompts.rs`**

После `pub const DEFAULT_PROTOCOL_ID: &str = "protocol";` добавить:

```rust
pub const DEFAULT_PII_ID: &str = "pii";

pub const BUILTIN_PII: &str = "Ты — специалист по защите персональных данных.\nНайди в тексте персональные данные и разметь их строго по правилам:\n- ФИО целиком (имя, отчество, фамилия) → [ФИО:исходное значение]\n- отдельная фамилия → [ФАМИЛИЯ:исходное значение]\n- адрес электронной почты → [EMAIL:исходное значение]\n- телефонный номер → [ТЕЛЕФОН:исходное значение]\nОстальной текст не меняй, не сокращай и не перефразируй.\nВерни только обработанный текст без пояснений.\n\nДата: {{date}}\n\nТекст:\n{{transcript}}";
```

В `default_templates()` добавить третий элемент в `vec![...]`:

```rust
        PromptTemplate { id: DEFAULT_PII_ID.into(), name: "Очистка персональных данных".into(), body: BUILTIN_PII.into(), builtin: true },
```

В `delete()` заменить условие защиты:

```rust
    if id == DEFAULT_REFINE_ID || id == DEFAULT_PROTOCOL_ID || id == DEFAULT_PII_ID { return Err("Встроенный шаблон удалить нельзя".into()); }
```

- [ ] **Step 4: Запустить тесты промптов**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test prompts::tests`
Expected: PASS (4 теста).

- [ ] **Step 5: Коммит**

```powershell
git add -- src/prompts.rs
git commit -m "feat(prompts): add built-in PII redaction template"
```

---

### Task 5: Резолвер модели по этапам и реальный `ctx_size` в llama-server

**Files:**
- Modify: `src/llm.rs`
- Modify: `src/llm_server.rs`
- Modify: `src/ipc.rs` (арм `llm_warm`)
- Modify: `src/postprocess.rs` (вызовы `llm_server::warm` в `prewarm_llm`/`warm_llm`)
- Test: `src/llm.rs`

**Interfaces:**
- Produces: `llm::Stage { Refine, Protocol, Pii }`, `llm::StageModel { Local { exe, model, port, gpu_layers, idle_seconds, ctx_size }, Cloud { base_url, api_key, model } }`, `StageModel::is_local()`, `StageModel::into_engine()`, `llm::resolve_stage(&Config, &Path, Stage) -> Result<StageModel, String>`, `llm::create_for_stage(&Config, &Path, Stage) -> Result<(Box<dyn LlmEngine>, bool), String>`; `LlamaServerEngine.ctx_size: u32`; `llm_server::{ensure_running,warm,chat}` принимают `ctx_size: u32`.
- Consumes: `Config` из Task 1, `pick_gguf`/`resolve_server_exe` из `llm.rs`.

- [ ] **Step 1: Написать падающие тесты в `src/llm.rs`**

В конец `src/llm.rs` добавить:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn temp_models(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("protofon-llm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.gguf"), b"x").unwrap();
        dir
    }

    #[test]
    fn refine_stage_follows_main_engine_and_explicit_cloud() {
        let models = temp_models("refine");
        let mut cfg = crate::config::Config::default();
        cfg.llm_engine = "cloud".into();
        cfg.llm_cloud_url = "http://localhost:1/v1".into();
        assert!(matches!(resolve_stage(&cfg, &models, Stage::Refine).unwrap(), StageModel::Cloud { .. }));
        cfg.refine_model = "cloud".into();
        assert!(matches!(resolve_stage(&cfg, &models, Stage::Refine).unwrap(), StageModel::Cloud { .. }));
        cfg.llm_engine = "local".into();
        cfg.refine_model = "".into();
        cfg.llm_model_path = models.join("model.gguf").display().to_string();
        cfg.llm_ctx_size = 4096;
        let plan = resolve_stage(&cfg, &models, Stage::Refine).unwrap();
        assert!(matches!(plan, StageModel::Local { ctx_size, .. } if ctx_size == 4096));
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn pii_stage_rejects_cloud_and_falls_back_to_local_main() {
        let models = temp_models("pii");
        let mut cfg = crate::config::Config::default();
        cfg.pii_model = "cloud".into();
        assert!(resolve_stage(&cfg, &models, Stage::Pii).unwrap_err().contains("локальной"));
        cfg.pii_model = "".into();
        cfg.llm_engine = "cloud".into();
        cfg.llm_cloud_url = "http://localhost:1/v1".into();
        cfg.llm_model_path = models.join("model.gguf").display().to_string();
        assert!(resolve_stage(&cfg, &models, Stage::Pii).unwrap().is_local());
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn missing_explicit_model_file_is_error() {
        let models = temp_models("missing");
        let mut cfg = crate::config::Config::default();
        cfg.protocol_model = models.join("nope.gguf").display().to_string();
        assert!(resolve_stage(&cfg, &models, Stage::Protocol).unwrap_err().contains("не найден"));
        let _ = std::fs::remove_dir_all(&models);
    }
}
```

- [ ] **Step 2: Убедиться, что тесты падают**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test llm::tests`
Expected: FAIL компиляции — нет `Stage`, `StageModel`, `resolve_stage`.

- [ ] **Step 3: Реализовать `src/llm.rs`**

В `LlamaServerEngine` добавить поле `pub ctx_size: u32,` и передать его в `chat`:

```rust
impl LlmEngine for LlamaServerEngine {
    fn name(&self) -> &str { "llama.cpp (сервер)" }
    fn generate(&self, req: &LlmRequest) -> Result<String, String> {
        crate::llm_server::chat(&self.exe, &self.model, self.port, self.gpu_layers, self.idle_seconds, self.ctx_size, &req.system, &req.prompt, req.max_tokens)
    }
}
```

Перед `pub fn resolve_server_exe(...)` добавить:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage { Refine, Protocol, Pii }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageModel {
    Local { exe: PathBuf, model: PathBuf, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32 },
    Cloud { base_url: String, api_key: String, model: String },
}

impl StageModel {
    pub fn is_local(&self) -> bool { matches!(self, StageModel::Local { .. }) }
    pub fn into_engine(self) -> Box<dyn LlmEngine> {
        match self {
            StageModel::Local { exe, model, port, gpu_layers, idle_seconds, ctx_size } => Box::new(LlamaServerEngine { exe, model, port, gpu_layers, idle_seconds, ctx_size }),
            StageModel::Cloud { base_url, api_key, model } => Box::new(OpenAiCompatEngine { base_url, api_key, model }),
        }
    }
}

pub fn resolve_stage(cfg: &crate::config::Config, models_dir: &std::path::Path, stage: Stage) -> Result<StageModel, String> {
    let raw = match stage {
        Stage::Refine => cfg.refine_model.trim(),
        Stage::Protocol => cfg.protocol_model.trim(),
        Stage::Pii => cfg.pii_model.trim(),
    };
    let wants_cloud = raw.eq_ignore_ascii_case("cloud");
    if stage == Stage::Pii && wants_cloud {
        return Err("Очистка ПДн доступна только локальной моделью".into());
    }
    let use_cloud = match stage {
        Stage::Pii => false,
        Stage::Refine | Stage::Protocol => wants_cloud || (raw.is_empty() && cfg.llm_engine == "cloud"),
    };
    if use_cloud {
        if cfg.llm_cloud_url.trim().is_empty() { return Err("Не указан base_url облачного LLM".into()); }
        return Ok(StageModel::Cloud { base_url: cfg.llm_cloud_url.clone(), api_key: cfg.llm_cloud_key.clone(), model: cfg.llm_cloud_model.clone() });
    }
    let model = if !raw.is_empty() && !wants_cloud {
        PathBuf::from(raw)
    } else if !cfg.llm_model_path.trim().is_empty() {
        PathBuf::from(&cfg.llm_model_path)
    } else {
        pick_gguf(models_dir).ok_or_else(|| "Не найден локальный файл LLM (GGUF). Укажите путь в настройках или скачайте модель.".to_string())?
    };
    if !model.exists() { return Err(format!("Файл модели LLM не найден: {}", model.display())); }
    Ok(StageModel::Local {
        exe: resolve_server_exe(cfg),
        model,
        port: cfg.llm_server_port,
        gpu_layers: cfg.llm_gpu_layers,
        idle_seconds: cfg.llm_idle_seconds,
        ctx_size: cfg.llm_ctx_size,
    })
}

pub fn create_for_stage(cfg: &crate::config::Config, models_dir: &std::path::Path, stage: Stage) -> Result<(Box<dyn LlmEngine>, bool), String> {
    let plan = resolve_stage(cfg, models_dir, stage)?;
    let local = plan.is_local();
    Ok((plan.into_engine(), local))
}
```

В существующем `create(...)` добавить `ctx_size: cfg.llm_ctx_size` в конструктор `LlamaServerEngine`:

```rust
    Ok(Box::new(LlamaServerEngine { exe, model, port: cfg.llm_server_port, gpu_layers: cfg.llm_gpu_layers, idle_seconds: cfg.llm_idle_seconds, ctx_size: cfg.llm_ctx_size }))
```

- [ ] **Step 4: Прокинуть `ctx_size` в `src/llm_server.rs`**

В `struct ServerState` добавить `ctx_size: u32,`.

Сигнатуры и проверки:

```rust
pub fn ensure_running(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32) -> Result<bool, String> {
    // ...
    let same = st.port == port && st.model == model && st.gpu_layers == gpu_layers && st.ctx_size == ctx_size;
    // ...
    // в оба конструктора ServerState добавить: ctx_size,
    // ...
    // при спавне процесса параметр --ctx-size берётся из ctx_size
}

pub fn warm(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32) -> Result<LlmServerStatus, String> {
    ensure_running(exe, model, port, gpu_layers, idle_seconds, ctx_size)?;
    // ...
}

pub fn chat(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32, system: &str, prompt: &str, max_tokens: u32) -> Result<String, String> {
    ensure_running(exe, model, port, gpu_layers, idle_seconds, ctx_size)?;
    // ...
}
```

Точные места в `src/llm_server.rs`:
- `struct ServerState { child, port, model, gpu_layers, ctx_size: u32, last_error }`;
- в `ensure_running`: `let same = ... && st.ctx_size == ctx_size;`; в обоих `ServerState { ... }` добавить `ctx_size`;
- `warm`: добавить параметр `ctx_size: u32` и передать в `ensure_running`;
- `chat`: добавить параметр `ctx_size: u32` перед `system` и передать в `ensure_running`.

- [ ] **Step 5: Обновить вызовы `llm_server`**

В `src/postprocess.rs`:
- `prewarm_llm`: перед `std::thread::spawn` добавить `let ctx = session.cfg.llm_ctx_size;` и вызвать `crate::llm_server::warm(&exe, &model, port, gpu_layers, idle, ctx)`.
- `warm_llm`: `crate::llm_server::warm(&exe, &model, session.cfg.llm_server_port, session.cfg.llm_gpu_layers, session.cfg.llm_idle_seconds, session.cfg.llm_ctx_size)`.

В `src/ipc.rs`, арм `"llm_warm"`: в вызов `crate::llm_server::warm(...)` добавить последним аргументом `s.cfg.llm_ctx_size` после `s.cfg.llm_idle_seconds`.

- [ ] **Step 6: Запустить тесты**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test`
Expected: PASS (все существующие + 3 новых теста `llm::tests`).

- [ ] **Step 7: Коммит**

```powershell
git add -- src/llm.rs src/llm_server.rs src/ipc.rs src/postprocess.rs
git commit -m "feat(llm): per-stage model resolver and real llama-server ctx size"
```

---

### Task 6: Стадийная обработка в `postprocess` (чанки, ПДн, выбор входа)

**Files:**
- Modify: `src/postprocess.rs`
- Test: `src/postprocess.rs`

**Interfaces:**
- Consumes: `llm::{LlmEngine, LlmRequest, Stage}`, `llm::create_for_stage`, `chunking::{chunk_text, max_chars, CHARS_PER_TOKEN}`, `pii::{PiiDictionary, postprocess_pii_output}`, `prompts::{load_all, render}`.
- Produces: `PostprocessOutput { text, prompt_id, warnings: Vec<String> }`; `stage_for_prompt(&str) -> Stage`; `choose_stage_input(Stage, Option<&str>, &str, Option<&str>, Option<&str>) -> String`; `clean_llm_output(&str, &str) -> String`; `run_engine(...) -> Result<PostprocessOutput, String>`; `run_stage(&Arc<Session>, &str, &str) -> Result<PostprocessOutput, String>`; тонкая обёртка `run(...)` для совместимости.

- [ ] **Step 1: Написать падающие тесты в `src/postprocess.rs`**

В конец `src/postprocess.rs` добавить:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct FakeEngine {
        calls: Arc<Mutex<Vec<LlmRequest>>>,
        reply: Box<dyn Fn(&LlmRequest) -> String + Send + Sync>,
    }
    impl llm::LlmEngine for FakeEngine {
        fn name(&self) -> &str { "fake" }
        fn generate(&self, req: &LlmRequest) -> Result<String, String> {
            self.calls.lock().unwrap().push(req.clone());
            Ok((self.reply)(req))
        }
    }
    fn fake(calls: &Arc<Mutex<Vec<LlmRequest>>>, reply: impl Fn(&LlmRequest) -> String + Send + Sync + 'static) -> FakeEngine {
        FakeEngine { calls: calls.clone(), reply: Box::new(reply) }
    }

    #[test]
    fn local_refine_splits_long_text_into_chunks() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "ОТВЕТ".to_string());
        let input = "строка\n".repeat(300);
        let out = run_engine("refine", &input, "{{transcript}}", "", "2026", &engine, true, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        assert!(calls.lock().unwrap().len() > 1);
        assert!(out.text.contains("ОТВЕТ"));
    }

    #[test]
    fn cloud_refine_and_protocol_are_single_calls() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "ОК".to_string());
        let input = "строка\n".repeat(300);
        run_engine("refine", &input, "{{transcript}}", "", "2026", &engine, false, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        run_engine("protocol", "АКТУАЛЬНЫЙ ТЕКСТ", "{{transcript}}", "", "2026", &engine, false, 1000, 0.5, 10, &crate::pii::PiiDictionary::default()).unwrap();
        let calls_guard = calls.lock().unwrap();
        assert_eq!(calls_guard.len(), 2);
        assert!(calls_guard[1].prompt.contains("АКТУАЛЬНЫЙ ТЕКСТ"));
    }

    #[test]
    fn pii_runs_chunks_numbers_markers_and_applies_dictionary() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = fake(&calls, |_| "[ФИО:Иван Петров] звонил, почта ivan@example.com, секрет".to_string());
        let mut dict = crate::pii::PiiDictionary::default();
        dict.add("секрет", "[СКРЫТО]", true).unwrap();
        let input = "строка\n".repeat(300);
        let out = run_engine("pii", &input, "{{transcript}}", "", "2026", &engine, true, 1000, 0.5, 10, &dict).unwrap();
        assert!(calls.lock().unwrap().len() > 1);
        assert!(out.text.matches("[ФИО_1]").count() >= 2);
        assert!(out.text.contains("[СКРЫТО]"));
        assert!(out.warnings.iter().any(|w| w.contains("email")));
    }

    #[test]
    fn choose_stage_input_prefers_latest_working_text() {
        assert_eq!(choose_stage_input(llm::Stage::Refine, None, "RAW", Some("REF"), Some("WORK")), "RAW");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, "RAW", Some("PII"), Some("WORK")), "PII");
        assert_eq!(choose_stage_input(llm::Stage::Pii, None, "RAW", None, Some("WORK")), "WORK");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, "RAW", None, None), "RAW");
        assert_eq!(choose_stage_input(llm::Stage::Pii, Some("SEL"), "RAW", Some("REF"), None), "SEL");
    }

    #[test]
    fn refined_file_overwrite_is_seen_by_protocol_input() {
        let root = std::env::temp_dir().join(format!("protofon-stage-input-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let raw = "RAW";
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, None, None), "RAW");
        crate::engine::save_archive_processed(&root, "a.txt", "refined", "REFINE").unwrap();
        let refined = crate::engine::read_archive_processed(&root, "a.txt", "refined");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, refined.as_deref(), None), "REFINE");
        crate::engine::save_archive_processed(&root, "a.txt", "refined", "PII").unwrap();
        let refined = crate::engine::read_archive_processed(&root, "a.txt", "refined");
        assert_eq!(choose_stage_input(llm::Stage::Protocol, None, raw, refined.as_deref(), None), "PII");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn clean_llm_output_strips_fences_and_prefixes() {
        assert_eq!(clean_llm_output("```text\nПривет\n```", "refine"), "Привет");
        assert_eq!(clean_llm_output("Очищенный текст: Привет", "pii"), "Привет");
    }
}
```

- [ ] **Step 2: Убедиться, что тесты падают**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test postprocess::tests`
Expected: FAIL компиляции — нет `run_engine`, `choose_stage_input`, поля `warnings` и т.д.

- [ ] **Step 3: Переписать `src/postprocess.rs`**

В импорты добавить `use crate::chunking;` (рядом с `use crate::prompts;`).

Заменить блок `pub struct PostprocessOutput { ... }` и функцию `pub fn run(...) { ... }` целиком на:

```rust
pub struct PostprocessOutput {
    pub text: String,
    pub prompt_id: String,
    pub warnings: Vec<String>,
}

const PROTOCOL_SYSTEM: &str = "Ты — помощник по протоколированию встреч. Отвечай на русском языке.";
const PII_SYSTEM: &str = "Ты — специалист по защите персональных данных. Верни только обработанный текст без пояснений. Заменяй: ФИО целиком → [ФИО:исходное значение], отдельную фамилию → [ФАМИЛИЯ:исходное значение], email → [EMAIL:исходное значение], телефон → [ТЕЛЕФОН:исходное значение]. Остальной текст не изменяй, не сокращай и не перефразируй.";

pub fn stage_for_prompt(prompt_id: &str) -> llm::Stage {
    match prompt_id {
        "protocol" => llm::Stage::Protocol,
        "pii" => llm::Stage::Pii,
        _ => llm::Stage::Refine,
    }
}

pub fn choose_stage_input(stage: llm::Stage, selection: Option<&str>, raw: &str, refined: Option<&str>, working: Option<&str>) -> String {
    if let Some(sel) = selection { return sel.to_string(); }
    match stage {
        llm::Stage::Refine => raw.to_string(),
        llm::Stage::Pii | llm::Stage::Protocol => {
            if let Some(r) = refined { r.to_string() }
            else if let Some(w) = working { w.to_string() }
            else { raw.to_string() }
        }
    }
}

fn max_tokens_for(body: &str) -> u32 {
    let tokens = body.chars().count() as f32 / chunking::CHARS_PER_TOKEN;
    (tokens * 1.5 + 128.0).round().clamp(256.0, 4096.0) as u32
}

pub fn clean_llm_output(raw: &str, prompt_id: &str) -> String {
    let mut clean = raw.trim().to_string();
    if clean.starts_with("```") {
        clean = clean.trim_matches('`').trim().to_string();
        if let Some(rest) = clean.split_once('\n') { clean = rest.1.trim().to_string(); }
    }
    let prefixes: &[&str] = if prompt_id == "pii" {
        &["Обработанный текст:", "Очищенный текст:", "Текст:"]
    } else if prompt_id == "refine" {
        &["Расшифровка:", "Очищенный текст:", "Отредактированный текст:", "Текст:"]
    } else { &[] };
    for p in prefixes {
        if let Some(rest) = clean.strip_prefix(p) { clean = rest.trim_start().to_string(); }
    }
    clean
}

fn rendered_chunk_prompt(template: &str, body: &str, context: &str, glossary: &str, date: &str) -> String {
    let base = crate::prompts::render(template, body, glossary, date);
    if context.trim().is_empty() { base } else {
        format!("Контекст предыдущего фрагмента (только для связности, НЕ включай его в ответ):\n{context}\n\n{base}")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_engine(
    prompt_id: &str,
    input: &str,
    template_body: &str,
    glossary: &str,
    date: &str,
    engine: &dyn llm::LlmEngine,
    local: bool,
    ctx_size: u32,
    chunk_ratio: f32,
    chunk_overlap_chars: usize,
    dict: &crate::pii::PiiDictionary,
) -> Result<PostprocessOutput, String> {
    let stage = stage_for_prompt(prompt_id);
    let chunked = match stage {
        llm::Stage::Pii => true,
        llm::Stage::Refine => local,
        llm::Stage::Protocol => false,
    };
    let system = if stage == llm::Stage::Pii { PII_SYSTEM } else { PROTOCOL_SYSTEM };
    let mut text = if chunked {
        let max_chars = chunking::max_chars(ctx_size, chunk_ratio);
        let chunks = chunking::chunk_text(input, max_chars, chunk_overlap_chars);
        if chunks.is_empty() { return Err("Нет текста для обработки".into()); }
        let total = chunks.len();
        let mut out = String::new();
        for (idx, ch) in chunks.iter().enumerate() {
            let prompt = rendered_chunk_prompt(template_body, &ch.body, &ch.context, glossary, date);
            let req = LlmRequest { system: system.to_string(), prompt, max_tokens: max_tokens_for(&ch.body) };
            let raw = engine.generate(&req).map_err(|e| format!("Ошибка LLM на чанке {} из {}: {e}", idx + 1, total))?;
            out.push_str(&clean_llm_output(&raw, prompt_id));
            if idx + 1 < total { out.push_str(&ch.join_with_next); }
        }
        out
    } else {
        let prompt = crate::prompts::render(template_body, input, glossary, date);
        let max_tokens = if stage == llm::Stage::Protocol { 2048 } else { max_tokens_for(input) };
        let req = LlmRequest { system: system.to_string(), prompt, max_tokens };
        let raw = engine.generate(&req)?;
        clean_llm_output(&raw, prompt_id)
    };
    let mut warnings = Vec::new();
    if stage == llm::Stage::Pii {
        let (processed, warns) = crate::pii::postprocess_pii_output(&text, dict);
        text = processed;
        warnings = warns;
    }
    Ok(PostprocessOutput { text, prompt_id: prompt_id.to_string(), warnings })
}

pub fn run_stage(session: &Arc<Session>, prompt_id: &str, input: &str) -> Result<PostprocessOutput, String> {
    let prev_phase = *session.phase.lock().unwrap();
    if prev_phase == Phase::Recording { return Err("Сначала остановите запись".into()); }
    *session.phase.lock().unwrap() = Phase::PostProcessing;
    unload_stt(session);
    let result = (|| -> Result<PostprocessOutput, String> {
        let templates = prompts::load_all(&session.app_root.join("prompts"));
        let tpl = templates.iter().find(|t| t.id == prompt_id).ok_or_else(|| format!("Шаблон «{prompt_id}» не найден"))?;
        let stage = stage_for_prompt(prompt_id);
        let (engine, local) = llm::create_for_stage(&session.cfg, &session.model_dir, stage)?;
        let glossary = session.glossary.lock().unwrap().to_glossary_text();
        let dict = if stage == llm::Stage::Pii { crate::pii::PiiDictionary::load(&session.app_root)? } else { crate::pii::PiiDictionary::default() };
        let date = crate::util::now_iso();
        run_engine(prompt_id, input, &tpl.body, &glossary, &date, engine.as_ref(), local, session.cfg.llm_ctx_size, session.cfg.llm_chunk_ratio, session.cfg.llm_chunk_overlap_chars, &dict)
    })();
    *session.phase.lock().unwrap() = Phase::Idle;
    unload_llm(session);
    result
}

pub fn run(session: &Arc<Session>, prompt_id: &str, transcript_override: Option<&str>, transcript: &str) -> Result<PostprocessOutput, String> {
    let input = transcript_override.unwrap_or(transcript);
    run_stage(session, prompt_id, input)
}
```

Примечание: в `full_transcript` и `to_srt` ничего не меняется. `unload_stt`/`unload_llm`/`prewarm_llm`/`warm_llm`/`llm_server_status`/`cooldown_llm` остаются; `llm_server::warm` в них уже обновлён в Task 5.

- [ ] **Step 4: Запустить тесты postprocess**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test postprocess::tests`
Expected: PASS (6 тестов).

- [ ] **Step 5: Запустить полный набор тестов**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test`
Expected: PASS (все тесты).

- [ ] **Step 6: Коммит**

```powershell
git add -- src/postprocess.rs
git commit -m "feat(postprocess): stage-aware chunked LLM processing and input selection"
```

---

### Task 7: Рабочий текст сессии и IPC-связка этапов

**Files:**
- Modify: `src/engine.rs`
- Modify: `src/ipc.rs`
- Test: `src/engine.rs`

**Interfaces:**
- Consumes: `postprocess::{stage_for_prompt, choose_stage_input, run_stage}`, `llm::Stage`, `pii::PiiDictionary`, `engine::{read_archive, read_archive_processed, save_archive_processed}`.
- Produces: `Session.working_text: Mutex<Option<String>>`, `Session::working_text_snapshot()`, `Session::set_working_text(Option<String>)`, `Session::copy_working_text_from(&Session)`; IPC-команды `pii_dict_list`, `pii_dict_add`, `pii_dict_update`, `pii_dict_remove`; `postprocess` возвращает `warnings`; `boot` отдаёт `pii_dictionary`.

- [ ] **Step 1: Добавить тест и поле `working_text` в `src/engine.rs`**

В `struct Session` после `pub draft_text: Mutex<String>,` добавить:

```rust
    pub working_text: Mutex<Option<String>>,
```

В `Session::new` после `draft_text: Mutex::new(String::new()),` добавить:

```rust
            working_text: Mutex::new(None),
```

В `impl Session` (рядом с `set_glossary`) добавить методы:

```rust
    pub fn working_text_snapshot(&self) -> Option<String> { self.working_text.lock().unwrap().clone() }
    pub fn set_working_text(&self, text: Option<String>) { *self.working_text.lock().unwrap() = text; }
    pub fn copy_working_text_from(&self, other: &Session) {
        if std::ptr::eq(self, other) { return; }
        let val = other.working_text.lock().unwrap().clone();
        *self.working_text.lock().unwrap() = val;
    }
```

В `clear_session` после `session.draft_text.lock().unwrap().clear();` добавить:

```rust
    session.working_text.lock().unwrap().take();
```

В `mod tests` файла `src/engine.rs` добавить тест:

```rust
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
```

- [ ] **Step 2: Обновить `src/ipc.rs` — импорт и команды словаря**

В импорты добавить `use crate::pii::PiiDictionary;` после `use crate::glossary::Glossary;`.

В `match cmd` после арма `"prompts_list"` (или рядом с командами промптов) добавить:

```rust
        "pii_dict_list" => pii_dict_list(ctx),
        "pii_dict_add" => pii_dict_add(ctx, &args),
        "pii_dict_update" => pii_dict_update(ctx, &args),
        "pii_dict_remove" => pii_dict_remove(ctx, &args),
```

В конце файла (рядом с `persist_glossary`) добавить:

```rust
fn pii_dict_list(ctx: &Arc<Ctx>) -> Value {
    match PiiDictionary::load(&ctx.app_root) {
        Ok(d) => json!({ "ok": true, "entries": d.entries }),
        Err(e) => err(&e),
    }
}

fn pii_dict_add(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let from = str_arg(args, "from");
    let to = str_arg(args, "to");
    let enabled = args.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.add(&from, &to, enabled) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись добавлена" }),
        Err(e) => err(&e),
    }
}

fn pii_dict_update(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "id");
    if id.trim().is_empty() { return err("Не указан id записи словаря ПДн"); }
    let from = args.get("from").and_then(|x| x.as_str());
    let to = args.get("to").and_then(|x| x.as_str());
    let enabled = args.get("enabled").and_then(|x| x.as_bool());
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.update(&id, from, to, enabled) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись сохранена" }),
        Err(e) => err(&e),
    }
}

fn pii_dict_remove(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "id");
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.remove(&id) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись удалена" }),
        Err(e) => err(&e),
    }
}
```

- [ ] **Step 3: Сброс/копирование `working_text` в `src/ipc.rs`**

1. В арме `"stop"` после `engine::stop_recording(&s);` вставить `s.set_working_text(None);`.
2. Арм `"archive_delete"` заменить на:

```rust
        "archive_delete" => { let name=str_arg(&args,"name"); match engine::delete_archive(&ctx.app_root, &name) { Ok(()) => { let was_active = { let mut active=ctx.active_archive.lock().unwrap(); let hit = *active == name; if hit { active.clear(); } hit }; if was_active { ctx.session().set_working_text(None); } ok("Транскрибация удалена") }, Err(e)=>err(&e) } },
```

3. В `fn bootstrap(ctx: &Arc<Ctx>) -> Value` добавить поле в `json!({...})` после строки `"prompts": crate::prompts::load_all(&ctx.app_root.join("prompts")),`:

```rust
        "pii_dictionary": PiiDictionary::load(&ctx.app_root).map(|d| d.entries).unwrap_or_default(),
```

4. В `fn rebuild_session(ctx: &Arc<Ctx>, cfg: &Config, old: &Arc<Session>) -> Arc<Session>` после `let copied = old.segments.lock().unwrap().clone();` (или сразу после `s.set_speaker_book(...)`) добавить:

```rust
    s.copy_working_text_from(old);
```

- [ ] **Step 4: Заменить функцию `postprocess` в `src/ipc.rs`**

Удалить старую `fn postprocess(ctx: &Arc<Ctx>, args: &Value) -> Value { ... }` и вставить:

```rust
fn postprocess(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "prompt_id");
    let stage = crate::postprocess::stage_for_prompt(&id);
    let selection = args.get("selection").and_then(|x| x.as_str()).map(|s| s.to_string());
    let archive = str_arg(args, "archive");
    let s = ctx.session();
    let active = ctx.active_archive.lock().unwrap().clone();
    let target = if !archive.trim().is_empty() { archive.trim().to_string() } else { active };
    let active_raw = crate::postprocess::full_transcript(&s, "raw");
    let (raw, refined, working, target_archive) = if !archive.trim().is_empty() {
        let a = archive.trim();
        let raw = match crate::engine::read_archive(&ctx.app_root, a) { Ok(t) => t, Err(e) => return err(&e) };
        let refined = crate::engine::read_archive_processed(&ctx.app_root, a, "refined");
        (raw, refined, None, a.to_string())
    } else if !target.is_empty() {
        let raw = match crate::engine::read_archive(&ctx.app_root, &target) { Ok(t) => t, Err(e) => return err(&e) };
        let refined = crate::engine::read_archive_processed(&ctx.app_root, &target, "refined");
        (raw, refined, None, target)
    } else {
        (active_raw, None, s.working_text_snapshot(), String::new())
    };
    let input = crate::postprocess::choose_stage_input(stage, selection.as_deref(), &raw, refined.as_deref(), working.as_deref());
    if input.trim().is_empty() { return err("Нет текста для обработки"); }
    match crate::postprocess::run_stage(&s, &id, &input) {
        Ok(out) => {
            let kind = if stage == crate::llm::Stage::Protocol { "protocol" } else { "refined" };
            if !target_archive.is_empty() {
                let _ = crate::engine::save_archive_processed(&ctx.app_root, &target_archive, kind, &out.text);
            }
            if stage != crate::llm::Stage::Protocol && archive.trim().is_empty() {
                s.set_working_text(Some(out.text.clone()));
            }
            json!({ "ok": true, "text": out.text, "prompt_id": out.prompt_id, "kind": kind, "warnings": out.warnings })
        }
        Err(e) => err(&e),
    }
}
```

- [ ] **Step 5: Запустить тесты**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test`
Expected: PASS (все тесты, включая новый `working_text_is_set_copied_and_cleared`).

- [ ] **Step 6: Коммит**

```powershell
git add -- src/engine.rs src/ipc.rs
git commit -m "feat(pipeline): working transcript state, stage IPC and PII dictionary commands"
```

---

### Task 8: GUI — модели этапов, промпт и словарь ПДн, кнопки очистки

**Files:**
- Modify: `src/ui/index.html`

**Interfaces:**
- Consumes: IPC `postprocess` (с `warnings`), `pii_dict_*`, `prompt_save`/`prompt_reset`/`prompts_list`, `save_config` (новые поля из Task 1), `boot.pii_dictionary`.
- Produces: элементы управления `#refineModel`, `#protocolModel`, `#piiModel`, `#piiPromptBody`, `#btnSavePiiPrompt`, `#btnResetPiiPrompt`, `#piiDictFrom`, `#piiDictTo`, `#piiDictList`, `#btnAddPiiDict`, `#llmChunkRatio`, `#llmChunkOverlap`, `#btnPii`, `#btnArchivePii`.

- [ ] **Step 1: HTML — кнопки «Очистить ПДн»**

В панели транскрибации после строки с кнопкой `id="btnProtocol"` (подстрока `<button class="ghost small" id="btnProtocol" disabled>...`) добавить кнопку:

```html
<button class="ghost small" id="btnPii" disabled><svg class="icon"><use href="#i-spark"></use></svg> Очистить ПДн</button>
```

В панели архива после кнопки `id="btnArchiveProtocol"` добавить:

```html
<button class="ghost small" id="btnArchivePii"><svg class="icon"><use href="#i-spark"></use></svg> Очистить ПДн</button>
```

- [ ] **Step 2: HTML — панели в «Моделях и настройках»**

Перед `<div class="panel"><h3>Найдено в папке моделей</h3>` вставить две панели:

```html
          <div class="panel"><h3>Модели этапов</h3>
            <div class="row">
              <label class="f"><span>Рефайнинг</span><select id="refineModel"></select></label>
              <label class="f"><span>Протокол встречи</span><select id="protocolModel"></select></label>
              <label class="f"><span>Очистка ПДн (только локальная)</span><select id="piiModel"></select></label>
            </div>
            <div class="hint">«Как основная LLM» использует движок и модель из блока LLM выше. Очистка ПДн работает только с локальной GGUF-моделью.</div>
          </div>
          <div class="panel wide"><h3>Очистка ПДн</h3>
            <div class="row" style="align-items:flex-start;">
              <label class="f" style="flex:2;"><span>Промпт очистки ПДн</span><textarea id="piiPromptBody" class="scroll" rows="8"></textarea></label>
              <div class="col" style="flex:1;min-width:220px;">
                <div class="row"><button class="primary small" id="btnSavePiiPrompt">Сохранить промпт</button><button class="ghost small" id="btnResetPiiPrompt">Вернуть по умолчанию</button></div>
                <div class="hint">Системный промпт задаёт формат меток [ФИО:...]/[EMAIL:...]/[ТЕЛЕФОН:...]; приложение преобразует их в [ФИО_1] и т.д.</div>
              </div>
            </div>
            <div class="row" style="margin-top:6px;"><input type="text" id="piiDictFrom" class="grow" placeholder="Слово или фраза для замены" /><input type="text" id="piiDictTo" class="grow" placeholder="Маркер замены, например [СКРЫТО]" /><button class="primary small" id="btnAddPiiDict">Добавить</button></div>
            <div id="piiDictList" style="margin-top:6px;"></div>
            <div class="hint">Словарь применяется детерминированно в конце этапа очистки ПДн: регистронезависимо, по границам слов, длинные фразы раньше коротких.</div>
          </div>
```

В панели «Режим и сервер LLM» в строке с `id="llmCtxSize"` добавить после неё два поля (перед закрывающим `</div>` этой строки):

```html
<label class="f"><span>Доля контекста на чанк</span><input type="number" id="llmChunkRatio" min="0.05" max="0.9" step="0.05" value="0.5" /></label><label class="f"><span>Перекрытие чанков, символов</span><input type="number" id="llmChunkOverlap" min="0" max="5000" step="50" value="300" /></label>
```

- [ ] **Step 3: JS — состояние, dirty-исключения, навигация**

1. После `let terms = [];` добавить `let piiDict = [];`.

2. Три обработчика `#view-settings` заменить на:

```javascript
  function piiEditorTarget(el){ return !!(el && el.closest && el.closest("#piiPromptBody,#piiDictList,#piiDictFrom,#piiDictTo,#btnSavePiiPrompt,#btnResetPiiPrompt,#btnAddPiiDict")); }
  $("#view-settings").addEventListener("input", function(e){ if(!piiEditorTarget(e.target)) markSettingsDirty(); });
  $("#view-settings").addEventListener("change", function(e){ if(!piiEditorTarget(e.target)) markSettingsDirty(); });
  $("#view-settings").addEventListener("click", function(e){ if(e.target.closest("#btnSaveSettings") || piiEditorTarget(e.target)) return; if(e.target.closest("button,input,select")) settingsDirty=true; });
```

3. В обработчике навигации строку `if(v==="settings") refreshModels();` заменить на `if(v==="settings"){ refreshModels(); refreshPiiSettings(); }`.

- [ ] **Step 4: JS — этапы на панели записи и архива**

1. В `updateActionButtons()` после `const p=$("#btnProtocol"); if(p) p.disabled=!canProcess;` добавить:

```javascript
    const piiBtn=$("#btnPii"); if(piiBtn) piiBtn.disabled=!canProcess;
```

2. В `updateArchiveButtons()` после `if($("#btnArchiveProtocol")) $("#btnArchiveProtocol").disabled=!ok;` добавить:

```javascript
 if($("#btnArchivePii")) $("#btnArchivePii").disabled=!ok;
```

3. Функцию `runProcess` и два слушателя ниже неё заменить на:

```javascript
  async function runProcess(promptId){
    if(!hasRawText()){ toast("Нет текста для обработки",true); return; }
    const btn=promptId==="protocol"?$("#btnProtocol"):(promptId==="pii"?$("#btnPii"):$("#btnRefine")); if(btn){ btn.disabled=true; }
    const r=await call("postprocess",{prompt_id:promptId,view:"raw"});
    if(btn){ btn.disabled=false; }
    if(!r.ok){ toast(r.error,true); return; }
    if(promptId==="protocol"){ protocolText=r.text; currentView="protocol"; } else { refinedText=r.text; currentView="llm"; }
    $$("#viewToggle button").forEach(x=>x.classList.toggle("on",x.dataset.view===currentView));
    updateActionButtons(); renderRecord();
    const baseMsg=promptId==="protocol"?"Протокол встречи готов":(promptId==="pii"?"Текст очищен от ПДн":"LLM-текст готов");
    const warns=(r.warnings&&r.warnings.length)?(" "+r.warnings.join("; ")):"";
    toast(baseMsg+warns, !!(r.warnings&&r.warnings.length));
  }
  $("#btnRefine").addEventListener("click", ()=>runProcess("refine"));
  $("#btnProtocol").addEventListener("click", ()=>runProcess("protocol"));
  $("#btnPii").addEventListener("click", ()=>runProcess("pii"));
```

4. Функцию `runArchiveProcess` и два слушателя ниже неё заменить на:

```javascript
  async function runArchiveProcess(promptId){
    if(!archiveData){ toast("Выберите транскрибацию",true); return; }
    const r=await call("postprocess",{prompt_id:promptId,archive:archiveName});
    if(!r.ok){ toast(r.error,true); return; }
    const kind=promptId==="protocol"?"protocol":"refined"; archiveData[kind]=r.text; archiveView=kind;
    $$("#archiveTabs button").forEach(x=>x.classList.toggle("on",x.dataset.view===kind));
    renderArchive(); updateArchiveButtons();
    const baseMsg=promptId==="protocol"?"Протокол встречи готов":(promptId==="pii"?"Текст очищен от ПДн":"Очищенный текст готов");
    const warns=(r.warnings&&r.warnings.length)?(" "+r.warnings.join("; ")):"";
    toast(baseMsg+warns, !!(r.warnings&&r.warnings.length));
  }
  $("#btnArchiveRefine").addEventListener("click", ()=>runArchiveProcess("refine"));
  $("#btnArchiveProtocol").addEventListener("click", ()=>runArchiveProcess("protocol"));
  $("#btnArchivePii").addEventListener("click", ()=>runArchiveProcess("pii"));
```

- [ ] **Step 5: JS — настройки, модели этапов, ПДн-редактор**

1. В `fillSettings(cfg)` заменить блок:

```javascript
    updateModeLabels(); updateSettingsAvailability();
    $("#sttText").textContent=({gigaam:"GigaAM v4",whisper:"Whisper",parakeet:"Parakeet",vosk:"Vosk",cloud:"Облачный STT"})[cfg.stt_engine||"gigaam"]||(cfg.stt_engine||"gigaam");
```

на:

```javascript
    set("#llmChunkRatio",cfg.llm_chunk_ratio==null?0.5:cfg.llm_chunk_ratio); set("#llmChunkOverlap",cfg.llm_chunk_overlap_chars==null?300:cfg.llm_chunk_overlap_chars);
    updateModeLabels(); updateSettingsAvailability(); fillStageModelSelects();
    $("#sttText").textContent=({gigaam:"GigaAM v4",whisper:"Whisper",parakeet:"Parakeet",vosk:"Vosk",cloud:"Облачный STT"})[cfg.stt_engine||"gigaam"]||(cfg.stt_engine||"gigaam");
```

2. В `saveSettings()` перед `const r=await call("save_config",args);` добавить:

```javascript
    args.refine_model=$("#refineModel").value;
    args.protocol_model=$("#protocolModel").value;
    args.pii_model=$("#piiModel").value;
    args.llm_chunk_ratio=parseFloat($("#llmChunkRatio").value||"0.5");
    args.llm_chunk_overlap_chars=parseInt($("#llmChunkOverlap").value||"300",10);
```

3. В конце `refreshModels()` перед `updateSttHint();` добавить `fillStageModelSelects();`.

4. В `init()` в строке `const cfg=boot.config||{}; terms=boot.glossary||[]; glossarySettings=boot.glossary_settings||{}; prompts=boot.prompts||[];` добавить в конец ` piiDict=boot.pii_dictionary||[];`.

5. Заменить `async function seedPrompts(){ await loadPrompts(); }` на `async function seedPrompts(){ await loadPrompts(); fillPiiPrompt(); renderPiiDict(); }`.

6. Перед строкой `  // ===== Старт =====` вставить блок:

```javascript
  // ===== Модели этапов и очистка ПДн =====
  function localLlmOptions(){
    const base=($("#modelsDir").value||"").replace(/[\\/]+$/,"");
    return (localModels||[]).filter(function(m){ return m.kind==="llm"; }).map(function(m){
      const path=(m.files&&m.files[0])||(base+"\\"+m.name);
      return {value:path,label:m.name||path};
    });
  }
  function fillStageModelSelects(){
    const cfg=(boot&&boot.config)||{};
    const locals=localLlmOptions();
    function fill(sel, val, withCloud, mainLabel){
      const el=$(sel); if(!el) return;
      const opts=[];
      if(mainLabel) opts.push({value:"",label:mainLabel});
      if(withCloud) opts.push({value:"cloud",label:"Облачная (настройки LLM)"});
      locals.forEach(function(o){ opts.push(o); });
      const cur=val||"";
      if(cur && !opts.some(function(o){ return o.value===cur; })) opts.push({value:cur,label:"Текущая: "+cur});
      el.innerHTML=opts.map(function(o){ return '<option value="'+esc(o.value)+'">'+esc(o.label)+'</option>'; }).join("");
      el.value=cur;
    }
    fill("#refineModel", cfg.refine_model||"", true, "Как основная LLM");
    fill("#protocolModel", cfg.protocol_model||"", true, "Как основная LLM");
    fill("#piiModel", cfg.pii_model||"", false, "Основная локальная модель");
  }
  function fillPiiPrompt(){ const p=(prompts||[]).find(function(x){ return x.id==="pii"; }); const el=$("#piiPromptBody"); if(el) el.value=p?(p.body||""):""; }
  function renderPiiDict(){
    const box=$("#piiDictList"); if(!box) return;
    box.innerHTML=(piiDict||[]).length?piiDict.map(function(e){
      const id=esc(e.id||"");
      return '<div class="term-row" data-pii-id="'+id+'">'
        +'<input type="text" data-pii-field="from" value="'+esc(e.from||"")+'" title="Слово/фраза" />'
        +'<input type="text" data-pii-field="to" value="'+esc(e.to||"")+'" title="Маркер замены" />'
        +'<label style="display:flex;align-items:center;gap:4px;font-size:11px;"><input type="checkbox" data-pii-field="enabled" '+(e.enabled!==false?'checked':'')+' /> вкл</label>'
        +'<button class="primary small" data-pii-save="'+id+'"><svg class="icon"><use href="#i-save"></use></svg></button>'
        +'<button class="danger small" data-pii-del="'+id+'"><svg class="icon"><use href="#i-trash"></use></svg></button>'
        +'</div>';
    }).join(""):'<div class="empty">Словарь замен пуст.</div>';
    box.querySelectorAll("[data-pii-save]").forEach(function(b){
      b.addEventListener("click", async function(){
        const row=b.closest(".term-row"); if(!row) return;
        const r=await call("pii_dict_update",{id:b.dataset.piiSave,from:row.querySelector('[data-pii-field="from"]').value,to:row.querySelector('[data-pii-field="to"]').value,enabled:row.querySelector('[data-pii-field="enabled"]').checked});
        if(r.ok){ piiDict=r.entries||[]; renderPiiDict(); toast("Запись сохранена"); } else toast(r.error,true);
      });
    });
    box.querySelectorAll("[data-pii-del]").forEach(function(b){
      b.addEventListener("click", async function(){
        const r=await call("pii_dict_remove",{id:b.dataset.piiDel});
        if(r.ok){ piiDict=r.entries||[]; renderPiiDict(); toast("Запись удалена"); } else toast(r.error,true);
      });
    });
  }
  async function refreshPiiSettings(){
    const pr=await call("prompts_list",{});
    if(pr&&pr.ok){ prompts=pr.prompts||[]; }
    const dr=await call("pii_dict_list",{});
    if(dr&&dr.ok){ piiDict=dr.entries||[]; }
    fillPiiPrompt(); renderPiiDict();
  }
  $("#btnSavePiiPrompt").addEventListener("click", async function(){
    const r=await call("prompt_save",{id:"pii",name:"Очистка персональных данных",body:$("#piiPromptBody").value,builtin:true});
    if(r.ok){ await refreshPiiSettings(); toast("Промпт очистки ПДн сохранён"); } else toast(r.error,true);
  });
  $("#btnResetPiiPrompt").addEventListener("click", async function(){
    const r=await call("prompt_reset",{id:"pii"});
    if(r.ok){ await refreshPiiSettings(); toast("Промпт возвращён к умолчанию"); } else toast(r.error,true);
  });
  $("#btnAddPiiDict").addEventListener("click", async function(){
    const from=$("#piiDictFrom").value.trim(); const to=$("#piiDictTo").value.trim();
    if(!from||!to){ toast("Заполните слово и маркер замены",true); return; }
    const r=await call("pii_dict_add",{from:from,to:to,enabled:true});
    if(r.ok){ $("#piiDictFrom").value=""; $("#piiDictTo").value=""; piiDict=r.entries||[]; renderPiiDict(); toast("Запись добавлена"); } else toast(r.error,true);
  });
```

- [ ] **Step 6: Проверка сборки и ручной smoke**

1. Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' build` — Expected: успешная сборка (HTML встроен `include_str!`, ошибок нет).
2. Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test` — Expected: PASS.
3. Если есть возможность запустить сервер (`target/debug/protofon.exe --server-only`), открыть `PROTOFON_UI` и проверить: в «Моделях и настройках» видны 3 селектора моделей, панель «Очистка ПДн» с промптом и словарём, поля чанка; на панели записи/архива есть кнопка «Очистить ПДн»; опции облачной модели нет в селекторе ПДн.

- [ ] **Step 7: Коммит**

```powershell
git add -- src/ui/index.html
git commit -m "feat(ui): per-stage model selectors, PII prompt/dictionary and PII action buttons"
```

---

### Task 9: Документация и финальная верификация

**Files:**
- Modify: `FULL_TECH_DOC.md`
- Test: вся сборка (`cargo test`, `cargo build --release`)

**Interfaces:**
- Consumes: всё, что сделано в Task 1–8.
- Produces: актуальная техническая документация и подтверждение зелёных тестов/сборки.

- [ ] **Step 1: Обновить `FULL_TECH_DOC.md`**

1. В таблице раздела 3 (Архитектура) добавить строки:

```markdown
| chunking.rs | Нарезка текста на чанки с контекстным перекрытием (CHARS_PER_TOKEN=2.0, max_chars от llm_ctx_size и llm_chunk_ratio) |
| pii.rs | Словарь замен ПДн (pii_dictionary.json), нормализация/нумерация маркеров [ФИО_1]/[ФАМИЛИЯ_1]/[EMAIL_1]/[ТЕЛЕФОН_1], предупреждения об остатках email/телефона |
```

И обновить описания существующих строк: `llm.rs` — «trait LlmEngine; Stage/StageModel, resolve_stage/create_for_stage (refine/protocol/pii; PII только local), LlamaServerEngine с ctx_size, OpenAiCompatEngine»; `postprocess.rs` — «стадийная обработка run_stage/run_engine: чанки для локального refine и PII, выбор входа choose_stage_input, маркеры/словарь ПДн, full_transcript, to_srt»; `prompts.rs` — «Шаблоны .md, встроенные refine/protocol/pii, переменные {{transcript}}, {{glossary}}, {{date}}».

2. В раздел 3.8 (LLM и постобработка) добавить абзац:

```markdown
- Модели этапов: config.refine_model / protocol_model / pii_model; "" = как основная LLM (для PII — локальная основная), "cloud" = облачная (только refine/protocol; для PII запрещена), иначе путь к локальному GGUF. При смене модели локальный llama-server перезапускается (ensure_running сравнивает model и ctx_size).
- Чанки: локальный refine и PII режут текст на чанки (chunking::max_chars = max(500, llm_ctx_size * llm_chunk_ratio.clamp(0.05,0.9) * 2.0)); границы — строки/предложения/слова; перекрытие llm_chunk_overlap_chars передаётся как контекст и не входит в результат; облачный refine и protocol — один вызов.
- Пайплайн: 1) STT raw; 2) опционально refine (пишет .refined.txt и working_text); 3) опционально PII (читает актуальный рабочий текст, пишет .refined.txt и working_text); 4) протокол всегда читает актуальный .refined.txt/working_text (или raw, если этапов 2–3 не было), пишет .protocol.txt.
- PII: промпт pii.md + системный контракт [ФИО:...]/[ФАМИЛИЯ:...]/[EMAIL:...]/[ТЕЛЕФОН:...]; Rust-проход нормализует и нумерует маркеры сквозным образом, затем детерминированно применяет pii_dictionary.json (длинные фразы раньше, регистронезависимо, по границам слов); остатки email/телефона возвращаются в warnings.
```

3. В таблицу раздела 4 (Конфигурация) добавить строки:

```markdown
| refine_model | пусто | "" = основная LLM, "cloud" = облачная, иначе путь к GGUF |
| protocol_model | пусто | "" = основная LLM, "cloud" = облачная, иначе путь к GGUF |
| pii_model | пусто | "" = основная локальная, иначе путь к GGUF; "cloud" запрещён |
| llm_chunk_ratio | 0.5 | Доля контекстного окна на чанк (0.05..0.9) |
| llm_chunk_overlap_chars | 300 | Перекрытие-контекст между чанками, символов |
```

4. В таблицу раздела 5 (API) обновить строку `boot` (добавить `pii_dictionary`), строку `postprocess` (аргументы prompt_id, selection?, archive?; stage определяется по prompt_id: refine/pii/protocol; результат {text, prompt_id, kind, warnings}, сохраняется в .refined.txt для refine/pii и в .protocol.txt для protocol) и добавить строку:

```markdown
| pii_dict_list/add/update/remove | from, to, enabled, id | словарь замен ПДн (pii_dictionary.json); возвращает entries |
```

5. В раздел 6 (Форматы данных): в 6.5 указать встроенные id `refine, protocol, pii`; добавить новый подраздел 6.6:

```markdown
### 6.6. Словарь замен ПДн (pii_dictionary.json)
{
  "version": 1,
  "entries": [{"id": "sekret", "from": "Секрет", "to": "[СКРЫТО]", "enabled": true}]
}
```

6. В раздел 9 (Тестирование и UAT) добавить строку с фактическим числом тестов после прогона (заменить старую строку «cargo test: 32 passed...» на актуальную, например «cargo test: 49 passed, 0 failed, 3 ignored», подставив реальное число из вывода).

7. В раздел 12 (Диагностика) добавить:

```markdown
- PII: ошибка «Очистка ПДн доступна только локальной моделью» — выбрать локальный GGUF в «Модели этапов» (облачная модель для ПДн запрещена).
- Чанки: если локальная LLM не укладывается в контекст — уменьшить llm_chunk_ratio или llm_chunk_overlap_chars / увеличить llm_ctx_size; при смене модели между этапами llama-server перезапускается, это нормально.
```

- [ ] **Step 2: Полный прогон тестов**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' test`
Expected: PASS (все тесты; 3 ignored как и раньше).

- [ ] **Step 3: Release-сборка**

Run: `& 'D:/AI/Rust/.cargo/bin/cargo.exe' build --release`
Expected: успешная сборка `target/release/protofon.exe`.

- [ ] **Step 4: Проверка изменений**

Run: `git status --short` — убедиться, что изменены только файлы этой задачи и ранее существовавшие чужие изменения не затронуты; при необходимости `git diff --stat` по своим файлам.

- [ ] **Step 5: Коммит**

```powershell
git add -- FULL_TECH_DOC.md
git commit -m "docs: describe PII redaction, stage models and chunked pipeline"
```

---

## Self-Review плана

Проверено вручную:

- **Покрытие спеки:** конфиг и дефолты — Task 1; чанкинг — Task 2; ПДн-словарь/маркеры/предупреждения — Task 3; промпт pii — Task 4; выбор модели по этапам и ctx_size — Task 5; чанкование/стадии/выбор входа — Task 6; рабочий текст, перезапись .refined.txt, IPC и протокол — Task 7; GUI — Task 8; документация и проверка — Task 9.
- **Плейсхолдеры:** в задачах нет TBD/TODO; все шаги содержат конкретные команды и код.
- **Согласованность типов:** `Stage`/`StageModel`/`resolve_stage`/`create_for_stage` определены в Task 5 и используются в Task 6–7; `chunking::max_chars/chunk_text/CHARS_PER_TOKEN` — Task 2 → Task 6; `pii::PiiDictionary/postprocess_pii_output` — Task 3 → Task 6–7; `PostprocessOutput.warnings` — Task 6 → Task 7 → UI Task 8; поля Config — Task 1 → Task 5/6/7/8.
- **Риск чтения:** при правке `src/ui/index.html` строки длинные — использовать точные подстроки из плана и проверять сборку `cargo build` (HTML встраивается `include_str!`).
