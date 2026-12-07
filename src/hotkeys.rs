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
//!   246/247 cámara no/sí          134 modo avión              143/112 ventiladores máximo/auto
//!   93 touchpad (lo cambia Windows con Ctrl+Win+F24; aquí solo el aviso)
//!   201/202 Bloq Mayús no/sí (solo el aviso)

use crate::controls::{self, Controls};
use crate::dchu::FanMode;
use crate::settings::Settings;
use crate::osd::{Icon, Osd};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject, INFINITE};
use windows_sys::Win32::System::IO::DeviceIoControl;

const DEVICE: &str = r"\\?\ACPI#CLV0001#1#{86994c74-ad43-4812-b7e7-0c420b5c5fd7}";
const IOCTL_WAIT: u32 = 0x0032_2404;
const IOCTL_READ: u32 = 0x0032_2408;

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
    std::thread::spawn(move || {
        let ctl = Controls::load(&crate::win::exe_dir()).ok();
        while let Ok(code) = rx.recv() {
            handle(code, ctl.as_ref());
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
            while WaitForSingleObject(ev, INFINITE) == WAIT_OBJECT_0 {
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

fn handle(code: u32, ctl: Option<&Controls>) {
    let osd = |icon, on, title: &str, sub: &str| Some(Osd { icon, on, title: title.into(), sub: sub.into(), level: None });
    let shown: Option<Osd> = match code {
        129 | 130 | 159 => {
            let mut s = Settings::load();
            if s.brightness > 0 {
                LAST_ON.store(s.brightness, Ordering::Relaxed);
            }
            s.brightness = match code {
                129 => s.brightness.saturating_sub(1),
                130 => (s.brightness + 1).min(4),
                _ if s.brightness > 0 => 0,
                _ => LAST_ON.load(Ordering::Relaxed).clamp(1, 4),
            };
            s.save();
            let b = s.brightness;
            Some(Osd {
                icon: Icon::KbLight,
                on: b > 0,
                title: "Luz del teclado".into(),
                sub: if b == 0 { "Apagada".into() } else { format!("{} %", b as u32 * 25) },
                level: Some(b),
            })
        }
        131 => {
            crate::win::open_panel();
            None
        }
        246 | 247 => {
            let on = code == 247;
            if let Some(c) = ctl {
                c.set_camera(on);
            }
            osd(Icon::Camera, on, "Cámara", if on { "Activada" } else { "Desactivada" })
        }
        134 => {
            let on = !controls::airplane_on().unwrap_or(false);
            match ctl {
                Some(c) if c.set_airplane(on) => osd(Icon::Airplane, on, "Modo avión", if on { "Activado" } else { "Desactivado" }),
                _ => osd(Icon::Airplane, false, "Modo avión", "Falta InsydeAirplanemodehid.dll"),
            }
        }
        143 | 112 => {
            let mut s = Settings::load();
            let max = code == 143;
            s.fan = Some(if max { FanMode::Max } else { FanMode::Auto });
            s.save();
            osd(Icon::Fan, max, "Ventiladores", if max { "Al máximo" } else { "Automático" })
        }
        93 => {
            // Windows cambia el touchpad por su cuenta; esperamos a que lo apunte.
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
    use std::io::Write;
    let p = crate::settings::path().with_file_name("fn.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 64 * 1024) {
        let _ = std::fs::remove_file(&p);
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{secs} {code} {what}");
    }
}

