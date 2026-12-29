#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use windows_sys::Win32::System::Threading::CreateMutexW;

fn acquire_app_mutex() {
    // Kept alive for the process lifetime so the installer can detect a running Ludus (AppMutex=Local\Ludus.App).
    let name: Vec<u16> = "Local\\Ludus.App".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        // HANDLE is a raw pointer; keeping it open until process exit is sufficient.
        let _keep_alive = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    acquire_app_mutex();
    ludus::ui::run()
}
