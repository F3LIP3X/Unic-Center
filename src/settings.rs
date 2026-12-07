pub use crate::dchu::{FanMode, PowerMode};
pub use crate::fan::Curves;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::PathBuf;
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

pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            // Escribir y renombrar para que el fondo nunca lea un archivo a medias.
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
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

    #[test]
    fn roundtrip() {
        let mut s = Settings::default();
        s.effect = Effect::Aurora;
        s.fan = Some(FanMode::Custom);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
