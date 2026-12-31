use chrono::{Local, TimeZone};
use ludus::cache::CachedWorld;
use ludus::cancel;
use ludus::config;
use ludus::dpapi;
use ludus::git::{explain_git_error, is_github_remote, resolve_remote};
use ludus::lockprobe;
use ludus::model::{RetentionMode, RetentionPolicy};
use ludus::process;
use ludus::retention::{self, RetentionCommit};
use ludus::scanner;
use ludus::service::AppService;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static TEST_LOCK: Mutex<()> = Mutex::new(());

fn unique_temp(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&path).unwrap();
    path
}

#[allow(clippy::permissions_set_readonly_false)]
fn clean_readonly(path: &Path) {
    if let Ok(md) = fs::symlink_metadata(path) {
        let mut perm = md.permissions();
        if perm.readonly() {
            perm.set_readonly(false);
            let _ = fs::set_permissions(path, perm);
        }
        if md.is_dir() {
            if let Ok(rd) = fs::read_dir(path) {
                for entry in rd.flatten() {
                    clean_readonly(&entry.path());
                }
            }
        }
    }
}

fn remove_tree(path: &Path) {
    if !path.exists() {
        return;
    }
    clean_readonly(path);
    let _ = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
}

/// Compare two existing paths after resolving Windows 8.3 short names and case.
fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn git(args: &[&str], cwd: &Path) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn make_world(game: &Path, name: &str, payload: &[u8]) {
    let dir = game.join("saves").join(name);
    fs::create_dir_all(dir.join("region")).unwrap();
    fs::write(dir.join("level.dat"), payload).unwrap();
    fs::write(
        dir.join("region").join("r.0.0.mca"),
        b"region-bytes".repeat(16),
    )
    .unwrap();
    fs::write(dir.join("session.lock"), b"lock-must-be-excluded").unwrap();
}

