#![windows_subsystem = "windows"]
//! Unic Center 1.0, firma F3LIP3X (crate teclado-rgb): control ligero de la luz del teclado de portátiles Clevo
//! (probado en Gigabyte G5 KF, teclado de una zona).
//!
//! Un mismo ejecutable con dos papeles:
//!   `teclado-rgb.exe --bg`  proceso de fondo: icono en la bandeja + controla el teclado.
//!   `teclado-rgb.exe`       abre el panel (y arranca el fondo si no estaba).
//! Además, el fondo lanza `--overlay` (métricas flotantes) y `--menu <x> <y>` (menú de la bandeja).
//! Se comunican por %APPDATA%\TecladoRGB\config.json.
//!
//! Habla con el portátil a través de InsydeDCHU.dll (de las apps de Clevo),
//! que debe estar junto al ejecutable.

/// Nombre de la app (ventana, bandeja y avisos).
pub const APP_TITLE: &str = "Unic Center";
/// Versión que se ve en la barra de título.
pub const APP_VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));

mod controls;
mod dchu;
mod display;
mod effects;
mod fan;
mod fps;
mod game;
mod hotkeys;
#[allow(dead_code)]
mod logo;
mod metrics;
mod night;
mod osd;
mod overlay;
mod panel;
mod settings;
mod tray;
mod win;

fn main() {
    // Proceso elevado de un momento: da el permiso para contar FPS y sale.
    if let Some(sid) = std::env::args().skip_while(|a| a != "--grant-fps").nth(1) {
        std::process::exit(fps::grant(&sid) as i32);
    }
    if std::env::args().any(|a| a == "--overlay") {
        if win::single_instance("Local\\TecladoRGB.overlay") {
            overlay::run();
        }
        return;
    }
    if std::env::args().any(|a| a == "--menu") {
        // El anterior puede estar cerrándose todavía.
        for _ in 0..12 {
            if win::single_instance(win::MENU_MUTEX) {
                let mut at = std::env::args().skip_while(|a| a != "--menu").skip(1).map(|v| v.parse().unwrap_or(0));
                panel::quick::run(at.next().unwrap_or(0), at.next().unwrap_or(0));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        return;
    }
    let background = std::env::args().any(|a| a == "--bg");
    if background {
        if !win::single_instance("Local\\TecladoRGB.bg") {
            return;
        }
        let dll = win::exe_dir().join("InsydeDCHU.dll");
        let keyboard = match dchu::Dchu::load(&dll) {
            Ok(k) => k,
            Err(e) => {
                win::error_box(&format!("No puedo cargar InsydeDCHU.dll.\n\n{e}"));
                return;
            }
        };
        // Si algo falla, que los ventiladores no se queden en máximo ni en la curva personalizada.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            dchu::restore_fan_auto();
            default_hook(info);
        }));
        effects::start(keyboard);
        hotkeys::start();
        tray::run();
    } else {
        win::ensure_background();
        if std::env::var_os("UNIC_SHOT").is_none() && !win::single_instance("Local\\TecladoRGB.panel") {
            // Ya hay un panel abierto: se trae al frente en vez de salir sin más.
            win::focus_panel();
            return;
        }
        panel::run();
    }
}
