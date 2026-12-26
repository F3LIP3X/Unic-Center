//! Detecta si hay un juego abierto, para el modo de rendimiento automático.
//!
//! Solo mira la ruta del programa que está en primer plano y la lista de juegos que lleva
//! Windows (la de Game Bar). No lee la memoria de ningún juego ni inyecta nada.

use crate::dchu::PowerMode;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};

const POLL: Duration = Duration::from_secs(2);
/// Un juego puede cerrar y reabrir su ventana (pantalla completa, reinicios): no se da por
/// cerrado hasta que lleva este tiempo sin ella.
const GRACE: Duration = Duration::from_secs(6);
/// La lista de Windows se vuelve a mirar como mucho cada tanto para el mismo programa.
const RECHECK: Duration = Duration::from_secs(30);

/// Carpetas de las tiendas; el juego es la carpeta que va justo detrás.
const ROOTS: [&str; 8] = [
    r"\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\xboxgames\",
    r"\gog games\",
    r"\gog galaxy\games\",
    r"\ea games\",
    r"\ubisoft game launcher\games\",
];
/// Tiendas, clientes y utilidades que viven en esas carpetas sin ser el juego.
const NOT_GAME_DIRS: [&str; 6] = [
    r"\riot client\",
    r"\epic games\launcher\",
    r"\epic games\epic online services\",
    r"\play games\current\client\",
    r"\common\wallpaper_engine\",
    r"\common\steamvr\",
];
const NOT_GAMES: [&str; 33] = [
    "leagueclient", "leagueclientux", "leagueclientuxrender", "steam", "steamwebhelper", "epicgameslauncher",
    "battle.net", "eadesktop", "upc", "ubisoftconnect", "galaxyclient", "minecraftlauncher", "unitycrashhandler64",
    "crashreportclient", "start_protected_game", "explorer", "chrome", "brave", "msedge", "firefox", "opera",
    "discord", "spotify", "obs64", "vlc", "mpv", "mpc-hc64", "mpc-be64", "potplayermini64", "teclado-rgb",
    "unic center", "windowsterminal", "code",
];

fn stem(path: &str) -> &str {
    let file = path.rsplit('\\').next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

/// Nombre del juego si el programa lo es. `listed`: está en la lista de Windows.
/// `fullscreen`: ocupa la pantalla con Direct3D en exclusiva.
fn classify(path: &str, listed: bool, fullscreen: bool) -> Option<String> {
    // Solo ASCII: así las posiciones de `low` valen también para `path`.
    let low = path.to_ascii_lowercase();
    let exe = stem(&low);
    if NOT_GAMES.contains(&exe) || NOT_GAME_DIRS.iter().any(|d| low.contains(d)) {
        return None;
    }
    if low.contains(r"\play games\current\emulator\") {
        return Some("Google Play Games".into());
    }
    if let Some(i) = ROOTS.iter().find_map(|r| low.find(r).map(|i| i + r.len())) {
        let dir = path[i..].split('\\').next().unwrap_or("");
        return Some(if dir.len() < path.len() - i { dir.into() } else { stem(path).into() });
    }
    if exe.starts_with("robloxplayer") {
        return Some("Roblox".into());
    }
    if exe == "minecraft.windows" || (exe == "javaw" && (low.contains("minecraft") || low.contains("4297127d64ec6"))) {
        return Some("Minecraft".into());
    }
    (listed || fullscreen).then(|| stem(path).to_string())
}

/// ¿Está en la lista de juegos de Windows?
fn listed_by_windows(path: &str) -> bool {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let Ok(k) = hkcu.open_subkey(r"System\GameConfigStore\Children") else { return false };
    let found = k.enum_keys().flatten().any(|c| {
        k.open_subkey(c)
            .and_then(|c| c.get_value::<String, _>("MatchedExeFullPath"))
            .is_ok_and(|p| p.eq_ignore_ascii_case(path))
    });
    found
}

fn d3d_fullscreen() -> bool {
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    let mut s = 0;
    unsafe { SHQueryUserNotificationState(&mut s) == 0 && s == QUNS_RUNNING_D3D_FULL_SCREEN }
}

fn foreground_pid() -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid
}

fn exe_of(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// ¿Tiene ese proceso alguna ventana visible? (Minimizada también cuenta.)
fn has_window(pid: u32) -> bool {
    struct Find(u32, bool);
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let f = &mut *(lp as *mut Find);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        f.1 = pid == f.0 && IsWindowVisible(hwnd) != 0;
        !f.1 as BOOL
    }
    let mut f = Find(pid, false);
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    f.1
}

pub fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    unsafe {
        let mut p: SYSTEM_POWER_STATUS = std::mem::zeroed();
        GetSystemPowerStatus(&mut p) != 0 && p.ACLineStatus == 0
    }
}

