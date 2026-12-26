//! STT Engine Abstraction: трейт SttEngine, локальные движки через sherpa-onnx CLI
//! (GigaAM v4 / Whisper / Parakeet / Vosk), облачный HTTP-адаптер.
#[cfg(windows)]
use std::os::windows::process::CommandExt;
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
        let base = PathBuf::from(&cfg.engines_dir);
        let exe = [base.join("sherpa").join("sherpa-onnx-offline.exe"), base.join("sherpa-onnx-offline.exe"), base.join("bin").join("sherpa-onnx-offline.exe")].into_iter().find(|p| p.exists()).unwrap_or_else(|| base.join("sherpa").join("sherpa-onnx-offline.exe"));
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

/// Проверяет наличие исполняемого файла движка и файлов модели STT.
pub fn validate_local(cfg: &crate::config::Config, models_dir: &Path) -> Result<PathBuf, String> {
    let base = PathBuf::from(&cfg.engines_dir);
    let exe = [base.join("sherpa").join("sherpa-onnx-offline.exe"), base.join("sherpa-onnx-offline.exe"), base.join("bin").join("sherpa-onnx-offline.exe")].into_iter().find(|p| p.exists())
        .ok_or_else(|| format!("Не найден движок STT sherpa-onnx в {}", base.display()))?;
    let dir = resolve_model_dir(&cfg.stt_engine, &cfg.stt_model_path, models_dir).ok_or_else(|| "Папка модели STT не найдена".to_string())?;
    let nested = dir.join("gigaam-v4-rnnt"); let d = if nested.join("tokens.txt").exists() { &nested } else { &dir };
    if !d.join("tokens.txt").exists() { return Err(format!("В папке модели STT нет tokens.txt: {}", d.display())); }
    let has_onnx = ["encoder.onnx","encoder.int8.onnx","model.onnx","model.int8.onnx"].iter().any(|n| d.join(n).exists());
    if !has_onnx { return Err(format!("В папке модели STT нет файлов ONNX: {}", d.display())); }
    if !exe.exists() { return Err(format!("Не найден движок STT: {}", exe.display())); }
    Ok(dir)
}
impl SttEngine for SherpaEngine {
    fn name(&self) -> &str { &self.engine }
    fn supports_hotwords(&self) -> bool { self.engine == "gigaam" || self.engine == "vosk" }
    fn supports_dual_head(&self) -> bool { self.engine == "gigaam" }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String> {
        let nested = self.model_dir.join("gigaam-v4-rnnt");
        let dir = if nested.join("tokens.txt").exists() { &nested } else { &self.model_dir };
        let exe_dir = self.exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from("."));
        let stage = exe_dir.join("stt_stage");
        std::fs::create_dir_all(&stage).map_err(|e| format!("Не удалось создать каталог STT: {e}"))?;
        let stage_file = |name: &str, src: &std::path::Path| -> Result<String, String> {
            let dst = stage.join(name);
            let same = dst.exists() && std::fs::metadata(&dst).ok().map(|m| m.len()) == std::fs::metadata(src).ok().map(|m| m.len());
            if !same {
                let _ = std::fs::remove_file(&dst);
                if std::fs::hard_link(src, &dst).is_err() { std::fs::copy(src, &dst).map_err(|e| format!("Не удалось подготовить файл модели {name}: {e}"))?; }
            }
            Ok(name.to_string())
        };
        let tokens_src = if self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt").exists() { self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt") } else { self.model_dir.join("tokens.txt") };
        let tokens_arg = stage_file("tokens.txt", &tokens_src)?;
        let enc = ["encoder.onnx", "encoder.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        let dec = ["decoder.onnx", "decoder.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        let joi = ["joiner.onnx", "joiner.int8.onnx"].iter().map(|n| dir.join(n)).find(|p| p.exists());
        let mut args: Vec<String> = vec![format!("--tokens={tokens_arg}")];
        if let (Some(enc), Some(dec), Some(joi)) = (enc, dec, joi) {
            let en = enc.file_name().and_then(|s| s.to_str()).unwrap_or("encoder.onnx").to_string();
            let dn = dec.file_name().and_then(|s| s.to_str()).unwrap_or("decoder.onnx").to_string();
            let jn = joi.file_name().and_then(|s| s.to_str()).unwrap_or("joiner.onnx").to_string();
            args.push(format!("--encoder={}", stage_file(&en, &enc)?));
            args.push(format!("--decoder={}", stage_file(&dn, &dec)?));
            args.push(format!("--joiner={}", stage_file(&jn, &joi)?));
            args.push("--decoding-method=modified_beam_search".to_string());
        } else if dir.join("model.onnx").exists() {
            args.push(format!("--model={}", stage_file("model.onnx", &dir.join("model.onnx"))?));
            if self.engine == "whisper" { args.push("--language=ru".to_string()); }
        } else if dir.join("model.int8.onnx").exists() {
            args.push(format!("--model={}", stage_file("model.int8.onnx", &dir.join("model.int8.onnx"))?));
            if self.engine == "whisper" { args.push("--language=ru".to_string()); }
        } else {
            return Err(format!("В папке модели {} не найден файл модели (encoder/decoder/joiner или model.onnx)", dir.display()));
        }
        std::fs::copy(&req.audio_path, stage.join("chunk.wav")).map_err(|e| format!("Не удалось подготовить аудио для STT: {e}"))?;
        args.push(format!("--num-threads={}", self.threads));
        args.push("--provider=cpu".to_string());
        args.push("--print-args=false".to_string());
        args.push("chunk.wav".to_string());
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)] { cmd.creation_flags(0x08000000); }
        cmd.current_dir(&stage);
        cmd.args(&args);
        let out = cmd.output().map_err(|e| format!("Не удалось запустить sherpa-onnx: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        if !out.status.success() {
            let tail: String = stderr.chars().rev().take(400).collect::<String>().chars().rev().collect();
            return Err(format!("sherpa-onnx завершился с ошибкой: {tail}"));
        }
        let text = parse_sherpa_text(&stdout);
        Ok(SttResult { text: text.trim().to_string(), engine: self.engine.clone() })
    }

}

/// sherpa-onnx-offline печатает результат в stdout; берём текст после маркера или последнюю непустую строку.
pub fn parse_sherpa_text(stdout: &str) -> String {
    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("{") {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
                if let Some(text) = v.get("text").and_then(|x| x.as_str()) { return text.to_string(); }
            }
        }
    }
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
        #[cfg(windows)] { cmd.creation_flags(0x08000000); }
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore]
    fn stt_real_gigaam_speech() {
        let model = std::path::PathBuf::from("D:\\AI\\Локальные модели\\gigaam-v4");
        let audio = std::path::PathBuf::from("D:\\AI\\PROTOFON\\tmp\\test_russian.wav");
        if !model.exists() || !audio.exists() { eprintln!("skip: missing model/audio"); return; }
        let exe = std::path::PathBuf::from("D:\\AI\\PROTOFON\\engines\\sherpa\\sherpa-onnx-offline.exe");
        let eng = SherpaEngine { engine: "gigaam".into(), model_dir: model, exe, threads: 4 };
        let res = eng.transcribe(&SttRequest { audio_path: audio, tail: String::new(), hotwords: vec![], language: "ru".into() }).expect("transcribe");
        eprintln!("TRANSCRIPT: {}", res.text);
        assert!(res.text.to_lowercase().contains("протофон") || res.text.to_lowercase().contains("проверка"), "unexpected: {}", res.text);
    }
}
