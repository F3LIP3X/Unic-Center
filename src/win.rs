//! Utilidades de Windows: instancia única, procesos, autoarranque.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "TecladoRGB";
const DETACHED_PROCESS: u32 = 0x0000_0008;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

pub fn exe_dir() -> PathBuf {
    exe_path().parent().map(|d| d.to_path_buf()).unwrap_or_default()
}

/// true si somos la única instancia con ese nombre (el mutex vive hasta que el proceso acaba).
pub fn single_instance(name: &str) -> bool {
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr());
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

fn mutex_exists(name: &str) -> bool {
    unsafe {
        let h = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(name).as_ptr());
        // Cerrarlo: si no, el mutex seguiría vivo aunque su dueño se cierre.
        !h.is_null() && windows_sys::Win32::Foundation::CloseHandle(h) != 0
    }
}

pub fn ensure_background() {
    if !mutex_exists("Local\\TecladoRGB.bg") {
        let _ = std::process::Command::new(exe_path())
            .arg("--bg")
            .creation_flags(DETACHED_PROCESS)
            .spawn();
    }
}

pub fn open_overlay() {
    if !mutex_exists("Local\\TecladoRGB.overlay") {
        let _ = std::process::Command::new(exe_path())
            .arg("--overlay")
            .creation_flags(DETACHED_PROCESS)
            .spawn();
    }
}

pub fn open_panel() {
    let _ = std::process::Command::new(exe_path())
        .creation_flags(DETACHED_PROCESS)
        .spawn();
}

pub fn error_box(msg: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(msg).as_ptr(),
            wide(crate::APP_TITLE).as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn autostart_enabled() -> bool {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    hkcu.open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_NAME))
        .is_ok()
}

pub fn set_autostart(on: bool) {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(RUN_KEY) {
        if on {
            let cmd = format!("\"{}\" --bg", exe_path().display());
            let _ = key.set_value(RUN_NAME, &cmd);
        } else {
            let _ = key.delete_value(RUN_NAME);
        }
    }
}
