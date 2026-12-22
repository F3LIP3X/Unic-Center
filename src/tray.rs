//! Icono de la bandeja del proceso de fondo.

use crate::dchu;
use crate::settings::{FanMode, Settings};
use crate::win;
use std::sync::atomic::Ordering;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, KillTimer, PostQuitMessage,
    RegisterClassW, SetTimer, TranslateMessage, MSG, WM_TIMER, WNDCLASSW,
};

const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_ENDSESSION: u32 = 0x0016;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

/// Reintentos de crear el icono (explorer puede no estar listo al iniciar sesión): cada 2 s, ~2 min.
const RETRY_MS: u32 = 2000;
const MAX_TRIES: u32 = 60;

extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
}

/// Logo de la app a 32 px.
fn ring_icon() -> Icon {
    const N: u32 = 32;
    Icon::from_rgba(crate::logo::rgba(N), N, N).expect("icono")
}

fn build_tray() -> Result<TrayIcon, String> {
    // Sin barra de tareas todavía, tray-icon falla y deja una ventana oculta que luego crearía
    // un icono fantasma: mejor ni intentarlo.
    let shell: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    if unsafe { FindWindowW(shell.as_ptr(), std::ptr::null()) }.is_null() {
        return Err("la barra de tareas aún no está lista".into());
    }
    let open = MenuItem::with_id("open", "Abrir panel", true, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]);
    TrayIconBuilder::new()
        .with_tooltip(crate::APP_TITLE)
        .with_icon(ring_icon())
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())
}

/// Ventana oculta de primer nivel: recibe el cierre de sesión/apagado y la reanudación.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => return 1, // no bloqueamos el apagado
        WM_ENDSESSION => {
            if wp != 0 {
                // Apagado o cierre de sesión: ventiladores a automático antes de morir.
                dchu::restore_fan_auto();
            }
            return 0;
        }
        WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND => {
            crate::effects::RESUMED.store(true, Ordering::SeqCst);
            crate::effects::RESUMES.fetch_add(1, Ordering::SeqCst);
            return 1;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn create_hidden_window() {
    unsafe {
        let class: Vec<u16> = "UnicCenterEventos\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASWrap::new(hinst, class.as_ptr());
        if RegisterClassW(&wc.0) == 0 {
            return;
        }
        // Sin WS_VISIBLE: nunca se muestra, pero sigue recibiendo mensajes de sesión.
        CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
    }
}

struct WNDCLASWrap(WNDCLASSW);

impl WNDCLASWrap {
    fn new(hinst: *mut std::ffi::c_void, class: *const u16) -> Self {
        let mut wc: WNDCLASSW = unsafe { std::mem::zeroed() };
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class;
        WNDCLASWrap(wc)
    }
}

pub fn run() {
    create_hidden_window();

    // Si la bandeja no se puede crear ahora, se reintenta con un temporizador; si nunca
    // se consigue, el proceso sigue vivo sin icono (efectos y teclas Fn siguen funcionando).
    let mut tray: Option<TrayIcon> = None;
    let mut tries = 0u32;
    let mut timer = 0usize;
    match build_tray() {
        Ok(t) => tray = Some(t),
        Err(_) => timer = unsafe { SetTimer(std::ptr::null_mut(), 0, RETRY_MS, None) },
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        if msg.message == WM_TIMER && timer != 0 && msg.wParam == timer && msg.hwnd.is_null() {
            tries += 1;
            if let Ok(t) = build_tray() {
                tray = Some(t);
            }
            if tray.is_some() || tries >= MAX_TRIES {
                unsafe { KillTimer(std::ptr::null_mut(), timer) };
                timer = 0;
            }
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            match ev.id.0.as_str() {
                "open" => win::open_panel(),
                "quit" => {
                    // Al salir, los ventiladores vuelven a automático si estaban en máximo o personalizado.
                    if dchu::restore_fan_auto() {
                        let _ = Settings::update(|s| s.fan = Some(FanMode::Auto));
                    }
                    // El filtro cálido no se quita solo al acabar el proceso.
                    // Las métricas flotantes se cierran solas al ver que el fondo ya no está.
                    if crate::display::warmth_left_on() {
                        crate::display::set_warmth(0);
                    }
                    unsafe { PostQuitMessage(0) }
                }
                _ => {}
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                win::open_panel();
            }
        }
    }
    drop(tray);
}
