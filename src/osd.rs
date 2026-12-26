//! Avisos en pantalla de las teclas Fn (cámara, modo avión, luz del teclado...).
//!
//! Ventana con transparencia por píxel (UpdateLayeredWindow): tarjeta oscura con sombra suave,
//! icono propio dibujado con campos de distancia (bordes suavizados a cualquier escala) y texto
//! de GDI. Aparece subiendo un poco y se desvanece sola.

use crate::dchu::PowerMode;
use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Camera,
    Airplane,
    KbLight,
    Fan,
    Touchpad,
    Caps,
    /// Modo de energía: es el único aviso cuyo icono se mueve.
    Power(PowerMode),
}

/// Lo que se enseña: icono, si está encendido, título, subtítulo y (luz del teclado) nivel 0..=4.
#[derive(Clone, Debug)]
pub struct Osd {
    pub icon: Icon,
    pub on: bool,
    pub title: String,
    pub sub: String,
    pub level: Option<u8>,
}

static HWND_OSD: AtomicUsize = AtomicUsize::new(0);
static PENDING: Mutex<Option<Osd>> = Mutex::new(None);
const WM_SHOW: u32 = WM_APP + 1;
const TIMER: usize = 1;

// Medidas en píxeles lógicos (se multiplican por la escala del monitor).
const CW: f32 = 300.0;
const CH: f32 = 72.0;
const MARGIN: f32 = 18.0;
const RADIUS: f32 = 18.0;
const TILE_R: f32 = 22.0;

const FADE_IN: f32 = 0.16;
const HOLD: f32 = 1.5;
const FADE_OUT: f32 = 0.24;
/// Lo que dura el movimiento del icono de los modos de energía.
const ANIM: f32 = 0.95;

