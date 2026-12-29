use crate::model::{WorldInfo, EXCLUDE_DIRS, EXCLUDE_FILES};
use sha1::{Digest, Sha1};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", rest))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return strip_verbatim(&canon);
    }
    match std::path::absolute(path) {
        Ok(abs) => strip_verbatim(&abs),
        Err(_) => path.to_path_buf(),
    }
}

pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == ' ' || c == '.');
    if trimmed.is_empty() { "unnamed".to_string() } else { trimmed.to_string() }
}

pub fn root_slug(root: &Path) -> String {
    let resolved = resolve_path(root);
    let name = resolved
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let lowered = resolved.to_string_lossy().to_lowercase();
    let mut hasher = Sha1::new();
    hasher.update(lowered.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}_{}", sanitize(&name), &hex[..6])
}

pub fn default_roots() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(appdata) = env::var("APPDATA") {
        candidates.push(PathBuf::from(appdata).join(".minecraft"));
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        candidates.push(PathBuf::from(profile).join(".minecraft"));
    }
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join(".minecraft"));
        candidates.push(cwd);
    }
    let mut result: Vec<PathBuf> = Vec::new();
    for p in candidates {
        if p.is_dir() {
            let resolved = resolve_path(&p);
            if !result.iter().any(|r| paths_equal(r, &resolved)) {
                result.push(resolved);
            }
        }
    }
    result
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

pub fn root_for_key(roots: &[PathBuf], key: &str) -> PathBuf {
    let prefix = key.split('/').next().unwrap_or_default();
    for root in roots {
        let resolved = resolve_path(root);
        if root_slug(&resolved) == prefix {
            return resolved;
        }
    }
    roots
        .first()
        .map(|r| resolve_path(r))
        .unwrap_or_else(|| env::current_dir().unwrap_or_default())
}

pub fn restore_parent(roots: &[PathBuf], key: &str, instance: &str) -> PathBuf {
    let root = root_for_key(roots, key);
    if !instance.is_empty() && instance != "default" {
        let candidates = [
            root.join("versions").join(instance).join("saves"),
            root.join("instances").join(instance).join(".minecraft").join("saves"),
            root.join("instances").join(instance).join("saves"),
        ];
        for candidate in candidates {
            if candidate.parent().map(|p| p.is_dir()).unwrap_or(false) {
                return candidate;
            }
        }
    }
    root.join("saves")
}

fn read_dir_sorted(dir: &Path) -> Vec<PathBuf> {
    let mut result: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|entry| entry.path())).collect(),
        Err(_) => Vec::new(),
    };
    result.sort_by(|a, b| {
        let an = a.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        let bn = b.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        an.cmp(&bn)
    });
    result
}

fn candidate_world_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let mut patterns: Vec<(String, PathBuf)> = vec![
        ("default".to_string(), root.join("saves")),
        ("default".to_string(), root.join("minecraftWorlds")),
    ];
    let versions = root.join("versions");
    if versions.is_dir() {
        for version in read_dir_sorted(&versions) {
            if version.is_dir() {
                let name = version.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                patterns.push((sanitize(&name), version.join("saves")));
            }
        }
    }
    let instances = root.join("instances");
    if instances.is_dir() {
        for inst in read_dir_sorted(&instances) {
            if inst.is_dir() {
                let name = inst.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let clean = sanitize(&name);
                patterns.push((clean.clone(), inst.join(".minecraft").join("saves")));
                patterns.push((clean, inst.join("saves")));
            }
        }
    }
    patterns
}

pub fn discover_worlds(roots: &[PathBuf]) -> Vec<WorldInfo> {
    let mut found: Vec<WorldInfo> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in roots {
        let root = resolve_path(raw);
        if !root.is_dir() {
            continue;
        }
        let slug = root_slug(&root);
        for (instance, saves_dir) in candidate_world_dirs(&root) {
            if !saves_dir.is_dir() {
                continue;
            }
            for world_dir in read_dir_sorted(&saves_dir) {
                let name_os = world_dir.file_name();
                let name = name_os.map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                if !world_dir.is_dir() {
                    continue;
                }
                let resolved = resolve_path(&world_dir);
                let seen_key = resolved.to_string_lossy().to_lowercase();
                if seen.contains(&seen_key) {
                    continue;
                }
                if !world_dir.join("level.dat").is_file() {
                    continue;
                }
                seen.push(seen_key);
                let key = format!("{}/{}/{}", slug, instance, sanitize(&name));
                found.push(WorldInfo {
                    key,
                    name,
                    instance: instance.clone(),
                    source: resolved,
                    root: root.clone(),
                });
            }
        }
    }
    found.sort_by(|a, b| a.key.cmp(&b.key));
    found
}

