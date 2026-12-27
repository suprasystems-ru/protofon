//! Р›РѕРєР°Р»СЊРЅС‹Р№ HTTP-СЃРµСЂРІРµСЂ WebView-РёРЅС‚РµСЂС„РµР№СЃР°: СЂР°Р·РґР°С‘С‚ HTML Рё JSON API (POST /api).
//! РЎР»СѓС€Р°РµС‚ С‚РѕР»СЊРєРѕ 127.0.0.1 РЅР° СЃР»СѓС‡Р°Р№РЅРѕРј РїРѕСЂС‚Сѓ.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use crate::ipc::Ctx;

pub const INDEX_HTML: &str = include_str!("ui/index.html");
pub const LOGO_PNG: &[u8] = include_bytes!("../docs--PROTOFON/Protofon logo orange.png");
const _UI_REBUILD_MARKER: &str = "settings-ui-fixed";

pub fn start(ctx: Arc<Ctx>) -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0u16)).map_err(|e| format!("РќРµ СѓРґР°Р»РѕСЃСЊ Р·Р°РїСѓСЃС‚РёС‚СЊ Р»РѕРєР°Р»СЊРЅС‹Р№ СЃРµСЂРІРµСЂ UI: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let ctx = ctx.clone();
            std::thread::spawn(move || { let _ = handle_conn(stream, &ctx); });
        }
    });
    Ok(port)
}

fn handle_conn(mut stream: TcpStream, ctx: &Arc<Ctx>) -> std::io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    let n = stream.read(&mut buf)?;
    if n == 0 { return Ok(()); }
    let head = String::from_utf8_lossy(&buf[..n]).to_string();
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    // Content-Length
    let mut content_length = 0usize;
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") { content_length = v.trim().parse().unwrap_or(0); }
        }
    }
    let header_end = head.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
    let mut body = buf[header_end.min(n)..n].to_vec();
    while body.len() < content_length {
        let mut more = vec![0u8; (content_length - body.len()).min(65536)];
        let m = stream.read(&mut more)?;
        if m == 0 { break; }
        body.extend_from_slice(&more[..m]);
    }
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => respond(&mut stream, 200, "text/html; charset=utf-8", INDEX_HTML.as_bytes()),
        ("GET", "/logo.png") => respond(&mut stream, 200, "image/png", LOGO_PNG),
        ("GET", "/favicon.ico") => respond(&mut stream, 204, "text/plain", b""),
        ("POST", "/api") => {
            let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
            let cmd = req.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
            let resp = crate::ipc::handle(ctx, &cmd, &req);
            respond(&mut stream, 200, "application/json; charset=utf-8", resp.to_string().as_bytes())
        }
        _ => respond(&mut stream, 404, "text/plain; charset=utf-8", "not found".as_bytes()),
    }
}

fn respond(stream: &mut TcpStream, code: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match code { 200 => "OK", 204 => "No Content", 404 => "Not Found", _ => "OK" };
    let head = format!("HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", code, reason, ctype, body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

/// РС‰РµС‚ СѓСЃС‚Р°РЅРѕРІР»РµРЅРЅС‹Р№ Р±СЂР°СѓР·РµСЂ (Edge / Chrome) РґР»СЏ РѕРєРЅР° РїСЂРёР»РѕР¶РµРЅРёСЏ.
pub fn find_browser() -> Option<std::path::PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    for c in candidates {
        let p = std::path::PathBuf::from(c);
        if p.exists() { return Some(p); }
    }
    None
}
