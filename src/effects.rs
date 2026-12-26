//! Hilo del proceso de fondo: vigila config.json, aplica los ajustes al portátil
//! y anima todos los efectos de luz (teclado de una zona: un color por fotograma).
//!
//! `frame_color` es la misma función que usa la vista previa del panel, así que lo que
//! se ve en el panel es exactamente lo que hace el teclado.

use crate::dchu::{Dchu, FanMode};
use crate::fan::{self, Curves};
use crate::settings::{self, Effect, PowerMode, Settings, Speed};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const TICK: Duration = Duration::from_millis(40); // 25 fotogramas por segundo
/// Efectos suaves (arcoíris, respiración, aurora, fuego, temperatura): ~14 envíos por segundo.
const SMOOTH_TICK: Duration = Duration::from_millis(70);
/// Un hueco mayor que esto en una espera del bucle significa que el equipo estuvo suspendido.
const SLEEP_GAP: Duration = Duration::from_secs(5);
/// Tras reanudar, el firmware puede seguir iniciándose: se reenvía todo otra vez a los 3 s.
const RESUME_REAPPLY: Duration = Duration::from_secs(3);
const WATCH_EVERY: Duration = Duration::from_millis(120);
/// Cada lectura del búfer 12 ocupa ~50 ms de procesador dentro del driver, así que el efecto
/// "temperatura" lee cada 3 s (el color se suaviza entre lecturas).
const TEMP_EVERY: Duration = Duration::from_secs(3);
/// Con las métricas flotantes activadas, cada cuánto se comprueba que siguen abiertas.
const OVERLAY_EVERY: Duration = Duration::from_secs(10);
const OVERLAY_TRIES: u8 = 3;
/// Cada cuánto se mira si la luz nocturna ha cambiado desde Windows.
const NIGHT_EVERY: Duration = Duration::from_secs(2);

/// Milisegundos desde la última tecla o movimiento de ratón (de cualquier programa).
fn idle_ms() -> u32 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if unsafe { GetLastInputInfo(&mut li) } == 0 {
        return 0;
    }
    unsafe { GetTickCount() }.wrapping_sub(li.dwTime)
}

pub fn start(kb: Dchu) {
    thread::spawn(move || run(kb));
}

/// Lo último enviado de ventiladores, energía y batería. Empieza vacío, así que al arrancar
/// se aplica una vez lo que el usuario haya elegido; lo que siga en None nunca se envía.
#[derive(Default)]
struct Applied {
    fan: Option<(FanMode, Option<Curves>)>,
    /// Curva que ha fallado y cuándo volver a intentarla.
    fan_retry: Option<((FanMode, Option<Curves>), Instant)>,
    power: Option<PowerMode>,
    flexi: Option<(bool, u8, u8)>,
    ramp: Option<Ramp>,
    /// Nivel de luz nocturna visto en los ajustes, y cuándo se miró el de Windows.
    warmth: Option<u8>,
    night_check: Option<Instant>,
    overlay: Option<bool>,
    /// Próxima comprobación de la ventanita y veces que se ha vuelto a abrir.
    overlay_check: Option<Instant>,
    overlay_tries: u8,
    /// No reintentar antes de esta hora tras un fallo del límite de carga.
    flexi_retry: Option<Instant>,
}

/// Espera entre reintentos cuando una orden falla.
const RETRY_EVERY: Duration = Duration::from_secs(30);

/// Lo pone la bandeja al volver de suspensión (WM_POWERBROADCAST).
pub static RESUMED: AtomicBool = AtomicBool::new(false);
/// Cuántas veces se ha reanudado (las teclas Fn vuelven a registrarse cada vez).
pub static RESUMES: AtomicU32 = AtomicU32::new(0);

/// Subida a "máximo": cada segundo sube un 10 % un ventilador, alternando procesador y gráfica,
/// hasta el 100 % en los dos. Entonces se pone el modo máximo del portátil.
const RAMP_STEP: u8 = 10;
const RAMP_EVERY: Duration = Duration::from_secs(1);
/// Mínimo del firmware: por debajo no se empieza.
const RAMP_FLOOR: u8 = 28;
/// Con esta temperatura no se espera: directo a máximo.
const RAMP_HOT: u8 = fan::SAFE_TEMP;