pub fn iter_world_files(world_dir: &Path) -> Vec<PathBuf> {
    let mut result: Vec<PathBuf> = Vec::new();
    let mut stack = vec![world_dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let rd = match fs::read_dir(&folder) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if !EXCLUDE_DIRS.contains(&name.as_str()) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() && !EXCLUDE_FILES.contains(&name.as_str()) {
                result.push(entry.path());
            }
        }
    }
    result.sort();
    result
}

pub fn world_stats(world_dir: &Path) -> (u64, f64) {
    let mut count: u64 = 0;
    let mut total: u64 = 0;
    let mut stack = vec![world_dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let rd = match fs::read_dir(&folder) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if !EXCLUDE_DIRS.contains(&name.as_str()) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() && !EXCLUDE_FILES.contains(&name.as_str()) {
                if let Ok(md) = entry.metadata() {
                    count += 1;
                    total += md.len();
                }
            }
        }
    }
    (count, total as f64 / (1024.0 * 1024.0))
}

/// Latest modification time of non-excluded files in the world folder
/// (falls back to the folder mtime when no files are found).
pub fn world_modified(world_dir: &Path) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let mut stack = vec![world_dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(rd) = fs::read_dir(&folder) else { continue };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if !EXCLUDE_DIRS.contains(&name.as_str()) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() && !EXCLUDE_FILES.contains(&name.as_str()) {
                if let Ok(md) = entry.metadata() {
                    if let Ok(modified) = md.modified() {
                        if newest.map_or(true, |current| modified > current) {
                            newest = Some(modified);
                        }
                    }
                }
            }
        }
    }
    newest.or_else(|| fs::metadata(world_dir).ok().and_then(|md| md.modified().ok()))
}

fn mtime_ns(md: &fs::Metadata) -> Option<i128> {
    let modified = md.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => Some(d.as_nanos() as i128),
        Err(e) => Some(-(e.duration().as_nanos() as i128)),
    }
}

pub fn world_fingerprint(world_dir: &Path) -> String {
    let mut count: u64 = 0;
    let mut total: u64 = 0;
    let mut newest: i128 = 0;
    let mut mtime_sum: i128 = 0;
    let mut stack = vec![world_dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let rd = match fs::read_dir(&folder) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if !EXCLUDE_DIRS.contains(&name.as_str()) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() && !EXCLUDE_FILES.contains(&name.as_str()) {
                if let Ok(md) = entry.metadata() {
                    count += 1;
                    total += md.len();
                    if let Some(mt) = mtime_ns(&md) {
                        mtime_sum += mt;
                        if mt > newest { newest = mt; }
                    }
                }
            }
        }
    }
    format!("{count}:{total}:{newest}:{mtime_sum}")
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 {}：{e}", dst.display()))?;
    let rd = fs::read_dir(src).map_err(|e| format!("读取目录失败 {}：{e}", src.display()))?;
    for entry in rd {
        let entry = match entry { Ok(e) => e, Err(_) => continue };
        let ft = match entry.file_type() { Ok(f) => f, Err(_) => continue };
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_all(&sp, &dp)?;
        } else if ft.is_file() {
            fs::copy(&sp, &dp).map_err(|e| format!("复制文件失败 {}：{e}", sp.display()))?;
        }
    }
    Ok(())
}

fn copy_world_recursive(src: &Path, dst: &Path, count: &mut u64, total: &mut u64) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 {}：{e}", dst.display()))?;
    let rd = fs::read_dir(src).map_err(|e| format!("读取目录失败 {}：{e}", src.display()))?;
    for entry in rd {
        let entry = match entry { Ok(e) => e, Err(_) => continue };
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_lowercase();
        let ft = match entry.file_type() { Ok(f) => f, Err(_) => continue };
        let sp = entry.path();
        let dp = dst.join(&name);
        if ft.is_dir() {
            if EXCLUDE_DIRS.contains(&lower.as_str()) { continue; }
            copy_world_recursive(&sp, &dp, count, total)?;
        } else if ft.is_file() {
            if EXCLUDE_FILES.contains(&lower.as_str()) { continue; }
            fs::copy(&sp, &dp).map_err(|e| format!("复制文件失败 {}：{e}", sp.display()))?;
            if let Ok(md) = entry.metadata() {
                *count += 1;
                *total += md.len();
            }
        }
    }
    Ok(())
}

pub fn copy_world(src: &Path, dest: &Path) -> Result<(u64, u64), String> {
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| format!("清理旧副本失败 {}：{e}", dest.display()))?;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败：{e}"))?;
    }
    let mut count = 0u64;
    let mut total = 0u64;
    copy_world_recursive(src, dest, &mut count, &mut total)?;
    Ok((count, total))
}

pub fn move_dir(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败：{e}"))?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_all(src, dst)?;
    fs::remove_dir_all(src).map_err(|e| format!("删除源目录失败 {}：{e}", src.display()))?;
    Ok(())
}
