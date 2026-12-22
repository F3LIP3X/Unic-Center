//! Métricas flotando abajo a la izquierda: ventanita siempre encima, transparente a los clics.
//! La lanza el proceso de fondo (`--overlay`) cuando se activa en Métricas, y se cierra sola
//! cuando se desactiva.

use crate::dchu::{Monitor, Reading};
use crate::metrics::{Sampler, Series, Sys, HISTORY};
use crate::settings::{self, Settings, FPS_BIT};
use crate::win;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Shape};
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowRect, SetLayeredWindowAttributes, SetWindowPos, SystemParametersInfoW, HWND_TOPMOST,
    LWA_ALPHA, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE,
};

const TITLE: &str = "Unic Center · métricas";
const W: f32 = 404.0;
/// Alto sin gráficas y con gráficas.
const H: f32 = 30.0;
const H_GRAPH: f32 = 50.0;

pub fn run() {
    // Si la vez anterior se cerró de golpe, la sesión de FPS pudo quedarse abierta en Windows.
    crate::fps::cleanup();
    // Se desactivó mientras el proceso arrancaba.
    if Settings::load().is_ok_and(|s| !s.overlay) {
        return;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([W, H])
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            .with_active(false)
            .with_position([-2000.0, -2000.0]),
        ..Default::default()
    };
    let _ = eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(Overlay::new(cc)))));
}

struct Overlay {
    sampler: Sampler,
    reading: Arc<Mutex<Option<Reading>>>,
    _stop: Arc<AtomicBool>,
    sys: Sys,
    placed: u32,
    last_check: Instant,
    mtime: Option<std::time::SystemTime>,
    /// Desde cuándo falta el proceso de fondo (se pulsó «Salir» o se está reiniciando).
    bg_gone: Option<Instant>,
    pos: u8,
    items: u16,
    graphs: bool,
    vertical: bool,
    /// Media de los ventiladores (rpm) para su gráfica.
    fan_hist: VecDeque<f32>,
    fan_seq: u64,
    /// Contador de FPS (solo mientras se muestra) y su historia.
    fps: Option<crate::fps::Fps>,
    fps_hist: VecDeque<f32>,
    size: egui::Vec2,
}

