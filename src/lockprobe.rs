//! Non-destructive probe of Minecraft's `session.lock` file.
//! The game holds an exclusive byte-range lock for as long as the world is loaded.

use std::path::Path;

#[cfg(windows)]
pub fn world_in_use(world_dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_SHARE_DELETE: u32 = 0x4;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

    let path = world_dir.join("session.lock");
    if !path.is_file() {
        return false;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(SHARE_ALL)
        .open(&path)
        .or_else(|_| {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(SHARE_ALL)
                .open(&path)
        });
    let file = match file {
        Ok(f) => f,
        Err(err) => {
            // Sharing/lock violations mean someone else has it open exclusively. Access
            // denied is ambiguous, so treat it as in use (safer than copying mid-write).
            return matches!(
                err.raw_os_error(),
                Some(code) if code as u32 == ERROR_SHARING_VIOLATION
                    || code as u32 == ERROR_LOCK_VIOLATION
                    || code as u32 == ERROR_ACCESS_DENIED
            );
        }
    };
    let handle = file.as_raw_handle() as _;
    let mut overlapped = OVERLAPPED::default();
    // Probe a single byte at offset 0: Minecraft locks the whole file, so this overlaps.
    let locked = unsafe {
        LockFileEx(
            handle,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if locked != 0 {
        unsafe {
            UnlockFileEx(handle, 0, 1, 0, &mut overlapped);
        }
        false
    } else {
        let code = unsafe { GetLastError() };
        matches!(
            code,
            ERROR_LOCK_VIOLATION | ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED
        )
    }
}

#[cfg(not(windows))]
pub fn world_in_use(_world_dir: &Path) -> bool {
    false
}
