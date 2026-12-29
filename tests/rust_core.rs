use ludus::config;
use ludus::dpapi;
use ludus::scanner;
use ludus::service::AppService;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_temp(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&path).unwrap();
    path
}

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
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}

fn git(args: &[&str], cwd: &Path) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn make_world(game: &Path, name: &str, payload: &[u8]) {
    let dir = game.join("saves").join(name);
    fs::create_dir_all(dir.join("region")).unwrap();
    fs::write(dir.join("level.dat"), payload).unwrap();
    fs::write(dir.join("region").join("r.0.0.mca"), b"region-bytes".repeat(16)).unwrap();
    fs::write(dir.join("session.lock"), b"lock-must-be-excluded").unwrap();
}

#[test]
fn compatibility_and_core_flow() {
    // Key hash must match the Python baseline (0.3.1) for the real root.
    assert_eq!(scanner::root_slug(Path::new(r"D:\GAME\MC\.minecraft")), "minecraft_46d75e");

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
    assert!(bare.status.success(), "{}", String::from_utf8_lossy(&bare.stderr));

    let svc = AppService::default();
    let cfg = svc
        .save_settings(&remote.to_string_lossy(), "main", &[game.to_string_lossy().to_string()], Some("test-token"))
        .unwrap();
    assert!(cfg.token_enc.len() > 20);
    assert_eq!(config::get_token(&cfg).unwrap(), "test-token");
    assert_eq!(config::mask_token(&cfg), "<configured>");
    let raw_cfg: serde_json::Value = serde_json::from_str(&fs::read_to_string(home.join("config.json")).unwrap()).unwrap();
    for key in ["repo", "branch", "roots", "device_id", "token_enc", "auto_backup", "close_to_tray"] {
        assert!(raw_cfg.get(key).is_some(), "missing config key {key}");
    }
    assert!(raw_cfg.get("token_enc").unwrap().as_str().unwrap() != "test-token");

    let worlds = svc.list_worlds(&cfg);
    let names: Vec<String> = worlds.iter().map(|w| w.name.clone()).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&"Alpha".to_string()) && names.contains(&"Beta".to_string()) && names.contains(&"新世界".to_string()));
    assert!(worlds.iter().all(|w| w.instance == "default"));
    let slug = scanner::root_slug(&game);
    assert!(worlds.iter().any(|w| w.key == format!("{slug}/default/Alpha")));

    // Initial backup of all worlds.
    let res = svc.backup(&cfg, &worlds, false, true, None).unwrap();
    assert!(res.changed && res.worlds.len() == 3, "{res:?}");
    let commit_count_1: usize = git(&["rev-list", "--count", "HEAD"], &remote).trim().parse().unwrap();
    assert_eq!(commit_count_1, 1);
    let state = svc.get_state();
    for w in &worlds {
        assert!(state.worlds.get(&w.key).map(|s| !s.fingerprint.is_empty()).unwrap_or(false));
    }
    // session.lock must not be uploaded.
    let tree = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(!tree.contains("session.lock"), "{tree}");
    assert!(tree.contains("manifest.json"));
    let stored_level = git(&["show", &format!("HEAD:worlds/{slug}/default/Alpha/level.dat")], &remote);
    assert_eq!(stored_level, "alpha-level");

    // Unchanged backup creates no commit, and resets fingerprint if needed.
    let res2 = svc.backup(&cfg, &worlds, false, true, None).unwrap();
    assert!(!res2.changed);
    let commit_count_2: usize = git(&["rev-list", "--count", "HEAD"], &remote).trim().parse().unwrap();
    assert_eq!(commit_count_2, 1);
    assert!(svc.auto_backup_candidates(&worlds, &svc.get_state()).is_empty());

    // Local change -> one new auto-backup candidate -> one commit.
    let alpha = worlds.iter().find(|w| w.name == "Alpha").unwrap().clone();
    let beta = worlds.iter().find(|w| w.name == "Beta").unwrap().clone();
    fs::write(alpha.source.join("region").join("r.0.0.mca"), b"alpha-changed").unwrap();
    let candidates = svc.auto_backup_candidates(&svc.list_worlds(&cfg), &svc.get_state());
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].name, "Alpha");
    let res3 = svc.backup(&cfg, &candidates, false, false, None).unwrap();
    assert!(res3.changed);
    let commit_count_3: usize = git(&["rev-list", "--count", "HEAD"], &remote).trim().parse().unwrap();
    assert_eq!(commit_count_3, 2);
    assert!(svc.auto_backup_candidates(&svc.list_worlds(&cfg), &svc.get_state()).is_empty());

    // Backing up one world must preserve manifest metadata for the others.
    let manifest: serde_json::Value = serde_json::from_str(&git(&["show", "HEAD:manifest.json"], &remote)).unwrap();
    assert!(manifest["worlds"].as_object().unwrap().keys().any(|k| k.ends_with("/Beta")));
    assert!(manifest["worlds"].as_object().unwrap().keys().any(|k| k.ends_with("/新世界")));

    // History contains the commits; restore snapshot to new directory, never overwrite.
    let hist = svc.history(&cfg, &alpha, 30).unwrap();
    assert!(hist.len() >= 2, "{hist:?}");
    let restore_copy = svc.restore(&cfg, &alpha, Some(&hist[0].sha), false, None).unwrap();
    assert_eq!(restore_copy.action, "copy");
    let restored_path = PathBuf::from(&restore_copy.path);
    assert!(restored_path.exists() && restored_path != alpha.source);
    assert_eq!(fs::read(restored_path.join("region").join("r.0.0.mca")).unwrap(), b"alpha-changed");

    // Restore replace: old save is moved to a backup sibling, never deleted.
    fs::write(alpha.source.join("region").join("r.0.0.mca"), b"alpha-latest-local").unwrap();
    let restore_replace = svc.restore(&cfg, &alpha, Some(&hist[0].sha), true, None).unwrap();
    assert_eq!(restore_replace.action, "replace");
    let backup_path = PathBuf::from(restore_replace.backup.clone().unwrap());
    assert!(backup_path.is_dir());
    assert_eq!(fs::read(backup_path.join("region").join("r.0.0.mca")).unwrap(), b"alpha-latest-local");
    assert_eq!(fs::read(alpha.source.join("region").join("r.0.0.mca")).unwrap(), b"alpha-changed");

    // Cloud list is independent of local saves; deleting local Beta still lists it.
    remove_tree(&beta.source);
    assert!(!beta.source.exists());
    let cloud = svc.list_cloud_worlds(&cfg, None).unwrap();
    assert_eq!(cloud.len(), 3, "{cloud:?}");
    let cloud_beta = cloud.iter().find(|c| c.name == "Beta").unwrap();
    assert!(!cloud_beta.local_exists);
    assert_eq!(PathBuf::from(&cloud_beta.target_parent), game.join("saves"));
    assert!(!cloud_beta.last_backup_at.is_empty());
    assert!(!cloud_beta.last_commit.is_empty());
    let cloud_alpha = cloud.iter().find(|c| c.name == "Alpha").unwrap();
    assert!(cloud_alpha.local_exists);

    // Restore cloud-only Beta in place.
    let restored_cloud = svc.restore_cloud_world(&cfg, cloud_beta, None).unwrap();
    assert_eq!(PathBuf::from(&restored_cloud.path), beta.source);
    assert_eq!(fs::read(beta.source.join("level.dat")).unwrap(), b"beta-level");
    assert!(!beta.source.join("session.lock").exists());

    // Existing local save must not be overwritten by cloud restore.
    fs::write(beta.source.join("marker.txt"), b"keep-me").unwrap();
    let cloud_beta2 = svc.list_cloud_worlds(&cfg, None).unwrap().into_iter().find(|c| c.name == "Beta").unwrap();
    let restored_second = svc.restore_cloud_world(&cfg, &cloud_beta2, None).unwrap();
    assert_ne!(PathBuf::from(&restored_second.path), beta.source);
    assert_eq!(fs::read(beta.source.join("marker.txt")).unwrap(), b"keep-me");

    // Foreign remote update must block backup unless conflict copy requested.
    let other = td.join("other");
    let clone = Command::new("git").args(["clone"]).arg(&remote).arg(&other).output().unwrap();
    assert!(clone.status.success(), "{}", String::from_utf8_lossy(&clone.stderr));
    fs::write(other.join("other.txt"), b"x").unwrap();
    git(&["add", "-A"], &other);
    git(&["-c", "user.name=Other", "-c", "user.email=o@local", "commit", "-m", "other device"], &other);
    git(&["push"], &other);
    fs::write(alpha.source.join("local-new.txt"), b"local-data").unwrap();
    let worlds_now = svc.list_worlds(&cfg);
    let err = svc.backup(&cfg, &worlds_now, false, true, None).unwrap_err();
    assert!(err.contains("远端仓库已被其他设备更新"), "{err}");
    let conflict = svc.backup(&cfg, &worlds_now, true, true, None).unwrap();
    assert!(conflict.conflict_copy);
    let tree2 = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(tree2.contains("conflicts/"), "{tree2}");

    // Delete cloud copy only: local files and other cloud metadata stay intact.
    let beta_now = worlds_now.iter().find(|w| w.name == "Beta").unwrap().clone();
    let del = svc.delete_cloud_world(&cfg, &beta_now, None).unwrap();
    assert!(del.changed);
    assert!(beta_now.source.join("level.dat").is_file(), "local world must never be deleted");
    assert!(!svc.get_state().worlds.contains_key(&beta_now.key));
    let tree3 = git(&["ls-tree", "-r", "--name-only", "HEAD"], &remote);
    assert!(!tree3.contains(&format!("worlds/{slug}/default/Beta/")), "{tree3}");
    let manifest3: serde_json::Value = serde_json::from_str(&git(&["show", "HEAD:manifest.json"], &remote)).unwrap();
    assert!(!manifest3["worlds"].as_object().unwrap().keys().any(|k| k.ends_with("/Beta")));
    assert!(manifest3["worlds"].as_object().unwrap().keys().any(|k| k.ends_with("/Alpha")));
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
    assert_eq!(svc.set_close_to_tray(false).unwrap().close_to_tray, false);

    remove_tree(&td);
}
