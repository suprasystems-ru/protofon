//! Environment Sanitizer: до инициализации рантаймов перенаправляет TMP/TEMP и кэши в APP_ROOT.
use std::path::Path;

pub fn sanitize(root: &Path) {
    let tmp = root.join("tmp");
    let cache = root.join("cache");
    let temp = tmp.join("temp");
    let _ = std::fs::create_dir_all(&temp);
    let _ = std::fs::create_dir_all(&cache);
    set("TMP", &temp);
    set("TEMP", &temp);
    set("TMPDIR", &temp);
    set("XDG_CACHE_HOME", &cache);
    set("XDG_CONFIG_HOME", &root.join("cache").join("config"));
    set("XDG_DATA_HOME", &root.join("cache").join("data"));
    set("WEBVIEW2_USER_DATA_FOLDER", &cache.join("webview2"));
    set_str("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", &format!("--user-data-dir={}", cache.join("webview2").display()));
    set("LLAMA_CACHE", &cache.join("llama"));
    set("HF_HOME", &cache.join("hf"));
    set("ORT_CACHE_DIR", &cache.join("ort"));
    set("CUDA_CACHE_PATH", &cache.join("cuda"));

}

fn set(key: &str, val: &Path) {
    std::env::set_var(key, val);
}
fn set_str(key: &str, val: &str) {
    std::env::set_var(key, val);
}
