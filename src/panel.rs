//! Panel de F3LIP3X Center: interfaz minimal OLED (negro puro, texto blanco, líneas de 1 px).
//! Lo único con color son los datos vivos: la luz del teclado y las lecturas del portátil.
//!
//! Toda la interfaz se dibuja a escala 1.28 (zoom de egui): en una pantalla 1920x1080 al 100 %
//! la ventana mide 1150x720 px por defecto y 980x620 px como mínimo, y el diseño interno sigue
//! midiendo ~900x560 puntos. Las líneas de 1 px usan `px()` (1 / píxeles por punto) y se
//! ajustan a la rejilla de píxeles para que se vean nítidas.

use crate::dchu::{Monitor, Reading};
use crate::controls;
use crate::display;
use crate::effects::{frame_color, hsv_to_rgb, rgb_to_hs, smooth_toward};
use crate::fan::{self, Base, Bases, Curves};
use crate::metrics::{Sampler, Series, Sys, HISTORY};
use crate::settings::{
    self, BatteryMode, Effect, FanMode, PowerMode, Settings, Speed, CHARGE_START, CHARGE_STOP, FPS_BIT, OVERLAY_ITEMS, OVERLAY_POS,
};
use crate::win;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Painter, Pos2, Rect,
    ResizeDirection, Sense, Shape, Stroke, StrokeKind, ViewportCommand,
};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Menú rápido de la bandeja (comparte las piezas de dibujo del panel).
pub mod quick;

/// Escala de toda la interfaz.
const ZOOM: f32 = 1.28;
/// Tamaños de ventana en píxeles (pantalla al 100 %).
const DEF_W: f32 = 1150.0;
const DEF_H: f32 = 720.0;
const MIN_W: f32 = 980.0;
const MIN_H: f32 = 680.0;

// Medidas en puntos (antes del zoom), sobre una rejilla de 8.
const TITLE_H: f32 = 48.0;
/// Fila inferior (interruptor de la barra lateral y barra de aplicar): distancia al borde de abajo
/// y separación hasta su línea, iguales en las dos para que queden alineadas.
const BAR_Y: f32 = 36.0;
const BAR_LINE: f32 = 28.0;
const PAD: f32 = 24.0;
const GAP: f32 = 16.0;
/// Zona sensible para redimensionar desde los bordes y las esquinas.
const EDGE: f32 = 5.0;
const CORNER: f32 = 12.0;
/// Radio común de los mandos (brillo, color, interruptor, puntos de la curva).
const KNOB: f32 = 6.0;

// Tipografía: tres tamaños (más el título de sección).
const BIG: f32 = 40.0;
const H1: f32 = 22.0;
const MED: f32 = 15.0;
const SMALL: f32 = 11.0;
const TRACK: f32 = 0.9;

/// Intro: a los 1,45 s empieza a irse y en 0,38 s más ya se ve el panel.
const INTRO_EXIT: f32 = 1.45;
const INTRO_FADE: f32 = 0.38;

const WHITE: Color32 = Color32::from_rgb(245, 245, 245);
/// Opciones sin elegir.
const TEXT2: Color32 = Color32::from_rgb(200, 200, 200);
/// Texto secundario (etiquetas, unidades, estados).
const SEC: Color32 = Color32::from_rgb(154, 154, 154);
/// Solo líneas decorativas de 1 px y bordes.
const LINE: Color32 = Color32::from_rgb(46, 46, 46);
/// Fondo de hover muy sutil.
const HOVER: Color32 = Color32::from_rgb(18, 18, 18);
const BLACK: Color32 = Color32::BLACK;
const ERROR: Color32 = Color32::from_rgb(255, 120, 105);
/// Encendido / correcto.
const OK: Color32 = Color32::from_rgb(118, 214, 120);
/// Opacidad de un bloque desactivado (color o velocidad que el efecto no usa).
const DISABLED: f32 = 0.48;

/// Punto fijo de la curva visto en el registro de este portátil, solo para dibujar
/// mientras no hay lectura del búfer 13 (con él no se puede aplicar).
const FALLBACK_BASE: Base = Base { t1: 45, d1: 28, t2_def: 60, d2_def: 50, t3_def: 80, d3_def: 66 };
/// Eje x del editor de curva (°C).
const GRAPH_T0: f32 = 20.0;

thread_local! {
    static PPP: Cell<f32> = const { Cell::new(1.0) };
}

/// Un píxel físico, en puntos.
fn px() -> f32 {
    1.0 / PPP.with(|p| p.get())
}

/// Centro del píxel más cercano (para líneas de 1 px nítidas).
fn snap(v: f32) -> f32 {
    let p = PPP.with(|p| p.get());
    ((v * p).floor() + 0.5) / p
}

/// Prueba interna: UNIC_SHOT=<n.º de sección> abre el panel fuera de la pantalla, sin foco y
/// sin intro, en esa sección (para capturarlo sin molestar).
fn shot_section() -> Option<usize> {
    std::env::var("UNIC_SHOT").ok()?.parse().ok()
}

/// Con UNIC_SHOT, UNIC_SHOT_FOCO=1 se comporta como si la ventana estuviera en primer plano (para medir).
fn shot_focused() -> bool {
    std::env::var_os("UNIC_SHOT_FOCO").is_some()
}

pub fn run() {
    let shot = shot_section().is_some();
    let mut vp = egui::ViewportBuilder::default();
    if shot {
        vp = vp.with_position([-4000.0, 100.0]).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions {
        viewport: vp
            .with_title(crate::APP_TITLE)
            .with_inner_size([DEF_W, DEF_H])
            .with_min_inner_size([MIN_W, MIN_H])
            .with_resizable(true)
            .with_decorations(false)
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: crate::logo::rgba(64), width: 64, height: 64 })),
        centered: !shot,
        ..Default::default()
    };
    let _ = eframe::run_native(
        crate::APP_TITLE,
        options,
        Box::new(|cc| Ok(Box::new(Panel::new(cc)))),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Keyboard,
    Fans,
    Power,
    Battery,
    Display,
    Controls,
    Metrics,
}

impl Section {
    const ALL: [Section; 7] = [Section::Keyboard, Section::Fans, Section::Power, Section::Battery, Section::Display, Section::Controls, Section::Metrics];
    fn name(self) -> &'static str {
        match self {
            Section::Keyboard => "Teclado",
            Section::Fans => "Ventiladores",
            Section::Power => "Rendimiento",
            Section::Battery => "Batería",
            Section::Display => "Pantalla",
            Section::Controls => "Controles",
            Section::Metrics => "Métricas",
        }
    }
}

// ------------------------------------------------------------- lecturas

#[derive(Default)]
struct LiveData {
    seq: u64,
    reading: Option<Reading>,
    bases: Option<Result<Bases, String>>,
    /// No se pudo cargar la DLL/driver de Clevo (distinto de un fallo leyendo el punto fijo).
    driver_err: Option<String>,
    /// Límite de carga que tiene ahora el portátil (activo, inicio, fin).
    flexi: Option<(bool, u8, u8)>,
}

/// Lecturas en un hilo aparte (1 Hz): si la DLL tarda, la interfaz no se congela.
struct Live {
    want: Arc<AtomicBool>,
    /// Página Batería a la vista: el límite de carga se lee cada segundo y no cada 10.
    want_flexi: Arc<AtomicBool>,
    data: Arc<Mutex<LiveData>>,
}

/// Cada lectura ocupa el procesador dentro del driver: lo que no se ve se lee menos.
const FLEXI_EVERY: Duration = Duration::from_secs(10);

impl Live {
    fn start() -> Self {
        let want = Arc::new(AtomicBool::new(true));
        let data = Arc::new(Mutex::new(LiveData::default()));
        let want_flexi = Arc::new(AtomicBool::new(false));
        let (w, wf, d) = (want.clone(), want_flexi.clone(), data.clone());
        std::thread::spawn(move || {
            let mon = match Monitor::load(&win::exe_dir().join("InsydeDCHU.dll")) {
                Ok(m) => m,
                Err(e) => {
                    if let Ok(mut g) = d.lock() {
                        g.driver_err = Some(e.clone());
                        g.bases = Some(Err(e));
                    }
                    return;
                }
            };
            let mut bases_ok = false;
            let mut flexi_at: Option<Instant> = None;
            loop {
                if w.load(Ordering::Relaxed) {
                    let r = mon.read();
                    let b = if bases_ok { None } else { Some(mon.fan_bases()) };
                    let due = wf.load(Ordering::Relaxed) || flexi_at.is_none_or(|t| t.elapsed() >= FLEXI_EVERY);
                    let fl = due.then(|| mon.flexicharger());
                    if due {
                        flexi_at = Some(Instant::now());
                    }
                    if let Ok(mut g) = d.lock() {
                        g.reading = r;
                        if let Some(fl) = fl {
                            g.flexi = fl;
                        }
                        g.seq += 1;
                        if let Some(b) = b {
                            bases_ok = b.is_ok();
                            g.bases = Some(b);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(1000));
                } else {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        });
        Live { want, want_flexi, data }
    }
}

// ------------------------------------------------------------- ayudas

fn hair(w: f32, c: Color32) -> Stroke {
    Stroke::new(w * px(), c)
}

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Ease-out-back con un rebote muy pequeño.
fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.1;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    t0: f64,
}

/// Valor animado hacia `target` en `dur` segundos (con rebote si `back`).
fn tween(ctx: &egui::Context, id: Id, target: f32, dur: f32, back: bool) -> f32 {
    let now = ctx.input(|i| i.time);
    let mut tw = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || Tween { from: target, to: target, t0: now - 100.0 }));
    let ease = |k: f32| if back { ease_out_back(k) } else { ease_out(k) };
    let k = ((now - tw.t0) as f32 / dur).clamp(0.0, 1.0);
    let cur = tw.from + (tw.to - tw.from) * ease(k);
    if (target - tw.to).abs() > 1e-4 {
        tw = Tween { from: cur, to: target, t0: now };
        ctx.data_mut(|d| d.insert_temp(id, tw));
        ctx.request_repaint();
        return cur;
    }
    if k < 1.0 {
        ctx.request_repaint();
    }
    cur
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Color de una temperatura: frío cian, verde, ámbar, rojo.
fn temp_color(t: f32) -> Color32 {
    let stops = [
        (35.0, Color32::from_rgb(80, 200, 255)),
        (55.0, Color32::from_rgb(90, 230, 150)),
        (72.0, Color32::from_rgb(255, 190, 70)),
        (88.0, Color32::from_rgb(255, 80, 70)),
    ];
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        if t <= w[1].0 {
            return lerp_color(w[0].1, w[1].1, (t - w[0].0) / (w[1].0 - w[0].0));
        }
    }
    stops[3].1
}

/// 2430 -> "2 430"
fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, file) in [("light", "segoeuil.ttf"), ("semilight", "segoeuisl.ttf")] {
        if let Ok(bytes) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
        }
    }
    let fam = fonts.families.entry(egui::FontFamily::Proportional).or_default();
    for name in ["semilight"] {
        if fonts.font_data.contains_key(name) {
            fam.insert(0, name.into());
        }
    }
    // Familia fina para los números grandes.
    if fonts.font_data.contains_key("light") {
        fonts
            .families
            .insert(egui::FontFamily::Name("thin".into()), vec!["light".into(), "semilight".into()]);
    } else {
        let p = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(egui::FontFamily::Name("thin".into()), p);
    }
    ctx.set_fonts(fonts);
}

fn thin(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("thin".into()))
}

fn prop(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Texto con espaciado entre letras (etiquetas pequeñas).
fn spaced(p: &Painter, pos: Pos2, align: Align2, text: &str, size: f32, color: Color32) -> Rect {
    let font = prop(size);
    let gs: Vec<_> = text.chars().map(|c| p.layout_no_wrap(c.to_string(), font.clone(), color)).collect();
    let w: f32 = gs.iter().map(|g| g.size().x).sum::<f32>() + TRACK * gs.len().saturating_sub(1) as f32;
    let h = gs.first().map_or(size, |g| g.size().y);
    let rect = align.anchor_size(pos, vec2(w, h));
    let mut x = rect.left();
    for g in gs {
        let gw = g.size().x;
        p.galley(pos2(x, rect.top()), g, color);
        x += gw + TRACK;
    }
    rect
}

/// Recorta el texto con «…» para que quepa en `max` puntos.
fn elide(p: &Painter, text: &str, font: FontId, max: f32) -> String {
    let fits = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), WHITE).size().x <= max;
    if fits(text) {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
        if fits(&t) {
            return t;
        }
    }
    "…".to_string()
}

fn hline(p: &Painter, x0: f32, x1: f32, y: f32, c: Color32) {
    let y = snap(y);
    p.line_segment([pos2(x0, y), pos2(x1, y)], hair(1.0, c));
}

fn vline(p: &Painter, x: f32, y0: f32, y1: f32, c: Color32) {
    let x = snap(x);
    p.line_segment([pos2(x, y0), pos2(x, y1)], hair(1.0, c));
}

/// Fila de título de una sección: nombre, línea fina y estado a la derecha.
fn header(p: &Painter, x0: f32, x1: f32, y: f32, title: &str, status: &str, status_c: Color32, a: f32) {
    let r = p.text(pos2(x0, y), Align2::LEFT_CENTER, title, thin(H1), WHITE.gamma_multiply(a));
    let right = if status.is_empty() {
        x1
    } else {
        spaced(p, pos2(x1, y + 1.0), Align2::RIGHT_CENTER, status, SMALL, status_c.gamma_multiply(a)).left() - GAP
    };
    if right > r.right() + GAP * 2.0 {
        hline(p, r.right() + GAP, right, y + 1.0, LINE.gamma_multiply(a));
    }
}

/// Etiqueta pequeña de un bloque, con valor opcional a la derecha.
fn label(p: &Painter, x0: f32, x1: f32, y: f32, text: &str, right: Option<&str>, a: f32) {
    let l = spaced(p, pos2(x0, y), Align2::LEFT_CENTER, text, SMALL, SEC.gamma_multiply(a));
    if let Some(r) = right {
        // El texto de la derecha solo se dibuja si queda al menos 16 puntos de aire con el de la izquierda.
        let w = p.layout_no_wrap(r.to_string(), prop(SMALL + 1.0), WHITE).size().x;
        if x1 - w >= l.right() + 16.0 {
            p.text(pos2(x1, y), Align2::RIGHT_CENTER, r, prop(SMALL + 1.0), TEXT2.gamma_multiply(a));
        }
    }
}

