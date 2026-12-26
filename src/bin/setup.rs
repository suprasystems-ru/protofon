//! setup.exe — установщик PROTOFON: копирует файлы приложения в выбранный каталог.
//! Использование: setup.exe [каталог установки] [--silent]
use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args.iter().any(|a| a == "--silent");
    let target: PathBuf = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from).unwrap_or_else(|| {
        if silent { PathBuf::from(r"D:\PROTOFON") } else { ask_path() }
    });
    println!("PROTOFON 1.0.0 — установка в {}", target.display());
    if let Err(e) = install(&target) {
        eprintln!("ОШИБКА УСТАНОВКИ: {e}");
        std::process::exit(1);
    }
    println!("Готово. Запустите {}\\protofon.exe", target.display());
    if !silent {
        print!("Нажмите Enter для выхода…");
        let _ = std::io::stdout().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
}

fn ask_path() -> PathBuf {
    let default = if Path::new(r"D:\").exists() { r"D:\PROTOFON" } else { r".\PROTOFON" };
    print!("Каталог установки [{}]: ", default);
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
    let t = s.trim();
    if t.is_empty() { PathBuf::from(default) } else { PathBuf::from(t) }
}

fn install(target: &Path) -> Result<(), String> {
    let src = std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("нет каталога")?.to_path_buf();
    let payload = if src.join("payload").is_dir() { src.join("payload") } else { src.clone() };
    std::fs::create_dir_all(target).map_err(|e| format!("не удалось создать {}: {e}", target.display()))?;
    let mut copied = 0usize;
    copy_tree(&payload, target, &mut copied)?;
    for d in ["cache", "tmp", "logs", "exports", "models", "speakers"] {
        std::fs::create_dir_all(target.join(d)).map_err(|e| e.to_string())?;
    }
    let prompts = target.join("prompts");
    std::fs::create_dir_all(&prompts).map_err(|e| e.to_string())?;
    if !prompts.join("refine.md").exists() { let _ = std::fs::write(prompts.join("refine.md"), crate::DEFAULT_REFINE); }
    if !prompts.join("protocol.md").exists() { let _ = std::fs::write(prompts.join("protocol.md"), crate::DEFAULT_PROTOCOL); }
    if !target.join("glossary.txt").exists() { let _ = std::fs::write(target.join("glossary.txt"), ""); }
    if !target.join("glossary.json").exists() { let _ = std::fs::write(target.join("glossary.json"), "{\n  \"version\": 2\n}\n"); }
    if !target.join("speakers.json").exists() { let _ = std::fs::write(target.join("speakers.json"), "{\n  \"slots\": []\n}\n"); }
    println!("Скопировано файлов: {copied}");
    Ok(())
}

const DEFAULT_REFINE: &str = "Ты — редактор расшифровок встреч на русском языке.\nИсправь пунктуацию, заглавные буквы, разбей на абзацы и убери слова-паразиты, не меняя смысл.\nВерни только отредактированный текст без пояснений.\n\nДата: {{date}}\n{{glossary}}\n\nРасшифровка:\n{{transcript}}";
const DEFAULT_PROTOCOL: &str = "Ты — секретарь встречи. Составь протокол встречи на русском языке по расшифровке.\nСтруктура:\n# Протокол встречи\n## Краткое резюме\n## Участники (если упоминаются)\n## Обсуждённые вопросы и решения\n## Задачи и ответственные\n## Договорённости и сроки\n\nПиши только факты из расшифровки, не придумывай.\nДата: {{date}}\n{{glossary}}\n\nРасшифровка:\n{{transcript}}";

fn copy_tree(from: &Path, to: &Path, copied: &mut usize) -> Result<(), String> {
    let rd = std::fs::read_dir(from).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name == "setup.exe" || name == "payload" { continue; }
        let dst = to.join(&name);
        if p.is_dir() {
            std::fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
            copy_tree(&p, &dst, copied)?;
        } else {
            std::fs::copy(&p, &dst).map_err(|e| format!("не удалось скопировать {}: {e}", p.display()))?;
            *copied += 1;
        }
    }
    Ok(())
}