#[test]
fn compatibility_and_core_flow() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Key hash must match the Python baseline (0.3.1) for the real root.
    assert_eq!(
        scanner::root_slug(Path::new(r"D:\GAME\MC\.minecraft")),
        "minecraft_46d75e"
    );

    // DPAPI roundtrip and Python-compatible base64 DPAPI payload.
    let enc = dpapi::encrypt_token("unit-test-token").unwrap();
    assert!(!enc.contains("unit-test-token"));
    assert_eq!(dpapi::decrypt_token(&enc).unwrap(), "unit-test-token");

    let td = unique_temp("ludus_rust_core_");
    let home = td.join("home");
    let game = td.join("game");
    let remote = td.join("remote.git");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(game.join("saves")).unwrap();
    env::set_var("LUDUS_HOME", &home);
    env::remove_var("LUDUS_TOKEN");
    env::remove_var("MC_CLOUD_SAVE_TOKEN");

    make_world(&game, "Alpha", b"alpha-level");
    make_world(&game, "Beta", b"beta-level");
    make_world(&game, "新世界", b"unicode-level");
    let bare = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(
        bare.status.success(),
        "{}",
        String::from_utf8_lossy(&bare.stderr)
    );

    let svc = AppService;
    let cfg = svc
        .save_settings(
            &remote.to_string_lossy(),
            "main",
            &[game.to_string_lossy().to_string()],
            Some("test-token"),
        )
        .unwrap();
    assert!(cfg.token_enc.len() > 20);
    assert_eq!(config::get_token(&cfg).unwrap(), "test-token");
    assert_eq!(config::mask_token(&cfg), "<configured>");
    let raw_cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(home.join("config.json")).unwrap()).unwrap();
    for key in [
        "repo",
        "branch",
        "roots",
        "device_id",
        "token_enc",
        "auto_backup",
        "close_to_tray",
    ] {
        assert!(raw_cfg.get(key).is_some(), "missing config key {key}");
    }
    assert!(raw_cfg.get("token_enc").unwrap().as_str().unwrap() != "test-token");

    let worlds = svc.list_worlds(&cfg);
    let names: Vec<String> = worlds.iter().map(|w| w.name.clone()).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(
        names.contains(&"Alpha".to_string())
            && names.contains(&"Beta".to_string())
            && names.contains(&"新世界".to_string())
    );
    assert!(worlds.iter().all(|w| w.instance == "default"));
    let slug = scanner::root_slug(&game);
    assert!(worlds
        .iter()
        .any(|w| w.key == format!("{slug}/default/Alpha")));

    // Initial backup of all worlds.
    let res = svc.backup(&cfg, &worlds, false, true, None).unwrap();
    assert!(res.changed && res.worlds.len() == 3, "{res:?}");
    let commit_count_1: usize = git(&["rev-list", "--count", "HEAD"], &remote)
        .trim()
        .parse()
        .unwrap();
    assert_eq!(commit_count_1, 1);
    let state = svc.get_state();
    for w in &worlds {
        assert!(state
            .worlds
            .get(&w.key)
            .map(|s| !s.fingerprint.is_empty())
            .unwrap_or(false));
    }
    // session.lock must not be uploaded.
    let tree = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(!tree.contains("session.lock"), "{tree}");
    assert!(tree.contains("manifest.json"));
    let stored_level = git(
        &[
            "show",
            &format!("HEAD:worlds/{slug}/default/Alpha/level.dat"),
        ],
        &remote,
    );
    assert_eq!(stored_level, "alpha-level");

    // Unchanged backup creates no commit and skips touching the repository copy.
    let repo_alpha_level = home
        .join("repo")
        .join("worlds")
        .join(format!("{slug}/default/Alpha/level.dat"));
    let repo_mtime_before = fs::metadata(&repo_alpha_level).unwrap().modified().unwrap();
    let res2 = svc.backup(&cfg, &worlds, false, true, None).unwrap();
    assert!(!res2.changed);
    assert_eq!(
        fs::metadata(&repo_alpha_level).unwrap().modified().unwrap(),
        repo_mtime_before
    );
    let commit_count_2: usize = git(&["rev-list", "--count", "HEAD"], &remote)
        .trim()
        .parse()
        .unwrap();
    assert_eq!(commit_count_2, 1);
    assert!(svc
        .auto_backup_candidates(&worlds, &svc.get_state())
        .is_empty());

    // Local change -> one new auto-backup candidate -> one commit.
    let alpha = worlds.iter().find(|w| w.name == "Alpha").unwrap().clone();
    let beta = worlds.iter().find(|w| w.name == "Beta").unwrap().clone();
    fs::write(
        alpha.source.join("region").join("r.0.0.mca"),
        b"alpha-changed",
    )
    .unwrap();
    let candidates = svc.auto_backup_candidates(&svc.list_worlds(&cfg), &svc.get_state());
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].name, "Alpha");
    let res3 = svc.backup(&cfg, &candidates, false, true, None).unwrap();
    assert!(res3.changed);
    let commit_count_3: usize = git(&["rev-list", "--count", "HEAD"], &remote)
        .trim()
        .parse()
        .unwrap();
    assert_eq!(commit_count_3, 2);
    assert!(svc
        .auto_backup_candidates(&svc.list_worlds(&cfg), &svc.get_state())
        .is_empty());

    // Backing up one world must preserve manifest metadata for the others.
    let manifest: serde_json::Value =
        serde_json::from_str(&git(&["show", "HEAD:manifest.json"], &remote)).unwrap();
    assert!(manifest["worlds"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("/Beta")));
    assert!(manifest["worlds"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("/新世界")));

    // History contains the commits; restore snapshot to new directory, never overwrite.
    let hist = svc.history(&cfg, &alpha, 30).unwrap();
    assert!(hist.len() >= 2, "{hist:?}");
    let restore_copy = svc
        .restore(&cfg, &alpha, Some(&hist[0].sha), false, None)
        .unwrap();
    assert_eq!(restore_copy.action, "copy");
    let restored_path = PathBuf::from(&restore_copy.path);
    assert!(restored_path.exists() && !same_path(&restored_path, &alpha.source));
    assert_eq!(
        fs::read(restored_path.join("region").join("r.0.0.mca")).unwrap(),
        b"alpha-changed"
    );

    // Restore replace: old save is moved to a backup sibling, never deleted.
    // Skipped when the developer has Minecraft open on this machine (the product guard blocks it).
    if process::is_game_running().is_empty() {
        fs::write(
            alpha.source.join("region").join("r.0.0.mca"),
            b"alpha-latest-local",
        )
        .unwrap();
        let restore_replace = svc
            .restore(&cfg, &alpha, Some(&hist[0].sha), true, None)
            .unwrap();
        assert_eq!(restore_replace.action, "replace");
        let backup_path = PathBuf::from(restore_replace.backup.clone().unwrap());
        assert!(backup_path.is_dir());
        assert_eq!(
            fs::read(backup_path.join("region").join("r.0.0.mca")).unwrap(),
            b"alpha-latest-local"
        );
        assert_eq!(
            fs::read(alpha.source.join("region").join("r.0.0.mca")).unwrap(),
            b"alpha-changed"
        );
    } else {
        println!("skipping restore-replace assertion: Minecraft is currently running");
    }

    // Cloud list is independent of local saves; deleting local Beta still lists it.
    remove_tree(&beta.source);
    assert!(!beta.source.exists());
    let cloud = svc.list_cloud_worlds(&cfg, None).unwrap();
    assert_eq!(cloud.len(), 3, "{cloud:?}");
    let cloud_beta = cloud.iter().find(|c| c.name == "Beta").unwrap();
    assert!(!cloud_beta.local_exists);
    assert!(
        same_path(Path::new(&cloud_beta.target_parent), &game.join("saves")),
        "target_parent={} expected={}",
        cloud_beta.target_parent,
        game.join("saves").display()
    );
    assert!(!cloud_beta.last_backup_at.is_empty());
    assert!(!cloud_beta.last_commit.is_empty());
    let cloud_alpha = cloud.iter().find(|c| c.name == "Alpha").unwrap();
    assert!(cloud_alpha.local_exists);

    // Restore cloud-only Beta in place.
    let restored_cloud = svc.restore_cloud_world(&cfg, cloud_beta, None).unwrap();
    assert!(
        same_path(Path::new(&restored_cloud.path), &beta.source),
        "restored={} expected={}",
        restored_cloud.path,
        beta.source.display()
    );
    assert_eq!(
        fs::read(beta.source.join("level.dat")).unwrap(),
        b"beta-level"
    );
    assert!(!beta.source.join("session.lock").exists());

    // Existing local save must not be overwritten by cloud restore.
    fs::write(beta.source.join("marker.txt"), b"keep-me").unwrap();
    let cloud_beta2 = svc
        .list_cloud_worlds(&cfg, None)
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Beta")
        .unwrap();
    let restored_second = svc.restore_cloud_world(&cfg, &cloud_beta2, None).unwrap();
    assert!(
        !same_path(Path::new(&restored_second.path), &beta.source),
        "restored_second unexpectedly equals original: {} -> {}",
        restored_second.path,
        beta.source.display()
    );
    assert_eq!(
        fs::read(beta.source.join("marker.txt")).unwrap(),
        b"keep-me"
    );

    // Foreign remote update must block backup unless conflict copy requested.
    let other = td.join("other");
    let clone = Command::new("git")
        .args(["clone"])
        .arg(&remote)
        .arg(&other)
        .output()
        .unwrap();
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );
    fs::write(other.join("other.txt"), b"x").unwrap();
    git(&["add", "-A"], &other);
    git(
        &[
            "-c",
            "user.name=Other",
            "-c",
            "user.email=o@local",
            "commit",
            "-m",
            "other device",
        ],
        &other,
    );
    git(&["push"], &other);
    fs::write(alpha.source.join("local-new.txt"), b"local-data").unwrap();
    let worlds_now = svc.list_worlds(&cfg);
    let err = svc
        .backup(&cfg, &worlds_now, false, true, None)
        .unwrap_err();
    assert!(err.contains("远端仓库已被其他设备更新"), "{err}");
    let conflict = svc.backup(&cfg, &worlds_now, true, true, None).unwrap();
    assert!(conflict.conflict_copy);
    let tree2 = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(tree2.contains("conflicts/"), "{tree2}");

    // Delete cloud copy only: local files and other cloud metadata stay intact.
    let beta_now = worlds_now
        .iter()
        .find(|w| w.name == "Beta")
        .unwrap()
        .clone();
    let del = svc.delete_cloud_world(&cfg, &beta_now, None).unwrap();
    assert!(del.changed);
    assert!(
        beta_now.source.join("level.dat").is_file(),
        "local world must never be deleted"
    );
    assert!(!svc.get_state().worlds.contains_key(&beta_now.key));
    let tree3 = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(
        !tree3.contains(&format!("worlds/{slug}/default/Beta/")),
        "{tree3}"
    );
    let manifest3: serde_json::Value =
        serde_json::from_str(&git(&["show", "HEAD:manifest.json"], &remote)).unwrap();
    assert!(!manifest3["worlds"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("/Beta")));
    assert!(manifest3["worlds"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("/Alpha")));
    // Auto backup must not re-upload a cloud-deleted world.
    fs::write(beta_now.source.join("local-after-delete.txt"), b"x").unwrap();
    let cands_after = svc.auto_backup_candidates(&svc.list_worlds(&cfg), &svc.get_state());
    assert!(!cands_after.iter().any(|w| w.name == "Beta"));

    // Validation: auto backup interval.
    assert!(svc.set_auto_backup(true, 0).is_err());
    let cfg_auto = svc.set_auto_backup(true, 15).unwrap();
    assert!(cfg_auto.auto_backup.enabled && cfg_auto.auto_backup.interval_minutes == 15);
    let cfg_auto2 = svc.set_auto_backup(false, 30).unwrap();
    assert!(!cfg_auto2.auto_backup.enabled);
    assert!(!svc.set_close_to_tray(false).unwrap().close_to_tray);

    remove_tree(&td);
}