impl Overlay {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let reading = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (reading.clone(), stop.clone());
        std::thread::spawn(move || {
            let Ok(mon) = Monitor::load(&win::exe_dir().join("InsydeDCHU.dll")) else { return };
            while !s.load(Ordering::Relaxed) {
                let v = mon.read();
                if let Ok(mut g) = r.lock() {
                    *g = v;
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        });
        // La fecha antes que el contenido: un cambio entre medias se verá en la siguiente vuelta.
        let mut mtime = settings::modified();
        let s = Settings::load().unwrap_or_else(|_| {
            mtime = None;
            Settings { overlay: true, ..Settings::default() }
        });
        Overlay {
            sampler: Sampler::start(),
            reading,
            _stop: stop,
            sys: Sys::default(),
            placed: 0,
            last_check: Instant::now(),
            mtime,
            bg_gone: None,
            pos: s.overlay_pos,
            items: s.overlay_items,
            graphs: s.overlay_graphs,
            vertical: s.overlay_vertical,
            fan_hist: VecDeque::new(),
            fan_seq: 0,
            fps: None,
            fps_hist: VecDeque::new(),
            size: vec2(W, H),
        }
    }

    /// Abajo a la izquierda del área de trabajo (encima de la barra de tareas).
    fn place(&self) {
        unsafe {
            let title: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if hwnd.is_null() {
                return;
            }
            // Al dejar pasar los clics la ventana pasa a ser "layered" y, sin opacidad, no se ve.
            SetLayeredWindowAttributes(hwnd, 0, 235, LWA_ALPHA);
            let mut work: RECT = std::mem::zeroed();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
            let mut wr: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut wr);
            let (w, h) = (wr.right - wr.left, wr.bottom - wr.top);
            let margin = 12;
            // Columna: 0 izquierda, 1 centro, 2 derecha. Fila: 0 arriba, 1 media altura, 2 abajo.
            let (col, row) = match self.pos {
                6 => (0, 1),
                7 => (2, 1),
                p => (p % 3, if p < 3 { 0 } else { 2 }),
            };
            let x = match col {
                0 => work.left + margin,
                1 => (work.left + work.right - w) / 2,
                _ => work.right - w - margin,
            };
            let y = match row {
                0 => work.top + margin,
                1 => (work.top + work.bottom - h) / 2,
                _ => work.bottom - h - margin,
            };
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

impl eframe::App for Overlay {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.03, 0.03, 0.035, 1.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Colocar en las primeras pasadas y de vez en cuando (por si cambia la pantalla).
        if self.placed < 3 || self.last_check.elapsed() >= Duration::from_secs(1) {
            self.place();
            self.placed += 1;
        }
        // Cerrarse cuando se desactiva en el panel.
        if self.last_check.elapsed() >= Duration::from_secs(1) {
            self.last_check = Instant::now();
            // Sin proceso de fondo no hay icono desde el que quitarla: se cierra a los 5 s.
            if win::background_running() {
                self.bg_gone = None;
            } else if self.bg_gone.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            let m = settings::modified();
            // Si no se puede leer ahora, se conserva lo que había y se reintenta.
            if let Some(s) = (m != self.mtime).then(Settings::load).and_then(Result::ok) {
                self.mtime = m;
                if !s.overlay {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                self.pos = s.overlay_pos.min(7);
                self.items = s.overlay_items;
                self.graphs = s.overlay_graphs;
                self.vertical = s.overlay_vertical;
                self.placed = 0;
            }
        }
        if let Ok(g) = self.sampler.data.lock() {
            if g.seq != self.sys.seq {
                self.sys = g.clone();
            }
        }
        let r = self.reading.lock().ok().and_then(|g| *g);

        // FPS: la sesión de Windows solo está abierta mientras se muestran.
        let want_fps = self.items & (1 << FPS_BIT) != 0;
        if want_fps && self.fps.is_none() {
            self.fps = Some(crate::fps::Fps::start());
        } else if !want_fps && self.fps.is_some() {
            self.fps = None;
            self.fps_hist.clear();
        }
        let fps_now = self.fps.as_mut().map(|f| (f.state(), f.read()));

        // Media de ventiladores para su gráfica (una muestra por segundo, como el resto).
        if self.sys.seq != self.fan_seq {
            self.fan_seq = self.sys.seq;
            if let Some((_, v)) = fps_now {
                self.fps_hist.push_back(v.unwrap_or(0.0));
                while self.fps_hist.len() > HISTORY {
                    self.fps_hist.pop_front();
                }
            }
            if let Some(r) = r {
                self.fan_hist.push_back(((r.cpu_rpm + r.gpu_rpm) / 2) as f32);
                while self.fan_hist.len() > HISTORY {
                    self.fan_hist.pop_front();
                }
            }
        }

        let sys = &self.sys;
        let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.0} %"));
        let deg = |v: Option<u8>| v.map_or(String::new(), |v| format!(" · {v} °C"));
        let gb = |b: u64| format!("{:.1}", b as f64 / 1_073_741_824.0).replace('.', ",");
        let rate = |v: Option<f64>| match v {
            None => "—".to_string(),
            Some(b) if b < 1_000_000.0 => format!("{:.0} kB/s", b / 1000.0),
            Some(b) => format!("{:.1} MB/s", b / 1_000_000.0).replace('.', ","),
        };
        let maxof = |a: Series, b: Series, floor: f32| {
            let m = |s| sys.series(s).and_then(|d| d.iter().copied().reduce(f32::max)).unwrap_or(0.0);
            Some(m(a).max(m(b)).max(floor) * 1.15)
        };
        let white = Color32::from_gray(235);
        let blue = Color32::from_rgb(120, 170, 255);
        // (clave, valor, serie, escala, color)
        let fps_txt = match fps_now {
            Some((crate::fps::State::NoPermission, _)) => "sin permiso".to_string(),
            Some((crate::fps::State::Failed(_), _)) => "no disponible".to_string(),
            Some((_, Some(v))) => format!("{v:.0}"),
            _ => "—".to_string(),
        };
        let fps_max = self.fps_hist.iter().copied().fold(60.0, f32::max) * 1.1;
        let all: [(&str, String, Option<&VecDeque<f32>>, Option<f32>, Color32); 9] = [
            ("CPU", format!("{}{}", pct(sys.cpu), deg(r.map(|r| r.cpu_temp))), sys.series(Series::Cpu), Some(100.0), white),
            ("GPU", format!("{}{}", pct(sys.dgpu), deg(r.map(|r| r.gpu_temp))), sys.series(Series::Dgpu), Some(100.0), Color32::from_rgb(118, 214, 120)),
            ("IGPU", pct(sys.igpu), sys.series(Series::Igpu), Some(100.0), blue),
            ("RAM", format!("{} GB", gb(sys.ram_used)), sys.series(Series::Ram), Some(100.0), Color32::from_rgb(200, 150, 255)),
            ("FAN", r.map_or("—".into(), |r| format!("{} rpm", (r.cpu_rpm + r.gpu_rpm) / 2)), Some(&self.fan_hist), Some(6000.0), Color32::from_rgb(255, 196, 90)),
            ("RED", format!("↓ {}", rate(sys.net_down)), sys.series(Series::NetDown), maxof(Series::NetDown, Series::NetUp, 1000.0), blue),
            ("DISCO", rate(sys.disk_read.zip(sys.disk_write).map(|(a, b)| a + b)), sys.series(Series::DiskRead), maxof(Series::DiskRead, Series::DiskWrite, 100_000.0), white),
            ("BAT", sys.bat_pct.map_or("—".into(), |v| format!("{v} %")), sys.series(Series::Battery), Some(100.0), Color32::from_rgb(118, 214, 120)),
            ("FPS", fps_txt, Some(&self.fps_hist), Some(fps_max), Color32::from_rgb(255, 120, 105)),
        ];
        // Los FPS van primero.
        let mut shown: Vec<_> = all.into_iter().enumerate().filter(|(i, _)| self.items & (1 << i) != 0).map(|(_, x)| x).collect();
        if want_fps {
            let f = shown.pop().unwrap();
            shown.insert(0, f);
        }
        if shown.is_empty() {
            shown.push(("", "Unic Center".into(), None, None, white));
        }

        // Medir para ajustar el ancho de la ventana al contenido.
        let key_f = FontId::proportional(10.5);
        let val_f = FontId::proportional(12.5);
        let graphs = self.graphs;
        let h = if graphs { H_GRAPH } else { H };
        let widths: Vec<(f32, f32)> = ctx.fonts(|f| {
            shown
                .iter()
                .map(|(k, v, ..)| {
                    let kw = if k.is_empty() { 0.0 } else { f.layout_no_wrap(k.to_string(), key_f.clone(), white).size().x + 5.0 };
                    let vw = f.layout_no_wrap(v.clone(), val_f.clone(), white).size().x;
                    (kw, vw)
                })
                .collect()
        });
        let cell_w: Vec<f32> = widths.iter().map(|(k, v)| if graphs { (k + v).max(78.0) } else { k + v }).collect();
        let vertical = self.vertical;
        // En vertical: una fila por dato, clave a la izquierda y valor a la derecha.
        let key_col = widths.iter().map(|(k, _)| *k).fold(0.0, f32::max);
        let val_col = widths.iter().map(|(_, v)| *v).fold(0.0, f32::max);
        let row_h = if graphs { 40.0 } else { 22.0 };
        let want = if vertical {
            let w = (12.0 + key_col + 10.0 + val_col + 12.0).max(if graphs { 132.0 } else { 0.0 });
            vec2(w.ceil(), 8.0 + row_h * shown.len() as f32 + 4.0)
        } else {
            let total = 12.0 + cell_w.iter().sum::<f32>() + 14.0 * (cell_w.len() as f32 - 1.0) + 12.0;
            vec2(total.ceil(), h)
        };
        if (want - self.size).length() > 0.5 {
            self.size = want;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
            self.placed = 0;
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let p = ui.painter();
            let full = Rect::from_min_size(pos2(0.0, 0.0), self.size);
            p.rect_stroke(full.shrink(0.5), CornerRadius::ZERO, (1.0, Color32::from_white_alpha(30)), egui::StrokeKind::Inside);
            if vertical {
                let (x0, x1) = (12.0, self.size.x - 12.0);
                for (i, (k, v, data, max, col)) in shown.iter().enumerate() {
                    let top = 6.0 + i as f32 * row_h;
                    if i > 0 {
                        p.line_segment([pos2(x0, top), pos2(x1, top)], (1.0, Color32::from_white_alpha(28)));
                    }
                    let y = top + 11.0;
                    p.text(pos2(x0, y), Align2::LEFT_CENTER, *k, key_f.clone(), if graphs { col.gamma_multiply(0.8) } else { Color32::from_gray(140) });
                    p.text(pos2(x1, y), Align2::RIGHT_CENTER, v, val_f.clone(), Color32::from_gray(240));
                    if graphs && !k.is_empty() {
                        spark(p, Rect::from_min_max(pos2(x0, top + 21.0), pos2(x1, top + row_h - 5.0)), *data, *max, *col);
                    }
                }
                return;
            }
            let mut x = 12.0;
            let y = if graphs { 15.0 } else { h / 2.0 };
            for (i, ((k, v, data, max, col), w)) in shown.iter().zip(&cell_w).enumerate() {
                if i > 0 {
                    p.line_segment([pos2(x - 7.0, 9.0), pos2(x - 7.0, h - 9.0)], (1.0, Color32::from_white_alpha(40)));
                }
                let kr = p.text(pos2(x, y), Align2::LEFT_CENTER, *k, key_f.clone(), if graphs { col.gamma_multiply(0.8) } else { Color32::from_gray(140) });
                let vx = if k.is_empty() { x } else { kr.right() + 5.0 };
                p.text(pos2(vx, y), Align2::LEFT_CENTER, v, val_f.clone(), Color32::from_gray(240));
                if graphs && !k.is_empty() {
                    let g = Rect::from_min_max(pos2(x, 26.0), pos2(x + w, h - 8.0));
                    spark(p, g, *data, *max, *col);
                }
                x += w + 14.0;
            }
        });
        ctx.request_repaint_after(Duration::from_millis(1000));
    }
}

/// Línea de los últimos segundos (escala fija `max`, o automática si es None).
fn spark(p: &egui::Painter, r: Rect, data: Option<&VecDeque<f32>>, max: Option<f32>, col: Color32) {
    p.line_segment([pos2(r.left(), r.bottom()), pos2(r.right(), r.bottom())], (1.0, Color32::from_white_alpha(28)));
    let Some(d) = data else { return };
    if d.len() < 2 {
        return;
    }
    let hi = max.unwrap_or_else(|| d.iter().copied().fold(1.0, f32::max) * 1.15).max(1e-3);
    let step = r.width() / (HISTORY as f32 - 1.0);
    let x0 = r.right() - step * (d.len() as f32 - 1.0);
    let pts: Vec<Pos2> = d
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(x0 + i as f32 * step, r.bottom() - (v / hi).clamp(0.0, 1.0) * r.height()))
        .collect();
    for w in pts.windows(2) {
        let q = [w[0], w[1], pos2(w[1].x, r.bottom()), pos2(w[0].x, r.bottom())];
        p.add(Shape::convex_polygon(q.to_vec(), col.gamma_multiply(0.14), egui::Stroke::NONE));
    }
    p.add(Shape::line(pts, (1.2, col)));
}
