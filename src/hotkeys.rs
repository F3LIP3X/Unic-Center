//! Teclas Fn sin FnKey.
//!
//! El driver de Clevo (AcpiBridge, se queda instalado) avisa de cada tecla Fn a quien tenga abierto
//! su dispositivo: se le da un evento con la IOCTL 0x322404 y, cada vez que se activa, la IOCTL
//! 0x322408 devuelve el código de la última tecla (no hay cola: un código por aviso).
//! El dispositivo se abre en exclusiva, así que lo tiene o FnKey o Unic Center: si FnKey lo tiene,
//! esperamos y lo volvemos a intentar; si lo tenemos nosotros, FnKey no recibe nada (no se duplica).
//!
//! Códigos de este portátil (G5 KF, OutLog del 07/12/2026):
//!   129/130 luz del teclado -/+   159 luz encendida/apagada   131 tecla de la luz (abre el panel)
//!   246/247 cámara no/sí          134 modo avión              143/107 Fn+1, ventiladores máximo/auto (112 en otros)
//!   252/253 touchpad no/sí (lo cambiamos nosotros)   93 touchpad con FnKey (ya cambiado; solo el aviso)
//!   201/202 Bloq Mayús no/sí (solo el aviso)

use crate::controls::{self, Controls};
use crate::dchu::{enable_fn_events, FanMode};
use crate::effects::RESUMES;
use crate::settings::Settings;
use crate::osd::{Icon, Osd};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows_sys::Win32::System::IO::DeviceIoControl;

const DEVICE: &str = r"\\?\ACPI#CLV0001#1#{86994c74-ad43-4812-b7e7-0c420b5c5fd7}";
const IOCTL_WAIT: u32 = 0x0032_2404;
const IOCTL_READ: u32 = 0x0032_2408;
/// Cada cuánto se vuelve a pedir al portátil que avise de las teclas.
const ENABLE_EVERY: Duration = Duration::from_secs(60);

