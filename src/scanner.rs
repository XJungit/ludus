use crate::cache::{CachedFile, CachedWorld};
use crate::model::{WorldInfo, EXCLUDE_DIRS, EXCLUDE_FILES};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::io::{Read, Write};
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
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    }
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
        let appdata = PathBuf::from(appdata);
        candidates.push(appdata.join(".minecraft"));
        // Third-party launchers with their own root/instances layout.
        candidates.push(appdata.join("PrismLauncher"));
        candidates.push(appdata.join("MultiMC"));
        candidates.push(appdata.join("ModrinthApp"));
        candidates.push(appdata.join("ATLauncher\\instances"));
        candidates.push(appdata.join("CurseForge\\minecraft"));
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        let profile = PathBuf::from(profile);
        candidates.push(profile.join(".minecraft"));
        candidates.push(profile.join("curseforge\\minecraft"));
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
            root.join("instances")
                .join(instance)
                .join(".minecraft")
                .join("saves"),
            root.join("instances").join(instance).join("saves"),
            root.join("profiles").join(instance).join("saves"),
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
        Ok(rd) => rd
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .collect(),
        Err(_) => Vec::new(),
    };
    result.sort_by(|a, b| {
        let an = a
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let bn = b
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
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
                let name = version
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                patterns.push((sanitize(&name), version.join("saves")));
            }
        }
    }
    let instances = root.join("instances");
    if instances.is_dir() {
        for inst in read_dir_sorted(&instances) {
            if inst.is_dir() {
                let name = inst
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let clean = sanitize(&name);
                patterns.push((clean.clone(), inst.join(".minecraft").join("saves")));
                patterns.push((clean, inst.join("saves")));
            }
        }
    }
    // Modrinth App profiles: profiles/<name>/saves (some versions also nest .minecraft).
    let profiles = root.join("profiles");
    if profiles.is_dir() {
        for profile_dir in read_dir_sorted(&profiles) {
            if profile_dir.is_dir() {
                let name = profile_dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let clean = sanitize(&name);
                patterns.push((clean.clone(), profile_dir.join("saves")));
                patterns.push((clean, profile_dir.join(".minecraft").join("saves")));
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
                let name = name_os
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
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
        let Ok(rd) = fs::read_dir(&folder) else {
            continue;
        };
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
                        if newest.is_none_or(|current| modified > current) {
                            newest = Some(modified);
                        }
                    }
                }
            }
        }
    }
    newest.or_else(|| {
        fs::metadata(world_dir)
            .ok()
            .and_then(|md| md.modified().ok())
    })
}

pub(crate) fn mtime_ns(md: &fs::Metadata) -> Option<i128> {
    let modified = md.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => Some(d.as_nanos() as i128),
        Err(e) => Some(-(e.duration().as_nanos() as i128)),
    }
}

/// Full re-read of every file at least once a day guards against content changes that
/// preserve both size and modification time.
const DEEP_RECHECK_SECS: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, Default)]
pub struct FileHash {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct CachedScan {
    pub count: u64,
    pub total_bytes: u64,
    pub size_mb: f64,
    pub modified: Option<SystemTime>,
    pub fingerprint: String,
    pub files: Vec<FileHash>,
    pub deep: bool,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_file_sha256(path: &Path) -> String {
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return String::new(),
        }
    }
    hex(&hasher.finalize())
}

/// v3 fingerprint: SHA-256 over sorted relative paths, byte lengths and per-file
/// SHA-256 digests. File digests can be reused from the scan cache without re-reading.
fn fingerprint_v3(files: &BTreeMap<String, CachedFile>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ludus-world-v3\0");
    for (rel, entry) in files {
        hasher.update(b"F\0");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(entry.size.to_le_bytes());
        if entry.sha256.is_empty() {
            hasher.update(b"E");
        } else {
            hasher.update(entry.sha256.as_bytes());
        }
        hasher.update(b"\0");
    }
    format!("v3:{}", hex(&hasher.finalize()))
}

