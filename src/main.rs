#![windows_subsystem = "windows"]
//! PROTOFON v1.0 — локальный десктоп-транскрибатор и протоколёр встреч (русский язык).
//! Zero-Leak Root: всё состояние внутри APP_ROOT.
mod app_root;
mod batch;
mod chunking;
mod diarize;
mod audio;
mod config;
mod engine;
mod export;
mod glossary;
mod ipc;
mod live;
mod llm;
mod llm_server;
mod logging;
mod models;
mod phonetic;
mod pii;
mod postprocess;
mod speakers;
mod prompts;
mod sanitizer;
mod stt;
mod util;
mod webui;

use std::sync::Arc;

fn main() {
    // Единственный экземпляр: повторный запуск ярлыка не открывает лишнее окно.
    if !acquire_single_instance() { return; }
    dismiss_startup_cursor();
    // 1. Root Resolver + блокирующая проверка прав.
    let app_root = match app_root::AppRoot::from_exe() {
        Ok(r) => r,
        Err(e) => { show_blocking_error(&e); std::process::exit(2); }
    };
    if let Err(e) = app_root.ensure_layout() {
        show_blocking_error(&e);
        std::process::exit(2);
    }
    // 2. Environment Sanitizer до инициализации рантаймов.
    sanitizer::sanitize(&app_root.root);
    let cfg0 = config::Config::load(&app_root.config_path());
    llm_server::cleanup_stale(&llm::resolve_server_exe(&cfg0));
    stt::cleanup_stale(&cfg0);
    let log = logging::Logger::new(&app_root.logs());
    log.info(&format!("Запуск PROTOFON 1.0.0, APP_ROOT={}", app_root.root.display()));

    // 3. Конфигурация, глоссарий, сессия.
    let cfg = config::Config::load(&app_root.config_path());
    if !app_root.config_path().exists() { let _ = cfg.save(&app_root.config_path()); }
    let glossary = glossary::Glossary::load(&app_root.root);
    let model_dir = cfg.models_dir_path();
    let session = engine::Session::new(cfg.clone(), glossary, app_root.root.clone(), model_dir.clone());
    let ctx: Arc<ipc::Ctx> = Arc::new(ipc::Ctx {
        shutdown: std::sync::atomic::AtomicBool::new(false),
        window_hwnd: std::sync::atomic::AtomicIsize::new(0),
        session: std::sync::Mutex::new(session),
        cfg: std::sync::Mutex::new(cfg),
        model_dir: std::sync::Mutex::new(model_dir),
        app_root: app_root.root.clone(),
        active_archive: std::sync::Mutex::new(String::new()),
        batch: std::sync::Mutex::new(batch::BatchState::default()),
    });

    // 4. Локальный HTTP-сервер UI.
    let port = match webui::start(ctx.clone()) {
        Ok(p) => p,
        Err(e) => { show_blocking_error(&e); std::process::exit(3); }
    };
    let url = format!("http://127.0.0.1:{port}/");
    log.info(&format!("UI: {url}"));
    println!("PROTOFON_UI={url}");

    // 5. Окно приложения: браузер в режиме --app с профилем внутри APP_ROOT\cache.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--server-only") {
        log.info("Режим --server-only: без окна");
        loop { std::thread::sleep(std::time::Duration::from_secs(3600)); }
    }
    if args.iter().any(|a| a == "--headless") {
        log.info("Режим --headless: окно не открывается");
        loop { std::thread::sleep(std::time::Duration::from_secs(3600)); }
    }
    {
        let browser = match webui::find_browser() {
            Some(b) => b,
            None => { show_blocking_error("Не найден Microsoft Edge или Google Chrome для отображения интерфейса."); std::process::exit(4); }
        };
        let profile = app_root.cache().join("webview");
        let _ = std::fs::create_dir_all(&profile);
        let browser_args = browser_args(&url, &profile);
        let mut child = match std::process::Command::new(&browser).args(browser_args).spawn() {
            Ok(c) => c,
            Err(e) => { show_blocking_error(&format!("Не удалось запустить браузер: {e}")); std::process::exit(4); }
        };
        log.info(&format!("Окно приложения запущено ({})", browser.display()));
        log.info("Ожидание сигнала завершения от UI");
        let start = std::time::Instant::now();
        let mut seen = false;
        let mut brand_count = 0u8;
        let mut last_brand = std::time::Instant::now();
        let mut last_rgn: Option<(i32, i32, i32, i32)> = None;
        let mut missing_since: Option<std::time::Instant> = None;
        loop {
            if ctx.shutdown.load(std::sync::atomic::Ordering::SeqCst) { break; }
            let window = find_protofon_window();
            if let Some(hwnd) = window {
                ctx.window_hwnd.store(hwnd as isize, std::sync::atomic::Ordering::SeqCst);
                if !seen || (brand_count < 3 && last_brand.elapsed().as_millis() > 900) {
                    brand_window(hwnd, &app_root.root);
                    brand_count = brand_count.saturating_add(1);
                    last_brand = std::time::Instant::now();
                    last_rgn = None;
                }
                clip_edge_titlebar(hwnd, &mut last_rgn);
                seen = true; missing_since = None;
            }
            else if seen {
                let since = *missing_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed().as_secs() >= 8 { log.info("Окно приложения закрыто (watchdog), завершение"); break; }
            } else if start.elapsed().as_secs() >= 25 {
                log.info("Окно приложения не появилось, завершение"); break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let _ = child.kill();
    }
    stt::stop_server();
    let _ = llm_server::stop();
    log.info("Окно закрыто, завершение");
}

fn find_protofon_window() -> Option<*mut std::ffi::c_void> {
    use std::sync::atomic::{AtomicIsize, Ordering};
    static FOUND: AtomicIsize = AtomicIsize::new(0);
    #[link(name = "user32", kind = "raw-dylib")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(*mut core::ffi::c_void, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowTextW(hwnd: *mut core::ffi::c_void, buf: *mut u16, max: i32) -> i32;
        fn IsWindowVisible(hwnd: *mut core::ffi::c_void) -> i32;
    }
    extern "system" fn callback(hwnd: *mut core::ffi::c_void, _lparam: isize) -> i32 {
        if unsafe { IsWindowVisible(hwnd) } == 0 { return 1; }
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            if title.to_uppercase().contains("PROTOFON") { FOUND.store(hwnd as isize, Ordering::SeqCst); return 0; }
        }
        1
    }
    FOUND.store(0, Ordering::SeqCst);
    unsafe { EnumWindows(callback, 0); }
    let v = FOUND.load(Ordering::SeqCst);
    if v == 0 { None } else { Some(v as *mut std::ffi::c_void) }
}

