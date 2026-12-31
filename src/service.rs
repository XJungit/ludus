use crate::config;
use crate::logging;
use crate::model::{
    AppState, AutoBackup, BackupResult, CloudWorldInfo, Config, RestoreResult, RetentionPolicy,
    Snapshot, SnapshotMeta, SyncState, WorldInfo,
};
use crate::process;
use crate::scanner;
use crate::sync;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Default)]
pub struct AppService;

#[derive(Clone, Debug)]
pub struct WorldScan {
    pub world: WorldInfo,
    pub file_count: u64,
    pub size_mb: f64,
    pub modified: Option<SystemTime>,
    pub fingerprint: String,
    pub files: Vec<scanner::FileHash>,
}

type Progress<'a> = &'a dyn Fn(&str);

/// Wrap a long operation with structured logging and a per-operation ID. Progress lines
/// reach both the caller's UI callback and the local JSONL log.
fn run_logged<T>(
    kind: &str,
    progress: Option<Progress>,
    f: impl FnOnce(Option<Progress>) -> Result<T, String>,
) -> Result<T, String> {
    let op = logging::begin_operation(kind);
    let log_cb = |msg: &str| {
        logging::event("info", &format!("{kind}.progress"), Some(&op), msg, &[]);
        if let Some(cb) = progress {
            cb(msg);
        }
    };
    let result = f(Some(&log_cb));
    match &result {
        Ok(_) => logging::end_operation(true, &format!("{kind} 完成")),
        Err(err) => logging::end_operation(false, err),
    }
    result
}

impl AppService {
    pub fn get_config(&self) -> Config {
        config::load_config()
    }
    pub fn get_state(&self) -> AppState {
        config::load_state()
    }
    pub fn mask_token(&self, cfg: &Config) -> String {
        config::mask_token(cfg)
    }

    pub fn effective_roots(&self, cfg: &Config) -> Vec<PathBuf> {
        let roots: Vec<PathBuf> = cfg
            .roots
            .iter()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
            .map(PathBuf::from)
            .collect();
        if roots.is_empty() {
            scanner::default_roots()
        } else {
            roots
        }
    }

    pub fn save_settings(
        &self,
        repo: &str,
        branch: &str,
        roots: &[String],
        token: Option<&str>,
    ) -> Result<Config, String> {
        let mut cfg = config::load_config();
        cfg.repo = repo.trim().to_string();
        let b = branch.trim();
        cfg.branch = if b.is_empty() {
            "main".to_string()
        } else {
            b.to_string()
        };
        cfg.roots = roots
            .iter()
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .collect();
        config::save_config(&cfg)?;
        if let Some(t) = token {
            let t = t.trim();
            if !t.is_empty() {
                config::set_token(t, &mut cfg)?;
            }
        }
        Ok(config::load_config())
    }

    pub fn set_token(&self, token: &str) -> Result<Config, String> {
        let mut cfg = config::load_config();
        config::set_token(token, &mut cfg)?;
        Ok(config::load_config())
    }

    pub fn list_worlds(&self, cfg: &Config) -> Vec<WorldInfo> {
        scanner::discover_worlds(&self.effective_roots(cfg))
    }

    pub fn sync_state(&self, state: &AppState, key: &str) -> SyncState {
        match state.worlds.get(key) {
            Some(info) => SyncState {
                synced: true,
                commit: Some(info.last_commit.clone()),
                last_backup_at: Some(info.last_backup_at.clone()),
            },
            None => SyncState {
                synced: false,
                commit: None,
                last_backup_at: None,
            },
        }
    }

    pub fn game_running(&self) -> Vec<u32> {
        process::is_game_running()
    }

    pub fn set_auto_backup(&self, enabled: bool, interval_minutes: i64) -> Result<Config, String> {
        let current = config::load_config();
        self.set_auto_backup_options(
            enabled,
            interval_minutes,
            current.auto_backup.backup_on_exit,
        )
    }

    pub fn set_auto_backup_options(
        &self,
        enabled: bool,
        interval_minutes: i64,
        backup_on_exit: bool,
    ) -> Result<Config, String> {
        if !(1..=1440).contains(&interval_minutes) {
            return Err("自动备份间隔需在 1–1440 分钟之间".to_string());
        }
        let mut cfg = config::load_config();
        cfg.auto_backup = AutoBackup {
            enabled,
            interval_minutes,
            backup_on_exit,
        };
        config::save_config(&cfg)?;
        Ok(config::load_config())
    }

    pub fn set_retention(&self, policy: &RetentionPolicy) -> Result<Config, String> {
        let mut cfg = config::load_config();
        let mut policy = policy.clone();
        policy.normalize();
        cfg.retention = policy;
        config::save_config(&cfg)?;
        Ok(config::load_config())
    }

    pub fn set_close_to_tray(&self, enabled: bool) -> Result<Config, String> {
        let mut cfg = config::load_config();
        cfg.close_to_tray = enabled;
        config::save_config(&cfg)?;
        Ok(config::load_config())
    }

