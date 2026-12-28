//! IPC: команды от WebView-интерфейса (JSON) и формирование ответов.
use serde_json::{json, Value};
use std::sync::Arc;
use crate::engine::{self, Phase, Session};
use crate::config::Config;
use crate::glossary::Glossary;
use crate::pii::PiiDictionary;
use crate::speakers::SpeakerBook;

pub struct Ctx {
    pub shutdown: std::sync::atomic::AtomicBool,
    pub window_hwnd: std::sync::atomic::AtomicIsize,
    pub session: std::sync::Mutex<Arc<Session>>,
    pub cfg: std::sync::Mutex<Config>,
    pub model_dir: std::sync::Mutex<std::path::PathBuf>,
    pub app_root: std::path::PathBuf,
    pub active_archive: std::sync::Mutex<String>,
    pub batch: std::sync::Mutex<crate::batch::BatchState>,
}

impl Ctx {
    pub fn session(&self) -> Arc<Session> { self.session.lock().unwrap().clone() }
}

pub fn handle(ctx: &Arc<Ctx>, cmd: &str, payload: &Value) -> Value {
    let args = payload.get("args").cloned().unwrap_or(Value::Null);
    match cmd {
        "ping" => ok("pong"),
        "window_closed" => { ctx.shutdown.store(true, std::sync::atomic::Ordering::SeqCst); ok("bye") },
        "win_minimize" => win_action(ctx, "minimize"),
        "win_maximize" => win_action(ctx, "maximize"),
        "win_close" => { win_action(ctx, "close"); ctx.shutdown.store(true, std::sync::atomic::Ordering::SeqCst); ok("bye") },
        "win_drag" => win_action(ctx, "drag"),
        "win_resize" => win_resize(ctx, &str_arg(&args, "edge")),
        "boot" => bootstrap(ctx),
        "state" => { let s = ctx.session(); let mut st = serde_json::to_value(s.state()).unwrap_or(serde_json::Value::Null); if let Ok(v) = serde_json::to_value(crate::postprocess::llm_server_status(&s)) { st["llm_server"] = v; } st },
        "dirs" => dirs(ctx),
        "devices" => devices(),
        "stt_load" => { let s = ctx.session(); if s.stt_loading.swap(true, std::sync::atomic::Ordering::SeqCst) { return err("STT уже загружается"); } s.stt_progress.store(10, std::sync::atomic::Ordering::SeqCst); if s.cfg.stt_engine != "cloud" { if let Err(e) = crate::stt::validate_local(&s.cfg, &s.model_dir) { s.stt_loading.store(false, std::sync::atomic::Ordering::SeqCst); s.stt_progress.store(0, std::sync::atomic::Ordering::SeqCst); return err(&e); } s.stt_progress.store(40, std::sync::atomic::Ordering::SeqCst); if let Err(e) = crate::stt::preload_with_progress(&s.cfg, &s.model_dir, &s.stt_progress) { s.stt_loading.store(false, std::sync::atomic::Ordering::SeqCst); s.stt_progress.store(0, std::sync::atomic::Ordering::SeqCst); return err(&format!("Не удалось загрузить STT: {e}")); } } s.stt_progress.store(97, std::sync::atomic::Ordering::SeqCst); *s.stt.lock().unwrap() = Some(crate::stt::create(&s.cfg, &s.model_dir)); s.stt_loaded.store(true, std::sync::atomic::Ordering::SeqCst); s.stt_loading.store(false, std::sync::atomic::Ordering::SeqCst); s.stt_progress.store(100, std::sync::atomic::Ordering::SeqCst); ok("STT загружена") }
        "stt_reset" => { let s = ctx.session(); engine::stop_recording(&s); *s.stt.lock().unwrap() = None; crate::stt::stop_server(); s.stt_loaded.store(false, std::sync::atomic::Ordering::SeqCst); s.stt_progress.store(0, std::sync::atomic::Ordering::SeqCst); ok("STT выгружена из памяти") },
"llm_load" => { let s = ctx.session(); match crate::postprocess::warm_llm(&s) { Ok(st) if st.state == "cloud" => ok("Облачная LLM не требует загрузки"), Ok(_) => ok("LLM загружена"), Err(e) => err(&e) } },
        "llm_reset" => { match crate::llm_server::stop() { Ok(_) => ok("LLM выгружена из памяти"), Err(e) => err(&e) } },
        "start" => { let s = ctx.session(); match engine::start_recording(&s) { Ok(()) => ok("Запись начата"), Err(e) => err(&e) } }
        "pause" => { engine::pause_recording(&ctx.session()); ok("Пауза") }
        "resume" => { let s = ctx.session(); match engine::start_recording(&s) { Ok(()) => ok("Запись продолжена"), Err(e) => err(&e) } }
        "stop" => stop_session(ctx, &args),
        "archives_list" => match engine::list_archives(&ctx.app_root) { Ok(items) => json!({"ok":true,"items":items.into_iter().map(|(name,modified)| json!({"name":name,"modified":modified})).collect::<Vec<_>>()}), Err(e) => err(&e) },
        "archive_read" => { let name=str_arg(&args,"name"); let s=ctx.session(); match engine::read_archive(&ctx.app_root, &name){ Ok(text) => { let formalized = engine::read_archive_processed(&ctx.app_root,&name,"refined").unwrap_or_else(|| normalize_archive_raw(&s, &text)); let llm = engine::read_archive_processed(&ctx.app_root,&name,"anonymized").unwrap_or_default(); json!({"ok":true,"name":name,"text":text,"refined":formalized,"llm":llm,"protocol":engine::read_archive_processed(&ctx.app_root,&name,"protocol").unwrap_or_default()}) }, Err(e)=>err(&e) } },
        "archive_rename" => { let name=str_arg(&args,"name"); let title=str_arg(&args,"title"); match engine::rename_archive(&ctx.app_root, &name, &title) { Ok(new_name) => { let mut active=ctx.active_archive.lock().unwrap(); if *active == name { *active = new_name.clone(); } drop(active); json!({"ok":true,"name":new_name,"message":"Транскрибация переименована"}) }, Err(e)=>err(&e) } },
        "archive_delete" => { let name=str_arg(&args,"name"); match engine::delete_archive(&ctx.app_root, &name) { Ok(()) => { let was_active = { let mut active=ctx.active_archive.lock().unwrap(); let hit = *active == name; if hit { active.clear(); } hit }; if was_active { ctx.session().set_working_text(None); } ok("Транскрибация удалена") }, Err(e)=>err(&e) } },
        "clear" => { let s=ctx.session(); engine::stop_recording(&s); engine::clear_session(&s); *ctx.active_archive.lock().unwrap()=String::new(); ok("Очищено") },
        "save_config" => save_config(ctx, &args),
        "glossary_list" => { let s = ctx.session(); let g = s.glossary_snapshot(); json!({ "ok": true, "terms": g.terms, "settings": g.settings }) },
        "glossary_add" => {
            let s = ctx.session();
            let canonical = { let a = str_arg(&args, "canonical"); if a.trim().is_empty() { str_arg(&args, "term") } else { a } };
            let aliases = aliases_arg(&args);
            let threshold = args.get("threshold").and_then(|x| x.as_f64()).map(|x| x as f32);
            let enabled = args.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
            let mut g = s.glossary_snapshot();
            if !g.add_term(&canonical, aliases, threshold, enabled) { return err("Пустой термин"); }
            persist_glossary(ctx, &s, g, "добавлено")
        },
        "glossary_update" => {
            let s = ctx.session();
            let key = { let a = str_arg(&args, "id"); if a.is_empty() { str_arg(&args, "canonical") } else { a } };
            let canonical = args.get("canonical").and_then(|x| x.as_str()).map(|x| x.to_string());
            let aliases = if args.get("aliases").is_some() { Some(aliases_arg(&args)) } else { None };
            let threshold = if args.get("threshold").is_some() {
                Some(args.get("threshold").and_then(|x| x.as_f64()).map(|x| x as f32))
            } else { None };
            let enabled = args.get("enabled").and_then(|x| x.as_bool());
            let mut g = s.glossary_snapshot();
            if !g.update_term(&key, canonical, aliases, threshold, enabled) { return err("Термин не найден"); }
            persist_glossary(ctx, &s, g, "обновлено")
        },
        "glossary_settings" => {
            let s = ctx.session();
            let mut g = s.glossary_snapshot();
            if let Some(v) = args.get("threshold").and_then(|x| x.as_f64()) { g.settings.threshold = (v as f32).clamp(0.0, 1.0); }
            if let Some(v) = args.get("normalize_numbers").and_then(|x| x.as_bool()) { g.settings.normalize_numbers = v; }
            if let Some(v) = args.get("ignore_spaces").and_then(|x| x.as_bool()) { g.settings.ignore_spaces = v; }
            if let Some(v) = args.get("highlight_replacements").and_then(|x| x.as_bool()) { g.settings.highlight_replacements = v; }
            if let Some(v) = args.get("use_espeak").and_then(|x| x.as_bool()) { g.settings.use_espeak = v; }
            if let Some(v) = args.get("espeak_path").and_then(|x| x.as_str()) { g.settings.espeak_path = v.to_string(); }
            persist_glossary(ctx, &s, g, "Настройки глоссария сохранены")
        },
        "glossary_remove" => {
            let s = ctx.session();
            let key = { let a = str_arg(&args, "id"); if a.is_empty() { str_arg(&args, "term") } else { a } };
            let mut g = s.glossary_snapshot();
            if !g.remove_term(&key) { return err("Термин не найден"); }
            persist_glossary(ctx, &s, g, "удалено")
        },
        "glossary_import" => {
            let p = str_arg(&args, "path");
            match Glossary::import_file(std::path::Path::new(&p)) {
                Ok(terms) => { let s = ctx.session(); let mut g = s.glossary_snapshot(); g.merge_terms(terms); persist_glossary(ctx, &s, g, "импортировано") },
                Err(e) => err(&e),
            }
        },
        "glossary_export" => {
            let p = { let x = str_arg(&args, "path"); if x.trim().is_empty() { ctx.app_root.join("glossary_export.json").display().to_string() } else { x } };
            let fmt = { let f = str_arg(&args, "format").to_lowercase(); if f.is_empty() { "json".into() } else { f } };
            let g = ctx.session().glossary_snapshot();
            let path = std::path::Path::new(&p);
            let res = match fmt.as_str() {
                "csv" => g.export_csv(path),
                "txt" => g.export_txt(path),
                _ => g.export_json(path),
            };
            match res { Ok(_) => json!({"ok": true, "message": "экспортировано", "path": p}), Err(e) => err(&e) }
        },
        "glossary_test" => {
            let text = str_arg(&args, "text");
            let s = ctx.session();
            let n = s.normalize_text(&text);
            json!({ "ok": true, "text": n.text, "replacements": n.replacements })
        },
        "glossary_reapply" => {
            let s = ctx.session();
            let mut count = 0usize;
            {
                let mut segs = s.segments.lock().unwrap();
                for seg in segs.iter_mut() {
                    let n = s.normalize_text(&seg.raw);
                    seg.refined = n.text;
                    seg.replacements = n.replacements;
                    count += 1;
                }
            }
            let active = ctx.active_archive.lock().unwrap().clone();
            let archive_updated = if !active.is_empty() {
                if let Ok(raw) = engine::read_archive(&ctx.app_root, &active) {
                    let n = s.normalize_text(&raw);
                    let _ = engine::save_archive_processed(&ctx.app_root, &active, "refined", &n.text);
                    true
                } else { false }
            } else { false };
            json!({ "ok": true, "segments": count, "archive_updated": archive_updated, "message": format!("Переприменено к {} репликам", count) })
        },
        "glossary_rollback" => {
            let s = ctx.session();
            let id = args.get("segment_id").and_then(|x| x.as_u64()).unwrap_or(0);
            let start = args.get("start").and_then(|x| x.as_u64()).unwrap_or(u64::MAX) as usize;
            let end = args.get("end").and_then(|x| x.as_u64()).unwrap_or(u64::MAX) as usize;
            let mut segs = s.segments.lock().unwrap();
            let Some(seg) = segs.iter_mut().find(|x| x.id == id) else { return err("Реплика не найдена"); };
            let before = seg.replacements.len();
            seg.replacements.retain(|r| !(r.start == start && r.end == end));
            if seg.replacements.len() == before { return err("Замена не найдена"); }
            seg.refined = crate::phonetic::render_with_replacements(&seg.raw, &seg.replacements);
            let seg = seg.clone();
            json!({ "ok": true, "segment": seg, "message": "Замена отменена" })
        },
        "speakers_list" => {
            let archive = str_arg(&args, "archive");
            let book = if archive.trim().is_empty() {
                ctx.session().speaker_book_snapshot()
            } else {
                let path = engine::archive_dir(&ctx.app_root).join(archive.trim());
                SpeakerBook::load_archive(&path).unwrap_or_else(SpeakerBook::with_default_slots)
            };
            json!({ "ok": true, "speakers": book.slots })
        },
        "speakers_rename" => {
            let s = ctx.session();
            let id = str_arg(&args, "id");
            let name = str_arg(&args, "name");
            let archive = str_arg(&args, "archive");
            if id.trim().is_empty() { return err("Не указан слот спикера"); }
            if archive.trim().is_empty() {
                let mut book = s.speaker_book_snapshot();
                let old = book.display(&id);
                book.rename(&id, &name);
                if let Err(e) = book.save_global(&ctx.app_root) { return err(&e); }
                s.set_speaker_book(book.clone());
                json!({ "ok": true, "speakers": book.slots, "old": old, "name": book.display(&id) })
            } else {
                let a = archive.trim();
                if let Err(e) = engine::read_archive(&ctx.app_root, a) { return err(&e); }
                let path = engine::archive_dir(&ctx.app_root).join(a);
                let mut book = SpeakerBook::load_archive(&path).unwrap_or_else(SpeakerBook::with_default_slots);
                let old = book.display(&id);
                book.rename(&id, &name);
                let new = book.display(&id);
                if let Err(e) = book.save_archive(&path) { return err(&e); }
                rewrite_archive_speaker(&ctx.app_root, a, &old, &new, &path);
                json!({ "ok": true, "speakers": book.slots, "old": old, "name": new })
            }
        },
        "speakers_add_slot" => {
            let archive = str_arg(&args, "archive");
            let s = ctx.session();
            if archive.trim().is_empty() {
                let mut book = s.speaker_book_snapshot();
                let id = book.add_slot();
                if let Err(e) = book.save_global(&ctx.app_root) { return err(&e); }
                s.set_speaker_book(book.clone());
                json!({ "ok": true, "id": id, "speakers": book.slots })
            } else {
                let a = archive.trim();
                if let Err(e) = engine::read_archive(&ctx.app_root, a) { return err(&e); }
                let path = engine::archive_dir(&ctx.app_root).join(a);
                let mut book = SpeakerBook::load_archive(&path).unwrap_or_else(SpeakerBook::with_default_slots);
                let id = book.add_slot();
                if let Err(e) = book.save_archive(&path) { return err(&e); }
                json!({ "ok": true, "id": id, "speakers": book.slots })
            }
        },
        "batch_list" => { let jobs = ctx.batch.lock().unwrap().snapshot(); json!({ "ok": true, "jobs": jobs }) },
        "batch_add" => {
            let p = str_arg(&args, "path");
            if p.trim().is_empty() { return err("Выберите аудио- или видеофайл"); }
            let mut st = ctx.batch.lock().unwrap();
            match st.add(std::path::Path::new(p.trim())) { Ok(id) => json!({"ok":true,"id":id,"message":"Файл добавлен в очередь"}), Err(e) => err(&e) }
        },
        "batch_start" => { crate::batch::start_all(ctx.clone()); ok("Очередь запущена") },
        "batch_cancel" => { let mut st = ctx.batch.lock().unwrap(); st.cancel = true; json!({"ok":true,"message":"Отмена запрошена"}) },
        "batch_clear" => { let mut st = ctx.batch.lock().unwrap(); st.jobs.retain(|j| matches!(j.status.as_str(), "queued" | "running")); ok("Готовые задачи очищены") },
        "prompts_list" => json!({ "ok": true, "prompts": crate::prompts::load_all(&ctx.app_root.join("prompts")) }),
        "prompt_save" => { let t: crate::prompts::PromptTemplate = serde_json::from_value(args.clone()).unwrap_or(crate::prompts::PromptTemplate { id: String::new(), name: String::new(), body: String::new(), builtin: false }); if t.id.is_empty() { return err("Пустой id шаблона"); } match crate::prompts::save(&ctx.app_root.join("prompts"), &t) { Ok(_) => ok("сохранено"), Err(e) => err(&e) } }
        "prompt_reset" => { let id = str_arg(&args, "id"); match crate::prompts::reset_default(&ctx.app_root.join("prompts"), &id) { Ok(_) => ok("Шаблон возвращён к умолчанию"), Err(e) => err(&e) } },
        "prompt_delete" => { let id = str_arg(&args, "id"); match crate::prompts::delete(&ctx.app_root.join("prompts"), &id) { Ok(_) => ok("удалено"), Err(e) => err(&e) } }
        "pii_dict_list" => pii_dict_list(ctx),
        "pii_dict_add" => pii_dict_add(ctx, &args),
        "pii_dict_update" => pii_dict_update(ctx, &args),
        "pii_dict_remove" => pii_dict_remove(ctx, &args),
        "postprocess" => postprocess(ctx, &args),
        "export" => export(ctx, &args),
"llm_warm" => { let s = ctx.session(); match crate::postprocess::warm_llm(&s).and_then(|st| serde_json::to_value(st).map_err(|e| e.to_string())) { Ok(v) => json!({ "ok": true, "server": v }), Err(e) => err(&e) } },
        "llm_cooldown" => { match crate::llm_server::stop() { Ok(_) => ok("Модель LLM выгружена из памяти"), Err(e) => err(&e) } },
        "llm_status" => { let s = ctx.session(); match serde_json::to_value(crate::postprocess::llm_server_status(&s)) { Ok(v) => json!({ "ok": true, "server": v }), Err(e) => err(&e.to_string()) } },
        "models_catalog" => json!({ "ok": true, "models": crate::models::catalog(), "local": crate::models::scan_models_dir(&ctx.model_dir.lock().unwrap()) }),
        "model_download" => model_download(ctx, &args),
        "set_model_dir" => set_model_dir(ctx, &args),
        "set_stt_model" => set_stt_model(ctx, &args),
        "set_llm_model" => set_llm_model(ctx, &args),
        "pick_folder" => pick_path(true),
        "pick_file" => pick_path(false),
        "pick_save_file" => pick_save_file(&args),
        _ => err(&format!("Неизвестная команда: {cmd}")),
    }
}

