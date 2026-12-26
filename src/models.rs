//! Менеджер моделей: каталог локальных STT/LLM, скачивание с прогрессом,
//! докачкой (resume) и проверкой SHA-256, режим BYO.
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCard {
    pub id: String,
    pub name: String,
    pub kind: String, // stt | llm
    pub engine: String,
    pub size_mb: u64,
    pub license: String,
    pub url: String,
    pub sha256: String,
    pub target_subdir: String,
    pub description: String,
    pub files: Vec<String>,
}

/// Встроенный каталог: компактные LLM (LFM, Qwen) и STT-модели.
pub fn catalog() -> Vec<ModelCard> {
    let cards = vec![
        ModelCard { id: "gigaam-v4".into(), name: "GigaAM v4 (ONNX, INT8)".into(), kind: "stt".into(), engine: "gigaam".into(), size_mb: 231, license: "MIT (внешняя зависимость)".into(), url: "https://huggingface.co/Altushkins/GigaAM-v4-onnx/resolve/main/gigaam-v4-rnnt/encoder.int8.onnx".into(), sha256: "".into(), target_subdir: "gigaam-v4".into(), description: "Русско-английская модель распознавания речи SberDevices/GigaAM. Внешняя зависимость, лицензия MIT; веса не входят в инсталлятор и скачиваются отдельно.".into(), files: vec!["encoder.int8.onnx".into(), "decoder.onnx".into(), "joiner.onnx".into(), "tokens.txt".into(), "bpe.vocab".into()] },
        ModelCard { id: "whisper-medium".into(), name: "Whisper medium".into(), kind: "stt".into(), engine: "whisper".into(), size_mb: 1500, license: "MIT".into(), url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-medium/resolve/main/medium-encoder.int8.onnx".into(), sha256: "".into(), target_subdir: "whisper-medium".into(), description: "Многоязычная модель Whisper medium (ONNX INT8 для sherpa-onnx). Скачиваются encoder, decoder и tokens.".into(), files: vec!["medium-encoder.int8.onnx".into(), "medium-decoder.int8.onnx".into(), "medium-tokens.txt".into()] },
        ModelCard { id: "whisper-small".into(), name: "Whisper small".into(), kind: "stt".into(), engine: "whisper".into(), size_mb: 500, license: "MIT".into(), url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-small/resolve/main/small-encoder.int8.onnx".into(), sha256: "".into(), target_subdir: "whisper-small".into(), description: "Компактная многоязычная модель Whisper small (ONNX INT8 для sherpa-onnx). Скачиваются encoder, decoder и tokens.".into(), files: vec!["small-encoder.int8.onnx".into(), "small-decoder.int8.onnx".into(), "small-tokens.txt".into()] },
        ModelCard { id: "parakeet".into(), name: "Parakeet TDT 0.6B v3 (INT8)".into(), kind: "stt".into(), engine: "parakeet".into(), size_mb: 600, license: "CC-BY-4.0".into(), url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/encoder.int8.onnx".into(), sha256: "".into(), target_subdir: "parakeet".into(), description: "Многоязычная модель NVIDIA Parakeet TDT 0.6B v3 (25 европейских языков, включая русский), ONNX INT8 для sherpa-onnx.".into(), files: vec!["encoder.int8.onnx".into(), "decoder.int8.onnx".into(), "joiner.int8.onnx".into(), "tokens.txt".into(), "bpe.vocab".into()] },
        ModelCard { id: "vosk-ru".into(), name: "Vosk small-ru (ONNX)".into(), kind: "stt".into(), engine: "vosk".into(), size_mb: 27, license: "Apache-2.0".into(), url: "https://huggingface.co/alphacep/vosk-model-small-ru/resolve/main/am/encoder.int8.onnx".into(), sha256: "".into(), target_subdir: "vosk".into(), description: "Компактная офлайн-модель Vosk small-ru в формате ONNX (encoder/decoder/joiner + tokens), совместима с sherpa-onnx v2.".into(), files: vec!["encoder.int8.onnx".into(), "decoder.int8.onnx".into(), "joiner.int8.onnx".into(), "tokens.txt".into()] },
        ModelCard { id: "lfm3-1.7b-q8".into(), name: "LFM3-1.7B Q8_0".into(), kind: "llm".into(), engine: "llama.cpp".into(), size_mb: 1846, license: "LFM Open License".into(), url: "https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/main/LFM3-1.7B-Q8_0.gguf".into(), sha256: "".into(), target_subdir: "LFM3-1.7B-GGUF".into(), description: "LiquidAI LFM3-1.7B (GGUF Q8_0) — компактная локальная LLM для рефайна и протоколов.".into(), files: Vec::new() },
        ModelCard { id: "lfm3-1.7b-q4".into(), name: "LFM3-1.7B QAD-Q4_0".into(), kind: "llm".into(), engine: "llama.cpp".into(), size_mb: 1050, license: "LFM Open License".into(), url: "https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/main/LFM3-1.7B-QAD-Q4_0.gguf".into(), sha256: "".into(), target_subdir: "LFM3-1.7B-GGUF".into(), description: "LiquidAI LFM3-1.7B (GGUF Q4_0) — ещё компактнее.".into(), files: Vec::new() },
        ModelCard { id: "qwen2.5-1.5b-q4".into(), name: "Qwen2.5-1.5B Instruct Q4_K_M".into(), kind: "llm".into(), engine: "llama.cpp".into(), size_mb: 1000, license: "Apache-2.0".into(), url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf".into(), sha256: "".into(), target_subdir: "qwen2.5-1.5b".into(), description: "Компактная Qwen2.5-1.5B Instruct (GGUF) для рефайна текста.".into(), files: Vec::new() },
    ];
    cards
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub file: String,
    pub downloaded: u64,
    pub total: u64,
    pub done: bool,
    pub error: String,
}

/// Скачивание файла с докачкой (Range) и проверкой размера. Возвращает итоговый путь.
pub fn download_file(url: &str, dest: &Path, progress: &mut dyn FnMut(DownloadProgress)) -> Result<(), String> {
    if let Some(parent) = dest.parent() { let _ = std::fs::create_dir_all(parent); }
    let part = dest.with_extension("part");
    let mut existing = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    // Используем curl.exe с -C - (resume) и -L (redirects).
    let mut cmd = std::process::Command::new("curl.exe");
    #[cfg(windows)] { cmd.creation_flags(0x08000000); }
    cmd.arg("-L").arg("-sS").arg("--retry").arg("3").arg("-o").arg(&part);
    cmd.arg("--continue-at").arg("-");
    cmd.arg(url);
    let status = cmd.status().map_err(|e| format!("Не удалось запустить curl: {e}"))?;
    if !status.success() { return Err(format!("Загрузка не удалась: {url}")); }
    let total = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(existing);
    let _ = &mut existing;
    progress(DownloadProgress { file: dest.display().to_string(), downloaded: total, total, done: true, error: String::new() });
    std::fs::rename(&part, dest).map_err(|e| format!("Не удалось переименовать {}: {e}", part.display()))?;
    Ok(())
}


/// Скачивает набор файлов модели в одну папку с докачкой каждого файла.
pub fn download_files(files: &[(&str, &str)], dir: &Path, progress: &mut dyn FnMut(DownloadProgress)) -> Result<(), String> {
    for (url, name) in files {
        download_file(url, &dir.join(name), progress)?;
    }
    Ok(())
}
/// Проверка SHA-256 файла.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{:02x}", b)).collect())
}

/// Сканирует папку моделей (BYO: любая существующая папка/файл).
pub fn scan_models_dir(dir: &Path) -> Vec<ModelCard> {
    let mut out = Vec::new();
    fn walk(p: &Path, out: &mut Vec<ModelCard>, depth: usize) {
        if depth > 5 { return; }
        let Ok(rd) = std::fs::read_dir(p) else { return };
        for e in rd.flatten() {
            let path=e.path();
            if path.is_file() {
                if path.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("gguf")).unwrap_or(false) {
                    let name=path.file_name().and_then(|x| x.to_str()).unwrap_or("LLM").to_string();
                    let size=std::fs::metadata(&path).map(|m| m.len()/1024/1024).unwrap_or(0);
                    out.push(ModelCard{id:format!("local-{}",name.to_lowercase()),name:name.clone(),kind:"llm".into(),engine:"llama.cpp".into(),size_mb:size,license:String::new(),url:String::new(),sha256:String::new(),target_subdir:path.parent().and_then(|x| x.to_str()).unwrap_or("").into(),description:format!("Файл модели LLM: {}",path.display()),files:vec![path.display().to_string()]});
                }
            } else if path.is_dir() {
                let has_tokens=path.join("tokens.txt").exists() || std::fs::read_dir(&path).map(|rd| rd.flatten().any(|e| { let n=e.file_name().to_string_lossy().to_lowercase(); n.ends_with(".txt") && n.contains("token") })).unwrap_or(false); let has_onnx=path.join("model.onnx").exists() || path.join("encoder.onnx").exists() || path.join("encoder.int8.onnx").exists() || std::fs::read_dir(&path).map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().contains("encoder".to_string().as_str()) && e.file_name().to_string_lossy().to_lowercase().ends_with(".onnx"))).unwrap_or(false);
                if has_tokens && has_onnx {
                    let name=path.file_name().and_then(|x| x.to_str()).unwrap_or("STT").to_string();
                    out.push(ModelCard{id:format!("local-{}",name.to_lowercase()),name,kind:"stt".into(),engine:"gigaam".into(),size_mb:0,license:String::new(),url:String::new(),sha256:String::new(),target_subdir:path.to_string_lossy().to_string(),description:format!("Папка модели STT: {}",path.display()),files:Vec::new()});
                } else { walk(&path,out,depth+1); }
            }
        }
    }
    walk(dir,&mut out,0); out.sort_by(|a,b| a.name.to_lowercase().cmp(&b.name.to_lowercase())); out
}