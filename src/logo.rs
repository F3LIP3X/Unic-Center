// Logo de F3LIP3X Center, dibujado por código (sin archivos de imagen):
// baldosa negra redondeada, anillo con degradado RGB y ventilador blanco de tres aspas.
//
// Sin dependencias: `build.rs` lo incluye con `include!` para generar el .ico del ejecutable,
// y la app lo usa para el icono de la ventana, la bandeja, la barra de título y la intro.


use std::f32::consts::{PI, TAU};

/// Píxeles RGBA (sin premultiplicar) del logo a `n`×`n`.
pub fn rgba(n: u32) -> Vec<u8> {
    // Muestreo 4×4 por píxel para bordes suaves también a 16 px.
    const SS: u32 = 4;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0.0f32; 4]; // premultiplicado
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32;
                    let [r, g, b, a] = sample(u, v, n);
                    acc[0] += r * a;
                    acc[1] += g * a;
                    acc[2] += b * a;
                    acc[3] += a;
                }
            }
            let k = (SS * SS) as f32;
            let a = acc[3] / k;
            let px = if a > 0.0 {
                [acc[0] / k / a, acc[1] / k / a, acc[2] / k / a, a]
            } else {
                [0.0; 4]
            };
            for c in px {
                out.push((c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
    }
    out
}

/// Color en un punto (u, v ∈ 0..1). Devuelve RGBA lineal 0..1.
fn sample(u: f32, v: f32, n: u32) -> [f32; 4] {
    let (dx, dy) = (u - 0.5, v - 0.5);

    // Baldosa: cuadrado redondeado. A tamaños pequeños ocupa más para que se vea el dibujo.
    let inset = if n <= 24 { 0.0 } else { 0.03 };
    let half = 0.5 - inset;
    let radius = 0.24;
    let qx = dx.abs() - (half - radius);
    let qy = dy.abs() - (half - radius);
    let sd = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
    if sd > 0.0 {
        return [0.0; 4];
    }

    // Fondo: negro con un degradado muy leve de arriba abajo.
    let top = [0.085, 0.085, 0.10];
    let bottom = [0.015, 0.015, 0.02];
    let mut c = mix3(top, bottom, v);

    // Borde fino gris en el canto de la baldosa (solo en tamaños grandes).
    if n >= 48 && sd > -0.012 {
        c = mix3(c, [0.22, 0.22, 0.25], 0.8);
    }

    let r = dx.hypot(dy);
    // Ángulo desde arriba, en sentido horario: 0..1.
    let ang = (dx.atan2(-dy) / TAU).rem_euclid(1.0);

    // Anillo RGB con halo.
    let ring_r = 0.315;
    let ring_w = if n <= 24 { 0.05 } else { 0.034 };
    let hue = hsv(ang, 0.78, 1.0);
    let d_ring = (r - ring_r).abs();
    let glow = (-(d_ring / 0.07).powi(2)).exp() * 0.32;
    c = [c[0] + hue[0] * glow, c[1] + hue[1] * glow, c[2] + hue[2] * glow];
    if d_ring < ring_w {
        c = hue;
    }

    // Ventilador: tres aspas curvadas que salen de un buje.
    let hub = 0.062;
    let inner = 0.05;
    let outer = 0.232;
    let white = [0.95, 0.95, 0.96];
    if r < hub {
        c = white;
    } else if r < outer {
        let t = ((r - inner) / (outer - inner)).clamp(0.0, 1.0);
        let twist = 0.95 * t; // radianes de giro de la punta
        let width = 0.34 + 0.22 * t; // media anchura angular
        let theta = dx.atan2(-dy);
        for k in 0..3 {
            let centre = k as f32 * TAU / 3.0 + twist;
            let d = wrap(theta - centre).abs();
            // Punta redondeada: se estrecha en el último 15 % del radio.
            let tip = if t > 0.85 { ((1.0 - t) / 0.15).sqrt() } else { 1.0 };
            if d < width * tip {
                c = white;
            }
        }
    }

    [c[0], c[1], c[2], 1.0]
}

fn wrap(a: f32) -> f32 {
    let mut a = a % TAU;
    if a > PI {
        a -= TAU;
    } else if a < -PI {
        a += TAU;
    }
    a
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1.0 - ((h6 % 2.0) - 1.0).abs());
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// Archivo .ico con varios tamaños (entradas BMP de 32 bits).
pub fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&n| dib(n, &rgba(n))).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&n, img) in sizes.iter().zip(&images) {
        let b = if n >= 256 { 0 } else { n as u8 };
        out.extend_from_slice(&[b, b, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planos
        out.extend_from_slice(&32u16.to_le_bytes()); // bits por píxel
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

fn dib(n: u32, px: &[u8]) -> Vec<u8> {
    let mask_row = n.div_ceil(32) * 4;
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(n as i32).to_le_bytes());
    out.extend_from_slice(&((n * 2) as i32).to_le_bytes()); // imagen + máscara
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(n * n * 4 + mask_row * n).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    for y in (0..n).rev() {
        for x in 0..n {
            let i = ((y * n + x) * 4) as usize;
            out.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
        }
    }
    out.extend(std::iter::repeat_n(0u8, (mask_row * n) as usize));
    out
}
