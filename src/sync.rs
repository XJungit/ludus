use crate::config;
use crate::git::GitBackend;
use crate::model::{
    AppState, BackupResult, Config, RestoreResult, Snapshot, WorldInfo, WorldState,
};
use crate::process;
use crate::scanner;
use chrono::{Local, SecondsFormat};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;

pub type Progress<'a> = &'a dyn Fn(&str);

pub fn now_iso() -> String {
    Local::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}

pub fn stamp() -> String {
    Local::now().format("%Y%m%d_%H%M%S").to_string()
}

fn log(progress: Option<Progress>, msg: &str) {
    if let Some(cb) = progress {
        cb(msg);
    }
}

pub fn make_backend(cfg: &Config) -> Result<GitBackend, String> {
    let token = config::get_token(cfg)?;
    GitBackend::new(config::repo_path(), &cfg.repo, &token, &cfg.branch)
}

fn check_remote_conflict(git: &GitBackend, state: &AppState) -> Result<bool, String> {
    let remote = match git.remote_head()? {
        Some(r) => r,
        None => return Ok(false),
    };
    let local = git.local_head()?;
    if let Some(last) = state.last_remote_commit.as_deref() {
        if !last.is_empty() && remote != last {
            if let Some(local_ref) = local.as_deref() {
                if git.is_ancestor(&remote, local_ref) {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
    }
    if git.unpushed_count()? > 0 {
        if let Some(local_ref) = local.as_deref() {
            if remote != local_ref {
                return Ok(!git.is_ancestor(&remote, local_ref));
            }
        }
    }
    Ok(false)
}

fn write_manifest(
    cfg: &Config,
    worlds: &[WorldInfo],
    stats: &HashMap<String, (u64, u64)>,
    ts: &str,
) -> Result<(), String> {
    let path = config::repo_path().join("manifest.json");
    let mut existing: Map<String, Value> = Map::new();
    if path.is_file() {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(Value::Object(old)) = serde_json::from_str::<Value>(&text) {
                if let Some(Value::Object(worlds_map)) = old.get("worlds") {
                    existing = worlds_map.clone();
                }
            }
        }
    }
    for w in worlds {
        let (count, size) = stats.get(&w.key).copied().unwrap_or((0, 0));
        let mut entry = Map::new();
        entry.insert("name".into(), Value::String(w.name.clone()));
        entry.insert("instance".into(), Value::String(w.instance.clone()));
        entry.insert("last_backup_at".into(), Value::String(ts.to_string()));
        entry.insert("file_count".into(), Value::from(count));
        entry.insert("total_bytes".into(), Value::from(size));
        existing.insert(w.key.clone(), Value::Object(entry));
    }
    let mut data = Map::new();
    data.insert("generated_at".into(), Value::String(ts.to_string()));
    data.insert("device_id".into(), Value::String(cfg.device_id.clone()));
    data.insert("worlds".into(), Value::Object(existing));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建仓库目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(data))
        .map_err(|e| format!("生成 manifest 失败：{e}"))?;
    fs::write(&path, text.as_bytes()).map_err(|e| format!("写入 manifest 失败：{e}"))?;
    Ok(())
}

pub fn backup(
    cfg: &Config,
    worlds: &[WorldInfo],
    conflict_copy: bool,
    force: bool,
    progress: Option<Progress>,
) -> Result<BackupResult, String> {
    if worlds.is_empty() {
        return Err("没有选中的世界".to_string());
    }
    let pids = process::is_game_running();
    if !pids.is_empty() && !force {
        let pid_text = pids
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("检测到 Minecraft 仍在运行（javaw.exe PID: {pid_text}），请先退出游戏再备份；如确需强制，可传 force=True"));
    }
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let mut state = config::load_state();
    if git.local_head()?.is_none() {
        if let Some(remote) = git.remote_head()? {
            git.reset_hard(&remote)?;
        }
    }
    if check_remote_conflict(&git, &state)? {
        if !conflict_copy {
            return Err("远端仓库已被其他设备更新，为避免覆盖，已中止本次备份。请先执行 history/restore 同步远端，或保存冲突副本。".to_string());
        }
        log(progress, "检测到冲突，保存为本地冲突副本...");
        if let Some(remote) = git.remote_head()? {
            git.reset_hard(&remote)?;
        }
        let ts_conflict = stamp();
        let mut paths: Vec<String> = Vec::new();
        for w in worlds {
            let rel = format!("conflicts/{}__{}", w.key, ts_conflict);
            let dest = config::repo_path().join(&rel);
            scanner::copy_world(&w.source, &dest)?;
            paths.push(rel);
        }
        git.add(&paths)?;
        let sha = git.commit(&format!("[conflict] {} {}", cfg.device_id, ts_conflict))?;
        if let Some(sha) = sha {
            git.push()?;
            state.last_remote_commit = Some(sha.clone());
            state.last_backup_at = Some(ts_conflict);
            config::save_state(&state)?;
            return Ok(BackupResult {
                changed: true,
                conflict_copy: true,
                commit: Some(sha),
                worlds: worlds.iter().map(|w| w.key.clone()).collect(),
            });
        }
        return Ok(BackupResult {
            changed: false,
            conflict_copy: true,
            commit: None,
            worlds: Vec::new(),
        });
    }

    let ts = now_iso();
    let mut stats: HashMap<String, (u64, u64)> = HashMap::new();
    let mut fingerprints: HashMap<String, String> = HashMap::new();
    let mut changed_paths: Vec<String> = Vec::new();
    for w in worlds {
        let current_fp = scanner::world_fingerprint(&w.source);
        let dest = config::repo_path().join(w.repo_path());
        let stored = state.worlds.get(&w.key);
        let unchanged = dest.is_dir()
            && stored
                .map(|info| info.fingerprint.starts_with("v2:") && info.fingerprint == current_fp)
                .unwrap_or(false);
        if unchanged {
            let info = stored.unwrap();
            log(
                progress,
                &format!("跳过未变化存档 {} ({})", w.name, w.instance),
            );
            stats.insert(w.key.clone(), (info.file_count, info.total_bytes));
            fingerprints.insert(w.key.clone(), current_fp);
            continue;
        }
        log(progress, &format!("复制 {} ({}) ...", w.name, w.instance));
        let (count, size) = scanner::copy_world(&w.source, &dest)?;
        stats.insert(w.key.clone(), (count, size));
        fingerprints.insert(w.key.clone(), current_fp);
        changed_paths.push(w.repo_path());
    }
    if changed_paths.is_empty() {
        log(progress, "没有文件变化，无需提交");
        return Ok(BackupResult {
            changed: false,
            conflict_copy: false,
            commit: git.local_head()?,
            worlds: Vec::new(),
        });
    }
    git.add(&changed_paths)?;
    if !git.has_staged_changes(&changed_paths)? {
        log(progress, "没有文件变化，无需提交");
        let mut changed_state = false;
        for w in worlds {
            let new_fp = fingerprints.get(&w.key).cloned().unwrap_or_default();
            if let Some(info) = state.worlds.get_mut(&w.key) {
                if info.fingerprint != new_fp {
                    info.fingerprint = new_fp;
                    changed_state = true;
                }
            }
        }
        if changed_state {
            config::save_state(&state)?;
        }
        return Ok(BackupResult {
            changed: false,
            conflict_copy: false,
            commit: git.local_head()?,
            worlds: Vec::new(),
        });
    }
    write_manifest(cfg, worlds, &stats, &ts)?;
    git.add(&["manifest.json".to_string()])?;
    let sha = git.commit(&format!(
        "[backup] {} {} ({} worlds)",
        cfg.device_id,
        ts,
        worlds.len()
    ))?;
    let Some(sha) = sha else {
        return Ok(BackupResult {
            changed: false,
            conflict_copy: false,
            commit: git.local_head()?,
            worlds: Vec::new(),
        });
    };
    log(progress, "推送到远端...");
    if let Err(exc) = git.push() {
        return Err(format!("推送被拒绝（远端可能已更新）：{exc}"));
    }
    state.last_remote_commit = Some(sha.clone());
    state.last_backup_at = Some(ts.clone());
    for w in worlds {
        let (count, size) = stats.get(&w.key).copied().unwrap_or((0, 0));
        state.worlds.insert(
            w.key.clone(),
            WorldState {
                last_commit: sha.clone(),
                last_backup_at: ts.clone(),
                file_count: count,
                total_bytes: size,
                fingerprint: fingerprints.get(&w.key).cloned().unwrap_or_default(),
                extra: Map::new(),
            },
        );
    }
    config::save_state(&state)?;
    let short = &sha[..8.min(sha.len())];
    log(progress, &format!("备份完成：{short}"));
    Ok(BackupResult {
        changed: true,
        conflict_copy: false,
        commit: Some(sha),
        worlds: worlds.iter().map(|w| w.key.clone()).collect(),
    })
}

