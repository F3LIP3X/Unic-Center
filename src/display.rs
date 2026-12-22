//! Pantalla: modos (resolución y hercios), datos del panel (EDID), brillo, tema de Windows
//! y filtro cálido (rampa de gamma).

use std::os::windows::process::CommandExt;
use windows_sys::Win32::Foundation::{LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsW, GetDC, ReleaseDC, CDS_TEST,
    CDS_UPDATEREGISTRY, DEVMODEW, DISPLAY_DEVICEW, DISPLAY_DEVICE_PRIMARY_DEVICE, DISP_CHANGE_SUCCESSFUL,
    DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
};
use windows_sys::Win32::UI::ColorSystem::SetDeviceGammaRamp;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    /// \\.\DISPLAY1
    pub device: Vec<u16>,
    pub current: Option<Mode>,
    pub bits: u32,
    /// Modos que admite la pantalla (32 bits), sin repetir.
    pub modes: Vec<Mode>,
    pub panel: String,
    /// Diagonal en pulgadas (del EDID).
    pub inches: Option<f32>,
    pub adapter: String,
    pub scale: u32,
}

impl Info {
    /// Resoluciones disponibles, de mayor a menor (máximo `n`).
    pub fn resolutions(&self, n: usize) -> Vec<(u32, u32)> {
        let mut v: Vec<(u32, u32)> = Vec::new();
        for m in &self.modes {
            if !v.contains(&(m.w, m.h)) && m.w >= 1024 {
                v.push((m.w, m.h));
            }
        }
        v.sort_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)));
        v.truncate(n);
        v
    }

    /// Hercios disponibles para una resolución, de menor a mayor.
    pub fn rates(&self, w: u32, h: u32) -> Vec<u32> {
        let mut v: Vec<u32> = self.modes.iter().filter(|m| m.w == w && m.h == h && m.hz > 1).map(|m| m.hz).collect();
        v.sort();
        v.dedup();
        v
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

fn devmode() -> DEVMODEW {
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    dm
}

fn display_device() -> DISPLAY_DEVICEW {
    let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
    dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
    dd
}

/// Lee la pantalla principal.
pub fn read() -> Info {
    let mut info = Info::default();
    unsafe {
        // Adaptador de la pantalla principal.
        let mut i = 0;
        let mut dd = display_device();
        while EnumDisplayDevicesW(std::ptr::null(), i, &mut dd, 0) != 0 {
            if dd.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0 {
                info.device = dd.DeviceName.to_vec();
                info.adapter = clean_adapter(&from_wide(&dd.DeviceString));
                // Monitor conectado a ese adaptador.
                let mut md = display_device();
                if EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut md, 0) != 0 {
                    let id = from_wide(&md.DeviceID); // MONITOR\CMN1521\{...}\0001
                    if let Some(code) = id.split('\\').nth(1) {
                        if let Some((name, inches)) = edid(code) {
                            info.panel = name;
                            info.inches = inches;
                        }
                        if info.panel.is_empty() {
                            info.panel = code.to_string();
                        }
                    }
                }
                break;
            }
            i += 1;
            dd = display_device();
        }
        if info.device.is_empty() {
            return info;
        }
        let dev = info.device.as_ptr();
        let mut dm = devmode();
        if EnumDisplaySettingsW(dev, ENUM_CURRENT_SETTINGS, &mut dm) != 0 {
            info.current = Some(Mode { w: dm.dmPelsWidth, h: dm.dmPelsHeight, hz: dm.dmDisplayFrequency });
            info.bits = dm.dmBitsPerPel;
        }
        let mut n = 0;
        let mut dm = devmode();
        while EnumDisplaySettingsW(dev, n, &mut dm) != 0 {
            if dm.dmBitsPerPel == 32 {
                let m = Mode { w: dm.dmPelsWidth, h: dm.dmPelsHeight, hz: dm.dmDisplayFrequency };
                if !info.modes.contains(&m) {
                    info.modes.push(m);
                }
            }
            n += 1;
            dm = devmode();
        }
        info.scale = GetDpiForSystem() * 100 / 96;
    }
    info
}