fn win_action(ctx: &Arc<Ctx>, action: &str) -> Value {
    #[cfg(windows)]
    {
        let h = ctx.window_hwnd.load(std::sync::atomic::Ordering::SeqCst);
        if h == 0 {
            return err("Окно не найдено");
        }
        let hwnd = h as *mut core::ffi::c_void;
        #[link(name = "user32", kind = "raw-dylib")]
        extern "system" {
            fn ShowWindow(hwnd: *mut core::ffi::c_void, cmd: i32) -> i32;
            fn IsZoomed(hwnd: *mut core::ffi::c_void) -> i32;
            fn PostMessageW(hwnd: *mut core::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
            fn GetCursorPos(pt: *mut WinPoint) -> i32;
            fn GetWindowRect(hwnd: *mut core::ffi::c_void, rect: *mut WinRect) -> i32;
            fn SetWindowPos(hwnd: *mut core::ffi::c_void, after: *mut core::ffi::c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
            fn GetAsyncKeyState(vkey: i32) -> i16;
        }
        unsafe {
            match action {
                "minimize" => { ShowWindow(hwnd, 6); }
                "maximize" => {
                    if IsZoomed(hwnd) != 0 { ShowWindow(hwnd, 9); } else { ShowWindow(hwnd, 3); }
                }
                "close" => { PostMessageW(hwnd, 0x0010, 0, 0); }
                "drag" => {
                    if IsZoomed(hwnd) != 0 {
                        return ok("zoomed");
                    }
                    if WIN_OP_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        return ok("busy");
                    }
                    let mut start_pt = WinPoint { x: 0, y: 0 };
                    let mut start_wr = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
                    if GetCursorPos(&mut start_pt) == 0 || GetWindowRect(hwnd, &mut start_wr) == 0 {
                        WIN_OP_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                        return err("Не удалось получить координаты окна");
                    }
                    let h_copy = h;
                    std::thread::spawn(move || {
                        let hwnd = h_copy as *mut core::ffi::c_void;
                        let mut last_x = start_pt.x;
                        let mut last_y = start_pt.y;
                        // SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
                        const FLAGS: u32 = 0x0001 | 0x0004 | 0x0010 | 0x4000;
                        loop {
                            if (GetAsyncKeyState(0x01) as u16) & 0x8000 == 0 {
                                break;
                            }
                            let mut cur = WinPoint { x: 0, y: 0 };
                            if GetCursorPos(&mut cur) != 0 && (cur.x != last_x || cur.y != last_y) {
                                last_x = cur.x;
                                last_y = cur.y;
                                let nx = start_wr.left + (cur.x - start_pt.x);
                                let ny = start_wr.top + (cur.y - start_pt.y);
                                SetWindowPos(hwnd, std::ptr::null_mut(), nx, ny, 0, 0, FLAGS);
                            }
                            std::thread::sleep(std::time::Duration::from_millis(4));
                        }
                        WIN_OP_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                    });
                }
                _ => return err("Неизвестное действие окна"),
            }
        }
    }
    ok("ok")
}

#[cfg(windows)]
static WIN_OP_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct WinPoint { x: i32, y: i32 }

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct WinRect { left: i32, top: i32, right: i32, bottom: i32 }

fn win_resize(ctx: &Arc<Ctx>, edge: &str) -> Value {
    #[cfg(windows)]
    {
        let h = ctx.window_hwnd.load(std::sync::atomic::Ordering::SeqCst);
        if h == 0 {
            return err("Окно не найдено");
        }
        let hwnd = h as *mut core::ffi::c_void;
        #[link(name = "user32", kind = "raw-dylib")]
        extern "system" {
            fn IsZoomed(hwnd: *mut core::ffi::c_void) -> i32;
            fn GetCursorPos(pt: *mut WinPoint) -> i32;
            fn GetWindowRect(hwnd: *mut core::ffi::c_void, rect: *mut WinRect) -> i32;
            fn SetWindowPos(hwnd: *mut core::ffi::c_void, after: *mut core::ffi::c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
            fn GetAsyncKeyState(vkey: i32) -> i16;
        }
        let edge = edge.to_string();
        if !matches!(edge.as_str(), "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw") {
            return err("Неизвестный край окна");
        }
        unsafe {
            if IsZoomed(hwnd) != 0 { return ok("zoomed"); }
            if WIN_OP_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return ok("busy");
            }
            let mut start_pt = WinPoint { x: 0, y: 0 };
            let mut start_wr = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
            if GetCursorPos(&mut start_pt) == 0 || GetWindowRect(hwnd, &mut start_wr) == 0 {
                WIN_OP_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                return err("Не удалось получить координаты окна");
            }
            let min_w = 820i32;
            let min_h = 560i32;
            let h_copy = h;
            std::thread::spawn(move || {
                let hwnd = h_copy as *mut core::ffi::c_void;
                let has_l = edge.contains('w');
                let has_r = edge.contains('e');
                let has_t = edge.contains('n');
                let has_b = edge.contains('s');
                let mut last_x = start_pt.x;
                let mut last_y = start_pt.y;
                // SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
                const FLAGS: u32 = 0x0004 | 0x0010 | 0x4000;
                loop {
                    if (GetAsyncKeyState(0x01) as u16) & 0x8000 == 0 {
                        break;
                    }
                    let mut cur = WinPoint { x: 0, y: 0 };
                    if GetCursorPos(&mut cur) != 0 && (cur.x != last_x || cur.y != last_y) {
                        last_x = cur.x;
                        last_y = cur.y;
                        let dx = cur.x - start_pt.x;
                        let dy = cur.y - start_pt.y;
                        let mut l = start_wr.left;
                        let mut t = start_wr.top;
                        let mut r = start_wr.right;
                        let mut b = start_wr.bottom;
                        if has_l { l = (start_wr.left + dx).min(start_wr.right - min_w); }
                        if has_r { r = (start_wr.right + dx).max(start_wr.left + min_w); }
                        if has_t { t = (start_wr.top + dy).min(start_wr.bottom - min_h); }
                        if has_b { b = (start_wr.bottom + dy).max(start_wr.top + min_h); }
                        let w = (r - l).max(min_w);
                        let h_px = (b - t).max(min_h);
                        SetWindowPos(hwnd, std::ptr::null_mut(), l, t, w, h_px, FLAGS);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
                WIN_OP_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
            });
        }
    }
    ok("ok")
}

fn ok(msg: &str) -> Value { json!({ "ok": true, "message": msg }) }
fn err(msg: &str) -> Value { json!({ "ok": false, "error": msg }) }
fn str_arg(v: &Value, key: &str) -> String { v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string() }

fn aliases_arg(args: &Value) -> Vec<String> {
    match args.get("aliases") {
        Some(Value::Array(items)) => items.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) => s.split([';', '|', ',']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    }
}

fn persist_glossary(ctx: &Arc<Ctx>, s: &Arc<Session>, g: Glossary, msg: &str) -> Value {
    if let Err(e) = g.save(&ctx.app_root) { return err(&e); }
    s.set_glossary(g);
    ok(msg)
}

fn pii_dict_list(ctx: &Arc<Ctx>) -> Value {
    match PiiDictionary::load(&ctx.app_root) {
        Ok(d) => json!({ "ok": true, "entries": d.entries }),
        Err(e) => err(&e),
    }
}

fn pii_dict_add(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let from = str_arg(args, "from");
    let to = str_arg(args, "to");
    let enabled = args.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.add(&from, &to, enabled) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись добавлена" }),
        Err(e) => err(&e),
    }
}

fn pii_dict_update(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "id");
    if id.trim().is_empty() { return err("Не указан id записи словаря ПДн"); }
    let from = args.get("from").and_then(|x| x.as_str());
    let to = args.get("to").and_then(|x| x.as_str());
    let enabled = args.get("enabled").and_then(|x| x.as_bool());
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.update(&id, from, to, enabled) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись сохранена" }),
        Err(e) => err(&e),
    }
}