struct Ramp {
    /// % de cada ventilador (procesador, gráfica).
    duty: [u8; 2],
    /// Al que le toca subir.
    turn: usize,
    next: Instant,
}

impl Ramp {
    fn new(duty: [u8; 2]) -> Self {
        Ramp { duty, turn: 0, next: Instant::now() }
    }

    fn done(&self) -> bool {
        self.duty == [100, 100]
    }

    /// Sube el ventilador al que le toca (o el otro, si ese ya está al 100 %).
    fn step(&mut self) {
        if self.duty[self.turn] >= 100 {
            self.turn ^= 1;
        }
        let d = &mut self.duty[self.turn];
        *d = d.saturating_add(RAMP_STEP).min(100);
        self.turn ^= 1;
    }
}

/// % al que gira de verdad un ventilador, por sus rpm (medidas en este portátil). El % que da el
/// firmware no sirve: con Fn+1 ya dice 100 antes de que el ventilador haya acelerado.
fn duty_from_rpm(rpm: u32) -> u8 {
    const PTS: [(f32, f32); 5] = [(2300.0, 28.0), (3430.0, 48.0), (4330.0, 68.0), (5000.0, 88.0), (5400.0, 100.0)];
    let r = rpm as f32;
    if r <= PTS[0].0 {
        return RAMP_FLOOR;
    }
    for w in PTS.windows(2) {
        if r <= w[1].0 {
            return (w[0].1 + (w[1].1 - w[0].1) * (r - w[0].0) / (w[1].0 - w[0].0)).round() as u8;
        }
    }
    100
}

/// Los dos al 100 % y modo máximo. La velocidad se manda también a mano: tras Fn+1 el portátil ya
/// se cree en máximo, ignora la orden de modo y se quedaría con la del último paso.
fn full_speed(kb: &Dchu) {
    kb.set_fan_duty(100, 100);
    kb.set_fan_mode(FanMode::Max);
}

/// Empieza la subida desde lo que giran ahora. None si ya están arriba o hace demasiado calor:
/// entonces se pone el máximo directamente.
fn start_ramp(kb: &Dchu) -> Option<Ramp> {
    settings::write_fan_status(None);
    let now = kb.read_monitor();
    let duty = now.map_or([RAMP_FLOOR; 2], |r| [duty_from_rpm(r.cpu_rpm), duty_from_rpm(r.gpu_rpm)]);
    let hot = now.is_some_and(|r| r.cpu_temp.max(r.gpu_temp) >= RAMP_HOT);
    let mut ramp = Ramp::new(duty);
    if hot || duty.iter().all(|d| *d >= 90) || !advance_ramp(kb, &mut ramp) {
        full_speed(kb);
        return None;
    }
    Some(ramp)
}

/// Avanza la subida si toca. Devuelve false cuando ha terminado.
fn advance_ramp(kb: &Dchu, ramp: &mut Ramp) -> bool {
    if Instant::now() < ramp.next {
        return true;
    }
    let hot = kb.read_monitor().is_some_and(|r| r.cpu_temp.max(r.gpu_temp) >= RAMP_HOT);
    ramp.step();
    if hot || ramp.done() {
        full_speed(kb);
        return false;
    }
    kb.set_fan_duty(ramp.duty[0], ramp.duty[1]);
    ramp.next = Instant::now() + RAMP_EVERY;
    true
}

/// Modo de rendimiento automático.
#[derive(Default)]
struct AutoPower {
    watch: crate::game::Watch,
    /// Lo último decidido (modo y juego). None = automático apagado.
    now: Option<(PowerMode, Option<String>)>,
    /// Modo tranquilo al que volver si se apaga sin haber elegido nunca uno a mano.
    rest: Option<PowerMode>,
    started: bool,
}