/// Zona pulsable con cursor de mano.
fn clickable(ui: &egui::Ui, rect: Rect, id: Id, enabled: bool) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Círculo de 1 px aproximado con segmentos (sigue el zoom).
fn arc_points(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = ((a1 - a0).abs() * r / 2.0).ceil().max(8.0) as usize;
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

// ------------------------------------------------------------- iconos

fn icon(p: &Painter, s: Section, c: Pos2, col: Color32) {
    let st = hair(1.0, col);
    match s {
        Section::Keyboard => {
            let r = Rect::from_center_size(c, vec2(16.0, 10.0));
            p.rect_stroke(r, cr(2.0), st, StrokeKind::Inside);
            for row in 0..2 {
                for k in 0..4 {
                    let x = r.left() + 3.5 + k as f32 * 3.0;
                    let y = r.top() + 3.0 + row as f32 * 2.5;
                    p.circle_filled(pos2(x, y), 0.55, col);
                }
            }
            hline(p, r.left() + 5.0, r.right() - 5.0, r.bottom() - 2.5, col);
        }
        Section::Fans => {
            p.circle_stroke(c, 7.5, st);
            p.circle_filled(c, 1.3, col);
            for k in 0..3 {
                let a = k as f32 * std::f32::consts::TAU / 3.0 - 0.6;
                let pts: Vec<Pos2> = (0..=6)
                    .map(|i| {
                        let f = i as f32 / 6.0;
                        let r = 2.6 + 3.6 * f;
                        let aa = a + 0.9 * f;
                        pos2(c.x + r * aa.cos(), c.y + r * aa.sin())
                    })
                    .collect();
                p.add(Shape::line(pts, st));
            }
        }
        Section::Power => {
            let pts = [(1.5, -8.0), (-4.5, 1.0), (0.0, 1.0), (-1.5, 8.0), (4.5, -1.5), (0.0, -1.5)]
                .map(|(x, y)| pos2(c.x + x, c.y + y));
            p.add(Shape::closed_line(pts.to_vec(), st));
        }
        Section::Metrics => {
            let pts = [(-8.0, 1.0), (-4.5, 1.0), (-2.5, -6.0), (0.5, 7.0), (3.0, -3.0), (4.8, 1.0), (8.0, 1.0)]
                .map(|(x, y)| pos2(c.x + x, c.y + y));
            p.add(Shape::line(pts.to_vec(), st));
        }
        Section::Display => {
            let r = Rect::from_center_size(c - vec2(0.0, 1.5), vec2(16.0, 11.0));
            p.rect_stroke(r, cr(2.0), st, StrokeKind::Inside);
            vline(p, c.x, r.bottom(), r.bottom() + 3.0, col);
            hline(p, c.x - 4.0, c.x + 4.0, r.bottom() + 3.5, col);
        }
        Section::Controls => {
            // Dos interruptores.
            for (dy, on) in [(-3.5, true), (3.5, false)] {
                let r = Rect::from_center_size(c + vec2(0.0, dy), vec2(15.0, 6.0));
                p.rect_stroke(r, cr(3.0), st, StrokeKind::Inside);
                let kx = if on { r.right() - 3.0 } else { r.left() + 3.0 };
                p.circle_filled(pos2(kx, r.center().y), 1.6, col);
            }
        }
        Section::Battery => {
            let r = Rect::from_center_size(c - vec2(1.0, 0.0), vec2(15.0, 9.0));
            p.rect_stroke(r, cr(2.0), st, StrokeKind::Inside);
            let nub = Rect::from_min_size(pos2(r.right() + 0.5, c.y - 2.0), vec2(1.5, 4.0));
            p.rect_filled(nub, cr(0.5), col);
            let fill = Rect::from_min_max(r.min + vec2(2.5, 2.5), pos2(r.left() + 8.5, r.bottom() - 2.5));
            p.rect_filled(fill, cr(0.5), col.gamma_multiply(0.85));
        }
    }
}

// ------------------------------------------------------------- panel

struct Panel {
    s: Settings,
    autostart: bool,
    started: Instant,
    /// Segundo en que se saltó la intro.
    skip_at: Option<f32>,
    closing: Option<Instant>,
    dirty: bool,
    /// Fecha de config.json la última vez que se miró o se guardó (para ver cambios de fuera).
    cfg_mtime: Option<std::time::SystemTime>,
    cfg_check: Instant,
    /// Proceso de fondo en marcha (se comprueba cada ~2 s) y cuándo toca volver a mirar.
    bg_alive: bool,
    bg_check: Instant,
    /// Pregunta de «cambios sin aplicar» al cerrar.
    close_modal: bool,
    /// Desde cuándo se espera a que el portátil acepte el límite de carga.
    bat_wait: Option<Instant>,
    /// Error al cargar el driver de Clevo.
    driver_err: Option<String>,
    hue: f32,
    section: Section,
    /// Momento en que se entró en la sección (aparición escalonada).
    section_t0: Option<Instant>,
    /// La sección que se está dibujando es la activa.
    drawing_active: bool,
    live: Option<Live>,
    reading: Option<Reading>,
    live_seq: u64,
    /// Temperaturas de los últimos 60 s (procesador, gráfica).
    hist_temp: [VecDeque<f32>; 2],
    sampler: Option<Sampler>,
    sys: Sys,
    bases: Option<Result<Bases, String>>,
    /// Temperatura del procesador suavizada (vista previa del efecto "temperatura").
    temp_smooth: Option<f32>,
    last_frame: Instant,
    /// Curva que se está editando (solo se guarda con "aplicar" o al elegir "personalizado").
    draft: Curves,
    curve_gpu: bool,
    /// Punto de la curva que se arrastra (2 o 3).
    dragging: Option<u8>,
    fan_msg: Option<String>,
    fan_status: Option<String>,
    /// Lo que está haciendo el modo de rendimiento automático (modo y juego).
    power_now: Option<(PowerMode, Option<String>)>,
    last_status_read: Instant,
    /// La pulsación empezó en un borde: no arrastrar la ventana con ella.
    resize_press: bool,
    /// Logo como textura (barra de título e intro).
    logo: egui::TextureHandle,
    /// Límite de carga leído del portátil.
    flexi_fw: Option<(bool, u8, u8)>,
    /// Ajustes tal como están guardados (lo que tiene el portátil). `s` son los cambios sin aplicar.
    applied: Settings,
    /// Mensaje de la barra de aplicar (error al validar).
    apply_msg: Option<String>,
    /// Pantalla: lo leído, el borrador, el brillo (None = leyendo; Some(None) = no disponible).
    disp: Option<display::Info>,
    disp_draft: DispDraft,
    theme: display::Theme,
    bright_now: Arc<Mutex<Option<Option<u8>>>>,
    /// Resolución cambiada: cuándo y cuál había, para deshacer si no se confirma.
    disp_confirm: Option<(Instant, display::Mode)>,
    /// Ventanita de métricas flotantes abierta, y cómo estaba al abrirla (para «Cancelar»).
    ovl_modal: bool,
    ovl_backup: (bool, u8, u16, bool, bool),
    /// Permiso de Windows para contar FPS (leído al abrir), y si ya se pidió en esta sesión.
    fps_perm: bool,
    /// Ya está en el grupo pero esta sesión de Windows aún no lo sabe (falta cerrar sesión).
    fps_pending: bool,
    /// Petición en curso (None) o su resultado.
    fps_grant: Option<Arc<Mutex<Option<Result<(), String>>>>>,
    /// Interruptores del portátil (página Controles).
    ctl: Option<controls::Worker>,
    ctl_state: controls::State,
    /// Tras pulsar un interruptor se enseña lo pedido hasta que el portátil lo confirme.
    ctl_hold: Option<Instant>,
    /// Hay que releer la pantalla (se acaba de entrar en la página o de volver a la ventana).
    disp_stale: bool,
    /// Fallo al cambiar el brillo, que se hace en otro hilo.
    bright_err: Arc<Mutex<Option<String>>>,
    /// Reloj de las animaciones: solo avanza con la ventana en primer plano.
    anim_t: f64,
    focused: bool,
    minimized: bool,
    /// El ratón está sobre un efecto de la lista (su muestra se anima).
    swatch_hover: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct DispDraft {
    mode: Option<display::Mode>,
    bright: Option<u8>,
    dark: bool,
    transparency: bool,
}

impl Panel {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        load_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.set_zoom_factor(ZOOM);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut cfg_mtime = settings::modified();
        let mut apply_msg = None;
        let s = Settings::load().unwrap_or_else(|e| {
            cfg_mtime = None; // se vuelve a intentar al cabo de un segundo
            apply_msg = Some(e);
            Settings::default()
        });
        let (hue, _) = rgb_to_hs(s.color);
        let draft = s.fan_curves;
        let mut s2 = s.clone();
        if std::env::var("UNIC_SHOT_MODAL").is_ok_and(|v| v == "g") {
            s2.overlay_graphs = true;
        }
        Panel {
            s: s2,
            autostart: win::autostart_enabled(),
            started: Instant::now(),
            skip_at: None,
            closing: None,
            dirty: false,
            cfg_mtime,
            cfg_check: Instant::now(),
            bg_alive: true,
            bg_check: Instant::now() + Duration::from_secs(3),
            close_modal: std::env::var("UNIC_SHOT_MODAL").is_ok_and(|v| v == "c"),
            bat_wait: None,
            driver_err: None,
            hue,
            section: shot_section().and_then(|i| Section::ALL.get(i).copied()).unwrap_or(Section::Keyboard),
            section_t0: None,
            drawing_active: true,
            live: None,
            reading: None,
            live_seq: 0,
            hist_temp: [VecDeque::new(), VecDeque::new()],
            sampler: None,
            sys: Sys::default(),
            bases: None,
            temp_smooth: None,
            last_frame: Instant::now(),
            draft,
            curve_gpu: false,
            dragging: None,
            fan_msg: None,
            fan_status: settings::read_fan_status(),
            power_now: settings::read_power_status(),
            last_status_read: Instant::now(),
            resize_press: false,
            flexi_fw: None,
            applied: s.clone(),
            apply_msg,
            disp: None,
            disp_draft: DispDraft::default(),
            theme: display::Theme::default(),
            bright_now: Arc::new(Mutex::new(None)),
            disp_confirm: None,
            ovl_modal: std::env::var("UNIC_SHOT_MODAL").is_ok_and(|v| v != "c"),
            ovl_backup: (false, 3, 0, false, false),
            fps_perm: crate::fps::has_permission(),
            fps_pending: !crate::fps::has_permission() && crate::fps::granted_pending(),
            fps_grant: None,
            ctl: None,
            ctl_state: Default::default(),
            ctl_hold: None,
            disp_stale: false,
            bright_err: Arc::new(Mutex::new(None)),
            anim_t: 0.0,
            focused: true,
            minimized: false,
            swatch_hover: false,
            logo: {
                const N: usize = 192;
                let img = egui::ColorImage::from_rgba_unmultiplied([N, N], &crate::logo::rgba(N as u32));
                let opts = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
                cc.egui_ctx.load_texture("logo", img, opts)
            },
        }
    }

    /// Un ajuste ha cambiado: queda pendiente hasta pulsar «Aplicar».
    fn changed(&mut self) {
        self.apply_msg = None;
    }

    fn pending(&self) -> bool {
        self.s != self.applied || self.draft != self.applied.fan_curves || self.display_pending()
    }

    /// Guarda los cambios (el proceso de fondo los recoge y los envía al portátil).
    fn apply(&mut self) {
        // Sin cambios en los ventiladores no se comprueba nada: un fallo leyendo el punto fijo
        // no debe impedir aplicar lo demás.
        let fan_changed = self.s.fan != self.applied.fan || self.draft != self.applied.fan_curves;
        if self.s.fan == Some(FanMode::Custom) && fan_changed {
            // La curva se valida con el punto fijo real antes de mandarla.
            self.commit_curve();
            if self.fan_msg.is_some() {
                self.apply_msg = Some("No se ha aplicado: revisa la curva de ventiladores".to_string());
                return;
            }
        } else {
            self.s.fan_curves = self.draft;
            self.fan_msg = None;
        }
        self.apply_msg = None;
        if let Err(e) = self.apply_display() {
            self.apply_msg = Some(e);
        }
        self.dirty = true;
    }

    /// Vuelve a los ajustes guardados.
    fn discard(&mut self) {
        self.s = self.applied.clone();
        self.draft = self.applied.fan_curves;
        self.hue = rgb_to_hs(self.s.color).0;
        self.fan_msg = None;
        self.apply_msg = None;
        if let Some(info) = &self.disp {
            self.disp_draft.mode = info.current;
        }
        self.disp_draft.bright = None;
        self.disp_draft.dark = self.theme.dark;
        self.disp_draft.transparency = self.theme.transparency;
    }

    /// Adopta lo que ha cambiado fuera del panel (teclas Fn, bandeja…): los campos sin cambios
    /// pendientes toman el valor nuevo; los que el usuario está editando conservan su edición.
    fn adopt_external(&mut self, new: &Settings) {
        let draft_clean = self.draft == self.applied.fan_curves;
        let old_color = self.s.color;
        macro_rules! adopt {
            ($($f:ident),*) => { $(
                if self.s.$f == self.applied.$f {
                    self.s.$f = new.$f.clone();
                }
                self.applied.$f = new.$f.clone();
            )* }
        }
        // Lista completa: si Settings gana un campo, esto deja de compilar y no se olvida.
        let Settings { effect: _, color: _, speed: _, brightness: _, fan: _, fan_curves: _, power: _, power_auto: _, battery: _, charge_start: _, charge_stop: _, kb_idle_min: _, warmth: _, overlay: _, overlay_pos: _, overlay_items: _, overlay_graphs: _, overlay_vertical: _ } = new;
        adopt!(effect, color, speed, brightness, fan, fan_curves, power, power_auto, battery, charge_start, charge_stop, kb_idle_min, warmth, overlay, overlay_pos, overlay_items, overlay_graphs, overlay_vertical);
        if draft_clean {
            self.draft = new.fan_curves;
        }
        if self.s.color != old_color {
            self.hue = rgb_to_hs(self.s.color).0;
        }
    }

    /// Lee, cambia y guarda config.json. Si falla se dice en la barra y los cambios siguen pendientes.
    fn update_file(&mut self, change: impl FnOnce(&mut Settings)) -> bool {
        // Si alguien ha borrado el archivo, se parte de lo último conocido y no de los valores por defecto.
        let base = settings::modified().is_none().then(|| self.applied.clone());
        let saved = Settings::update(|cur| {
            if let Some(b) = base {
                *cur = b;
            }
            change(cur);
        });
        match saved {
            Ok(cur) => {
                self.cfg_mtime = settings::modified();
                self.adopt_external(&cur);
                true
            }
            Err(e) => {
                self.apply_msg = Some(e);
                self.closing = None; // que se vea el error y no se pierda nada
                false
            }
        }
    }

    /// Guarda solo lo que el usuario ha cambiado sobre el archivo actual, para no pisar
    /// lo que haya cambiado el proceso de fondo mientras tanto.
    fn save_merged(&mut self) {
        let (s, applied) = (self.s.clone(), self.applied.clone());
        macro_rules! merge {
            ($cur:ident: $($f:ident),*) => {{ $(
                if s.$f != applied.$f {
                    $cur.$f = s.$f.clone();
                }
            )* }}
        }
        let flexi_before = self.applied.flexicharger();
        let ok = self.update_file(|cur| merge!(cur: effect, color, speed, brightness, fan, fan_curves, power, power_auto, battery, charge_start, charge_stop, kb_idle_min, warmth, overlay, overlay_pos, overlay_items, overlay_graphs, overlay_vertical));
        if ok && self.applied.flexicharger() != flexi_before {
            self.bat_wait = Some(Instant::now());
        }
    }

    /// Cada ~1 s mira si config.json lo ha cambiado otro proceso (no el propio panel al guardar).
    fn sync_external(&mut self) {
        if self.cfg_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.cfg_check = Instant::now();
        let m = settings::modified();
        if m.is_some() && m != self.cfg_mtime {
            // Si no se puede leer ahora, se reintenta dentro de un segundo.
            if let Ok(new) = Settings::load() {
                self.cfg_mtime = m;
                self.adopt_external(&new);
            }
        }
    }

    /// Cerrar el panel: si hay cambios sin aplicar, pregunta antes.
    fn request_close(&mut self) {
        if self.closing.is_some() {
            return;
        }
        if self.pending() {
            self.close_modal = true;
        } else {
            self.closing = Some(Instant::now());
        }
    }

    /// Pregunta «Tienes cambios sin aplicar»: Aplicar (Intro), Descartar, Cancelar (Esc).
    fn close_modal_ui(&mut self, ctx: &egui::Context, screen: Rect) {
        let k = ctx.animate_bool_with_time(Id::new("close_modal_k"), self.close_modal, 0.2);
        if k <= 0.001 {
            return;
        }
        let a = ease_out(k);
        let open = self.close_modal;
        egui::Area::new(Id::new("close_modal"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let p = ui.painter().clone();
                let back = ui.interact(screen, Id::new("close_back"), Sense::click());
                p.rect_filled(screen, cr(0.0), Color32::from_black_alpha((190.0 * a) as u8));

                let (w, h) = (460.0, 172.0);
                let m = Rect::from_center_size(screen.center() + vec2(0.0, (1.0 - a) * 14.0), vec2(w, h));
                let _ = ui.interact(m, Id::new("close_card"), Sense::click());
                p.rect_filled(m, cr(16.0), Color32::from_rgb(10, 10, 11).gamma_multiply(a));
                p.rect_stroke(m, cr(16.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
                let (x0, x1) = (m.left() + 24.0, m.right() - 24.0);
                p.text(pos2(x0, m.top() + 38.0), Align2::LEFT_CENTER, "Tienes cambios sin aplicar", prop(MED + 3.0), WHITE.gamma_multiply(a));
                p.text(pos2(x0, m.top() + 66.0), Align2::LEFT_CENTER, "Si cierras ahora, se perderán.", prop(SMALL + 2.0), SEC.gamma_multiply(a));

                let by = m.bottom() - 40.0;
                let ab = Rect::from_min_size(pos2(x1 - 112.0, by - 16.0), vec2(112.0, 32.0));
                let aresp = clickable(ui, ab, Id::new("close_apply"), open);
                let ah = ctx.animate_bool_with_time(Id::new("close_apply_h"), open && aresp.hovered(), 0.16);
                p.rect_filled(ab, cr(16.0), lerp_color(WHITE, Color32::from_gray(225), ah).gamma_multiply(a));
                p.text(ab.center(), Align2::CENTER_CENTER, "Aplicar", prop(MED), BLACK.gamma_multiply(a));
                let db = Rect::from_min_size(pos2(ab.left() - 120.0, by - 16.0), vec2(108.0, 32.0));
                let dresp = clickable(ui, db, Id::new("close_discard"), open);
                let dh = ctx.animate_bool_with_time(Id::new("close_discard_h"), open && dresp.hovered(), 0.16);
                p.rect_stroke(db, cr(16.0), hair(1.0, lerp_color(LINE, SEC, dh).gamma_multiply(a)), StrokeKind::Inside);
                p.text(db.center(), Align2::CENTER_CENTER, "Descartar", prop(MED), lerp_color(SEC, WHITE, dh).gamma_multiply(a));
                let cb = Rect::from_min_size(pos2(x0, by - 16.0), vec2(108.0, 32.0));
                let cresp = clickable(ui, cb, Id::new("close_cancel"), open);
                let ch = ctx.animate_bool_with_time(Id::new("close_cancel_h"), open && cresp.hovered(), 0.16);
                p.rect_stroke(cb, cr(16.0), hair(1.0, lerp_color(LINE, SEC, ch).gamma_multiply(a)), StrokeKind::Inside);
                p.text(cb.center(), Align2::CENTER_CENTER, "Cancelar", prop(MED), lerp_color(SEC, WHITE, ch).gamma_multiply(a));

                if open {
                    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                    let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
                    // Intro sobre un botón enfocado con Tab pulsa ese botón: tiene prioridad.
                    if aresp.clicked() || (enter && !dresp.clicked() && !cresp.clicked()) {
                        self.close_modal = false;
                        self.apply();
                        // Si hay un error o falta confirmar la resolución, el panel sigue abierto.
                        if self.apply_msg.is_none() && self.fan_msg.is_none() && self.disp_confirm.is_none() {
                            self.closing = Some(Instant::now());
                        }
                    } else if dresp.clicked() {
                        self.close_modal = false;
                        self.discard();
                        self.closing = Some(Instant::now());
                    } else if cresp.clicked() || esc || back.clicked() {
                        self.close_modal = false;
                    }
                }
            });
        if k < 1.0 {
            ctx.request_repaint();
        }
    }

    /// Vuelve al modo de pantalla que había antes de la prueba.
    fn revert_display(&mut self) {
        let Some((_, prev)) = self.disp_confirm.take() else { return };
        if let Some(info) = self.disp.clone() {
            if let Err(e) = display::set_mode(&info, prev, true) {
                self.apply_msg = Some(format!("No se ha podido deshacer: {e}"));
            }
        }
        self.reload_display_keep_brightness();
    }

    /// Da por bueno el modo de prueba y lo guarda en Windows.
    fn keep_display(&mut self) {
        self.disp_confirm = None;
        if let Some((info, m)) = self.disp.clone().and_then(|i| i.current.map(|m| (i, m))) {
            if let Err(e) = display::set_mode(&info, m, true) {
                self.apply_msg = Some(e);
            }
        }
    }

    /// Tras cambiar la resolución: «Deshacer» / «Mantener», y se deshace sola a los 15 s.
    fn confirm_bar(&mut self, ui: &mut egui::Ui, screen: Rect, inner: Rect, a: f32) {
        let Some((t0, _)) = self.disp_confirm else { return };
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let y = screen.bottom() - BAR_Y;
        let (x0, x1) = (inner.left(), inner.right());
        hline(&p, x0, x1, y - BAR_LINE, LINE.gamma_multiply(a));
        let left = 15.0 - t0.elapsed().as_secs_f32();
        if left <= 0.0 {
            self.revert_display();
            return;
        }
        p.circle_filled(pos2(x0 + 3.0, y), 3.0, WHITE.gamma_multiply(a));
        p.text(pos2(x0 + 14.0, y), Align2::LEFT_CENTER, format!("¿Mantener el modo de pantalla nuevo? Se deshace en {:.0} s", left.ceil()), prop(SMALL + 2.0), WHITE.gamma_multiply(a));
        let kb = Rect::from_min_size(pos2(x1 - 112.0, y - 16.0), vec2(112.0, 32.0));
        let kr = clickable(ui, kb, Id::new("keep_res"), true);
        let kh = ctx.animate_bool_with_time(Id::new("keep_res_h"), kr.hovered(), 0.16);
        p.rect_filled(kb, cr(16.0), lerp_color(WHITE.gamma_multiply(0.92), WHITE, kh).gamma_multiply(a));
        p.text(kb.center(), Align2::CENTER_CENTER, "Mantener", prop(MED), BLACK.gamma_multiply(a));
        let ub = Rect::from_min_size(pos2(kb.left() - 120.0, y - 16.0), vec2(108.0, 32.0));
        let ur = clickable(ui, ub, Id::new("undo_res"), true);
        let uh = ctx.animate_bool_with_time(Id::new("undo_res_h"), ur.hovered(), 0.16);
        p.rect_stroke(ub, cr(16.0), hair(1.0, lerp_color(LINE, SEC, uh).gamma_multiply(a)), StrokeKind::Inside);
        p.text(ub.center(), Align2::CENTER_CENTER, "Deshacer", prop(MED), lerp_color(SEC, WHITE, uh).gamma_multiply(a));
        if kr.clicked() {
            self.keep_display();
        } else if ur.clicked() {
            self.revert_display();
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    /// Barra inferior común: estado, «Descartar» y «Aplicar».
    fn apply_bar(&mut self, ui: &mut egui::Ui, screen: Rect, inner: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let y = screen.bottom() - BAR_Y;
        if self.disp_confirm.is_some() {
            self.confirm_bar(ui, screen, inner, a);
            return;
        }
        let pending = self.pending();
        let (x0, x1) = (inner.left(), inner.right());
        let k = ctx.animate_bool_with_time(Id::new("bar_pending"), pending, 0.25);
        hline(&p, x0, x1, y - BAR_LINE, LINE.gamma_multiply(a));

        // Estado a la izquierda.
        let no_bg = self.apply_msg.is_none() && self.driver_err.is_none() && !self.bg_alive;
        let (msg, col) = match &self.apply_msg {
            Some(m) => (m.clone(), ERROR),
            None if self.driver_err.is_some() => ("No encuentro el driver de Clevo (InsydeDCHU.dll): ejecuta instalar.ps1".to_string(), ERROR),
            None if no_bg => ("El servicio de fondo no está en marcha".to_string(), ERROR),
            None if pending => ("Hay cambios sin aplicar".to_string(), WHITE),
            None => ("Todo aplicado".to_string(), SEC),
        };
        p.circle_filled(pos2(x0 + 3.0, y), 3.0, lerp_color(LINE, WHITE, k).gamma_multiply(a));
        let mr = p.text(pos2(x0 + 14.0, y), Align2::LEFT_CENTER, msg, prop(SMALL + 2.0), col.gamma_multiply(a));
        // Servicio de fondo parado: «Iniciar» lo arranca.
        if no_bg {
            let sb = Rect::from_min_size(pos2(mr.right() + 12.0, y - 12.0), vec2(64.0, 24.0));
            let sresp = clickable(ui, sb, Id::new("start_bg"), true);
            let sh = ctx.animate_bool_with_time(Id::new("start_bg_h"), sresp.hovered(), 0.16);
            p.rect_stroke(sb, cr(12.0), hair(1.0, lerp_color(LINE, SEC, sh).gamma_multiply(a)), StrokeKind::Inside);
            p.text(sb.center(), Align2::CENTER_CENTER, "Iniciar", prop(SMALL + 2.0), lerp_color(SEC, WHITE, sh).gamma_multiply(a));
            if sresp.clicked() {
                win::ensure_background();
                self.bg_alive = true;
                self.bg_check = Instant::now() + Duration::from_secs(5);
            }
        }

        // Aplicar: blanco relleno cuando hay algo pendiente.
        let ab = Rect::from_min_size(pos2(x1 - 112.0, y - 16.0), vec2(112.0, 32.0));
        let aresp = clickable(ui, ab, Id::new("apply_all"), pending);
        let ah = ctx.animate_bool_with_time(Id::new("apply_all_h"), pending && aresp.hovered(), 0.16);
        let fill = lerp_color(HOVER, WHITE, k * (0.92 + 0.08 * ah));
        p.rect_filled(ab, cr(16.0), fill.gamma_multiply(a));
        p.rect_stroke(ab, cr(16.0), hair(1.0, lerp_color(LINE, WHITE, k).gamma_multiply(a)), StrokeKind::Inside);
        p.text(ab.center(), Align2::CENTER_CENTER, "Aplicar", prop(MED), lerp_color(SEC, BLACK, k).gamma_multiply(a));
        if pending && aresp.clicked() {
            self.apply();
        }

        // Descartar.
        let db = Rect::from_min_size(pos2(ab.left() - 120.0, y - 16.0), vec2(108.0, 32.0));
        let dresp = clickable(ui, db, Id::new("discard_all"), pending);
        let dh = ctx.animate_bool_with_time(Id::new("discard_all_h"), pending && dresp.hovered(), 0.16);
        p.rect_stroke(db, cr(16.0), hair(1.0, lerp_color(LINE, SEC, dh).gamma_multiply(a * k)), StrokeKind::Inside);
        p.text(db.center(), Align2::CENTER_CENTER, "Descartar", prop(MED), lerp_color(SEC, WHITE, dh).gamma_multiply(a * k.max(0.35)));
        if pending && dresp.clicked() {
            self.discard();
        }

        // Ctrl+Enter aplica, igual que el botón (no con una ventanita abierta encima).
        if pending && !self.ovl_modal && !self.close_modal && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            self.apply();
        }
    }

    fn t(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn exit_start(&self) -> f32 {
        self.skip_at.map_or(INTRO_EXIT, |s| s.min(INTRO_EXIT))
    }

    /// 0 = intro, 1 = panel.
    fn intro_out(&self) -> f32 {
        ease_out((self.t() - self.exit_start()) / INTRO_FADE)
    }

    fn intro_running(&self) -> bool {
        self.t() < self.exit_start() + INTRO_FADE
    }

    fn reveal_clock(&self) -> f32 {
        match self.section_t0 {
            Some(t0) => t0.elapsed().as_secs_f32(),
            None => self.t() - self.exit_start() - 0.1,
        }
    }

    /// Aparición escalonada de cada bloque: (opacidad, desplazamiento vertical).
    fn reveal(&self, index: usize) -> (f32, f32) {
        if !self.drawing_active {
            return (1.0, 0.0);
        }
        let e = ease_out((self.reveal_clock() - 0.05 * index as f32) / 0.45);
        (e, (1.0 - e) * 10.0)
    }

    fn revealing(&self) -> bool {
        self.reveal_clock() < 1.0
    }

    /// Color que tendría ahora mismo el teclado: la misma función que el proceso de fondo.
    fn light_of(&self, effect: Effect, t: f64) -> Color32 {
        rgb(frame_color(effect, self.s.color, self.s.speed, t, self.temp_smooth))
    }

    fn brightness_k(&self) -> f32 {
        self.s.brightness_level() as f32 / 255.0
    }

    // ------------------------------------------------------------- ventana

    /// Bordes y esquinas para redimensionar (la ventana no tiene marco).
    fn resize_edges(&mut self, ctx: &egui::Context, screen: Rect) {
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.resize_press = false;
        }
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if maximized {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        if !screen.contains(pos) {
            return;
        }
        let dl = pos.x - screen.left();
        let dr = screen.right() - pos.x;
        let dt = pos.y - screen.top();
        let db = screen.bottom() - pos.y;
        let (l, r, t, b) = (dl < EDGE, dr < EDGE, dt < EDGE, db < EDGE);
        let (lc, rc, tc, bc) = (dl < CORNER, dr < CORNER, dt < CORNER, db < CORNER);
        let dir = if (t && lc) || (l && tc) {
            ResizeDirection::NorthWest
        } else if (t && rc) || (r && tc) {
            ResizeDirection::NorthEast
        } else if (b && lc) || (l && bc) {
            ResizeDirection::SouthWest
        } else if (b && rc) || (r && bc) {
            ResizeDirection::SouthEast
        } else if l {
            ResizeDirection::West
        } else if r {
            ResizeDirection::East
        } else if t {
            ResizeDirection::North
        } else if b {
            ResizeDirection::South
        } else {
            return;
        };
        let icon = match dir {
            ResizeDirection::North => CursorIcon::ResizeNorth,
            ResizeDirection::South => CursorIcon::ResizeSouth,
            ResizeDirection::East => CursorIcon::ResizeEast,
            ResizeDirection::West => CursorIcon::ResizeWest,
            ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
            ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
            ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
            ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
        };
        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            self.resize_press = true;
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }

    /// Barra de título: nombre de la app (arriba de la barra lateral) y los tres botones,
    /// todos centrados en la misma fila.
    fn title_bar(&mut self, ui: &mut egui::Ui, screen: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let cy = TITLE_H / 2.0;
        let ls = 20.0;
        p.image(
            self.logo.id(),
            Rect::from_center_size(pos2(PAD + ls / 2.0, cy), vec2(ls, ls)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(a),
        );
        let r = p.text(pos2(PAD + ls + 9.0, cy), Align2::LEFT_CENTER, "Unic", prop(MED + 1.0), WHITE.gamma_multiply(a));
        let r = p.text(pos2(r.right() + 6.0, cy), Align2::LEFT_CENTER, "Center", prop(MED + 1.0), SEC.gamma_multiply(a));
        p.text(pos2(r.right() + 7.0, cy + 1.0), Align2::LEFT_CENTER, crate::APP_VERSION, prop(SMALL), SEC.gamma_multiply(a * 0.8));

        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let btn = 40.0;
        let right = screen.right() - 4.0;
        let buttons_left = right - btn * 3.0;

        let drag = ui.interact(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(buttons_left, TITLE_H)),
            Id::new("drag"),
            Sense::click_and_drag(),
        );
        if drag.drag_started() && !self.resize_press {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }

        for i in 0..3 {
            let id = Id::new(("winbtn", i));
            let hit = Rect::from_min_size(pos2(buttons_left + btn * i as f32, cy - btn / 2.0), vec2(btn, btn));
            let resp = clickable(ui, hit, id, true);
            let h = ctx.animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
            let bg = if i == 2 { Color32::from_rgb(120, 28, 28) } else { HOVER };
            p.rect_filled(hit.shrink(4.0), cr(6.0), bg.gamma_multiply(h * a));
            let col = lerp_color(SEC, WHITE, h).gamma_multiply(a);
            let c = pos2(snap(hit.center().x), snap(cy));
            let g = 4.0; // medio glifo: 8 puntos = 10 px a escala 1.28
            match i {
                0 => hline(&p, c.x - g, c.x + g, c.y, col),
                1 => {
                    let m = ctx.animate_bool_with_time(Id::new("max_state"), maximized, 0.2);
                    let big = Rect::from_center_size(c, vec2(2.0 * g, 2.0 * g));
                    p.rect_stroke(big, cr(1.0), hair(1.0, col.gamma_multiply(1.0 - m)), StrokeKind::Inside);
                    let back = Rect::from_min_size(pos2(c.x - g + 1.5, c.y - g), vec2(6.5, 6.5));
                    let front = Rect::from_min_size(pos2(c.x - g, c.y - g + 1.5), vec2(6.5, 6.5));
                    p.rect_stroke(back, cr(1.0), hair(1.0, col.gamma_multiply(m)), StrokeKind::Inside);
                    p.rect_filled(front, cr(1.0), BLACK.gamma_multiply(m));
                    p.rect_stroke(front, cr(1.0), hair(1.0, col.gamma_multiply(m)), StrokeKind::Inside);
                }
                _ => {
                    p.line_segment([c + vec2(-g, -g), c + vec2(g, g)], hair(1.0, col));
                    p.line_segment([c + vec2(-g, g), c + vec2(g, -g)], hair(1.0, col));
                }
            }
            if resp.clicked() {
                match i {
                    0 => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                    1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                    _ => self.request_close(),
                }
            }
        }
    }

    fn sidebar_w(screen: Rect) -> f32 {
        (screen.width() * 0.2).clamp(204.0, 240.0)
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, screen: Rect, fade: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let w = Self::sidebar_w(screen);
        let a = fade;

        vline(&p, w, TITLE_H + 8.0, screen.bottom() - GAP, LINE.gamma_multiply(a));

        let row_h = 40.0;
        let mut target_y = 0.0;
        for (i, s) in Section::ALL.iter().copied().enumerate() {
            let y = TITLE_H + 32.0 + i as f32 * row_h;
            let r = Rect::from_min_max(pos2(8.0, y - row_h / 2.0), pos2(w - 8.0, y + row_h / 2.0));
            let id = Id::new(("nav", i));
            let selected = self.section == s;
            let resp = clickable(ui, r, id, !selected);
            let h = ctx.animate_bool_with_time(id.with("h"), resp.hovered(), 0.16);
            let on = ctx.animate_bool_with_time(id.with("s"), selected, 0.25);
            p.rect_filled(r, cr(8.0), HOVER.gamma_multiply(h * (1.0 - on) * a));
            let color = lerp_color(lerp_color(SEC, TEXT2, h), WHITE, on);
            let slide = 3.0 * h * (1.0 - on);
            icon(&p, s, pos2(PAD + 8.0 + slide, y), color.gamma_multiply(a));
            p.text(pos2(PAD + 30.0 + slide, y), Align2::LEFT_CENTER, s.name(), prop(MED), color.gamma_multiply(a));
            if selected {
                target_y = y;
            }
            if resp.clicked() && !selected {
                self.section = s;
                self.disp_stale = true;
                self.section_t0 = Some(Instant::now());
            }
        }
        // Marca vertical que se desliza hasta la sección activa.
        let iy = tween(&ctx, Id::new("nav_y"), target_y, 0.38, true);
        vline(&p, 10.0, iy - 9.0, iy + 9.0, WHITE.gamma_multiply(a));

        // Iniciar con Windows, abajo del todo.
        // Misma altura que la barra de aplicar (BAR_Y y su línea).
        let y = screen.bottom() - BAR_Y;
        hline(&p, PAD, w - PAD, y - BAR_LINE, LINE.gamma_multiply(a));
        let tr = Rect::from_min_size(pos2(PAD, y - 8.0), vec2(30.0, 16.0));
        let resp = clickable(ui, Rect::from_min_max(tr.min - vec2(4.0, 6.0), pos2(w - 8.0, tr.bottom() + 6.0)), Id::new("auto"), true);
        if resp.clicked() {
            self.autostart = !self.autostart;
            win::set_autostart(self.autostart);
        }
        let h = ctx.animate_bool_with_time(Id::new("auto_h"), resp.hovered(), 0.16);
        let on = tween(&ctx, Id::new("auto_on"), if self.autostart { 1.0 } else { 0.0 }, 0.32, true);
        let onc = on.clamp(0.0, 1.0);
        p.rect_filled(tr, cr(9.0), WHITE.gamma_multiply(onc * a));
        p.rect_stroke(tr, cr(9.0), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, h), WHITE, onc).gamma_multiply(a)), StrokeKind::Inside);
        let kx = tr.left() + 8.0 + (tr.width() - 16.0) * on;
        p.circle_filled(pos2(kx, tr.center().y), KNOB - 1.5, lerp_color(TEXT2, BLACK, onc).gamma_multiply(a));
        // El texto no puede pasar del margen derecho de la barra lateral.
        let room = w - PAD - (tr.right() + 10.0);
        let size = [SMALL + 2.0, SMALL + 1.0, SMALL, SMALL - 1.0]
            .into_iter()
            .find(|sz| p.layout_no_wrap("Iniciar con Windows".into(), prop(*sz), WHITE).size().x <= room)
            .unwrap_or(SMALL - 1.0);
        p.text(
            pos2(tr.right() + 10.0, y),
            Align2::LEFT_CENTER,
            "Iniciar con Windows",
            prop(size),
            lerp_color(SEC, TEXT2, h).gamma_multiply(a),
        );
    }

    // ---------------------------------------------------------------- intro

    fn splash(&self, ui: &mut egui::Ui, screen: Rect) {
        let out = self.intro_out();
        if out >= 1.0 {
            return;
        }
        let t = self.t();
        let p = ui.painter().clone();
        let alpha = 1.0 - out;
        let c = screen.center() + vec2(0.0, -16.0 - 12.0 * out);

        const BRAND: &str = concat!("Center ", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
        let name_font = thin(46.0);
        let brand_font = prop(18.0);
        let spacing = 7.0;
        let chars: Vec<String> = "UNIC".chars().map(|ch| ch.to_string()).collect();
        let widths: Vec<f32> = chars.iter().map(|s| p.layout_no_wrap(s.clone(), name_font.clone(), WHITE).size().x).collect();
        let name_w: f32 = widths.iter().sum::<f32>() + spacing * (chars.len() as f32 - 1.0);
        let brand_w = p.layout_no_wrap(BRAND.into(), brand_font.clone(), WHITE).size().x;
        let gap = 22.0;
        let total = name_w + gap * 2.0 + brand_w;

        // Logo: aparece con un pequeño giro de escala.
        let kl = ease_out_back((t - 0.0) / 0.55).max(0.0);
        let ls = 72.0 * (0.82 + 0.18 * kl);
        p.image(
            self.logo.id(),
            Rect::from_center_size(pos2(c.x, c.y - 84.0), vec2(ls, ls)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(ease_out(t / 0.4) * alpha),
        );

        // Nombre, letra a letra.
        let mut x = c.x - total / 2.0;
        for (i, (s, w)) in chars.iter().zip(widths.iter()).enumerate() {
            let k = ease_out((t - 0.10 - 0.055 * i as f32) / 0.4);
            p.text(pos2(x, c.y + (1.0 - k) * 10.0), Align2::LEFT_CENTER, s, name_font.clone(), WHITE.gamma_multiply(k * alpha));
            x += w + spacing;
        }
        x += gap - spacing;

        // Separador fino en lugar del guion.
        let ks = ease_out((t - 0.45) / 0.35);
        let half = 12.0 * ks;
        vline(&p, x, c.y - half, c.y + half, SEC.gamma_multiply(alpha));
        x += gap;

        // Marca.
        let kb = ease_out((t - 0.6) / 0.4);
        p.text(pos2(x - (1.0 - kb) * 8.0, c.y + 2.0), Align2::LEFT_CENTER, BRAND, brand_font, SEC.gamma_multiply(kb * alpha));

        // Barra de carga de 1 px.
        let bw = 200.0;
        let by = c.y + 54.0;
        let x0 = c.x - bw / 2.0;
        let fill = ease_in_out((t - 0.2) / 1.15).max(out);
        let kl = ease_out((t - 0.15) / 0.3);
        hline(&p, x0, x0 + bw, by, LINE.gamma_multiply(kl * alpha));
        hline(&p, x0, x0 + bw * fill, by, WHITE.gamma_multiply(kl * alpha));

        // Firma.
        let kf = ease_out((t - 0.75) / 0.45);
        spaced(&p, pos2(c.x, by + 26.0 + (1.0 - kf) * 6.0), Align2::CENTER_CENTER, "F3LIP3X", SMALL, SEC.gamma_multiply(kf * alpha));
    }

    // --------------------------------------------------------------- teclado

    fn keyboard(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let (a, _) = self.reveal(0);
        let status = if self.s.brightness == 0 { "Apagado".to_string() } else { self.s.effect.name().to_string() };
        header(&p, x0, x1, inner.top() + 16.0, "Teclado", &status, SEC, a * fade);

        let top = inner.top() + 48.0;
        let left_w = ((inner.width() - 32.0) * 0.56).floor();
        let right_x = x0 + left_w + 32.0;
        let right_w = x1 - right_x;

        let body_h = (left_w / 2.5).clamp(96.0, 300.0);
        let avail = inner.bottom() - top;
        // Lo que va debajo de la vista previa: nombre (32) + brillo, color, velocidad (3 × 64).
        let body_h = body_h.min(avail - 32.0 - 3.0 * 64.0 - 24.0).max(80.0);
        let body = Rect::from_min_size(pos2(x0 + 12.0, top + 12.0), vec2(left_w - 24.0, body_h));
        self.preview(ui, body, fade);

        // Con la ventana alta, brillo, color y velocidad se separan un poco más.
        let step = 64.0 + ((inner.bottom() - body.bottom() - 40.0 - 3.0 * 64.0 - 24.0) / 3.0).clamp(0.0, 30.0);
        let mut y = body.bottom() + 40.0;
        self.brightness(ui, x0, x0 + left_w, y, fade, active);
        y += step;
        self.color(ui, x0, x0 + left_w, y, fade, active);
        y += step;
        self.speed(ui, x0, x0 + left_w, y, fade, active);

        vline(&p, x0 + left_w + 16.0, top + 4.0, (y + 32.0).min(inner.bottom()), LINE.gamma_multiply(fade * self.reveal(1).0));
        self.effects(ui, right_x, right_w, top, inner.bottom(), fade, active);
    }

    fn preview(&mut self, ui: &mut egui::Ui, body: Rect, fade: f32) {
        let (a, dy) = self.reveal(1);
        let a = a * fade;
        let p = ui.painter().clone();
        let t = self.anim_t;
        let light = self.light_of(self.s.effect, t);
        let k = self.brightness_k();
        let body = body.translate(vec2(0.0, dy));

        // Halo suave: muchas capas finas con poca opacidad.
        for i in 1..=18 {
            let fi = i as f32;
            let alpha = 0.055 * k * (1.0 - fi / 19.0).powi(2);
            p.rect_stroke(body.expand(fi * 1.6), cr(14.0 + fi * 1.6), Stroke::new(1.8_f32, light.gamma_multiply(alpha * a)), StrokeKind::Outside);
        }
        // Reflejo en el "suelo": bandas que se abren y se apagan hacia abajo.
        for i in 0..16 {
            let fi = i as f32;
            let y = body.bottom() + 6.0 + fi * 1.5;
            let inset = body.width() * (0.08 + 0.012 * fi);
            let alpha = 0.10 * k * (1.0 - fi / 16.0).powi(2);
            p.line_segment([pos2(body.left() + inset, y), pos2(body.right() - inset, y)], Stroke::new(1.5_f32, light.gamma_multiply(alpha * a)));
        }
        p.rect_filled(body, cr(14.0), BLACK);
        p.rect_stroke(body, cr(14.0), hair(1.0, lerp_color(LINE, light, 0.35 * k).gamma_multiply(a)), StrokeKind::Inside);

        // Teclas.
        let rows: [&[f32]; 5] = [
            &[1.0; 15],
            &[1.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.5],
            &[1.75, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.25],
            &[2.25, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.75],
            &[1.25, 1.25, 1.25, 6.5, 1.25, 1.25, 0.75, 0.75, 0.75],
        ];
        let inner = body.shrink((body.height() * 0.1).clamp(10.0, 18.0));
        let gap = if body.width() < 300.0 { 3.0 } else { 4.0 };
        let row_h = (inner.height() - gap * 4.0) / 5.0;
        for (ri, row) in rows.iter().enumerate() {
            let units: f32 = row.iter().sum();
            let unit = (inner.width() - gap * (row.len() as f32 - 1.0)) / units;
            let mut x = inner.left();
            let y = inner.top() + ri as f32 * (row_h + gap);
            for (ki, w) in row.iter().enumerate() {
                let r = Rect::from_min_size(pos2(x, y), vec2(unit * w, row_h));
                let depth = 0.85 + 0.15 * (((ri * 7 + ki * 3) % 5) as f32 / 4.0);
                p.rect_filled(r, cr(3.0), light.gamma_multiply(0.10 * k * depth * a));
                p.rect_stroke(r, cr(3.0), hair(1.0, lerp_color(LINE, light, k * depth).gamma_multiply(a)), StrokeKind::Inside);
                x += unit * w + gap;
            }
        }

        let caption = match self.s.effect {
            Effect::Temperature => match self.temp_smooth {
                Some(c) => format!("Procesador a {c:.0} °C"),
                None => "Esperando lectura de temperatura".to_string(),
            },
            _ if self.s != self.applied => "Vista previa · pulsa «Aplicar» para enviarlo al teclado".to_string(),
            _ => "Vista previa · igual que el teclado".to_string(),
        };
        spaced(&p, pos2(body.center().x, body.bottom() + 28.0), Align2::CENTER_CENTER, &caption, SMALL, SEC.gamma_multiply(a));
    }

    fn effects(&mut self, ui: &mut egui::Ui, x0: f32, w: f32, top: f32, bottom: f32, fade: f32, active: bool) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (a, dy) = self.reveal(2);
        let a = a * fade;
        let x1 = x0 + w;
        label(&p, x0, x1, top + 8.0 + dy, "Efecto", None, a);

        // Con poca altura las filas se estrechan para que los chips de abajo quepan sobre la barra.
        let cols = if w >= 6.0 * 62.0 + 5.0 * 8.0 { 6 } else { 3 };
        let chips_h = if cols == 6 { 30.0 } else { 68.0 };
        let row_h = ((bottom - top - 24.0 - 32.0 - chips_h) / Effect::ALL.len() as f32).clamp(26.0, 40.0);
        let t = self.anim_t;
        self.swatch_hover = false;
        let k = self.brightness_k().max(0.25);
        let mut sel_y = 0.0;
        for (i, e) in Effect::ALL.iter().copied().enumerate() {
            let (ra, rdy) = self.reveal(2 + i / 2);
            let ra = ra * fade;
            let y0 = top + 24.0 + i as f32 * row_h + rdy;
            let r = Rect::from_min_size(pos2(x0, y0), vec2(w, row_h));
            let id = Id::new(("efx", i));
            let selected = self.s.effect == e;
            let resp = clickable(ui, r, id, active && !selected);
            let h = ctx.animate_bool_with_time(id.with("h"), active && resp.hovered(), 0.16);
            let on = ctx.animate_bool_with_time(id.with("s"), selected, 0.25);
            let color = lerp_color(lerp_color(TEXT2, WHITE, h * 0.6), WHITE, on);
            let cy = r.center().y;
            let slide = 3.0 * h * (1.0 - on);

            // Muestra animada del efecto.
            // Solo se mueve la del efecto elegido o la que se señala con el ratón.
            let hovered = active && resp.hovered();
            self.swatch_hover |= hovered && e.animated();
            let moving = selected || hovered;
            let sw = self.light_of(e, if moving { t } else { 0.6 } + i as f64 * 0.37);
            let sc = pos2(x0 + 20.0 + slide, cy);
            p.circle_filled(sc, 9.0, sw.gamma_multiply(0.10 * k * ra));
            p.circle_filled(sc, 4.5, sw.gamma_multiply(k * ra));
            p.circle_stroke(sc, 4.5, hair(1.0, LINE.gamma_multiply(ra)));

            p.text(pos2(x0 + 40.0 + slide, cy), Align2::LEFT_CENTER, e.name(), prop(MED), color.gamma_multiply(ra));
            let tags = match (e.uses_color(), e.uses_speed()) {
                (true, true) => "Color · velocidad",
                (true, false) => "Color",
                (false, true) => "Velocidad",
                (false, false) => "",
            };
            if w > 260.0 {
                p.text(pos2(x1, cy), Align2::RIGHT_CENTER, tags, prop(SMALL), SEC.gamma_multiply(ra * (0.75 + 0.25 * on.max(h))));
            }
            if i + 1 < Effect::ALL.len() {
                hline(&p, x0 + 40.0, x1, r.bottom(), LINE.gamma_multiply(ra * 0.7));
            }
            if selected {
                sel_y = cy;
            }
            if active && resp.clicked() && !selected {
                self.s.effect = e;
                self.changed();
            }
        }
        // Marca que se desliza hasta el efecto elegido.
        let y = tween(&ctx, Id::new("efx_y"), sel_y, 0.36, true);
        vline(&p, x0 + 2.0, y - 8.0, y + 8.0, WHITE.gamma_multiply(a));

        // Apagar la luz si no se usa el portátil.
        let (ra, rdy) = self.reveal(6);
        let ra = ra * fade;
        let y0 = top + 24.0 + Effect::ALL.len() as f32 * row_h + 16.0 + rdy;
        let hint = if self.s.kb_idle_min == 0 { "Siempre encendida" } else { "Vuelve al tocar algo" };
        // La pista solo cabe a la derecha si la columna es ancha.
        label(&p, x0, x1, y0, "Apagar si no se usa", (w > 380.0).then_some(hint), ra);
        const IDLE: [u8; 6] = [0, 1, 5, 15, 30, 60];
        let names: Vec<String> = IDLE
            .iter()
            .map(|m| match m {
                0 => "Nunca".to_string(),
                60 => "1 h".to_string(),
                m => format!("{m} min"),
            })
            .collect();
        let sel = IDLE.iter().position(|m| *m == self.s.kb_idle_min);
        // Todas en una fila si hay sitio; si no, dos filas de tres (así no se aplastan).
        if let Some(i) = Self::chips(ui, "kb_idle", x0, y0 + 16.0, w, cols, &names, sel, ra, active) {
            self.s.kb_idle_min = IDLE[i];
            self.changed();
        }
    }

    fn brightness(&mut self, ui: &mut egui::Ui, x0: f32, x1: f32, top: f32, fade: f32, active: bool) {
        let (a, dy) = self.reveal(3);
        let a = a * fade;
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let top = top + dy;
        let names = ["Apagado", "25 %", "50 %", "75 %", "100 %"];
        label(&p, x0, x1, top, "Brillo", None, a);

        // Pista segmentada de 1 px con su valor debajo de cada tramo.
        let y = top + 24.0;
        let seg_gap = 6.0;
        let seg_w = (x1 - x0 - seg_gap * 4.0) / 5.0;
        let resp = ui.interact(Rect::from_min_max(pos2(x0, y - 14.0), pos2(x1, y + 26.0)), Id::new("bri"), Sense::click_and_drag());
        if active && resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if let Some(pos) = resp.interact_pointer_pos() {
            if active && (resp.clicked() || resp.dragged()) {
                let i = ((pos.x - x0) / (seg_w + seg_gap)).floor().clamp(0.0, 4.0) as u8;
                if i != self.s.brightness {
                    self.s.brightness = i;
                    self.changed();
                }
            }
        }
        let cur = tween(&ctx, Id::new("bri_v"), self.s.brightness as f32, 0.34, true);
        for i in 0..5 {
            let sx = x0 + i as f32 * (seg_w + seg_gap);
            let fill = (cur + 1.0 - i as f32).clamp(0.0, 1.0);
            let lit = i as u8 <= self.s.brightness;
            hline(&p, sx, sx + seg_w, y, LINE.gamma_multiply(a));
            if fill > 0.0 {
                hline(&p, sx, sx + seg_w * fill, y, WHITE.gamma_multiply(a));
            }
            let c = if i as u8 == self.s.brightness { WHITE } else if lit { TEXT2 } else { SEC };
            p.text(pos2(sx + seg_w / 2.0, y + 14.0), Align2::CENTER_CENTER, names[i], prop(SMALL), c.gamma_multiply(a));
        }
        let kx = x0 + cur.clamp(0.0, 4.0) * (seg_w + seg_gap) + seg_w / 2.0;
        let grow = ctx.animate_bool_with_time(Id::new("bri_g"), active && (resp.hovered() || resp.dragged()), 0.15);
        p.circle_filled(pos2(kx, y), KNOB * (1.0 + 0.2 * grow), WHITE.gamma_multiply(a));
    }

    fn color(&mut self, ui: &mut egui::Ui, x0: f32, x1: f32, top: f32, fade: f32, active: bool) {
        let (a, dy) = self.reveal(4);
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let uses = self.s.effect.uses_color();
        let on = ctx.animate_bool_with_time(Id::new("color_on"), uses, 0.3);
        let a = a * fade * (DISABLED + (1.0 - DISABLED) * on);
        let enabled = active && uses;
        let top = top + dy;
        label(&p, x0, x1, top, "Color", if uses { None } else { Some("No lo usa este efecto") }, a);

        let y = top + 24.0;
        let xs1 = x1 - 28.0;
        let white_c = pos2(x1 - 8.0, y);

        // Franja de tonos de 2 px.
        let n = 90;
        for i in 0..n {
            let f0 = i as f32 / n as f32;
            let f1 = (i + 1) as f32 / n as f32;
            let c = rgb(hsv_to_rgb(f0 * 360.0, 1.0, 1.0));
            p.line_segment([pos2(x0 + (xs1 - x0) * f0, y), pos2(x0 + (xs1 - x0) * f1, y)], Stroke::new(2.0 * px(), c.gamma_multiply(a)));
        }
        let strip = ui.interact(Rect::from_min_max(pos2(x0 - 8.0, y - 12.0), pos2(xs1 + 8.0, y + 12.0)), Id::new("hue"), Sense::click_and_drag());
        if enabled && strip.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if let Some(pos) = strip.interact_pointer_pos() {
            if enabled && (strip.clicked() || strip.dragged()) {
                self.hue = ((pos.x - x0) / (xs1 - x0)).clamp(0.0, 1.0) * 360.0;
                self.s.color = hsv_to_rgb(self.hue, 1.0, 1.0);
                self.changed();
            }
        }

        // Blanco.
        let wresp = clickable(ui, Rect::from_center_size(white_c, vec2(22.0, 22.0)), Id::new("white"), enabled);
        let is_white = rgb_to_hs(self.s.color).1 < 0.05;
        let wh = ctx.animate_bool_with_time(Id::new("white_h"), enabled && wresp.hovered(), 0.15);
        p.circle_stroke(white_c, 7.5, hair(1.0, lerp_color(LINE, SEC, wh).gamma_multiply(a)));
        p.circle_filled(white_c, 3.2 + wh, WHITE.gamma_multiply(a));
        if enabled && wresp.clicked() {
            self.s.color = [255, 255, 255];
            self.changed();
        }

        // Selector que se desliza.
        let target = if is_white { white_c.x } else { x0 + (xs1 - x0) * self.hue / 360.0 };
        let kx = tween(&ctx, Id::new("knob_x"), target, 0.3, !strip.dragged());
        let grow = ctx.animate_bool_with_time(Id::new("knob_g"), enabled && (strip.hovered() || strip.dragged() || wresp.hovered()), 0.15);
        let r = KNOB + 1.5 * grow;
        p.circle_filled(pos2(kx, y), r + 1.0, BLACK.gamma_multiply(a));
        p.circle_stroke(pos2(kx, y), r + 1.0, hair(1.0, WHITE.gamma_multiply(a)));
        p.circle_filled(pos2(kx, y), r - 2.0, rgb(self.s.color).gamma_multiply(a));
    }

    fn speed(&mut self, ui: &mut egui::Ui, x0: f32, x1: f32, top: f32, fade: f32, active: bool) {
        let (a, dy) = self.reveal(5);
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let uses = self.s.effect.uses_speed();
        let on = ctx.animate_bool_with_time(Id::new("speed_on"), uses, 0.3);
        let a = a * fade * (DISABLED + (1.0 - DISABLED) * on);
        let top = top + dy;
        label(&p, x0, x1, top, "Velocidad", if uses { None } else { Some("No lo usa este efecto") }, a);
        let names: Vec<String> = Speed::ALL.iter().map(|s| s.name().to_string()).collect();
        let sel = Speed::ALL.iter().position(|s| *s == self.s.speed);
        let cell = ((x1 - x0) / 3.0).min(120.0);
        if let Some(i) = Self::option_row(ui, "spd", x0, top + 26.0, cell, &names, sel, a, active && uses) {
            self.s.speed = Speed::ALL[i];
            self.changed();
        }
    }

    // ----------------------------------------------------- piezas comunes

    /// Fila de opciones horizontales con subrayado que se desliza. Devuelve el índice pulsado.
    #[allow(clippy::too_many_arguments)]
    fn option_row(
        ui: &mut egui::Ui,
        key: &str,
        x0: f32,
        y: f32,
        cell_w: f32,
        names: &[String],
        selected: Option<usize>,
        a: f32,
        active: bool,
    ) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let mut sel = (0.0, 0.0);
        let mut clicked = None;
        for (i, name) in names.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x0 + i as f32 * cell_w, y - 14.0), vec2(cell_w, 28.0));
            let id = Id::new((key, i));
            let is_sel = selected == Some(i);
            let resp = clickable(ui, r, id, active && !is_sel);
            let h = ctx.animate_bool_with_time(id.with("h"), active && resp.hovered(), 0.16);
            let on = ctx.animate_bool_with_time(id.with("s"), is_sel, 0.25);
            let c = lerp_color(lerp_color(TEXT2, WHITE, h * 0.6), WHITE, on);
            let tr = p.text(pos2(r.left(), y), Align2::LEFT_CENTER, name, prop(MED), c.gamma_multiply(a));
            if is_sel {
                sel = (tr.left(), tr.width());
            }
            if active && resp.clicked() && !is_sel {
                clicked = Some(i);
            }
        }
        let vis = ctx.animate_bool_with_time(Id::new((key, "vis")), selected.is_some(), 0.25);
        let ux = tween(&ctx, Id::new((key, "x")), sel.0, 0.36, true);
        let uw = tween(&ctx, Id::new((key, "w")), sel.1, 0.36, false);
        hline(&p, ux, ux + uw, y + 13.0, WHITE.gamma_multiply(a * vis));
        clicked
    }

    /// Losetas seleccionables con nombre y una línea de descripción. Devuelve el índice pulsado.
    #[allow(clippy::too_many_arguments)]
    fn tiles(
        &self,
        ui: &mut egui::Ui,
        key: &str,
        area: Rect,
        cols: usize,
        tile_h: f32,
        items: &[(&str, String)],
        selected: Option<usize>,
        fade: f32,
        active: bool,
        reveal0: usize,
    ) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let tile_w = (area.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
        let mut clicked = None;
        for (i, (name, desc)) in items.iter().enumerate() {
            let (ra, rdy) = self.reveal(reveal0 + i);
            let a = ra * fade;
            let (col, row) = (i % cols, i / cols);
            let r = Rect::from_min_size(
                pos2(area.left() + col as f32 * (tile_w + GAP), area.top() + row as f32 * (tile_h + GAP) + rdy),
                vec2(tile_w, tile_h),
            );
            let id = Id::new((key, i));
            let is_sel = selected == Some(i);
            let resp = clickable(ui, r, id, active && !is_sel);
            let h = ctx.animate_bool_with_time(id.with("h"), active && resp.hovered(), 0.16);
            let on = ctx.animate_bool_with_time(id.with("s"), is_sel, 0.28);
            p.rect_filled(r, cr(12.0), HOVER.gamma_multiply(h.max(on * 0.6) * a));
            let border = lerp_color(lerp_color(LINE, SEC, h * 0.6), WHITE, on);
            p.rect_stroke(r, cr(12.0), hair(1.0, border.gamma_multiply(a)), StrokeKind::Inside);
            let tx = r.left() + 20.0 + 2.0 * h * (1.0 - on);
            let name_c = lerp_color(lerp_color(TEXT2, WHITE, h * 0.6), WHITE, on);
            p.text(pos2(tx, r.top() + tile_h * 0.38), Align2::LEFT_CENTER, *name, prop(MED + 1.0), name_c.gamma_multiply(a));
            p.text(pos2(tx, r.top() + tile_h * 0.68), Align2::LEFT_CENTER, desc, prop(SMALL + 1.0), SEC.gamma_multiply(a));
            // Punto de selección arriba a la derecha.
            let dc = pos2(r.right() - 18.0, r.top() + 18.0);
            p.circle_stroke(dc, 4.0, hair(1.0, lerp_color(LINE, WHITE, on.max(h * 0.5)).gamma_multiply(a)));
            let k = ease_out_back(on);
            p.circle_filled(dc, 2.2 * k, WHITE.gamma_multiply(a * on));
            if active && resp.clicked() && !is_sel {
                clicked = Some(i);
            }
        }
        clicked
    }

    // --------------------------------------------------------- ventiladores

    fn bases_ok(&self) -> Option<&Bases> {
        self.bases.as_ref().and_then(|b| b.as_ref().ok())
    }

    /// Guarda la curva editada y pasa a "personalizado" si es válida con el punto fijo real.
    fn commit_curve(&mut self) {
        let Some(b) = self.bases_ok().copied() else {
            self.fan_msg = Some(match &self.bases {
                Some(Err(e)) => e.clone(),
                _ => "Aún no hay datos del firmware".to_string(),
            });
            return;
        };
        let check = fan::validate(&b.cpu, &self.draft.cpu)
            .map_err(|e| format!("Procesador: {e}"))
            .and_then(|_| fan::validate(&b.gpu, &self.draft.gpu).map_err(|e| format!("Gráfica: {e}")));
        match check {
            Ok(()) => {
                self.s.fan_curves = self.draft;
                self.s.fan = Some(FanMode::Custom);
                self.fan_msg = None;
                self.fan_status = None;
                self.changed();
            }
            Err(e) => self.fan_msg = Some(e),
        }
    }

    fn fans(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());

        let (a, _) = self.reveal(0);
        let status = match self.s.fan {
            None => "Sin tocar".to_string(),
            Some(FanMode::Auto) => FanMode::Auto.name().to_string(),
            Some(f) => format!("{} · vuelve a automático al salir", f.name()),
        };
        header(&p, x0, x1, inner.top() + 16.0, "Ventiladores", &status, SEC, a * fade);

        // Modo.
        let (a, dy) = self.reveal(1);
        let a = a * fade;
        let y = inner.top() + 64.0 + dy;
        let names: Vec<String> = FanMode::ALL.iter().map(|m| m.name().to_string()).collect();
        let selected = self.s.fan.and_then(|f| FanMode::ALL.iter().position(|m| *m == f));
        if let Some(i) = Self::option_row(ui, "fan", x0, y, 136.0, &names, selected, a, active) {
            match FanMode::ALL[i] {
                m => {
                    self.s.fan = Some(m);
                    self.fan_msg = None;
                    self.changed();
                }
            }
        }

        // Tarjetas en vivo.
        let (a, dy) = self.reveal(2);
        let a = a * fade;
        let cy0 = inner.top() + 96.0 + dy;
        let card_h = 104.0;
        let card_w = (inner.width() - GAP) / 2.0;
        let r = self.reading;
        let cards = [
            ("Procesador", r.map(|r| (r.cpu_temp, r.cpu_rpm, r.cpu_duty))),
            ("Gráfica", r.map(|r| (r.gpu_temp, r.gpu_rpm, r.gpu_duty))),
        ];
        for (i, (name, val)) in cards.iter().enumerate() {
            let card = Rect::from_min_size(pos2(x0 + i as f32 * (card_w + GAP), cy0), vec2(card_w, card_h));
            p.rect_stroke(card, cr(12.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
            let id = Id::new(("live", i));
            let has = ctx.animate_bool_with_time(id.with("has"), val.is_some(), 0.4);
            let (temp, rpm, duty) = val.map_or((0.0, 0.0, 0.0), |(t, r, d)| (t as f32, r as f32, d as f32 / 255.0));
            // Sin transición: llega una lectura por segundo y animar cada una redibujaba el panel
            // sin parar (un 15 % de un núcleo).
            let (tv, rv, dv) = (temp, rpm, duty);
            let color = lerp_color(SEC, temp_color(tv), has);

            // Arco del ventilador (%).
            let gc = pos2(card.left() + 52.0, card.center().y + 2.0);
            let gr = 30.0;
            let a0 = std::f32::consts::PI * 0.75;
            let sweep = std::f32::consts::PI * 1.5;
            p.add(Shape::line(arc_points(gc, gr, a0, a0 + sweep), hair(1.0, LINE.gamma_multiply(a))));
            if dv > 0.002 {
                p.add(Shape::line(arc_points(gc, gr, a0, a0 + sweep * dv.clamp(0.0, 1.0)), Stroke::new(2.0 * px(), color.gamma_multiply(a * has))));
            }
            let pct = if val.is_some() { format!("{:.0}", dv * 100.0) } else { "—".into() };
            p.text(gc - vec2(0.0, 2.0), Align2::CENTER_CENTER, pct, prop(MED + 1.0), TEXT2.gamma_multiply(a));
            p.text(gc + vec2(0.0, 14.0), Align2::CENTER_CENTER, "%", prop(SMALL), SEC.gamma_multiply(a));

            let tx = card.left() + 104.0;
            let name_r = spaced(&p, pos2(tx, card.top() + 20.0), Align2::LEFT_CENTER, name, SMALL, SEC.gamma_multiply(a));
            let usage = if i == 0 { self.sys.cpu } else { self.sys.dgpu };
            let usage_txt = usage.map_or("Uso —".to_string(), |u| format!("Uso {u:.0} %"));
            // Con la tarjeta estrecha el uso se queda sin sitio junto al nombre: se omite.
            let usage_w = p.layout_no_wrap(usage_txt.clone(), prop(SMALL + 2.0), WHITE).size().x;
            if card.right() - 16.0 - usage_w > name_r.right() + 12.0 {
                p.text(pos2(card.right() - 16.0, card.top() + 20.0), Align2::RIGHT_CENTER, usage_txt, prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
            }
            let big = if val.is_some() || has > 0.01 { format!("{:.0}", tv) } else { "—".to_string() };
            let tr = p.text(pos2(tx - 2.0, card.top() + 52.0), Align2::LEFT_CENTER, big, thin(BIG), color.gamma_multiply(a));
            p.text(pos2(tr.right() + 4.0, tr.top() + 12.0), Align2::LEFT_CENTER, "°C", prop(MED), SEC.gamma_multiply(a));
            let rpm_text = if val.is_some() { format!("{} rpm", thousands(rv.round().max(0.0) as u32)) } else { "Sin lectura".to_string() };
            p.text(pos2(tx, card.top() + 84.0), Align2::LEFT_CENTER, rpm_text, prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
        }

        // Editor de curva.
        let (a, dy) = self.reveal(3);
        self.curve_editor(ui, Rect::from_min_max(pos2(x0, cy0 + card_h + 24.0 + dy), pos2(x1, inner.bottom())), a * fade, active);
    }

    fn curve_editor(&mut self, ui: &mut egui::Ui, area: Rect, a: f32, active: bool) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (area.left(), area.right());
        let y = area.top() + 8.0;

        // Fila: pestañas procesador / gráfica, estado y botones.
        let names = vec!["Procesador".to_string(), "Gráfica".to_string()];
        if let Some(i) = Self::option_row(ui, "ctab", x0, y, 112.0, &names, Some(self.curve_gpu as usize), a, active) {
            self.curve_gpu = i == 1;
        }

        let bases = self.bases_ok().copied();
        let can_apply = bases.is_some();
        let pending = self.draft != self.applied.fan_curves;

        // Botón aplicar (contorno) y restablecer (texto).
        let _ = can_apply;
        let rb = Rect::from_min_size(pos2(x1 - 104.0, y - 14.0), vec2(104.0, 28.0));
        let rresp = clickable(ui, rb, Id::new("reset"), active);
        let rh = ctx.animate_bool_with_time(Id::new("reset_h"), active && rresp.hovered(), 0.16);
        p.text(pos2(rb.right() - 8.0, y), Align2::RIGHT_CENTER, "Restablecer", prop(SMALL + 2.0), lerp_color(SEC, WHITE, rh).gamma_multiply(a));
        if active && rresp.clicked() {
            self.draft = Curves::PRESET;
            self.fan_msg = None;
        }

        // Mensaje de estado bajo la fila.
        let (msg, msg_c) = if let Some(m) = &self.fan_msg {
            (m.clone(), ERROR)
        } else if let Some(m) = self.fan_status.as_ref().filter(|_| self.s.fan == Some(FanMode::Custom)) {
            (format!("El proceso de fondo no la aplicó: {m}"), ERROR)
        } else if let Some(Err(e)) = &self.bases {
            (format!("Sin curva: {e}"), ERROR)
        } else if bases.is_none() {
            ("Leyendo el punto fijo del firmware…".to_string(), SEC)
        } else if self.s.fan != Some(FanMode::Custom) {
            ("La curva solo se usa en modo Personalizado · al arrastrar un punto se elige ese modo".to_string(), SEC)
        } else if pending {
            ("Curva sin aplicar · pulsa «Aplicar» abajo · «Restablecer» vuelve al preajuste F3LIP3X".to_string(), SEC)
        } else {
            ("Curva guardada".to_string(), SEC)
        };
        spaced(&p, pos2(x0, y + 26.0), Align2::LEFT_CENTER, &msg, SMALL, msg_c.gamma_multiply(a));
        // Fuera de «Personalizado» la curva no se envía: el editor se ve atenuado.
        let a = if self.s.fan == Some(FanMode::Custom) { a } else { a * 0.6 };

        // Gráfica.
        let g = Rect::from_min_max(pos2(x0 + 36.0, y + 46.0), pos2(x1 - 8.0, (area.bottom() - 24.0).min(y + 46.0 + 360.0)));
        if g.height() < 60.0 {
            return;
        }
        let base = *bases.as_ref().map_or(&FALLBACK_BASE, |b| b.get(self.curve_gpu));
        let fx = |t: f32| g.left() + (t - GRAPH_T0) / (100.0 - GRAPH_T0) * g.width();
        let fy = |d: f32| g.bottom() - d / 100.0 * g.height();
        let inv = |pos: Pos2| {
            let t = GRAPH_T0 + (pos.x - g.left()) / g.width() * (100.0 - GRAPH_T0);
            let d = (g.bottom() - pos.y) / g.height() * 100.0;
            (t.round() as i32, d.round() as i32)
        };

        // Rejilla.
        for t in [20.0, 40.0, 60.0, 80.0, 100.0] {
            vline(&p, fx(t), g.top(), g.bottom(), LINE.gamma_multiply(a * 0.8));
            p.text(pos2(fx(t), g.bottom() + 12.0), Align2::CENTER_CENTER, format!("{t:.0}°"), prop(SMALL), SEC.gamma_multiply(a));
        }
        for d in [0.0, 25.0, 50.0, 75.0, 100.0] {
            hline(&p, g.left(), g.right(), fy(d), LINE.gamma_multiply(a * 0.8));
            p.text(pos2(g.left() - 8.0, fy(d)), Align2::RIGHT_CENTER, format!("{d:.0}"), prop(SMALL), SEC.gamma_multiply(a));
        }
        // Límite de seguridad.
        let sx = snap(fx(fan::SAFE_TEMP as f32));
        p.extend(Shape::dashed_line(&[pos2(sx, g.top()), pos2(sx, g.bottom())], hair(1.0, SEC.gamma_multiply(a * 0.7)), 3.0, 3.0));
        spaced(&p, pos2(sx + 6.0, g.top() + g.height() * 0.72), Align2::LEFT_CENTER, "85° · 99 %", SMALL, SEC.gamma_multiply(a));
        // Zona que decide el firmware.
        let fwx = fx(base.t1 as f32);
        p.rect_filled(Rect::from_min_max(g.min, pos2(fwx, g.bottom())), cr(0.0), HOVER.gamma_multiply(a));
        if fwx - g.left() > 70.0 {
            spaced(&p, pos2(g.left() + 8.0, g.top() + 10.0), Align2::LEFT_CENTER, "Firmware", SMALL, SEC.gamma_multiply(a));
        }

        // Curva de la otra pestaña, como referencia.
        let other_base = *bases.as_ref().map_or(&FALLBACK_BASE, |b| b.get(!self.curve_gpu));
        let oc = *self.draft.get(!self.curve_gpu);
        let opts = [(other_base.t1, other_base.d1), (oc.t2, oc.d2), (oc.t3, oc.d3), (100, 100)]
            .map(|(t, d)| pos2(fx(t as f32), fy(d as f32)));
        p.add(Shape::line(opts.to_vec(), hair(1.0, SEC.gamma_multiply(a * 0.45))));

        // Puntos arrastrables (P2, P3) con posición animada.
        let c = *self.draft.get(self.curve_gpu);
        let key = if self.curve_gpu { "g" } else { "c" };
        let mut shown = [pos2(fx(base.t1 as f32), fy(base.d1 as f32)), Pos2::ZERO, Pos2::ZERO, pos2(fx(100.0), fy(100.0))];
        for (k, (t, d)) in [(2usize, (c.t2, c.d2)), (3, (c.t3, c.d3))] {
            let dragging = self.dragging == Some(k as u8);
            let dur = if dragging { 0.06 } else { 0.22 };
            let sxp = tween(&ctx, Id::new(("pt", key, k, "x")), fx(t as f32), dur, false);
            let syp = tween(&ctx, Id::new(("pt", key, k, "y")), fy(d as f32), dur, false);
            shown[k - 1] = pos2(sxp, syp);
        }

        // Relleno muy tenue bajo la curva (franjas verticales) y la curva.
        let mut xx = shown[0].x;
        while xx < shown[3].x {
            let yy = curve_y(&shown, xx);
            p.line_segment([pos2(xx, yy), pos2(xx, g.bottom())], Stroke::new(2.0_f32, WHITE.gamma_multiply(0.03 * a)));
            xx += 3.0;
        }
        p.add(Shape::line(shown.to_vec(), hair(1.0, WHITE.gamma_multiply(a))));
        for k in [0, 3] {
            p.circle_filled(shown[k], 3.0, BLACK);
            p.circle_stroke(shown[k], 3.0, hair(1.0, SEC.gamma_multiply(a)));
        }

        // Temperatura en vivo: línea vertical que se mueve y punto sobre la curva.
        if let Some(r) = self.reading {
            let temp = if self.curve_gpu { r.gpu_temp } else { r.cpu_temp } as f32;
            let tv = temp;
            let tx = fx(tv.clamp(GRAPH_T0, 100.0));
            let col = temp_color(tv);
            vline(&p, tx, g.top(), g.bottom(), col.gamma_multiply(a * 0.85));
            p.text(pos2(tx + 6.0, g.bottom() - 10.0), Align2::LEFT_CENTER, format!("{tv:.0}°"), prop(SMALL + 1.0), col.gamma_multiply(a));
            if tv >= base.t1 as f32 {
                let yy = curve_y(&shown, tx);
                p.circle_filled(pos2(tx, yy), 3.0, col.gamma_multiply(a));
            }
        }

        // Interacción.
        let mut hovered_pt = None;
        for k in [2u8, 3u8] {
            let pt = shown[k as usize - 1];
            let id = Id::new(("drag_pt", key, k));
            let resp = ui.interact(Rect::from_center_size(pt, vec2(26.0, 26.0)), id, Sense::drag());
            if active && (resp.hovered() || resp.dragged()) {
                ctx.set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
                hovered_pt = Some(k);
            }
            if active && resp.drag_started() {
                self.dragging = Some(k);
            }
            if active && resp.dragged() {
                if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                    let (t, d) = inv(pos);
                    let cur = *self.draft.get(self.curve_gpu);
                    *self.draft.get_mut(self.curve_gpu) = fan::constrain(&base, cur, k, t, d);
                    self.fan_msg = None;
                    // Arrastrar un punto elige «Personalizado» (pendiente de aplicar).
                    if self.s.fan != Some(FanMode::Custom) {
                        self.s.fan = Some(FanMode::Custom);
                        self.changed();
                    }
                }
            }
            if resp.drag_stopped() {
                self.dragging = None;
            }
            let h = ctx.animate_bool_with_time(id.with("h"), active && (resp.hovered() || resp.dragged()), 0.14);
            let held = ctx.animate_bool_with_time(id.with("d"), resp.dragged(), 0.12);
            let rr = KNOB * (1.0 + 0.25 * h);
            p.circle_filled(pt, rr + 6.0, WHITE.gamma_multiply(0.06 * h * a));
            p.circle_filled(pt, rr, lerp_color(BLACK, WHITE, held).gamma_multiply(a.max(0.0)));
            p.circle_stroke(pt, rr, hair(1.0, WHITE.gamma_multiply(a)));
        }
        let show = hovered_pt.or(self.dragging);
        if let Some(k) = show {
            let (t, d) = if k == 2 { (c.t2, c.d2) } else { (c.t3, c.d3) };
            let pt = shown[k as usize - 1];
            let txt = format!("{t}° · {d} %");
            let lx = pt.x.clamp(g.left() + 40.0, g.right() - 40.0);
            p.text(pos2(lx, pt.y - 18.0), Align2::CENTER_BOTTOM, txt, prop(SMALL + 2.0), WHITE.gamma_multiply(a));
        }
    }

    // ------------------------------------------------------------ rendimiento

    fn power(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let (a, _) = self.reveal(0);
        let auto = self.s.power_auto;
        // En automático se marca el modo que está puesto ahora (cuando ya se ha aplicado).
        let shown_mode = if auto { self.power_now.as_ref().filter(|_| self.applied.power_auto).map(|n| n.0) } else { self.s.power };
        let status = shown_mode.map_or(if auto { "Automático" } else { "Sin tocar" }, |m| m.name());
        header(&p, x0, x1, inner.top() + 16.0, "Rendimiento", status, SEC, a * fade);

        // Interruptor del modo automático.
        {
            let (ra, rdy) = self.reveal(1);
            let a = ra * fade;
            let row = Rect::from_min_max(pos2(x0, inner.top() + 36.0 + rdy), pos2(x1, inner.top() + 72.0 + rdy));
            let resp = clickable(ui, row, Id::new("pwr_auto"), active);
            let h = ctx.animate_bool_with_time(Id::new("pwr_auto_h"), active && resp.hovered(), 0.16);
            let v = tween(&ctx, Id::new("pwr_auto_on"), if auto { 1.0 } else { 0.0 }, 0.32, true);
            let vc = v.clamp(0.0, 1.0);
            p.rect_filled(row, cr(18.0), HOVER.gamma_multiply(a * (0.5 + 0.5 * h)));
            p.rect_stroke(row, cr(18.0), hair(1.0, lerp_color(lerp_color(LINE, SEC, h), WHITE, vc).gamma_multiply(a)), StrokeKind::Inside);
            let y = row.center().y;
            let tr = p.text(pos2(row.left() + 18.0, y), Align2::LEFT_CENTER, "Automático", prop(MED), lerp_color(TEXT2, WHITE, h.max(vc)).gamma_multiply(a));
            let sw = Rect::from_min_size(pos2(row.right() - 18.0 - 34.0, y - 9.0), vec2(34.0, 18.0));
            let game = self.power_now.as_ref().filter(|_| auto && self.applied.power_auto).and_then(|n| n.1.as_deref());
            let desc = match game {
                Some(g) => format!("Jugando a {g}: rendimiento hasta que lo cierres"),
                None => "Rendimiento al jugar y, al salir, entretenimiento (ahorro con batería)".to_string(),
            };
            let desc = elide(&p, &desc, prop(SMALL + 1.0), sw.left() - 16.0 - tr.right() - 16.0);
            p.text(pos2(tr.right() + 16.0, y), Align2::LEFT_CENTER, desc, prop(SMALL + 1.0), SEC.gamma_multiply(a));
            p.rect_filled(sw, cr(9.0), WHITE.gamma_multiply(vc * a));
            p.rect_stroke(sw, cr(9.0), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, h), WHITE, vc).gamma_multiply(a)), StrokeKind::Inside);
            let kx = sw.left() + 9.0 + (sw.width() - 18.0) * v;
            p.circle_filled(pos2(kx, y), KNOB - 1.0, lerp_color(TEXT2, BLACK, vc).gamma_multiply(a));
            if active && resp.clicked() {
                self.s.power_auto = !auto;
                self.changed();
            }
        }

        let top = inner.top() + 96.0;
        let list_w = ((x1 - x0) * 0.42).clamp(220.0, 360.0);
        let lx1 = x0 + list_w;
        let rx0 = lx1 + 32.0;

        // Lista de modos.
        let (a, dy) = self.reveal(1);
        label(&p, x0, lx1, top + dy, "Modo de energía", None, a * fade);
        // Con poca altura las filas y la comparativa se compactan; con mucha, respiran más.
        let avail = inner.bottom() - top;
        let tight = avail < 362.0;
        let extra = (avail - 370.0).max(0.0);
        let small = avail < 335.0; // ventana al mínimo: que las tarjetas no pisen el pie
        let row_h = if small { 40.0 } else if tight { 44.0 } else { 52.0 + (extra * 0.2).min(26.0) };
        let pitch = if small { 31.0 } else if tight { 34.0 } else { 38.0 + (extra * 0.06).min(10.0) };
        let selected = shown_mode.and_then(|m| PowerMode::ALL.iter().position(|x| *x == m));
        let mut hovered = None;
        for (i, m) in PowerMode::ALL.iter().copied().enumerate() {
            let (ra, rdy) = self.reveal(2 + i);
            let a = ra * fade;
            let r = Rect::from_min_size(pos2(x0, top + 22.0 + i as f32 * (row_h + 8.0) + rdy), vec2(list_w, row_h));
            let id = Id::new(("pwr", i));
            let is_sel = selected == Some(i);
            // En automático, pulsar un modo (también el que está puesto) lo deja fijo a mano.
            let can = active && (auto || !is_sel);
            let resp = clickable(ui, r, id, can);
            if active && resp.hovered() {
                hovered = Some(i);
            }
            let h = ctx.animate_bool_with_time(id.with("h"), active && resp.hovered(), 0.16);
            let on = ctx.animate_bool_with_time(id.with("s"), is_sel, 0.28);
            p.rect_filled(r, cr(10.0), HOVER.gamma_multiply(h.max(on * 0.6) * a));
            let border = lerp_color(lerp_color(LINE, SEC, h * 0.6), WHITE, on);
            p.rect_stroke(r, cr(10.0), hair(1.0, border.gamma_multiply(a)), StrokeKind::Inside);

            // Medidor de potencia: cuatro barritas que suben con el modo.
            let lvl = power_info(m).0[0];
            let mx = r.left() + 16.0;
            for j in 0..4u8 {
                let bh = 6.0 + j as f32 * 4.0;
                let br = Rect::from_min_max(pos2(mx + j as f32 * 5.0, r.center().y + 9.0 - bh), pos2(mx + j as f32 * 5.0 + 3.0, r.center().y + 9.0));
                let lit = (j as f32 + 1.0) * 5.0 / 4.0 <= lvl as f32 + 0.01;
                let c = if lit { lerp_color(SEC, WHITE, on.max(h)) } else { LINE };
                p.rect_filled(br, cr(1.0), c.gamma_multiply(a));
            }

            let tx = r.left() + 44.0 + 2.0 * h * (1.0 - on);
            let name_c = lerp_color(lerp_color(TEXT2, WHITE, h * 0.6), WHITE, on);
            p.text(pos2(tx, r.top() + row_h * 0.35), Align2::LEFT_CENTER, m.name(), prop(MED), name_c.gamma_multiply(a));
            // La descripción no puede pasar del círculo de selección.
            let dmax = r.right() - 32.0 - tx;
            let dsize = [SMALL + 1.0, SMALL + 0.5, SMALL]
                .into_iter()
                .find(|sz| p.layout_no_wrap(m.description().to_string(), prop(*sz), WHITE).size().x <= dmax)
                .unwrap_or(SMALL);
            let desc = elide(&p, m.description(), prop(dsize), dmax);
            p.text(pos2(tx, r.top() + row_h * 0.69), Align2::LEFT_CENTER, desc, prop(dsize), SEC.gamma_multiply(a));
            let dc = pos2(r.right() - 16.0, r.center().y);
            p.circle_stroke(dc, 4.0, hair(1.0, lerp_color(LINE, WHITE, on.max(h * 0.5)).gamma_multiply(a)));
            let k = ease_out_back(on);
            if k > 0.01 {
                p.circle_filled(dc, 2.2 * k, WHITE.gamma_multiply(a));
            }
            if can && resp.clicked() {
                self.s.power = Some(m);
                self.s.power_auto = false;
                self.changed();
            }
        }

        // Qué cambia: comparativa del modo elegido (o del que tiene el ratón encima).
        let previewing = hovered.is_some() && hovered != selected;
        let shown = hovered.or(selected);
        let (a, dy) = self.reveal(2);
        let a = a * fade;
        let title = shown.map_or("Qué cambia".to_string(), |i| format!("Qué cambia · {}", PowerMode::ALL[i].name().to_lowercase()));
        label(&p, rx0, x1, top + dy, &title, Some(if previewing { "Vista previa" } else { "Comparado con los otros modos" }), a);
        let lv = shown.map(|i| power_info(PowerMode::ALL[i]).0);
        let applied = selected.map(|i| power_info(PowerMode::ALL[i]).0);
        const ROWS: [&str; 5] = ["Potencia del procesador", "Potencia de la gráfica", "Ruido de los ventiladores", "Temperatura", "Duración de la batería"];
        const WORDS: [&str; 5] = ["Muy baja", "Baja", "Media", "Alta", "Máxima"];
        let seg_gap = 4.0;
        let seg_w = (x1 - rx0 - seg_gap * 4.0) / 5.0;
        for (k, name) in ROWS.iter().enumerate() {
            let (ra, rdy) = self.reveal(3 + k);
            let a = ra * fade;
            let y = top + 30.0 + k as f32 * pitch + rdy;
            p.text(pos2(rx0, y), Align2::LEFT_CENTER, *name, prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
            if let Some(l) = lv {
                let word = WORDS[(l[k].clamp(1, 5) - 1) as usize];
                p.text(pos2(x1, y), Align2::RIGHT_CENTER, word, prop(SMALL + 1.0), SEC.gamma_multiply(a));
            }
            let target = lv.map_or(0.0, |l| l[k] as f32);
            let v = tween(&ctx, Id::new(("pwr_lv", k)), target, 0.45, false);
            let by = y + 15.0;
            for j in 0..5 {
                let sr = Rect::from_min_size(pos2(rx0 + j as f32 * (seg_w + seg_gap), by - 2.5), vec2(seg_w, 5.0));
                p.rect_filled(sr, cr(2.5), LINE.gamma_multiply(a));
                let fill = (v - j as f32).clamp(0.0, 1.0);
                if fill > 0.001 {
                    let fr = Rect::from_min_size(sr.min, vec2(seg_w * fill, 5.0));
                    p.rect_filled(fr, cr(2.5), WHITE.gamma_multiply(a));
                }
            }
            // Mientras se previsualiza otro modo, una marca indica dónde está el aplicado.
            if let (true, Some(ap)) = (previewing, applied) {
                let x = rx0 + ap[k] as f32 * (seg_w + seg_gap) - seg_gap / 2.0;
                vline(&p, x, by - 7.0, by + 7.0, SEC.gamma_multiply(a));
            }
        }
        let (ra, rdy) = self.reveal(8);
        let a = ra * fade;
        let uy = top + 30.0 + 5.0 * pitch + rdy;
        let use_txt = shown.map_or("Elige un modo para ver qué cambia en el portátil.", |i| power_info(PowerMode::ALL[i]).1);
        p.text(pos2(rx0, uy), Align2::LEFT_CENTER, "Cuándo usarlo", prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
        let galley = p.layout(use_txt.to_string(), prop(SMALL + 1.0), SEC.gamma_multiply(a), x1 - rx0);
        p.galley(pos2(rx0, uy + 11.0), galley, SEC.gamma_multiply(a));

        // En directo: para ver el efecto real al cambiar de modo.
        let (ra, rdy) = self.reveal(9);
        let a = ra * fade;
        let ly = (top + 22.0 + 4.0 * (row_h + 8.0) + 22.0).max(uy + 52.0) + rdy;
        label(&p, x0, x1, ly, "En directo", Some("Cambia de modo y mira cómo responde"), a);
        let r = self.reading;
        let sys = &self.sys;
        let ct = r.map(|r| r.cpu_temp as f32);
        let gt = r.map(|r| r.gpu_temp as f32);
        let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.0}"));
        let deg = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.0} °C"));
        let rpm = r.map(|r| (r.cpu_rpm + r.gpu_rpm) / 2);
        let duty = r.map(|r| (r.cpu_duty as f32 + r.gpu_duty as f32) / 2.0 / 255.0 * 100.0);
        let bat_state = match (sys.ac_online, sys.charging) {
            (_, true) => "Cargando",
            (Some(true), false) => "Enchufado",
            (Some(false), _) => "Con batería",
            _ => "—",
        };
        let cards: [(&str, String, &str, String, Color32, Vec<(Option<&VecDeque<f32>>, f32, Option<f32>, Color32)>); 4] = [
            ("Procesador", pct(sys.cpu), "%", deg(ct), ct.map_or(SEC, temp_color), vec![
                (self.hist_temp.first(), 20.0, Some(100.0), ct.map_or(SEC, temp_color).gamma_multiply(0.6)),
                (sys.series(Series::Cpu), 0.0, Some(100.0), WHITE),
            ]),
            ("Gráfica", pct(sys.dgpu), "%", deg(gt), gt.map_or(SEC, temp_color), vec![
                (self.hist_temp.get(1), 20.0, Some(100.0), gt.map_or(SEC, temp_color).gamma_multiply(0.6)),
                (sys.series(Series::Dgpu), 0.0, Some(100.0), WHITE),
            ]),
            ("Ventiladores", rpm.map_or("—".into(), thousands), "rpm", pct(duty) + " %", TEXT2, vec![]),
            ("Batería", sys.bat_watts.filter(|w| w.abs() > 0.05).map_or("—".into(), |w| format!("{:.1}", w.abs()).replace('.', ",")), if sys.bat_watts.is_some_and(|w| w.abs() > 0.05) { "W" } else { "" }, bat_state.to_string(), TEXT2, vec![]),
        ];
        let gap = 12.0;
        let cy0 = ly + 18.0;
        let card_h = (inner.bottom() - cy0).clamp(60.0, 150.0);
        let card_w = (x1 - x0 - gap * 3.0) / 4.0;
        for (i, (name, big, unit, corner, corner_c, lines)) in cards.iter().enumerate() {
            let rc = Rect::from_min_size(pos2(x0 + i as f32 * (card_w + gap), cy0), vec2(card_w, card_h));
            p.rect_stroke(rc, cr(10.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
            let pad = 12.0;
            // Nombre y valor comparten línea: si no caben, el valor baja un punto, el nombre pierde el
            // espaciado y, como último recurso, se recorta.
            let hp = if card_w < 130.0 { 10.0 } else { pad };
            let mut cf = SMALL + 1.0;
            let width_of = |t: &str, size: f32| p.layout_no_wrap(t.to_string(), prop(size), WHITE).size().x;
            let name_w = name.chars().count() as f32 * TRACK + width_of(name, SMALL);
            if name_w > card_w - hp * 2.0 - width_of(corner, cf) - 8.0 {
                cf = SMALL;
            }
            let room = card_w - hp * 2.0 - width_of(corner, cf) - 8.0;
            if name_w <= room {
                spaced(&p, pos2(rc.left() + hp, rc.top() + 15.0), Align2::LEFT_CENTER, name, SMALL, SEC.gamma_multiply(a));
            } else {
                let nm = elide(&p, name, prop(SMALL), room);
                p.text(pos2(rc.left() + hp, rc.top() + 15.0), Align2::LEFT_CENTER, nm, prop(SMALL), SEC.gamma_multiply(a));
            }
            p.text(pos2(rc.right() - hp, rc.top() + 15.0), Align2::RIGHT_CENTER, corner, prop(cf), corner_c.gamma_multiply(a));
            let big_size = (card_h * 0.32).clamp(20.0, 32.0);
            let tr = p.text(pos2(rc.left() + pad - 1.0, rc.bottom() - pad - big_size * 0.5), Align2::LEFT_CENTER, big, thin(big_size), WHITE.gamma_multiply(a));
            p.text(pos2(tr.right() + 4.0, tr.center().y + 3.0), Align2::LEFT_CENTER, *unit, prop(SMALL + 1.0), SEC.gamma_multiply(a));
            if !lines.is_empty() && card_h >= 76.0 {
                let sl = Rect::from_min_max(pos2(rc.left() + card_w * 0.5, rc.top() + 30.0), pos2(rc.right() - pad, rc.bottom() - pad - 2.0));
                for (data, min, max, col) in lines {
                    sparkline(&p, sl, *data, *min, *max, *col, a);
                }
            }
        }
    }

    // ---------------------------------------------------------------- pantalla

    /// Relee la pantalla sin tocar lo que el usuario está editando (y el brillo en un hilo,
    /// que tarda ~1 s).
    fn load_display(&mut self) {
        self.reload_display_keep_brightness();
        let slot = self.bright_now.clone();
        std::thread::spawn(move || {
            let v = display::brightness();
            if let Ok(mut g) = slot.lock() {
                *g = Some(v);
            }
        });
    }

    fn display_pending(&self) -> bool {
        let Some(info) = &self.disp else { return false };
        let bright_now = self.bright_now.lock().ok().and_then(|g| *g).flatten();
        self.disp_draft.mode != info.current
            || (self.disp_draft.bright.is_some() && self.disp_draft.bright != bright_now)
            || self.disp_draft.dark != self.theme.dark
            || self.disp_draft.transparency != self.theme.transparency
    }

    /// Aplica modo, brillo y tema por separado: si uno falla, los demás se aplican igualmente
    /// y se devuelven todos los errores juntos.
    fn apply_display(&mut self) -> Result<(), String> {
        if self.disp.is_none() {
            return Ok(());
        }
        // Partir de lo que hay ahora mismo, no de lo leído al abrir la página.
        self.reload_display_keep_brightness();
        let Some(info) = self.disp.clone() else { return Ok(()) };
        let mut errors: Vec<String> = Vec::new();
        if let (Some(m), Some(cur)) = (self.disp_draft.mode, info.current) {
            if m != cur {
                // Con otra prueba sin confirmar, «deshacer» sigue llevando al modo bueno de antes.
                let prev = self.disp_confirm.map_or(cur, |(_, p)| p);
                match display::set_mode(&info, m, false) {
                    // Cualquier cambio de modo (también solo los hercios) se confirma o se deshace.
                    Ok(()) => self.disp_confirm = (m != prev).then(|| (Instant::now(), prev)),
                    Err(e) => errors.push(e),
                }
            }
        }
        if let Some(b) = self.disp_draft.bright {
            let now = self.bright_now.lock().ok().and_then(|g| *g).flatten();
            if Some(b) != now {
                if let Ok(mut g) = self.bright_now.lock() {
                    *g = Some(Some(b));
                }
                let (slot, err) = (self.bright_now.clone(), self.bright_err.clone());
                std::thread::spawn(move || {
                    if let Err(e) = display::try_set_brightness(b) {
                        // Que se vea el brillo que hay de verdad, y el motivo.
                        let real = display::brightness();
                        if let Ok(mut g) = slot.lock() {
                            *g = Some(real);
                        }
                        if let Ok(mut g) = err.lock() {
                            *g = Some(e);
                        }
                    }
                });
            }
            self.disp_draft.bright = None;
        }
        let d = self.disp_draft;
        let dark = (d.dark != self.theme.dark).then_some(d.dark);
        let transparency = (d.transparency != self.theme.transparency).then_some(d.transparency);
        if dark.is_some() || transparency.is_some() {
            if let Err(e) = display::set_theme(dark, transparency) {
                errors.push(e);
            }
        }
        // Volver a leer lo que ha quedado, también en el borrador.
        self.reload_display_keep_brightness();
        self.disp_draft.mode = self.disp.as_ref().and_then(|i| i.current);
        self.disp_draft.dark = self.theme.dark;
        self.disp_draft.transparency = self.theme.transparency;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(" · "))
        }
    }

    /// Relee modo y tema. Lo que no se ha editado toma el valor nuevo; lo editado se conserva.
    fn reload_display_keep_brightness(&mut self) {
        let info = display::read();
        let theme = display::theme();
        let first = self.disp.is_none();
        if first || self.disp.as_ref().is_some_and(|old| self.disp_draft.mode == old.current) {
            self.disp_draft.mode = info.current;
        }
        if first || self.disp_draft.dark == self.theme.dark {
            self.disp_draft.dark = theme.dark;
        }
        if first || self.disp_draft.transparency == self.theme.transparency {
            self.disp_draft.transparency = theme.transparency;
        }
        self.disp = Some(info);
        self.theme = theme;
    }

    /// Píldoras seleccionables en rejilla de `cols` columnas. Devuelve el índice pulsado.
    #[allow(clippy::too_many_arguments)]
    fn chips(ui: &mut egui::Ui, key: &str, x0: f32, y0: f32, width: f32, cols: usize, names: &[String], selected: Option<usize>, a: f32, active: bool) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let gap = 8.0;
        let h = 30.0;
        let cw = (width - gap * (cols as f32 - 1.0)) / cols as f32;
        // Si algún texto no cabe en su cápsula (ventana estrecha), todo el grupo baja de tamaño a la vez.
        let room = cw - 14.0;
        let widest = |size: f32| {
            ctx.fonts(|f| names.iter().map(|n| f.layout_no_wrap(n.clone(), prop(size), WHITE).size().x).fold(0.0, f32::max))
        };
        let mut size = SMALL + 2.0;
        while size > SMALL - 2.5 && widest(size) > room {
            size -= 0.5;
        }
        let mut clicked = None;
        for (i, n) in names.iter().enumerate() {
            let (c, r) = (i % cols, i / cols);
            let rect = Rect::from_min_size(pos2(x0 + c as f32 * (cw + gap), y0 + r as f32 * (h + gap)), vec2(cw, h));
            let id = Id::new((key, "chip", i));
            let is_sel = selected == Some(i);
            let resp = clickable(ui, rect, id, active && !is_sel);
            let hv = ctx.animate_bool_with_time(id.with("h"), active && resp.hovered(), 0.14);
            let on = ctx.animate_bool_with_time(id.with("s"), is_sel, 0.22);
            p.rect_filled(rect, cr(15.0), lerp_color(HOVER.gamma_multiply(hv), WHITE, on).gamma_multiply(a));
            p.rect_stroke(rect, cr(15.0), hair(1.0, lerp_color(lerp_color(LINE, SEC, hv), WHITE, on).gamma_multiply(a)), StrokeKind::Inside);
            p.text(rect.center(), Align2::CENTER_CENTER, n, prop(size), lerp_color(lerp_color(TEXT2, WHITE, hv), BLACK, on).gamma_multiply(a));
            if active && resp.clicked() && !is_sel {
                clicked = Some(i);
            }
        }
        clicked
    }

    fn display_page(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        if self.disp.is_none() || (active && self.disp_stale && self.disp_confirm.is_none()) {
            self.disp_stale = false;
            self.load_display();
        }
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let info = self.disp.clone().unwrap_or_default();
        let (a, _) = self.reveal(0);
        let status = info.current.map_or("—".to_string(), |m| format!("{}×{} · {} Hz", m.w, m.h, m.hz));
        header(&p, x0, x1, inner.top() + 16.0, "Pantalla", &status, SEC, a * fade);

        // Tarjeta de datos: 6 datos en una fila (o 3×2 si no caben).
        let bright_now = self.bright_now.lock().ok().and_then(|g| *g);
        let facts: [(&str, String); 6] = [
            ("Panel", match info.inches {
                Some(i) => format!("{} · {:.1}\"", info.panel, i).replace('.', ","),
                None => info.panel.clone(),
            }),
            ("Resolución", info.current.map_or("—".into(), |m| format!("{}×{}", m.w, m.h))),
            ("Frecuencia", info.current.map_or("—".into(), |m| format!("{} Hz", m.hz))),
            ("Color", if info.bits >= 32 { "8 bits".to_string() } else { format!("{} bits", info.bits) }),
            ("Escala", format!("{} %", info.scale)),
            ("Imagen por", if info.adapter.is_empty() { "—".into() } else { info.adapter.clone() }),
        ];
        let (ra, rdy) = self.reveal(1);
        let a = ra * fade;
        // Con poca altura las tarjetas se compactan; con mucha, se estiran.
        let tight = inner.height() < 410.0;
        let stretch = (inner.height() - 430.0).max(0.0);
        let card = Rect::from_min_max(pos2(x0, inner.top() + 44.0 + rdy), pos2(x1, inner.top() + if tight { 116.0 } else { 120.0 } + rdy));
        p.rect_stroke(card, cr(12.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
        // Cada dato mide lo que pide su etiqueta o su valor; el panel y la gráfica (textos largos)
        // se reparten lo que sobra y se recortan si hace falta.
        let pad = 18.0;
        let inner_w = card.width() - pad * 2.0;
        let sep = 20.0;
        let lab_w = |k: &str| {
            p.layout_no_wrap(k.to_string(), prop(SMALL), WHITE).size().x + TRACK * k.chars().count() as f32
        };
        let val_w = |v: &str, size: f32| p.layout_no_wrap(v.to_string(), prop(size), WHITE).size().x;
        let flexible = [0usize, 5];
        let fixed = |size: f32| -> f32 {
            facts.iter().enumerate().filter(|(i, _)| !flexible.contains(i)).map(|(_, (k, v))| lab_w(k).max(val_w(v, size))).sum::<f32>()
        };
        let mut vsize = MED;
        if inner_w - fixed(vsize) - sep * 5.0 < 200.0 {
            vsize = MED - 2.0;
        }
        let flex_total = (inner_w - fixed(vsize) - sep * 5.0).max(120.0);
        let mut fx = card.left() + pad;
        for (i, (k, v)) in facts.iter().enumerate() {
            let w = if i == 0 {
                flex_total * 0.6
            } else if i == 5 {
                flex_total * 0.4
            } else {
                lab_w(k).max(val_w(v, vsize))
            };
            if i > 0 {
                vline(&p, fx - sep / 2.0, card.top() + 18.0, card.bottom() - 18.0, LINE.gamma_multiply(a));
            }
            spaced(&p, pos2(fx, card.top() + 25.0), Align2::LEFT_CENTER, k, SMALL, SEC.gamma_multiply(a));
            p.text(pos2(fx, card.top() + 50.0), Align2::LEFT_CENTER, elide(&p, v, prop(vsize), w), prop(vsize), TEXT2.gamma_multiply(a));
            fx += w + sep;
        }

        // Aclaración: sin MUX la pantalla va por la integrada aunque los juegos usen la NVIDIA.
        let dgpu = self.sys.dgpu_name.clone().unwrap_or_else(|| "NVIDIA".to_string());
        if info.adapter.to_lowercase().contains("intel") {
            p.text(
                pos2(card.left() + 2.0, card.bottom() + 16.0),
                Align2::LEFT_CENTER,
                elide(&p, &format!("Los juegos usan la {dgpu}; la imagen pasa por la Intel porque este portátil no tiene MUX."), prop(SMALL + 1.0), card.width()),
                prop(SMALL + 1.0),
                SEC.gamma_multiply(a),
            );
        }

        // Dos tarjetas: modo de pantalla | imagen y Windows.
        let (ra, rdy) = self.reveal(2);
        let a = ra * fade;
        let top = card.bottom() + if tight { 32.0 } else { 34.0 } + rdy;
        let bottom = (top + if tight { 246.0 } else { 250.0 + stretch.min(130.0) }).min(inner.bottom());
        let half = (x1 - x0 - 16.0) / 2.0;
        let lc = Rect::from_min_max(pos2(x0, top), pos2(x0 + half, bottom));
        let rc = Rect::from_min_max(pos2(x1 - half, top), pos2(x1, bottom));
        for c in [lc, rc] {
            p.rect_stroke(c, cr(12.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
        }

        // --- Modo de pantalla.
        let (lx, lw) = (lc.left() + pad, lc.width() - pad * 2.0);
        p.text(pos2(lx, lc.top() + 24.0), Align2::LEFT_CENTER, "Modo de pantalla", prop(MED + 1.0), WHITE.gamma_multiply(a));
        let draft = self.disp_draft.mode.or(info.current);
        if let Some(m) = draft {
            let rates = info.rates(m.w, m.h);
            let y = lc.top() + 56.0;
            spaced(&p, pos2(lx, y), Align2::LEFT_CENTER, "Frecuencia de actualización", SMALL, SEC.gamma_multiply(a));
            let names: Vec<String> = rates.iter().map(|r| format!("{r} Hz")).collect();
            let sel = rates.iter().position(|r| *r == m.hz);
            let cols = names.len().clamp(1, 4);
            if let Some(i) = Self::chips(ui, "hz", lx, y + 14.0, lw, cols, &names, sel, a, active) {
                self.disp_draft.mode = Some(display::Mode { hz: rates[i], ..m });
                self.changed();
            }
            let rows_hz = names.len().div_ceil(cols) as f32;
            let y = y + 14.0 + rows_hz * 38.0 + 18.0;
            spaced(&p, pos2(lx, y), Align2::LEFT_CENTER, "Resolución", SMALL, SEC.gamma_multiply(a));
            // Si la aclaración no cabe junto a la etiqueta, va abajo del todo, en su propia línea.
            let hint = "Se deshace sola si no confirmas";
            let hint_w = p.layout_no_wrap(hint.to_string(), prop(SMALL), WHITE).size().x;
            let lab_r = p.layout_no_wrap("Resolución".to_string(), prop(SMALL), WHITE).size().x + TRACK * 10.0;
            if lw - hint_w >= lab_r + 16.0 {
                p.text(pos2(lx + lw, y), Align2::RIGHT_CENTER, hint, prop(SMALL), SEC.gamma_multiply(a * 0.8));
            } else {
                p.text(pos2(lx, lc.bottom() - 17.0), Align2::LEFT_CENTER, elide(&p, hint, prop(SMALL), lw), prop(SMALL), SEC.gamma_multiply(a * 0.8));
            }
            let res = info.resolutions(6);
            let names: Vec<String> = res.iter().map(|(w, h)| format!("{w}×{h}")).collect();
            let sel = res.iter().position(|r| *r == (m.w, m.h));
            if let Some(i) = Self::chips(ui, "res", lx, y + 14.0, lw, 3, &names, sel, a, active) {
                let (w, h) = res[i];
                let hz = info.rates(w, h).into_iter().filter(|r| *r <= m.hz.max(60)).max().or_else(|| info.rates(w, h).into_iter().max()).unwrap_or(60);
                self.disp_draft.mode = Some(display::Mode { w, h, hz });
                self.changed();
            }
        }

        // --- Imagen y Windows.
        let (rx, rw) = (rc.left() + pad, rc.width() - pad * 2.0);
        p.text(pos2(rx, rc.top() + 24.0), Align2::LEFT_CENTER, "Imagen y Windows", prop(MED + 1.0), WHITE.gamma_multiply(a));
        if let Some([r, g, b]) = self.theme.accent {
            let c = pos2(rx + rw - 6.0, rc.top() + 24.0);
            p.circle_filled(c, 6.0, Color32::from_rgb(r, g, b).gamma_multiply(a));
            p.text(pos2(c.x - 13.0, c.y), Align2::RIGHT_CENTER, "Énfasis", prop(SMALL + 1.0), SEC.gamma_multiply(a));
        }
        // Brillo.
        let y = rc.top() + 56.0;
        let bv = self.disp_draft.bright.or(bright_now.flatten());
        spaced(&p, pos2(rx, y), Align2::LEFT_CENTER, "Brillo", SMALL, SEC.gamma_multiply(a));
        let bt = bv.map_or(if bright_now.is_none() { "Leyendo…".to_string() } else { "No disponible".to_string() }, |v| format!("{v} %"));
        p.text(pos2(rx + rw, y), Align2::RIGHT_CENTER, bt, prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
        if let Some(v) = bv {
            let sy = y + 26.0;
            let tr = Rect::from_min_max(pos2(rx, sy - 12.0), pos2(rx + rw, sy + 12.0));
            let resp = ui.interact(tr, Id::new("disp_bri"), Sense::click_and_drag());
            if active && (resp.dragged() || resp.clicked()) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let nv = (((pos.x - rx) / rw).clamp(0.0, 1.0) * 100.0).round() as u8;
                    if Some(nv) != self.disp_draft.bright {
                        self.disp_draft.bright = Some(nv);
                        self.changed();
                    }
                }
            }
            if active && resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            let k = tween(&ctx, Id::new("disp_bri_v"), v as f32, 0.25, false);
            let kx = rx + rw * k / 100.0;
            let track = Rect::from_min_max(pos2(rx, sy - 2.0), pos2(rx + rw, sy + 2.0));
            p.rect_filled(track, cr(2.0), LINE.gamma_multiply(a));
            p.rect_filled(Rect::from_min_max(track.min, pos2(kx, track.bottom())), cr(2.0), WHITE.gamma_multiply(a));
            let grow = ctx.animate_bool_with_time(Id::new("disp_bri_g"), active && (resp.hovered() || resp.dragged()), 0.15);
            p.circle_filled(pos2(kx, sy), KNOB + grow * 1.5, WHITE.gamma_multiply(a));
        }
        // Luz nocturna de Windows.
        let y = y + 56.0;
        spaced(&p, pos2(rx, y), Align2::LEFT_CENTER, "Luz nocturna", SMALL, SEC.gamma_multiply(a));
        p.text(pos2(rx + rw, y), Align2::RIGHT_CENTER, "La de Windows", prop(SMALL), SEC.gamma_multiply(a * 0.8));
        let names: Vec<String> = ["Apagado", "Suave", "Medio", "Fuerte"].iter().map(|s| s.to_string()).collect();
        if let Some(i) = Self::chips(ui, "warm", rx, y + 14.0, rw, 4, &names, Some(self.s.warmth.min(3) as usize), a, active) {
            self.s.warmth = i as u8;
            self.changed();
        }
        // Tema y transparencia, lado a lado.
        let y = y + 14.0 + 38.0 + 18.0;
        let hw = (rw - 16.0) / 2.0;
        spaced(&p, pos2(rx, y), Align2::LEFT_CENTER, "Tema", SMALL, SEC.gamma_multiply(a));
        let names = vec!["Oscuro".to_string(), "Claro".to_string()];
        if let Some(i) = Self::chips(ui, "theme", rx, y + 14.0, hw, 2, &names, Some(if self.disp_draft.dark { 0 } else { 1 }), a, active) {
            self.disp_draft.dark = i == 0;
            self.changed();
        }
        let tx = rx + hw + 16.0;
        spaced(&p, pos2(tx, y), Align2::LEFT_CENTER, "Transparencia", SMALL, SEC.gamma_multiply(a));
        let names = vec!["Sí".to_string(), "No".to_string()];
        if let Some(i) = Self::chips(ui, "transp", tx, y + 14.0, hw, 2, &names, Some(if self.disp_draft.transparency { 0 } else { 1 }), a, active) {
            self.disp_draft.transparency = i == 0;
            self.changed();
        }
    }

    // ---------------------------------------------------------------- batería

    fn battery(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let (a, _) = self.reveal(0);
        let status = self.s.battery.map_or("Sin tocar", |m| m.name());
        header(&p, x0, x1, inner.top() + 16.0, "Batería", status, SEC, a * fade);

        let (a, dy) = self.reveal(1);
        label(&p, x0, x1, inner.top() + 56.0 + dy, "Carga", None, a * fade);
        let items: Vec<(&str, String)> = vec![
            (BatteryMode::Full.name(), "Hasta el 100 %".to_string()),
            (BatteryMode::Recommended.name(), "Entre 70 y 80 %".to_string()),
            (BatteryMode::Custom.name(), format!("Entre {} y {} %", self.s.charge_start, self.s.charge_stop)),
        ];
        let selected = self.s.battery.and_then(|m| BatteryMode::ALL.iter().position(|x| *x == m));
        let tile_h = 80.0;
        let area = Rect::from_min_max(pos2(x0, inner.top() + 80.0), pos2(x1, inner.bottom()));
        if let Some(i) = self.tiles(ui, "bat", area, 3, tile_h, &items, selected, fade, active, 2) {
            self.s.battery = Some(BatteryMode::ALL[i]);
            self.changed();
        }

        // Barra 0..100 %: tramo de carga (de dónde vuelve a cargar a dónde para).
        let (a3, dy3) = self.reveal(5);
        let a3 = a3 * fade;
        let by = inner.top() + 80.0 + tile_h + 48.0 + dy3;
        label(&p, x0, x1, by - 20.0, "Ventana de carga", None, a3);
        let (lo, hi) = match self.s.flexicharger() {
            Some((false, _, _)) => (0.0, 100.0),
            Some((true, s, e)) => (s as f32, e as f32),
            None => (0.0, 0.0),
        };
        let has = ctx.animate_bool_with_time(Id::new("bat_has"), self.s.battery.is_some(), 0.3);
        let lo_v = tween(&ctx, Id::new("bat_lo"), lo, 0.4, true);
        let hi_v = tween(&ctx, Id::new("bat_hi"), hi, 0.4, true);
        let fx = |v: f32| x0 + (x1 - x0) * v.clamp(0.0, 100.0) / 100.0;
        let bar = Rect::from_min_max(pos2(x0, by), pos2(x1, by + 8.0));
        p.rect_stroke(bar, cr(4.0), hair(1.0, LINE.gamma_multiply(a3)), StrokeKind::Inside);
        let seg = Rect::from_min_max(pos2(fx(lo_v), by), pos2(fx(hi_v).max(fx(lo_v)), by + 8.0));
        p.rect_filled(seg, cr(4.0), WHITE.gamma_multiply(a3 * has * 0.9));
        for v in [0.0, 25.0, 50.0, 75.0, 100.0] {
            let tick_c = if self.s.battery.is_some() && v > lo_v && v < hi_v { BLACK } else { LINE };
            vline(&p, fx(v), by + 1.0, by + 7.0, tick_c.gamma_multiply(a3 * 0.8));
        }
        if self.s.battery.is_some() {
            p.text(pos2(fx(lo_v), by + 20.0), Align2::CENTER_CENTER, format!("{lo_v:.0} %"), prop(SMALL + 1.0), TEXT2.gamma_multiply(a3 * has));
            p.text(pos2(fx(hi_v), by + 20.0), Align2::CENTER_CENTER, format!("{hi_v:.0} %"), prop(SMALL + 1.0), WHITE.gamma_multiply(a3 * has));
        }
        // Batería actual sobre la barra.
        if let Some(pct) = self.sys.bat_pct {
            let k = tween(&ctx, Id::new("bat_now"), pct as f32, 0.6, false);
            let x = fx(k);
            vline(&p, x, by - 6.0, by + 14.0, WHITE.gamma_multiply(a3));
            p.circle_filled(pos2(x, by - 7.0), 2.5, WHITE.gamma_multiply(a3));
        }

        // Estado real: lo que tiene guardado el portátil y lo que hace la batería ahora.
        let fw = self.flexi_fw;
        let want = self.applied.flexicharger();
        let waiting = fw.is_some() && want.is_some() && want != fw;
        if !waiting {
            self.bat_wait = None;
        } else if self.bat_wait.is_none() {
            self.bat_wait = Some(Instant::now());
        }
        let timed_out = waiting && self.bat_wait.is_some_and(|t| t.elapsed() >= Duration::from_secs(10));
        let fw_txt = match fw {
            None => "Leyendo el límite del portátil…".to_string(),
            Some(_) if timed_out => "No se pudo aplicar el límite".to_string(),
            Some(_) if waiting => "Aplicando en el portátil…".to_string(),
            Some((false, _, _)) => "Portátil: sin límite, carga hasta el 100 %".to_string(),
            Some((true, s, e)) => format!("Portátil: deja de cargar al {e} % y vuelve a cargar por debajo del {s} %"),
        };
        let ok = fw.is_some() && (want.is_none() || want == fw);
        let pct = self.sys.bat_pct;
        let ac = self.sys.ac_online == Some(true);
        let (now_txt, why_txt) = match pct {
            None => (String::new(), String::new()),
            Some(v) => {
                let state = if self.sys.charging { "cargando" } else if ac { "enchufado, sin cargar" } else { "con batería" };
                let why = match (fw, ac, self.sys.charging) {
                    (Some((true, _, e)), true, false) if v > e => "Está por encima del límite: no carga, y solo baja cuando usas el portátil sin cargador.".to_string(),
                    (Some((true, s, e)), true, false) if v >= s && v <= e => format!("Dentro del margen: no carga hasta bajar del {s} %."),
                    (Some((true, _, e)), _, true) => format!("Cargará hasta el {e} %."),
                    _ => String::new(),
                };
                (format!("Ahora: {v} %, {state}"), why)
            }
        };
        let dot = pos2(x0 + 3.0, by + 42.0);
        p.circle_filled(dot, 3.0, (if ok { WHITE } else { SEC }).gamma_multiply(a3));
        p.text(pos2(x0 + 14.0, by + 42.0), Align2::LEFT_CENTER, fw_txt, prop(SMALL + 2.0), (if timed_out { ERROR } else { TEXT2 }).gamma_multiply(a3));
        p.text(pos2(x0 + 14.0, by + 62.0), Align2::LEFT_CENTER, now_txt, prop(SMALL + 1.0), SEC.gamma_multiply(a3));
        p.text(pos2(x0 + 14.0, by + 80.0), Align2::LEFT_CENTER, why_txt, prop(SMALL + 1.0), SEC.gamma_multiply(a3));

        // Umbrales del modo personalizado.
        let custom = ctx.animate_bool_with_time(Id::new("bat_custom"), self.s.battery == Some(BatteryMode::Custom), 0.3);
        if custom > 0.001 {
            let (a4, _) = self.reveal(6);
            let a4 = a4 * fade * ease_out(custom);
            let y = by + 124.0 + (1.0 - ease_out(custom)) * 10.0;
            hline(&p, x0, x1, y - 16.0, LINE.gamma_multiply(a4));
            let half = (x1 - x0 - 32.0) / 2.0;
            let on = active && custom > 0.99;
            let cell_a = (half / CHARGE_START.len() as f32).min(56.0);
            label(&p, x0, x0 + half, y, "Vuelve a cargar por debajo de", None, a4);
            let names: Vec<String> = CHARGE_START.iter().map(|v| format!("{v}")).collect();
            let sel = CHARGE_START.iter().position(|v| *v == self.s.charge_start);
            if let Some(i) = Self::option_row(ui, "chs", x0, y + 28.0, cell_a, &names, sel, a4, on) {
                let v = CHARGE_START[i];
                self.s.charge_start = v;
                if self.s.charge_stop <= v {
                    // Igual que Control Center: sube el final al primer valor válido.
                    if let Some(s) = CHARGE_STOP.iter().find(|s| **s > v) {
                        self.s.charge_stop = *s;
                    }
                }
                self.changed();
            }
            let xb = x0 + half + 32.0;
            let cell_b = (half / CHARGE_STOP.len() as f32).min(56.0);
            label(&p, xb, x1, y, "Deja de cargar en", None, a4);
            let names: Vec<String> = CHARGE_STOP.iter().map(|v| format!("{v}")).collect();
            let sel = CHARGE_STOP.iter().position(|v| *v == self.s.charge_stop);
            if let Some(i) = Self::option_row(ui, "che", xb, y + 28.0, cell_b, &names, sel, a4, on) {
                let v = CHARGE_STOP[i];
                self.s.charge_stop = v;
                if self.s.charge_start >= v {
                    if let Some(s) = CHARGE_START.iter().rev().find(|s| **s < v) {
                        self.s.charge_start = *s;
                    }
                }
                self.changed();
            }
        }
    }
}

/// y de la curva (puntos en pantalla) en la x dada.
fn curve_y(pts: &[Pos2; 4], x: f32) -> f32 {
    for w in pts.windows(2) {
        if x <= w[1].x {
            let k = if w[1].x > w[0].x { ((x - w[0].x) / (w[1].x - w[0].x)).clamp(0.0, 1.0) } else { 1.0 };
            return w[0].y + (w[1].y - w[0].y) * k;
        }
    }
    pts[3].y
}

impl eframe::App for Panel {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        PPP.with(|p| p.set(ctx.pixels_per_point()));
        let was_modal = self.close_modal;

        // Saltar la intro con un clic o una tecla.
        if self.skip_at.is_none() && self.t() < INTRO_EXIT {
            let skip = ctx.input(|i| {
                i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
            });
            if skip {
                self.skip_at = Some(self.t());
            }
        }
        let main = self.intro_out();

        // En segundo plano o minimizado no se anima nada y se lee lo justo: el panel suele quedarse
        // abierto detrás de un juego y ahí solo daba calor.
        let (focused, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.focused.unwrap_or(true) || shot_focused(), v.minimized.unwrap_or(false))
        });
        if focused && !self.focused {
            self.disp_stale = true;
        }
        if minimized && !self.minimized {
            win::trim_memory();
        }
        self.focused = focused;
        self.minimized = minimized;
        if focused && !minimized {
            self.anim_t += self.last_frame.elapsed().as_secs_f64().min(0.25);
        }
        if let Some(e) = self.bright_err.lock().ok().and_then(|mut g| g.take()) {
            self.apply_msg = Some(e);
        }

        // Fundido de salida al cerrar.
        let close_k = match self.closing {
            Some(t0) => {
                let f = 1.0 - ease_out(t0.elapsed().as_secs_f32() / 0.18);
                if f <= 0.0 {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                f.max(0.0)
            }
            None => 1.0,
        };
        let fade = main * close_k;

        // Lecturas (1 Hz) con ventiladores a la vista, o en teclado para el efecto "temperatura"
        // y su muestra en la lista.
        let want_live = main > 0.0 && !minimized && matches!(self.section, Section::Fans | Section::Keyboard | Section::Metrics | Section::Power | Section::Battery);
        if want_live && self.live.is_none() {
            self.live = Some(Live::start());
        }
        if let Some(live) = &self.live {
            live.want.store(want_live, Ordering::Relaxed);
            live.want_flexi.store(self.section == Section::Battery, Ordering::Relaxed);
            if let Ok(g) = live.data.lock() {
                self.reading = g.reading;
                self.flexi_fw = g.flexi;
                if g.seq != self.live_seq {
                    self.live_seq = g.seq;
                    if let Some(r) = g.reading {
                        for (q, v) in self.hist_temp.iter_mut().zip([r.cpu_temp, r.gpu_temp]) {
                            q.push_back(v as f32);
                            while q.len() > HISTORY {
                                q.pop_front();
                            }
                        }
                    }
                }
                if g.bases.is_some() {
                    self.bases = g.bases.clone();
                }
                self.driver_err = g.driver_err.clone();
            }
        }
        // Métricas del sistema (1 Hz) solo con ventiladores o métricas a la vista.
        if let Some(c) = &self.ctl {
            c.want.store(self.section == Section::Controls && !minimized, Ordering::Relaxed);
        }
        let want_sys = main > 0.0 && !minimized && matches!(self.section, Section::Fans | Section::Metrics | Section::Power | Section::Battery | Section::Display);
        if want_sys && self.sampler.is_none() {
            self.sampler = Some(Sampler::start());
        }
        if let Some(sm) = &self.sampler {
            sm.want.store(want_sys, Ordering::Relaxed);
            if let Ok(g) = sm.data.lock() {
                if g.seq != self.sys.seq {
                    self.sys = g.clone();
                }
            }
        }
        let dt = self.last_frame.elapsed().as_secs_f32();
        self.last_frame = Instant::now();
        if let Some(r) = self.reading {
            let target = r.cpu_temp as f32;
            self.temp_smooth = Some(self.temp_smooth.map_or(target, |s| smooth_toward(s, target, dt)));
        }
        if matches!(self.section, Section::Fans | Section::Power | Section::Metrics) && self.last_status_read.elapsed() >= Duration::from_secs(1) {
            self.last_status_read = Instant::now();
            self.fan_status = settings::read_fan_status();
            self.power_now = settings::read_power_status();
        }

        let screen = ctx.screen_rect();
        if main > 0.5 {
            self.resize_edges(ctx, screen);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(BLACK))
            .show(ctx, |ui| {
                let p = ui.painter().clone();
                p.rect_stroke(screen, cr(0.0), hair(1.0, LINE), StrokeKind::Inside);

                self.splash(ui, screen);
                if main <= 0.0 {
                    return;
                }
                self.title_bar(ui, screen, fade);
                self.sidebar(ui, screen, fade);

                // Contenido alineado arriba, con márgenes fijos y ancho máximo.
                let sw = Self::sidebar_w(screen);
                let area = Rect::from_min_max(pos2(sw + 32.0, TITLE_H), pos2(screen.right() - 32.0, screen.bottom() - 88.0));
                let w = area.width().min(1000.0);
                let inner = Rect::from_min_size(pos2(area.left() + (area.width() - w) / 2.0, area.top()), vec2(w, area.height()));

                // Fundido cruzado con desplazamiento entre secciones.
                for (i, s) in Section::ALL.iter().copied().enumerate() {
                    let on = self.section == s;
                    let k = ctx.animate_bool_with_time(Id::new(("sec", i)), on, 0.3);
                    if k <= 0.001 {
                        continue;
                    }
                    let (alpha, dx) = if on {
                        let e = ease_out(k);
                        (e, (1.0 - e) * 10.0)
                    } else {
                        (k * k, -(1.0 - k) * 10.0)
                    };
                    let r = inner.translate(vec2(dx, 0.0));
                    let a = fade * alpha;
                    self.drawing_active = on;
                    match s {
                        Section::Keyboard => self.keyboard(ui, r, a, on),
                        Section::Fans => self.fans(ui, r, a, on),
                        Section::Power => self.power(ui, r, a, on),
                        Section::Battery => self.battery(ui, r, a, on),
                        Section::Display => self.display_page(ui, r, a, on),
                        Section::Controls => self.controls_page(ui, r, a, on),
                        Section::Metrics => self.metrics(ui, r, a, on),
                    }
                }
                self.drawing_active = true;
                self.apply_bar(ui, screen, inner, fade);
            });

        // Esc cierra el panel solo si ninguna ventanita lo tenía abierto al empezar el fotograma.
        let esc_free = !self.ovl_modal && !self.close_modal;
        if main >= 1.0 && (self.ovl_modal || ctx.animate_bool_with_time(Id::new("ovl_modal_k"), self.ovl_modal, 0.2) > 0.0) {
            self.overlay_modal(ctx, screen);
        }
        if main >= 1.0 && (self.close_modal || ctx.animate_bool_with_time(Id::new("close_modal_k"), self.close_modal, 0.2) > 0.0) {
            self.close_modal_ui(ctx, screen);
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.closing.is_none() && main >= 1.0 && esc_free {
            // Con una resolución a prueba, Esc es «Deshacer»: puede que ni se vea la imagen.
            if self.disp_confirm.is_some() {
                self.revert_display();
            } else {
                self.request_close();
            }
        }

        // Cambios hechos desde fuera (teclas Fn, bandeja) y estado del proceso de fondo.
        self.sync_external();
        if Instant::now() >= self.bg_check {
            self.bg_check = Instant::now() + Duration::from_secs(2);
            self.bg_alive = win::background_running();
        }

        // Guardar al pulsar «Aplicar» (el fondo lo recoge y lo aplica), sin pisar cambios de fuera.
        if self.dirty {
            self.save_merged();
            self.dirty = false;
        }

        // Repintar sin parar solo mientras algo se mueve.
        if minimized {
            // Sin ventana a la vista: solo seguir mirando config.json de vez en cuando.
            ctx.request_repaint_after(Duration::from_millis(1000));
        } else if self.intro_running() || self.closing.is_some() || self.revealing() || self.dirty {
            ctx.request_repaint();
        } else if self.section == Section::Keyboard {
            // ~15 fps solo si hay algo moviéndose y la ventana está en primer plano. «Temperatura»
            // cambia despacio y con luz fija no se mueve nada.
            let moving = self.swatch_hover || (self.s.effect.animated() && self.s.effect != Effect::Temperature);
            ctx.request_repaint_after(Duration::from_millis(match (focused, moving) {
                (true, true) => 66,
                (true, false) => 500,
                _ => 1000,
            }));
        } else if focused && matches!(self.section, Section::Fans | Section::Metrics | Section::Power | Section::Battery | Section::Controls) {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            // Nada en vivo: un repintado por segundo para detectar cambios de fuera.
            ctx.request_repaint_after(Duration::from_millis(1000));
        }

        // Alt+F4 con cambios sin aplicar: preguntar antes de cerrar.
        if self.closing.is_none() && ctx.input(|i| i.viewport().close_requested()) && self.pending() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_modal = true;
        }
        // La pregunta se acaba de abrir en este fotograma: dibujarla ya.
        if self.close_modal && !was_modal {
            ctx.request_repaint();
        }
    }

    /// Se cierre como se cierre (Esc, X, Alt+F4), una resolución sin confirmar se deshace.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.revert_display();
    }
}

