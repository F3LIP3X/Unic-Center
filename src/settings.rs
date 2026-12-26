pub use crate::dchu::{FanMode, PowerMode};
pub use crate::fan::Curves;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::SystemTime;

/// Efectos de luz. Todos los anima la app (teclado de una zona: un color para todo el teclado).
/// Los modos integrados del portátil no funcionan en este modelo y se quitaron; un config.json
/// antiguo con `{"Firmware": ...}` se carga como arcoíris (ver `lenient`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Effect {
    /// Color fijo elegido por el usuario.
    Static,
    /// Arcoíris suave (velocidad ajustable).
    #[default]
    Rainbow,
    /// Respiración del color elegido.
    Breathe,
    /// Doble latido del color elegido.
    Heartbeat,
    /// Destellos cortos del color elegido.
    Flash,
    /// Parpadeo cálido rojo, naranja y amarillo.
    Fire,
    /// Deriva lenta entre cian, verde, azul y violeta.
    Aurora,
    /// El color sigue la temperatura del procesador.
    Temperature,
}

impl Effect {
    pub const ALL: [Effect; 8] = [
        Effect::Static,
        Effect::Rainbow,
        Effect::Breathe,
        Effect::Heartbeat,
        Effect::Flash,
        Effect::Fire,
        Effect::Aurora,
        Effect::Temperature,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Effect::Static => "Fijo",
            Effect::Rainbow => "Arcoíris",
            Effect::Breathe => "Respirar",
            Effect::Heartbeat => "Latido",
            Effect::Flash => "Destello",
            Effect::Fire => "Fuego",
            Effect::Aurora => "Aurora",
            Effect::Temperature => "Temperatura",
        }
    }

    pub fn uses_color(self) -> bool {
        matches!(self, Effect::Static | Effect::Breathe | Effect::Heartbeat | Effect::Flash)
    }

    pub fn uses_speed(self) -> bool {
        matches!(self, Effect::Rainbow | Effect::Breathe | Effect::Heartbeat | Effect::Flash | Effect::Aurora)
    }

    /// Necesita animarse fotograma a fotograma.
    pub fn animated(self) -> bool {
        !matches!(self, Effect::Static)
    }
}

/// Campo tolerante: si el valor guardado ya no existe (p. ej. un efecto integrado de una
/// versión anterior), se usa el valor por defecto y el resto del archivo se conserva.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(v).unwrap_or_default())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Speed {
    Slow,
    #[default]
    Medium,
    Fast,
}

impl Speed {
    pub const ALL: [Speed; 3] = [Speed::Slow, Speed::Medium, Speed::Fast];
    pub fn name(self) -> &'static str {
        match self {
            Speed::Slow => "Lenta",
            Speed::Medium => "Media",
            Speed::Fast => "Rápida",
        }
    }
    pub fn rainbow_period(self) -> f32 {
        match self {
            Speed::Slow => 20.0,
            Speed::Medium => 8.0,
            Speed::Fast => 3.0,
        }
    }
    pub fn breathe_period(self) -> f32 {
        match self {
            Speed::Slow => 6.0,
            Speed::Medium => 3.5,
            Speed::Fast => 1.8,
        }
    }
    /// Segundos entre latidos.
    pub fn heartbeat_period(self) -> f32 {
        match self {
            Speed::Slow => 1.6,
            Speed::Medium => 1.1,
            Speed::Fast => 0.75,
        }
    }
    /// Segundos entre destellos.
    pub fn flash_period(self) -> f32 {
        match self {
            Speed::Slow => 1.6,
            Speed::Medium => 0.9,
            Speed::Fast => 0.5,
        }
    }
    /// Segundos para recorrer los cuatro colores de la aurora.
    pub fn aurora_period(self) -> f32 {
        match self {
            Speed::Slow => 32.0,
            Speed::Medium => 16.0,
            Speed::Fast => 8.0,
        }
    }
}

/// Umbrales de FlexiCharger que devuelve la BIOS de este portátil (registro de InsydeDCHU al
/// abrir la página de Control Center 4.0: inicio 40/50/60/70/80/95, fin 60/70/80/90/100).
pub const CHARGE_START: [u8; 6] = [40, 50, 60, 70, 80, 95];
pub const CHARGE_STOP: [u8; 5] = [60, 70, 80, 90, 100];