pub fn show(osd: Osd) {
    *PENDING.lock().unwrap() = Some(osd);
    let h = HWND_OSD.load(Ordering::Acquire);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_SHOW, 0, 0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Shown {
    dc: HDC,
    bmp: HBITMAP,
    w: i32,
    h: i32,
    start: Instant,
    rise: f32,
    /// Aviso con icono animado: lo necesario para volver a pintar solo el icono.
    anim: Option<Anim>,
}

struct Anim {
    osd: Osd,
    scale: f32,
    text: Vec<u8>,
    bits: *mut u8,
    from: Instant,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        // Píxeles reales del monitor: el aviso se ve nítido con escala 125 %, 150 %...
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide("UnicCenterOsd2");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(proc_),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: std::ptr::null_mut(),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            wide("Unic Center").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        HWND_OSD.store(hwnd as usize, Ordering::Release);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SHOW => {
            let Some(osd) = PENDING.lock().unwrap().take() else { return 0 };
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let animated = matches!(osd.icon, Icon::Power(_));
            let (w, h, text) = layout(&osd, scale);
            let mut px = vec![0u8; (w * h * 4) as usize];
            paint(&osd, scale, if animated { 0.0 } else { 1.0 }, &text, 0..w, &mut px);
            let was_visible = SHOWN.with(|s| s.borrow().is_some());
            SHOWN.with(|s| {
                if let Some(old) = s.borrow_mut().take() {
                    DeleteDC(old.dc);
                    DeleteObject(old.bmp);
                }
                // Sin mapa de bits no se puede enseñar el aviso: se omite (el temporizador lo oculta).
                let Some((dc, bmp, bits)) = to_bitmap(w, h, &px) else { return };
                // Si ya se veía otro aviso, este sustituye al anterior sin volver a aparecer.
                let start = if was_visible {
                    Instant::now() - std::time::Duration::from_secs_f32(FADE_IN)
                } else {
                    Instant::now()
                };
                *s.borrow_mut() = Some(Shown { dc, bmp, w, h, start, rise: 10.0 * scale, anim: animated.then(|| Anim { osd, scale, text, bits, from: Instant::now() }) });
            });
            frame(hwnd);
            SetTimer(hwnd, TIMER, 15, None);
            0
        }
        WM_TIMER => {
            frame(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Un fotograma de la animación: opacidad y subida según el tiempo.
unsafe fn frame(hwnd: HWND) {
    let done = SHOWN.with(|s| {
        let mut s = s.borrow_mut();
        let Some(sh) = s.as_mut() else { return true };
        if let Some(an) = &sh.anim {
            let k = (an.from.elapsed().as_secs_f32() / ANIM).min(1.0);
            GdiFlush();
            // `bits` son los píxeles del mapa de bits de este mismo aviso, que sigue vivo.
            let out = std::slice::from_raw_parts_mut(an.bits, (sh.w * sh.h * 4) as usize);
            paint(&an.osd, an.scale, k, &an.text, 0..icon_right(an.scale).min(sh.w), out);
            if k >= 1.0 {
                sh.anim = None;
            }
        }
        let t = sh.start.elapsed().as_secs_f32();
        let (alpha, k) = if t < FADE_IN {
            let e = ease(t / FADE_IN);
            (e, e)
        } else if t < FADE_IN + HOLD {
            (1.0, 1.0)
        } else if t < FADE_IN + HOLD + FADE_OUT {
            (1.0 - ease((t - FADE_IN - HOLD) / FADE_OUT), 1.0)
        } else {
            return true;
        };
        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
        let x = work.left + (work.right - work.left - sh.w) / 2;
        let y = work.bottom - sh.h - (48.0 * sh.rise / 10.0) as i32 + ((1.0 - k) * sh.rise) as i32;
        let pos = POINT { x, y };
        let size = SIZE { cx: sh.w, cy: sh.h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (alpha * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let screen = GetDC(std::ptr::null_mut());
        UpdateLayeredWindow(hwnd, screen, &pos, &size, sh.dc, &src, 0, &blend, ULW_ALPHA);
        ReleaseDC(std::ptr::null_mut(), screen);
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        false
    });
    if done {
        KillTimer(hwnd, TIMER);
        ShowWindow(hwnd, SW_HIDE);
        SHOWN.with(|s| {
            if let Some(old) = s.borrow_mut().take() {
                DeleteDC(old.dc);
                DeleteObject(old.bmp);
            }
        });
    }
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

unsafe fn to_bitmap(w: i32, h: i32, px: &[u8]) -> Option<(HDC, HBITMAP, *mut u8)> {
    let (dc, bmp, bits) = dib(w, h)?;
    // Nunca copiar más de lo que cabe en el mapa de bits.
    let n = px.len().min(w.max(0) as usize * h.max(0) as usize * 4);
    std::ptr::copy_nonoverlapping(px.as_ptr(), bits, n);
    Some((dc, bmp, bits))
}

/// DC con un mapa de bits de 32 bits de arriba abajo; devuelve también el puntero a los píxeles.
unsafe fn dib(w: i32, h: i32) -> Option<(HDC, HBITMAP, *mut u8)> {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() {
        return None;
    }
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        return None;
    }
    SelectObject(dc, bmp);
    Some((dc, bmp, bits.cast()))
}

// ---------------------------------------------------------------- dibujo

#[derive(Clone, Copy)]
struct P(f32, f32);

enum Sh {
    /// Trazo recto de grosor dado.
    Seg(P, P, f32),
    /// Línea quebrada (cerrada o no) de grosor dado.
    Line(&'static [P], bool, f32),
    /// Polígono relleno.
    Fill(&'static [P]),
    /// Círculo relleno.
    Disc(P, f32),
    /// Rectángulo redondeado: esquinas, radio y grosor (0 = relleno).
    RRect(P, P, f32, f32),
}

/// Distancia con signo (negativa dentro) en unidades de la rejilla de 24.
fn sd(sh: &Sh, p: P) -> f32 {
    match sh {
        Sh::Seg(a, b, w) => seg(p, *a, *b) - w / 2.0,
        Sh::Line(pts, closed, w) => {
            let n = pts.len();
            let m = if *closed { n } else { n - 1 };
            (0..m).map(|i| seg(p, pts[i], pts[(i + 1) % n])).fold(f32::MAX, f32::min) - w / 2.0
        }
        Sh::Fill(pts) => poly(p, pts),
        Sh::Disc(c, r) => len(p.0 - c.0, p.1 - c.1) - r,
        Sh::RRect(a, b, r, w) => {
            let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            let (hx, hy) = ((b.0 - a.0) / 2.0 - r, (b.1 - a.1) / 2.0 - r);
            let (qx, qy) = ((p.0 - cx).abs() - hx, (p.1 - cy).abs() - hy);
            let d = len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            if *w > 0.0 { d.abs() - w / 2.0 } else { d }
        }
    }
}

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn seg(p: P, a: P, b: P) -> f32 {
    let (px, py, bx, by) = (p.0 - a.0, p.1 - a.1, b.0 - a.0, b.1 - a.1);
    let h = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    len(px - bx * h, py - by * h)
}

fn poly(p: P, v: &[P]) -> f32 {
    let mut d = (p.0 - v[0].0).powi(2) + (p.1 - v[0].1).powi(2);
    let mut s = 1.0;
    let n = v.len();
    let mut j = n - 1;
    for i in 0..n {
        let (ex, ey) = (v[j].0 - v[i].0, v[j].1 - v[i].1);
        let (wx, wy) = (p.0 - v[i].0, p.1 - v[i].1);
        let h = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (bx, by) = (wx - ex * h, wy - ey * h);
        d = d.min(bx * bx + by * by);
        let c = [p.1 >= v[i].1, p.1 < v[j].1, ex * wy > ey * wx];
        if (c[0] && c[1] && c[2]) || (!c[0] && !c[1] && !c[2]) {
            s = -s;
        }
        j = i;
    }
    s * d.sqrt()
}

/// Rebote suave: se pasa un poco y vuelve.
fn back(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.2 * x * x * x + 1.2 * x * x
}

/// Piezas del icono: (sumar o recortar, forma). `t` es el avance de la animación (1 = quieto).
fn icon_shapes(icon: Icon, on: bool, t: f32) -> Vec<(bool, Sh)> {
    const PLANE: &[P] = &[
        P(12.0, 1.8), P(13.3, 3.4), P(13.3, 9.0), P(21.5, 13.6), P(21.5, 15.4), P(13.3, 13.1), P(13.3, 18.0),
        P(15.8, 20.0), P(15.8, 21.6), P(12.0, 20.6), P(8.2, 21.6), P(8.2, 20.0), P(10.7, 18.0), P(10.7, 13.1),
        P(2.5, 15.4), P(2.5, 13.6), P(10.7, 9.0), P(10.7, 3.4),
    ];
    const LENS: &[P] = &[P(16.0, 10.4), P(21.4, 7.6), P(21.4, 16.4), P(16.0, 13.6)];
    const ARROW: &[P] = &[P(12.0, 3.2), P(20.2, 11.6), P(15.6, 11.6), P(15.6, 16.0), P(8.4, 16.0), P(8.4, 11.6), P(3.8, 11.6)];
    const PLAY: &[P] = &[P(9.8, 7.4), P(16.2, 11.2), P(9.8, 15.0)];
    const GAP: &[P] = &[P(12.0, 13.4), P(23.0, 24.4), P(1.0, 24.4)];
    const W: f32 = 1.9;
    let mut v: Vec<(bool, Sh)> = Vec::new();
    match icon {
        Icon::Camera => {
            v.push((true, Sh::RRect(P(2.4, 6.6), P(16.0, 17.4), 2.6, W)));
            v.push((true, Sh::Line(LENS, false, W)));
            v.push((true, Sh::Disc(P(6.0, 10.0), 1.1)));
        }
        Icon::Airplane => v.push((true, Sh::Fill(PLANE))),
        Icon::KbLight => {
            v.push((true, Sh::RRect(P(2.8, 11.0), P(21.2, 20.6), 2.4, W)));
            for x in [7.0, 10.3, 13.7, 17.0] {
                v.push((true, Sh::Disc(P(x, 14.4), 1.0)));
            }
            v.push((true, Sh::Seg(P(8.6, 17.4), P(15.4, 17.4), 1.7)));
            if on {
                v.push((true, Sh::Seg(P(12.0, 2.6), P(12.0, 6.4), W)));
                v.push((true, Sh::Seg(P(5.4, 4.6), P(7.4, 7.6), W)));
                v.push((true, Sh::Seg(P(18.6, 4.6), P(16.6, 7.6), W)));
            }
        }
        Icon::Fan => {
            // Aro exterior y tres aspas en forma de hoja, algo giradas.
            v.push((true, Sh::RRect(P(1.6, 1.6), P(22.4, 22.4), 10.4, 1.6)));
            for k in 0..3 {
                let a = (k as f32 * 120.0 - 90.0).to_radians();
                let b = a + 0.5;
                let at = |r: f32, ang: f32| P(12.0 + r * ang.cos(), 12.0 + r * ang.sin());
                v.push((true, Sh::Seg(at(3.2, a + 0.15), at(6.4, b - 0.05), 4.6)));
                v.push((true, Sh::Seg(at(6.4, b - 0.05), at(7.0, b + 0.25), 2.4)));
            }
            v.push((false, Sh::Disc(P(12.0, 12.0), 3.0)));
            v.push((true, Sh::Disc(P(12.0, 12.0), 1.9)));
        }
        Icon::Touchpad => {
            v.push((true, Sh::RRect(P(3.4, 3.6), P(20.6, 20.4), 3.2, W)));
            v.push((true, Sh::Seg(P(3.4, 14.6), P(20.6, 14.6), 1.6)));
            v.push((true, Sh::Seg(P(12.0, 14.6), P(12.0, 20.4), 1.6)));
        }
        Icon::Caps => {
            v.push((true, if on { Sh::Fill(ARROW) } else { Sh::Line(ARROW, true, 1.7) }));
            v.push((true, Sh::Seg(P(8.4, 19.8), P(15.6, 19.8), W)));
        }
        // Cuentarrevoluciones: la aguja sube de golpe hasta arriba.
        Icon::Power(PowerMode::Performance) => {
            v.push((true, Sh::RRect(P(2.2, 3.4), P(21.8, 23.0), 9.8, W)));
            v.push((false, Sh::Fill(GAP)));
            let a = (-215.0 + 185.0 * back((t - 0.15) / 0.75)).to_radians();
            v.push((true, Sh::Seg(P(12.0, 13.2), P(12.0 + 6.6 * a.cos(), 13.2 + 6.6 * a.sin()), 2.1)));
            v.push((true, Sh::Disc(P(12.0, 13.2), 2.1)));
        }
        // Pantalla con el botón de reproducir y una barra que avanza.
        Icon::Power(PowerMode::Entertainment) => {
            v.push((true, Sh::RRect(P(2.4, 3.6), P(21.6, 18.8), 2.8, W)));
            v.push((true, Sh::Fill(PLAY)));
            let x = 6.0 + 12.0 * ease((t - 0.2) / 0.7);
            v.push((true, Sh::Seg(P(5.9, 21.8), P(x, 21.8), 1.7)));
        }
        // Pila que se va llenando.
        Icon::Power(PowerMode::PowerSaving) => {
            v.push((true, Sh::RRect(P(1.8, 7.0), P(19.6, 17.0), 2.8, 1.8)));
            v.push((true, Sh::Seg(P(22.0, 10.6), P(22.0, 13.4), 1.8)));
            let x = 5.6 + 10.2 * ease((t - 0.2) / 0.75);
            v.push((true, Sh::RRect(P(4.4, 9.6), P(x + 1.2, 14.4), 0.9, 0.0)));
        }
        // Luna que se va descubriendo.
        Icon::Power(PowerMode::Quiet) => {
            let k = ease((t - 0.1) / 0.8);
            v.push((true, Sh::Disc(P(11.4, 12.4), 9.0)));
            v.push((false, Sh::Disc(P(11.4 + 4.6 * k, 12.4 - 3.8 * k), 7.6)));
        }
    }
    // Apagado: raya cruzada con un hueco a cada lado.
    let slashed = !on && matches!(icon, Icon::Camera | Icon::Airplane | Icon::KbLight | Icon::Touchpad);
    if slashed {
        v.push((false, Sh::Seg(P(3.0, 2.6), P(21.0, 21.4), 5.4)));
        v.push((true, Sh::Seg(P(3.0, 2.6), P(21.0, 21.4), W)));
    }
    v
}

fn cov(d_px: f32) -> f32 {
    (0.5 - d_px).clamp(0.0, 1.0)
}

/// Mezcla un color (no premultiplicado) con opacidad `a` sobre el píxel premultiplicado.
fn over(px: &mut [f32; 4], rgb: [f32; 3], a: f32) {
    for i in 0..3 {
        px[i] = rgb[i] * a + px[i] * (1.0 - a);
    }
    px[3] = a + px[3] * (1.0 - a);
}

/// Ancho, alto y texto ya dibujado (no cambia durante la animación).
fn layout(osd: &Osd, s: f32) -> (i32, i32, Vec<u8>) {
    let w = ((CW + 2.0 * MARGIN) * s).ceil() as i32;
    let h = ((CH + 2.0 * MARGIN) * s).ceil() as i32;
    (w, h, text_mask(osd, s, w, h))
}

/// Hasta qué columna llega el icono con su onda: es lo único que se repinta al animar.
fn icon_right(s: f32) -> i32 {
    ((MARGIN + 16.0 + 2.0 * TILE_R + 14.0) * s).ceil() as i32
}

/// Dibuja las columnas `cols` del aviso en `out` (BGRA premultiplicado, aviso entero).
fn paint(osd: &Osd, s: f32, t: f32, text: &[u8], cols: std::ops::Range<i32>, out: &mut [u8]) {
    let w = ((CW + 2.0 * MARGIN) * s).ceil() as i32;
    let h = ((CH + 2.0 * MARGIN) * s).ceil() as i32;
    let (x0, y0) = (MARGIN * s, MARGIN * s);
    let (x1, y1) = (x0 + CW * s, y0 + CH * s);
    let r = RADIUS * s;
    let card = |px: f32, py: f32, dy: f32| {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0 + dy);
        let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
        let (qx, qy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
        len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
    };
    let tile_c = P(x0 + (16.0 + TILE_R) * s, (y0 + y1) / 2.0);
    let tile_r = TILE_R * s;
    // Los modos de energía entran creciendo, y una onda sale del círculo.
    let wave = matches!(osd.icon, Icon::Power(_)) && t < 1.0;
    let zoom = if wave { 0.55 + 0.45 * back(t / 0.45) } else { 1.0 };
    let wave_r = tile_r + 11.0 * s * ease(t);
    let wave_a = 0.55 * (1.0 - t).max(0.0);
    let icon_k = s * zoom; // píxeles por unidad de la rejilla (icono de 24 px lógicos)
    let icon_o = P(tile_c.0 - 12.0 * icon_k, tile_c.1 - 12.0 * icon_k);
    let shapes = icon_shapes(osd.icon, osd.on, t);
    let tx = x0 + (16.0 + 2.0 * TILE_R + 16.0) * s;

    let white = [1.0, 1.0, 1.0];
    for y in 0..h {
        for x in cols.clone() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut c = [0.0f32; 4];
            // Sombra suave, algo desplazada hacia abajo.
            let ds = card(px, py, 3.0 * s);
            let sh = 0.42 * (-(ds.max(0.0)) / (7.0 * s)).exp();
            over(&mut c, [0.0; 3], sh);
            // Tarjeta y su borde de 1 px.
            let d = card(px, py, 0.0);
            let inside = cov(d);
            if inside > 0.0 {
                over(&mut c, [0.085, 0.085, 0.095], 0.97 * inside);
                let edge = cov((d + 0.5 * s).abs() - 0.5 * s) * inside;
                over(&mut c, white, 0.10 * edge);
                // Brillo muy leve arriba.
                let top = ((y1 - py) / (y1 - y0)).clamp(0.0, 1.0);
                over(&mut c, white, 0.025 * top * top * inside);
            }
            // Círculo del icono: blanco si está encendido, gris oscuro si no.
            let dt = len(px - tile_c.0, py - tile_c.1) - tile_r;
            let tc = cov(dt);
            if wave {
                let ring = (len(px - tile_c.0, py - tile_c.1) - wave_r).abs() - 0.8 * s;
                over(&mut c, white, wave_a * cov(ring) * inside);
            }
            if tc > 0.0 {
                if osd.on {
                    over(&mut c, white, tc);
                } else {
                    over(&mut c, white, 0.09 * tc);
                    over(&mut c, white, 0.12 * cov(dt.abs() - 0.5 * s));
                }
                // Icono (negro sobre blanco o gris claro sobre oscuro).
                let g = P((px - icon_o.0) / icon_k, (py - icon_o.1) / icon_k);
                let mut a = 0.0f32;
                for (add, sh) in &shapes {
                    let k = cov(sd(sh, g) * icon_k);
                    a = if *add { a.max(k) } else { a * (1.0 - k) };
                }
                let ic = if osd.on { [0.04, 0.04, 0.05] } else { [0.72, 0.72, 0.75] };
                over(&mut c, ic, a * tc);
            }
            // Texto: canal rojo = título, verde = subtítulo.
            let i = ((y * w + x) * 4) as usize;
            let (ta, sa) = (text[i + 2] as f32 / 255.0, text[i + 1] as f32 / 255.0);
            if ta > 0.0 {
                over(&mut c, [0.97, 0.97, 0.98], ta);
            }
            if sa > 0.0 {
                over(&mut c, [0.60, 0.60, 0.64], sa);
            }
            // Barra de nivel (luz del teclado): 4 tramos.
            if let Some(level) = osd.level {
                let (bx, by, seg_w, gap, bh) = (tx, (y0 + y1) / 2.0 + 10.0 * s, 26.0 * s, 5.0 * s, 4.0 * s);
                for k in 0..4 {
                    let sx = bx + k as f32 * (seg_w + gap);
                    let qx = (px - (sx + seg_w / 2.0)).abs() - (seg_w / 2.0 - bh / 2.0);
                    let qy = (py - by).abs();
                    let db = len(qx.max(0.0), qy) - bh / 2.0;
                    let lit = (k as u8) < level;
                    over(&mut c, white, if lit { 1.0 } else { 0.14 } * cov(db));
                }
            }
            out[i] = (c[2] * 255.0).round() as u8;
            out[i + 1] = (c[1] * 255.0).round() as u8;
            out[i + 2] = (c[0] * 255.0).round() as u8;
            out[i + 3] = (c[3] * 255.0).round() as u8;
        }
    }
}

/// Texto con GDI en un mapa aparte: título en rojo y subtítulo en verde (suavizado en gris).
fn text_mask(osd: &Osd, s: f32, w: i32, h: i32) -> Vec<u8> {
    unsafe {
        // Sin mapa de bits no hay texto: el aviso sale solo con el icono.
        let Some((dc, bmp, bits)) = dib(w, h) else { return vec![0u8; (w.max(0) * h.max(0) * 4) as usize] };
        let font = |size: f32, weight: i32| {
            CreateFontW(-(size * s).round() as i32, 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, ANTIALIASED_QUALITY as u32, 0, wide("Segoe UI").as_ptr())
        };
        let (f_title, f_sub) = (font(15.5, 600), font(13.0, 400));
        SetBkMode(dc, TRANSPARENT as i32);
        let tx = ((MARGIN + 16.0 + 2.0 * TILE_R + 16.0) * s) as i32;
        let mid = ((MARGIN + CH / 2.0) * s) as i32;
        let right = ((MARGIN + CW - 18.0) * s) as i32;
        let draw = |f: HFONT, color: u32, text: &str, top: i32, left: i32, flags: u32| {
            if text.is_empty() {
                return;
            }
            SelectObject(dc, f);
            SetTextColor(dc, color);
            let mut t: Vec<u16> = text.encode_utf16().collect();
            let mut r = RECT { left, top, right, bottom: top + (24.0 * s) as i32 };
            DrawTextW(dc, t.as_mut_ptr(), t.len() as i32, &mut r, flags | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        };
        draw(f_title, 0x0000_00FF, &osd.title, mid - (22.0 * s) as i32, tx, DT_LEFT);
        if osd.level.is_some() {
            // Nivel: barra (se dibuja aparte) y el porcentaje a su derecha.
            draw(f_sub, 0x0000_FF00, &osd.sub, mid - (1.0 * s) as i32, tx + (130.0 * s) as i32, DT_LEFT);
        } else {
            draw(f_sub, 0x0000_FF00, &osd.sub, mid + (1.0 * s) as i32, tx, DT_LEFT);
        }
        let mut v = vec![0u8; (w * h * 4) as usize];
        // GDI agrupa órdenes: sin esto el texto podría no estar aún en los píxeles.
        GdiFlush();
        std::ptr::copy_nonoverlapping(bits, v.as_mut_ptr(), v.len());
        DeleteObject(f_title);
        DeleteObject(f_sub);
        DeleteDC(dc);
        DeleteObject(bmp);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repintar solo el icono tiene que dejar lo mismo que pintar el aviso entero.
    #[test]
    fn repintar_el_icono_no_deja_restos() {
        let o = Osd { icon: Icon::Power(PowerMode::Performance), on: true, title: "Rendimiento".into(), sub: String::new(), level: None };
        for s in [1.0, 1.25, 2.0] {
            let (w, h, text) = layout(&o, s);
            let (mut a, mut b) = (vec![0u8; (w * h * 4) as usize], vec![0u8; (w * h * 4) as usize]);
            paint(&o, s, 0.3, &text, 0..w, &mut a);
            paint(&o, s, 1.0, &text, 0..icon_right(s), &mut a);
            paint(&o, s, 1.0, &text, 0..w, &mut b);
            assert!(a == b, "escala {s}");
        }
    }

    const PREVIEW_SUB: [&str; 4] = ["Modo elegido a mano", "Automático · con batería", "Jugando a Fortnite", "Automático · uso diario"];

    /// Guarda cada aviso en BGRA crudo (ancho, alto en el nombre) para verlo.
    #[test]
    #[ignore]
    fn preview() {
        let dir = std::env::var("UNIC_OSD_OUT").unwrap();
        let cases = [
            (Icon::Camera, true, "Cámara", "Activada", None),
            (Icon::Camera, false, "Cámara", "Desactivada", None),
            (Icon::Airplane, true, "Modo avión", "Activado", None),
            (Icon::Airplane, false, "Modo avión", "Desactivado", None),
            (Icon::KbLight, true, "Luz del teclado", "75 %", Some(3)),
            (Icon::KbLight, false, "Luz del teclado", "Apagada", Some(0)),
            (Icon::Fan, true, "Ventiladores", "Al máximo", None),
            (Icon::Fan, false, "Ventiladores", "Automático", None),
            (Icon::Touchpad, true, "Touchpad", "Activado", None),
            (Icon::Touchpad, false, "Touchpad", "Desactivado", None),
            (Icon::Caps, true, "Bloq Mayús", "Activado", None),
            (Icon::Caps, false, "Bloq Mayús", "Desactivado", None),
        ];
        for (i, (icon, on, t, sub, level)) in cases.into_iter().enumerate() {
            let o = Osd { icon, on, title: t.into(), sub: sub.into(), level };
            let (w, h, text) = layout(&o, 1.25);
            let mut px = vec![0u8; (w * h * 4) as usize];
            paint(&o, 1.25, 1.0, &text, 0..w, &mut px);
            std::fs::write(format!("{dir}/osd{i:02}_{w}x{h}.bgra"), px).unwrap();
        }
        // Modos de energía: los fotogramas de la animación (sirven para la imagen del README).
        for (i, m) in PowerMode::ALL.into_iter().enumerate() {
            let o = Osd { icon: Icon::Power(m), on: true, title: m.name().into(), sub: PREVIEW_SUB[i].into(), level: None };
            let (w, h, text) = layout(&o, 1.25);
            let mut px = vec![0u8; (w * h * 4) as usize];
            paint(&o, 1.25, 0.0, &text, 0..w, &mut px);
            for j in 0..=20 {
                paint(&o, 1.25, j as f32 / 20.0, &text, 0..icon_right(1.25), &mut px);
                std::fs::write(format!("{dir}/pwr{i}_{j:02}_{w}x{h}.bgra"), &px).unwrap();
            }
        }
    }
}