// ------------------------------------------------------------------ métricas

/// Bytes/s -> "850 kb/s" o "12,4 mb/s".
fn rate(v: Option<f64>) -> String {
    match v {
        None => "—".to_string(),
        Some(b) if b < 1_000_000.0 => format!("{:.0} kB/s", b / 1000.0),
        Some(b) => format!("{:.1} MB/s", b / 1_000_000.0).replace('.', ","),
    }
}

fn gb(b: u64) -> String {
    format!("{:.1}", b as f64 / 1_073_741_824.0).replace('.', ",")
}

fn uptime(s: u64) -> String {
    let (d, h, m) = (s / 86_400, (s / 3600) % 24, (s / 60) % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m:02} min")
    } else {
        format!("{m} min")
    }
}

/// Línea de 1 px con los últimos 60 s. `max` None = escala automática.
fn sparkline(p: &Painter, r: Rect, data: Option<&VecDeque<f32>>, min: f32, max: Option<f32>, col: Color32, a: f32) {
    let Some(data) = data else { return };
    if data.len() < 2 {
        return;
    }
    let hi = max.unwrap_or_else(|| data.iter().copied().fold(1.0, f32::max) * 1.15);
    let span = (hi - min).max(1e-3);
    let step = r.width() / (HISTORY as f32 - 1.0);
    let x0 = r.right() - step * (data.len() as f32 - 1.0);
    let pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(x0 + i as f32 * step, r.bottom() - ((v - min) / span).clamp(0.0, 1.0) * r.height()))
        .collect();
    let last = *pts.last().unwrap();
    p.add(Shape::line(pts, hair(1.0, col.gamma_multiply(a))));
    p.circle_filled(last, 1.8, col.gamma_multiply(a));
}