impl AutoPower {
    /// Modo de energía que toca: el automático o, si está apagado, el elegido a mano.
    fn pick(&mut self, s: &Settings) -> Option<PowerMode> {
        let now = s.power_auto.then(|| {
            let game = self.watch.poll().map(str::to_string);
            let battery = crate::game::on_battery();
            self.rest = Some(crate::game::auto_mode(false, battery));
            (crate::game::auto_mode(game.is_some(), battery), game)
        });
        if now != self.now || !self.started {
            // Aviso al cambiar de modo, pero no al iniciar sesión.
            let mode = |n: &Option<(PowerMode, Option<String>)>| n.as_ref().map(|(m, _)| *m);
            if let Some((m, g)) = now.as_ref().filter(|_| self.started && mode(&now) != mode(&self.now)) {
                let sub = match g {
                    Some(g) => format!("Jugando a {g}"),
                    None if *m == PowerMode::PowerSaving => "Automático · con batería".into(),
                    None => "Automático · uso diario".into(),
                };
                crate::osd::show(crate::osd::Osd { icon: crate::osd::Icon::Power(*m), on: true, title: m.name().into(), sub, level: None });
            }
            self.started = true;
            settings::write_power_status(now.as_ref().map(|(m, g)| (*m, g.as_deref())));
            if let Some((m, g)) = &now {
                settings::log_line(0, &format!("rendimiento automático: {} ({})", m.name(), g.as_deref().unwrap_or("sin juego")));
            }
            if now.is_none() {
                self.watch = Default::default();
            }
            self.now = now;
        }
        self.now.as_ref().map(|(m, _)| *m).or(s.power).or(self.rest)
    }
}

fn apply_hardware(kb: &Dchu, s: &Settings, power: Option<PowerMode>, last: &mut Applied) {
    if crate::dchu::quitting() {
        return;
    }
    // La energía va antes que los ventiladores y, si cambia, se reenvía el modo de ventilador:
    // es lo que hacía FnKey, porque el portátil puede cambiarlo junto con el modo de energía.
    if let Some(p) = power {
        if last.power != Some(p) {
            kb.set_power_mode(p);
            last.power = Some(p);
            last.fan = None;
        }
    }
    if let Some(f) = s.fan {
        // La curva solo cuenta en modo personalizado: arrastrar puntos no cambia nada aquí
        // (el panel solo la guarda al pulsar "aplicar" o al elegir "personalizado").
        let want = (f, (f == FanMode::Custom).then_some(s.fan_curves));
        let waiting = last.fan_retry.is_some_and(|(w, t)| w == want && Instant::now() < t);
        if last.fan != Some(want) && !waiting {
            last.ramp = None; // cualquier cambio cancela una subida en curso
            last.fan_retry = None;
            let mut sent = true;
            if f == FanMode::Custom {
                match kb.set_fan_custom(&s.fan_curves) {
                    Ok(()) => settings::write_fan_status(None),
                    Err(e) => {
                        settings::write_fan_status(Some(&e));
                        last.fan_retry = Some((want, Instant::now() + RETRY_EVERY));
                        sent = false;
                    }
                }
            } else if f == FanMode::Max {
                last.ramp = start_ramp(kb);
            } else {
                kb.set_fan_mode(f);
                settings::write_fan_status(None);
            }
            last.fan = sent.then_some(want);
        } else if let Some(r) = last.ramp.as_mut() {
            if !advance_ramp(kb, r) {
                last.ramp = None;
            }
        }
    }
    if let Some(v) = s.flexicharger() {
        let wait_over = last.flexi_retry.is_none_or(|t| Instant::now() >= t);
        if last.flexi != Some(v) && wait_over {
            if kb.set_flexicharger(v.0, v.1, v.2) {
                last.flexi = Some(v);
                last.flexi_retry = None;
            } else {
                last.flexi_retry = Some(Instant::now() + RETRY_EVERY);
            }
        }
    }
    // Métricas flotantes: se lanzan al activarlas (y al arrancar si estaban activas);
    // la ventanita se cierra sola al desactivarlas.
    if last.overlay != Some(s.overlay) {
        if s.overlay {
            crate::win::open_overlay();
        }
        last.overlay = Some(s.overlay);
        last.overlay_tries = 0;
        last.overlay_check = Some(Instant::now() + OVERLAY_EVERY);
    } else if s.overlay && last.overlay_tries < OVERLAY_TRIES && last.overlay_check.is_some_and(|t| Instant::now() >= t) {
        // Si se apagó y encendió muy seguido, la anterior aún se estaba cerrando y no se abrió otra.
        last.overlay_check = Some(Instant::now() + OVERLAY_EVERY);
        if crate::win::open_overlay() {
            last.overlay_tries += 1;
        }
    }
    sync_night(s.warmth.min(3), last);
}