pub fn history(cfg: &Config, world: &WorldInfo, limit: usize) -> Result<Vec<Snapshot>, String> {
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    git.fetch()?;
    let rev = match git.remote_head()? {
        Some(rev) => rev,
        None => return Ok(Vec::new()),
    };
    git.log(&rev, Some(&world.repo_path()), limit)
}

#[derive(Clone, Debug)]
pub struct CloudEntry {
    pub key: String,
    pub name: String,
    pub instance: String,
    pub last_backup_at: String,
    pub last_commit: String,
    pub repo_path: String,
}

pub fn list_cloud_entries(
    cfg: &Config,
    progress: Option<Progress>,
) -> Result<Vec<CloudEntry>, String> {
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let remote = match git.remote_head()? {
        Some(r) => r,
        None => return Ok(Vec::new()),
    };
    let paths = git.remote_tree_paths(&remote)?;
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for path in &paths {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() >= 5 && parts[0] == "worlds" {
            keys.insert(parts[1..4].join("/"));
        }
    }
    let mut manifest: Map<String, Value> = Map::new();
    if let Some(raw) = git.show_file(&remote, "manifest.json") {
        if let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&raw) {
            if let Some(Value::Object(worlds_map)) = data.get("worlds") {
                manifest = worlds_map.clone();
            }
        }
    }
    let mut result = Vec::new();
    for key in keys {
        let parts: Vec<&str> = key.split('/').collect();
        if parts.len() < 3 {
            continue;
        }
        let meta = manifest.get(&key).and_then(|v| v.as_object());
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(parts[2])
            .to_string();
        let instance = meta
            .and_then(|m| m.get("instance"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(parts[1])
            .to_string();
        let repo_path = format!("worlds/{key}");
        let last_commit = git.last_commit_for_path(&remote, &repo_path);
        let mut last_backup_at = meta
            .and_then(|m| m.get("last_backup_at"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if last_backup_at.is_empty() {
            last_backup_at = git.last_commit_date_for_path(&remote, &repo_path);
        }
        result.push(CloudEntry {
            key,
            name,
            instance,
            last_backup_at,
            last_commit,
            repo_path,
        });
    }
    Ok(result)
}

fn unique_sibling(parent: &std::path::Path, base: &str) -> PathBuf {
    let mut candidate = parent.join(base);
    let mut index = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{base}_{index}"));
        index += 1;
    }
    candidate
}

pub fn restore(
    cfg: &Config,
    world: &WorldInfo,
    commit: Option<&str>,
    replace: bool,
    progress: Option<Progress>,
) -> Result<RestoreResult, String> {
    if replace && !process::is_game_running().is_empty() {
        return Err("Minecraft 仍在运行，不能替换现有世界，请先退出游戏".to_string());
    }
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let rev = match commit {
        Some(rev) if !rev.trim().is_empty() => rev.trim().to_string(),
        _ => git
            .remote_head()?
            .ok_or_else(|| "远端没有可用快照".to_string())?,
    };
    let staging = config::get_home().join("staging");
    fs::create_dir_all(&staging).map_err(|e| format!("创建暂存目录失败：{e}"))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = staging.join(format!("restore_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&tmp).map_err(|e| format!("创建暂存目录失败：{e}"))?;
    let result = (|| -> Result<RestoreResult, String> {
        let short_rev = &rev[..8.min(rev.len())];
        log(progress, &format!("导出 {short_rev} ..."));
        let repo_path = world.repo_path();
        git.export_tree(&rev, &repo_path, &tmp)?;
        let staged = tmp.join(&repo_path);
        if !staged.join("level.dat").is_file() {
            return Err(format!(
                "快照 {short_rev} 中找不到 {}/level.dat",
                world.name
            ));
        }
        let ts = stamp();
        let parent = world
            .source
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&parent).map_err(|e| format!("创建恢复目录失败：{e}"))?;
        if replace {
            if !world.source.exists() {
                return Err(format!(
                    "要替换的本地存档不存在：{}",
                    world.source.display()
                ));
            }
            let backup = unique_sibling(&parent, &format!("{}_backup_{ts}", world.name));
            scanner::move_dir(&world.source, &backup)?;
            if let Err(exc) = scanner::move_dir(&staged, &world.source) {
                let _ = scanner::move_dir(&backup, &world.source);
                return Err(format!("恢复失败，已尝试还原原存档：{exc}"));
            }
            return Ok(RestoreResult {
                action: "replace".to_string(),
                path: world.source.to_string_lossy().to_string(),
                backup: Some(backup.to_string_lossy().to_string()),
                commit: rev.clone(),
            });
        }
        let mut target = world.source.clone();
        if target.exists() {
            target = unique_sibling(&parent, &format!("{}_restored_{ts}", world.name));
        }
        scanner::move_dir(&staged, &target)?;
        Ok(RestoreResult {
            action: "copy".to_string(),
            path: target.to_string_lossy().to_string(),
            backup: None,
            commit: rev.clone(),
        })
    })();
    let _ = fs::remove_dir_all(&tmp);
    result
}

#[derive(Clone, Debug)]
pub struct DeleteResult {
    pub changed: bool,
    pub commit: Option<String>,
    pub world: String,
}

pub fn delete_cloud_world(
    cfg: &Config,
    world: &WorldInfo,
    progress: Option<Progress>,
) -> Result<DeleteResult, String> {
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let mut state = config::load_state();
    if git.local_head()?.is_none() {
        if let Some(remote) = git.remote_head()? {
            git.reset_hard(&remote)?;
        }
    }
    if check_remote_conflict(&git, &state)? {
        return Err("远端已被其他设备更新，请先同步后再删除云端存档".to_string());
    }
    let dest = config::repo_path().join(world.repo_path());
    if dest.exists() {
        fs::remove_dir_all(&dest).map_err(|e| format!("删除云端副本目录失败：{e}"))?;
    }
    let manifest = config::repo_path().join("manifest.json");
    if manifest.is_file() {
        if let Ok(text) = fs::read_to_string(&manifest) {
            if let Ok(Value::Object(mut data)) = serde_json::from_str::<Value>(&text) {
                if let Some(Value::Object(worlds_map)) = data.get_mut("worlds") {
                    worlds_map.remove(&world.key);
                }
                data.insert("generated_at".into(), Value::String(now_iso()));
                let text = serde_json::to_string_pretty(&Value::Object(data))
                    .map_err(|e| format!("生成 manifest 失败：{e}"))?;
                fs::write(&manifest, text.as_bytes())
                    .map_err(|e| format!("写入 manifest 失败：{e}"))?;
            }
        }
    }
    let mut paths = vec![world.repo_path()];
    if manifest.is_file() {
        paths.push("manifest.json".to_string());
    }
    git.add(&paths)?;
    let sha = git.commit(&format!(
        "[delete-cloud] {} {} {}",
        cfg.device_id,
        now_iso(),
        world.key
    ))?;
    if sha.is_none() {
        log(progress, "云端已无该世界存档，无需删除");
        return Ok(DeleteResult {
            changed: false,
            commit: git.local_head()?,
            world: world.key.clone(),
        });
    }
    let sha = sha.unwrap();
    log(progress, "推送删除提交...");
    if let Err(exc) = git.push() {
        return Err(format!("推送被拒绝（远端可能已更新）：{exc}"));
    }
    state.last_remote_commit = Some(sha.clone());
    state.last_backup_at = Some(now_iso());
    state.worlds.remove(&world.key);
    config::save_state(&state)?;
    let short = &sha[..8.min(sha.len())];
    log(
        progress,
        &format!("云端存档已删除：{short}（本地存档未受影响）"),
    );
    Ok(DeleteResult {
        changed: true,
        commit: Some(sha),
        world: world.key.clone(),
    })
}

pub fn test_connection(cfg: &Config, progress: Option<Progress>) -> Result<Option<String>, String> {
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    let head = git.fetch()?;
    if let Some(cb) = progress {
        cb(&format!(
            "连接成功，远端 HEAD：{}",
            head.as_deref()
                .map(|h| &h[..8.min(h.len())])
                .unwrap_or("<空仓库>")
        ));
    }
    Ok(head)
}

#[derive(Clone, Debug)]
pub struct PruneResult {
    pub removed: usize,
    pub kept: usize,
    pub new_head: String,
}

/// Rewrite the branch so only the newest `keep` commits remain, then force-push with a
/// lease against the old remote head. Local data is only updated after the push succeeds.
pub fn prune_history(
    cfg: &Config,
    keep: usize,
    progress: Option<Progress>,
) -> Result<PruneResult, String> {
    if keep == 0 {
        return Err("保留快照数量至少为 1".to_string());
    }
    if keep > 10_000 {
        return Err("保留快照数量过大（最多 10000）".to_string());
    }
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let remote = git
        .remote_head()?
        .ok_or_else(|| "远端仓库还没有任何快照".to_string())?;
    let local = git
        .local_head()?
        .ok_or_else(|| "本地尚未同步仓库".to_string())?;
    if remote != local {
        return Err("本地与远端不一致，请先完成备份或同步后再清理历史".to_string());
    }
    if git.unpushed_count()? > 0 {
        return Err("存在未推送的提交，请先完成备份或同步后再清理历史".to_string());
    }
    let commits = git.rev_list(&local)?;
    if commits.len() <= keep {
        log(
            progress,
            &format!(
                "当前只有 {} 个快照（保留 {} 个），无需清理",
                commits.len(),
                keep
            ),
        );
        return Ok(PruneResult {
            removed: 0,
            kept: commits.len(),
            new_head: local,
        });
    }
    log(
        progress,
        &format!(
            "历史快照共 {} 个，准备保留最近 {} 个...",
            commits.len(),
            keep
        ),
    );
    let mut parent: Option<String> = None;
    let mut new_head = String::new();
    for old_commit in commits.iter().take(keep).rev() {
        let info = git.commit_info(old_commit)?;
        let created = git.commit_tree(&info, parent.as_deref())?;
        parent = Some(created.clone());
        new_head = created;
    }
    if git.tree_of(&local)? != git.tree_of(&new_head)? {
        return Err("历史整理校验失败：最新快照内容不一致，已中止".to_string());
    }
    log(progress, "推送整理后的历史...");
    git.push_commit_with_lease(&new_head, &remote)?;
    git.reset_soft(&new_head)?;
    git.update_remote_tracking(&new_head)?;
    if let Err(err) = git.gc_now() {
        log(progress, &format!("本地 Git 对象整理未完成：{err}"));
    }
    let mut state = config::load_state();
    state.last_remote_commit = Some(new_head.clone());
    for info in state.worlds.values_mut() {
        info.last_commit = new_head.clone();
    }
    config::save_state(&state)?;
    let removed = commits.len() - keep;
    log(
        progress,
        &format!("历史已清理：移除 {} 个旧快照，保留 {} 个", removed, keep),
    );
    Ok(PruneResult {
        removed,
        kept: keep,
        new_head,
    })
}
