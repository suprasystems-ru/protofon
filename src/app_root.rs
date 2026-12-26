//! Root Resolver: вычисляет APP_ROOT от пути исполняемого файла, проверяет права на запись.
//! Zero-Leak: всё состояние приложения живёт внутри APP_ROOT.
use std::path::PathBuf;
use std::fs;

#[derive(Debug, Clone)]
pub struct AppRoot {
    pub root: PathBuf,
}

impl AppRoot {
    pub fn from_exe() -> Result<AppRoot, String> {
        let exe = std::env::current_exe().map_err(|e| format!("Не удалось определить путь к исполняемому файлу: {e}"))?;
        let dir = exe.parent().ok_or_else(|| format!("У исполняемого файла нет родительского каталога: {}", exe.display()))?.to_path_buf();
        Self::validate(&dir)?;
        Ok(AppRoot { root: dir })
    }

    pub fn validate(dir: &std::path::Path) -> Result<(), String> {
        let probe = dir.join(".write_check");
        match fs::write(&probe, b"protofon") {
            Ok(_) => {
                let _ = fs::remove_file(&probe);
                Ok(())
            }
            Err(e) => Err(format!("Каталог APP_ROOT недоступен для записи: {}\n{}", dir.display(), e)),
        }
    }

    pub fn tmp(&self) -> PathBuf { self.root.join("tmp") }
    pub fn cache(&self) -> PathBuf { self.root.join("cache") }
    pub fn logs(&self) -> PathBuf { self.root.join("logs") }
    pub fn exports(&self) -> PathBuf { self.root.join("exports") }
    pub fn prompts(&self) -> PathBuf { self.root.join("prompts") }
    pub fn config_path(&self) -> PathBuf { self.root.join("config.toml") }
    pub fn glossary_path(&self) -> PathBuf { self.root.join("glossary.json") }
    pub fn glossary_txt_path(&self) -> PathBuf { self.root.join("glossary.txt") }
    pub fn speakers(&self) -> PathBuf { self.root.join("speakers") }

    /// Создаёт обязательную структуру каталогов внутри APP_ROOT.
    pub fn ensure_layout(&self) -> Result<(), String> {
        for d in [self.tmp(), self.cache(), self.logs(), self.exports(), self.prompts(), self.speakers()] {
            fs::create_dir_all(&d).map_err(|e| format!("Не удалось создать каталог {}: {e}", d.display()))?;
        }
        Ok(())
    }
}