fn clean_adapter(s: &str) -> String {
    s.replace("(R)", "").replace("(TM)", "").replace("Graphics", "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Nombre del panel y diagonal a partir del EDID guardado en el registro.
fn edid(code: &str) -> Option<(String, Option<f32>)> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let base = hklm.open_subkey(format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{code}")).ok()?;
    for inst in base.enum_keys().flatten() {
        let Ok(k) = base.open_subkey(format!(r"{inst}\Device Parameters")) else { continue };
        let Ok(raw) = k.get_raw_value("EDID") else { continue };
        let e = raw.bytes;
        if e.len() < 128 {
            continue;
        }
        let (wcm, hcm) = (e[21] as f32, e[22] as f32);
        let inches = (wcm > 0.0 && hcm > 0.0).then(|| (wcm * wcm + hcm * hcm).sqrt() / 2.54);
        // Descriptores de 18 bytes: 0xFC = nombre del monitor, 0xFE = texto del fabricante.
        let mut name = String::new();
        let mut text = String::new();
        for d in 0..4 {
            let o = 54 + d * 18;
            if e[o] == 0 && e[o + 1] == 0 {
                let s: String = e[o + 5..o + 18].iter().take_while(|b| **b != 0x0a).map(|b| *b as char).collect();
                match e[o + 3] {
                    0xFC => name = s.trim().to_string(),
                    0xFE if text.is_empty() => text = s.trim().to_string(),
                    _ => {}
                }
            }
        }
        let maker = pnp_maker(&e);
        let label = if !name.is_empty() {
            name
        } else if !text.is_empty() {
            format!("{maker} {text}").trim().to_string()
        } else {
            format!("{maker} {code}").trim().to_string()
        };
        return Some((label, inches));
    }
    None
}

/// Fabricante a partir del código PnP de 3 letras del EDID.
fn pnp_maker(e: &[u8]) -> &'static str {
    let v = ((e[8] as u16) << 8) | e[9] as u16;
    let c = |s: u16| (((v >> s) & 0x1f) as u8 + b'A' - 1) as char;
    let code: String = [c(10), c(5), c(0)].iter().collect();
    match code.as_str() {
        "CMN" => "Innolux",
        "BOE" => "BOE",
        "AUO" => "AU Optronics",
        "LGD" => "LG Display",
        "SDC" => "Samsung",
        "SHP" => "Sharp",
        "CSO" => "CSOT",
        "NCP" => "Nanosys",
        _ => "",
    }
}

/// Cambia resolución y hercios de la pantalla principal. Con `persist` queda guardado; sin él es
/// una prueba: Windows vuelve al modo guardado al reiniciar aunque la app se cierre de golpe.
pub fn set_mode(info: &Info, m: Mode, persist: bool) -> Result<(), String> {
    unsafe {
        let mut dm = devmode();
        dm.dmPelsWidth = m.w;
        dm.dmPelsHeight = m.h;
        dm.dmDisplayFrequency = m.hz;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        let dev = info.device.as_ptr();
        let null = std::ptr::null_mut();
        if ChangeDisplaySettingsExW(dev, &dm, null, CDS_TEST, std::ptr::null()) != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("La pantalla no admite {}×{} a {} Hz", m.w, m.h, m.hz));
        }
        match ChangeDisplaySettingsExW(dev, &dm, null, if persist { CDS_UPDATEREGISTRY } else { 0 }, std::ptr::null()) {
            DISP_CHANGE_SUCCESSFUL => Ok(()),
            c => Err(format!("Windows no ha cambiado el modo (código {c})")),
        }
    }
}

// ------------------------------------------------------------------ brillo

