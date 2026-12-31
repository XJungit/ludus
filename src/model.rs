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
    /// Repository-relative path of the per-world snapshot manifest.
    pub fn manifest_path(&self) -> String {
        manifest_path_for_key(&self.key)
    }
}

/// `.ludus/manifests/<hash>.json`; uses a hash so unusual world names never touch the path.
pub fn manifest_path_for_key(key: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(10).map(|b| format!("{b:02x}")).collect();
    format!(".ludus/manifests/{hex}.json")
}

pub const MANIFEST_DIR: &str = ".ludus/manifests";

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
    /// Local-only annotation (not committed to Git).
    pub note: String,
    /// Locally pinned snapshots are never removed by retention cleanup.
    pub protected: bool,
}

impl Snapshot {
    pub fn new(sha: String, date: String, message: String) -> Self {
        Self {
            sha,
            date,
            message,
            note: String::new(),
            protected: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SnapshotMeta {
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub protected: bool,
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
    /// Take a backup shortly after a world's session lock is released (world closed).
    #[serde(default = "default_true")]
    pub backup_on_exit: bool,
}

impl Default for AutoBackup {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 15,
            backup_on_exit: true,
        }
    }
}

fn default_retention_keep() -> usize {
    20
}
fn default_retention_daily() -> usize {
    7
}
fn default_retention_weekly() -> usize {
    4
}
fn default_retention_monthly() -> usize {
    12
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RetentionMode {
    #[default]
    Fixed,
    Daily,
    Gfs,
    All,
}

impl RetentionMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Fixed => "保留最近 N 个",
            Self::Daily => "按天保留",
            Self::Gfs => "GFS（日/周/月）",
            Self::All => "保留全部（不清理）",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetentionPolicy {
    #[serde(default)]
    pub mode: RetentionMode,
    /// Newest N snapshots (fixed) or number of recent days kept in full (daily).
    #[serde(default = "default_retention_keep")]
    pub keep: usize,
    /// GFS daily window in days.
    #[serde(default = "default_retention_daily")]
    pub daily: usize,
    /// GFS weekly window in weeks.
    #[serde(default = "default_retention_weekly")]
    pub weekly: usize,
    /// GFS monthly window in months.
    #[serde(default = "default_retention_monthly")]
    pub monthly: usize,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            mode: RetentionMode::Fixed,
            keep: default_retention_keep(),
            daily: default_retention_daily(),
            weekly: default_retention_weekly(),
            monthly: default_retention_monthly(),
        }
    }
}

impl RetentionPolicy {
    pub fn normalize(&mut self) {
        self.keep = self.keep.clamp(1, 10_000);
        self.daily = self.daily.clamp(1, 3_650);
        self.weekly = self.weekly.clamp(0, 520);
        self.monthly = self.monthly.clamp(0, 1_200);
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
    #[serde(default)]
    pub retention: RetentionPolicy,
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
            retention: RetentionPolicy::default(),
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
        self.retention.normalize();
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
    /// Local snapshot annotations keyed by commit SHA.
    #[serde(default)]
    pub snapshots: HashMap<String, SnapshotMeta>,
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