/// Niveles 1..5 (potencia procesador, potencia gráfica, ruido, temperatura, batería) y cuándo usarlo.
/// Es una comparación entre los modos, no una medida.
fn power_info(m: PowerMode) -> ([u8; 5], &'static str) {
    match m {
        PowerMode::Quiet => ([2, 2, 1, 2, 4], "Clase, biblioteca o de noche: los ventiladores casi no se oyen a cambio de menos potencia."),
        PowerMode::PowerSaving => ([1, 1, 1, 1, 5], "Sin cargador: navegar, estudiar o ver vídeos. Es el que más alarga la batería."),
        PowerMode::Performance => ([5, 5, 5, 5, 1], "Enchufado y jugando (LoL, Valorant, Fortnite): saca toda la potencia y los ventiladores suben."),
        PowerMode::Entertainment => ([3, 4, 3, 3, 2], "Uso diario enchufado: juegos ligeros, vídeo y multitarea con un ruido moderado."),
    }
}

struct Card<'a> {
    label: String,
    corner: String,
    corner_c: Color32,
    big: String,
    unit: String,
    big_c: Color32,
    sub: String,
    lines: Vec<(Option<&'a VecDeque<f32>>, f32, Option<f32>, Color32)>,
}

impl Panel {
    fn metrics(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, _active: bool) {
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let (a, _) = self.reveal(0);
        let status = format!(
            "Encendido {} · energía: {}",
            uptime(self.sys.uptime_s),
            if self.applied.power_auto { self.power_now.as_ref().map(|n| n.0) } else { self.applied.power }
                .map_or("sin tocar".to_string(), |m| m.name().to_lowercase())
        );
        header(&p, x0, x1, inner.top() + 16.0, "Métricas", &status, SEC, a * fade);

        // Botón: métricas flotantes (abre la ventanita para configurarlas).
        {
            let ctx = ui.ctx().clone();
            let (ra, _) = self.reveal(1);
            let a = ra * fade;
            let row = Rect::from_min_max(pos2(x0, inner.top() + 36.0), pos2(x1, inner.top() + 72.0));
            let resp = clickable(ui, row, Id::new("ovl_btn"), _active && !self.ovl_modal);
            let h = ctx.animate_bool_with_time(Id::new("ovl_btn_h"), _active && resp.hovered(), 0.16);
            p.rect_filled(row, cr(18.0), HOVER.gamma_multiply(a * (0.5 + 0.5 * h)));
            p.rect_stroke(row, cr(18.0), hair(1.0, lerp_color(LINE, SEC, h).gamma_multiply(a)), StrokeKind::Inside);
            let y = row.center().y;
            let on = self.applied.overlay;
            p.circle_filled(pos2(row.left() + 18.0, y), 3.5, if on { OK } else { LINE }.gamma_multiply(a));
            let tr = p.text(pos2(row.left() + 32.0, y), Align2::LEFT_CENTER, "Métricas flotantes", prop(MED), WHITE.gamma_multiply(a));
            let n = (0..OVERLAY_ITEMS.len()).filter(|i| self.applied.overlay_items & (1 << i) != 0).count();
            let summary = if on {
                format!(
                    "Activadas · {} · {n} {}{}",
                    OVERLAY_POS[self.applied.overlay_pos.min(7) as usize],
                    if n == 1 { "dato" } else { "datos" },
                    match (self.applied.overlay_vertical, self.applied.overlay_graphs) {
                        (true, true) => " en vertical con gráficas",
                        (true, false) => " en vertical",
                        (false, true) => " con gráficas",
                        _ => "",
                    }
                )
            } else {
                "Desactivadas · una barrita encima de todo, también en juegos".to_string()
            };
            let cfg_x = row.right() - 18.0;
            let cr_ = p.text(pos2(cfg_x, y), Align2::RIGHT_CENTER, "Configurar  ›", prop(SMALL + 2.0), lerp_color(SEC, WHITE, h).gamma_multiply(a));
            let max = cr_.left() - 16.0 - (tr.right() + 14.0);
            p.text(pos2(tr.right() + 14.0, y), Align2::LEFT_CENTER, elide(&p, &summary, prop(SMALL + 2.0), max), prop(SMALL + 2.0), SEC.gamma_multiply(a));
            if _active && resp.clicked() && !self.ovl_modal {
                self.ovl_modal = true;
                self.ovl_backup = (self.s.overlay, self.s.overlay_pos, self.s.overlay_items, self.s.overlay_graphs, self.s.overlay_vertical);
            }
        }

        let sys = &self.sys;
        let r = self.reading;
        let s = &self.applied; // lo que tiene el portátil, no lo que está sin aplicar
        let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.0}"));

