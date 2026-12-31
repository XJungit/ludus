use crate::cache::ScanCache;
use crate::config;
use crate::git::GitBackend;
use crate::model::{
    manifest_path_for_key, AppState, BackupResult, Config, RestoreResult, RetentionPolicy,
    Snapshot, WorldInfo, WorldState,
};
use crate::preflight;
use crate::process;
use crate::retention::{self, RetentionCommit};
use crate::scanner;
use chrono::{Local, SecondsFormat};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn epoch_display(epoch: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(epoch, 0)
        .map(|d| {
            d.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn scan_world(world: &WorldInfo, cache: &mut ScanCache, force_deep: bool) -> scanner::CachedScan {
    let entry = cache.worlds.entry(world.key.clone()).or_default();
    scanner::scan_world_cached(&world.source, entry, force_deep)
}

fn manifest_value(world: &WorldInfo, ts: &str, scan: &scanner::CachedScan) -> Value {
    let mut files = Map::new();
    for file in &scan.files {
        files.insert(
            file.path.clone(),
            json!({ "size": file.size, "sha256": file.sha256 }),
        );
    }
    json!({
        "schema": 1,
        "algo": "sha256",
        "world_key": world.key,
        "name": world.name,
        "instance": world.instance,
        "created_at": ts,
        "file_count": scan.count,
        "total_bytes": scan.total_bytes,
        "files": Value::Object(files),
    })
}

fn write_world_manifest(
    world: &WorldInfo,
    ts: &str,
    scan: &scanner::CachedScan,
) -> Result<String, String> {
    if let Some(bad) = scan.files.iter().find(|f| f.sha256.is_empty()) {
        return Err(format!(
            "读取文件失败，无法生成备份校验清单：{}（{}）",
            bad.path,
            world.source.display()
        ));
    }
    let rel = world.manifest_path();
    let path = config::repo_path().join(&rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建清单目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&manifest_value(world, ts, scan))
        .map_err(|e| format!("生成校验清单失败：{e}"))?;
    fs::write(&path, text.as_bytes()).map_err(|e| format!("写入校验清单失败：{e}"))?;
    Ok(rel)
}

fn parse_manifest_files(raw: &str) -> Result<BTreeMap<String, (u64, String)>, String> {
    let value: Value = serde_json::from_str(raw).map_err(|e| format!("校验清单格式错误：{e}"))?;
    let files = value
        .get("files")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "校验清单缺少 files 字段".to_string())?;
    let mut result = BTreeMap::new();
    for (path, meta) in files {
        let size = meta.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let sha = meta
            .get("sha256")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        result.insert(path.clone(), (size, sha));
    }
    Ok(result)
}

fn sha256_file(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return None,
        }
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Verify files extracted from a snapshot against the per-world manifest stored at `rev`.
/// Returns Ok(None) for legacy snapshots that predate manifests.
fn verify_extracted_world(
    git: &GitBackend,
    rev: &str,
    world_key: &str,
    world_dir: &Path,
    manifest_override: Option<&str>,
) -> Result<Option<usize>, String> {
    let manifest_rel = manifest_path_for_key(world_key);
    let raw = match manifest_override {
        Some(text) => Some(text.to_string()),
        None => git.show_file(rev, &manifest_rel),
    };
    let Some(raw) = raw else {
        return Ok(None);
    };
    let files = parse_manifest_files(&raw)?;
    let mut checked = 0usize;
    for (rel, (size, expected_hash)) in &files {
        crate::cancel::check()?;
        let path = world_dir.join(rel);
        let Ok(md) = fs::metadata(&path) else {
            return Err(format!("校验失败：快照缺少文件 {rel}"));
        };
        if md.len() != *size {
            return Err(format!(
                "校验失败：{rel} 大小不一致（清单 {size}，实际 {}）",
                md.len()
            ));
        }
        if expected_hash.is_empty() {
            return Err(format!("校验失败：{rel} 在清单中没有哈希"));
        }
        let actual = sha256_file(&path).ok_or_else(|| format!("校验失败：无法读取 {rel}"))?;
        if &actual != expected_hash {
            return Err(format!("校验失败：{rel} 内容与清单哈希不一致"));
        }
        checked += 1;
    }
    Ok(Some(checked))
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
    crate::cancel::check()?;
    let pids = process::is_game_running();
    if !pids.is_empty() && !force {
        let pid_text = pids
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("检测到 Minecraft 仍在运行（javaw.exe PID: {pid_text}），请先退出游戏再备份；如确需强制，可传 force=True"));
    }
    preflight::check_backup(worlds, &config::repo_path())?;
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    crate::cancel::check()?;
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
            crate::cancel::check()?;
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
    let mut manifest_jobs: Vec<(WorldInfo, String, scanner::CachedScan)> = Vec::new();
    let mut cache = config::load_cache();
    for w in worlds {
        crate::cancel::check()?;
        let pre = scan_world(w, &mut cache, false);
        let dest = config::repo_path().join(w.repo_path());
        let stored = state.worlds.get(&w.key);
        let content_unchanged = dest.is_dir()
            && stored
                .map(|info| {
                    info.fingerprint.starts_with("v3:") && info.fingerprint == pre.fingerprint
                })
                .unwrap_or(false);
        let manifest_rel = w.manifest_path();
        let manifest_present = config::repo_path().join(&manifest_rel).is_file();
        if content_unchanged && manifest_present {
            let info = stored.unwrap();
            log(
                progress,
                &format!("跳过未变化存档 {} ({})", w.name, w.instance),
            );
            stats.insert(w.key.clone(), (info.file_count, info.total_bytes));
            fingerprints.insert(w.key.clone(), pre.fingerprint.clone());
            continue;
        }
        let scan_for_manifest = if content_unchanged {
            // Only the manifest is missing (e.g. upgraded from 0.5.x, or it was removed).
            pre
        } else {
            log(progress, &format!("复制 {} ({}) ...", w.name, w.instance));
            scanner::copy_world(&w.source, &dest)?;
            let post = scan_world(w, &mut cache, false);
            if post.fingerprint != pre.fingerprint {
                let _ = config::save_cache(&cache);
                return Err(format!(
                    "存档「{}」在备份过程中发生变化（游戏是否仍在写入？），本次备份已中止；请退出游戏后重试",
                    w.name
                ));
            }
            changed_paths.push(w.repo_path());
            post
        };
        stats.insert(
            w.key.clone(),
            (scan_for_manifest.count, scan_for_manifest.total_bytes),
        );
        fingerprints.insert(w.key.clone(), scan_for_manifest.fingerprint.clone());
        manifest_jobs.push((w.clone(), ts.clone(), scan_for_manifest));
    }
    config::save_cache(&cache)?;
    crate::cancel::check()?;
    if changed_paths.is_empty() && manifest_jobs.is_empty() {
        log(progress, "没有文件变化，无需提交");
        return Ok(BackupResult {
            changed: false,
            conflict_copy: false,
            commit: git.local_head()?,
            worlds: Vec::new(),
        });
    }
    let mut staged_paths = changed_paths.clone();
    for (w, manifest_ts, scan) in &manifest_jobs {
        crate::cancel::check()?;
        staged_paths.push(write_world_manifest(w, manifest_ts, scan)?);
    }
    git.add(&staged_paths)?;
    if !git.has_staged_changes(&staged_paths)? {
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
    crate::cancel::check()?;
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
        crate::cancel::check()?;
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
        crate::cancel::check()?;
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

/// Remove abandoned restore/verify staging folders older than `max_age`.
pub fn cleanup_stale_staging(max_age: std::time::Duration) -> usize {
    let dir = config::staging_dir();
    let Ok(rd) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with("restore_") || name.starts_with("verify_")) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let old = SystemTime::now()
            .duration_since(modified)
            .map(|age| age > max_age)
            .unwrap_or(false);
        if old && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn restore(
    cfg: &Config,
    world: &WorldInfo,
    commit: Option<&str>,
    replace: bool,
    progress: Option<Progress>,
) -> Result<RestoreResult, String> {
    crate::cancel::check()?;
    if replace && !process::is_game_running().is_empty() {
        return Err("Minecraft 仍在运行，不能替换现有世界，请先退出游戏".to_string());
    }
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    crate::cancel::check()?;
    let rev = match commit {
        Some(rev) if !rev.trim().is_empty() => rev.trim().to_string(),
        _ => git
            .remote_head()?
            .ok_or_else(|| "远端没有可用快照".to_string())?,
    };
    let staging = config::staging_dir();
    let _ = cleanup_stale_staging(std::time::Duration::from_secs(24 * 3600));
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
        crate::cancel::check()?;
        let repo_path = world.repo_path();
        git.export_tree(&rev, &repo_path, &tmp)?;
        crate::cancel::check()?;
        let staged = tmp.join(&repo_path);
        if !staged.join("level.dat").is_file() {
            return Err(format!(
                "快照 {short_rev} 中找不到 {}/level.dat",
                world.name
            ));
        }
        if let Some(checked) = verify_extracted_world(&git, &rev, &world.key, &staged, None)? {
            log(
                progress,
                &format!("校验通过：{checked} 个文件与快照清单一致"),
            );
        }
        crate::cancel::check()?;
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
    crate::cancel::check()?;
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
    crate::cancel::check()?;
    let dest = config::repo_path().join(world.repo_path());
    if dest.exists() {
        fs::remove_dir_all(&dest).map_err(|e| format!("删除云端副本目录失败：{e}"))?;
    }
    let world_manifest_rel = world.manifest_path();
    let world_manifest_abs = config::repo_path().join(&world_manifest_rel);
    let had_world_manifest = world_manifest_abs.is_file();
    if had_world_manifest {
        fs::remove_file(&world_manifest_abs).map_err(|e| format!("删除存档校验清单失败：{e}"))?;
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
    if had_world_manifest {
        paths.push(world_manifest_rel);
    }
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

#[derive(Clone, Debug, Default)]
pub struct VerifyReport {
    pub commit: String,
    pub fsck_ok: bool,
    pub fsck_error: String,
    pub manifests_checked: usize,
    pub files_checked: usize,
    pub legacy_snapshots: usize,
    pub mismatches: Vec<String>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.fsck_ok && self.mismatches.is_empty()
    }
}

/// Verify the repository and the newest snapshot (or `commit`): `git fsck --full`, then
/// compare every file of every manifest-covered world against its SHA-256 manifest.
pub fn verify_backup(
    cfg: &Config,
    world_filter: Option<&WorldInfo>,
    commit: Option<&str>,
    progress: Option<Progress>,
) -> Result<VerifyReport, String> {
    crate::cancel::check()?;
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    log(progress, "拉取远端...");
    git.fetch()?;
    let rev = match commit {
        Some(rev) if !rev.trim().is_empty() => rev.trim().to_string(),
        _ => git
            .remote_head()?
            .ok_or_else(|| "远端仓库还没有任何快照".to_string())?,
    };
    let mut report = VerifyReport {
        commit: rev.clone(),
        ..Default::default()
    };
    log(progress, "检查 Git 仓库完整性（git fsck）...");
    match git.fsck() {
        Ok(()) => report.fsck_ok = true,
        Err(err) => {
            report.fsck_error = err.clone();
            report.mismatches.push(err);
        }
    }
    let all_paths = git.remote_tree_paths(&rev)?;
    let mut manifest_paths: Vec<String> = all_paths
        .into_iter()
        .filter(|p| p.starts_with(".ludus/manifests/") && p.ends_with(".json"))
        .collect();
    manifest_paths.sort();
    if let Some(world) = world_filter {
        let expected = world.manifest_path();
        if !manifest_paths.iter().any(|p| p == &expected) {
            report.legacy_snapshots = 1;
            log(progress, "该快照早于校验清单功能，仅完成了 Git 完整性检查");
            return Ok(report);
        }
        manifest_paths.retain(|p| p == &expected);
    }
    if manifest_paths.is_empty() {
        report.legacy_snapshots = 1;
        log(progress, "该快照早于校验清单功能，仅完成了 Git 完整性检查");
        return Ok(report);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = config::staging_dir().join(format!("verify_{}_{}", std::process::id(), nanos));
    let _ = fs::create_dir_all(&tmp);
    let result = (|| -> Result<(), String> {
        for (index, manifest_rel) in manifest_paths.iter().enumerate() {
            crate::cancel::check()?;
            let raw = git
                .show_file(&rev, manifest_rel)
                .ok_or_else(|| format!("无法读取校验清单 {manifest_rel}"))?;
            let value: Value = serde_json::from_str(&raw)
                .map_err(|e| format!("校验清单 {manifest_rel} 格式错误：{e}"))?;
            let world_key = value
                .get("world_key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("校验清单 {manifest_rel} 缺少 world_key"))?
                .to_string();
            let files = parse_manifest_files(&raw)?;
            let repo_path = format!("worlds/{}", world_key.replace('\\', "/"));
            log(
                progress,
                &format!(
                    "校验存档 {world_key}（{} / {}）（{} 个文件）",
                    files.len(),
                    manifest_paths.len(),
                    index + 1
                ),
            );
            let tree_entries = git.tree_entries(&rev, &repo_path)?;
            let mut tree_sizes: BTreeMap<String, u64> = BTreeMap::new();
            for entry in tree_entries {
                tree_sizes.insert(entry.path, entry.size);
            }
            for (rel, (size, _)) in &files {
                match tree_sizes.get(rel) {
                    None => report
                        .mismatches
                        .push(format!("{world_key}：清单中的文件在快照里不存在：{rel}")),
                    Some(tree_size) if *tree_size != *size => report.mismatches.push(format!(
                        "{world_key}：{rel} 大小不一致（清单 {size}，快照 {tree_size}）"
                    )),
                    Some(_) => {}
                }
            }
            for rel in tree_sizes.keys() {
                if !files.contains_key(rel) {
                    report
                        .mismatches
                        .push(format!("{world_key}：快照中有清单外的文件：{rel}"));
                }
            }
            let export_root = tmp.join(format!("world_{index}"));
            match git.export_tree(&rev, &repo_path, &export_root) {
                Ok(()) => {
                    let extracted = export_root.join(&repo_path);
                    match verify_extracted_world(&git, &rev, &world_key, &extracted, Some(&raw)) {
                        Ok(Some(checked)) => {
                            report.files_checked += checked;
                        }
                        Ok(None) => {}
                        Err(err) => report.mismatches.push(format!("{world_key}：{err}")),
                    }
                }
                Err(err) => report
                    .mismatches
                    .push(format!("{world_key}：无法导出快照内容进行校验：{err}")),
            }
            report.manifests_checked += 1;
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&tmp);
    result?;
    Ok(report)
}

#[derive(Clone, Debug, Default)]
pub struct PruneResult {
    pub removed: usize,
    pub kept: usize,
    pub new_head: String,
    pub dry_run: bool,
    pub removed_snapshots: Vec<Snapshot>,
    pub protected_kept: usize,
}

fn snapshot_from_commit(commit: &crate::git::CommitTime, state: &AppState) -> Snapshot {
    let meta = state.snapshots.get(&commit.sha);
    Snapshot {
        sha: commit.sha.clone(),
        date: epoch_display(commit.epoch),
        message: commit.subject.clone(),
        note: meta.map(|m| m.note.clone()).unwrap_or_default(),
        protected: meta.map(|m| m.protected).unwrap_or(false),
    }
}

fn prune_inner(
    cfg: &Config,
    policy: &RetentionPolicy,
    dry_run: bool,
    progress: Option<Progress>,
) -> Result<PruneResult, String> {
    let mut policy = policy.clone();
    policy.normalize();
    crate::cancel::check()?;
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
    let commits = git.log_times(&local)?;
    let state = config::load_state();
    let retention_commits: Vec<RetentionCommit> = commits
        .iter()
        .map(|commit| RetentionCommit {
            sha: commit.sha.clone(),
            epoch: commit.epoch,
            protected: state
                .snapshots
                .get(&commit.sha)
                .map(|m| m.protected)
                .unwrap_or(false),
        })
        .collect();
    let plan = retention::plan(&retention_commits, &policy, now_epoch());
    let kept_count = plan.kept_count();
    let removed_snapshots: Vec<Snapshot> = commits
        .iter()
        .zip(plan.keep.iter())
        .filter(|(_, keep)| !**keep)
        .map(|(commit, _)| snapshot_from_commit(commit, &state))
        .collect();
    let removed = removed_snapshots.len();
    if removed == 0 {
        log(
            progress,
            &format!(
                "保留策略（{}）下 {} 个快照都会保留，无需清理",
                policy.mode.label(),
                commits.len()
            ),
        );
        return Ok(PruneResult {
            removed: 0,
            kept: commits.len(),
            new_head: local,
            dry_run,
            removed_snapshots,
            protected_kept: plan.protected_kept,
        });
    }
    log(
        progress,
        &format!(
            "保留策略（{}）：共 {} 个快照，将移除 {} 个，保留 {} 个（其中受保护 {} 个）",
            policy.mode.label(),
            commits.len(),
            removed,
            kept_count,
            plan.protected_kept
        ),
    );
    if dry_run {
        return Ok(PruneResult {
            removed,
            kept: kept_count,
            new_head: local,
            dry_run: true,
            removed_snapshots,
            protected_kept: plan.protected_kept,
        });
    }
    let mut parent: Option<String> = None;
    let mut new_head = String::new();
    let mut remap: Vec<(String, String)> = Vec::new();
    for (index, commit) in commits.iter().enumerate().rev() {
        crate::cancel::check()?;
        if !plan.keep[index] {
            continue;
        }
        let info = git.commit_info(&commit.sha)?;
        let created = git.commit_tree(&info, parent.as_deref())?;
        remap.push((commit.sha.clone(), created.clone()));
        parent = Some(created.clone());
        new_head = created;
    }
    if new_head.is_empty() {
        return Err("清理计划没有保留任何快照，已中止".to_string());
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
    let mut new_meta: HashMap<String, crate::model::SnapshotMeta> = HashMap::new();
    for (old, new) in &remap {
        if let Some(meta) = state.snapshots.get(old) {
            new_meta.insert(new.clone(), meta.clone());
        }
    }
    state.snapshots = new_meta;
    config::save_state(&state)?;
    log(
        progress,
        &format!(
            "历史已清理：移除 {} 个旧快照，保留 {} 个",
            removed, kept_count
        ),
    );
    Ok(PruneResult {
        removed,
        kept: kept_count,
        new_head,
        dry_run: false,
        removed_snapshots,
        protected_kept: plan.protected_kept,
    })
}

/// Preview which snapshots a retention policy would remove (no repo changes).
pub fn preview_prune(
    cfg: &Config,
    policy: &RetentionPolicy,
    progress: Option<Progress>,
) -> Result<PruneResult, String> {
    prune_inner(cfg, policy, true, progress)
}

/// Rewrite the branch according to a retention policy, then force-push with a lease
/// against the old remote head. Local data and metadata are updated only after success.
pub fn prune_history_policy(
    cfg: &Config,
    policy: &RetentionPolicy,
    progress: Option<Progress>,
) -> Result<PruneResult, String> {
    prune_inner(cfg, policy, false, progress)
}

/// Backwards-compatible fixed keep-N prune.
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
    let policy = RetentionPolicy {
        keep,
        ..RetentionPolicy::default()
    };
    prune_history_policy(cfg, &policy, progress)
}

/// Manual garbage collection of the local repository (remote GitHub GC is server-side).
pub fn run_gc(cfg: &Config) -> Result<(), String> {
    crate::cancel::check()?;
    let git = make_backend(cfg)?;
    git.ensure_init()?;
    git.gc_now()
}
