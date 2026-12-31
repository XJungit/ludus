use crate::cache::ScanCache;
use crate::dpapi;
use crate::model::{AppState, Config};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "Ludus";
pub const LEGACY_APP_NAME: &str = "MCCloudSave";

fn ensure_dir(path: &Path) -> PathBuf {
    let _ = fs::create_dir_all(path);
    path.to_path_buf()
}

pub fn get_home() -> PathBuf {
    if let Ok(v) = env::var("LUDUS_HOME") {
        if !v.trim().is_empty() {
            return ensure_dir(Path::new(v.trim()));
        }
    }
    if let Ok(v) = env::var("MC_CLOUD_SAVE_HOME") {
        if !v.trim().is_empty() {
            return ensure_dir(Path::new(v.trim()));
        }
    }
    // Portable mode: a `portable.flag` next to the exe keeps all data beside the exe.
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("portable.flag").is_file() {
                return ensure_dir(&dir.join("LudusData"));
            }
        }
    }
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut base = local.join(APP_NAME);
    let legacy = local.join(LEGACY_APP_NAME);
    if !base.exists() && legacy.exists() && fs::rename(&legacy, &base).is_err() {
        base = legacy;
    }
    ensure_dir(&base)
}

pub fn config_path() -> PathBuf {
    get_home().join("config.json")
}
pub fn state_path() -> PathBuf {
    get_home().join("state.json")
}
pub fn repo_path() -> PathBuf {
    get_home().join("repo")
}
pub fn cache_path() -> PathBuf {
    get_home().join("scan_cache.json")
}
pub fn logs_dir() -> PathBuf {
    get_home().join("logs")
}
pub fn staging_dir() -> PathBuf {
    get_home().join("staging")
}
pub fn updates_dir() -> PathBuf {
    get_home().join("updates")
}

pub fn load_cache() -> ScanCache {
    let mut cache: ScanCache = read_json(&cache_path()).unwrap_or_default();
    cache.ensure_version();
    cache
}

pub fn save_cache(cache: &ScanCache) -> Result<(), String> {
    save_json(&cache_path(), cache)
}

pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_json<T: serde::Serialize>(path: &Path, data: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(data).map_err(|e| format!("序列化失败：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写入失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("替换文件失败：{e}"))?;
    Ok(())
}

fn new_device_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha1::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    let digest = hasher.finalize();
    digest.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

pub fn load_config() -> Config {
    let mut cfg: Config = read_json(&config_path()).unwrap_or_default();
    if cfg.device_id.trim().is_empty() {
        cfg.device_id = new_device_id();
    }
    cfg.normalize();
    cfg
}

pub fn save_config(cfg: &Config) -> Result<(), String> {
    save_json(&config_path(), cfg)
}

pub fn load_state() -> AppState {
    read_json(&state_path()).unwrap_or_default()
}

pub fn save_state(state: &AppState) -> Result<(), String> {
    save_json(&state_path(), state)
}

fn env_token() -> String {
    if let Ok(t) = env::var("LUDUS_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    if let Ok(t) = env::var("MC_CLOUD_SAVE_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    String::new()
}

pub fn get_token(cfg: &Config) -> Result<String, String> {
    let env_t = env_token();
    if !env_t.is_empty() {
        return Ok(env_t);
    }
    if cfg.token_enc.trim().is_empty() {
        return Ok(String::new());
    }
    dpapi::decrypt_token(&cfg.token_enc)
}

pub fn set_token(token: &str, cfg: &mut Config) -> Result<(), String> {
    cfg.token_enc = dpapi::encrypt_token(token.trim())?;
    save_config(cfg)
}

pub fn mask_token(cfg: &Config) -> String {
    if !env_token().is_empty() {
        return "<from environment>".to_string();
    }
    if !cfg.token_enc.trim().is_empty() {
        "<configured>".to_string()
    } else {
        "<none>".to_string()
    }
}

pub fn json_i64(value: Option<&Value>, default: i64) -> i64 {
    value
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .unwrap_or(default)
}
