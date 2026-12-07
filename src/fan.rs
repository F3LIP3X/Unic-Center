//! Curva personalizada de ventiladores (modo 6 "Custom" de FanSpeedSetting).
//!
//! Todo sale del código descompilado de FanSpeedSetting 7.87.0.0 y de FnKey, y del registro
//! "OutLog" de este portátil (12:31–12:37 del 07/12/2026):
//!
//! * Cada ventilador tiene 4 puntos (temperatura °C, ventilador %):
//!   P1 = (T1, D1) lo da el firmware (GetDCHU_Data_Buffer(13)) y la app oficial no deja moverlo;
//!   P2 y P3 son los únicos que se arrastran (`l1IIi1iiI1III`, manejadores de los puntos 2 y 3);
//!   P4 = (100 °C, 100 %) fijo (`_0002 = 100; _000F_2002 = 100`).
//!   Registro: "Fan_CPU.T1=45 T2=60 T3=80 T4=100 / D1=28 D2=50 D3=66 D4=100".
//! * Reglas del editor oficial: enteros, T1 < T2 < T3 < T4 y D1 < D2 < D3 < D4 (al arrastrar,
//!   cada punto queda entre sus vecinos con al menos 1 °C y 1 % de separación) y
//!   0 < valores <= 100 (`l1IIi1iiI1III._0003(_0003)` rechaza lo demás).
//! * Ventiladores: procesador (sección 16 del búfer 13), gráfica 1 (24) y gráfica 2 (32);
//!   buf[12] = número de ventiladores; buf[43] bit 1 = sin tabla personalizada.
//! * Envío: SetDCHU_Data(14, tabla[256], 256) (`_0002_2002._000F()`, FnKey `_0006()`).
//! * Guardado: WriteAppSettings(4, 0, 256) (`_0002_2002._0005()`); FnKey lo lee al arrancar
//!   (`_000F()`) y vuelve a mandar la tabla con SetDCHU_Data(14) (`_0006()`).
//! * Modo: SetDCHU_Data(0x79, [6, 0, 0, 1]) + WriteAppSettings(4, 5, 1, [6])
//!   (`_0006_0005._0003(Custom)`; registro "SetWMI CMD=121 SubCMD=1 Data=6 / Custom").

use serde::{Deserialize, Serialize};

/// Desplazamientos de cada ventilador en el búfer 13 (procesador, gráfica 1, gráfica 2).
const BUF13_FAN: [usize; 3] = [16, 24, 32];
/// Bloque de cada ventilador en AppSettings(4, 0, 256).
const APP_FAN: [usize; 3] = [16, 34, 52];

/// Lo que se puede mover de una curva: P2 y P3.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Curve {
    pub t2: u8,
    pub d2: u8,
    pub t3: u8,
    pub d3: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Curves {
    pub cpu: Curve,
    pub gpu: Curve,
}

impl Curves {
    /// Preajuste "F3LIP3X": silencioso hasta ~60 °C (sube despacio desde el mínimo del
    /// firmware), progresivo hasta 72 °C y agresivo hasta el 99 % a 85 °C
    /// (el 100 % lo fija el firmware en 100 °C; el punto 3 no puede llegar a 100 %).
    pub const PRESET: Curves = Curves {
        cpu: Curve { t2: 72, d2: 50, t3: 85, d3: 99 },
        gpu: Curve { t2: 72, d2: 50, t3: 85, d3: 99 },
    };

    pub fn get(&self, gpu: bool) -> &Curve {
        if gpu {
            &self.gpu
        } else {
            &self.cpu
        }
    }

    pub fn get_mut(&mut self, gpu: bool) -> &mut Curve {
        if gpu {
            &mut self.gpu
        } else {
            &mut self.cpu
        }
    }
}

impl Default for Curves {
    fn default() -> Self {
        Curves::PRESET
    }
}

/// Punto fijo y valores de fábrica de un ventilador, leídos del búfer 13.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Base {
    pub t1: u8,
    pub d1: u8,
    pub t2_def: u8,
    pub d2_def: u8,
    pub t3_def: u8,
    pub d3_def: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bases {
    pub count: u8,
    pub cpu: Base,
    pub gpu: Base,
}

impl Bases {
    pub fn get(&self, gpu: bool) -> &Base {
        if gpu {
            &self.gpu
        } else {
            &self.cpu
        }
    }
}