#[test]
fn content_fingerprint_and_incremental_copy() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_rust_scan_");
    let src = td.join("src");
    let dst = td.join("dst");
    fs::create_dir_all(src.join("region")).unwrap();
    fs::write(src.join("level.dat"), b"aaaa").unwrap();
    fs::write(src.join("region").join("r.0.0.mca"), b"region-bytes").unwrap();
    fs::write(src.join("session.lock"), b"lock").unwrap();

    let (count, size, modified, fp1) = scanner::world_scan(&src);
    assert_eq!(count, 2);
    assert!(size > 0.0);
    assert!(modified.is_some());
    assert!(fp1.starts_with("v3:"), "{fp1}");
    let legacy1 = scanner::legacy_metadata_fingerprint(&src);

    scanner::copy_world(&src, &dst).unwrap();
    assert_eq!(fs::read(dst.join("level.dat")).unwrap(), b"aaaa");
    assert!(!dst.join("session.lock").exists());
    let region_mtime_dst = fs::metadata(dst.join("region").join("r.0.0.mca"))
        .unwrap()
        .modified()
        .unwrap();
    let src_modified = fs::metadata(src.join("level.dat"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        fs::metadata(dst.join("level.dat"))
            .unwrap()
            .modified()
            .unwrap(),
        src_modified
    );

    // Same length and same mtime, different bytes: content fingerprint must detect it.
    fs::write(src.join("level.dat"), b"bbbb").unwrap();
    let file = fs::OpenOptions::new()
        .write(true)
        .open(src.join("level.dat"))
        .unwrap();
    file.set_modified(src_modified).unwrap();
    drop(file);
    let fp2 = scanner::world_fingerprint(&src);
    assert_ne!(fp1, fp2);
    assert_eq!(scanner::legacy_metadata_fingerprint(&src), legacy1);

    // Incremental copy: changed file is replaced even with identical mtime; unchanged files keep destination mtime.
    scanner::copy_world(&src, &dst).unwrap();
    assert_eq!(fs::read(dst.join("level.dat")).unwrap(), b"bbbb");
    assert_eq!(
        fs::metadata(dst.join("region").join("r.0.0.mca"))
            .unwrap()
            .modified()
            .unwrap(),
        region_mtime_dst
    );

    // Deleted source files are pruned from the mirror; new files appear.
    fs::remove_file(src.join("level.dat")).unwrap();
    fs::write(src.join("new.txt"), b"new").unwrap();
    scanner::copy_world(&src, &dst).unwrap();
    assert!(!dst.join("level.dat").exists());
    assert_eq!(fs::read(dst.join("new.txt")).unwrap(), b"new");
    assert!(!dst.join("session.lock").exists());
    remove_tree(&td);
}