/// Luz nocturna de Windows. Solo se escribe cuando el usuario elige otro nivel en la app; si la
/// cambia desde Windows (o lo hace su horario), es la app la que se pone al día.
fn sync_night(want: u8, last: &mut Applied) {
    let chosen = match last.warmth {
        // Al arrancar manda lo que tenga Windows, salvo que venga del filtro de la versión anterior.
        None => crate::display::clear_old_filter(),
        Some(prev) => prev != want,
    };
    last.warmth = Some(want);
    if !chosen && last.night_check.is_some_and(|t| t.elapsed() < NIGHT_EVERY) {
        return;
    }
    last.night_check = Some(Instant::now());
    let Some(real) = crate::night::level() else {
        if chosen {
            settings::log_line(0, "luz nocturna: no se puede leer en esta versión de Windows");
        }
        return;
    };
    if real == want {
        return;
    }
    if chosen {
        match crate::night::set(want) {
            Ok(()) => return,
            Err(e) => settings::log_line(0, &e),
        }
    }
    let _ = Settings::update(|s| s.warmth = real);
}

/// Tras reanudar: olvida lo enviado para que se reenvíe todo (ventiladores, energía, batería,
/// luz nocturna) y marca la luz para reaplicar. No toca las métricas flotantes.
fn resume_all(applied: &mut Applied, need_apply: &mut bool) {
    let Applied { overlay, overlay_check, overlay_tries, .. } = *applied;
    *applied = Applied { overlay, overlay_check, overlay_tries, ..Applied::default() };
    *need_apply = true;
}

/// Espera `d` y dice si ha pasado mucho más tiempo del pedido (el equipo estuvo suspendido).
/// Solo mide la espera: una orden lenta al controlador no se confunde con una suspensión.
fn nap(d: Duration) -> bool {
    let (inst, wall) = (Instant::now(), SystemTime::now());
    thread::sleep(d);
    inst.elapsed() > d + SLEEP_GAP || wall.elapsed().unwrap_or_default() > d + SLEEP_GAP
}