/// Modo que toca en automático.
pub fn auto_mode(playing: bool, battery: bool) -> PowerMode {
    match (playing, battery) {
        (true, _) => PowerMode::Performance,
        (false, false) => PowerMode::Entertainment,
        (false, true) => PowerMode::PowerSaving,
    }
}

struct Game {
    pid: u32,
    path: String,
    name: String,
    lost: Option<Instant>,
}

/// Sigue al juego abierto. Entra cuando lleva dos miradas seguidas en primer plano y sale al
/// cerrarlo: pasar un momento a otra ventana (Alt+Tab) no cambia nada.
#[derive(Default)]
pub struct Watch {
    next: Option<Instant>,
    game: Option<Game>,
    /// Programa en primer plano en la última mirada, si es un juego y cuándo se comprobó.
    seen: Option<(u32, Option<String>, Instant)>,
}

impl Watch {
    /// Nombre del juego abierto. Mira como mucho cada 2 s.
    pub fn poll(&mut self) -> Option<&str> {
        let now = Instant::now();
        if self.next.is_none_or(|t| now >= t) {
            self.next = Some(now + POLL);
            self.look(now);
        }
        self.game.as_ref().map(|g| g.name.as_str())
    }

    fn look(&mut self, now: Instant) {
        if let Some(g) = &mut self.game {
            // Si Windows ha dado el mismo número a otro programa, la ruta no coincide.
            if has_window(g.pid) && exe_of(g.pid).is_none_or(|p| p == g.path) {
                g.lost = None;
                return;
            }
            if now.duration_since(*g.lost.get_or_insert(now)) >= GRACE {
                self.game = None;
            }
        }
        let pid = foreground_pid();
        if let Some((p, name, at)) = &self.seen {
            if *p == pid && now.duration_since(*at) < RECHECK {
                if let (Some(name), Some(path)) = (name.clone(), exe_of(pid)) {
                    self.game = Some(Game { pid, path, name, lost: None });
                }
                return;
            }
        }
        let name = exe_of(pid).and_then(|p| {
            classify(&p, false, false).or_else(|| classify(&p, listed_by_windows(&p), d3d_fullscreen()))
        });
        self.seen = Some((pid, name, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconoce_juegos_y_no_clientes() {
        let name = |p: &str| classify(p, false, false);
        assert_eq!(name(r"C:\Program Files\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe").as_deref(), Some("Fortnite"));
        assert_eq!(name(r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe").as_deref(), Some("VALORANT"));
        assert_eq!(name(r"C:\Riot Games\League of Legends\Game\League of Legends.exe").as_deref(), Some("League of Legends"));
        assert_eq!(name(r"D:\SteamLibrary\steamapps\common\Megabonk\Megabonk.exe").as_deref(), Some("Megabonk"));
        assert_eq!(name(r"C:\Program Files\Google\Play Games\current\emulator\crosvm.exe").as_deref(), Some("Google Play Games"));
        // Windows los tiene en su lista, pero no son el juego.
        for p in [
            r"C:\Riot Games\League of Legends\LeagueClientUx.exe",
            r"C:\Program Files\Google\Play Games\current\client\client.exe",
            r"C:\Riot Games\Riot Client\RiotClientServices.exe",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        ] {
            assert_eq!(classify(p, true, true), None, "{p}");
        }
    }

    #[test]
    fn otros_programas_solo_por_lista_o_pantalla_completa() {
        let p = r"D:\Juegos\Ñandú\Aventura.exe";
        assert_eq!(classify(p, false, false), None);
        assert_eq!(classify(p, true, false).as_deref(), Some("Aventura"));
        assert_eq!(classify(p, false, true).as_deref(), Some("Aventura"));
        assert_eq!(classify("", false, false), None);
    }

    /// Las consultas a Windows, en este equipo (necesita el Explorador abierto).
    #[test]
    #[ignore]
    fn equipo_real() {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
        assert!(exe_of(pid).unwrap().to_ascii_lowercase().ends_with("explorer.exe"));
        assert!(has_window(pid));
        assert!(!has_window(u32::MAX - 1) && exe_of(u32::MAX - 1).is_none());
        assert!(!listed_by_windows(r"C:\no\existe.exe"));
        let t = Instant::now();
        let listed = listed_by_windows(r"C:\Program Files\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe");
        println!("fortnite en la lista: {listed}, {:?}; batería: {}; completa: {}", t.elapsed(), on_battery(), d3d_fullscreen());
        println!("en primer plano: {:?} -> {:?}", exe_of(foreground_pid()), Watch::default().poll());
    }

    #[test]
    fn modo_segun_juego_y_bateria() {
        assert_eq!(auto_mode(true, false), PowerMode::Performance);
        assert_eq!(auto_mode(true, true), PowerMode::Performance);
        assert_eq!(auto_mode(false, false), PowerMode::Entertainment);
        assert_eq!(auto_mode(false, true), PowerMode::PowerSaving);
    }
}