#[test]
fn legacy_migration_and_history_prune() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_rust_prune_");
    let home = td.join("home");
    let game = td.join("game");
    let remote = td.join("remote.git");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(game.join("saves")).unwrap();
    env::set_var("LUDUS_HOME", &home);
    env::remove_var("LUDUS_TOKEN");
    env::remove_var("MC_CLOUD_SAVE_TOKEN");
    make_world(&game, "Alpha", b"alpha-level");
    let bare = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(bare.status.success());
    let svc = AppService;
    let cfg = svc
        .save_settings(
            &remote.to_string_lossy(),
            "main",
            &[game.to_string_lossy().to_string()],
            Some("test-token"),
        )
        .unwrap();
    let worlds = svc.list_worlds(&cfg);
    assert_eq!(worlds.len(), 1);
    svc.backup(&cfg, &worlds, false, true, None).unwrap();
    let state = svc.get_state();
    let fp = state
        .worlds
        .get(&worlds[0].key)
        .unwrap()
        .fingerprint
        .clone();
    assert!(fp.starts_with("v3:"), "{fp}");

    // Simulate a 0.4.x state fingerprint: migration should not flag a backup.
    let mut legacy_state = state.clone();
    legacy_state
        .worlds
        .get_mut(&worlds[0].key)
        .unwrap()
        .fingerprint = scanner::legacy_metadata_fingerprint(&worlds[0].source);
    config::save_state(&legacy_state).unwrap();
    let scans = svc.scan_worlds(&cfg);
    let mut migrated_state = svc.get_state();
    assert!(svc.migrate_fingerprints(&mut migrated_state, &scans));
    assert!(migrated_state
        .worlds
        .get(&worlds[0].key)
        .unwrap()
        .fingerprint
        .starts_with("v3:"));
    assert!(svc
        .auto_backup_candidates_from_scans(&scans, &migrated_state)
        .is_empty());
    config::save_state(&migrated_state).unwrap();

    // Create more snapshots, then prune to the newest 2.
    for i in 0..4 {
        fs::write(
            worlds[0].source.join("region").join("r.0.0.mca"),
            format!("snapshot-{i}"),
        )
        .unwrap();
        svc.backup(&cfg, &worlds, false, true, None).unwrap();
    }
    let commits_before: usize = git(&["rev-list", "--count", "HEAD"], &remote)
        .trim()
        .parse()
        .unwrap();
    assert_eq!(commits_before, 5);
    let head_before = git(&["rev-parse", "HEAD"], &remote).trim().to_string();
    let tree_before = git(&["rev-parse", "HEAD^{tree}"], &remote)
        .trim()
        .to_string();
    let pruned = svc.prune_history(&cfg, 2, None).unwrap();
    assert_eq!(pruned.removed, 3);
    assert_eq!(pruned.kept, 2);
    assert_ne!(pruned.new_head, head_before);
    assert_eq!(git(&["rev-list", "--count", "HEAD"], &remote).trim(), "2");
    assert_eq!(
        git(&["rev-parse", "HEAD^{tree}"], &remote).trim(),
        tree_before
    );
    assert_eq!(git(&["rev-parse", "HEAD"], &remote).trim(), pruned.new_head);
    assert_eq!(
        svc.get_state().last_remote_commit.as_deref(),
        Some(pruned.new_head.as_str())
    );
    let hist = svc.history(&cfg, &worlds[0], 10).unwrap();
    assert_eq!(hist.len(), 2);
    // New backups continue to work after pruning.
    fs::write(
        worlds[0].source.join("region").join("r.0.0.mca"),
        b"after-prune",
    )
    .unwrap();
    let scans_after = svc.scan_worlds(&cfg);
    let state_after = svc.get_state();
    let cands = svc.auto_backup_candidates_from_scans(&scans_after, &state_after);
    assert_eq!(cands.len(), 1);
    let res = svc.backup(&cfg, &cands, false, true, None).unwrap();
    assert!(res.changed);
    assert_eq!(git(&["rev-list", "--count", "HEAD"], &remote).trim(), "3");
    remove_tree(&td);
}