fn run(kb: Dchu) {
    let started = Instant::now();
    // La fecha se mira antes de leer: así un cambio entre medias no se pierde.
    let mut mtime = settings::modified();
    let mut settings = Settings::load().unwrap_or_else(|e| {
        settings::log_line(0, &e);
        mtime = None; // se vuelve a intentar en la siguiente vuelta
        Settings::default()
    });
    let mut need_apply = true;
    let mut last_rgb: Option<[u8; 3]> = None;
    let mut last_watch = Instant::now();
    // Al iniciar sesión, la app de Clevo (si sigue instalada) puede pisar el color:
    // volvemos a aplicar a los 5 y a los 20 segundos.
    let mut reapply_at = vec![Duration::from_secs(20), Duration::from_secs(5)];
    let mut applied = Applied::default();
    let mut auto = AutoPower::default();
    // Temperatura del procesador para el efecto "temperatura" (suavizada).
    let mut temp_target: Option<f32> = None;
    let mut temp_smooth: Option<f32> = None;
    let mut last_temp_read: Option<Instant> = None;
    let mut last_frame = Instant::now();
    // Luz apagada por no usar el portátil (vuelve con la primera tecla o movimiento).
    let mut asleep = false;
    let mut prev_rgb: Option<[u8; 3]> = None;
    // Último cambio de la luz (tecla Fn o panel): cuenta como actividad.
    let mut kb_touched: Option<Instant> = None;
    let mut slept = false;
    let mut resume_at: Option<Instant> = None;

    loop {
        if RESUMED.swap(false, Ordering::SeqCst) || slept {
            resume_at = Some(Instant::now() + RESUME_REAPPLY);
            resume_all(&mut applied, &mut need_apply);
        }
        if resume_at.is_some_and(|t| Instant::now() >= t) {
            resume_at = None;
            resume_all(&mut applied, &mut need_apply);
        }
        if last_watch.elapsed() >= WATCH_EVERY {
            last_watch = Instant::now();
            let m = settings::modified();
            if m != mtime {
                // Si no se puede leer, se sigue con lo que había y se reintenta en la próxima vuelta.
                let fresh = Settings::load().ok();
                if fresh.is_some() {
                    mtime = m;
                }
                if let Some(fresh) = fresh.filter(|f| *f != settings) {
                    // La luz solo se vuelve a mandar si cambió algo del teclado.
                    let kb_changed = fresh.effect != settings.effect
                        || fresh.color != settings.color
                        || fresh.speed != settings.speed
                        || fresh.brightness != settings.brightness;
                    settings = fresh;
                    need_apply |= kb_changed;
                    if kb_changed {
                        kb_touched = Some(Instant::now());
                    }
                }
            }
        }
        // Ventiladores, energía y batería: una orden solo cuando cambia lo elegido.
        apply_hardware(&kb, &settings, auto.pick(&settings), &mut applied);

        if reapply_at.last().is_some_and(|d| started.elapsed() >= *d) {
            reapply_at.pop();
            need_apply = true;
        }

        // Apagado por inactividad.
        let idle_limit = settings.kb_idle_min as u32 * 60_000;
        let idle_now = idle_limit > 0 && settings.brightness > 0 && idle_ms() >= idle_limit
            && kb_touched.is_none_or(|t| t.elapsed() >= Duration::from_millis(idle_limit as u64));
        if idle_now && !asleep {
            asleep = true;
            kb.set_brightness(0);
        } else if !idle_now && asleep {
            asleep = false;
            need_apply = true;
        }
        if asleep {
            if need_apply {
                // Tras reanudar, el portátil puede haber encendido la luz por su cuenta.
                kb.set_brightness(0);
            }
            need_apply = false;
            slept = nap(WATCH_EVERY);
            continue;
        }

        if need_apply {
            need_apply = false;
            last_rgb = None;
            // Brillo una vez y después el color (fijo) o los fotogramas (animados).
            kb.set_brightness(settings.brightness_level());
            if settings.effect == Effect::Static {
                let [r, g, b] = settings.color;
                kb.set_color(r, g, b);
            }
        }

        // Con la luz apagada no hay nada que animar ni que leer.
        if settings.brightness == 0 {
            slept = nap(WATCH_EVERY);
            continue;
        }

        if settings.effect == Effect::Temperature {
            if last_temp_read.is_none_or(|t| t.elapsed() >= TEMP_EVERY) {
                last_temp_read = Some(Instant::now());
                if let Some(t) = kb.read_cpu_temp() {
                    temp_target = Some(t as f32);
                }
            }
            let dt = last_frame.elapsed().as_secs_f32();
            if let Some(target) = temp_target {
                temp_smooth = Some(match temp_smooth {
                    Some(s) => smooth_toward(s, target, dt),
                    None => target,
                });
            }
        } else {
            last_temp_read = None;
        }
        last_frame = Instant::now();

        if settings.effect.animated() {
            let t = started.elapsed().as_secs_f64();
            let rgb = frame_color(settings.effect, settings.color, settings.speed, t, temp_smooth);
            // Efectos suaves: cambios de 1-2 niveles no se notan y cada envío es una llamada
            // al controlador, así que se saltan; si el color deja de moverse (igual que el
            // fotograma anterior) se envía siempre, para que el valor final sea exacto.
            let smooth = !matches!(settings.effect, Effect::Heartbeat | Effect::Flash);
            let far = last_rgb.is_none_or(|l| {
                let d = (0..3).map(|i| (l[i] as i16 - rgb[i] as i16).abs()).max().unwrap_or(0);
                d > 2 || !smooth
            });
            let settled = prev_rgb == Some(rgb);
            if last_rgb != Some(rgb) && (far || settled) {
                kb.set_color(rgb[0], rgb[1], rgb[2]);
                last_rgb = Some(rgb);
            }
            prev_rgb = Some(rgb);
            slept = nap(if smooth { SMOOTH_TICK } else { TICK });
        } else {
            slept = nap(WATCH_EVERY);
        }
    }
}

