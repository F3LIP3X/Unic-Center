//! Icono de la bandeja del proceso de fondo.

use crate::dchu;
use crate::settings::{FanMode, Settings};
use crate::win;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostQuitMessage, TranslateMessage, MSG,
};

/// Logo de la app a 32 px.
fn ring_icon() -> Icon {
    const N: u32 = 32;
    Icon::from_rgba(crate::logo::rgba(N), N, N).expect("icono")
}

pub fn run() {
    let open = MenuItem::with_id("open", "Abrir panel", true, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]);

    let _tray = TrayIconBuilder::new()
        .with_tooltip(crate::APP_TITLE)
        .with_icon(ring_icon())
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .expect("bandeja");

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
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
                        let mut s = Settings::load();
                        s.fan = Some(FanMode::Auto);
                        s.save();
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
}
