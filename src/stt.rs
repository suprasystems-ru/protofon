//! STT Engine Abstraction: трейт SttEngine, локальные движки через sherpa-onnx CLI
//! (GigaAM v4 / Whisper / Parakeet / Vosk), облачный HTTP-адаптер.
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
    pub tokens: Vec<String>,
    pub timestamps: Vec<f32>,
}

pub trait SttEngine: Send + Sync {
    fn name(&self) -> &str;
    fn supports_hotwords(&self) -> bool { false }
    fn supports_dual_head(&self) -> bool { false }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String>;
    fn transcribe_pcm(&self, _samples: &[f32], _language: &str) -> Result<SttResult, String> {
        Err(format!("Потоковый STT не поддерживается движком {}", self.name()))
    }
    fn live_step_ms(&self) -> u64 { 900 }
    fn unload(&mut self) {}
}

pub struct SherpaEngine {
    pub engine: String,
    pub model_dir: PathBuf,
    pub exe: PathBuf,
    pub threads: u32,
    pub provider: String,
}

fn find_server_exe(base: &Path) -> Option<PathBuf> {
    [base.join("sherpa").join("sherpa-onnx-offline-websocket-server.exe"), base.join("sherpa-onnx-offline-websocket-server.exe"), base.join("bin").join("sherpa-onnx-offline-websocket-server.exe")].into_iter().find(|p| p.exists())
}

impl SherpaEngine {
    pub fn from_config(cfg: &crate::config::Config, models_dir: &Path) -> Option<SherpaEngine> {
        let base = PathBuf::from(&cfg.engines_dir);
        let exe = find_server_exe(&base)?;
        let model_dir = resolve_model_dir(&cfg.stt_engine, &cfg.stt_model_path, models_dir)?;
        let provider = provider_for(cfg.stt_mode(), exe.parent().unwrap_or(Path::new(".")));
        Some(SherpaEngine { engine: cfg.stt_engine.clone(), model_dir, exe, threads: default_threads(), provider })
    }
    /// Готовит ASCII-каталог с моделью и возвращает аргументы запуска сервера sherpa-onnx.
    fn prepare(&self) -> Result<(PathBuf, Vec<String>), String> {
        let nested = self.model_dir.join("gigaam-v4-rnnt");
        let dir = if nested.join("tokens.txt").exists() { &nested } else { &self.model_dir };
        let exe_dir = self.exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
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
        if self.engine == "whisper" {
            let find = |pred: &dyn Fn(&str) -> bool| -> Option<PathBuf> {
                std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.is_file() && p.file_name().and_then(|s| s.to_str()).map(|n| pred(&n.to_lowercase())).unwrap_or(false))
            };
            let enc = find(&|n| n.contains("encoder") && n.ends_with(".onnx"));
            let dec = find(&|n| n.contains("decoder") && n.ends_with(".onnx"));
            let tok = find(&|n| n.ends_with(".txt") && n.contains("token"));
            let (enc, dec, tok) = (enc.ok_or("В папке Whisper не найден encoder ONNX")?, dec.ok_or("В папке Whisper не найден decoder ONNX")?, tok.ok_or("В папке Whisper не найден tokens.txt")?);
            let en = enc.file_name().and_then(|s| s.to_str()).unwrap_or("encoder.onnx").to_string();
            let dn = dec.file_name().and_then(|s| s.to_str()).unwrap_or("decoder.onnx").to_string();
            let tn = tok.file_name().and_then(|s| s.to_str()).unwrap_or("tokens.txt").to_string();
            let mut args = vec![
                format!("--whisper-encoder={}", stage_file(&en, &enc)?),
                format!("--whisper-decoder={}", stage_file(&dn, &dec)?),
                format!("--tokens={}", stage_file(&tn, &tok)?),
                "--whisper-language=ru".to_string(),
                "--whisper-task=transcribe".to_string(),
                "--model-type=whisper".to_string(),
                "--decoding-method=greedy_search".to_string(),
            ];
            return Ok((stage, args));
        }
        let tokens_src = if self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt").exists() { self.model_dir.join("gigaam-v4-rnnt").join("tokens.txt") } else { self.model_dir.join("tokens.txt") };
        let mut args: Vec<String> = vec![format!("--tokens={}", stage_file("tokens.txt", &tokens_src)?)];
        let prefer_int8 = self.provider != "cuda";
        let enc_order: [&str; 2] = if prefer_int8 { ["encoder.int8.onnx", "encoder.onnx"] } else { ["encoder.onnx", "encoder.int8.onnx"] };
        let dec_order: [&str; 2] = if prefer_int8 { ["decoder.int8.onnx", "decoder.onnx"] } else { ["decoder.onnx", "decoder.int8.onnx"] };
        let joi_order: [&str; 2] = if prefer_int8 { ["joiner.int8.onnx", "joiner.onnx"] } else { ["joiner.onnx", "joiner.int8.onnx"] };
        let enc = enc_order.iter().map(|n| dir.join(n)).find(|p| p.exists());
        let dec = dec_order.iter().map(|n| dir.join(n)).find(|p| p.exists());
        let joi = joi_order.iter().map(|n| dir.join(n)).find(|p| p.exists());
        if let (Some(enc), Some(dec), Some(joi)) = (enc, dec, joi) {
            let en = enc.file_name().and_then(|s| s.to_str()).unwrap_or("encoder.onnx").to_string();
            let dn = dec.file_name().and_then(|s| s.to_str()).unwrap_or("decoder.onnx").to_string();
            let jn = joi.file_name().and_then(|s| s.to_str()).unwrap_or("joiner.onnx").to_string();
            args.push(format!("--encoder={}", stage_file(&en, &enc)?));
            args.push(format!("--decoder={}", stage_file(&dn, &dec)?));
            args.push(format!("--joiner={}", stage_file(&jn, &joi)?));
            args.push(format!("--decoding-method={}", if self.provider == "cuda" { "greedy_search" } else { "modified_beam_search" }));
        } else if dir.join("model.onnx").exists() {
            args.push(format!("--model={}", stage_file("model.onnx", &dir.join("model.onnx"))?));
        } else if dir.join("model.int8.onnx").exists() {
            args.push(format!("--model={}", stage_file("model.int8.onnx", &dir.join("model.int8.onnx"))?));
        } else {
            return Err(format!("В папке модели {} не найден файл модели (encoder/decoder/joiner или model.onnx)", dir.display()));
        }
        Ok((stage, args))
    }
}