fn pii_dict_remove(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "id");
    let mut d = match PiiDictionary::load(&ctx.app_root) { Ok(d) => d, Err(e) => return err(&e) };
    if let Err(e) = d.remove(&id) { return err(&e); }
    match d.save(&ctx.app_root) {
        Ok(()) => json!({ "ok": true, "entries": d.entries, "message": "Запись удалена" }),
        Err(e) => err(&e),
    }
}

fn rewrite_archive_speaker(root: &std::path::Path, name: &str, old: &str, new: &str, path: &std::path::Path) {
    if old.trim().is_empty() || old == new { return; }
    let from = format!("] {old}: ");
    let to = format!("] {new}: ");
    if let Ok(text) = std::fs::read_to_string(path) {
        let updated = text.replace(&from, &to);
        if updated != text { let _ = std::fs::write(path, updated); }
    }
    for kind in ["refined", "anonymized", "protocol"] {
        if let Some(text) = engine::read_archive_processed(root, name, kind) {
            let updated = text.replace(&from, &to);
            if updated != text { let _ = engine::save_archive_processed(root, name, kind, &updated); }
        }
    }
}

fn pick_path(folder: bool) -> Value {
    let dialog = rfd::FileDialog::new();
    let picked = if folder { dialog.pick_folder() } else { dialog.pick_file() };
    match picked {
        Some(path) => json!({ "ok": true, "path": path.display().to_string() }),
        None => json!({ "ok": true, "path": null }),
    }
}