/// Brillo del panel del portátil (0..100) por WMI. Tarda ~1 s: llamar desde un hilo.
pub fn brightness() -> Option<u8> {
    let out = std::process::Command::new(powershell_exe())
        .args(["-NoProfile", "-Command", "(Get-CimInstance -Namespace root/wmi WmiMonitorBrightness).CurrentBrightness"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().lines().next()?.trim().parse().ok()
}

/// Ruta absoluta de Windows PowerShell (no se busca por el PATH).
fn powershell_exe() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe")
}

/// Cambia el brillo y espera al resultado. Tarda ~1 s: llamar desde un hilo.
pub fn try_set_brightness(v: u8) -> Result<(), String> {
    let cmd = format!(
        "Get-CimInstance -Namespace root/wmi WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=0; Brightness={}}}",
        v.min(100)
    );
    let out = std::process::Command::new(powershell_exe())
        .args(["-NoProfile", "-Command", &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("No se pudo ejecutar PowerShell: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("No se pudo cambiar el brillo: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

// ------------------------------------------------------------------ tema

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Theme {
    pub dark: bool,
    pub transparency: bool,
    /// Color de énfasis (R, G, B).
    pub accent: Option<[u8; 3]>,
}

pub fn theme() -> Theme {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let k = hkcu.open_subkey(PERSONALIZE).ok();
    let get = |n: &str| k.as_ref().and_then(|k| k.get_value::<u32, _>(n).ok());
    let accent = hkcu
        .open_subkey(r"Software\Microsoft\Windows\DWM")
        .ok()
        .and_then(|k| k.get_value::<u32, _>("AccentColor").ok())
        .map(|v| [(v & 0xff) as u8, ((v >> 8) & 0xff) as u8, ((v >> 16) & 0xff) as u8]);
    Theme { dark: get("AppsUseLightTheme") == Some(0), transparency: get("EnableTransparency") != Some(0), accent }
}

/// Cambia solo lo que se le pasa (None = no tocar), para no pisar un tema mixto de Windows.
pub fn set_theme(dark: Option<bool>, transparency: Option<bool>) -> Result<(), String> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (k, _) = hkcu.create_subkey(PERSONALIZE).map_err(|e| format!("No se pudo abrir la clave del tema: {e}"))?;
    let light = dark.map(|d| !d as u32);
    let mut err = None;
    for (n, v) in [("AppsUseLightTheme", light), ("SystemUsesLightTheme", light), ("EnableTransparency", transparency.map(u32::from))] {
        let Some(v) = v else { continue };
        if let Err(e) = k.set_value(n, &v) {
            err = Some(format!("No se pudo guardar {n}: {e}"));
        }
    }
    // Avisar a Windows y a las apps abiertas para que cambien ya.
    let topic = wide("ImmersiveColorSet");
    unsafe {
        let mut res = 0usize;
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0 as WPARAM, topic.as_ptr() as LPARAM, SMTO_ABORTIFHUNG, 200, &mut res);
    }
    err.map_or(Ok(()), Err)
}

// ------------------------------------------------------------- filtro cálido

/// Niveles del filtro cálido: multiplicadores de verde y azul.
pub const WARMTH: [(f32, f32); 4] = [(1.0, 1.0), (0.94, 0.85), (0.88, 0.72), (0.82, 0.62)];

/// Marca en disco de que hay un filtro puesto: la rampa sobrevive al proceso, así que al volver
/// a arrancar hay que saber si queda una por quitar.
fn warmth_mark() -> std::path::PathBuf {
    crate::settings::path().with_file_name("filtro-activo")
}

pub fn warmth_left_on() -> bool {
    warmth_mark().exists()
}

/// Aplica la rampa de gamma del nivel `level` a toda la pantalla. false si Windows la rechaza.
pub fn set_warmth(level: u8) -> bool {
    if level > 0 && !warmth_left_on() {
        let _ = std::fs::write(warmth_mark(), b"");
    }
    let ok = send_warmth(level);
    if ok && level == 0 {
        let _ = std::fs::remove_file(warmth_mark());
    }
    ok
}

fn send_warmth(level: u8) -> bool {
    let (g, b) = WARMTH[(level as usize).min(WARMTH.len() - 1)];
    let mut ramp = [[0u16; 256]; 3];
    for i in 0..256 {
        let v = i as f32 * 257.0;
        ramp[0][i] = v as u16;
        ramp[1][i] = (v * g).min(65535.0) as u16;
        ramp[2][i] = (v * b).min(65535.0) as u16;
    }
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let ok = SetDeviceGammaRamp(dc, ramp.as_ptr() as *const _) != 0;
        ReleaseDC(std::ptr::null_mut(), dc);
        ok
    }
}
