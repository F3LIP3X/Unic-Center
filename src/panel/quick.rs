//! Menú rápido de la bandeja (clic derecho en el icono): una versión mínima del panel con lo que
//! más se toca. Lo abre el proceso de fondo con `--menu <x> <y>` (posición del ratón en píxeles)
//! y se cierra al pulsar fuera, con Esc o al abrir el panel. No queda nada en memoria al cerrarlo.
//!
//! A diferencia del panel, aquí todo se aplica al momento: cada cambio va a config.json y el
//! proceso de fondo lo recoge.

use super::*;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetForegroundWindow, GetWindowRect, SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE,
};

const TITLE: &str = "Unic Center · menú";
/// Medidas en puntos (antes del zoom).
const W: f32 = 340.0;
const H: f32 = 598.0;
const M: f32 = 18.0;
const MENU_ZOOM: f32 = 1.12;
/// Separación con el ratón y con los bordes de la pantalla, en píxeles.
const MARGIN: i32 = 12;
/// Mientras se arrastra el color se guarda como mucho cada tanto (el fondo mira cada 120 ms).
const SAVE_EVERY: Duration = Duration::from_millis(100);

pub fn run(x: i32, y: i32) {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([W * MENU_ZOOM, H * MENU_ZOOM])
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(shot_section().is_none())
            .with_position([-4000.0, 100.0]),
        ..Default::default()
    };
    let _ = eframe::run_native(TITLE, options, Box::new(move |cc| Ok(Box::new(Quick::new(cc, POINT { x, y })))));
}

struct Quick {
    s: Settings,
    cfg_mtime: Option<std::time::SystemTime>,
    last_check: Instant,
    anchor: POINT,
    frames: u32,
    /// Escala con la que se colocó la ventana por última vez.
    placed_scale: f32,
    zoom: f32,
    started: Instant,
    /// Ya ha estado en primer plano: al dejar de estarlo se cierra.
    was_front: bool,
    closing: bool,
    hue: f32,
    /// Color elegido que aún no se ha guardado (se está arrastrando).
    color_dirty: bool,
    last_save: Instant,
    live: Live,
    sampler: Sampler,
    ctl: controls::Worker,
    ctl_state: controls::State,
    ctl_hold: Option<Instant>,
    fan_status: Option<String>,
    /// Modo que tiene puesto el rendimiento automático.
    power_now: Option<PowerMode>,
    err: Option<String>,
    logo: egui::TextureHandle,
}

fn hwnd() -> HWND {
    let title: Vec<u16> = TITLE.encode_utf16().chain(Some(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) }
}

/// Esquina superior izquierda del menú: centrado sobre el ratón, por encima si el icono está en la
/// mitad de abajo y por debajo si no, siempre dentro del área de trabajo.
fn position(anchor: (i32, i32), size: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (l, t, r, b) = work;
    let (w, h) = size;
    let y = if anchor.1 > (t + b) / 2 { anchor.1 - MARGIN - h } else { anchor.1 + MARGIN };
    // max después de min: si no cabe, manda el borde de arriba / izquierda.
    (
        (anchor.0 - w / 2).min(r - MARGIN - w).max(l + MARGIN),
        y.min(b - MARGIN - h).max(t + MARGIN),
    )
}

/// Fila compacta con interruptor. Devuelve true si se ha pulsado.
fn switch(ui: &egui::Ui, id: &str, x0: f32, x1: f32, y: f32, title: &str, on: Option<bool>, a: f32) -> bool {
    let ctx = ui.ctx();
    let p = ui.painter();
    let enabled = on.is_some();
    let resp = clickable(ui, Rect::from_min_max(pos2(x0, y - 14.0), pos2(x1, y + 14.0)), Id::new(("q_sw", id)), enabled);
    let h = ctx.animate_bool_with_time(Id::new(("q_sw_h", id)), enabled && resp.hovered(), 0.16);
    let v = tween(ctx, Id::new(("q_sw_v", id)), if on == Some(true) { 1.0 } else { 0.0 }, 0.28, true);
    let vc = v.clamp(0.0, 1.0);
    let a = if enabled { a } else { a * DISABLED };
    p.text(pos2(x0, y), Align2::LEFT_CENTER, title, prop(SMALL + 2.0), lerp_color(TEXT2, WHITE, h.max(vc)).gamma_multiply(a));
    let tr = Rect::from_center_size(pos2(x1 - 16.0, y), vec2(32.0, 17.0));
    p.rect_filled(tr, cr(8.5), WHITE.gamma_multiply(vc * a));
    p.rect_stroke(tr, cr(8.5), hair(1.0, lerp_color(lerp_color(SEC, TEXT2, h), WHITE, vc).gamma_multiply(a)), StrokeKind::Inside);
    p.circle_filled(pos2(tr.left() + 8.5 + (tr.width() - 17.0) * v, y), KNOB - 1.5, lerp_color(TEXT2, BLACK, vc).gamma_multiply(a));
    enabled && resp.clicked()
}