fn pick_save_file(args: &Value) -> Value {
    let title = str_arg(args, "title");
    let default_name = str_arg(args, "default_name");
    let mut ext = str_arg(args, "extension").trim_start_matches('.').to_lowercase();
    if ext.is_empty() { ext = "md".into(); }
    let label = if ext == "txt" { "Текстовый файл (*.txt)" } else { "Markdown (*.md)" };
    let mut dialog = rfd::FileDialog::new();
    if !title.trim().is_empty() { dialog = dialog.set_title(&title); }
    if !default_name.trim().is_empty() { dialog = dialog.set_file_name(&default_name); }
    dialog = dialog.add_filter(label, &[ext.as_str()]);
    match dialog.save_file() {
        Some(path) => json!({ "ok": true, "path": path.display().to_string() }),
        None => json!({ "ok": true, "path": null }),
    }
}

fn bootstrap(ctx: &Arc<Ctx>) -> Value {
    let s = ctx.session();
    let (pii_dictionary, pii_dictionary_error) = match PiiDictionary::load(&ctx.app_root) {
        Ok(d) => (d.entries, String::new()),
        Err(e) => (Vec::new(), e),
    };
    json!({
        "ok": true,
        "app_root": ctx.app_root.display().to_string(),
        "state": s.state(),
        "config": ctx.cfg.lock().unwrap().clone(),
        "glossary": s.glossary_snapshot().terms,
        "glossary_settings": s.glossary_snapshot().settings,
        "prompts": crate::prompts::load_all(&ctx.app_root.join("prompts")),
        "pii_dictionary": pii_dictionary,
        "pii_dictionary_error": pii_dictionary_error,
        "models_dir": ctx.model_dir.lock().unwrap().display().to_string(),
    })
}

