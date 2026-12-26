//! Utilidades de Windows: instancia única, procesos, autoarranque.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{GetLastError, BOOL, ERROR_ALREADY_EXISTS, HWND, LPARAM};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, FindWindowW, GetWindow, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, MessageBoxW, PostMessageW, SetForegroundWindow, ShowWindow, ASFW_ANY, GWL_EXSTYLE, GW_OWNER, MB_ICONERROR, MB_OK,
    SW_RESTORE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Aquí apunta Windows lo que se desactiva desde el Administrador de tareas (primer byte impar).
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const RUN_NAME: &str = "TecladoRGB";
const DETACHED_PROCESS: u32 = 0x0000_0008;
/// Existe mientras el menú de la bandeja está abierto.
pub const MENU_MUTEX: &str = "Local\\TecladoRGB.menu";
/// Ventana oculta del proceso de fondo y mensaje para pedirle que se cierre (WM_APP + 1).
pub const EVENTS_CLASS: &str = "UnicCenterEventos";
pub const WM_QUIT_APP: u32 = 0x8001;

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
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        if taken && !h.is_null() {
            // Sin esto, al reintentar nos veríamos a nosotros mismos.
            windows_sys::Win32::Foundation::CloseHandle(h);
        }
        !(h.is_null() || taken)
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
    if !background_running() {
        let _ = std::process::Command::new(exe_path())
            .arg("--bg")
            .creation_flags(DETACHED_PROCESS)
            .spawn();
    }
}

pub fn background_running() -> bool {
    mutex_exists("Local\\TecladoRGB.bg")
}

/// Abre las métricas flotantes si no lo están. true si ha lanzado el proceso.
pub fn open_overlay() -> bool {
    !mutex_exists("Local\\TecladoRGB.overlay")
        && std::process::Command::new(exe_path())
            .arg("--overlay")
            .creation_flags(DETACHED_PROCESS)
            .spawn()
            .is_ok()
}

/// Devuelve a Windows la memoria física que no se está usando (al minimizar el panel).
pub fn trim_memory() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

pub fn open_panel() {
    // Ya abierto: traerlo al frente en vez de lanzar otro que saldría sin hacer nada.
    if mutex_exists("Local\\TecladoRGB.panel") && focus_panel() {
        return;
    }
    // Permiso para que el panel nuevo (o el que ya existía) pueda pasar al primer plano.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let _ = std::process::Command::new(exe_path())
        .creation_flags(DETACHED_PROCESS)
        .spawn();
}

pub fn menu_open() -> bool {
    mutex_exists(MENU_MUTEX)
}

/// Abre el menú de la bandeja junto al ratón (posición en píxeles).
pub fn open_menu(x: i32, y: i32) {
    // Para que pueda pasar al primer plano: así se cierra al pulsar fuera.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let _ = std::process::Command::new(exe_path())
        .args(["--menu".to_string(), x.to_string(), y.to_string()])
        .creation_flags(DETACHED_PROCESS)
        .spawn();
}

/// Pide al proceso de fondo que se cierre (deja los ventiladores en automático antes).
pub fn quit_background() {
    unsafe {
        let h = FindWindowW(wide(EVENTS_CLASS).as_ptr(), std::ptr::null());
        if !h.is_null() {
            PostMessageW(h, WM_QUIT_APP, 0, 0);
        }
    }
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
        .is_ok_and(|v| autostart_points_here(&v, &exe_path()))
        && !hkcu
            .open_subkey(APPROVED_KEY)
            .and_then(|k| k.get_raw_value(RUN_NAME))
            .is_ok_and(|v| v.bytes.first().is_some_and(|b| b & 1 == 1))
}

/// ¿El valor de Run (`"ruta" --bg`) apunta a este ejecutable? Sin distinguir mayúsculas ni comillas.
fn autostart_points_here(value: &str, exe: &std::path::Path) -> bool {
    let v = value.trim();
    let target = if let Some(rest) = v.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        // Sin comillas: la ruta llega hasta " --" (los argumentos) o hasta el final.
        v.split(" --").next().unwrap_or(v).trim()
    };
    let norm = |s: &str| s.trim_matches('"').replace('/', "\\").to_lowercase();
    !target.is_empty() && norm(target) == norm(&exe.display().to_string())
}

/// Datos para buscar la ventana del panel entre todas las ventanas de nivel superior.
struct Find {
    pid: u32,
    found: HWND,
}

unsafe extern "system" fn find_panel(hwnd: HWND, lp: LPARAM) -> BOOL {
    let f = &mut *(lp as *mut Find);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == f.pid || IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
        return 1;
    }
    // La ventanita flotante y el aviso son de herramienta, transparentes o sin foco: no son el panel.
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED) != 0 {
        return 1;
    }
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == crate::APP_TITLE {
        f.found = hwnd;
        return 0;
    }
    1
}

/// Trae al frente el panel que ya está abierto (de otro proceso). false si no se encuentra.
pub fn focus_panel() -> bool {
    unsafe {
        let mut f = Find { pid: GetCurrentProcessId(), found: std::ptr::null_mut() };
        EnumWindows(Some(find_panel), &mut f as *mut Find as LPARAM);
        if f.found.is_null() {
            return false;
        }
        if IsIconic(f.found) != 0 {
            ShowWindow(f.found, SW_RESTORE);
        }
        SetForegroundWindow(f.found) != 0
    }
}

pub fn set_autostart(on: bool) {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(RUN_KEY) {
        if on {
            let cmd = format!("\"{}\" --bg", exe_path().display());
            let _ = key.set_value(RUN_NAME, &cmd);
            // Si estaba desactivado en el Administrador de tareas, el valor de Run no bastaría.
            if let Ok(k) = hkcu.open_subkey_with_flags(APPROVED_KEY, winreg::enums::KEY_SET_VALUE) {
                let _ = k.delete_value(RUN_NAME);
            }
        } else {
            let _ = key.delete_value(RUN_NAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn autostart_compara_la_ruta() {
        let exe = Path::new(r"C:\Apps\Unic\teclado-rgb.exe");
        assert!(autostart_points_here(r#""c:\apps\unic\TECLADO-RGB.exe" --bg"#, exe));
        assert!(autostart_points_here(r"C:\Apps\Unic\teclado-rgb.exe --bg", exe));
        assert!(!autostart_points_here(r#""C:\Otro\teclado-rgb.exe" --bg"#, exe));
        assert!(!autostart_points_here("", exe));
    }
}