fn names<const N: usize>(v: [&str; N]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl Quick {
    fn new(cc: &eframe::CreationContext<'_>, anchor: POINT) -> Self {
        load_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.set_zoom_factor(MENU_ZOOM);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut cfg_mtime = settings::modified();
        let mut err = None;
        let s = Settings::load().unwrap_or_else(|e| {
            cfg_mtime = None;
            err = Some(e);
            Settings::default()
        });
        const N: usize = 64;
        let img = egui::ColorImage::from_rgba_unmultiplied([N, N], &crate::logo::rgba(N as u32));
        Quick {
            hue: rgb_to_hs(s.color).0,
            s,
            cfg_mtime,
            last_check: Instant::now(),
            anchor,
            frames: 0,
            placed_scale: 0.0,
            zoom: MENU_ZOOM,
            started: Instant::now(),
            was_front: false,
            closing: false,
            color_dirty: false,
            last_save: Instant::now(),
            live: Live::start(),
            sampler: Sampler::start(),
            ctl: controls::Worker::start(win::exe_dir()),
            ctl_state: Default::default(),
            ctl_hold: None,
            fan_status: settings::read_fan_status(),
            power_now: settings::read_power_status().map(|n| n.0),
            err,
            logo: cc.egui_ctx.load_texture("logo", img, egui::TextureOptions::LINEAR),
        }
    }

    /// Pone la ventana junto al icono y la ajusta a la escala de esa pantalla.
    fn place(&mut self, ctx: &egui::Context) {
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        if self.frames > 3 && (native - self.placed_scale).abs() < 0.01 {
            return;
        }
        self.placed_scale = native;
        let h = hwnd();
        if h.is_null() {
            return;
        }
        unsafe {
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(MonitorFromPoint(self.anchor, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
                return;
            }
            let wk = mi.rcWork;
            // En una pantalla baja o con mucha escala, el menú se encoge para caber entero.
            let room = (wk.bottom - wk.top - 2 * MARGIN) as f32;
            self.zoom = MENU_ZOOM.min(room / (H * native));
            ctx.set_zoom_factor(self.zoom);
            let k = self.zoom * native;
            let size = ((W * k).round() as i32, (H * k).round() as i32);
            let (mut x, y) = position((self.anchor.x, self.anchor.y), size, (wk.left, wk.top, wk.right, wk.bottom));
            if shot_section().is_some() {
                x = -4000;
            }
            SetWindowPos(h, HWND_TOPMOST, x, y, size.0, size.1, SWP_NOACTIVATE);
            // Esquinas redondeadas y borde fino de Windows 11 (en Windows 10 no hace nada).
            let corner = DWMWCP_ROUND;
            DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corner as *const _ as *const _, 4);
            let border: u32 = 0x002E_2E2E;
            DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR as u32, &border as *const _ as *const _, 4);
        }
    }

    /// Como cualquier menú: se cierra al pasar a otra ventana o al pulsar fuera.
    fn lost_focus(&mut self) -> bool {
        if shot_section().is_some() {
            return false;
        }
        let h = hwnd();
        unsafe {
            if GetForegroundWindow() == h {
                self.was_front = true;
                return false;
            }
            if self.was_front {
                return true;
            }
            // Windows puede negar el primer plano: se insiste un momento y, si no hay manera,
            // un clic fuera lo cierra igualmente.
            if self.frames >= 2 && self.started.elapsed() < Duration::from_secs(1) {
                SetForegroundWindow(h);
            }
            let pressed = [VK_LBUTTON, VK_RBUTTON].iter().any(|k| GetAsyncKeyState(*k as i32) < 0);
            let (mut c, mut r): (POINT, RECT) = std::mem::zeroed();
            GetCursorPos(&mut c);
            GetWindowRect(h, &mut r);
            pressed && self.frames > 3 && !(c.x >= r.left && c.x < r.right && c.y >= r.top && c.y < r.bottom)
        }
    }

    /// Cambia un ajuste aquí y en config.json, sin tocar los demás.
    fn set(&mut self, change: impl Fn(&mut Settings)) {
        change(&mut self.s);
        match Settings::update(|cur| change(cur)) {
            Ok(_) => self.err = None,
            Err(e) => {
                self.err = Some(e);
                // Se vuelve a enseñar lo que hay de verdad.
                self.cfg_mtime = None;
            }
        }
    }

    fn flush_color(&mut self) {
        if std::mem::take(&mut self.color_dirty) {
            self.last_save = Instant::now();
            let (color, effect) = (self.s.color, self.s.effect);
            self.set(move |s| {
                s.color = color;
                s.effect = effect;
            });
        }
    }

    /// Un color elegido se tiene que ver: si el efecto no usa color, se pasa a luz fija.
    fn pick(&mut self, color: [u8; 3]) {
        if color == self.s.color && self.s.effect.uses_color() {
            return;
        }
        self.s.color = color;
        if !self.s.effect.uses_color() {
            self.s.effect = Effect::Static;
        }
        self.color_dirty = true;
    }

    /// Recoge lo que cambien las teclas Fn o el panel con el menú abierto.
    fn sync(&mut self) {
        if self.last_check.elapsed() < Duration::from_millis(400) || self.color_dirty {
            return;
        }
        self.last_check = Instant::now();
        self.fan_status = settings::read_fan_status();
        self.power_now = settings::read_power_status().map(|n| n.0);
        let m = settings::modified();
        if m != self.cfg_mtime {
            if let Ok(s) = Settings::load() {
                self.cfg_mtime = m;
                if s.color != self.s.color {
                    self.hue = rgb_to_hs(s.color).0;
                }
                self.s = s;
            }
        }
    }

    fn color_strip(&mut self, ui: &egui::Ui, x0: f32, x1: f32, y: f32, a: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let xs1 = x1 - 30.0;
        let white = pos2(x1 - 9.0, y);
        let n = 72;
        for i in 0..n {
            let (f0, f1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
            let c = rgb(hsv_to_rgb(f0 * 360.0, 1.0, 1.0));
            p.line_segment([pos2(x0 + (xs1 - x0) * f0, y), pos2(x0 + (xs1 - x0) * f1, y)], Stroke::new(3.0 * px(), c.gamma_multiply(a)));
        }
        let strip = ui.interact(Rect::from_min_max(pos2(x0 - 6.0, y - 12.0), pos2(xs1 + 6.0, y + 12.0)), Id::new("q_hue"), Sense::click_and_drag());
        if strip.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if let Some(pos) = strip.interact_pointer_pos().filter(|_| strip.clicked() || strip.dragged()) {
            self.hue = ((pos.x - x0) / (xs1 - x0)).clamp(0.0, 1.0) * 360.0;
            self.pick(hsv_to_rgb(self.hue, 1.0, 1.0));
        }
        let wr = clickable(ui, Rect::from_center_size(white, vec2(24.0, 24.0)), Id::new("q_white"), true);
        let wh = ctx.animate_bool_with_time(Id::new("q_white_h"), wr.hovered(), 0.15);
        p.circle_stroke(white, 8.0, hair(1.0, lerp_color(LINE, SEC, wh).gamma_multiply(a)));
        p.circle_filled(white, 3.4 + wh, WHITE.gamma_multiply(a));
        if wr.clicked() {
            self.pick([255, 255, 255]);
        }
        // El selector solo se ve si el efecto usa el color elegido.
        let on = ctx.animate_bool_with_time(Id::new("q_knob_on"), self.s.effect.uses_color(), 0.25) * a;
        let is_white = rgb_to_hs(self.s.color).1 < 0.05;
        let target = if is_white { white.x } else { x0 + (xs1 - x0) * self.hue / 360.0 };
        let kx = tween(&ctx, Id::new("q_knob"), target, if strip.dragged() { 0.05 } else { 0.28 }, false);
        p.circle_filled(pos2(kx, y), KNOB + 2.0, BLACK.gamma_multiply(on));
        p.circle_stroke(pos2(kx, y), KNOB + 2.0, hair(1.0, WHITE.gamma_multiply(on)));
        p.circle_filled(pos2(kx, y), KNOB - 1.0, rgb(self.s.color).gamma_multiply(on));
        if self.color_dirty && (!strip.dragged() || self.last_save.elapsed() >= SAVE_EVERY) {
            self.flush_color();
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, a: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (x0, x1) = (M, W - M);
        let w = x1 - x0;
        let sys = self.sampler.data.lock().map(|g| g.clone()).unwrap_or_default();
        let reading = self.live.data.lock().ok().and_then(|g| g.reading);

        // Cabecera: logo, nombre y batería (o el error al guardar).
        let y = 28.0;
        let lr = Rect::from_center_size(pos2(x0 + 10.0, y), vec2(20.0, 20.0));
        p.image(self.logo.id(), lr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(a));
        let tr = p.text(pos2(x0 + 30.0, y), Align2::LEFT_CENTER, crate::APP_TITLE, prop(MED), WHITE.gamma_multiply(a));
        let (txt, col) = match (&self.err, sys.bat_pct) {
            (Some(e), _) => (e.clone(), ERROR),
            (None, Some(v)) => {
                let st = if sys.charging { "Cargando" } else if sys.ac_online == Some(true) { "Enchufado" } else { "Batería" };
                (format!("{st} · {v} %"), if sys.charging { OK } else { SEC })
            }
            _ => (String::new(), SEC),
        };
        let txt = elide(&p, &txt, prop(SMALL + 1.0), x1 - tr.right() - GAP);
        p.text(pos2(x1, y), Align2::RIGHT_CENTER, txt, prop(SMALL + 1.0), col.gamma_multiply(a));

        // Temperatura, uso y ventilador de cada chip.
        let cw = (w - 10.0) / 2.0;
        let cards = [
            ("Procesador", reading.map(|r| (r.cpu_temp, r.cpu_rpm)), sys.cpu),
            ("Gráfica", reading.map(|r| (r.gpu_temp, r.gpu_rpm)), sys.dgpu),
        ];
        for (i, (name, val, usage)) in cards.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x0 + i as f32 * (cw + 10.0), 52.0), vec2(cw, 76.0));
            p.rect_stroke(r, cr(12.0), hair(1.0, LINE.gamma_multiply(a)), StrokeKind::Inside);
            let l = r.left() + 14.0;
            spaced(&p, pos2(l, r.top() + 16.0), Align2::LEFT_CENTER, name, SMALL, SEC.gamma_multiply(a));
            let (t, c) = val.map_or(("—".to_string(), SEC), |(t, _)| (t.to_string(), temp_color(t as f32)));
            let tr = p.text(pos2(l - 1.0, r.top() + 39.0), Align2::LEFT_CENTER, t, thin(28.0), c.gamma_multiply(a));
            p.text(pos2(tr.right() + 3.0, r.top() + 34.0), Align2::LEFT_CENTER, "°C", prop(SMALL + 1.0), SEC.gamma_multiply(a));
            let u = usage.map_or("—".to_string(), |u| format!("{u:.0} %"));
            p.text(pos2(r.right() - 14.0, r.top() + 39.0), Align2::RIGHT_CENTER, u, prop(MED), TEXT2.gamma_multiply(a));
            let rpm = val.map_or("Sin lectura".to_string(), |(_, n)| if n == 0 { "Ventilador parado".into() } else { format!("{} rpm", thousands(n)) });
            p.text(pos2(l, r.top() + 62.0), Align2::LEFT_CENTER, rpm, prop(SMALL), SEC.gamma_multiply(a));
        }

        // Rendimiento.
        label(&p, x0, x1, 148.0, "Rendimiento", None, a);
        let n = PowerMode::ALL.map(|m| m.name().to_string());
        let auto = self.s.power_auto;
        if switch(ui, "pwr_auto", x1 - 116.0, x1, 147.0, "Automático", Some(auto), a) {
            self.set(|s| s.power_auto = !auto);
        }
        let now = if auto { self.power_now } else { self.s.power };
        let sel = now.and_then(|m| PowerMode::ALL.iter().position(|x| *x == m));
        let mut picked = Panel::chips(ui, "q_pwr", x0, 162.0, w, 2, &n, sel, a, true);
        // En automático también se puede pulsar el modo que está puesto, para dejarlo fijo.
        if let Some(i) = sel.filter(|_| auto) {
            let cw = (w - 8.0) / 2.0;
            let r = Rect::from_min_size(pos2(x0 + (i % 2) as f32 * (cw + 8.0), 162.0 + (i / 2) as f32 * 38.0), vec2(cw, 30.0));
            if clickable(ui, r, Id::new("q_pwr_fix"), true).clicked() {
                picked = Some(i);
            }
        }
        if let Some(i) = picked {
            self.set(|s| {
                s.power = Some(PowerMode::ALL[i]);
                s.power_auto = false;
            });
        }

        // Ventiladores. La curva personalizada la valida el proceso de fondo; si falla, lo dice aquí.
        let fan_err = self.fan_status.as_ref().filter(|_| self.s.fan == Some(FanMode::Custom));
        let lr = spaced(&p, pos2(x0, 248.0), Align2::LEFT_CENTER, "Ventiladores", SMALL, SEC.gamma_multiply(a));
        if let Some(e) = fan_err {
            let e = elide(&p, e, prop(SMALL), x1 - lr.right() - GAP);
            p.text(pos2(x1, 248.0), Align2::RIGHT_CENTER, e, prop(SMALL), ERROR.gamma_multiply(a));
        }
        let n = FanMode::ALL.map(|m| m.name().to_string());
        let sel = self.s.fan.and_then(|m| FanMode::ALL.iter().position(|x| *x == m));
        if let Some(i) = Panel::chips(ui, "q_fan", x0, 262.0, w, 3, &n, sel, a, true) {
            self.set(|s| s.fan = Some(FanMode::ALL[i]));
        }

        // Teclado: muestra de la luz actual, color, efecto y brillo.
        let lr = spaced(&p, pos2(x0, 312.0), Align2::LEFT_CENTER, "Teclado", SMALL, SEC.gamma_multiply(a));
        let light = frame_color(self.s.effect, self.s.color, self.s.speed, self.started.elapsed().as_secs_f64(), reading.map(|r| r.cpu_temp as f32));
        let k = self.s.brightness.min(4) as f32 / 4.0;
        let bar = Rect::from_min_max(pos2(lr.right() + 12.0, 310.0), pos2(x1, 314.0));
        p.rect_filled(bar, cr(2.0), lerp_color(LINE, rgb(light), if k > 0.0 { 0.35 + 0.65 * k } else { 0.0 }).gamma_multiply(a));
        self.color_strip(ui, x0, x1, 336.0, a);
        let n = Effect::ALL.map(|e| e.name().to_string());
        let sel = Effect::ALL.iter().position(|e| *e == self.s.effect);
        if let Some(i) = Panel::chips(ui, "q_fx", x0, 356.0, w, 4, &n, sel, a, true) {
            self.set(|s| s.effect = Effect::ALL[i]);
        }
        let lx = x0 + 52.0;
        p.text(pos2(x0, 447.0), Align2::LEFT_CENTER, "Brillo", prop(SMALL + 2.0), TEXT2.gamma_multiply(a));
        let sel = Some(self.s.brightness.min(4) as usize);
        if let Some(i) = Panel::chips(ui, "q_bri", lx, 432.0, x1 - lx, 5, &names(["0", "25", "50", "75", "100"]), sel, a, true) {
            self.set(|s| s.brightness = i as u8);
        }

        // Pantalla y extras.
        hline(&p, x0, x1, 474.0, LINE.gamma_multiply(a));
        let st = self.ctl.shared.lock().unwrap_or_else(|e| e.into_inner()).state;
        if self.ctl_hold.is_none_or(|t| t.elapsed() >= Duration::from_millis(1200)) {
            self.ctl_hold = None;
            self.ctl_state = st;
        }
        if switch(ui, "ovl", x0, x1, 494.0, "Métricas flotantes", Some(self.s.overlay), a) {
            let on = !self.s.overlay;
            self.set(|s| s.overlay = on);
        }
        // La orden lleva los tres bloqueos juntos: sin conocer los otros dos no se manda.
        let keys = match (self.ctl_state.fn_lock, self.ctl_state.win_lock, self.ctl_state.swap) {
            (Some(f), Some(w), Some(s)) => Some((f, w, s)),
            _ => None,
        };
        if switch(ui, "win", x0, x1, 522.0, "Bloquear tecla Windows", keys.map(|k| k.1), a) {
            if let Some((fn_lock, win_lock, swap)) = keys {
                self.ctl_state.win_lock = Some(!win_lock);
                self.ctl_hold = Some(Instant::now());
                self.ctl.send(controls::Cmd::Keys { fn_lock, win_lock: !win_lock, swap });
            }
        }

        // Pie.
        hline(&p, x0, x1, 546.0, LINE.gamma_multiply(a));
        for (id, text, align, x) in [("q_open", "Abrir panel", Align2::LEFT_CENTER, x0), ("q_quit", "Salir", Align2::RIGHT_CENTER, x1)] {
            let size = p.layout_no_wrap(text.to_string(), prop(MED), WHITE).size();
            let r = align.anchor_size(pos2(x, 572.0), size).expand2(vec2(8.0, 8.0));
            let resp = clickable(ui, r, Id::new(id), true);
            let h = ctx.animate_bool_with_time(Id::new((id, "h")), resp.hovered(), 0.15);
            p.text(pos2(x, 572.0), align, text, prop(MED), lerp_color(TEXT2, WHITE, h).gamma_multiply(a));
            if resp.clicked() {
                if id == "q_open" {
                    win::open_panel();
                } else {
                    win::quit_background();
                }
                self.closing = true;
            }
        }
    }
}

