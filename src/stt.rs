//! STT Engine Abstraction: трейт SttEngine, локальные движки через sherpa-onnx CLI
//! (GigaAM v4 / Whisper / Parakeet / Vosk), облачный HTTP-адаптер.
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct SttRequest {
    pub audio_path: PathBuf,
    pub tail: String,
    pub hotwords: Vec<String>,
    pub language: String,
}

#[derive(Debug, Clone)]
pub struct SttResult {
    pub text: String,
    pub engine: String,
}

pub trait SttEngine: Send + Sync {
    fn name(&self) -> &str;
    fn supports_hotwords(&self) -> bool { false }
    fn supports_dual_head(&self) -> bool { false }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String>;
    fn unload(&mut self) {}
}

pub struct SherpaEngine {
    pub engine: String,
    pub model_dir: PathBuf,
    pub exe: PathBuf,
    pub threads: u32,
}

impl SherpaEngine {
    pub fn from_config(cfg: &crate::config::Config, models_dir: &Path) -> Option<SherpaEngine> {
        let exe = PathBuf::from(&cfg.engines_dir).join("sherpa-onnx-offline.exe");
        let exe = if exe.exists() { exe } else { PathBuf::from(&cfg.engines_dir).join("bin").join("sherpa-onnx-offline.exe") };
        let model_dir = resolve_model_dir(&cfg.stt_engine, &cfg.stt_model_path, models_dir)?;
        Some(SherpaEngine { engine: cfg.stt_engine.clone(), model_dir, exe, threads: default_threads() })
    }
}

fn default_threads() -> u32 {
    std::thread::available_parallelism().map(|n| (n.get() as u32).min(8)).unwrap_or(4)
}

pub fn resolve_model_dir(engine: &str, configured: &str, models_dir: &Path) -> Option<PathBuf> {
    if !configured.trim().is_empty() {
        let p = PathBuf::from(configured);
        if p.is_dir() { return Some(p); }
    }
    let candidates = match engine {
        "gigaam" => vec!["gigaam-v4", "gigaam", "gigaam-v4-onnx"],
        "whisper" => vec!["whisper-medium", "whisper-small", "whisper-large", "whisper"],
        "parakeet" => vec!["parakeet", "parakeet-ru", "parakeet-tdt"],
        "vosk" => vec!["vosk", "vosk-model-ru"],
        _ => vec![],
    };
    for c in candidates {
        let p = models_dir.join(c);
        if p.is_dir() { return Some(p); }
    }
    None
}

impl SttEngine for SherpaEngine {
    fn name(&self) -> &str { &self.engine }
    fn supports_hotwords(&self) -> bool { self.engine == "gigaam" || self.engine == "vosk" }
    fn supports_dual_head(&self) -> bool { self.engine == "gigaam" }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String> {
        let mut cmd = Command::new(&self.exe);
        cmd.arg(format!("--tokens={}", if self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt").exists() { self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt") } else { self.model_dir.join("tokens.txt") }.display()));
        // Определяем тип модели по наличию файлов (включая вложенную папку релиза).
        let nested = self.model_dir.join("gigaam-v4-rnnt");
        let dir = if nested.join("tokens.txt").exists() { &nested } else { &self.model_dir };
        let enc = ["encoder.onnx", "encoder.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        let dec = ["decoder.onnx", "decoder.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        let joi = ["joiner.onnx", "joiner.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        if let (Some(enc), Some(dec), Some(joi)) = (enc, dec, joi) {
            cmd.arg(format!("--encoder={}", enc.display()));
            cmd.arg(format!("--decoder={}", dec.display()));
            cmd.arg(format!("--joiner={}", joi.display()));
            cmd.arg("--decoding-method=modified_beam_search");
        } else if dir.join("model.onnx").exists() {
            cmd.arg(format!("--model={}", dir.join("model.onnx").display()));
            if self.engine == "whisper" { cmd.arg("--language=ru"); }
        } else if dir.join("model.int8.onnx").exists() {
            cmd.arg(format!("--model={}", dir.join("model.int8.onnx").display()));
            if self.engine == "whisper" { cmd.arg("--language=ru"); }
        } else {
            return Err(format!("В папке модели {} не найден файл модели (encoder/decoder/joiner или model.onnx)", dir.display()));
        }
        cmd.arg(format!("--num-threads={}", self.threads));
        cmd.arg("--provider=cpu");
        cmd.arg(format!("--print-args=false"));
        cmd.arg(&req.audio_path);
        let out = cmd.output().map_err(|e| format!("Не удалось запустить sherpa-onnx: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        if !out.status.success() {
            return Err(format!("sherpa-onnx завершился с ошибкой: {}", stderr.chars().rev().take(400).collect::<String>().chars().rev().collect::<String>()));
        }
        let text = parse_sherpa_text(&stdout);
        Ok(SttResult { text: text.trim().to_string(), engine: self.engine.clone() })
    }
}