/// Las tres opciones de la página FlexiCharger de Control Center 4.0.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BatteryMode {
    /// "Maximum Battery Charge": FlexiCharger apagado, carga hasta el 100 %.
    Full,
    /// "Recommended Battery Charge": carga entre el 70 y el 80 %.
    Recommended,
    /// "Custom Battery Charge": umbrales elegidos.
    Custom,
}

impl BatteryMode {
    pub const ALL: [BatteryMode; 3] = [BatteryMode::Full, BatteryMode::Recommended, BatteryMode::Custom];
    pub fn name(self) -> &'static str {
        match self {
            BatteryMode::Full => "Carga completa",
            BatteryMode::Recommended => "Recomendada",
            BatteryMode::Custom => "Personalizada",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(deserialize_with = "lenient")]
    pub effect: Effect,
    pub color: [u8; 3],
    #[serde(deserialize_with = "lenient")]
    pub speed: Speed,
    /// 0..=4 -> apagado, 25 %, 50 %, 75 %, 100 %
    pub brightness: u8,
    /// None = no tocar (no se envía nada hasta que el usuario elija).
    #[serde(deserialize_with = "lenient")]
    pub fan: Option<FanMode>,
    /// Curva del modo de ventilador personalizado (solo se envía con "aplicar" o al elegirlo).
    #[serde(deserialize_with = "lenient")]
    pub fan_curves: Curves,
    #[serde(deserialize_with = "lenient")]
    pub power: Option<PowerMode>,
    /// Elegir el modo solo: rendimiento al jugar y uno tranquilo el resto del tiempo.
    /// `power` guarda el modo manual, al que se vuelve al desactivarlo.
    pub power_auto: bool,
    #[serde(deserialize_with = "lenient")]
    pub battery: Option<BatteryMode>,
    /// Umbrales del modo personalizado.
    pub charge_start: u8,
    pub charge_stop: u8,
    /// Apagar la luz del teclado tras estos minutos sin tocar teclado ni ratón (0 = nunca).
    pub kb_idle_min: u8,
    /// Filtro cálido de la pantalla: 0 apagado, 1 suave, 2 medio, 3 fuerte.
    pub warmth: u8,
    /// Métricas flotando abajo a la izquierda.
    pub overlay: bool,
    /// Dónde va: 0 arriba izquierda, 1 arriba centro, 2 arriba derecha,
    /// 3 abajo izquierda, 4 abajo centro, 5 abajo derecha, 6 izquierda centro, 7 derecha centro.
    pub overlay_pos: u8,
    /// Qué datos se ven flotando: un bit por `OVERLAY_ITEMS`.
    pub overlay_items: u16,
    /// Mini gráficas de los últimos segundos bajo cada dato.
    pub overlay_graphs: bool,
    /// Datos uno debajo de otro en vez de en fila.
    pub overlay_vertical: bool,
}

/// Datos que puede mostrar la ventanita flotante (el orden es el de los bits de `overlay_items`).
pub const OVERLAY_ITEMS: [&str; 9] = ["Procesador", "Gráfica", "Integrada", "Memoria", "Ventiladores", "Red", "Disco", "Batería", "FPS"];
/// Bit de los FPS en `overlay_items` (se añadió el último; en pantalla va primero).
pub const FPS_BIT: usize = 8;
/// Nombre de cada sitio de `overlay_pos`.
/// 0–2 arriba, 3–5 abajo (izquierda, centro, derecha), 6 y 7 a media altura a la izquierda y a la derecha.
pub const OVERLAY_POS: [&str; 8] = ["Arriba a la izquierda", "Arriba en el centro", "Arriba a la derecha", "Abajo a la izquierda", "Abajo en el centro", "Abajo a la derecha", "Izquierda, en el centro", "Derecha, en el centro"];
/// Procesador, gráfica, memoria y ventiladores.
pub const OVERLAY_DEFAULT: u16 = 0b1_1011;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            effect: Effect::Rainbow,
            color: [255, 255, 255],
            speed: Speed::Medium,
            brightness: 4,
            fan: None,
            fan_curves: Curves::PRESET,
            power: None,
            power_auto: false,
            battery: None,
            charge_start: 60,
            charge_stop: 80,
            kb_idle_min: 0,
            warmth: 0,
            overlay: false,
            overlay_pos: 3,
            overlay_items: OVERLAY_DEFAULT,
            overlay_graphs: false,
            overlay_vertical: false,
        }
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("TecladoRGB").join("config.json")
}

