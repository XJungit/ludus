use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;

pub const EXCLUDE_FILES: &[&str] = &["session.lock", "thumbs.db", ".ds_store", "desktop.ini"];
pub const EXCLUDE_DIRS: &[&str] = &[".git", "__pycache__"];

#[derive(Clone, Debug)]
pub struct WorldInfo {
    pub key: String,
    pub name: String,
    pub instance: String,
    pub source: PathBuf,
    pub root: PathBuf,
}

impl WorldInfo {
    pub fn repo_path(&self) -> String {
        format!("worlds/{}", self.key.replace('\\', "/"))
    }
}

#[derive(Clone, Debug)]
pub struct CloudWorldInfo {
    pub key: String,
    pub name: String,
    pub instance: String,
    pub last_backup_at: String,
    pub last_commit: String,
    pub repo_path: String,
    pub local_exists: bool,
    pub target_parent: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub sha: String,
    pub date: String,
    pub message: String,
}

fn default_interval() -> i64 {
    15
}
fn default_branch() -> String {
    "main".to_string()
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoBackup {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_interval")]
    pub interval_minutes: i64,
}

impl Default for AutoBackup {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 15,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub repo: String,
    #[serde(default = "default_branch")]
    pub branch: String,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub token_enc: String,
    #[serde(default)]
    pub auto_backup: AutoBackup,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repo: String::new(),
            branch: default_branch(),
            roots: Vec::new(),
            device_id: String::new(),
            token_enc: String::new(),
            auto_backup: AutoBackup::default(),
            close_to_tray: true,
            extra: Map::new(),
        }
    }
}

impl Config {
    pub fn normalize(&mut self) {
        if self.branch.trim().is_empty() {
            self.branch = "main".to_string();
        }
        self.auto_backup.interval_minutes = self.auto_backup.interval_minutes.clamp(1, 1440);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorldState {
    #[serde(default)]
    pub last_commit: String,
    #[serde(default)]
    pub last_backup_at: String,
    #[serde(default)]
    pub file_count: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppState {
    #[serde(default)]
    pub last_remote_commit: Option<String>,
    #[serde(default)]
    pub last_backup_at: Option<String>,
    #[serde(default)]
    pub worlds: HashMap<String, WorldState>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub struct RestoreResult {
    pub action: String,
    pub path: String,
    pub backup: Option<String>,
    pub commit: String,
}

#[derive(Clone, Debug)]
pub struct BackupResult {
    pub changed: bool,
    pub conflict_copy: bool,
    pub commit: Option<String>,
    pub worlds: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct SyncState {
    pub synced: bool,
    pub commit: Option<String>,
    pub last_backup_at: Option<String>,
}