fn dirs(ctx: &Arc<Ctx>) -> Value {
    let cfg = ctx.cfg.lock().unwrap().clone();
    json!({ "ok": true, "exports_dir": cfg.exports_dir, "models_dir": cfg.models_dir, "app_root": ctx.app_root.display().to_string() })
}

fn devices() -> Value {
    let mic = unsafe { crate::audio::enumerate_devices(1) };
    let render = unsafe { crate::audio::enumerate_devices(0) };
    let mic: Vec<Value> = mic.into_iter().map(|d| json!({ "id": d.id, "name": d.name })).collect();
    let render: Vec<Value> = render.into_iter().map(|d| json!({ "id": d.id, "name": d.name })).collect();
    json!({ "ok": true, "mic": mic, "render": render })
}

fn save_config(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let mut cfg = ctx.cfg.lock().unwrap().clone();
    if let Some(v) = args.get("models_dir").and_then(|x| x.as_str()) { cfg.models_dir = v.to_string(); }
    if let Some(v) = args.get("exports_dir").and_then(|x| x.as_str()) { cfg.exports_dir = v.to_string(); }
    if let Some(v) = args.get("inference_mode").and_then(|x| x.as_str()) { cfg.inference_mode = v.to_string(); }
    if let Some(v) = args.get("stt_inference_mode").and_then(|x| x.as_str()) { cfg.stt_inference_mode = v.to_string(); }
    if let Some(v) = args.get("llm_inference_mode").and_then(|x| x.as_str()) { cfg.llm_inference_mode = v.to_string(); }
    if let Some(v) = args.get("audio_source").and_then(|x| x.as_str()) { cfg.audio_source = v.to_string(); }
    if let Some(v) = args.get("input_device").and_then(|x| x.as_str()) { cfg.input_device = v.to_string(); }
    if let Some(v) = args.get("stt_engine").and_then(|x| x.as_str()) { cfg.stt_engine = v.to_string(); }
    if let Some(v) = args.get("stt_model_path").and_then(|x| x.as_str()) { cfg.stt_model_path = v.to_string(); }
    if let Some(v) = args.get("whisper_model").and_then(|x| x.as_str()) { cfg.whisper_model = v.to_string(); }
    if let Some(v) = args.get("cloud_stt_url").and_then(|x| x.as_str()) { cfg.cloud_stt_url = v.to_string(); }
    if let Some(v) = args.get("cloud_stt_key").and_then(|x| x.as_str()) { cfg.cloud_stt_key = v.to_string(); }
    if let Some(v) = args.get("cloud_stt_model").and_then(|x| x.as_str()) { cfg.cloud_stt_model = v.to_string(); }
    if let Some(v) = args.get("llm_engine").and_then(|x| x.as_str()) { cfg.llm_engine = v.to_string(); }
    if let Some(v) = args.get("llm_model_path").and_then(|x| x.as_str()) { cfg.llm_model_path = v.to_string(); }
    if let Some(v) = args.get("llm_cloud_url").and_then(|x| x.as_str()) { cfg.llm_cloud_url = v.to_string(); }
    if let Some(v) = args.get("llm_cloud_key").and_then(|x| x.as_str()) { cfg.llm_cloud_key = v.to_string(); }
    if let Some(v) = args.get("llm_cloud_model").and_then(|x| x.as_str()) { cfg.llm_cloud_model = v.to_string(); }
    if let Some(v) = args.get("refine_model").and_then(|x| x.as_str()) { cfg.refine_model = v.to_string(); }
    if let Some(v) = args.get("protocol_model").and_then(|x| x.as_str()) { cfg.protocol_model = v.to_string(); }
    if let Some(v) = args.get("pii_model").and_then(|x| x.as_str()) { cfg.pii_model = v.to_string(); }
    if let Some(v) = args.get("llm_chunk_ratio").and_then(|x| x.as_f64()) { cfg.llm_chunk_ratio = (v as f32).clamp(0.05, 0.9); }
    if let Some(v) = args.get("llm_chunk_overlap_chars").and_then(|x| x.as_u64()) { cfg.llm_chunk_overlap_chars = v as usize; }
    if let Some(v) = args.get("llm_gpu_layers").and_then(|x| x.as_i64()) { cfg.llm_gpu_layers = v as i32; }
    if let Some(v) = args.get("chunk_ms").and_then(|x| x.as_u64()) { cfg.chunk_ms = v as u32; }
    if let Some(v) = args.get("overlap_ms").and_then(|x| x.as_u64()) { cfg.overlap_ms = v as u32; }
    if let Some(v) = args.get("vad_threshold").and_then(|x| x.as_f64()) { cfg.vad_threshold = v as f32; }
    if let Some(v) = args.get("tail_chars").and_then(|x| x.as_u64()) { cfg.tail_chars = v as usize; }
    if let Some(v) = args.get("ring_ms").and_then(|x| x.as_u64()) { cfg.ring_ms = v as u32; }
    if let Some(v) = args.get("hotwords_enabled").and_then(|x| x.as_bool()) { cfg.hotwords_enabled = v; }
    if let Some(v) = args.get("llm_server_port").and_then(|x| x.as_u64()) { cfg.llm_server_port = v as u16; }
    if let Some(v) = args.get("llm_idle_seconds").and_then(|x| x.as_u64()) { cfg.llm_idle_seconds = v as u32; }
    if let Some(v) = args.get("llm_ctx_size").and_then(|x| x.as_u64()) { cfg.llm_ctx_size = v as u32; }
    if let Some(v) = args.get("speaker_diarization").and_then(|x| x.as_bool()) { cfg.speaker_diarization = v; }
    if let Some(v) = args.get("speaker_embedding_model").and_then(|x| x.as_str()) { cfg.speaker_embedding_model = v.to_string(); }
    if let Some(v) = args.get("speaker_segmentation_model").and_then(|x| x.as_str()) { cfg.speaker_segmentation_model = v.to_string(); }
    if let Some(v) = args.get("speaker_cluster_threshold").and_then(|x| x.as_f64()) { cfg.speaker_cluster_threshold = v as f32; }
    if let Some(v) = args.get("speaker_max_speakers").and_then(|x| x.as_u64()) { cfg.speaker_max_speakers = v as usize; }
    if let Some(v) = args.get("speaker_window_shift_ratio").and_then(|x| x.as_f64()) { cfg.speaker_window_shift_ratio = v as f32; }
    match cfg.save(&ctx.app_root.join("config.toml")) {
        Ok(_) => { *ctx.cfg.lock().unwrap() = cfg.clone(); let s = ctx.session(); *ctx.session.lock().unwrap() = rebuild_session(ctx, &cfg, &s); ok("Настройки сохранены") }
        Err(e) => err(&e),
    }
}

