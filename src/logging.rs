//! Ротируемые логи сессий в <APP_ROOT>/logs.
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Logger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Logger {
    pub fn new(dir: &std::path::Path) -> Logger {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join("protofon.log");
        // Ротация при превышении 2 МБ.
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 2 * 1024 * 1024 {
                let bak = dir.join("protofon.log.1");
                let _ = std::fs::remove_file(&bak);
                let _ = std::fs::rename(&path, &bak);
            }
        }
        Logger { path, lock: Mutex::new(()) }
    }
    pub fn info(&self, msg: &str) {
        self.write("INFO", msg);
    }
    pub fn warn(&self, msg: &str) {
        self.write("WARN", msg);
    }
    fn write(&self, level: &str, msg: &str) {
        let _g = self.lock.lock();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "[{}] [{}] {}", crate::util::now_iso(), level, msg);
        }
    }
}