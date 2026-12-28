//! Локальный сервер llama.cpp (llama-server) с предпрогревом и остыванием
//! (выгрузкой модели из видеопамяти) — по образцу механизма dsh-logosvoice.
//! Процесс запускается лениво, сам уходит в сон по --sleep-idle-seconds;
//! пробуждение — лёгким запросом.
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmServerStatus {
    pub state: String, // stopped | loading | ready | sleeping | error
    pub port: u16,
    pub model: String,
    pub detail: String,
    #[serde(default)]
    pub progress: u8,
}

struct ServerState {
    child: Option<Child>,
    port: u16,
    model: PathBuf,
    gpu_layers: i32,
    ctx_size: u32,
    last_error: String,
}

static SERVER: Mutex<Option<ServerState>> = Mutex::new(None);
static LAST_EXE: Mutex<Option<PathBuf>> = Mutex::new(None);
static PROGRESS: AtomicU8 = AtomicU8::new(0);
static LOADING: AtomicBool = AtomicBool::new(false);

struct LoadGuard;
impl Drop for LoadGuard { fn drop(&mut self) { LOADING.store(false, Ordering::Relaxed); } }

pub fn exe_path(engines_dir: &Path) -> PathBuf {
    for p in [engines_dir.join("llama").join("llama-server.exe"), engines_dir.join("llama-server.exe"), engines_dir.join("bin").join("llama-server.exe")] {
        if p.exists() { return p; }
    }
    engines_dir.join("llama").join("llama-server.exe")
}

/// HTTP-запрос GET без зависимостей: возвращает тело ответа.
fn http_get(port: u16, path: &str, timeout_ms: u64) -> Result<String, String> {
    use std::io::{Read, Write};
    let addr = format!("127.0.0.1:{port}");
    let sa: std::net::SocketAddr = addr.parse().map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(800)).map_err(|e| format!("соединение: {e}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(2000)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return Err(format!("HTTP {}: {}", path, head.lines().next().unwrap_or("")));
    }
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") { dechunk(body) } else { body.to_string() };
    Ok(body)
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let Some((len_hex, tail)) = rest.split_once("\r\n") else { break };
        let Ok(n) = usize::from_str_radix(len_hex.trim(), 16) else { break };
        if n == 0 { break; }
        if tail.len() < n { out.push_str(tail); break; }
        out.push_str(&tail[..n]);
        rest = tail.get(n + 2..).unwrap_or("");
    }
    out
}