/// Math.Round(x, 0) de .NET: redondeo al par.
fn round_even(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// 0..255 -> % como `(byte)Math.Round(v / 255.0 * 100.0, 0)`.
fn raw_to_pct(v: u8) -> u8 {
    round_even(v as f64 / 255.0 * 100.0) as u8
}

/// % -> 0..255 como `(byte)Math.Round(v / 100.0 * 255.0, 0)`.
fn pct_to_raw(v: u8) -> u8 {
    round_even(v as f64 / 100.0 * 255.0) as u8
}

/// Pendiente del tramo como `_0002_2002._0008()`:
/// `(int)Math.Round((double)(dB - dA) / (double)(tB - tA) * 2.55 * 16.0, 0)`.
fn slope(d_a: u8, d_b: u8, t_a: u8, t_b: u8) -> u16 {
    let v = (d_b as f64 - d_a as f64) / (t_b as f64 - t_a as f64) * 2.55 * 16.0;
    round_even(v).clamp(0, u16::MAX as i64) as u16
}

/// Ajuste de los valores de fábrica que hace `_0002_2002._0006()` para que D1 < D2 < D3 < 100.
fn fix_defaults(d1: u8, d2: u8, d3: u8) -> (u8, u8) {
    let (d1, mut d2, mut d3, d4) = (d1 as i32, d2 as i32, d3 as i32, 100);
    if d1 >= d2 {
        d2 = d1 + 1;
        if d2 >= d3 {
            d3 = d2 + 1;
        }
        if d3 >= d4 {
            d3 = d4 - 1;
        }
    }
    if d2 >= d3 {
        d3 = d2 + 1;
        if d3 >= d4 {
            d3 = d4 - 1;
        }
        if d2 >= d3 {
            d2 = d3 - 1;
        }
    }
    if d3 >= d4 {
        d3 -= 1;
        if d2 >= d3 {
            d2 = d3 - 1;
        }
    }
    (d2.clamp(0, 255) as u8, d3.clamp(0, 255) as u8)
}

fn parse_fan(buf: &[u8; 256], off: usize) -> Base {
    let d1 = raw_to_pct(buf[off + 1]);
    let (d2_def, d3_def) = fix_defaults(d1, raw_to_pct(buf[off + 3]), raw_to_pct(buf[off + 5]));
    Base { t1: buf[off], d1, t2_def: buf[off + 2], d2_def, t3_def: buf[off + 4], d3_def }
}

/// Lee el búfer 13 como `_0002_2002._0006()`. Solo se acepta lo que se ha visto en este
/// portátil: 2 ventiladores (procesador y gráfica) y la sección de la gráfica 2 vacía.
pub fn parse_table(buf: &[u8; 256]) -> Result<Bases, String> {
    let count = buf[12];
    if (buf[43] >> 1) & 1 == 1 {
        return Err("El firmware no admite curva personalizada".into());
    }
    if count != 2 {
        return Err(format!("El firmware informa de {count} ventiladores (se esperan 2)"));
    }
    // Sin tercer ventilador la BIOS rellena esa zona con [0, 0, 100, 255, 100, 255]:
    // T1 = D1 = 0 significa "no existe" (mismo criterio de tabla vacía que la app oficial).
    let g2 = BUF13_FAN[2];
    if buf[g2] != 0 || buf[g2 + 1] != 0 {
        return Err("Hay datos de un tercer ventilador; no se toca".into());
    }
    let bases = Bases { count, cpu: parse_fan(buf, BUF13_FAN[0]), gpu: parse_fan(buf, BUF13_FAN[1]) };
    for b in [&bases.cpu, &bases.gpu] {
        if b.t1 == 0 || b.d1 == 0 || b.t1 >= 98 || b.d1 >= 98 {
            return Err("El punto fijo del firmware no es válido".into());
        }
    }
    Ok(bases)
}

/// Temperatura a la que la curva debe ir ya casi al máximo (límite propio de seguridad).
pub const SAFE_TEMP: u8 = 85;
/// Ventilador mínimo a SAFE_TEMP. 100 % no es posible: el punto 3 debe quedar por debajo del
/// punto fijo (100 °C, 100 %), así que el máximo alcanzable a 85 °C es el 99 %.
pub const SAFE_DUTY: f32 = 99.0;

/// % del ventilador a una temperatura según la curva (None por debajo de T1: lo decide el firmware).
pub fn duty_at(base: &Base, c: &Curve, t: f32) -> Option<f32> {
    let pts = [
        (base.t1 as f32, base.d1 as f32),
        (c.t2 as f32, c.d2 as f32),
        (c.t3 as f32, c.d3 as f32),
        (100.0, 100.0),
    ];
    if t < pts[0].0 {
        return None;
    }
    for w in pts.windows(2) {
        if t <= w[1].0 {
            let k = if w[1].0 > w[0].0 { (t - w[0].0) / (w[1].0 - w[0].0) } else { 1.0 };
            return Some(w[0].1 + (w[1].1 - w[0].1) * k);
        }
    }
    Some(100.0)
}

/// D3 mínimo para cumplir SAFE_DUTY a SAFE_TEMP con P3 en `t3` (<= SAFE_TEMP).
pub fn min_d3(t3: u8) -> u8 {
    // d3 + (100 - d3) * (85 - t3) / (100 - t3) >= 99  <=>  15·d3 >= 1400 + t3
    let need = (1400.0 + t3 as f32) / (100.0 - SAFE_TEMP as f32);
    need.ceil().min(99.0) as u8
}

/// Reglas de la app oficial más el límite de seguridad. Se comprueba antes de enviar nada.
pub fn validate(base: &Base, c: &Curve) -> Result<(), String> {
    let ok_t = base.t1 < c.t2 && c.t2 < c.t3 && c.t3 < 100;
    let ok_d = base.d1 < c.d2 && c.d2 < c.d3 && c.d3 < 100;
    if !ok_t || !ok_d {
        return Err("Los puntos deben subir siempre (temperatura y ventilador)".into());
    }
    if c.t3 > SAFE_TEMP || duty_at(base, c, SAFE_TEMP as f32).unwrap_or(0.0) < SAFE_DUTY - 0.001 {
        return Err(format!("A {SAFE_TEMP} °C el ventilador debe ir al 99 % o más"));
    }
    Ok(())
}

/// Curva de un paso de la subida progresiva a "máximo": P2 = (T1 + 1, `d2`) y P3 = (85 °C, 99 %).
/// Por encima de T1 + 1 el ventilador va como mínimo al % de `d2`, y cumple siempre `validate`
/// (P3 fijo en el límite de seguridad). `d2` se recorta a lo que permite la app oficial.
pub fn ramp_curve(base: &Base, d2: f32) -> Curve {
    let lo = base.d1 as f32 + 1.0;
    Curve {
        t2: base.t1.saturating_add(1),
        d2: d2.clamp(lo, 98.0).round() as u8,
        t3: SAFE_TEMP,
        d3: 99,
    }
}

/// Ajusta un punto arrastrado a lo que permiten la app oficial y el límite de seguridad.
/// `which` = 2 o 3. Devuelve la curva corregida.
pub fn constrain(base: &Base, mut c: Curve, which: u8, t: i32, d: i32) -> Curve {
    if which == 2 {
        let t_hi = c.t3 as i32 - 1;
        let d_hi = c.d3 as i32 - 1;
        c.t2 = t.clamp(base.t1 as i32 + 1, t_hi.max(base.t1 as i32 + 1)) as u8;
        c.d2 = d.clamp(base.d1 as i32 + 1, d_hi.max(base.d1 as i32 + 1)) as u8;
    } else {
        let t3 = t.clamp((c.t2 as i32 + 1).min(SAFE_TEMP as i32), SAFE_TEMP as i32);
        let lo = (min_d3(t3 as u8) as i32).max(c.d2 as i32 + 1).min(99);
        c.t3 = t3 as u8;
        c.d3 = d.clamp(lo, 99) as u8;
    }
    c
}

/// Tabla de SetDCHU_Data(14, ..., 256) como `_0002_2002._000F()`:
/// [2..5] cpu T2, D2·2.55, T3, D3·2.55; [6..9] gráfica 1; [10..13] gráfica 2 (aquí 0, no existe);
/// [14..19] pendientes cpu (big endian, 3 × u16); [20..25] gráfica 1; [26..31] gráfica 2.
pub fn build_table(bases: &Bases, curves: &Curves) -> [u8; 256] {
    let mut a = [0u8; 256];
    for (i, (b, c)) in [(&bases.cpu, &curves.cpu), (&bases.gpu, &curves.gpu)].into_iter().enumerate() {
        let p = 2 + i * 4;
        a[p] = c.t2;
        a[p + 1] = pct_to_raw(c.d2);
        a[p + 2] = c.t3;
        a[p + 3] = pct_to_raw(c.d3);
        let s = 14 + i * 6;
        for (k, v) in slopes(b, c).into_iter().enumerate() {
            a[s + k * 2] = (v >> 8) as u8;
            a[s + k * 2 + 1] = v as u8;
        }
    }
    a
}

fn slopes(b: &Base, c: &Curve) -> [u16; 3] {
    [
        slope(b.d1, c.d2, b.t1, c.t2),
        slope(c.d2, c.d3, c.t2, c.t3),
        slope(c.d3, 100, c.t3, 100),
    ]
}

/// Actualiza lo leído de AppSettings(4, 0, 256) con la curva, como `_0002_2002._0005()`
/// (el resto de bytes, incluidos versión y gráfica 2, se conservan):
/// [5] modo (6), [6] número de ventiladores; por ventilador desde 16 / 34:
/// +0 D1, +1 D2, +2 D3, +3 100, +4 D2 fábrica, +5 D3 fábrica, +6 T1, +7 T2, +8 T3, +9 100,
/// +10 T2 fábrica, +11 T3 fábrica, +12..+17 pendientes (little endian).
pub fn patch_app_settings(store: &mut [u8; 256], bases: &Bases, curves: &Curves, mode: u8) {
    store[5] = mode;
    store[6] = bases.count;
    for (i, (b, c)) in [(&bases.cpu, &curves.cpu), (&bases.gpu, &curves.gpu)].into_iter().enumerate() {
        let o = APP_FAN[i];
        store[o] = b.d1;
        store[o + 1] = c.d2;
        store[o + 2] = c.d3;
        store[o + 3] = 100;
        store[o + 4] = b.d2_def;
        store[o + 5] = b.d3_def;
        store[o + 6] = b.t1;
        store[o + 7] = c.t2;
        store[o + 8] = c.t3;
        store[o + 9] = 100;
        store[o + 10] = b.t2_def;
        store[o + 11] = b.t3_def;
        for (k, v) in slopes(b, c).into_iter().enumerate() {
            store[o + 12 + k * 2] = v as u8;
            store[o + 13 + k * 2] = (v >> 8) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Base {
        // Valores del registro de este portátil.
        Base { t1: 45, d1: 28, t2_def: 60, d2_def: 50, t3_def: 80, d3_def: 66 }
    }

    #[test]
    fn every_ramp_step_is_valid() {
        // De 0 a 100 % (en décimas): todas las curvas de la subida cumplen las reglas.
        for i in 0..=1000 {
            let c = ramp_curve(&base(), i as f32 / 10.0);
            assert!(validate(&base(), &c).is_ok(), "{c:?}");
        }
    }

    #[test]
    fn preset_is_valid() {
        assert!(validate(&base(), &Curves::PRESET.cpu).is_ok());
        assert!(validate(&base(), &Curves::PRESET.gpu).is_ok());
    }

    #[test]
    fn factory_curve_fails_safety_rule() {
        let c = Curve { t2: 60, d2: 50, t3: 80, d3: 66 };
        assert!(validate(&base(), &c).is_err());
    }

    #[test]
    fn non_monotonic_rejected() {
        let c = Curve { t2: 80, d2: 50, t3: 70, d3: 99 };
        assert!(validate(&base(), &c).is_err());
        let c = Curve { t2: 60, d2: 20, t3: 85, d3: 99 };
        assert!(validate(&base(), &c).is_err());
    }

    #[test]
    fn constrain_always_valid() {
        let b = base();
        let mut c = Curves::PRESET.cpu;
        for (w, t, d) in [(2, 0, 0), (2, 200, 200), (3, 0, 0), (3, 200, 200), (3, 60, 10), (2, 50, 90)] {
            c = constrain(&b, c, w, t, d);
            assert!(validate(&b, &c).is_ok(), "{w} {t} {d} -> {c:?}");
        }
    }

    #[test]
    fn rounding_matches_dotnet() {
        assert_eq!(pct_to_raw(50), 128); // 127.5 -> 128 (par)
        assert_eq!(raw_to_pct(71), 28);
        // (50-28)/(72-45)*2.55*16 = 33.24 -> 33
        assert_eq!(slope(28, 50, 45, 72), 33);
    }

    #[test]
    fn table_layout() {
        let bases = Bases { count: 2, cpu: base(), gpu: base() };
        let t = build_table(&bases, &Curves::PRESET);
        assert_eq!(&t[2..6], &[72, 128, 85, 252]);
        assert_eq!(&t[10..14], &[0, 0, 0, 0]);
        assert_eq!((t[14] as u16) << 8 | t[15] as u16, 33);
    }
}
