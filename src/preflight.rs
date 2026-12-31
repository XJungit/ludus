//! Cheap, read-only checks run before a backup starts.

use crate::model::WorldInfo;
use crate::scanner;
use serde::Serialize;
use std::fs;
use std::path::Path;

/// SaveState-style safety margin: never fill the disk with a backup.
pub const PREFLIGHT_MARGIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize)]
pub struct PreflightReport {
    pub world_count: usize,
    pub file_count: u64,
    pub total_bytes: u64,
    pub required_bytes: u64,
    pub free_bytes: Option<u64>,
}

#[cfg(windows)]
pub fn available_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return None;
        }
    }
    let wide: Vec<u16> = probe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        Some(free)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn available_space(_path: &Path) -> Option<u64> {
    None
}

fn normalized(path: &Path) -> String {
    scanner::resolve_path(path)
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_within(child: &Path, parent: &Path) -> bool {
    let c = normalized(child);
    let p = normalized(parent);
    c == p || c.starts_with(&format!("{p}\\"))
}

/// Verify worlds are readable, the repository is not inside a world, and there is enough
/// free space. Errors are written for the UI/CLI and never modify anything.
pub fn check_backup(worlds: &[WorldInfo], repo_dir: &Path) -> Result<PreflightReport, String> {
    if worlds.is_empty() {
        return Err("没有选中的世界".to_string());
    }
    let mut report = PreflightReport {
        world_count: worlds.len(),
        ..Default::default()
    };
    for world in worlds {
        if !world.source.is_dir() {
            return Err(format!(
                "存档目录不存在：{}（磁盘/U 盘是否已移除？）",
                world.source.display()
            ));
        }
        if !world.source.join("level.dat").is_file() {
            return Err(format!(
                "存档目录里找不到 level.dat：{}",
                world.source.display()
            ));
        }
        if is_within(repo_dir, &world.source) || is_within(&world.source, repo_dir) {
            return Err(format!(
                "备份仓库不能放在存档目录内部（或反过来）：{} 与 {}",
                repo_dir.display(),
                world.source.display()
            ));
        }
        let unreadable = scanner::unreadable_world_files(&world.source);
        if !unreadable.is_empty() {
            let preview = unreadable
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join("；");
            return Err(format!(
                "世界「{}」有 {} 个文件无法读取，请先关闭占用它的程序：{}（另有 {} 个）",
                world.name,
                unreadable.len(),
                preview,
                unreadable.len().saturating_sub(5)
            ));
        }
        for file in scanner::iter_world_files(&world.source) {
            if let Ok(md) = fs::metadata(&file) {
                report.file_count += 1;
                report.total_bytes = report.total_bytes.saturating_add(md.len());
            }
        }
    }
    report.required_bytes = report.total_bytes.saturating_add(PREFLIGHT_MARGIN_BYTES);
    report.free_bytes = available_space(repo_dir);
    if let Some(free) = report.free_bytes {
        if free < report.required_bytes {
            return Err(format!(
                "磁盘空间不足：需要约 {}（存档 {} + 安全余量 2 GB），可用 {}。请先清理磁盘。",
                human_bytes(report.required_bytes),
                human_bytes(report.total_bytes),
                human_bytes(free)
            ));
        }
    }
    Ok(report)
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