/// HTTP-запрос POST с JSON-телом (без внешних зависимостей).
pub fn http_post_json(port: u16, path: &str, body: &str, timeout_ms: u64) -> Result<String, String> {
    use std::io::{Read, Write};
    let addr = format!("127.0.0.1:{port}");
    let sa: std::net::SocketAddr = addr.parse().map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(800)).map_err(|e| format!("соединение: {e}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(5000)));
    let req = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let line = head.lines().next().unwrap_or("");
    if !line.contains(" 200") {
        return Err(format!("сервер вернул: {line} {}", body.chars().take(200).collect::<String>()));
    }
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") { dechunk(body) } else { body.to_string() };
    Ok(body)
}

/// Запускает llama-server, если он ещё не запущен; возвращает признак «только что запущен».
pub fn ensure_running(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32) -> Result<bool, String> {
    PROGRESS.store(5, Ordering::Relaxed);
    LOADING.store(true, Ordering::Relaxed);
    let _loading_guard = LoadGuard;
    if let Ok(mut g) = LAST_EXE.lock() { *g = Some(exe.to_path_buf()); }
    if !exe.exists() { return Err(format!("llama-server не найден: {}", exe.display())); }
    if !model.exists() { return Err(format!("Файл модели LLM не найден: {}", model.display())); }
    let mut guard = SERVER.lock().unwrap();
    if let Some(st) = guard.as_mut() {
        let alive = st.child.as_mut().map(|c| c.try_wait().ok().flatten().is_none()).unwrap_or(false);
        let same = st.port == port && st.model == model && st.gpu_layers == gpu_layers && st.ctx_size == ctx_size;
        if alive && same { return Ok(false); }
        // Параметры изменились или процесс умер — перезапуск.
        if let Some(mut c) = st.child.take() { let _ = c.kill(); }
        *guard = None;
    }
    // Возможно, совместимый сервер уже слушает порт (перезапуск приложения) — подключаемся.
    if let Ok(props) = http_get(port, "/props", 1500) {
        let want = model.to_string_lossy().replace('\\', "\\\\");
        if props.contains(&want) || props.contains(&model.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()) {
            *guard = Some(ServerState { child: None, port, model: model.to_path_buf(), gpu_layers, ctx_size, last_error: String::new() });
            return Ok(false);
        }
        return Err(format!("Порт {port} занят другим сервером llama.cpp"));
    }
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut cmd = Command::new(exe);
    #[cfg(windows)] { cmd.creation_flags(0x08000000); }
    cmd.arg("--model").arg(model);
    cmd.arg("--host").arg("127.0.0.1");
    cmd.arg("--port").arg(port.to_string());
    cmd.arg("--ctx-size").arg(ctx_size.to_string());
    cmd.arg("--parallel").arg("1");
    cmd.arg("--gpu-layers").arg(gpu_layers.to_string());
    cmd.arg("--no-warmup");
    cmd.arg("--jinja");
    cmd.arg("--reasoning").arg("off");
    if idle_seconds > 0 { cmd.arg("--sleep-idle-seconds").arg(idle_seconds.to_string()); }
    cmd.current_dir(&dir);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let child = cmd.spawn().map_err(|e| format!("Не удалось запустить llama-server: {e}"))?;
    PROGRESS.store(10, Ordering::Relaxed);
    *guard = Some(ServerState { child: Some(child), port, model: model.to_path_buf(), gpu_layers, ctx_size, last_error: String::new() });
    // Ждём готовности /health (до 90 с).
    let start = std::time::Instant::now();
    let expected_ms = (std::fs::metadata(model).map(|m| m.len() as f64 / 1024.0 / 1024.0).unwrap_or(500.0) * 4.0).clamp(2000.0, 30000.0);
    loop {
        if let Ok(h) = http_get(port, "/health", 1500) {
            if h.contains("ok") { return Ok(true); }
        }
        if start.elapsed().as_secs() > 90 {
            drop(guard);
            let _ = stop();
            return Err("llama-server не ответил за 90 секунд".into());
        }
        let pct = (10.0 + (start.elapsed().as_secs_f64() * 1000.0 / expected_ms).min(1.0) * 82.0).min(92.0) as u8;
        PROGRESS.store(pct, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}

/// Предпрогрев: запуск сервера и лёгкий запрос (max_tokens=1) для загрузки модели в память.
pub fn warm(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32) -> Result<LlmServerStatus, String> {
    LOADING.store(true, Ordering::Relaxed);
    let _loading_guard = LoadGuard;
    ensure_running(exe, model, port, gpu_layers, idle_seconds, ctx_size)?;
    PROGRESS.store(95, Ordering::Relaxed);
    let body = serde_json::json!({
        "model": "local", "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 1, "temperature": 0.0, "stream": false
    }).to_string();
    http_post_json(port, "/v1/chat/completions", &body, 120_000)?;
    PROGRESS.store(100, Ordering::Relaxed);
    let st = status(port, model)?;
    if st.state != "ready" && st.state != "sleeping" { return Err(format!("LLM не готова: {}", st.detail)); }
    Ok(st)
}

/// Текущий статус: stopped / loading / ready / sleeping / error.
pub fn status(port: u16, model: &Path) -> Result<LlmServerStatus, String> {
    let model_s = model.display().to_string();
    if LOADING.load(Ordering::Relaxed) {
        return Ok(LlmServerStatus { state: "loading".into(), port, model: model_s, detail: "модель загружается".into(), progress: PROGRESS.load(Ordering::Relaxed).max(5) });
    }
    let guard = SERVER.lock().unwrap();
    let alive = guard.as_ref().and_then(|s| s.child.as_ref().map(|_| true)).unwrap_or(false);
    drop(guard);
    match http_get(port, "/props", 1500) {
        Ok(props) => {
            let sleeping = props.contains("\"is_sleeping\":true") || props.contains("\"is_sleeping\": true");
            Ok(LlmServerStatus { state: if sleeping { "sleeping".into() } else { "ready".into() }, port, model: model_s, detail: if sleeping { "модель выгружена из памяти".into() } else { "модель загружена".into() }, progress: if sleeping { 100 } else { PROGRESS.load(Ordering::Relaxed).max(100) } })
        }
        Err(_) => {
            if alive { Ok(LlmServerStatus { state: "loading".into(), port, model: model_s, detail: "сервер запускается".into(), progress: PROGRESS.load(Ordering::Relaxed).max(5) }) }
            else { Ok(LlmServerStatus { state: "stopped".into(), port, model: model_s, detail: "сервер не запущен".into(), progress: 0 }) }
        }
    }
}

/// Остановить сервер и освободить память (остывание/выгрузка).
pub fn stop() -> Result<(), String> {
    PROGRESS.store(0, Ordering::Relaxed);
    let mut guard = SERVER.lock().unwrap();
    let mut port = None;
    if let Some(st) = guard.as_mut() {
        port = Some(st.port);
        if let Some(mut c) = st.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    *guard = None;
    drop(guard);
    if let Some(exe) = LAST_EXE.lock().ok().and_then(|g| g.clone()) {
        crate::util::kill_processes_by_image(&exe);
    }
    if let Some(p) = port {
        for _ in 0..60 {
            if std::net::TcpStream::connect_timeout(&format!("127.0.0.1:{p}").parse().unwrap_or_else(|_| "127.0.0.1:1".parse().unwrap()), std::time::Duration::from_millis(100)).is_err() { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Ok(())
}

/// Убивает оставшиеся от прошлых запусков процессы нашего llama-server (только по полному пути).
pub fn cleanup_stale(exe: &Path) {
    if let Ok(mut g) = LAST_EXE.lock() { *g = Some(exe.to_path_buf()); }
    let _ = crate::util::kill_processes_by_image(exe);
}

/// Генерация через llama-server (модель автоматически пробуждается запросом).
pub fn chat(exe: &Path, model: &Path, port: u16, gpu_layers: i32, idle_seconds: u32, ctx_size: u32, system: &str, prompt: &str, max_tokens: u32) -> Result<String, String> {
    ensure_running(exe, model, port, gpu_layers, idle_seconds, ctx_size)?;
    let body = serde_json::json!({
        "model": "local",
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": prompt}
        ],
        "temperature": 0.15,
        "max_tokens": max_tokens.min(4096),
        "stream": false
    }).to_string();
    let resp = http_post_json(port, "/v1/chat/completions", &body, 600_000)?;
    let v: serde_json::Value = serde_json::from_str(&resp).map_err(|e| format!("Некорректный ответ llama-server: {e}"))?;
    if let Some(err) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(format!("llama-server: {err}"));
    }
    Ok(v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).unwrap_or("").trim().to_string())
}
