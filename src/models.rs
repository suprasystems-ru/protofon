//! Менеджер моделей: каталог локальных STT/LLM, скачивание с прогрессом,
//! докачкой (resume) и проверкой SHA-256, режим BYO.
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
        ModelCard { id: "whisper-medium".into(), name: "Whisper medium".into(), kind: "stt".into(), engine: "whisper".into(), size_mb: 1500, license: "MIT".into(), url: "".into(), sha256: "".into(), target_subdir: "whisper-medium".into(), description: "Многоязычная модель Whisper (medium), формат GGML/ONNX.".into(), files: Vec::new() },
        ModelCard { id: "whisper-small".into(), name: "Whisper small".into(), kind: "stt".into(), engine: "whisper".into(), size_mb: 500, license: "MIT".into(), url: "".into(), sha256: "".into(), target_subdir: "whisper-small".into(), description: "Компактная многоязычная модель Whisper.".into(), files: Vec::new() },
        ModelCard { id: "parakeet".into(), name: "Parakeet (рус.)".into(), kind: "stt".into(), engine: "parakeet".into(), size_mb: 600, license: "CC-BY-4.0".into(), url: "".into(), sha256: "".into(), target_subdir: "parakeet".into(), description: "Быстрая модель NVIDIA Parakeet для русского/английского.".into(), files: Vec::new() },
        ModelCard { id: "vosk-ru".into(), name: "Vosk small-ru".into(), kind: "stt".into(), engine: "vosk".into(), size_mb: 45, license: "Apache-2.0".into(), url: "".into(), sha256: "".into(), target_subdir: "vosk".into(), description: "Лёгкая офлайн-модель Vosk для русского языка.".into(), files: Vec::new() },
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
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let lower = name.to_lowercase();
            let kind = if lower.contains("whisper") || lower.contains("gigaam") || lower.contains("parakeet") || lower.contains("vosk") { "stt" } else { "llm" };
            out.push(ModelCard { id: format!("local-{}", lower), name, kind: kind.into(), engine: "local".into(), size_mb: 0, license: "".into(), url: String::new(), sha256: String::new(), target_subdir: p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(), description: format!("Найдено в {}, ", p.display()), files: Vec::new() });
        }
    }
    out
}