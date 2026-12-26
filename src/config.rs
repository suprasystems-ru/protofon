//! Конфигурация PROTOFON (config.toml в APP_ROOT).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub models_dir: String,
    pub exports_dir: String,
    /// "gpu" | "cpu" | "hybrid"
    pub inference_mode: String,
    /// Источник аудио: "mic" | "loopback" | "both"
    pub audio_source: String,
    /// Идентификатор устройства ввода (пустая строка = по умолчанию).
    pub input_device: String,
    /// STT-движок: "gigaam" | "whisper" | "parakeet" | "vosk" | "cloud"
    pub stt_engine: String,
    /// Путь к папке/файлу модели STT (BYO) или пусто = искать в models_dir.
    pub stt_model_path: String,
    /// Модель Whisper: small | medium | large
    pub whisper_model: String,
    pub cloud_stt_url: String,
    pub cloud_stt_key: String,
    pub cloud_stt_model: String,
    /// LLM: "local" | "cloud"
    pub llm_engine: String,
    /// Путь к GGUF-файлу локальной LLM.
    pub llm_model_path: String,
    pub llm_cloud_url: String,
    pub llm_cloud_key: String,
    pub llm_cloud_model: String,
    /// Число слоёв на GPU для локальной LLM (0 = CPU, 999 = все слои, 1..n = Hybrid).
    pub llm_gpu_layers: i32,
    /// Путь к исполняемым файлам движков (llama-cli, sherpa-onnx, llama-cli).
    pub engines_dir: String,
    /// Длительность чанка STT в мс.
    pub chunk_ms: u32,
    /// Перекрытие чанков в мс.
    pub overlap_ms: u32,
    /// Порог VAD (среднеквадратичная амплитуда 0..1).
    pub vad_threshold: f32,
    /// Текстовый хвост (символов) предыдущих settled-чанков, передаваемый в STT.
    pub tail_chars: usize,
    /// Окно кольцевого буфера (мс).
    pub ring_ms: u32,
    /// Повторять Refined-представление через LLM-рефайн во время записи (false = только финальная постобработка).
    pub live_refine: bool,
    pub hotwords_enabled: bool,
    /// Порт локального сервера llama.cpp (предпрогрев/остывание LLM).
    pub llm_server_port: u16,
    /// Через сколько секунд простоя llama-server выгружает модель из видеопамяти (0 — никогда).
    pub llm_idle_seconds: u32,
    /// Размер контекста llama-server.
    pub llm_ctx_size: u32,
}

impl Default for Config {
    fn default() -> Self {
        let root = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| PathBuf::from("."));
        Config {
            models_dir: root.join("models").to_string_lossy().to_string(),
            exports_dir: root.join("exports").to_string_lossy().to_string(),
            inference_mode: "cpu".into(),
            audio_source: "mic".into(),
            input_device: String::new(),
            stt_engine: "gigaam".into(),
            stt_model_path: String::new(),
            whisper_model: "medium".into(),
            cloud_stt_url: String::new(),
            cloud_stt_key: String::new(),
            cloud_stt_model: String::new(),
            llm_engine: "local".into(),
            llm_model_path: String::new(),
            llm_cloud_url: String::new(),
            llm_cloud_key: String::new(),
            llm_cloud_model: String::new(),
            llm_gpu_layers: 0,
            engines_dir: root.join("engines").to_string_lossy().to_string(),
            chunk_ms: 8000,
            overlap_ms: 800,
            vad_threshold: 0.012,
            tail_chars: 400,
            ring_ms: 60000,
            live_refine: false,
            hotwords_enabled: true,
            llm_server_port: 8898,
            llm_idle_seconds: 60,
            llm_ctx_size: 8192,
        }
    }
}

impl Config {
    pub fn load(path: &std::path::Path) -> Config {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str::<Config>(&s).unwrap_or_default(),
            Err(_) => Config::default(),
        }
    }
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        let s = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| format!("Не удалось сохранить config.toml: {e}"))
    }
    pub fn models_dir_path(&self) -> PathBuf { PathBuf::from(&self.models_dir) }
    pub fn exports_dir_path(&self) -> PathBuf { PathBuf::from(&self.exports_dir) }
}