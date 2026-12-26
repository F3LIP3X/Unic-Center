//! Luz nocturna de Windows. No hay función pública para manejarla: se escribe en el registro lo
//! mismo que escribe Configuración, y Windows lo aplica al momento (con su transición suave).
//!
//! Dos valores binarios (Bond compacto) dentro de CloudStore, vistos en Windows 11 26300 al usar
//! los controles de Configuración:
//!   cabecera  43 42 01 00 0A 02 01 00 2A 06 <segundos Unix> 2A 2B 0E <largo> <cuerpo> 00 00 00
//!   estado    43 42 01 00 [10 00 = encendida] D0 0A 02 C6 14 <FILETIME> 00
//!   ajustes   43 42 01 00 ... horario ... [CF 28 <temperatura en K, zigzag>] CA 32 ... 00
//! Los números van en base 128, primero los 7 bits bajos.

use std::time::{Duration, SystemTime};
use winreg::enums::{RegType, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::{RegKey, RegValue};

const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current";
const STATE: &str = "bluelightreductionstate";
const SETTINGS: &str = "settings";

const MAGIC: [u8; 4] = [0x43, 0x42, 0x01, 0x00];
const HEAD: [u8; 10] = [0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06];
const TEMP: [u8; 2] = [0xCF, 0x28];
const AFTER_TEMP: [u8; 2] = [0xCA, 0x32];
/// Ajustes de fábrica (sin horario), por si nunca se ha usado la luz nocturna.
const DEFAULT_BODY: [u8; 21] = [
    0x43, 0x42, 0x01, 0x00, 0xCA, 0x14, 0x0E, 0x15, 0x00, 0xCA, 0x1E, 0x0E, 0x07, 0x00, 0xCA, 0x32, 0x00, 0xCA, 0x3C, 0x00, 0x00,
];

/// Temperatura (K) de cada nivel: suave, medio (la de fábrica de Windows) y fuerte.
const KELVIN: [u16; 3] = [5200, 4000, 2800];
const DEFAULT_K: u16 = 4000;

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Número y bytes que ocupa.
fn get(b: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for (i, x) in b.iter().take(10).enumerate() {
        v |= ((x & 0x7F) as u64) << (7 * i);
        if x & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

fn wrap(body: &[u8], secs: u64) -> Vec<u8> {
    let mut v = HEAD.to_vec();
    put(&mut v, secs);
    v.extend([0x2A, 0x2B, 0x0E]);
    put(&mut v, body.len() as u64);
    v.extend(body);
    v.extend([0, 0, 0]);
    v
}

/// (segundos, cuerpo). None si está vacío (nunca usada) o no es el formato conocido.
fn unwrap(blob: &[u8]) -> Option<(u64, &[u8])> {
    let rest = blob.strip_prefix(&HEAD[..])?;
    let (secs, n) = get(rest)?;
    let rest = rest[n..].strip_prefix(&[0x2A, 0x2B, 0x0E][..])?;
    let (len, n) = get(rest)?;
    let body = rest[n..].get(..len as usize)?;
    body.starts_with(&MAGIC).then_some((secs, body))
}

fn state_body(on: bool, filetime: u64) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    if on {
        b.extend([0x10, 0x00]);
    }
    b.extend([0xD0, 0x0A, 0x02, 0xC6, 0x14]);
    put(&mut b, filetime);
    b.push(0);
    b
}

fn is_on(body: &[u8]) -> bool {
    body[MAGIC.len()..].starts_with(&[0x10, 0x00])
}

fn find(b: &[u8], what: [u8; 2]) -> Option<usize> {
    b.windows(2).position(|w| w == what)
}

fn kelvin(body: &[u8]) -> Option<u16> {
    let (z, _) = get(&body[find(body, TEMP)? + 2..])?;
    u16::try_from(z / 2).ok()
}

/// Los mismos ajustes (horario incluido) con otra temperatura.
fn with_kelvin(body: &[u8], k: u16) -> Option<Vec<u8>> {
    let mut b = body.to_vec();
    if let Some(i) = find(&b, TEMP) {
        let (_, n) = get(&b[i + 2..])?;
        b.drain(i..i + 2 + n);
    }
    let mut t = TEMP.to_vec();
    put(&mut t, k as u64 * 2);
    let at = find(&b, AFTER_TEMP)?;
    b.splice(at..at, t);
    Some(b)
}

fn nearest(k: u16) -> u8 {
    (0..KELVIN.len()).min_by_key(|i| KELVIN[*i].abs_diff(k)).unwrap_or(0) as u8 + 1
}

fn key(name: &str, access: u32) -> std::io::Result<RegKey> {
    let p = format!("{STORE}\\default$windows.data.bluelightreduction.{name}\\windows.data.bluelightreduction.{name}");
    RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(p, access)
}

fn read(name: &str) -> Option<Vec<u8>> {
    Some(key(name, KEY_READ).ok()?.get_raw_value("Data").ok()?.bytes)
}

fn write(name: &str, bytes: Vec<u8>) -> Result<(), String> {
    key(name, KEY_SET_VALUE)
        .and_then(|k| k.set_raw_value("Data", &RegValue { bytes, vtype: RegType::REG_BINARY }))
        .map_err(|e| format!("luz nocturna ({name}): {e}"))
}

/// Nivel que tiene puesto Windows: 0 apagada, 1 suave, 2 medio, 3 fuerte. None si no se entiende.
pub fn level() -> Option<u8> {
    let state = read(STATE)?;
    let Some((_, body)) = unwrap(&state) else {
        // Recién estrenado Windows el valor está casi vacío: apagada.
        return (state.len() <= 16).then_some(0);
    };
    if !is_on(body) {
        return Some(0);
    }
    let k = read(SETTINGS).and_then(|s| unwrap(&s).and_then(|(_, b)| kelvin(b)));
    Some(nearest(k.unwrap_or(DEFAULT_K)))
}

/// Pone el nivel en Windows. No toca el horario que tenga el usuario.
pub fn set(level: u8) -> Result<(), String> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or(Duration::ZERO);
    // Windows descarta lo que no sea más nuevo que lo que ya tiene.
    let newer = |old: Option<u64>| now.as_secs().max(old.map_or(0, |s| s + 1));
    if level > 0 {
        let blob = read(SETTINGS).ok_or("esta versión de Windows no tiene luz nocturna")?;
        let (old, body) = match unwrap(&blob) {
            Some((s, b)) => (Some(s), b.to_vec()),
            None if blob.len() <= 16 => (None, DEFAULT_BODY.to_vec()),
            None => return Err("no reconozco los ajustes de la luz nocturna".into()),
        };
        let k = KELVIN[(level as usize - 1).min(KELVIN.len() - 1)];
        let body = with_kelvin(&body, k).ok_or("no reconozco los ajustes de la luz nocturna")?;
        write(SETTINGS, wrap(&body, newer(old)))?;
    }
    let old = read(STATE).ok_or("esta versión de Windows no tiene luz nocturna")?;
    let old = unwrap(&old);
    if old.is_some_and(|(_, b)| is_on(b)) != (level > 0) {
        let filetime = now.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
        write(STATE, wrap(&state_body(level > 0, filetime), newer(old.map(|o| o.0))))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split(' ').map(|x| u8::from_str_radix(x, 16).unwrap()).collect()
    }

    /// Valores reales escritos por Configuración de Windows.
    const ON: &str = "43 42 01 00 0A 02 01 00 2A 06 D3 BA BF D9 06 2A 2B 0E 15 43 42 01 00 10 00 D0 0A 02 C6 14 94 A2 DA 91 DE A9 E5 EE 01 00 00 00 00";
    const OFF: &str = "43 42 01 00 0A 02 01 00 2A 06 E0 BA BF D9 06 2A 2B 0E 13 43 42 01 00 D0 0A 02 C6 14 E8 B6 F8 D0 DE A9 E5 EE 01 00 00 00 00";
    const SET_NONE: &str = "43 42 01 00 0A 02 01 00 2A 06 88 EE B7 C2 06 2A 2B 0E 15 43 42 01 00 CA 14 0E 15 00 CA 1E 0E 07 00 CA 32 00 CA 3C 00 00 00 00 00";
    const SET_6500: &str = "43 42 01 00 0A 02 01 00 2A 06 D6 BA BF D9 06 2A 2B 0E 19 43 42 01 00 CA 14 0E 15 00 CA 1E 0E 07 00 CF 28 C8 65 CA 32 00 CA 3C 00 00 00 00 00";
    const SET_1200: &str = "43 42 01 00 0A 02 01 00 2A 06 DB BA BF D9 06 2A 2B 0E 19 43 42 01 00 CA 14 0E 15 00 CA 1E 0E 07 00 CF 28 E0 12 CA 32 00 CA 3C 00 00 00 00 00";

    #[test]
    fn estado_igual_que_windows() {
        for (blob, on) in [(ON, true), (OFF, false)] {
            let blob = hex(blob);
            let (secs, body) = unwrap(&blob).unwrap();
            assert_eq!(is_on(body), on);
            let at = body.len() - 10; // FILETIME (9 bytes) y el 00 final
            let (ft, _) = get(&body[at..]).unwrap();
            assert_eq!(wrap(&state_body(on, ft), secs), blob);
        }
    }

    #[test]
    fn temperatura_igual_que_windows() {
        let none = hex(SET_NONE);
        let (_, base) = unwrap(&none).unwrap();
        assert_eq!(base, DEFAULT_BODY);
        assert_eq!(kelvin(base), None);
        for (blob, k) in [(SET_6500, 6500), (SET_1200, 1200)] {
            let blob = hex(blob);
            let (secs, body) = unwrap(&blob).unwrap();
            assert_eq!(kelvin(body), Some(k));
            assert_eq!(wrap(&with_kelvin(base, k).unwrap(), secs), blob);
            // Cambiarla no la duplica ni toca lo demás.
            assert_eq!(with_kelvin(&with_kelvin(body, 3000).unwrap(), k).unwrap(), body);
        }
    }

    #[test]
    fn niveles_y_basura() {
        for (i, k) in KELVIN.into_iter().enumerate() {
            assert_eq!(nearest(k), i as u8 + 1);
        }
        assert_eq!((nearest(6500), nearest(1200), nearest(3956)), (1, 3, 2));
        for b in ["43 42 01 00 0A 02 01 00 2A 2A 00 00 00", "43 42", "43 42 01 00 0A 02 01 00 2A 06 88 EE B7 C2 06 2A 2B 0E 7F 43 42 01 00"] {
            assert!(unwrap(&hex(b)).is_none());
        }
    }

    /// Cambia la pantalla de verdad: apagada → fuerte → suave → como estaba.
    #[test]
    #[ignore]
    fn luz_real() {
        let before = level().unwrap();
        for l in [3, 1, 0, before] {
            set(l).unwrap();
            assert_eq!(level(), Some(l));
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}