/// Фирменная окантовка окна: убираем системный заголовок WS_CAPTION у Edge --app,
/// оставляем фирменный UI-kit header, янтарную рамку, тень и оранжевую иконку на панели задач.
fn brand_window(hwnd: *mut std::ffi::c_void, root: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "user32", kind = "raw-dylib")]
        extern "system" {
            fn LoadImageW(hinst: *mut std::ffi::c_void, name: *const u16, typ: u32, cx: i32, cy: i32, flags: u32) -> *mut std::ffi::c_void;
            fn SendMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
            fn SetClassLongPtrW(hwnd: *mut std::ffi::c_void, index: i32, value: isize) -> isize;
            fn SetWindowTextW(hwnd: *mut std::ffi::c_void, text: *const u16) -> i32;
            fn GetWindowLongPtrW(hwnd: *mut std::ffi::c_void, index: i32) -> isize;
            fn SetWindowLongPtrW(hwnd: *mut std::ffi::c_void, index: i32, value: isize) -> isize;
            fn SetWindowPos(hwnd: *mut std::ffi::c_void, after: *mut std::ffi::c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        }
        #[link(name = "dwmapi", kind = "raw-dylib")]
        extern "system" {
            fn DwmSetWindowAttribute(hwnd: *mut std::ffi::c_void, attr: u32, value: *const std::ffi::c_void, size: u32) -> i32;
        }
        let icon_path = root.join("assets").join("protofon.ico");
        let wide_icon: Vec<u16> = icon_path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let title: Vec<u16> = "PROTOFON".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = SetWindowTextW(hwnd, title.as_ptr());
            let big = LoadImageW(std::ptr::null_mut(), wide_icon.as_ptr(), 1, 256, 256, 0x10);
            let small = LoadImageW(std::ptr::null_mut(), wide_icon.as_ptr(), 1, 32, 32, 0x10);
            if !big.is_null() {
                SendMessageW(hwnd, 0x0080, 1, big as isize);
                SetClassLongPtrW(hwnd, -14, big as isize);
            }
            if !small.is_null() {
                SendMessageW(hwnd, 0x0080, 0, small as isize);
                SetClassLongPtrW(hwnd, -34, small as isize);
            }
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const std::ffi::c_void, 4);
            let corner: i32 = 1; // DWMWCP_DONOTROUND — без внешнего контура DWM вокруг обрезанного окна
            let _ = DwmSetWindowAttribute(hwnd, 33, &corner as *const i32 as *const std::ffi::c_void, 4);
            let border: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE — рисуем только 3px CSS-рамку внутри UI
            let _ = DwmSetWindowAttribute(hwnd, 34, &border as *const u32 as *const std::ffi::c_void, 4);
            let ncrp: i32 = 1; // DWMNCRP_DISABLED — убрать неклиентскую полосу DWM над окном
            let _ = DwmSetWindowAttribute(hwnd, 2, &ncrp as *const i32 as *const std::ffi::c_void, 4);
            let caption: u32 = 0x001a1917; // #17191a
            let _ = DwmSetWindowAttribute(hwnd, 35, &caption as *const u32 as *const std::ffi::c_void, 4);
            let text: u32 = 0x00b2dbeb; // #ebdbb2
            let _ = DwmSetWindowAttribute(hwnd, 36, &text as *const u32 as *const std::ffi::c_void, 4);
            let style = GetWindowLongPtrW(hwnd, -16);
            // Убираем WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME, чтобы убрать пустую полосу сверху
            let borderless = style & !(0x00C0_0000isize | 0x0004_0000isize | 0x0080_0000isize | 0x0040_0000isize);
            if borderless != style {
                SetWindowLongPtrW(hwnd, -16, borderless);
                SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, 0x0027);
            }
        }
    }
}

