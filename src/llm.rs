//! LLM Engine Abstraction: локальный llama.cpp (GGUF) и облачный OpenAI-compatible API.
//! Режимы инференса: GPU / CPU / Hybrid (n_gpu_layers).
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub system: String,
    pub prompt: String,
    pub max_tokens: u32,
}

pub trait LlmEngine: Send + Sync {
    fn name(&self) -> &str;
    fn generate(&self, req: &LlmRequest) -> Result<String, String>;
    fn unload(&mut self) {}
}

pub struct LlamaCppEngine {
    pub exe: PathBuf,
    pub model: PathBuf,
    pub gpu_layers: i32,
    pub threads: u32,
}

impl LlmEngine for LlamaCppEngine {
    fn name(&self) -> &str { "llama.cpp" }
    fn generate(&self, req: &LlmRequest) -> Result<String, String> {
        if !self.exe.exists() { return Err(format!("llama-cli не найден: {}", self.exe.display())); }
        if !self.model.exists() { return Err(format!("Файл модели LLM не найден: {}", self.model.display())); }
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)] { cmd.creation_flags(0x08000000); }
        cmd.arg("-m").arg(&self.model);
        cmd.arg("-ngl").arg(self.gpu_layers.to_string());
        cmd.arg("-t").arg(self.threads.to_string());
        cmd.arg("-n").arg(req.max_tokens.min(4096).to_string());
        cmd.arg("--temp").arg("0.2");
        cmd.arg("--no-display-prompt");
        cmd.arg("-e");
        cmd.arg("--simple-io");
        let full = if req.system.is_empty() { req.prompt.clone() } else { format!("{}\n\n{}", req.system, req.prompt) };
        cmd.arg("-p").arg(full);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        let out = cmd.output().map_err(|e| format!("Не удалось запустить llama-cli: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        if !out.status.success() && stdout.trim().is_empty() {
            return Err(format!("llama-cli завершился с ошибкой: {}", tail(&stderr, 400)));
        }
        Ok(clean_llama_output(&stdout))
    }
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    let start = chars.len().saturating_sub(n);
    chars[start..].iter().collect()
}

/// Отрезает служебный вывод llama.cpp (строки статистики в конце).
pub fn clean_llama_output(s: &str) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let t = line.trim_end();
        if t.starts_with("llama_") || t.contains("llama_perf") || t.starts_with("ggml_") || t.starts_with("load_backend") || t.contains("[end of text]") { continue; }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

pub struct OpenAiCompatEngine {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl LlmEngine for OpenAiCompatEngine {
    fn name(&self) -> &str { "openai-compatible" }
    fn generate(&self, req: &LlmRequest) -> Result<String, String> {
        let body = serde_json::json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": req.system },
                { "role": "user", "content": req.prompt }
            ],
            "temperature": 0.2,
            "max_tokens": req.max_tokens,
            "stream": false
        });
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut cmd = Command::new("curl.exe");
        #[cfg(windows)] { cmd.creation_flags(0x08000000); }
        cmd.arg("-sS").arg("--max-time").arg("300").arg("-X").arg("POST");
        cmd.arg("-H").arg("Content-Type: application/json");
        if !self.api_key.is_empty() { cmd.arg("-H").arg(format!("Authorization: Bearer {}", self.api_key)); }
        cmd.arg("--data-binary").arg("@-");
        cmd.arg(&url);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("Не удалось вызвать curl: {e}"))?;
        if let Some(mut input) = child.stdin.take() {
            use std::io::Write;
            input.write_all(body.to_string().as_bytes()).map_err(|e| format!("LLM stdin: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("LLM curl: {e}"))?;
        if !out.status.success() { return Err(format!("Облачный LLM вернул ошибку: {}", String::from_utf8_lossy(&out.stderr))); }
        let body = String::from_utf8_lossy(&out.stdout).to_string();
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("Некорректный ответ LLM: {e}"))?;
        if let Some(msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return Err(format!("Ошибка API: {msg}"));
        }
        Ok(v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).unwrap_or("").trim().to_string())
    }
}

/// Движок, работающий через локальный llama-server (предпрогрев + авто-сон по простою).
pub struct LlamaServerEngine {
    pub exe: PathBuf,
    pub model: PathBuf,
    pub port: u16,
    pub gpu_layers: i32,
    pub idle_seconds: u32,
    pub ctx_size: u32,
}

impl LlmEngine for LlamaServerEngine {
    fn name(&self) -> &str { "llama.cpp (сервер)" }
    fn generate(&self, req: &LlmRequest) -> Result<String, String> {
        crate::llm_server::chat(&self.exe, &self.model, self.port, self.gpu_layers, self.idle_seconds, self.ctx_size, &req.system, &req.prompt, req.max_tokens)
    }
}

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