impl eframe::App for Quick {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        PPP.with(|p| p.set(ctx.pixels_per_point()));
        self.place(ctx);
        self.frames = self.frames.saturating_add(1);
        self.sync();
        if self.lost_focus() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.closing = true;
        }

        let a = ease_out(self.started.elapsed().as_secs_f32() / 0.22);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BLACK))
            .show(ctx, |ui| self.draw(ui, a));

        if self.closing {
            self.flush_color();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let shot = shot_section().is_some();
        if a < 1.0 || self.frames <= 4 || self.color_dirty {
            ctx.request_repaint();
        } else if !self.was_front && !shot {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            let moving = self.s.brightness > 0 && self.s.effect.animated() && self.s.effect != Effect::Temperature;
            ctx.request_repaint_after(Duration::from_millis(if moving { 66 } else { 400 }));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_color();
    }
}

#[cfg(test)]
mod tests {
    use super::position;

    #[test]
    fn menu_stays_on_screen() {
        let work = (0, 0, 1920, 1032);
        let size = (380, 670);
        // Barra abajo: encima del icono y sin salirse por la derecha.
        assert_eq!(position((1700, 960), size, work), (1510, 278));
        assert_eq!(position((1915, 1060), size, work), (1528, 350));
        // Barra arriba.
        assert_eq!(position((1000, 20), size, (0, 48, 1920, 1080)), (810, 60));
        // Segunda pantalla a la izquierda.
        assert_eq!(position((-1919, 1000), size, (-1920, 0, 0, 1032)), (-1908, 318));
        // Pantalla más baja que el menú: manda el borde de arriba.
        assert_eq!(position((500, 580), size, (0, 0, 1024, 600)).1, 12);
    }
}
