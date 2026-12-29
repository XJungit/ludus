use crate::config;
use crate::model::{AppState, AutoBackup, BackupResult, CloudWorldInfo, Config, RestoreResult, Snapshot, SyncState, WorldInfo};
use crate::process;
use crate::scanner;
use crate::sync;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Default)]
pub struct AppService;

impl AppService {
    pub fn get_config(&self) -> Config { config::load_config() }
    pub fn get_state(&self) -> AppState { config::load_state() }
    pub fn mask_token(&self, cfg: &Config) -> String { config::mask_token(cfg) }

    pub fn effective_roots(&self, cfg: &Config) -> Vec<PathBuf> {
        let roots: Vec<PathBuf> = cfg
            .roots
            .iter()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
            .map(PathBuf::from)
            .collect();
        if roots.is_empty() { scanner::default_roots() } else { roots }
    }

    pub fn save_settings(&self, repo: &str, branch: &str, roots: &[String], token: Option<&str>) -> Result<Config, String> {
        let mut cfg = config::load_config();
        cfg.repo = repo.trim().to_string();
        let b = branch.trim();
        cfg.branch = if b.is_empty() { "main".to_string() } else { b.to_string() };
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
            None => SyncState { synced: false, commit: None, last_backup_at: None },
        }
    }

    pub fn game_running(&self) -> Vec<u32> { process::is_game_running() }

    pub fn set_auto_backup(&self, enabled: bool, interval_minutes: i64) -> Result<Config, String> {
        if !(1..=1440).contains(&interval_minutes) {
            return Err("自动备份间隔需在 1–1440 分钟之间".to_string());
        }
        let mut cfg = config::load_config();
        cfg.auto_backup = AutoBackup { enabled, interval_minutes };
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
        for w in worlds {
            let Some(info) = state.worlds.get(&w.key) else { continue };
            if info.fingerprint.is_empty() || info.fingerprint != scanner::world_fingerprint(&w.source) {
                result.push(w.clone());
            }
        }
        result
    }

    pub fn ensure_configured(&self, cfg: &Config) -> Result<(), String> {
        if cfg.repo.trim().is_empty() {
            Err("请先配置 GitHub 私有仓库".to_string())
        } else {
            Ok(())
        }
    }

    pub fn backup(&self, cfg: &Config, worlds: &[WorldInfo], conflict_copy: bool, force: bool, progress: Option<sync::Progress>) -> Result<BackupResult, String> {
        self.ensure_configured(cfg)?;
        sync::backup(cfg, worlds, conflict_copy, force, progress)
    }

    pub fn history(&self, cfg: &Config, world: &WorldInfo, limit: usize) -> Result<Vec<Snapshot>, String> {
        self.ensure_configured(cfg)?;
        sync::history(cfg, world, limit)
    }

    pub fn list_cloud_worlds(&self, cfg: &Config, progress: Option<sync::Progress>) -> Result<Vec<CloudWorldInfo>, String> {
        let cfg = cfg.clone();
        self.ensure_configured(&cfg)?;
        let entries = sync::list_cloud_entries(&cfg, progress)?;
        let roots = self.effective_roots(&cfg);
        let local_keys: HashSet<String> = scanner::discover_worlds(&roots).iter().map(|w| w.key.clone()).collect();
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
    }

    pub fn restore_cloud_world(&self, cfg: &Config, cloud: &CloudWorldInfo, progress: Option<sync::Progress>) -> Result<RestoreResult, String> {
        self.ensure_configured(cfg)?;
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
        sync::restore(cfg, &world, None, false, progress)
    }

    pub fn restore(&self, cfg: &Config, world: &WorldInfo, commit: Option<&str>, replace: bool, progress: Option<sync::Progress>) -> Result<RestoreResult, String> {
        self.ensure_configured(cfg)?;
        sync::restore(cfg, world, commit, replace, progress)
    }

    pub fn delete_cloud_world(&self, cfg: &Config, world: &WorldInfo, progress: Option<sync::Progress>) -> Result<sync::DeleteResult, String> {
        self.ensure_configured(cfg)?;
        sync::delete_cloud_world(cfg, world, progress)
    }

    pub fn test_connection(&self, cfg: &Config, progress: Option<sync::Progress>) -> Result<Option<String>, String> {
        self.ensure_configured(cfg)?;
        sync::test_connection(cfg, progress)
    }
}

pub fn world_display_stats(world: &WorldInfo) -> (u64, f64) {
    scanner::world_stats(&world.source)
}

pub fn path_display(path: &Path) -> String {
    path.to_string_lossy().to_string()
}