/// Resultado del último envío de la curva (lo escribe el proceso de fondo, lo lee el panel).
pub fn fan_status_path() -> PathBuf {
    path().with_file_name("fan-status.txt")
}

pub fn write_fan_status(msg: Option<&str>) {
    let p = fan_status_path();
    match msg {
        Some(m) => {
            let _ = std::fs::write(p, m);
        }
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn read_fan_status() -> Option<String> {
    std::fs::read_to_string(fan_status_path()).ok().filter(|s| !s.is_empty())
}

/// Lo que hace el modo automático ahora (lo escribe el proceso de fondo, lo lee el panel):
/// el modo en la primera línea y el juego, si hay, en la segunda.
fn power_status_path() -> PathBuf {
    path().with_file_name("power-auto.txt")
}

pub fn write_power_status(now: Option<(PowerMode, Option<&str>)>) {
    let _ = match now {
        Some((m, game)) => std::fs::write(power_status_path(), format!("{m:?}\n{}", game.unwrap_or(""))),
        None => std::fs::remove_file(power_status_path()),
    };
}

pub fn read_power_status() -> Option<(PowerMode, Option<String>)> {
    parse_power_status(&std::fs::read_to_string(power_status_path()).ok()?)
}

fn parse_power_status(text: &str) -> Option<(PowerMode, Option<String>)> {
    let mut lines = text.lines();
    let mode = lines.next()?;
    let mode = PowerMode::ALL.into_iter().find(|m| format!("{m:?}") == mode)?;
    Some((mode, lines.next().filter(|g| !g.is_empty()).map(str::to_string)))
}

pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

/// Apunta una línea en fn.log (compartido con las teclas Fn) para dejar rastro de problemas.
pub fn log_line(code: u32, what: &str) {
    use std::io::Write;
    if cfg!(test) {
        return; // las pruebas no tocan el fn.log real
    }
    let p = path().with_file_name("fn.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 64 * 1024) {
        let _ = std::fs::remove_file(&p);
    }
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{secs} {code} {what}");
    }
}

/// Turno entre procesos para leer, cambiar y guardar config.json sin pisarse (fondo y panel).
struct ConfigLock(*mut std::ffi::c_void);

impl ConfigLock {
    fn take() -> Self {
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let name: Vec<u16> = "Local\\TecladoRGB.cfg".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if !h.is_null() {
                // Si algo se cuelga con él, se sigue igualmente: es mejor que bloquear la app.
                WaitForSingleObject(h, 1000);
            }
            ConfigLock(h)
        }
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

/// Guarda una copia del config.json que no se pudo leer, antes de que un guardado lo pise.
/// Devuelve la ruta de la copia (None si ya estaba copiado o no se pudo).
fn backup_bad(p: &Path, text: &[u8]) -> Option<PathBuf> {
    let bad = p.with_file_name("config.bad.json");
    let target = match std::fs::read(&bad) {
        Ok(old) if old == text => return None, // ya está copiado
        Ok(_) => {
            let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            p.with_file_name(format!("config.{secs}.bad.json"))
        }
        Err(_) => bad,
    };
    std::fs::write(&target, text).ok().map(|_| target)
}

impl Settings {
    /// Deja cada valor dentro de lo que la app sabe usar (un config.json editado o corrupto
    /// no debe causar comportamientos raros).
    pub fn sanitize(&mut self) {
        self.brightness = self.brightness.min(4);
        self.charge_start = self.charge_start.clamp(CHARGE_START[0], CHARGE_START[CHARGE_START.len() - 1]);
        self.charge_stop = self.charge_stop.clamp(CHARGE_STOP[0], CHARGE_STOP[CHARGE_STOP.len() - 1]);
        self.kb_idle_min = self.kb_idle_min.min(240);
        self.warmth = self.warmth.min(3);
        self.overlay_pos = self.overlay_pos.min(7);
        self.overlay_items &= (1u16 << OVERLAY_ITEMS.len()) - 1;
    }

    /// Lee un config.json: si no existe, valores por defecto; si no se entiende, guarda una
    /// copia aparte (config.bad.json) y devuelve los valores por defecto. Si existe pero no se
    /// puede leer (antivirus, copia de seguridad...) devuelve un error: quien llama conserva lo
    /// que tenía y no guarda nada encima.
    pub fn load_from(p: &Path) -> Result<Self, String> {
        let mut tries = 0;
        let raw = loop {
            match std::fs::read(p) {
                Ok(b) => break b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
                Err(e) if tries >= 4 => return Err(format!("No se puede leer config.json: {e}")),
                Err(_) => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20 * tries));
                }
            }
        };
        // Algunos editores añaden una marca BOM al principio.
        let text = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
        Ok(match serde_json::from_slice::<Settings>(text) {
            Ok(mut s) => {
                s.sanitize();
                s
            }
            Err(e) => {
                static WARNED: AtomicBool = AtomicBool::new(false);
                let saved = backup_bad(p, &raw);
                if !WARNED.swap(true, Ordering::Relaxed) {
                    let dest = saved.map(|d| d.display().to_string()).unwrap_or_else(|| "sin copia nueva".into());
                    log_line(0, &format!("config.json ilegible ({e}); copia en {dest}; se usan los valores por defecto"));
                }
                Settings::default()
            }
        })
    }

    pub fn load() -> Result<Self, String> {
        Self::load_from(&path())
    }

    /// Lee, cambia y guarda en un solo turno. Si no se puede leer o guardar no se toca el archivo.
    pub fn update(change: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
        let _turn = ConfigLock::take();
        let mut s = Self::load()?;
        change(&mut s);
        s.save()?;
        Ok(s)
    }

    /// Escribe en un temporal propio de este proceso y lo renombra encima (el fondo, el panel
    /// y la ventanita pueden guardar a la vez). Devuelve false si no se pudo.
    pub fn save_to(&self, p: &Path) -> bool {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(json) = serde_json::to_string_pretty(self) else { return false };
        static N: AtomicU32 = AtomicU32::new(0);
        let tmp = p.with_extension(format!("{}.{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        if std::fs::write(&tmp, json).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        // En Windows el renombrado falla si alguien tiene el archivo abierto un instante.
        for i in 0..6u64 {
            if std::fs::rename(&tmp, p).is_ok() {
                return true;
            }
            if i < 5 {
                std::thread::sleep(std::time::Duration::from_millis(25 * (i + 1)));
            }
        }
        let _ = std::fs::remove_file(&tmp);
        false
    }

    fn save(&self) -> Result<(), String> {
        if self.save_to(&path()) {
            Ok(())
        } else {
            log_line(0, "no pude guardar config.json");
            Err("No se han podido guardar los ajustes (config.json)".into())
        }
    }

    /// (activo, inicio, fin) para FlexiCharger, o None si no hay que tocar la batería
    /// o los umbrales no son de los que ofrece la BIOS.
    pub fn flexicharger(&self) -> Option<(bool, u8, u8)> {
        match self.battery? {
            // Control Center 4.0 manda (0, último inicio de la lista, 100): aquí 95.
            BatteryMode::Full => Some((false, CHARGE_START[CHARGE_START.len() - 1], 100)),
            BatteryMode::Recommended => Some((true, 70, 80)),
            BatteryMode::Custom => {
                let (a, b) = (self.charge_start, self.charge_stop);
                (CHARGE_START.contains(&a) && CHARGE_STOP.contains(&b) && a < b).then_some((true, a, b))
            }
        }
    }

    pub fn brightness_level(&self) -> u8 {
        match self.brightness.min(4) {
            0 => 0,
            1 => 64,
            2 => 128,
            3 => 192,
            _ => 255,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_firmware_effect_loads_as_rainbow() {
        let json = r#"{"effect":{"Firmware":"Wave"},"color":[10,20,30],"speed":"Fast","brightness":2,"fan":"Max","power":"Quiet","battery":"Custom","charge_start":50,"charge_stop":90}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.effect, Effect::Rainbow);
        assert_eq!(s.color, [10, 20, 30]);
        assert_eq!(s.speed, Speed::Fast);
        assert_eq!(s.brightness, 2);
        assert_eq!(s.fan, Some(FanMode::Max));
        assert_eq!(s.power, Some(PowerMode::Quiet));
        assert_eq!(s.battery, Some(BatteryMode::Custom));
        assert_eq!((s.charge_start, s.charge_stop), (50, 90));
        assert_eq!(s.fan_curves, Curves::PRESET);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("unic-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sanitize_clamps() {
        let json = r#"{"brightness":200,"charge_start":3,"charge_stop":255,"kb_idle_min":255,"warmth":9,"overlay_pos":99,"overlay_items":65535}"#;
        let dir = temp_dir("clamp");
        let p = dir.join("config.json");
        std::fs::write(&p, json).unwrap();
        let s = Settings::load_from(&p).unwrap();
        assert_eq!(s.brightness, 4);
        assert_eq!(s.charge_start, 40);
        assert_eq!(s.charge_stop, 100);
        assert_eq!(s.kb_idle_min, 240);
        assert_eq!(s.warmth, 3);
        assert_eq!(s.overlay_pos, 7);
        assert_eq!(s.overlay_items, 0x1FF);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_file_is_backed_up() {
        let dir = temp_dir("bad");
        let p = dir.join("config.json");
        std::fs::write(&p, "{ esto no es json").unwrap();
        assert_eq!(Settings::load_from(&p).unwrap(), Settings::default());
        assert_eq!(std::fs::read_to_string(dir.join("config.bad.json")).unwrap(), "{ esto no es json");
        // Un guardado posterior ya no pierde nada.
        assert!(Settings::default().save_to(&p));
        assert!(std::fs::read_to_string(dir.join("config.bad.json")).is_ok());
        assert_eq!(Settings::load_from(&p).unwrap(), Settings::default());
        // Ningún temporal queda suelto.
        let tmps = std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "tmp")).count();
        assert_eq!(tmps, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_is_default_but_unreadable_is_error() {
        let dir = temp_dir("unreadable");
        assert_eq!(Settings::load_from(&dir.join("no-existe.json")).unwrap(), Settings::default());
        // Una carpeta con ese nombre existe pero no se puede leer como archivo.
        assert!(Settings::load_from(&dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn locked_file_is_error() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp_dir("locked");
        let p = dir.join("config.json");
        assert!(Settings { brightness: 1, ..Settings::default() }.save_to(&p));
        let hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert!(Settings::load_from(&p).is_err());
        drop(hold);
        assert_eq!(Settings::load_from(&p).unwrap().brightness, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bom_and_utf16() {
        let dir = temp_dir("bom");
        let p = dir.join("config.json");
        std::fs::write(&p, b"\xEF\xBB\xBF{\"brightness\":2}").unwrap();
        assert_eq!(Settings::load_from(&p).unwrap().brightness, 2);
        // UTF-16 no se entiende: se guarda una copia antes de usar los valores por defecto.
        let raw: Vec<u8> = "{\"brightness\":2}".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&p, &raw).unwrap();
        assert_eq!(Settings::load_from(&p).unwrap(), Settings::default());
        assert_eq!(std::fs::read(dir.join("config.bad.json")).unwrap(), raw);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn power_status() {
        assert_eq!(parse_power_status("Performance\nFortnite"), Some((PowerMode::Performance, Some("Fortnite".into()))));
        assert_eq!(parse_power_status("PowerSaving\n"), Some((PowerMode::PowerSaving, None)));
        assert_eq!(parse_power_status(""), None);
        // Un config.json de antes no trae el campo: sigue en manual.
        assert!(!serde_json::from_str::<Settings>(r#"{"power":"Quiet"}"#).unwrap().power_auto);
    }

    #[test]
    fn roundtrip() {
        let s = Settings { effect: Effect::Aurora, fan: Some(FanMode::Custom), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
