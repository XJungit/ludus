use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Bump when the fingerprint algorithm or the cache semantics change.
pub const SCAN_CACHE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CachedFile {
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ns: i128,
    /// Lowercase SHA-256 of the file bytes; empty means the last read failed.
    #[serde(default)]
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CachedWorld {
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub files: BTreeMap<String, CachedFile>,
    /// Unix seconds of the last full re-read of every file in this world.
    #[serde(default)]
    pub last_deep_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ScanCache {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub worlds: HashMap<String, CachedWorld>,
}

impl ScanCache {
    pub fn ensure_version(&mut self) {
        if self.version != SCAN_CACHE_VERSION {
            self.worlds.clear();
            self.version = SCAN_CACHE_VERSION;
        }
    }
}