    pub fn auto_backup_candidates(&self, worlds: &[WorldInfo], state: &AppState) -> Vec<WorldInfo> {
        let mut result = Vec::new();
        let mut cache = config::load_cache();
        for w in worlds {
            let Some(info) = state.worlds.get(&w.key) else {
                continue;
            };
            let entry = cache.worlds.entry(w.key.clone()).or_default();
            let scan = scanner::scan_world_cached(&w.source, entry, false);
            if info.fingerprint.is_empty() || info.fingerprint != scan.fingerprint {
                result.push(w.clone());
            }
        }
        let _ = config::save_cache(&cache);
        result
    }

    /// Scan all discovered worlds on the calling (background) thread.
    pub fn scan_worlds(&self, cfg: &Config) -> Vec<WorldScan> {
        self.scan_worlds_with(cfg, false)
    }

    /// Scan worlds reusing the per-file hash cache. `force_deep` re-reads every file
    /// (used by explicit verification / `ludus-cli scan --deep`).
    pub fn scan_worlds_with(&self, cfg: &Config, force_deep: bool) -> Vec<WorldScan> {
        let worlds = self.list_worlds(cfg);
        let mut cache = config::load_cache();
        let mut result = Vec::with_capacity(worlds.len());
        for world in worlds {
            let entry = cache.worlds.entry(world.key.clone()).or_default();
            let scan = scanner::scan_world_cached(&world.source, entry, force_deep);
            result.push(WorldScan {
                world,
                file_count: scan.count,
                size_mb: scan.size_mb,
                modified: scan.modified,
                fingerprint: scan.fingerprint,
                files: scan.files,
            });
        }
        let _ = config::save_cache(&cache);
        result
    }

    /// Upgrade <=0.4.x metadata fingerprints to content fingerprints when the old
    /// metadata still matches, so existing users do not get a spurious backup.
    pub fn migrate_fingerprints(&self, state: &mut AppState, scans: &[WorldScan]) -> bool {
        let mut changed = false;
        for scan in scans {
            let Some(info) = state.worlds.get_mut(&scan.world.key) else {
                continue;
            };
            if info.fingerprint.starts_with("v3:") {
                continue;
            }
            if !info.fingerprint.is_empty()
                && info.fingerprint == scanner::legacy_metadata_fingerprint(&scan.world.source)
            {
                info.fingerprint = scan.fingerprint.clone();
                changed = true;
            }
        }
        changed
    }

    pub fn auto_backup_candidates_from_scans(
        &self,
        scans: &[WorldScan],
        state: &AppState,
    ) -> Vec<WorldInfo> {
        scans
            .iter()
            .filter(|scan| match state.worlds.get(&scan.world.key) {
                Some(info) => info.fingerprint.is_empty() || info.fingerprint != scan.fingerprint,
                None => false,
            })
            .map(|scan| scan.world.clone())
            .collect()
    }

    pub fn repo_size(&self) -> u64 {
        fn walk(dir: &Path) -> u64 {
            let Ok(rd) = fs::read_dir(dir) else { return 0 };
            let mut total = 0u64;
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() {
                    total += walk(&entry.path());
                } else if ft.is_file() {
                    total += entry.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
            total
        }
        walk(&config::repo_path())
    }

    pub fn ensure_configured(&self, cfg: &Config) -> Result<(), String> {
        if cfg.repo.trim().is_empty() {
            Err("请先配置 Git 仓库".to_string())
        } else {
            Ok(())
        }
    }

    pub fn backup(
        &self,
        cfg: &Config,
        worlds: &[WorldInfo],
        conflict_copy: bool,
        force: bool,
        progress: Option<sync::Progress>,
    ) -> Result<BackupResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("backup", progress, |p| {
            sync::backup(cfg, worlds, conflict_copy, force, p)
        })
    }

    pub fn history(
        &self,
        cfg: &Config,
        world: &WorldInfo,
        limit: usize,
    ) -> Result<Vec<Snapshot>, String> {
        self.ensure_configured(cfg)?;
        let mut rows = sync::history(cfg, world, limit)?;
        let state = config::load_state();
        for row in &mut rows {
            if let Some(meta) = state.snapshots.get(&row.sha) {
                row.note = meta.note.clone();
                row.protected = meta.protected;
            }
        }
        Ok(rows)
    }

    pub fn list_cloud_worlds(
        &self,
        cfg: &Config,
        progress: Option<sync::Progress>,
    ) -> Result<Vec<CloudWorldInfo>, String> {
        let cfg = cfg.clone();
        self.ensure_configured(&cfg)?;
        run_logged("list-cloud", progress, |p| {
            let entries = sync::list_cloud_entries(&cfg, p)?;
            let roots = self.effective_roots(&cfg);
            let local_keys: HashSet<String> = scanner::discover_worlds(&roots)
                .iter()
                .map(|w| w.key.clone())
                .collect();
            let mut result = Vec::new();
            for item in entries {
                let parent = scanner::restore_parent(&roots, &item.key, &item.instance);
                result.push(CloudWorldInfo {
                    key: item.key.clone(),
                    name: item.name,
                    instance: item.instance,
                    last_backup_at: item.last_backup_at,
                    last_commit: item.last_commit,
                    repo_path: item.repo_path,
                    local_exists: local_keys.contains(&item.key),
                    target_parent: parent.to_string_lossy().to_string(),
                });
            }
            Ok(result)
        })
    }

