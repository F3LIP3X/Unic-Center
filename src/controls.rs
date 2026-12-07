//! Interruptores del portátil que tenía «Preferencia» en el GIGABYTE Control Center (CC40.exe,
//! dentro del paquete CLEVOCO.FnhotkeysandOSD 7.103.2.0). Órdenes sacadas de su código
//! descompilado (clase `_0002_2009` y página `I11lI1lIiI1I`), no inventadas:
//!
//!   Bloqueo Fn / bloqueo Win / intercambio Win-Fn:
//!       ReadAppSettings(1, 36|37|38, 1)            estado guardado (Fn: 1 sí, 2 no; Win: 2 sí, 1 no;
//!                                                  intercambio: 1 sí, 2 no)
//!       WriteAppSettings(1, 36, 3, [fn, win, swap])
//!       SetDCHU_DataEx(4, [25, fn, win, swap, 0, 0], 256, salida)
//!   Cámara:   ReadAppSettings(1, 6, 1) (1 encendida) · WriteAppSettings(1, 6, 1, [v]) · SetDCHU_Data(34, v)
//!   Touchpad: atajo de Windows Ctrl+Win+F24 (lo alterna) · WriteAppSettings(1, 10, 1, [v]);
//!             estado en HKCU\...\PrecisionTouchPad\Status «Enabled».
//!   Modo avión: SetDCHU_Data(121, [v, 0, 0, 26]) · InsydeAirplanemodehid.dll SetAirplaneMode(v) ·
//!             SetDCHU_Data(109, 0); estado en HKLM\SYSTEM\...\RadioManagement\SystemRadioState.
//!
//! Se aplican al momento, como las teclas Fn (no esperan a «Aplicar»): su estado puede cambiar
//! también desde el teclado.

use libloading::Library;
use std::path::Path;

type SetDchuData = unsafe extern "C" fn(i32, *const u8, i32) -> i32;
type SetDchuDataEx = unsafe extern "C" fn(i32, *const u8, i32, *mut u8) -> i32;
type AppSettings = unsafe extern "C" fn(i32, i32, i32, *mut u8) -> i32;
type SetAirplane = unsafe extern "C" fn(i32) -> i32;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct State {
    pub fn_lock: Option<bool>,
    pub win_lock: Option<bool>,
    pub swap: Option<bool>,
    pub camera: Option<bool>,
    pub touchpad: Option<bool>,
    pub airplane: Option<bool>,
}

pub struct Controls {
    _lib: Library,
    set: SetDchuData,
    set_ex: SetDchuDataEx,
    read_app: AppSettings,
    write_app: AppSettings,
    air: Option<(Library, SetAirplane)>,
}

unsafe impl Send for Controls {}

impl Controls {
    pub fn load(dir: &Path) -> Result<Self, String> {
        unsafe {
            let lib = Library::new(dir.join("InsydeDCHU.dll")).map_err(|e| e.to_string())?;
            let set = *lib.get::<SetDchuData>(b"SetDCHU_Data\0").map_err(|e| e.to_string())?;
            let set_ex = *lib.get::<SetDchuDataEx>(b"SetDCHU_DataEx\0").map_err(|e| e.to_string())?;
            let read_app = *lib.get::<AppSettings>(b"ReadAppSettings\0").map_err(|e| e.to_string())?;
            let write_app = *lib.get::<AppSettings>(b"WriteAppSettings\0").map_err(|e| e.to_string())?;
            let air = Library::new(dir.join("InsydeAirplanemodehid.dll"))
                .ok()
                .and_then(|l| l.get::<SetAirplane>(b"SetAirplaneMode\0").ok().map(|f| *f).map(|f| (l, f)));
            Ok(Controls { _lib: lib, set, set_ex, read_app, write_app, air })
        }
    }

    fn app(&self, a: i32, b: i32) -> u8 {
        let mut buf = [0u8; 4096];
        crate::dchu::locked(|| unsafe { (self.read_app)(a, b, 1, buf.as_mut_ptr()) });
        buf[0]
    }

    pub fn read(&self) -> State {
        let tri = |v: u8, on: u8, off: u8| if v == on { Some(true) } else if v == off { Some(false) } else { None };
        State {
            fn_lock: tri(self.app(1, 36), 1, 2),
            win_lock: tri(self.app(1, 37), 2, 1),
            swap: tri(self.app(1, 38), 1, 2),
            camera: Some(self.app(1, 6) != 0),
            touchpad: touchpad_enabled(),
            airplane: airplane_on(),
        }
    }

    /// Bloqueo Fn, bloqueo Win e intercambio Win-Fn van juntos en la misma orden.
    pub fn set_keys(&self, fn_lock: bool, win_lock: bool, swap: bool) {
        let v = [if fn_lock { 1 } else { 2 }, if win_lock { 2 } else { 1 }, if swap { 1 } else { 2 }];
        let mut store = [v[0], v[1], v[2], 0];
        let mut input = [0u8; 256];
        input[0] = 25;
        input[1..4].copy_from_slice(&v);
        let mut out = vec![0u8; 4096];
        crate::dchu::locked(|| unsafe {
            (self.write_app)(1, 36, 3, store.as_mut_ptr());
            (self.set_ex)(4, input.as_ptr(), 256, out.as_mut_ptr());
        });
    }

    pub fn set_camera(&self, on: bool) {
        let mut b = [on as u8, 0, 0, 0];
        let v = (on as u32).to_le_bytes();
        crate::dchu::locked(|| unsafe {
            (self.write_app)(1, 6, 1, b.as_mut_ptr());
            (self.set)(34, v.as_ptr(), 4);
        });
    }

    pub fn set_touchpad(&self, on: bool) {
        if touchpad_enabled() != Some(on) {
            press_touchpad_toggle();
        }
        let mut b = [on as u8, 0, 0, 0];
        crate::dchu::locked(|| unsafe { (self.write_app)(1, 10, 1, b.as_mut_ptr()) });
    }

    /// Devuelve false si falta InsydeAirplanemodehid.dll.
    pub fn set_airplane(&self, on: bool) -> bool {
        let Some((_, f)) = &self.air else { return false };
        let sub = [on as u8, 0, 0, 26];
        let zero = [0u8; 4];
        crate::dchu::locked(|| unsafe {
            (self.set)(121, sub.as_ptr(), 4);
            f(on as i32);
            (self.set)(109, zero.as_ptr(), 4);
        });
        true
    }
}

pub(crate) fn touchpad_enabled() -> Option<bool> {
    let k = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\PrecisionTouchPad\\Status")
        .ok()?;
    k.get_value::<u32, _>("Enabled").ok().map(|v| v != 0)
}

pub(crate) fn airplane_on() -> Option<bool> {
    let k = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\RadioManagement\\SystemRadioState")
        .ok()?;
    k.get_value::<u32, _>("").ok().map(|v| v != 0)
}

/// Ctrl+Win+F24: el atajo de Windows que enciende y apaga el touchpad de precisión.
fn press_touchpad_toggle() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP};
    const CTRL: u8 = 0x11;
    const LWIN: u8 = 0x5B;
    const F24: u8 = 0x87;
    unsafe {
        for k in [CTRL, LWIN, F24] {
            keybd_event(k, 0, 0, 0);
        }
        for k in [CTRL, LWIN, F24] {
            keybd_event(k, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn read_state() {
        let dir = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("TecladoRGB");
        let c = super::Controls::load(&dir).unwrap();
        println!("{:?}", c.read());
    }
}
