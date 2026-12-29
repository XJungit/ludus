#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

/// Returns true when this is the first Ludus instance. The mutex is intentionally kept
/// open for the process lifetime (installer uses AppMutex=Local\Ludus.App as well).
fn acquire_app_mutex() -> bool {
    let name: Vec<u16> = "Local\\Ludus.App"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return true;
        }
        let _keep_alive = handle;
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Bring the already running main window back from tray/minimized state.
fn activate_existing_window() {
    let title: Vec<u16> = "Ludus · 游戏存档库"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    if !acquire_app_mutex() {
        activate_existing_window();
        return Ok(());
    }
    ludus::ui::run()
}