/// Обрезает системный заголовок Edge (--app) по клиентской области Chrome_RenderWidgetHostHWND,
/// чтобы не оставалась Windows-шапка и иконка глобуса. Пересчитывается при изменении размера окна.
fn clip_edge_titlebar(hwnd: *mut std::ffi::c_void, last_rgn: &mut Option<(i32, i32, i32, i32)>) {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicIsize, Ordering};
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
        static CHILD: AtomicIsize = AtomicIsize::new(0);
        #[link(name = "user32", kind = "raw-dylib")]
        extern "system" {
            fn EnumChildWindows(parent: *mut core::ffi::c_void, cb: extern "system" fn(*mut core::ffi::c_void, isize) -> i32, lparam: isize) -> i32;
            fn GetClassNameW(hwnd: *mut core::ffi::c_void, buf: *mut u16, max: i32) -> i32;
            fn GetWindowRect(hwnd: *mut core::ffi::c_void, rect: *mut Rect) -> i32;
            fn SetWindowRgn(hwnd: *mut core::ffi::c_void, hrgn: *mut core::ffi::c_void, redraw: i32) -> i32;
        }

        #[link(name = "gdi32", kind = "raw-dylib")]
        extern "system" {
            fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> *mut core::ffi::c_void;
        }
        extern "system" fn find_child(ch: *mut core::ffi::c_void, _lparam: isize) -> i32 {
            let mut buf = [0u16; 128];
            let n = unsafe { GetClassNameW(ch, buf.as_mut_ptr(), buf.len() as i32) };
            if n > 0 {
                let cls = String::from_utf16_lossy(&buf[..n as usize]);
                if cls == "Chrome_RenderWidgetHostHWND" {
                    CHILD.store(ch as isize, Ordering::SeqCst);
                    return 0;
                }
            }
            1
        }
        CHILD.store(0, Ordering::SeqCst);
        unsafe { EnumChildWindows(hwnd, find_child, 0); }
        let ch_val = CHILD.load(Ordering::SeqCst);
        if ch_val == 0 { return; }
        let mut wr = Rect { left: 0, top: 0, right: 0, bottom: 0 };
        let mut cr = Rect { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            if GetWindowRect(hwnd, &mut wr) == 0 || GetWindowRect(ch_val as *mut core::ffi::c_void, &mut cr) == 0 { return; }
        }
        let x1 = cr.left - wr.left;
        let y1 = cr.top - wr.top;
        let x2 = cr.right - wr.left;
        let y2 = cr.bottom - wr.top;
        if x2 <= x1 || y2 <= y1 { return; }
        let key = (x1, y1, x2, y2);
        if *last_rgn == Some(key) { return; }
        unsafe {
            let rgn = CreateRectRgn(x1, y1, x2, y2);
            if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 1) != 0 {
                *last_rgn = Some(key);
            }
        }
    }
}
fn browser_args(url: &str, profile: &std::path::Path) -> Vec<String> {
    vec![
        format!("--app={url}"),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--disable-extensions".into(),
        "--disable-background-mode".into(),
        "--disable-component-update".into(),
        "--disable-background-networking".into(),
        "--disable-gpu".into(),
        "--disable-gpu-compositing".into(),
        "--disable-software-rasterizer".into(),
        "--disable-features=Translate,msEdgeSidebarV2,msEdgeSync,msEdgeIdentity,msEdgeProfile,msEdgeFirstRunExperience,msEdgeSignin".into(),
        "--window-size=1360,880".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::browser_args;
    #[test]
    fn browser_launch_disables_gpu_compositing() {
        let args = browser_args("http://127.0.0.1:1/", std::path::Path::new(r"D:\protofon\cache"));
        assert!(args.iter().any(|x| x == "--disable-gpu"));
        assert!(args.iter().any(|x| x == "--disable-gpu-compositing"));
    }
}
fn acquire_single_instance() -> bool {
    #[link(name = "kernel32", kind = "raw-dylib")]
    extern "system" { fn CreateMutexW(attrs: *mut core::ffi::c_void, initial: i32, name: *const u16) -> *mut core::ffi::c_void; }
    let name: Vec<u16> = "Local\\PROTOFON_SINGLE_INSTANCE".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null_mut(), 1, name.as_ptr());
        if h.is_null() { return true; }
        if std::io::Error::last_os_error().raw_os_error() == Some(183) { return false; }
        std::mem::forget(h);
    }
    true
}

/// Инициализирует очередь сообщений потока, чтобы Windows убрала курсор загрузки (IDC_APPSTARTING).
fn dismiss_startup_cursor() {
    #[cfg(windows)]
    {
        #[link(name = "user32", kind = "raw-dylib")]
        extern "system" {
            fn PeekMessageW(msg: *mut u8, hwnd: *mut core::ffi::c_void, min: u32, max: u32, remove: u32) -> i32;
        }
        let mut msg = [0u8; 48];
        unsafe { let _ = PeekMessageW(msg.as_mut_ptr(), std::ptr::null_mut(), 0, 0, 0); }
    }
}

fn show_blocking_error(msg: &str) {
    eprintln!("PROTOFON: {msg}");
    #[link(name = "user32", kind = "raw-dylib")]
    extern "system" { fn MessageBoxW(hwnd: *mut core::ffi::c_void, text: *const u16, caption: *const u16, ty: u32) -> i32; }
    let text: Vec<u16> = msg.encode_utf16().chain(Some(0)).collect();
    let cap: Vec<u16> = "PROTOFON — ошибка".encode_utf16().chain(Some(0)).collect();
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), cap.as_ptr(), 0x10); }
}