    pub fn restore_cloud_world(
        &self,
        cfg: &Config,
        cloud: &CloudWorldInfo,
        progress: Option<sync::Progress>,
    ) -> Result<RestoreResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("restore", progress, |p| {
            let roots = self.effective_roots(cfg);
            let parent = scanner::restore_parent(&roots, &cloud.key, &cloud.instance);
            fs::create_dir_all(&parent).map_err(|e| format!("创建恢复目录失败：{e}"))?;
            let root = scanner::root_for_key(&roots, &cloud.key);
            let world = WorldInfo {
                key: cloud.key.clone(),
                name: cloud.name.clone(),
                instance: cloud.instance.clone(),
                source: parent.join(&cloud.name),
                root,
            };
            sync::restore(cfg, &world, None, false, p)
        })
    }

    pub fn restore(
        &self,
        cfg: &Config,
        world: &WorldInfo,
        commit: Option<&str>,
        replace: bool,
        progress: Option<sync::Progress>,
    ) -> Result<RestoreResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("restore", progress, |p| {
            sync::restore(cfg, world, commit, replace, p)
        })
    }

    pub fn delete_cloud_world(
        &self,
        cfg: &Config,
        world: &WorldInfo,
        progress: Option<sync::Progress>,
    ) -> Result<sync::DeleteResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("delete-cloud", progress, |p| {
            sync::delete_cloud_world(cfg, world, p)
        })
    }

    pub fn test_connection(
        &self,
        cfg: &Config,
        progress: Option<sync::Progress>,
    ) -> Result<Option<String>, String> {
        self.ensure_configured(cfg)?;
        run_logged("test-connection", progress, |p| {
            sync::test_connection(cfg, p)
        })
    }

    pub fn prune_history(
        &self,
        cfg: &Config,
        keep: usize,
        progress: Option<sync::Progress>,
    ) -> Result<sync::PruneResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("prune", progress, |p| sync::prune_history(cfg, keep, p))
    }

    pub fn preview_prune(
        &self,
        cfg: &Config,
        policy: &RetentionPolicy,
        progress: Option<sync::Progress>,
    ) -> Result<sync::PruneResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("prune-preview", progress, |p| {
            sync::preview_prune(cfg, policy, p)
        })
    }

    pub fn prune_history_policy(
        &self,
        cfg: &Config,
        policy: &RetentionPolicy,
        progress: Option<sync::Progress>,
    ) -> Result<sync::PruneResult, String> {
        self.ensure_configured(cfg)?;
        run_logged("prune", progress, |p| {
            sync::prune_history_policy(cfg, policy, p)
        })
    }

    pub fn run_gc(&self, cfg: &Config, progress: Option<sync::Progress>) -> Result<(), String> {
        self.ensure_configured(cfg)?;
        run_logged("gc", progress, |p| {
            if let Some(cb) = p {
                cb("正在整理本地 Git 对象并回收空间...");
            }
            sync::run_gc(cfg)
        })
    }

    pub fn verify_backup(
        &self,
        cfg: &Config,
        world: Option<&WorldInfo>,
        commit: Option<&str>,
        progress: Option<sync::Progress>,
    ) -> Result<sync::VerifyReport, String> {
        self.ensure_configured(cfg)?;
        run_logged("verify", progress, |p| {
            sync::verify_backup(cfg, world, commit, p)
        })
    }

    pub fn set_snapshot_meta(&self, sha: &str, note: &str, protected: bool) -> Result<(), String> {
        let sha = sha.trim();
        if sha.is_empty() {
            return Err("快照标识为空".to_string());
        }
        let mut state = config::load_state();
        let note = note.trim().to_string();
        if note.is_empty() && !protected {
            state.snapshots.remove(sha);
        } else {
            let entry = state.snapshots.entry(sha.to_string()).or_default();
            entry.note = note;
            entry.protected = protected;
        }
        config::save_state(&state)
    }

    pub fn get_snapshot_meta(&self, sha: &str) -> SnapshotMeta {
        config::load_state()
            .snapshots
            .get(sha)
            .cloned()
            .unwrap_or_default()
    }

    pub fn cleanup_stale_staging(&self) -> usize {
        sync::cleanup_stale_staging(std::time::Duration::from_secs(24 * 3600))
    }
}

pub fn world_display_stats(world: &WorldInfo) -> (u64, f64) {
    scanner::world_stats(&world.source)
}

pub fn path_display(path: &Path) -> String {
    path.to_string_lossy().to_string()
}
