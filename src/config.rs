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
    /// Отдельный режим STT: gpu | cpu | hybrid (пусто = inference_mode).
    #[serde(default)]
    pub stt_inference_mode: String,
    /// Отдельный режим LLM: gpu | cpu | hybrid (пусто = inference_mode).
    #[serde(default)]
    pub llm_inference_mode: String,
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
    /// Диаризация спикеров в live/batch (внешние модели sherpa-onnx).
    #[serde(default = "default_true")]
    pub speaker_diarization: bool,
    /// Путь к embedding-модели спикера (ONNX). Пусто = искать в models/speakers.
    #[serde(default)]
    pub speaker_embedding_model: String,
    /// Путь к pyannote-сегментации (ONNX). Пусто = искать в models/speakers.
    #[serde(default)]
    pub speaker_segmentation_model: String,
    /// Порог кластеризации: больше = меньше спикеров.
    #[serde(default = "default_speaker_threshold")]
    pub speaker_cluster_threshold: f32,
    /// 0 = автоматически; >0 = ожидаемое число спикеров.
    #[serde(default)]
    pub speaker_max_speakers: usize,
    /// Шаг окна pyannote (меньше = точнее и медленнее; 0.15 — быстрый компромисс).
    #[serde(default = "default_speaker_window")]
    pub speaker_window_shift_ratio: f32,
}

impl Default for Config {
    fn default() -> Self {
        let root = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| PathBuf::from("."));
        Config {
            models_dir: root.join("models").to_string_lossy().to_string(),
            exports_dir: root.join("exports").to_string_lossy().to_string(),
            inference_mode: "cpu".into(),
            stt_inference_mode: "cpu".into(),
            llm_inference_mode: "cpu".into(),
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
            refine_model: String::new(),
            protocol_model: String::new(),
            pii_model: String::new(),
            llm_chunk_ratio: 0.5,
            llm_chunk_overlap_chars: 300,
            llm_gpu_layers: 0,
            engines_dir: root.join("engines").to_string_lossy().to_string(),
            chunk_ms: 4000,
            overlap_ms: 400,
            vad_threshold: 0.001,
            tail_chars: 400,
            ring_ms: 60000,
            live_refine: false,
            hotwords_enabled: true,
            llm_server_port: 8898,
            llm_idle_seconds: 60,
            llm_ctx_size: 8192,
            speaker_diarization: true,
            speaker_embedding_model: String::new(),
            speaker_segmentation_model: String::new(),
            speaker_cluster_threshold: 0.75,
            speaker_max_speakers: 0,
            speaker_window_shift_ratio: 0.15,
        }
    }
}

fn default_true() -> bool { true }
fn default_chunk_ratio() -> f32 { 0.5 }
fn default_chunk_overlap_chars() -> usize { 300 }
fn default_speaker_threshold() -> f32 { 0.75 }
fn default_speaker_window() -> f32 { 0.15 }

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
    pub fn stt_mode(&self) -> &str { if self.stt_inference_mode.trim().is_empty() { &self.inference_mode } else { &self.stt_inference_mode } }
    pub fn llm_mode(&self) -> &str { if self.llm_inference_mode.trim().is_empty() { &self.inference_mode } else { &self.llm_inference_mode } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_without_new_fields_gets_defaults() {
        let path = std::env::temp_dir().join(format!("protofon-config-old-{}.toml", std::process::id()));
        std::fs::write(&path, r#"models_dir = "m""#).unwrap();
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