#[test]
fn scan_cache_reuses_hashes_and_deep_check_catches_metadata_preserving_changes() {
    let td = unique_temp("ludus_rust_cache_");
    let src = td.join("world");
    fs::create_dir_all(src.join("region")).unwrap();
    fs::write(src.join("level.dat"), b"aaaa").unwrap();
    fs::write(src.join("region").join("r.0.0.mca"), b"region-bytes").unwrap();
    let mut entry = CachedWorld::default();
    let first = scanner::scan_world_cached(&src, &mut entry, false);
    assert!(first.deep, "first scan must read every file");
    assert!(
        first.fingerprint.starts_with("v3:"),
        "{}",
        first.fingerprint
    );
    assert_eq!(first.files.len(), 2);
    let second = scanner::scan_world_cached(&src, &mut entry, false);
    assert!(!second.deep, "second scan should reuse cached hashes");
    assert_eq!(first.fingerprint, second.fingerprint);

    // Content changes that keep both size and mtime are intentionally invisible to the
    // stat cache; the 24h deep re-read or a forced deep scan must catch them.
    let level = src.join("level.dat");
    let mtime = fs::metadata(&level).unwrap().modified().unwrap();
    fs::write(&level, b"bbbb").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&level)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let cached = scanner::scan_world_cached(&src, &mut entry, false);
    assert_eq!(cached.fingerprint, first.fingerprint);
    let deep = scanner::scan_world_cached(&src, &mut entry, true);
    assert!(deep.deep);
    assert_ne!(deep.fingerprint, first.fingerprint);
    let before = first.files.iter().find(|f| f.path == "level.dat").unwrap();
    let after = deep.files.iter().find(|f| f.path == "level.dat").unwrap();
    assert_ne!(before.sha256, after.sha256);
    remove_tree(&td);
}