/// sherpa-onnx-offline печатает результат в stdout; берём текст после маркера или последнюю непустую строку.
pub fn parse_sherpa_text(stdout: &str) -> String {
    let mut result = String::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.is_empty() { continue; }
        if t.contains("----") || t.starts_with("{") || t.starts_with("sherpa") || t.contains("decoding") { continue; }
        result = t.to_string();
    }
    result
}

pub struct CloudSttEngine {
    pub url: String,
    pub key: String,
    pub model: String,
}

impl SttEngine for CloudSttEngine {
    fn name(&self) -> &str { "cloud" }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String> {
        let audio = std::fs::read(&req.audio_path).map_err(|e| format!("Аудио не прочитано: {e}"))?;
        let mut cmd = Command::new("curl.exe");
        cmd.arg("-sS").arg("--max-time").arg("120").arg("-X").arg("POST");
        if !self.key.is_empty() { cmd.arg("-H").arg(format!("Authorization: Bearer {}", self.key)); }
        cmd.arg("-F").arg(format!("file=@{}", req.audio_path.display()));
        cmd.arg("-F").arg(format!("model={}", self.model));
        cmd.arg("-F").arg("response_format=json");
        if !req.language.is_empty() { cmd.arg("-F").arg(format!("language={}", req.language)); }
        cmd.arg(&self.url);
        let out = cmd.output().map_err(|e| format!("Не удалось вызвать curl: {e}"))?;
        if !out.status.success() { return Err(format!("Облачный STT вернул ошибку: {}", String::from_utf8_lossy(&out.stderr))); }
        let body = String::from_utf8_lossy(&out.stdout).to_string();
        let _ = audio;
        let text = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v.get("text").and_then(|t| t.as_str()).map(|s| s.to_string())).unwrap_or(body);
        Ok(SttResult { text: text.trim().to_string(), engine: "cloud".into() })
    }
}

/// Фабрика движка по конфигурации.
pub fn create(cfg: &crate::config::Config, models_dir: &Path) -> Box<dyn SttEngine> {
    if cfg.stt_engine == "cloud" {
        return Box::new(CloudSttEngine { url: cfg.cloud_stt_url.clone(), key: cfg.cloud_stt_key.clone(), model: cfg.cloud_stt_model.clone() });
    }
    match SherpaEngine::from_config(cfg, models_dir) {
        Some(e) => Box::new(e),
        None => Box::new(MissingEngine { engine: cfg.stt_engine.clone() }),
    }
}

pub struct MissingEngine { pub engine: String }
impl SttEngine for MissingEngine {
    fn name(&self) -> &str { &self.engine }
    fn transcribe(&self, _req: &SttRequest) -> Result<SttResult, String> {
        Err(format!("Модель STT «{}» не найдена. Укажите путь в настройках или скачайте модель в разделе «Модели».", self.engine))
    }
}