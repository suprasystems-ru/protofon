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
}

impl LlmEngine for LlamaServerEngine {
    fn name(&self) -> &str { "llama.cpp (сервер)" }
    fn generate(&self, req: &LlmRequest) -> Result<String, String> {
        crate::llm_server::chat(&self.exe, &self.model, self.port, self.gpu_layers, self.idle_seconds, &req.system, &req.prompt, req.max_tokens)
    }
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
    Ok(Box::new(LlamaServerEngine { exe, model, port: cfg.llm_server_port, gpu_layers: cfg.llm_gpu_layers, idle_seconds: cfg.llm_idle_seconds }))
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