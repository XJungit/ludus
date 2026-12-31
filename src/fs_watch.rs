//! Lightweight recursive file watcher. Errors fall back to timed stat scans.

use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct ChangeWatcher {
    dirty: Arc<AtomicBool>,
    _watcher: RecommendedWatcher,
}

impl ChangeWatcher {
    /// Returns None when no root could be watched; callers then always scan.
    pub fn new(roots: &[PathBuf]) -> Option<Self> {
        let dirty = Arc::new(AtomicBool::new(true));
        let flag = dirty.clone();
        let mut watcher = RecommendedWatcher::new(
            move |result: notify::Result<notify::Event>| {
                if result.is_ok() {
                    flag.store(true, Ordering::Relaxed);
                }
            },
            Config::default(),
        )
        .ok()?;
        let mut any = false;
        for root in roots {
            if root.is_dir() && watcher.watch(root, RecursiveMode::Recursive).is_ok() {
                any = true;
            }
        }
        if !any {
            return None;
        }
        Some(Self {
            dirty,
            _watcher: watcher,
        })
    }

    /// True when any file-system event happened since the previous call.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::Relaxed)
    }
}