fn rebuild_session(ctx: &Arc<Ctx>, cfg: &Config, old: &Arc<Session>) -> Arc<Session> {
    let model_dir = ctx.model_dir.lock().unwrap().clone();
    let s = Session::new(cfg.clone(), old.glossary_snapshot(), ctx.app_root.clone(), model_dir);
    s.set_speaker_book(old.speaker_book_snapshot());
    s.copy_working_text_from(old);
    let copied = old.segments.lock().unwrap().clone();
    let max_id = copied.iter().map(|x| x.id).max().unwrap_or(0);
    *s.segments.lock().unwrap() = copied;
    s.next_id.store(max_id + 1, std::sync::atomic::Ordering::Relaxed);
    let same_stt = old.cfg.stt_engine == cfg.stt_engine && old.cfg.stt_model_path == cfg.stt_model_path && old.cfg.models_dir == cfg.models_dir && old.cfg.stt_mode() == cfg.stt_mode();
    if same_stt && old.stt_loaded.load(std::sync::atomic::Ordering::SeqCst) {
        s.stt_loaded.store(true, std::sync::atomic::Ordering::SeqCst);
        s.stt_progress.store(old.stt_progress.load(std::sync::atomic::Ordering::SeqCst), std::sync::atomic::Ordering::SeqCst);
    }
    s
}