/// Acerca `cur` a `target` con una constante de tiempo de 1,5 s (sin saltos bruscos).
pub fn smooth_toward(cur: f32, target: f32, dt: f32) -> f32 {
    cur + (target - cur) * (1.0 - (-dt / 1.5).exp())
}

// ------------------------------------------------------------------ efectos

/// Fase 0..1 dentro del periodo. En f64: con f32, tras días en marcha el tiempo avanzaba a saltos.
fn phase(t: f64, period: f32) -> f32 {
    (t / period as f64).fract() as f32
}

/// Color del teclado en el instante `t` (segundos). `cpu_temp` solo lo usa "temperatura";
/// sin lectura se queda en un azul tenue.
pub fn frame_color(effect: Effect, color: [u8; 3], speed: Speed, t: f64, cpu_temp: Option<f32>) -> [u8; 3] {
    let tint = |k: f32| color.map(|c| scale(c, k));
    match effect {
        Effect::Static => color,
        Effect::Rainbow => hsv_to_rgb(phase(t, speed.rainbow_period()) * 360.0, 1.0, 1.0),
        Effect::Breathe => tint(breathe(t, speed.breathe_period())),
        Effect::Heartbeat => tint(heartbeat(t, speed.heartbeat_period())),
        Effect::Flash => tint(flash(t, speed.flash_period())),
        Effect::Fire => fire(t),
        Effect::Aurora => aurora(t, speed.aurora_period()),
        Effect::Temperature => match cpu_temp {
            Some(c) => temperature_color(c),
            None => [0, 30, 110],
        },
    }
}

/// Curva de respiración 0.05..1 con forma de coseno.
pub fn breathe(t: f64, period: f32) -> f32 {
    let a = phase(t, period) * std::f32::consts::TAU;
    0.05 + 0.95 * (0.5 - 0.5 * a.cos())
}

/// Pulso con subida corta y caída exponencial; `d` en segundos desde el inicio del pulso.
fn pulse(d: f32, rise: f32, decay: f32) -> f32 {
    if d < 0.0 {
        0.0
    } else if d < rise {
        let x = d / rise;
        x * x * (3.0 - 2.0 * x)
    } else {
        (-(d - rise) / decay).exp()
    }
}

/// Doble latido ("pum-pum") y pausa: 0.06..1.
pub fn heartbeat(t: f64, period: f32) -> f32 {
    let d = phase(t, period) * period;
    let gap = (period * 0.22).clamp(0.16, 0.26);
    let a = pulse(d, 0.05, 0.11);
    let b = 0.75 * pulse(d - gap, 0.05, 0.14);
    0.06 + 0.94 * a.max(b)
}

/// Destello seco con caída rápida (≈90 ms): 0.03..1.
pub fn flash(t: f64, period: f32) -> f32 {
    let d = phase(t, period) * period;
    0.03 + 0.97 * pulse(d, 0.02, 0.09)
}

/// Ruido suave: suma de senos de frecuencias no múltiplos (sin saltos).
fn smooth_noise(t: f64, seed: f64) -> f32 {
    let v = (t * 1.13 + seed).sin() * 0.45
        + (t * 2.71 + seed * 1.7).sin() * 0.3
        + (t * 5.37 + seed * 2.3).sin() * 0.17
        + (t * 9.13 + seed * 3.1).sin() * 0.08;
    (0.5 + 0.5 * v.clamp(-1.0, 1.0)) as f32
}