struct ServerState { child: Child, port: u16, key: String, exe: PathBuf }
static WS_SERVER: std::sync::Mutex<Option<ServerState>> = std::sync::Mutex::new(None);

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Не удалось выбрать порт STT: {e}"))?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.port())
}

/// Запускает один постоянный сервер sherpa-onnx (модель загружается один раз).
impl SherpaEngine {
    fn ensure_server(&self) -> Result<u16, String> {
        self.ensure_server_with_progress(None)
    }

    fn ensure_server_with_progress(&self, progress: Option<&std::sync::atomic::AtomicU8>) -> Result<u16, String> {
        let (stage, args) = self.prepare()?;
        let key = format!("{}|{}|{}|{}", self.exe.display(), stage.display(), args.join(" "), self.provider);
        let mut guard = WS_SERVER.lock().map_err(|_| "Блокировка STT недоступна".to_string())?;
        if let Some(st) = guard.as_mut() {
            let alive = st.child.try_wait().ok().flatten().is_none();
            if alive && st.key == key { if let Some(p) = progress { p.store(95, std::sync::atomic::Ordering::SeqCst); } return Ok(st.port); }
            let _ = st.child.kill();
            let _ = st.child.wait();
        }
        *guard = None;
        let port = free_port()?;
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)] { cmd.creation_flags(0x08000000); }
        cmd.current_dir(&stage);
        cmd.args(&args);
        cmd.arg(format!("--port={port}"));
        cmd.arg("--num-work-threads=1");
        cmd.arg(format!("--num-threads={}", self.threads));
        cmd.arg(format!("--provider={}", self.provider));
        cmd.arg("--max-batch-size=1");
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("Не удалось запустить STT сервер: {e}"))?;
        let start = Instant::now();
        let expected_secs = if self.provider == "cuda" { 20.0f32 } else { 6.0f32 };
        loop {
            if let Ok(Some(status)) = child.try_wait() { return Err(format!("STT сервер завершился при запуске: {status}")); }
            if let Ok(addr) = format!("127.0.0.1:{port}").parse() {
                if TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok() { break; }
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("STT сервер не запустился за 60 секунд".into());
            }
            if let Some(p) = progress {
                let frac = (start.elapsed().as_secs_f32() / expected_secs).min(1.0);
                let pct = 40.0 + frac * 55.0;
                p.store(pct.min(95.0) as u8, std::sync::atomic::Ordering::SeqCst);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Some(p) = progress { p.store(95, std::sync::atomic::Ordering::SeqCst); }
        *guard = Some(ServerState { child, port, key, exe: self.exe.clone() });
        Ok(port)
    }
}