fn normalize_archive_raw(session: &Arc<crate::engine::Session>, raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        if !out.is_empty() { out.push('\n'); }
        if let Some(close) = line.find("] ") {
            let head = &line[..close + 2];
            let rest = &line[close + 2..];
            if let Some(colon) = rest.find(": ") {
                let sp = &rest[..colon + 2];
                let text = &rest[colon + 2..];
                let n = session.normalize_text(text);
                out.push_str(head); out.push_str(sp); out.push_str(&n.text);
                continue;
            }
        }
        let n = session.normalize_text(line);
        out.push_str(&n.text);
    }
    out
}
fn stop_session(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let s = ctx.session();
    engine::stop_recording(&s);
    s.set_working_text(None);
    let rec = s.record_path.lock().map(|x| x.clone()).unwrap_or_default();
    let base = s.recording_base_segments.load(std::sync::atomic::Ordering::SeqCst);
    let offset = s.timeline_offset_ms.load(std::sync::atomic::Ordering::SeqCst);
    if s.cfg.speaker_diarization && !rec.is_empty() && !s.segments.lock().unwrap().is_empty() {
        match crate::diarize::refine_session_range(&s, std::path::Path::new(&rec), base, offset) {
            Ok(n) => eprintln!("[speaker] live diarization refined {n} segments"),
            Err(e) => eprintln!("[speaker] live diarization failed: {e}"),
        }
    }
    if !rec.is_empty() { let _ = std::fs::remove_file(&rec); }
    if let Ok(mut x) = s.record_path.lock() { x.clear(); }
    let segs = s.segments.lock().unwrap().clone();
    let text = crate::postprocess::format_raw_segments(&segs);
    if text.trim().is_empty() {
        *ctx.active_archive.lock().unwrap() = String::new();
        return json!({"ok":true,"message":"Запись остановлена. Речь не распознана — сохранённая транскрибация не создана","name":""});
    }
    let active = ctx.active_archive.lock().unwrap().clone();
    if base > 0 && !active.is_empty() {
        let new_segs = if base <= segs.len() { &segs[base..] } else { &[] };
        let new_text = crate::postprocess::format_raw_segments(new_segs);
        let path = match engine::overwrite_archive(&ctx.app_root, &active, &text) {
            Ok(p) => p,
            Err(e) => return err(&format!("Запись остановлена, но архив не обновлён: {e}")),
        };
        let _ = s.speaker_book_snapshot().save_archive(&path);
        let _ = engine::append_archive_processed(&ctx.app_root, &active, "refined", &new_text);
        let _ = engine::append_archive_processed(&ctx.app_root, &active, "anonymized", &new_text);
        let refined = engine::read_archive_processed(&ctx.app_root, &active, "refined").unwrap_or_default();
        let anonymized = engine::read_archive_processed(&ctx.app_root, &active, "anonymized").unwrap_or_default();
        let protocol = engine::read_archive_processed(&ctx.app_root, &active, "protocol").unwrap_or_default();
        return json!({"ok":true,"message":"Дозапись добавлена в конец транскрибации","name":active,"appended":true,"refined":refined,"anonymized":anonymized,"protocol":protocol});
    }
    let mut title = str_arg(args, "name");
    if title.trim().is_empty() { title = str_arg(args, "title"); }
    match engine::save_archive_with_title(&ctx.app_root, &title, &text) {
        Ok(path) => {
            let n = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            let _ = s.speaker_book_snapshot().save_archive(&path);
            *ctx.active_archive.lock().unwrap() = n.clone();
            json!({"ok":true,"message":"Ваша транскрибация сохранена в разделе «Сохранённые транскрибации»","name":n})
        }
        Err(e) => err(&format!("Запись остановлена, но архив не сохранён: {e}")),
    }
}
fn postprocess(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let id = str_arg(args, "prompt_id");
    let stage = crate::postprocess::stage_for_prompt(&id);
    let selection = args.get("selection").and_then(|x| x.as_str()).map(|s| s.to_string());
    let archive = str_arg(args, "archive");
    let s = ctx.session();
    let active = ctx.active_archive.lock().unwrap().clone();
    let target = if !archive.trim().is_empty() { archive.trim().to_string() } else { active.clone() };
    let active_raw = crate::postprocess::full_transcript(&s, "raw");
    let (raw, refined, anonymized, working, target_archive) = if !archive.trim().is_empty() {
        let a = archive.trim();
        let raw = match crate::engine::read_archive(&ctx.app_root, a) { Ok(t) => t, Err(e) => return err(&e) };
        let refined = crate::engine::read_archive_processed(&ctx.app_root, a, "refined");
        let anonymized = crate::engine::read_archive_processed(&ctx.app_root, a, "anonymized");
        (raw, refined, anonymized, None, a.to_string())
    } else if !target.is_empty() {
        let raw = match crate::engine::read_archive(&ctx.app_root, &target) { Ok(t) => t, Err(e) => return err(&e) };
        let refined = crate::engine::read_archive_processed(&ctx.app_root, &target, "refined");
        let anonymized = crate::engine::read_archive_processed(&ctx.app_root, &target, "anonymized");
        (raw, refined, anonymized, None, target)
    } else {
        (active_raw, None, None, s.working_text_snapshot(), String::new())
    };
    let input = crate::postprocess::choose_stage_input(stage, selection.as_deref(), &raw, refined.as_deref(), anonymized.as_deref(), working.as_deref());
    if input.trim().is_empty() { return err("Нет текста для обработки"); }
    match crate::postprocess::run_stage(&s, &id, &input) {
        Ok(out) => {
            let kind = match stage { crate::llm::Stage::Protocol => "protocol", crate::llm::Stage::Pii => "anonymized", crate::llm::Stage::Refine => "refined" };
            if !target_archive.is_empty() {
                if let Err(e) = crate::engine::save_archive_processed(&ctx.app_root, &target_archive, kind, &out.text) {
                    return err(&format!("Не удалось сохранить результат: {e}"));
                }
                if stage == crate::llm::Stage::Refine {
                    let _ = crate::engine::remove_archive_processed(&ctx.app_root, &target_archive, "anonymized");
                }
            }
            let is_active_target = target_archive.is_empty() || target_archive == active;
            if stage != crate::llm::Stage::Protocol && is_active_target {
                s.set_working_text(Some(out.text.clone()));
            }
            json!({ "ok": true, "text": out.text, "prompt_id": out.prompt_id, "kind": kind, "warnings": out.warnings })
        },
        Err(e) => err(&e),
    }
}


fn export(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let view = args.get("view").and_then(|x| x.as_str()).unwrap_or("raw").to_string();
    let mut format = args.get("format").and_then(|x| x.as_str()).unwrap_or("md").to_string().to_lowercase();
    let kind = args.get("kind").and_then(|x| x.as_str()).unwrap_or("transcript").to_string();
    let title = args.get("title").and_then(|x| x.as_str()).unwrap_or("Протокол встречи").to_string();
    let mut body = args.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let path_arg = args.get("path").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let archive_arg = args.get("archive").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let s = ctx.session();
    let cfg = ctx.cfg.lock().unwrap().clone();
    if !path_arg.is_empty() {
        if let Some(ext) = std::path::Path::new(&path_arg).extension().and_then(|e| e.to_str()) {
            let ext = ext.to_lowercase();
            if ext == "srt" { format = "srt".into(); }
        }
    }
    if kind == "transcript" {
        body = if format == "srt" { crate::postprocess::to_srt(&s, &view, true) } else { crate::postprocess::full_transcript(&s, &view) };
    }
    if body.trim().is_empty() {
        let target = if !archive_arg.trim().is_empty() { archive_arg.trim().to_string() } else { ctx.active_archive.lock().unwrap().clone() };
        if !target.is_empty() {
            body = if view == "raw" { crate::engine::read_archive(&ctx.app_root, &target).unwrap_or_default() } else { crate::engine::read_archive_processed(&ctx.app_root, &target, &view).unwrap_or_default() };
        }
    }
    if body.trim().is_empty() { return err("Нет данных для экспорта"); }
    let ts = crate::util::now_iso().replace(|c| c == ':' || c == 'T', "-");
    let path = if !path_arg.is_empty() {
        let mut p = std::path::PathBuf::from(&path_arg);
        match p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()) {
            Some(ext) if ext == "txt" => format = "txt".into(),
            Some(ext) if ext == "md" => format = "md".into(),
            Some(ext) if ext == "srt" => format = "srt".into(),
            None => { p.set_extension(&format); },
            _ => { p.set_extension(&format); },
        }
        p
    } else {
        let file = format!("{}_{}.{}", crate::export::safe_filename(&title), crate::export::safe_filename(&ts), format);
        cfg.exports_dir_path().join(file)
    };
    let meta = format!("Дата: {} • Режим: {} • STT: {}", crate::util::now_iso(), view, cfg.stt_engine);
    match crate::export::export(&path, &title, &body, &meta, &format) {
        Ok(_) => json!({ "ok": true, "path": path.display().to_string() }),
        Err(e) => err(&e),
    }
}