/// Scan a world reusing cached per-file hashes when size and mtime are unchanged.
/// A full re-read is forced on the first scan, every 24 hours, or when force_deep is set.
/// The caller owns the cache entry (keyed by world key) and persists it separately.
pub fn scan_world_cached(
    world_dir: &Path,
    cache: &mut CachedWorld,
    force_deep: bool,
) -> CachedScan {
    let paths = iter_world_files(world_dir);
    let now = now_unix();
    let deep = force_deep
        || cache.last_deep_at == 0
        || now.saturating_sub(cache.last_deep_at) >= DEEP_RECHECK_SECS;
    let mut files: BTreeMap<String, CachedFile> = BTreeMap::new();
    let mut newest: Option<SystemTime> = None;
    for path in paths {
        let Ok(md) = fs::metadata(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(world_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mtime = md.modified().ok();
        if let Some(t) = mtime {
            if newest.is_none_or(|current| t > current) {
                newest = Some(t);
            }
        }
        let mtime_ns = mtime_ns(&md).unwrap_or(i128::MIN);
        let reused = if deep {
            None
        } else {
            cache
                .files
                .get(&rel)
                .filter(|old| {
                    old.size == md.len() && old.mtime_ns == mtime_ns && !old.sha256.is_empty()
                })
                .map(|old| old.sha256.clone())
        };
        let sha256 = match reused {
            Some(hash) => hash,
            None => hash_file_sha256(&path),
        };
        files.insert(
            rel,
            CachedFile {
                size: md.len(),
                mtime_ns,
                sha256,
            },
        );
    }
    let count = files.len() as u64;
    let total: u64 = files.values().map(|f| f.size).sum();
    let newest = newest.or_else(|| {
        fs::metadata(world_dir)
            .ok()
            .and_then(|md| md.modified().ok())
    });
    let fingerprint = fingerprint_v3(&files);
    let file_hashes: Vec<FileHash> = files
        .iter()
        .map(|(rel, f)| FileHash {
            path: rel.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect();
    cache.files = files;
    cache.fingerprint = fingerprint.clone();
    if deep {
        cache.last_deep_at = now;
    }
    CachedScan {
        count,
        total_bytes: total,
        size_mb: total as f64 / (1024.0 * 1024.0),
        modified: newest,
        fingerprint,
        files: file_hashes,
        deep,
    }
}

/// One-pass uncached scan: file count, size (MB), latest modification time and fingerprint.
pub fn world_scan(world_dir: &Path) -> (u64, f64, Option<SystemTime>, String) {
    let mut cache = CachedWorld::default();
    let scan = scan_world_cached(world_dir, &mut cache, true);
    (scan.count, scan.size_mb, scan.modified, scan.fingerprint)
}

/// Content-based fingerprint; always catches byte changes even when size/mtime are unchanged.
pub fn world_fingerprint(world_dir: &Path) -> String {
    world_scan(world_dir).3
}

/// Fingerprint format used by Ludus <= 0.4.x (count, bytes, newest/sum mtime).
/// Kept only to migrate existing state without triggering a spurious backup.
pub fn legacy_metadata_fingerprint(world_dir: &Path) -> String {
    let mut count: u64 = 0;
    let mut total: u64 = 0;
    let mut newest: i128 = 0;
    let mut mtime_sum: i128 = 0;
    let mut stack = vec![world_dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(rd) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(ft) = entry.file_type() else { continue };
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
                        if mt > newest {
                            newest = mt;
                        }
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
        crate::cancel::check()?;
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let ft = match entry.file_type() {
            Ok(f) => f,
            Err(_) => continue,
        };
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

/// Compare two files byte-by-byte. Used only when size and mtime already match, so a
/// content change that preserves metadata is still detected.
fn files_equal(a: &Path, b: &Path) -> bool {
    let (Ok(mut fa), Ok(mut fb)) = (fs::File::open(a), fs::File::open(b)) else {
        return false;
    };
    let mut ba = [0u8; 64 * 1024];
    let mut bb = [0u8; 64 * 1024];
    loop {
        let na = match fa.read(&mut ba) {
            Ok(n) => n,
            Err(_) => return false,
        };
        let nb = match fb.read(&mut bb) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if na != nb {
            return false;
        }
        if na == 0 {
            return true;
        }
        if ba[..na] != bb[..nb] {
            return false;
        }
    }
}

fn copy_file_preserving_mtime(
    src: &Path,
    dest: &Path,
    modified: Option<SystemTime>,
) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("目标路径无效：{}", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("创建目录失败 {}：{e}", parent.display()))?;
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = parent.join(format!(".{file_name}.ludus-copy-{}", std::process::id()));
    let src_meta =
        fs::metadata(src).map_err(|e| format!("读取源文件信息失败 {}：{e}", src.display()))?;
    let mut src_file =
        fs::File::open(src).map_err(|e| format!("打开源文件失败 {}：{e}", src.display()))?;
    let mut hasher = Sha256::new();
    let mut written: u64 = 0;
    {
        let mut out = fs::File::create(&tmp)
            .map_err(|e| format!("创建副本临时文件失败 {}：{e}", tmp.display()))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            if let Err(err) = crate::cancel::check() {
                drop(out);
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
            let n = match src_file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    drop(out);
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("读取源文件失败 {}：{err}", src.display()));
                }
            };
            hasher.update(&buf[..n]);
            written += n as u64;
            if let Err(err) = out.write_all(&buf[..n]) {
                drop(out);
                let _ = fs::remove_file(&tmp);
                return Err(format!("写入副本失败 {}：{err}", dest.display()));
            }
        }
        if let Err(err) = out.flush() {
            drop(out);
            let _ = fs::remove_file(&tmp);
            return Err(format!("写入副本失败 {}：{err}", dest.display()));
        }
    }
    let expected_hash = hex(&hasher.finalize());
    if written != src_meta.len() {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "复制校验失败：{} 的大小在复制过程中发生变化（{} -> {} 字节）",
            src.display(),
            src_meta.len(),
            written
        ));
    }
    if let Some(mtime) = modified {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&tmp) {
            let _ = file.set_modified(mtime);
        }
    }
    // Read the staged copy back and compare its SHA-256 with the source bytes.
    let readback = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if readback != src_meta.len() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("复制校验失败：{} 的目标大小不一致", src.display()));
    }
    let readback_hash = hash_file_sha256(&tmp);
    if readback_hash.is_empty() || readback_hash != expected_hash {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "复制校验失败：{} 读回内容与源文件不一致",
            src.display()
        ));
    }
    if dest.exists() {
        if let Err(err) = fs::remove_file(dest) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换旧副本失败 {}：{err}", dest.display()));
        }
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入副本失败 {}：{err}", dest.display()));
    }
    Ok(())
}