/// Возвращает путь локальной модели, нужной хотя бы одному этапу (Refine → Protocol → PII).
/// `Ok(None)` — все этапы облачные; `Err` — локальные этапы настроены, но модель не найдена.
pub fn local_stage_model(cfg: &crate::config::Config, models_dir: &std::path::Path) -> Result<Option<PathBuf>, String> {
    let mut first_err: Option<String> = None;
    for stage in [Stage::Refine, Stage::Protocol, Stage::Pii] {
        match resolve_stage(cfg, models_dir, stage) {
            Ok(StageModel::Local { model, .. }) => return Ok(Some(model)),
            Ok(StageModel::Cloud { .. }) => {}
            Err(e) => { if first_err.is_none() { first_err = Some(e); } }
        }
    }
    match first_err { Some(e) => Err(e), None => Ok(None) }
}

pub fn create_for_stage(cfg: &crate::config::Config, models_dir: &std::path::Path, stage: Stage) -> Result<(Box<dyn LlmEngine>, bool), String> {
    let plan = resolve_stage(cfg, models_dir, stage)?;
    let local = plan.is_local();
    Ok((plan.into_engine(), local))
}

pub fn resolve_server_exe(cfg: &crate::config::Config) -> PathBuf {
    crate::llm_server::exe_path(std::path::Path::new(&cfg.engines_dir))
}

pub fn llm_model_path(cfg: &crate::config::Config, models_dir: &std::path::Path) -> Result<PathBuf, String> {
    if !cfg.llm_model_path.trim().is_empty() { Ok(PathBuf::from(&cfg.llm_model_path)) }
    else { pick_gguf(models_dir).ok_or_else(|| "Не найден локальный файл LLM (GGUF). Укажите путь в настройках или скачайте модель.".to_string()) }
}

pub fn create(cfg: &crate::config::Config, models_dir: &std::path::Path) -> Result<Box<dyn LlmEngine>, String> {
    if cfg.llm_engine == "cloud" {
        if cfg.llm_cloud_url.trim().is_empty() { return Err("Не указан base_url облачного LLM".into()); }
        return Ok(Box::new(OpenAiCompatEngine { base_url: cfg.llm_cloud_url.clone(), api_key: cfg.llm_cloud_key.clone(), model: cfg.llm_cloud_model.clone() }));
    }
    let exe = resolve_llama_exe(std::path::Path::new(&cfg.engines_dir));
    let model = if !cfg.llm_model_path.trim().is_empty() { PathBuf::from(&cfg.llm_model_path) } else { pick_gguf(models_dir).ok_or_else(|| "Не найден локальный файл LLM (GGUF). Укажите путь в настройках или скачайте модель.".to_string())? };
    let _ = exe;
    let exe = resolve_server_exe(cfg);
    Ok(Box::new(LlamaServerEngine { exe, model, port: cfg.llm_server_port, gpu_layers: cfg.llm_gpu_layers, idle_seconds: cfg.llm_idle_seconds, ctx_size: cfg.llm_ctx_size }))
}

pub fn resolve_llama_exe(engines_dir: &std::path::Path) -> PathBuf {
    for name in ["llama-cli.exe", "llama.exe", "llama-completion.exe"] {
        let p = engines_dir.join(name);
        if p.exists() { return p; }
        let p = engines_dir.join("bin").join(name);
        if p.exists() { return p; }
    }
    engines_dir.join("llama-cli.exe")
}

fn pick_gguf(dir: &std::path::Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) == Some("gguf") { return Some(p); }
    }
    None
}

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

    #[test]
    fn local_stage_model_finds_local_pii_even_with_cloud_main() {
        let models = temp_models("stage-model");
        let mut cfg = crate::config::Config::default();
        cfg.llm_engine = "cloud".into();
        cfg.llm_cloud_url = "http://localhost:1/v1".into();
        cfg.refine_model = "cloud".into();
        cfg.protocol_model = "cloud".into();
        cfg.pii_model = "".into();
        cfg.llm_model_path = models.join("model.gguf").display().to_string();
        let found = local_stage_model(&cfg, &models).unwrap().expect("local pii model");
        assert_eq!(found, models.join("model.gguf"));
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn local_stage_model_prefers_explicit_local_stage_override() {
        let models = temp_models("stage-override");
        let mut cfg = crate::config::Config::default();
        cfg.llm_engine = "cloud".into();
        cfg.llm_cloud_url = "http://localhost:1/v1".into();
        cfg.refine_model = models.join("model.gguf").display().to_string();
        cfg.protocol_model = "cloud".into();
        cfg.pii_model = "cloud".into();
        let found = local_stage_model(&cfg, &models).unwrap().expect("explicit local refine");
        assert_eq!(found, models.join("model.gguf"));
        let _ = std::fs::remove_dir_all(&models);
    }
}