fn model_download(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let url = str_arg(args, "url");
    let name = str_arg(args, "name");
    let subdir = str_arg(args, "target_subdir");
    if url.trim().is_empty() || name.trim().is_empty() { return err("Не указан URL или имя файла модели"); }
    let dir = ctx.model_dir.lock().unwrap().clone();
    let dest_dir = if subdir.is_empty() { dir.clone() } else { dir.join(&subdir) };
    let dest = dest_dir.join(&name);
    let mut cb = |_p: crate::models::DownloadProgress| {};
    let result = if name == "gigaam-v4.bin" || name == "gigaam-v4" || subdir == "gigaam-v4" {
        let base = "https://huggingface.co/Altushkins/GigaAM-v4-onnx/resolve/main/gigaam-v4-rnnt/";
        let files = [(format!("{base}encoder.int8.onnx"), "encoder.int8.onnx"), (format!("{base}decoder.onnx"), "decoder.onnx"), (format!("{base}joiner.onnx"), "joiner.onnx"), (format!("{base}tokens.txt"), "tokens.txt"), (format!("{base}bpe.vocab"), "bpe.vocab")];
        let refs: Vec<(&str, &str)> = files.iter().map(|(u,n)| (u.as_str(), *n)).collect();
        crate::models::download_files(&refs, &dest_dir, &mut cb).map(|_| dest_dir)
    } else if subdir == "whisper-small" || subdir == "whisper-medium" {
        let (repo, prefix) = if subdir == "whisper-small" { ("sherpa-onnx-whisper-small", "small") } else { ("sherpa-onnx-whisper-medium", "medium") };
        let base = format!("https://huggingface.co/csukuangfj/{repo}/resolve/main/");
        let names = [format!("{prefix}-encoder.int8.onnx"), format!("{prefix}-decoder.int8.onnx"), format!("{prefix}-tokens.txt")];
        let files: Vec<(String, String)> = names.iter().map(|n| (format!("{base}{n}"), n.clone())).collect();
        let refs: Vec<(&str, &str)> = files.iter().map(|(u,n)| (u.as_str(), n.as_str())).collect();
        crate::models::download_files(&refs, &dest_dir, &mut cb).map(|_| dest_dir)
    } else if subdir == "parakeet" {
        let base = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/";
        let names = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt", "bpe.vocab"];
        let files: Vec<(String, String)> = names.iter().map(|n| (format!("{base}{n}"), n.to_string())).collect();
        let refs: Vec<(&str, &str)> = files.iter().map(|(u,n)| (u.as_str(), n.as_str())).collect();
        crate::models::download_files(&refs, &dest_dir, &mut cb).map(|_| dest_dir)
    } else if subdir == "vosk" {
        let base = "https://huggingface.co/alphacep/vosk-model-small-ru/resolve/main/";
        let files = [(format!("{base}am/encoder.int8.onnx"), "encoder.int8.onnx"), (format!("{base}am/decoder.int8.onnx"), "decoder.int8.onnx"), (format!("{base}am/joiner.int8.onnx"), "joiner.int8.onnx"), (format!("{base}lang/tokens.txt"), "tokens.txt")];
        let refs: Vec<(&str, &str)> = files.iter().map(|(u,n)| (u.as_str(), *n)).collect();
        crate::models::download_files(&refs, &dest_dir, &mut cb).map(|_| dest_dir)
    } else { crate::models::download_file(&url, &dest, &mut cb).map(|_| dest) };
    match result { Ok(path) => json!({ "ok": true, "path": path.display().to_string() }), Err(e) => err(&e) }
}
fn set_model_dir(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let p = str_arg(args, "path");
    let path = std::path::PathBuf::from(&p);
    if !path.is_dir() { return err("Папка не найдена"); }
    if std::fs::write(path.join(".write_check"), b"x").is_err() { return err("Нет прав на запись в папку моделей"); }
    let _ = std::fs::remove_file(path.join(".write_check"));
    *ctx.model_dir.lock().unwrap() = path.clone();
    let mut cfg = ctx.cfg.lock().unwrap().clone(); cfg.models_dir = p; let _ = cfg.save(&ctx.app_root.join("config.toml")); *ctx.cfg.lock().unwrap() = cfg.clone();
    let old = ctx.session(); *ctx.session.lock().unwrap() = rebuild_session(ctx, &cfg, &old);
    ok("Папка моделей изменена")
}

fn set_stt_model(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let path = str_arg(args, "path");
    let engine = str_arg(args, "engine");
    let mut cfg = ctx.cfg.lock().unwrap().clone();
    if !engine.is_empty() { cfg.stt_engine = engine; }
    cfg.stt_model_path = path.clone();
    if let Err(e) = cfg.save(&ctx.app_root.join("config.toml")) { return err(&format!("Не удалось сохранить настройки: {e}")); }
    *ctx.cfg.lock().unwrap() = cfg.clone();
    let old = ctx.session(); *ctx.session.lock().unwrap() = rebuild_session(ctx, &cfg, &old);
    ok(&format!("Модель STT подключена: {path}"))
}

fn set_llm_model(ctx: &Arc<Ctx>, args: &Value) -> Value {
    let path = str_arg(args, "path");
    let mut cfg = ctx.cfg.lock().unwrap().clone();
    cfg.llm_model_path = path.clone();
    if let Err(e) = cfg.save(&ctx.app_root.join("config.toml")) { return err(&format!("Не удалось сохранить настройки: {e}")); }
    *ctx.cfg.lock().unwrap() = cfg.clone();
    let old = ctx.session(); *ctx.session.lock().unwrap() = rebuild_session(ctx, &cfg, &old);
    ok(&format!("Модель LLM подключена: {path}"))
}