/// Apunta un fallo en fn.log solo si es distinto del anterior (se reintenta cada 5 s).
fn note_error(what: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let e = std::io::Error::last_os_error();
    let msg = format!("no pude {what}: {e}");
    let mut last = LAST.lock().unwrap();
    if *last != msg {
        log(0, &msg);
        *last = msg;
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn start() {
    crate::osd::start();
    // Un hilo solo escucha el driver y otro hace las acciones: si una acción tarda
    // (modo avión, DLL de Clevo...), las teclas siguientes no se pierden.
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    // Último brillo encendido conocido: al arrancar y cada vez que cambie el config.json
    // (el panel también toca la luz), para que la tecla de encender/apagar vuelva a ese nivel.
    let note_level = || {
        if let Ok(Settings { brightness: b @ 1.., .. }) = Settings::load() {
            LAST_ON.store(b.min(4), Ordering::Relaxed);
        }
    };
    note_level();
    std::thread::spawn(move || {
        let mut seen = crate::settings::modified();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = crate::settings::modified();
            if now != seen {
                seen = now;
                note_level();
            }
        }
    });
    std::thread::spawn(move || {
        let mut ctl: Option<Controls> = None;
        let mut ctl_err = String::new();
        let mut last_try = std::time::Instant::now();
        try_load(&mut ctl, &mut ctl_err);
        while let Ok(code) = rx.recv() {
            // Si InsydeDCHU.dll no cargó, se reintenta con las teclas siguientes (cada 5 s como mucho).
            if ctl.is_none() && !is_ignored(code) && last_try.elapsed() >= Duration::from_secs(5) {
                last_try = std::time::Instant::now();
                try_load(&mut ctl, &mut ctl_err);
            }
            handle(code, ctl.as_ref(), &ctl_err);
        }
    });
    std::thread::spawn(move || {
        loop {
            listen(&tx);
            // Lo tiene FnKey (o falló): otro intento en un rato.
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// Carga los controles de Clevo; si falla, guarda el motivo (y lo apunta en fn.log si es nuevo).
fn try_load(ctl: &mut Option<Controls>, err: &mut String) {
    match Controls::load(&crate::win::exe_dir()) {
        Ok(c) => {
            if !err.is_empty() {
                log(0, "Controls: cargado tras un fallo anterior");
            }
            err.clear();
            *ctl = Some(c);
        }
        Err(e) => {
            let msg = format!("no pude cargar Controls (InsydeDCHU.dll): {e}");
            if *err != msg {
                log(0, &msg);
            }
            *err = msg;
        }
    }
}

/// Códigos que se ignoran a propósito (ruido del driver): ni se apuntan ni hacen nada.
fn is_ignored(code: u32) -> bool {
    matches!(code, 250 | 251 | 215)
}

/// Abre el dispositivo y atiende teclas hasta que algo falle.
fn listen(tx: &std::sync::mpsc::Sender<u32>) {
    unsafe {
        let dev = CreateFileW(
            wide(DEVICE).as_ptr(),
            0xC000_0000, // lectura y escritura
            0,           // en exclusiva, como FnKey
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if dev == INVALID_HANDLE_VALUE {
            note_error("abrir el driver");
            return;
        }
        let ev = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        let mut out = [0u8; 256];
        let mut ret = 0u32;
        let ok = DeviceIoControl(
            dev,
            IOCTL_WAIT,
            &ev as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&ev) as u32,
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut ret,
            std::ptr::null_mut(),
        );
        if ok == 0 {
            note_error("registrar el aviso");
        }
        if ok != 0 {
            log(0, "teclas Fn: escuchando el driver");
            let resumes = RESUMES.load(Ordering::SeqCst);
            // Al arrancar, la DLL la carga otro hilo: hasta que esté se reintenta cada segundo.
            let mut enabled_at: Option<std::time::Instant> = None;
            loop {
                // Se repite de vez en cuando por si otra orden al portátil los ha desactivado.
                if enabled_at.is_none_or(|t| t.elapsed() >= ENABLE_EVERY) && enable_fn_events() {
                    if enabled_at.is_none() {
                        log(0, "teclas Fn: avisos pedidos al portátil");
                    }
                    enabled_at = Some(std::time::Instant::now());
                }
                match WaitForSingleObject(ev, 1000) {
                    WAIT_OBJECT_0 => {}
                    WAIT_TIMEOUT => {
                        // Tras una suspensión se empieza de cero: abrir, registrar y activar.
                        if RESUMES.load(Ordering::SeqCst) != resumes {
                            break;
                        }
                        continue;
                    }
                    _ => break,
                }
                ResetEvent(ev);
                let mut code = 0i64;
                let ok = DeviceIoControl(
                    dev,
                    IOCTL_READ,
                    std::ptr::null(),
                    0,
                    (&mut code as *mut i64).cast(),
                    8,
                    &mut ret,
                    std::ptr::null_mut(),
                );
                if ok == 0 {
                    break;
                }
                if tx.send(code as u32).is_err() {
                    break;
                }
            }
        }
        CloseHandle(ev);
        CloseHandle(dev);
    }
}

static LAST_ON: AtomicU8 = AtomicU8::new(4);

fn handle(code: u32, ctl: Option<&Controls>, ctl_err: &str) {
    if is_ignored(code) {
        log(code, "sin acción");
        return;
    }
    let osd = |icon, on, title: &str, sub: &str| Some(Osd { icon, on, title: title.into(), sub: sub.into(), level: None });
    let shown: Option<Osd> = match code {
        129 | 130 | 159 => {
            let saved = Settings::update(|s| {
                if s.brightness > 0 {
                    LAST_ON.store(s.brightness, Ordering::Relaxed);
                }
                s.brightness = match code {
                    129 => s.brightness.saturating_sub(1),
                    130 => s.brightness.saturating_add(1).min(4),
                    _ if s.brightness > 0 => 0,
                    _ => LAST_ON.load(Ordering::Relaxed).clamp(1, 4),
                };
            });
            match saved {
                Ok(Settings { brightness: b, .. }) => Some(Osd {
                    icon: Icon::KbLight,
                    on: b > 0,
                    title: "Luz del teclado".into(),
                    sub: if b == 0 { "Apagada".into() } else { format!("{} %", b as u32 * 25) },
                    level: Some(b),
                }),
                Err(e) => {
                    log(code, &e);
                    osd(Icon::KbLight, false, "Luz del teclado", "No se pudo guardar")
                }
            }
        }
        131 => {
            crate::win::open_panel();
            None
        }
        246 | 247 => {
            let on = code == 247;
            match ctl {
                Some(c) => {
                    c.set_camera(on);
                    osd(Icon::Camera, on, "Cámara", if on { "Activada" } else { "Desactivada" })
                }
                None => {
                    log(code, &format!("cámara: sin controles de Clevo ({ctl_err})"));
                    osd(Icon::Camera, false, "Cámara", "No disponible")
                }
            }
        }
        134 => {
            let on = !controls::airplane_on().unwrap_or(false);
            match ctl {
                Some(c) if c.set_airplane(on) => osd(Icon::Airplane, on, "Modo avión", if on { "Activado" } else { "Desactivado" }),
                Some(_) => osd(Icon::Airplane, false, "Modo avión", "Falta InsydeAirplanemodehid.dll"),
                None => {
                    log(code, &format!("modo avión: sin controles de Clevo ({ctl_err})"));
                    osd(Icon::Airplane, false, "Modo avión", "No disponible")
                }
            }
        }
        143 | 107 | 112 => {
            let max = code == 143;
            match Settings::update(|s| s.fan = Some(if max { FanMode::Max } else { FanMode::Auto })) {
                Ok(_) => osd(Icon::Fan, max, "Ventiladores", if max { "Al máximo" } else { "Automático" }),
                Err(e) => {
                    log(code, &e);
                    osd(Icon::Fan, false, "Ventiladores", "No se pudo guardar")
                }
            }
        }
        93 | 252 | 253 => {
            // Con 252/253 el portátil solo dice el estado que toca: Windows no cambia nada por su
            // cuenta. Se sigue el código (no se alterna) para no quedar al revés que el portátil.
            if code != 93 {
                controls::switch_touchpad(code == 253);
            }
            // Esperamos a que Windows apunte el cambio.
            std::thread::sleep(Duration::from_millis(350));
            controls::touchpad_enabled().and_then(|on| osd(Icon::Touchpad, on, "Touchpad", if on { "Activado" } else { "Desactivado" }))
        }
        201 => osd(Icon::Caps, false, "Bloq Mayús", "Desactivado"),
        202 => osd(Icon::Caps, true, "Bloq Mayús", "Activado"),
        _ => None,
    };
    match shown {
        Some(o) => {
            log(code, &format!("{} · {}", o.title, o.sub));
            crate::osd::show(o);
        }
        None => log(code, "-"),
    }
}

/// Apunta cada tecla en %APPDATA%\TecladoRGB\fn.log (para probar y ver códigos nuevos).
fn log(code: u32, what: &str) {
    crate::settings::log_line(code, what);
}