/// Прогревает STT-сервер (загружает модель один раз) и проверяет готовность.
pub fn preload(cfg: &crate::config::Config, models_dir: &Path) -> Result<(), String> {
    if cfg.stt_engine == "cloud" { return Ok(()); }
    let e = SherpaEngine::from_config(cfg, models_dir).ok_or_else(|| "Модель STT не найдена".to_string())?;
    e.ensure_server().map(|_| ())
}

/// Прогрев STT с обновлением прогресса (40..95%) во время загрузки модели.
pub fn preload_with_progress(cfg: &crate::config::Config, models_dir: &Path, progress: &std::sync::atomic::AtomicU8) -> Result<(), String> {
    if cfg.stt_engine == "cloud" { return Ok(()); }
    let e = SherpaEngine::from_config(cfg, models_dir).ok_or_else(|| "Модель STT не найдена".to_string())?;
    e.ensure_server_with_progress(Some(progress)).map(|_| ())
}

/// Останавливает фоновый STT-сервер (при сбросе STT и выходе).
pub fn stop_server() {
    if let Ok(mut g) = WS_SERVER.lock() {
        if let Some(mut st) = g.take() {
            let _ = st.child.kill();
            let _ = st.child.wait();
            crate::util::kill_processes_by_image(&st.exe);
        }
    }
}

/// Убирает осиротевшие STT-серверы от прошлых аварийных завершений (только наш путь).
pub fn cleanup_stale(cfg: &crate::config::Config) {
    let base = Path::new(&cfg.engines_dir);
    for p in [base.join("sherpa").join("sherpa-onnx-offline-websocket-server.exe"), base.join("sherpa-onnx-offline-websocket-server.exe"), base.join("bin").join("sherpa-onnx-offline-websocket-server.exe")] {
        if p.exists() { let _ = crate::util::kill_processes_by_image(&p); }
    }
}

fn default_threads() -> u32 {
    std::thread::available_parallelism().map(|n| (n.get() as u32).min(16)).unwrap_or(4)
}

fn provider_for(mode: &str, exe_dir: &Path) -> String {
    if mode == "gpu" || mode == "hybrid" {
        let has_cuda = exe_dir.join("onnxruntime_providers_cuda.dll").is_file()
            && (exe_dir.join("cublas64_12.dll").is_file() || exe_dir.join("cublas64_13.dll").is_file())
            && (exe_dir.join("cudart64_12.dll").is_file() || exe_dir.join("cudart64_13.dll").is_file())
            && (exe_dir.join("cudnn64_9.dll").is_file() || exe_dir.join("cudnn64_10.dll").is_file());
        if has_cuda { return "cuda".into(); }
    }
    "cpu".into()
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
    let exe = find_server_exe(&base).ok_or_else(|| format!("Не найден движок STT sherpa-onnx в {}", base.display()))?;
    let dir = resolve_model_dir(&cfg.stt_engine, &cfg.stt_model_path, models_dir).ok_or_else(|| "Папка модели STT не найдена".to_string())?;
    let nested = dir.join("gigaam-v4-rnnt"); let d = if nested.join("tokens.txt").exists() { &nested } else { &dir };
    let has_tokens = d.join("tokens.txt").exists() || (cfg.stt_engine == "whisper" && std::fs::read_dir(d).map(|rd| rd.flatten().any(|e| { let n = e.file_name().to_string_lossy().to_lowercase(); n.ends_with(".txt") && n.contains("token") })).unwrap_or(false));
    if !has_tokens { return Err(format!("В папке модели STT нет tokens.txt: {}", d.display())); }
    let has_onnx = if cfg.stt_engine == "whisper" {
        let rd = std::fs::read_dir(d).ok(); let names: Vec<String> = rd.map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
        names.iter().any(|n| n.contains("encoder") && n.ends_with(".onnx")) && names.iter().any(|n| n.contains("decoder") && n.ends_with(".onnx"))
    } else { ["encoder.onnx","encoder.int8.onnx","decoder.onnx","joiner.onnx","joiner.int8.onnx","model.onnx","model.int8.onnx"].iter().any(|n| d.join(n).exists()) };
    if !has_onnx { return Err(format!("В папке модели STT нет файлов ONNX: {}", d.display())); }
    if !exe.exists() { return Err(format!("Не найден движок STT: {}", exe.display())); }
    Ok(dir)
}