fn copy_world_recursive(
    src: &Path,
    dst: &Path,
    expected: &mut HashSet<PathBuf>,
    count: &mut u64,
    total: &mut u64,
) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 {}：{e}", dst.display()))?;
    let rd = fs::read_dir(src).map_err(|e| format!("读取目录失败 {}：{e}", src.display()))?;
    for entry in rd {
        crate::cancel::check()?;
        let entry = entry.map_err(|e| format!("读取目录项失败 {}：{e}", src.display()))?;
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_lowercase();
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取文件类型失败 {}：{e}", entry.path().display()))?;
        let sp = entry.path();
        let dp = dst.join(&name);
        if ft.is_dir() {
            if EXCLUDE_DIRS.contains(&lower.as_str()) {
                continue;
            }
            copy_world_recursive(&sp, &dp, expected, count, total)?;
        } else if ft.is_file() {
            if EXCLUDE_FILES.contains(&lower.as_str()) {
                continue;
            }
            expected.insert(dp.clone());
            let md = entry
                .metadata()
                .map_err(|e| format!("读取文件信息失败 {}：{e}", sp.display()))?;
            let modified = md.modified().ok();
            let mut need_copy = !dp.is_file();
            if !need_copy {
                if let Ok(dst_md) = fs::metadata(&dp) {
                    need_copy = !(dst_md.len() == md.len()
                        && dst_md.modified().ok() == modified
                        && files_equal(&sp, &dp));
                } else {
                    need_copy = true;
                }
            }
            if need_copy {
                copy_file_preserving_mtime(&sp, &dp, modified)?;
            }
            *count += 1;
            *total += md.len();
        }
    }
    Ok(())
}

fn prune_extra_files(dst: &Path, expected: &HashSet<PathBuf>) -> Result<(), String> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut stack = vec![dst.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            crate::cancel::check()?;
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                dirs.push(path.clone());
                stack.push(path);
            } else if ft.is_file() && !expected.contains(&path) {
                fs::remove_file(&path)
                    .map_err(|e| format!("清理旧副本文件失败 {}：{e}", path.display()))?;
            }
        }
    }
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}

/// Incrementally mirror a world into the repository working tree. Unchanged files keep
/// their existing mtime so Git can reuse its index stat cache and avoid rewriting data.
pub fn copy_world(src: &Path, dest: &Path) -> Result<(u64, u64), String> {
    if dest.exists() && !dest.is_dir() {
        fs::remove_file(dest).map_err(|e| format!("清理旧副本失败 {}：{e}", dest.display()))?;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败：{e}"))?;
    }
    fs::create_dir_all(dest).map_err(|e| format!("创建副本目录失败 {}：{e}", dest.display()))?;
    let mut expected: HashSet<PathBuf> = HashSet::new();
    let mut count = 0u64;
    let mut total = 0u64;
    copy_world_recursive(src, dest, &mut expected, &mut count, &mut total)?;
    prune_extra_files(dest, &expected)?;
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

/// Cheap metadata-only signature used by the quiet-period check (no file content is read).
pub fn world_stat_signature(world_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    let mut count: u64 = 0;
    let mut total: u64 = 0;
    for path in iter_world_files(world_dir) {
        let Ok(md) = fs::metadata(&path) else {
            continue;
        };
        count += 1;
        total += md.len();
        let rel = path
            .strip_prefix(world_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(md.len().to_le_bytes());
        hasher.update(mtime_ns(&md).unwrap_or(i128::MIN).to_le_bytes());
    }
    format!("{count}:{total}:{}", hex(&hasher.finalize()))
}

/// Files that currently cannot be opened for reading, relative to the world directory.
pub fn unreadable_world_files(world_dir: &Path) -> Vec<String> {
    let mut issues = Vec::new();
    for path in iter_world_files(world_dir) {
        match fs::File::open(&path) {
            Ok(_) => {}
            Err(err) => {
                let rel = path
                    .strip_prefix(world_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .to_string();
                issues.push(format!("{rel}（{err}）"));
            }
        }
    }
    issues
}