        let cpu_t = r.map(|r| r.cpu_temp as f32);
        let gpu_t = r.map(|r| r.gpu_temp as f32);
        let fan_txt = |rpm: u32, duty: u8| format!("Ventilador {} rpm · {:.0} %", thousands(rpm), duty as f32 / 255.0 * 100.0);
        let ram_pct = (sys.ram_total > 0).then(|| sys.ram_used as f32 / sys.ram_total as f32 * 100.0);
        let disk_used = sys.disk_total.saturating_sub(sys.disk_free);
        let disk_pct = (sys.disk_total > 0).then(|| disk_used as f32 / sys.disk_total as f32 * 100.0);
        let net_scale = sys.series(Series::NetDown).and_then(|d| d.iter().copied().reduce(f32::max)).unwrap_or(1.0)
            .max(sys.series(Series::NetUp).and_then(|d| d.iter().copied().reduce(f32::max)).unwrap_or(1.0))
            .max(1000.0)
            * 1.15;
        let disk_scale = sys.series(Series::DiskRead).and_then(|d| d.iter().copied().reduce(f32::max)).unwrap_or(1.0)
            .max(sys.series(Series::DiskWrite).and_then(|d| d.iter().copied().reduce(f32::max)).unwrap_or(1.0))
            .max(100_000.0)
            * 1.15;
        let bat_state = match (sys.ac_online, sys.charging) {
            (_, true) => "Cargando",
            (Some(true), false) => "Conectado",
            (Some(false), _) => "Descargando",
            _ => "—",
        };
        let window = match s.flexicharger() {
            Some((false, _, _)) => "Ventana 100 %".to_string(),
            Some((true, a, b)) => format!("Ventana {a}–{b} %"),
            None => "Ventana sin tocar".to_string(),
        };
        let watts = sys.bat_watts.filter(|w| w.abs() > 0.05).map(|w| format!("{:.1} W · ", w.abs()).replace('.', ",")).unwrap_or_default();
        let net_name = sys
            .net_name
            .as_deref()
            .map(|n| {
                let n = n.replace("[R]", "").replace("(R)", "").replace("[TM]", "").replace("(TM)", "");
                n.split(['[', '(']).next().unwrap_or(&n).split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .unwrap_or_else(|| "Sin red".into());

        let cards = vec![
            Card {
                label: "Procesador".into(),
                corner: cpu_t.map_or("—".into(), |t| format!("{t:.0} °C")),
                corner_c: cpu_t.map_or(SEC, temp_color),
                big: pct(sys.cpu),
                unit: sys.cpu_mhz.map_or("%".into(), |m| format!("% · {} GHz", format!("{:.2}", m / 1000.0).replace('.', ","))),
                big_c: WHITE,
                sub: r.map_or("Sin lectura del ventilador".into(), |r| fan_txt(r.cpu_rpm, r.cpu_duty)),
                lines: vec![
                    (self.hist_temp.first(), 20.0, Some(100.0), cpu_t.map_or(SEC, temp_color).gamma_multiply(0.6)),
                    (sys.series(Series::Cpu), 0.0, Some(100.0), WHITE),
                ],
            },
            Card {
                label: format!("Gráfica · {}", sys.dgpu_name.as_deref().unwrap_or("dedicada")),
                corner: gpu_t.map_or("—".into(), |t| format!("{t:.0} °C")),
                corner_c: gpu_t.map_or(SEC, temp_color),
                big: pct(sys.dgpu),
                unit: match sys.gpu_mhz {
                    Some(m) => format!("% · {} MHz", thousands(m)),
                    None if sys.dgpu.is_some_and(|v| v < 1.0) => "% · en reposo".into(),
                    None => "%".into(),
                },
                big_c: WHITE,
                sub: format!(
                    "{} · {} {} %",
                    r.map_or("Sin lectura".into(), |r| fan_txt(r.gpu_rpm, r.gpu_duty)),
                    sys.igpu_name.as_deref().unwrap_or("integrada"),
                    pct(sys.igpu)
                ),
                lines: vec![
                    (sys.series(Series::Igpu), 0.0, Some(100.0), SEC.gamma_multiply(0.7)),
                    (sys.series(Series::Dgpu), 0.0, Some(100.0), WHITE),
                ],
            },
            Card {
                label: "Memoria".into(),
                corner: ram_pct.map_or("—".into(), |v| format!("{v:.0} %")),
                corner_c: TEXT2,
                big: gb(sys.ram_used),
                unit: format!("/ {} GB", gb(sys.ram_total)),
                big_c: WHITE,
                sub: format!("{} GB libres", gb(sys.ram_total.saturating_sub(sys.ram_used))),
                lines: vec![(sys.series(Series::Ram), 0.0, Some(100.0), WHITE)],
            },
            Card {
                label: "Disco C:".into(),
                corner: format!("{} GB libres", gb(sys.disk_free)),
                corner_c: TEXT2,
                big: pct(disk_pct),
                unit: "% usado".into(),
                big_c: WHITE,
                sub: format!("Lee {} · escribe {}", rate(sys.disk_read), rate(sys.disk_write)),
                lines: vec![
                    (sys.series(Series::DiskWrite), 0.0, Some(disk_scale), SEC.gamma_multiply(0.7)),
                    (sys.series(Series::DiskRead), 0.0, Some(disk_scale), WHITE),
                ],
            },
            Card {
                label: "Red".into(),
                corner: format!("Sube {}", rate(sys.net_up)),
                corner_c: TEXT2,
                big: rate(sys.net_down).split(' ').next().unwrap_or("—").to_string(),
                unit: rate(sys.net_down).split(' ').nth(1).map_or(String::new(), |u| format!("{u} baja")),
                big_c: WHITE,
                sub: net_name,
                lines: vec![
                    (sys.series(Series::NetUp), 0.0, Some(net_scale), SEC.gamma_multiply(0.7)),
                    (sys.series(Series::NetDown), 0.0, Some(net_scale), WHITE),
                ],
            },
            Card {
                label: "Batería".into(),
                corner: bat_state.into(),
                corner_c: TEXT2,
                big: sys.bat_pct.map_or("—".into(), |v| v.to_string()),
                unit: "%".into(),
                big_c: WHITE,
                sub: format!("{watts}{window}"),
                lines: vec![(sys.series(Series::Battery), 0.0, Some(100.0), WHITE)],
            },
        ];

        let cols = if inner.width() >= 760.0 { 3 } else { 2 };
        let rows = cards.len().div_ceil(cols);
        let top = inner.top() + 84.0;
        let gap = 12.0;
        let card_h = ((inner.bottom() - top - gap * (rows as f32 - 1.0)) / rows as f32).clamp(84.0, 232.0);
        let card_w = (inner.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let n = cards.len();
        for (i, c) in cards.iter().enumerate() {
            let (ra, rdy) = self.reveal(1 + i);
            let a = ra * fade;
            let (col, row) = (i % cols, i / cols);
            // La última tarjeta ocupa el resto de la fila.
            let span = if i == n - 1 { cols - col } else { 1 };
            let w = card_w * span as f32 + gap * (span as f32 - 1.0);
            let r = Rect::from_min_size(pos2(x0 + col as f32 * (card_w + gap), top + row as f32 * (card_h + gap) + rdy), vec2(w, card_h));
            p.rect_stroke(r, cr(12.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
            let pad = 16.0;
            let ly = r.top() + 18.0;
            // Etiqueta y valor comparten línea: si no caben, la etiqueta se recorta.
            let corner_w = p.layout_no_wrap(c.corner.clone(), prop(SMALL + 2.0), WHITE).size().x;
            let lab_room = w - pad * 2.0 - corner_w - 10.0;
            let lab_w = p.layout_no_wrap(c.label.clone(), prop(SMALL), WHITE).size().x + TRACK * c.label.chars().count() as f32;
            if lab_w <= lab_room {
                spaced(&p, pos2(r.left() + pad, ly), Align2::LEFT_CENTER, &c.label, SMALL, SEC.gamma_multiply(a));
            } else {
                let lt = elide(&p, &c.label, prop(SMALL), lab_room);
                p.text(pos2(r.left() + pad, ly), Align2::LEFT_CENTER, lt, prop(SMALL), SEC.gamma_multiply(a));
            }
            p.text(pos2(r.right() - pad, ly), Align2::RIGHT_CENTER, &c.corner, prop(SMALL + 2.0), c.corner_c.gamma_multiply(a));
            let big_size = (card_h * 0.36).clamp(28.0, BIG);
            let by = r.top() + 18.0 + (card_h - 36.0) * 0.5;
            let tr = p.text(pos2(r.left() + pad - 2.0, by), Align2::LEFT_CENTER, &c.big, thin(big_size), c.big_c.gamma_multiply(a));
            if !c.unit.is_empty() {
                p.text(pos2(tr.right() + 5.0, tr.center().y + 4.0), Align2::LEFT_CENTER, &c.unit, prop(SMALL + 2.0), SEC.gamma_multiply(a));
            }
            let sub = elide(&p, &c.sub, prop(SMALL + 1.0), w - pad * 2.0);
            p.text(pos2(r.left() + pad, r.bottom() - 16.0), Align2::LEFT_CENTER, sub, prop(SMALL + 1.0), TEXT2.gamma_multiply(a));
            if !c.lines.is_empty() {
                let sl = Rect::from_min_max(
                    pos2(r.left() + w * 0.5, r.top() + 32.0),
                    pos2(r.right() - pad, r.bottom() - 30.0),
                );
                hline(&p, sl.left(), sl.right(), sl.bottom(), LINE.gamma_multiply(a * 0.8));
                for (data, min, max, col) in &c.lines {
                    sparkline(&p, sl, *data, *min, *max, *col, a);
                }
            }
        }
    }
}

impl Panel {
    /// Ventanita de «Métricas flotantes»: activar, posición, qué ver y gráficas, con vista previa.
    fn overlay_modal(&mut self, ctx: &egui::Context, screen: Rect) {
        let k = ctx.animate_bool_with_time(Id::new("ovl_modal_k"), self.ovl_modal, 0.2);
        if k <= 0.001 {
            return;
        }
        let a = ease_out(k);
        let open = self.ovl_modal;
        egui::Area::new(Id::new("ovl_modal"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let p = ui.painter().clone();
                // Fondo oscurecido: tapa el panel y un clic fuera cierra (como «Cancelar»).
                let back = ui.interact(screen, Id::new("ovl_back"), Sense::click());
                p.rect_filled(screen, cr(0.0), Color32::from_black_alpha((222.0 * a) as u8));

                let (w, h) = (560.0, 452.0);
                let m = Rect::from_center_size(screen.center() + vec2(0.0, (1.0 - a) * 14.0), vec2(w, h));
                let card = ui.interact(m, Id::new("ovl_card"), Sense::click());
                let _ = card;
                p.rect_filled(m, cr(16.0), Color32::from_rgb(10, 10, 11).gamma_multiply(a));
                p.rect_stroke(m, cr(16.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
                let (x0, x1) = (m.left() + 26.0, m.right() - 26.0);
                let mut y = m.top() + 30.0;
                p.text(pos2(x0, y), Align2::LEFT_CENTER, "Métricas flotantes", prop(H1), WHITE.gamma_multiply(a));
                y += 24.0;
                p.text(pos2(x0, y), Align2::LEFT_CENTER, "Una barrita siempre encima, también dentro de los juegos. No recibe clics.", prop(SMALL + 2.0), SEC.gamma_multiply(a));

                // Mostrar.
                y += 34.0;
                let tr = Rect::from_min_size(pos2(x0, y - 8.0), vec2(30.0, 16.0));
                let txt = "Mostrar";
                let resp = clickable(ui, Rect::from_min_max(tr.min - vec2(4.0, 6.0), pos2(tr.right() + 90.0, tr.bottom() + 6.0)), Id::new("ovl"), open);
                if open && resp.clicked() {
                    self.s.overlay = !self.s.overlay;
                    self.changed();
                }
                let hv = ctx.animate_bool_with_time(Id::new("ovl_h"), open && resp.hovered(), 0.16);
                let on = tween(ctx, Id::new("ovl_on"), if self.s.overlay { 1.0 } else { 0.0 }, 0.32, true);
                let onc = on.clamp(0.0, 1.0);
                p.rect_filled(tr, cr(8.0), WHITE.gamma_multiply(onc * a));
                p.rect_stroke(tr, cr(8.0), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, hv), WHITE, onc).gamma_multiply(a)), StrokeKind::Inside);
                let kx = tr.left() + 8.0 + (tr.width() - 16.0) * on;
                p.circle_filled(pos2(kx, tr.center().y), KNOB - 1.5, lerp_color(TEXT2, BLACK, onc).gamma_multiply(a));
                p.text(pos2(tr.right() + 12.0, y), Align2::LEFT_CENTER, txt, prop(MED), lerp_color(SEC, WHITE, hv.max(onc * 0.8)).gamma_multiply(a));

                // Gráficas (a la derecha de «Mostrar»).
                let gx = x0 + 150.0;
                let gr = Rect::from_min_size(pos2(gx, y - 8.0), vec2(30.0, 16.0));
                let gresp = clickable(ui, Rect::from_min_max(gr.min - vec2(4.0, 6.0), pos2(gr.right() + 112.0, gr.bottom() + 6.0)), Id::new("ovl_g"), open);
                if open && gresp.clicked() {
                    self.s.overlay_graphs = !self.s.overlay_graphs;
                    self.changed();
                }
                let ghv = ctx.animate_bool_with_time(Id::new("ovl_g_h"), open && gresp.hovered(), 0.16);
                let gon = tween(ctx, Id::new("ovl_g_on"), if self.s.overlay_graphs { 1.0 } else { 0.0 }, 0.32, true);
                let gonc = gon.clamp(0.0, 1.0);
                p.rect_filled(gr, cr(8.0), WHITE.gamma_multiply(gonc * a));
                p.rect_stroke(gr, cr(8.0), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, ghv), WHITE, gonc).gamma_multiply(a)), StrokeKind::Inside);
                let gkx = gr.left() + 8.0 + (gr.width() - 16.0) * gon;
                p.circle_filled(pos2(gkx, gr.center().y), KNOB - 1.5, lerp_color(TEXT2, BLACK, gonc).gamma_multiply(a));
p.text(pos2(gr.right() + 12.0, y), Align2::LEFT_CENTER, "Con gráficas", prop(MED), lerp_color(SEC, WHITE, ghv.max(gonc * 0.8)).gamma_multiply(a));

                // Orientación: Horizontal / Vertical.
                let names = ["Horizontal".to_string(), "Vertical".to_string()];
                let sel = Some(self.s.overlay_vertical as usize);
                if let Some(i) = Self::chips(ui, "ovl_orient", x1 - 196.0, y - 15.0, 196.0, 2, &names, sel, a, open) {
                    self.s.overlay_vertical = i == 1;
                    self.changed();
                }

                // Qué ver.
                y += 34.0;
                spaced(&p, pos2(x0, y), Align2::LEFT_CENTER, "Qué ver", SMALL, SEC.gamma_multiply(a));
                y += 16.0;
                let cols = 5;
                let gap = 8.0;
                let chh = 30.0;
                let cw = (x1 - x0 - gap * (cols as f32 - 1.0)) / cols as f32;
                // FPS primero; el resto en el orden de los bits.
                let order = std::iter::once(FPS_BIT).chain((0..OVERLAY_ITEMS.len()).filter(|i| *i != FPS_BIT));
                for (slot, i) in order.enumerate() {
                    let n = &OVERLAY_ITEMS[i];
                    let (c, r) = (slot % cols, slot / cols);
                    let rect = Rect::from_min_size(pos2(x0 + c as f32 * (cw + gap), y + r as f32 * (chh + gap)), vec2(cw, chh));
                    let id = Id::new(("ovl_item", i));
                    let bit = 1u16 << i;
                    let sel = self.s.overlay_items & bit != 0;
                    // Siempre queda al menos un dato.
                    let last = sel && self.s.overlay_items.count_ones() == 1;
                    let resp = clickable(ui, rect, id, open && !last);
                    let hv = ctx.animate_bool_with_time(id.with("h"), open && !last && resp.hovered(), 0.14);
                    let on = ctx.animate_bool_with_time(id.with("s"), sel, 0.22);
                    p.rect_filled(rect, cr(15.0), lerp_color(HOVER.gamma_multiply(hv), WHITE, on).gamma_multiply(a));
                    p.rect_stroke(rect, cr(15.0), hair(1.0, lerp_color(lerp_color(LINE, SEC, hv), WHITE, on).gamma_multiply(a)), StrokeKind::Inside);
                    let label = if i == 1 { self.sys.dgpu_name.clone().unwrap_or_else(|| n.to_string()) } else if i == 2 { self.sys.igpu_name.clone().unwrap_or_else(|| n.to_string()) } else { n.to_string() };
                    let label = elide(&p, &label, prop(SMALL + 2.0), cw - 16.0);
                    p.text(rect.center(), Align2::CENTER_CENTER, label, prop(SMALL + 2.0), lerp_color(lerp_color(TEXT2, WHITE, hv), BLACK, on).gamma_multiply(a));
                    if open && !last && resp.clicked() {
                        self.s.overlay_items ^= bit;
                        self.changed();
                    }
                }
                y += 2.0 * chh + gap + 26.0;

                // Posición (mini pantalla) y vista previa.
                spaced(&p, pos2(x0, y), Align2::LEFT_CENTER, "Posición", SMALL, SEC.gamma_multiply(a));
                spaced(&p, pos2(x0 + 156.0, y), Align2::LEFT_CENTER, "Vista previa", SMALL, SEC.gamma_multiply(a));
                y += 14.0;
                let scr = Rect::from_min_size(pos2(x0, y), vec2(132.0, 84.0));
                p.rect_stroke(scr, cr(6.0), hair(1.0, SEC.gamma_multiply(a)), StrokeKind::Inside);
                let (cw, ch) = (scr.width() / 3.0, scr.height() / 3.0);
                let vert = self.s.overlay_vertical;
                for i in 0..8u8 {
                    let (c, r) = match i {
                        6 => (0.0, 1.0),
                        7 => (2.0, 1.0),
                        i => ((i % 3) as f32, if i < 3 { 0.0 } else { 2.0 }),
                    };
                    let cell = Rect::from_min_size(pos2(scr.left() + c * cw, scr.top() + r * ch), vec2(cw, ch));
                    let id = Id::new(("ovl_pos", i));
                    let sel = self.s.overlay_pos == i;
                    let resp = clickable(ui, cell, id, open && !sel);
                    let hv = ctx.animate_bool_with_time(id.with("h"), open && resp.hovered(), 0.14);
                    let on = ctx.animate_bool_with_time(id.with("s"), sel, 0.2);
                    // La barrita dibujada con la orientación elegida, pegada a su borde.
                    let size = if vert { vec2(6.0, 18.0) } else { vec2(22.0, 6.0) };
                    let bar_x = match c as u8 { 0 => cell.left() + 6.0, 1 => cell.center().x - size.x / 2.0, _ => cell.right() - 6.0 - size.x };
                    let bar_y = match r as u8 { 0 => cell.top() + 5.0, 1 => cell.center().y - size.y / 2.0, _ => cell.bottom() - 5.0 - size.y };
                    let bar = Rect::from_min_size(pos2(bar_x, bar_y), size);
                    p.rect_filled(bar, cr(3.0), lerp_color(lerp_color(LINE, SEC, hv), WHITE, on).gamma_multiply(a));
                    if open && resp.clicked() && !sel {
                        self.s.overlay_pos = i;
                        self.changed();
                    }
                }
                p.text(pos2(scr.center().x, scr.bottom() + 14.0), Align2::CENTER_TOP, OVERLAY_POS[self.s.overlay_pos.min(7) as usize], prop(SMALL + 1.0), TEXT2.gamma_multiply(a));

                // Vista previa con los datos reales.
                let pv = Rect::from_min_max(pos2(x0 + 156.0, y), pos2(x1, y + 104.0));
                p.rect_stroke(pv, cr(6.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
                let sys = &self.sys;
                let r = self.reading;
                let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.0} %"));
                let mut fan = VecDeque::new();
                if let Some(r) = r {
                    fan.push_back(((r.cpu_rpm + r.gpu_rpm) / 2) as f32);
                }
                let items: [(&str, String, Option<&VecDeque<f32>>, Color32); 9] = [
                    ("CPU", pct(sys.cpu), sys.series(Series::Cpu), WHITE),
                    ("GPU", pct(sys.dgpu), sys.series(Series::Dgpu), Color32::from_rgb(118, 214, 120)),
                    ("IGPU", pct(sys.igpu), sys.series(Series::Igpu), Color32::from_rgb(120, 170, 255)),
                    ("RAM", format!("{} GB", gb(sys.ram_used)), sys.series(Series::Ram), Color32::from_rgb(200, 150, 255)),
                    ("FAN", r.map_or("—".into(), |r| format!("{} rpm", thousands((r.cpu_rpm + r.gpu_rpm) / 2))), None, Color32::from_rgb(255, 196, 90)),
                    ("RED", rate(sys.net_down), sys.series(Series::NetDown), Color32::from_rgb(120, 170, 255)),
                    ("DISCO", rate(sys.disk_read.zip(sys.disk_write).map(|(a, b)| a + b)), sys.series(Series::DiskRead), WHITE),
                    ("BAT", sys.bat_pct.map_or("—".into(), |v| format!("{v} %")), sys.series(Series::Battery), Color32::from_rgb(118, 214, 120)),
                    ("FPS", if self.fps_perm { "—".into() } else { "sin permiso".into() }, None, ERROR),
                ];
                let mut shown: Vec<_> = items.iter().enumerate().filter(|(i, _)| self.s.overlay_items & (1 << i) != 0).map(|(_, x)| x).collect();
                if self.s.overlay_items & (1 << FPS_BIT) != 0 {
                    let f = shown.pop().unwrap();
                    shown.insert(0, f);
                }
                let graphs = self.s.overlay_graphs;
                let per_row = if self.s.overlay_vertical { 2 } else { 4 };
                let rows = shown.len().div_ceil(per_row).max(1);
                let cellw = (pv.width() - 16.0) / per_row.min(shown.len()).max(1) as f32;
                let rowh = (pv.height() - 8.0) / rows as f32;
                for (j, (key, val, data, col)) in shown.iter().enumerate() {
                    let (c, rr) = (j % per_row, j / per_row);
                    let cx = pv.left() + 8.0 + c as f32 * cellw;
                    let cy = pv.top() + 4.0 + rr as f32 * rowh;
                    let ty = if graphs { cy + 10.0 } else { cy + rowh / 2.0 };
                    let kr = p.text(pos2(cx, ty), Align2::LEFT_CENTER, *key, prop(SMALL - 1.0), (if graphs { *col } else { SEC }).gamma_multiply(a));
                    p.text(pos2(kr.right() + 4.0, ty), Align2::LEFT_CENTER, elide(&p, val, prop(SMALL), cellw - kr.width() - 10.0), prop(SMALL), WHITE.gamma_multiply(a));
                    if graphs {
                        let g = Rect::from_min_max(pos2(cx, cy + 18.0), pos2(cx + cellw - 10.0, cy + rowh - 3.0));
                        if g.height() > 4.0 {
                            hline(&p, g.left(), g.right(), g.bottom(), LINE.gamma_multiply(a));
                            sparkline(&p, g, *data, 0.0, if *key == "RED" || *key == "DISCO" { None } else { Some(100.0) }, *col, a);
                        }
                    }
                }

                // FPS sin permiso: Windows pide administrador una vez para escuchar los «Present».
                let by = m.bottom() - 34.0;
                let fps_on = self.s.overlay_items & (1 << FPS_BIT) != 0;
                // Resultado de la petición de permiso.
                let result = self.fps_grant.as_ref().and_then(|r| r.lock().ok().and_then(|g| g.clone()));
                let busy = self.fps_grant.is_some() && result.is_none();
                if let Some(Ok(())) = result {
                    self.fps_pending = true;
                    self.fps_grant = None;
                }
                if fps_on && !self.fps_perm {
                    let (note, col) = match (&result, busy, self.fps_pending) {
                        (_, true, _) => ("Acepta el aviso de Windows…".to_string(), TEXT2),
                        (_, _, true) => ("Permiso dado. Cierra sesión en Windows y vuelve a entrar.".to_string(), OK),
                        (Some(Err(e)), ..) => (format!("{e}. Prueba otra vez."), ERROR),
                        _ => ("Los FPS necesitan un permiso de Windows (solo una vez).".to_string(), TEXT2),
                    };
                    p.text(pos2(pv.left(), pv.bottom() + 14.0), Align2::LEFT_TOP, elide(&p, &note, prop(SMALL + 1.0), pv.width()), prop(SMALL + 1.0), col.gamma_multiply(a));
                    if !busy && !self.fps_pending {
                        let pb = Rect::from_min_size(pos2(x0, by - 16.0), vec2(108.0, 32.0));
                        let presp = clickable(ui, pb, Id::new("fps_perm"), open);
                        let ph = ctx.animate_bool_with_time(Id::new("fps_perm_h"), open && presp.hovered(), 0.16);
                        p.rect_stroke(pb, cr(16.0), hair(1.0, lerp_color(LINE, SEC, ph).gamma_multiply(a)), StrokeKind::Inside);
                        p.text(pb.center(), Align2::CENTER_CENTER, "Dar permiso", prop(MED), lerp_color(SEC, WHITE, ph).gamma_multiply(a));
                        if open && presp.clicked() {
                            let slot = Arc::new(Mutex::new(None));
                            let s2 = slot.clone();
                            std::thread::spawn(move || {
                                let r = crate::fps::allow();
                                if let Ok(mut g) = s2.lock() {
                                    *g = Some(r);
                                }
                            });
                            self.fps_grant = Some(slot);
                        }
                    }
                }

                // Botones.
                let ab = Rect::from_min_size(pos2(x1 - 112.0, by - 16.0), vec2(112.0, 32.0));
                let aresp = clickable(ui, ab, Id::new("ovl_ok"), open);
                let ah = ctx.animate_bool_with_time(Id::new("ovl_ok_h"), open && aresp.hovered(), 0.16);
                p.rect_filled(ab, cr(16.0), lerp_color(WHITE, Color32::from_gray(225), ah).gamma_multiply(a));
                p.text(ab.center(), Align2::CENTER_CENTER, "Aplicar", prop(MED), BLACK.gamma_multiply(a));
                let cb = Rect::from_min_size(pos2(ab.left() - 120.0, by - 16.0), vec2(108.0, 32.0));
                let cresp = clickable(ui, cb, Id::new("ovl_cancel"), open);
                let ch = ctx.animate_bool_with_time(Id::new("ovl_cancel_h"), open && cresp.hovered(), 0.16);
                p.rect_stroke(cb, cr(16.0), hair(1.0, lerp_color(LINE, SEC, ch).gamma_multiply(a)), StrokeKind::Inside);
                p.text(cb.center(), Align2::CENTER_CENTER, "Cancelar", prop(MED), lerp_color(SEC, WHITE, ch).gamma_multiply(a));

                if open {
                    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                    if aresp.clicked() || (ctx.input(|i| i.key_pressed(egui::Key::Enter)) && !cresp.clicked()) {
                        self.apply_overlay();
                        self.ovl_modal = false;
                    } else if cresp.clicked() || esc || back.clicked() {
                        (self.s.overlay, self.s.overlay_pos, self.s.overlay_items, self.s.overlay_graphs, self.s.overlay_vertical) = self.ovl_backup;
                        self.ovl_modal = false;
                    }
                }
            });
        ctx.request_repaint_after(Duration::from_millis(if k < 1.0 { 0 } else { 500 }));
    }

    /// Guarda solo lo de las métricas flotantes (el resto de cambios sigue pendiente).
    fn apply_overlay(&mut self) {
        let s = self.s.clone();
        self.update_file(|a| {
            a.overlay = s.overlay;
            a.overlay_pos = s.overlay_pos;
            a.overlay_items = s.overlay_items;
            a.overlay_graphs = s.overlay_graphs;
            a.overlay_vertical = s.overlay_vertical;
        });
    }
}

// ------------------------------------------------------------------ controles

/// Fila con interruptor: título, explicación debajo y el interruptor a la derecha.
/// Devuelve true si se ha pulsado.
fn toggle_row(ui: &egui::Ui, id: &str, x0: f32, x1: f32, y: f32, title: &str, desc: &str, on: Option<bool>, a: f32, active: bool) -> bool {
    let ctx = ui.ctx().clone();
    let p = ui.painter().clone();
    let row = Rect::from_min_max(pos2(x0, y), pos2(x1, y + 56.0));
    let enabled = active && on.is_some();
    let resp = clickable(ui, row, Id::new(("ctl", id)), enabled);
    let h = ctx.animate_bool_with_time(Id::new(("ctl_h", id)), enabled && resp.hovered(), 0.16);
    let v = tween(&ctx, Id::new(("ctl_on", id)), if on == Some(true) { 1.0 } else { 0.0 }, 0.32, true);
    let vc = v.clamp(0.0, 1.0);
    let a2 = if on.is_some() { a } else { a * DISABLED };
    p.text(pos2(x0, y + 18.0), Align2::LEFT_CENTER, title, prop(MED), lerp_color(TEXT2, WHITE, h.max(vc * 0.7)).gamma_multiply(a2));
    let desc_max = x1 - x0 - 60.0;
    // La explicación puede ocupar dos líneas si la columna es estrecha (sin recortar con «…»).
    let g = p.layout(desc.to_string(), prop(SMALL + 1.0), SEC.gamma_multiply(a2), desc_max);
    let gy = if g.rows.len() > 1 { y + 30.0 } else { y + 38.0 - g.size().y / 2.0 };
    p.galley(pos2(x0, gy), g, SEC.gamma_multiply(a2));
    let tr = Rect::from_min_size(pos2(x1 - 34.0, y + 20.0), vec2(34.0, 18.0));
    p.rect_filled(tr, cr(9.0), WHITE.gamma_multiply(vc * a2));
    p.rect_stroke(tr, cr(9.0), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, h), WHITE, vc).gamma_multiply(a2)), StrokeKind::Inside);
    let kx = tr.left() + 9.0 + (tr.width() - 18.0) * v;
    p.circle_filled(pos2(kx, tr.center().y), KNOB - 1.0, lerp_color(TEXT2, BLACK, vc).gamma_multiply(a2));
    enabled && resp.clicked()
}