fn local_epoch(y: i32, m: u32, d: u32, h: u32) -> i64 {
    Local
        .with_ymd_and_hms(y, m, d, h, 0, 0)
        .single()
        .unwrap()
        .timestamp()
}

fn rcommit(sha: &str, epoch: i64, protected: bool) -> RetentionCommit {
    RetentionCommit {
        sha: sha.to_string(),
        epoch,
        protected,
    }
}

#[test]
fn retention_policies_and_protection() {
    let now = local_epoch(2026, 6, 15, 12);
    let commits = vec![
        rcommit("c1", local_epoch(2026, 6, 15, 10), false),
        rcommit("c2", local_epoch(2026, 6, 15, 9), false),
        rcommit("c3", local_epoch(2026, 6, 14, 10), false),
        rcommit("c4", local_epoch(2026, 6, 10, 10), false),
        rcommit("c5", local_epoch(2026, 6, 3, 10), false),
        rcommit("c6", local_epoch(2026, 5, 20, 10), false),
        rcommit("c7", local_epoch(2026, 5, 1, 10), false),
        rcommit("c8", local_epoch(2026, 4, 20, 10), true),
        rcommit("c9", local_epoch(2026, 4, 19, 10), false),
    ];
    let fixed = RetentionPolicy {
        mode: RetentionMode::Fixed,
        keep: 2,
        ..Default::default()
    };
    let plan = retention::plan(&commits, &fixed, now);
    assert_eq!(
        plan.keep,
        vec![true, true, false, false, false, false, false, true, false]
    );
    assert_eq!(plan.removed.len(), 6);
    assert_eq!(plan.protected_kept, 1);

    let daily = RetentionPolicy {
        mode: RetentionMode::Daily,
        keep: 2,
        ..Default::default()
    };
    let plan = retention::plan(&commits, &daily, now);
    // Within the last 2 days everything is kept; for older days only the newest per day.
    assert_eq!(
        plan.keep,
        vec![true, true, true, true, true, true, true, true, true]
    );

    let gfs = RetentionPolicy {
        mode: RetentionMode::Gfs,
        keep: 20,
        daily: 2,
        weekly: 2,
        monthly: 2,
    };
    let plan = retention::plan(&commits, &gfs, now);
    // today x2, yesterday (daily), previous ISO week newest (c4), previous month newest (c6),
    // protected c8; c5/c7/c9 are superseded.
    assert_eq!(
        plan.keep,
        vec![true, true, true, false, true, true, false, true, false]
    );

    let all = RetentionPolicy {
        mode: RetentionMode::All,
        ..Default::default()
    };
    let plan = retention::plan(&commits, &all, now);
    assert!(plan.keep.iter().all(|k| *k));
    assert_eq!(plan.removed.len(), 0);
}

#[test]
fn generic_remotes_and_auth_scope() {
    assert_eq!(
        resolve_remote("owner/repo").unwrap(),
        "https://github.com/owner/repo.git"
    );
    for url in [
        "https://gitlab.com/a/b.git",
        "http://gitea.local/a/b.git",
        "ssh://git@example.com/a/b.git",
        "git@github.com:owner/repo.git",
        "git@gitlab.com:a/b.git",
        "file:///tmp/repo.git",
    ] {
        assert_eq!(resolve_remote(url).unwrap(), url);
    }
    assert!(is_github_remote("https://github.com/a/b.git"));
    assert!(is_github_remote("git@github.com:a/b.git"));
    assert!(!is_github_remote("https://gitlab.com/a/b.git"));
    assert!(!is_github_remote("git@example.com:a/b.git"));
    assert!(explain_git_error("fatal: Authentication failed for 'https://x'").contains("认证失败"));
    assert!(explain_git_error("fatal: repository not found").contains("仓库不存在"));
    assert!(explain_git_error("fatal: unable to access: Could not resolve host").contains("网络"));

    let td = unique_temp("ludus_rust_lock_");
    let world = td.join("world");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();
    fs::write(world.join("session.lock"), b"").unwrap();
    // An unlocked session.lock must not be reported as in use by the probe itself.
    assert!(!lockprobe::world_in_use(&world));
    remove_tree(&td);
}