fn mix(a: [u8; 3], b: [u8; 3], k: f32) -> [u8; 3] {
    let k = k.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * k).round() as u8)
}

fn ramp(stops: &[(f32, [u8; 3])], x: f32) -> [u8; 3] {
    if x <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        if x <= w[1].0 {
            return mix(w[0].1, w[1].1, (x - w[0].0) / (w[1].0 - w[0].0));
        }
    }
    stops[stops.len() - 1].1
}

/// Fuego: tono entre rojo, naranja y amarillo y brillo que parpadea suavemente.
pub fn fire(t: f64) -> [u8; 3] {
    let heat = smooth_noise(t * 1.6, 0.0);
    let flick = smooth_noise(t * 3.2, 4.0);
    let c = ramp(&[(0.0, [255, 24, 0]), (0.55, [255, 90, 0]), (1.0, [255, 170, 20])], heat);
    let k = 0.55 + 0.45 * flick;
    c.map(|v| scale(v, k))
}

/// Aurora: cian -> verde -> azul -> violeta -> cian, con paso suave entre colores.
pub fn aurora(t: f64, period: f32) -> [u8; 3] {
    const C: [[u8; 3]; 4] = [[0, 230, 210], [40, 255, 90], [0, 90, 255], [150, 40, 255]];
    let x = phase(t, period) * 4.0;
    let i = x.floor() as usize % 4;
    let f = x.fract();
    let f = f * f * (3.0 - 2.0 * f);
    let k = 0.8 + 0.2 * smooth_noise(t * 0.5, 7.0);
    mix(C[i], C[(i + 1) % 4], f).map(|v| scale(v, k))
}

/// Azul hasta 45 °C, verde, amarillo y rojo desde 85 °C.
pub fn temperature_color(c: f32) -> [u8; 3] {
    ramp(
        &[(45.0, [0, 80, 255]), (58.0, [0, 255, 70]), (72.0, [255, 210, 0]), (85.0, [255, 0, 0])],
        c,
    )
}

pub fn scale(c: u8, k: f32) -> u8 {
    (c as f32 * k).round().clamp(0.0, 255.0) as u8
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let f = |u: f32| ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [f(r), f(g), f(b)]
}

/// Inverso aproximado: tono (0..360) y saturación de un color.
pub fn rgb_to_hs(rgb: [u8; 3]) -> (f32, f32) {
    let [r, g, b] = rgb.map(|c| c as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, d / max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fans_climb_by_turns() {
        let mut r = Ramp::new([28, 28]);
        let mut seen = vec![];
        while !r.done() {
            r.step();
            seen.push(r.duty);
        }
        assert_eq!(seen[..4], [[38, 28], [38, 38], [48, 38], [48, 48]]);
        assert_eq!((seen.len(), seen[14], seen[15]), (16, [100, 98], [100, 100]));
        // Si uno ya está arriba, sigue solo el otro.
        let mut r = Ramp::new([100, 80]);
        r.step();
        assert_eq!(r.duty, [100, 90]);
        r.step();
        assert!(r.done());
    }

    #[test]
    fn duty_follows_rpm() {
        assert_eq!([0, 2300, 3430, 4330, 5000, 6000].map(duty_from_rpm), [28, 28, 48, 68, 88, 100]);
    }

    /// Tras un mes en marcha los efectos siguen avanzando fotograma a fotograma.
    #[test]
    fn effects_stay_smooth_after_weeks() {
        let month = 30.0 * 86_400.0;
        let period = Speed::Medium.rainbow_period();
        let step = SMOOTH_TICK.as_secs_f64();
        for i in 0..50 {
            let t = month + i as f64 * step;
            let d = (phase(t + step, period) - phase(t, period)).rem_euclid(1.0);
            assert!((d - step as f32 / period).abs() < 1e-4, "salto {d}");
        }
    }
}