pub(crate) fn read_wav_samples(path: &Path) -> Result<Vec<f32>, String> {
    let b = std::fs::read(path).map_err(|e| format!("Аудио не прочитано: {e}"))?;
    let mut off = 12usize;
    let mut rate = 16000u32;
    let mut data_off = 0usize;
    let mut data_len = 0usize;
    while off + 8 <= b.len() {
        let id = &b[off..off + 4];
        let sz = u32::from_le_bytes([b[off+4], b[off+5], b[off+6], b[off+7]]) as usize;
        if id == b"fmt " && off + 14 <= b.len() { rate = u16::from_le_bytes([b[off+12], b[off+13]]) as u32; }
        if id == b"data" { data_off = off + 8; data_len = sz.min(b.len() - data_off); break; }
        off += 8 + sz + (sz & 1);
    }
    if data_off == 0 || data_len == 0 { return Err("В WAV не найден блок data".into()); }
    let mut samples: Vec<f32> = b[data_off..data_off + data_len].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
    if rate != crate::audio::TARGET_RATE {
        samples = crate::audio::Resampler::new(rate).process(&samples);
    }
    Ok(samples)
}

fn write_frame(s: &mut TcpStream, payload: &[u8], opcode: u8) -> std::io::Result<()> {
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    let mut hdr = Vec::with_capacity(14);
    hdr.push(0x80 | opcode);
    let n = payload.len();
    if n < 126 { hdr.push(0x80 | n as u8); }
    else if n <= 65535 { hdr.push(0x80 | 126); hdr.extend_from_slice(&(n as u16).to_be_bytes()); }
    else { hdr.push(0x80 | 127); hdr.extend_from_slice(&(n as u64).to_be_bytes()); }
    hdr.extend_from_slice(&mask);
    let masked: Vec<u8> = payload.iter().enumerate().map(|(i, &b)| b ^ mask[i % 4]).collect();
    s.write_all(&hdr)?;
    s.write_all(&masked)?;
    s.flush()
}

fn read_n(s: &mut TcpStream, n: usize) -> std::io::Result<Vec<u8>> {
    let mut out = vec![0u8; n];
    s.read_exact(&mut out)?;
    Ok(out)
}

fn read_message(s: &mut TcpStream) -> Result<String, String> {
    let mut data: Vec<u8> = Vec::new();
    loop {
        let h = read_n(s, 2).map_err(|e| format!("STT соединение: {e}"))?;
        let fin = (h[0] & 0x80) != 0;
        let op = h[0] & 0x0f;
        let masked = (h[1] & 0x80) != 0;
        let mut len = (h[1] & 0x7f) as usize;
        if len == 126 { let b = read_n(s, 2).map_err(|e| e.to_string())?; len = u16::from_be_bytes([b[0], b[1]]) as usize; }
        else if len == 127 { let b = read_n(s, 8).map_err(|e| e.to_string())?; len = u64::from_be_bytes([b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7]]) as usize; }
        let mask = if masked { Some(read_n(s, 4).map_err(|e| e.to_string())?) } else { None };
        let mut payload = read_n(s, len).map_err(|e| e.to_string())?;
        if let Some(m) = mask { for i in 0..payload.len() { payload[i] ^= m[i % 4]; } }
        match op {
            1 | 0 => { data.extend_from_slice(&payload); if fin { return Ok(String::from_utf8_lossy(&data).to_string()); } }
            9 => { let _ = write_frame(s, &payload, 10); }
            8 => { return Err(format!("STT сервер закрыл соединение: {}", String::from_utf8_lossy(&payload))); }
            _ => { if fin && !data.is_empty() { return Ok(String::from_utf8_lossy(&data).to_string()); } }
        }
    }
}

fn ws_transcribe_parsed(port: u16, samples: &[f32]) -> Result<(String, Vec<String>, Vec<f32>), String> {
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).map_err(|e| format!("STT соединение: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let req = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut head: Vec<u8> = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut b).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        head.push(b[0]);
        if head.len() > 8192 { break; }
    }
    if !head.starts_with(b"HTTP/1.1 101") { return Err(format!("STT handshake: {}", String::from_utf8_lossy(&head).lines().next().unwrap_or(""))); }
    let mut payload = Vec::with_capacity(8 + samples.len() * 4);
    payload.extend_from_slice(&(crate::audio::TARGET_RATE as i32).to_le_bytes());
    payload.extend_from_slice(&((samples.len() * 4) as i32).to_le_bytes());
    for s in samples { payload.extend_from_slice(&s.to_le_bytes()); }
    for chunk in payload.chunks(10240) { write_frame(&mut stream, chunk, 2).map_err(|e| e.to_string())?; }
    let msg = read_message(&mut stream)?;
    let v: serde_json::Value = serde_json::from_str(&msg).unwrap_or(serde_json::Value::Null);
    let text = v.get("text").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_else(|| parse_sherpa_text(&msg));
    let tokens: Vec<String> = v.get("tokens").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|t| t.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    let timestamps: Vec<f32> = v.get("timestamps").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|t| t.as_f64().map(|f| f as f32)).collect()).unwrap_or_default();
    Ok((text, tokens, timestamps))
}