#[test]
fn verification_protection_and_policy_prune() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_rust_verify_");
    let home = td.join("home");
    let game = td.join("game");
    let remote = td.join("remote.git");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(game.join("saves")).unwrap();
    env::set_var("LUDUS_HOME", &home);
    env::remove_var("LUDUS_TOKEN");
    env::remove_var("MC_CLOUD_SAVE_TOKEN");
    make_world(&game, "Alpha", b"alpha-level");
    let bare = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(bare.status.success());
    let svc = AppService;
    let cfg = svc
        .save_settings(
            &remote.to_string_lossy(),
            "main",
            &[game.to_string_lossy().to_string()],
            Some("test-token"),
        )
        .unwrap();
    let worlds = svc.list_worlds(&cfg);
    assert_eq!(worlds.len(), 1);
    let world = worlds[0].clone();
    svc.backup(&cfg, &worlds, false, true, None).unwrap();
    let tree = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(tree.contains(".ludus/manifests/"), "{tree}");
    let report = svc.verify_backup(&cfg, Some(&world), None, None).unwrap();
    assert!(report.ok(), "{report:?}");
    assert_eq!(report.manifests_checked, 1);
    assert!(report.files_checked >= 2, "{report:?}");

    for i in 0..4 {
        fs::write(
            world.source.join("region").join("r.0.0.mca"),
            format!("snapshot-{i}"),
        )
        .unwrap();
        svc.backup(&cfg, &worlds, false, true, None).unwrap();
    }
    assert_eq!(git(&["rev-list", "--count", "HEAD"], &remote).trim(), "5");
    let hist = svc.history(&cfg, &world, 10).unwrap();
    assert_eq!(hist.len(), 5);
    let oldest = hist.last().unwrap().clone();
    svc.set_snapshot_meta(&oldest.sha, "keep this one", true)
        .unwrap();
    let policy = RetentionPolicy {
        mode: RetentionMode::Fixed,
        keep: 2,
        ..Default::default()
    };
    let preview = svc.preview_prune(&cfg, &policy, None).unwrap();
    assert!(preview.dry_run);
    assert_eq!(preview.removed, 2, "{preview:?}");
    assert_eq!(preview.kept, 3);
    assert_eq!(git(&["rev-list", "--count", "HEAD"], &remote).trim(), "5");

    let pruned = svc.prune_history_policy(&cfg, &policy, None).unwrap();
    assert_eq!(pruned.removed, 2);
    assert_eq!(pruned.kept, 3);
    assert_eq!(git(&["rev-list", "--count", "HEAD"], &remote).trim(), "3");
    let hist_after = svc.history(&cfg, &world, 10).unwrap();
    assert_eq!(hist_after.len(), 3);
    let protected = hist_after
        .iter()
        .find(|s| s.protected)
        .expect("protected snapshot must survive the rewrite");
    assert_eq!(protected.note, "keep this one");
    let report_after = svc.verify_backup(&cfg, None, None, None).unwrap();
    assert!(report_after.ok(), "{report_after:?}");
    svc.run_gc(&cfg, None).unwrap();
    let all = RetentionPolicy {
        mode: RetentionMode::All,
        ..Default::default()
    };
    assert_eq!(svc.preview_prune(&cfg, &all, None).unwrap().removed, 0);
    remove_tree(&td);
}