impl Panel {
    fn controls_page(&mut self, ui: &mut egui::Ui, inner: Rect, fade: f32, active: bool) {
        use controls::Cmd;
        let p = ui.painter().clone();
        let (x0, x1) = (inner.left(), inner.right());
        let (a, _) = self.reveal(0);

        // El hilo carga la DLL y relee el estado cada 2 s (las teclas Fn también lo cambian).
        let ctl = self.ctl.get_or_insert_with(|| controls::Worker::start(win::exe_dir()));
        let (state, load_err, msg) = {
            let g = ctl.shared.lock().unwrap_or_else(|e| e.into_inner());
            (g.state, g.load_err.clone(), g.msg.clone())
        };
        if self.ctl_hold.is_none_or(|t| t.elapsed() >= Duration::from_millis(1200)) {
            self.ctl_hold = None;
            self.ctl_state = state;
        }
        let status = if load_err.is_some() { "No disponible" } else { "Se aplican al momento" };
        header(&p, x0, x1, inner.top() + 16.0, "Controles", status, SEC, a * fade);

        let st = self.ctl_state;
        let gap = 32.0;
        // Con la ventana alta, las filas se separan un poco más.
        let step = 64.0 + ((inner.height() - 400.0) / 6.0).clamp(0.0, 12.0);
        let cw = (inner.width() - gap) / 2.0;
        let top = inner.top() + 56.0;
        let cols = [(x0, "Teclado"), (x0 + cw + gap, "Dispositivos")];
        for (i, (cx, title)) in cols.iter().enumerate() {
            let (ra, rdy) = self.reveal(1 + i);
            label(&p, *cx, cx + cw, top + rdy, title, None, ra * fade);
        }

        let (ra, rdy) = self.reveal(1);
        let a1 = ra * fade;
        let mut y = top + 16.0 + rdy;
        let kx = x0;
        let mut keys = None;
        if toggle_row(ui, "win", kx, kx + cw, y, "Bloquear tecla Windows", "Evita salir del juego sin querer", st.win_lock, a1, active) {
            keys = Some((st.fn_lock.unwrap_or(false), !st.win_lock.unwrap_or(false), st.swap.unwrap_or(false)));
        }
        hline(&p, kx, kx + cw, y + step - 4.0, LINE.gamma_multiply(a1 * 0.7));
        y += step;
        if toggle_row(ui, "fn", kx, kx + cw, y, "Bloquear Fn", "Las F1–F12 hacen la acción especial sin pulsar Fn", st.fn_lock, a1, active) {
            keys = Some((!st.fn_lock.unwrap_or(false), st.win_lock.unwrap_or(false), st.swap.unwrap_or(false)));
        }
        hline(&p, kx, kx + cw, y + step - 4.0, LINE.gamma_multiply(a1 * 0.7));
        y += step;
        if toggle_row(ui, "swap", kx, kx + cw, y, "Intercambiar Win y Fn", "Cambia de sitio esas dos teclas", st.swap, a1, active) {
            keys = Some((st.fn_lock.unwrap_or(false), st.win_lock.unwrap_or(false), !st.swap.unwrap_or(false)));
        }
        let mut cmd = None;
        if let Some((fn_lock, win_lock, swap)) = keys {
            cmd = Some(Cmd::Keys { fn_lock, win_lock, swap });
        }

        let (ra, rdy) = self.reveal(2);
        let a2 = ra * fade;
        let dx = x0 + cw + gap;
        let mut y = top + 16.0 + rdy;
        if toggle_row(ui, "cam", dx, dx + cw, y, "Cámara", "Si la apagas, ninguna app puede usarla", st.camera, a2, active) {
            cmd = Some(Cmd::Camera(!st.camera.unwrap_or(true)));
        }
        hline(&p, dx, dx + cw, y + step - 4.0, LINE.gamma_multiply(a2 * 0.7));
        y += step;
        if toggle_row(ui, "tp", dx, dx + cw, y, "Touchpad", "Apágalo si juegas con ratón", st.touchpad, a2, active) {
            cmd = Some(Cmd::Touchpad(!st.touchpad.unwrap_or(true)));
        }
        hline(&p, dx, dx + cw, y + step - 4.0, LINE.gamma_multiply(a2 * 0.7));
        y += step;
        if toggle_row(ui, "air", dx, dx + cw, y, "Modo avión", "Apaga el wifi y el bluetooth", st.airplane, a2, active) {
            cmd = Some(Cmd::Airplane(!st.airplane.unwrap_or(false)));
        }
        if let (Some(cmd), Some(c)) = (cmd, &self.ctl) {
            match cmd {
                Cmd::Keys { fn_lock, win_lock, swap } => {
                    self.ctl_state.fn_lock = Some(fn_lock);
                    self.ctl_state.win_lock = Some(win_lock);
                    self.ctl_state.swap = Some(swap);
                }
                Cmd::Camera(on) => self.ctl_state.camera = Some(on),
                Cmd::Touchpad(on) => self.ctl_state.touchpad = Some(on),
                Cmd::Airplane(on) => self.ctl_state.airplane = Some(on),
            }
            self.ctl_hold = Some(Instant::now());
            c.send(cmd);
        }

        // Nota al pie.
        let (ra, _) = self.reveal(3);
        let failed = load_err.is_some() || msg.is_some();
        let note = match (&load_err, &msg) {
            (Some(e), _) => format!("No se pueden usar: {e}"),
            (_, Some(m)) => m.clone(),
            _ => "Son los mismos interruptores que «Preferencia» del GIGABYTE Control Center. Las teclas Fn siguen funcionando.".to_string(),
        };
        let ny = top + 16.0 + 3.0 * step + 18.0;
        let nc = if failed { ERROR } else { SEC }.gamma_multiply(ra * fade);
        let ng = p.layout(note, prop(SMALL + 1.0), nc, inner.width());
        p.galley(pos2(x0, ny - 7.0), ng, nc);
    }
}