#[allow(dead_code)]
fn ws_transcribe(port: u16, samples: &[f32]) -> Result<String, String> {
    ws_transcribe_parsed(port, samples).map(|(t, _, _)| t)
}

impl SttEngine for SherpaEngine {
    fn name(&self) -> &str { &self.engine }
    fn supports_hotwords(&self) -> bool { self.engine == "gigaam" || self.engine == "vosk" }
    fn supports_dual_head(&self) -> bool { self.engine == "gigaam" }
    fn transcribe(&self, req: &SttRequest) -> Result<SttResult, String> {
        let port = self.ensure_server()?;
        let samples = read_wav_samples(&req.audio_path)?;
        let (text, tokens, timestamps) = ws_transcribe_parsed(port, &samples)?;
        Ok(SttResult { text: text.trim().to_string(), engine: self.engine.clone(), tokens, timestamps })
    }
    fn transcribe_pcm(&self, samples: &[f32], _language: &str) -> Result<SttResult, String> {
        let port = self.ensure_server()?;
        let (text, tokens, timestamps) = ws_transcribe_parsed(port, samples)?;
        Ok(SttResult { text: text.trim().to_string(), engine: self.engine.clone(), tokens, timestamps })
    }
    fn live_step_ms(&self) -> u64 {
        if self.provider == "cuda" { 450 } else { 900 }
    }
    fn unload(&mut self) { stop_server(); }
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
        Ok(SttResult { text: text.trim().to_string(), engine: "cloud".into(), tokens: Vec::new(), timestamps: Vec::new() })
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
    fn stt_real_gigaam_cuda_pcm_returns_tokens() {
        let model = std::path::PathBuf::from("D:\\AI\\Локальные модели\\gigaam-v4");
        let audio = std::path::PathBuf::from("D:\\AI\\PROTOFON\\tmp\\rec_0012.wav");
        if !model.exists() || !audio.exists() { eprintln!("skip: missing model/audio"); return; }
        let mut cfg = crate::config::Config::default();
        cfg.engines_dir = "D:\\AI\\PROTOFON\\engines".into();
        cfg.stt_engine = "gigaam".into();
        cfg.stt_model_path = model.display().to_string();
        cfg.stt_inference_mode = "gpu".into();
        let eng = SherpaEngine::from_config(&cfg, std::path::Path::new("D:\\AI\\Локальные модели")).expect("engine");
        assert_eq!(eng.provider, "cuda", "CUDA provider must be selected with deployed DLLs");
        let samples = read_wav_samples(&audio).expect("wav");
        let take = samples.len().min(16000 * 4);
        let res = eng.transcribe_pcm(&samples[..take], "ru").expect("pcm transcribe");
        eprintln!("CUDA PCM text: {} | tokens: {}", res.text, res.tokens.len());
        assert!(!res.text.trim().is_empty());
        assert!(!res.tokens.is_empty() && res.tokens.len() == res.timestamps.len());
        stop_server();
    }
    #[test]
    #[ignore]
    fn stt_real_gigaam_speech() {
        let model = std::path::PathBuf::from("D:\\AI\\Локальные модели\\gigaam-v4");
        let audio = std::path::PathBuf::from("D:\\AI\\PROTOFON\\tmp\\test_russian.wav");
        if !model.exists() || !audio.exists() { eprintln!("skip: missing model/audio"); return; }
        let exe = std::path::PathBuf::from("D:\\AI\\PROTOFON\\engines\\sherpa\\sherpa-onnx-offline-websocket-server.exe");
        let eng = SherpaEngine { engine: "gigaam".into(), model_dir: model, exe, threads: 4, provider: "cpu".into() };
        let res = eng.transcribe(&SttRequest { audio_path: audio, tail: String::new(), hotwords: vec![], language: "ru".into() }).expect("transcribe");
        eprintln!("TRANSCRIPT: {}", res.text);
        stop_server();
        assert!(res.text.to_lowercase().contains("протофон") || res.text.to_lowercase().contains("проверка"), "unexpected: {}", res.text);
    }
}