#[test]
fn snapshot_diff_and_diagnostics_redaction() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_rust_p1_");
    let home = td.join("home");
    let game = td.join("game");
    let remote = td.join("remote.git");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(game.join("saves")).unwrap();
    env::set_var("LUDUS_HOME", &home);
    env::remove_var("LUDUS_TOKEN");
    env::remove_var("MC_CLOUD_SAVE_TOKEN");
    make_world(&game, "Alpha", b"alpha-level");
    let bare = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(bare.status.success());
    let token = "ghp_unit_test_secret_token_123456";
    let svc = AppService;
    let cfg = svc
        .save_settings(
            &remote.to_string_lossy(),
            "main",
            &[game.to_string_lossy().to_string()],
            Some(token),
        )
        .unwrap();
    let worlds = svc.list_worlds(&cfg);
    assert_eq!(worlds.len(), 1);
    let world = worlds[0].clone();
    svc.backup(&cfg, &worlds, false, true, None).unwrap();
    fs::write(
        world.source.join("region").join("r.0.0.mca"),
        b"changed-region",
    )
    .unwrap();
    svc.backup(&cfg, &worlds, false, true, None).unwrap();
    let hist = svc.history(&cfg, &world, 10).unwrap();
    assert_eq!(hist.len(), 2);
    let diff = svc
        .snapshot_diff(&cfg, &world, &hist[1].sha, &hist[0].sha)
        .unwrap();
    assert!(
        diff.iter()
            .any(|e| e.path == "region/r.0.0.mca" && e.status == "修改"),
        "{diff:?}"
    );
    assert!(
        diff.iter()
            .all(|e| !e.path.contains("manifest") && !e.path.starts_with(".ludus")),
        "{diff:?}"
    );

    ludus::logging::info(
        "test.secret",
        &format!(
            "secret-root:{}|secret-repo:{}|secret-token:{}",
            game.display(),
            remote.display(),
            token
        ),
    );
    let path = svc.export_diagnostics().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains(token));
    assert!(!text.contains("ghp_unit"));
    assert!(text.contains("secret-root:<已隐藏>|secret-repo:<已隐藏>|secret-token:<已隐藏>"));
    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(report["config"]["repo"], "<已隐藏>");
    assert_eq!(report["config"]["roots"][0], "<已隐藏>");
    assert_eq!(report["config"]["token_enc"], "<已隐藏>");
    assert_eq!(report["worlds"][0]["label"], "world-1");
    assert!(report["worlds"][0].get("name").is_none());
    remove_tree(&td);
}

#[test]
fn cli_status_json_and_usage_errors() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_cli_unit_");
    let home = td.join("home");
    fs::create_dir_all(&home).unwrap();
    env::set_var("LUDUS_HOME", &home);
    let cfg =
        serde_json::json!({"repo": "", "branch": "main", "roots": [], "device_id": "clitest"});
    fs::write(
        home.join("config.json"),
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ludus-cli"))
        .args(["--json", "status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["version"], config::app_version());
    let bad = Command::new(env!("CARGO_BIN_EXE_ludus-cli"))
        .args(["--json", "backup", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(value["ok"], false);
    remove_tree(&td);
}

#[test]
fn cancellation_stops_before_mutation_and_can_be_cleared() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let td = unique_temp("ludus_cancel_");
    let home = td.join("home");
    let game = td.join("game");
    let remote = td.join("remote.git");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(game.join("saves")).unwrap();
    env::set_var("LUDUS_HOME", &home);
    env::remove_var("LUDUS_TOKEN");
    env::remove_var("MC_CLOUD_SAVE_TOKEN");
    make_world(&game, "Alpha", b"alpha-level");
    let bare = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(bare.status.success());
    let svc = AppService;
    let cfg = svc
        .save_settings(
            &remote.to_string_lossy(),
            "main",
            &[game.to_string_lossy().to_string()],
            Some("test-token"),
        )
        .unwrap();
    let worlds = svc.list_worlds(&cfg);
    assert_eq!(worlds.len(), 1);
    assert!(cancel::check().is_ok(), "no token means no cancellation");
    let flag = Arc::new(AtomicBool::new(true));
    let _scope = cancel::enter(flag.clone());
    let err = svc.backup(&cfg, &worlds, false, true, None).unwrap_err();
    assert_eq!(err, cancel::CANCELLED);
    let refs = Command::new("git")
        .arg("for-each-ref")
        .arg(&remote)
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(String::from_utf8_lossy(&refs.stdout).trim().is_empty());
    // A cancelled copy stops at its first entry and leaves the destination empty.
    let src = td.join("cancel_src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("level.dat"), b"level").unwrap();
    let dst = td.join("cancel_dst");
    assert_eq!(
        scanner::copy_world(&src, &dst).unwrap_err(),
        cancel::CANCELLED
    );
    assert!(!dst.join("level.dat").exists());
    // Clearing the flag lets the same scope continue and complete the backup.
    flag.store(false, Ordering::Relaxed);
    assert!(cancel::check().is_ok());
    let result = svc.backup(&cfg, &worlds, false, true, None).unwrap();
    assert!(result.changed);
    drop(_scope);
    remove_tree(&td);
}
