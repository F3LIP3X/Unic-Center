//! Acceso al controlador del portátil (EC) mediante InsydeDCHU.dll.
//!
//! Valores del comando 0x67 (mismos que usa el driver tuxedo/clevo de Linux):
//!   color fijo  : 0xF0000000 | B<<16 | R<<8 | G
//!   brillo      : 0xF4000000 | 0..=255
//! Los modos de luz integrados (0x67 con valores fijos) no funcionan en este portátil
//! (dejan un color fijo tenue), así que ya no se usan: todos los efectos los anima la app.
//!
//! Ventiladores, modo de energía y batería: SOLO las órdenes comprobadas en el
//! código descompilado de las apps oficiales de Clevo (FanSpeedSetting 7.87.0.0,
//! Control Center 3.0 7.68.1.0, Control Center 4.0 / FnKey de "Fn hotkeys and OSD"
//! 7.88.1.0) y en el registro "OutLog" que escribe InsydeDCHU.dll en este portátil.
//! Nada de valores "típicos" de otros Clevo.
//!
//!   SetDCHU_Data(0x79, [v0, v1, v2, sub], 4)   orden con subfunción en el byte 3
//!       sub 1  -> modo de ventilador (0 automático, 1 máximo, 6 personalizado)
//!       sub 25 -> modo de energía    (0 silencioso, 1 ahorro, 2 rendimiento, 3 entretenimiento)
//!   SetDCHU_Data(14, tabla[256], 256)                                curva personalizada (fan.rs)
//!   SetDCHU_DataEx(4, [31, on, inicio, fin, 0...], 256, salida[256])  FlexiCharger
//!   GetDCHU_Data_Buffer(12, buf[256])                                 lecturas (rpm, °C)
//!   GetDCHU_Data_Buffer(13, buf[256])                                 punto fijo de la curva
//!   ReadAppSettings(4, 0, 256) / WriteAppSettings(4, 0, 256)          curva guardada (FnKey la reaplica)
//!   WriteAppSettings(4, 5, 1, [modo])  modo de ventilador guardado (FnKey lo vuelve a aplicar)
//!   WriteAppSettings(1, 1, 1, [modo])  modo de energía guardado    (FnKey lo vuelve a aplicar)

use crate::fan::{self, Bases, Curves};
use libloading::{Library, Symbol};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CMD_KB_LEDS: i32 = 0x67;

/// Órdenes de 4 bytes cuyo byte 3 es una subfunción (121 en las apps oficiales).
const CMD_SUB: i32 = 0x79;
const SUB_FAN_MODE: u8 = 1;
const SUB_POWER_MODE: u8 = 25;

/// Paquete con la curva personalizada ("SetWMI Package CMD=14" en el registro).
const CMD_FAN_TABLE: i32 = 14;
const CMD_FAN_DUTY: i32 = 0x68;
const CMD_FAN_DUTY_OFF: i32 = 0x69;

/// Paquetes de lectura/escritura por SetDCHU_DataEx ("WMI_Package_RW cmd=4" en el registro).
const CMD_PACKAGE_RW: i32 = 4;
const PKG_FLEXICHARGER_SET: u8 = 31;
/// Lectura de FlexiCharger: SetDCHU_DataEx(4, [30], 256, salida) -> salida = [activo, inicio, fin].
/// Comprobado en este portátil: tras elegir 60–90 en el panel devuelve [1, 60, 90].
const PKG_FLEXICHARGER_GET: u8 = 30;

/// Búfer de estado de ventiladores y temperaturas.
const BUF_MONITOR: i32 = 12;
/// Búfer con el punto fijo y los valores de fábrica de la curva ("Get WMI 13").
const BUF_FAN_TABLE: i32 = 13;

type SetDchuData = unsafe extern "C" fn(i32, *const u8, i32) -> i32;
type SetDchuDataEx = unsafe extern "C" fn(i32, *const u8, i32, *mut u8) -> i32;
type GetDchuDataBuffer = unsafe extern "C" fn(i32, *mut u8) -> i32;
type WriteAppSettingsFn = unsafe extern "C" fn(i32, i32, i32, *const u8) -> i32;
type ReadAppSettingsFn = unsafe extern "C" fn(i32, i32, i32, *mut u8) -> i32;

/// Una sola llamada a la DLL a la vez dentro del proceso (Control Center 4.0 también serializa).
static EC_LOCK: Mutex<()> = Mutex::new(());

/// Punteros para devolver los ventiladores a automático desde "Salir" o un pánico.
static FAN_RESTORE: OnceLock<(SetDchuData, Option<WriteAppSettingsFn>)> = OnceLock::new();
/// El último modo enviado fue "máximo" o "personalizado".
static FAN_NEEDS_RESTORE: AtomicBool = AtomicBool::new(false);
/// Puede haber una velocidad fija puesta con CMD_FAN_DUTY. Empieza en true por si una ejecución
/// anterior se cerró a la fuerza a mitad de la subida.
static FAN_DIRECT: AtomicBool = AtomicBool::new(true);

/// Quita la velocidad fija (CLEVO_CMD_SET_FANSPEED_AUTO del driver de Linux). Con el cerrojo tomado.
unsafe fn release_direct(set: SetDchuData) {
    if FAN_DIRECT.swap(false, Ordering::SeqCst) {
        set(CMD_FAN_DUTY_OFF, [0x0F, 0, 0, 0].as_ptr(), 4);
    }
}

/// La app se está cerrando: ya se devolvieron los ventiladores a automático y no se manda nada más.
static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// Pide al portátil que avise de las teclas Fn (orden 70 = 0x46 con valor 0; es la misma con la
/// que el driver de Linux para estos Clevo activa los avisos). Antes la dejaba puesta FnKey: sin
/// ella, el driver acepta que escuchemos pero no llega ninguna tecla.
/// Devuelve false si InsydeDCHU.dll aún no está cargada.
pub fn enable_fn_events() -> bool {
    const CMD_EVENTS: i32 = 70;
    let Some(&(set, _)) = FAN_RESTORE.get() else { return false };
    locked(|| unsafe { set(CMD_EVENTS, [0u8; 4].as_ptr(), 4) });
    true
}

/// Manejador (como usize, para poder guardarlo en un static) del mutex con nombre que
/// comparten los procesos de la app (fondo, panel, overlay): el EC solo admite una orden a la vez.
static EC_MUTEX: OnceLock<usize> = OnceLock::new();

fn ec_mutex() -> Option<*mut std::ffi::c_void> {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let h = *EC_MUTEX.get_or_init(|| {
        let name: Vec<u16> = "Local\\TecladoRGB.ec".encode_utf16().chain(Some(0)).collect();
        unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) as usize }
    });
    (h != 0).then_some(h as *mut std::ffi::c_void)
}

/// Toma el mutex entre procesos (espera `ms` como mucho). Devuelve el manejador si lo tiene.
/// WAIT_ABANDONED (otro proceso murió con él) cuenta como tomado.
fn named_acquire(ms: u32) -> Option<*mut std::ffi::c_void> {
    use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let h = ec_mutex()?;
    let r = unsafe { WaitForSingleObject(h, ms) };
    (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then_some(h)
}

fn named_release(h: Option<*mut std::ffi::c_void>) {
    if let Some(h) = h {
        unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(h) };
    }
}

/// Ejecuta una llamada a la DLL con el cerrojo del proceso y el mutex entre procesos.
/// Si el mutex no se consigue en 2 s (algo colgado), sigue sin él para no bloquear la app.
pub(crate) fn locked<R>(f: impl FnOnce() -> R) -> R {
    let _g = EC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let h = named_acquire(2000);
    let r = f();
    named_release(h);
    r
}

/// Valor de 4 bytes en little endian con la subfunción en el byte 3.
/// Igual que el envoltorio `_0003(int cmd, int sub, uint val)` de las tres apps:
/// `array = BitConverter.GetBytes(val); array[3] = sub; SetDCHU_Data(cmd, array, 4)`.
fn sub_bytes(sub: u8, value: u32) -> [u8; 4] {
    let mut b = value.to_le_bytes();
    b[3] = sub;
    b
}

unsafe fn send_sub(set: SetDchuData, sub: u8, value: u32) {
    let b = sub_bytes(sub, value);
    set(CMD_SUB, b.as_ptr(), 4);
}

pub struct Dchu {
    _lib: Library,
    set: SetDchuData,
    set_ex: Option<SetDchuDataEx>,
    get_buf: Option<GetDchuDataBuffer>,
    write_app: Option<WriteAppSettingsFn>,
    read_app: Option<ReadAppSettingsFn>,
}

// La librería solo se usa desde el hilo de efectos (y desde "Salir"/pánico a través de FAN_RESTORE).
unsafe impl Send for Dchu {}

/// Modos de ventilador que muestra FanSpeedSetting en este portátil:
/// RB_FAN_auto -> `_0006_0005._0003(Auto)`, RB_FAN_max -> `(Max)`, Custom -> `(Custom)`;
/// enum `_0006_0005._0003 { Auto = 0, Max = 1, silen, x3, x4, Maxq, Custom = 6, ... }`.
/// Registro de este portátil: "SetWMI CMD=121 SubCMD=1 Data=6 / clevofan^113^Custom".
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum FanMode {
    Auto,
    Max,
    Custom,
}

impl FanMode {
    pub const ALL: [FanMode; 3] = [FanMode::Auto, FanMode::Max, FanMode::Custom];

    fn value(self) -> u8 {
        match self {
            FanMode::Auto => 0,
            FanMode::Max => 1,
            FanMode::Custom => 6,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FanMode::Auto => "Automático",
            FanMode::Max => "Máximo",
            FanMode::Custom => "Personalizado",
        }
    }
}

/// Modos de energía de Control Center 3.0 (`i1lill1iII1I`: RB_Quite, RB_powerSaving,
/// RB_performance, RB_Entertainment) y del menú de FnKey (enum `_0006_0003 { quiet,
/// pwrsaving, performance, entertainment, quiet_plus }`). "quiet_plus" depende de un bit
/// de capacidad y no se ofrece.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum PowerMode {
    Quiet,
    PowerSaving,
    Performance,
    Entertainment,
}

impl PowerMode {
    pub const ALL: [PowerMode; 4] = [
        PowerMode::Quiet,
        PowerMode::PowerSaving,
        PowerMode::Performance,
        PowerMode::Entertainment,
    ];

    fn value(self) -> u8 {
        match self {
            PowerMode::Quiet => 0,
            PowerMode::PowerSaving => 1,
            PowerMode::Performance => 2,
            PowerMode::Entertainment => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PowerMode::Quiet => "Silencioso",
            PowerMode::PowerSaving => "Ahorro",
            PowerMode::Performance => "Rendimiento",
            PowerMode::Entertainment => "Entretenimiento",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PowerMode::Quiet => "Menos ruido, menos potencia",
            PowerMode::PowerSaving => "Más batería, rendimiento contenido",
            PowerMode::Performance => "Toda la potencia, más ruido",
            PowerMode::Entertainment => "Equilibrio para juegos y vídeo",
        }
    }
}

impl Dchu {
    pub fn load(path: &Path) -> Result<Self, String> {
        unsafe {
            let lib = Library::new(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let sym: Symbol<SetDchuData> = lib
                .get(b"SetDCHU_Data\0")
                .map_err(|e| format!("SetDCHU_Data: {e}"))?;
            let set = *sym;
            let set_ex = lib.get::<SetDchuDataEx>(b"SetDCHU_DataEx\0").ok().map(|s| *s);
            let get_buf = lib.get::<GetDchuDataBuffer>(b"GetDCHU_Data_Buffer\0").ok().map(|s| *s);
            let write_app = lib
                .get::<WriteAppSettingsFn>(b"WriteAppSettings\0")
                .ok()
                .map(|s| *s);
            let read_app = lib.get::<ReadAppSettingsFn>(b"ReadAppSettings\0").ok().map(|s| *s);
            // Referencia extra que nunca se libera: los punteros de FAN_RESTORE siguen
            // siendo válidos aunque el hilo de efectos termine.
            if let Ok(keep) = Library::new(path) {
                std::mem::forget(keep);
            }
            let _ = FAN_RESTORE.set((set, write_app));
            Ok(Dchu { _lib: lib, set, set_ex, get_buf, write_app, read_app })
        }
    }

    // ------------------------------------------------------------- teclado

    fn send(&self, value: u32) {
        let bytes = value.to_le_bytes();
        locked(|| unsafe {
            (self.set)(CMD_KB_LEDS, bytes.as_ptr(), 4);
        });
    }

    pub fn set_color(&self, r: u8, g: u8, b: u8) {
        self.send(0xF000_0000 | (b as u32) << 16 | (r as u32) << 8 | g as u32);
    }

    pub fn set_brightness(&self, level: u8) {
        self.send(0xF400_0000 | level as u32);
    }

    // ------------------------------------------------------------- lecturas

    fn read_buffer(&self, id: i32) -> Option<[u8; 256]> {
        let get = self.get_buf?;
        Some(locked(|| unsafe { safe_get_buffer(get, id) }))
    }

    /// Temperatura del procesador (búfer 12, byte 18) para el efecto "temperatura".
    pub fn read_cpu_temp(&self) -> Option<u8> {
        let buf = self.read_buffer(BUF_MONITOR)?;
        parse_monitor(&buf).map(|r| r.cpu_temp)
    }

    // --------------------------------------------------------- ventiladores

    /// Modo de ventilador: SetDCHU_Data(0x79, [modo, 0, 0, 1], 4) y lo guarda en
    /// WriteAppSettings(4, 5, 1, [modo]).
    /// Fuente: FanSpeedSetting `_0006_0005._0003(_0003)` -> `_0002_2002._0003(byte)`
    /// (`_0005_2002._0003(121, 1, (uint)modo)`) + `_0005_2002._0003(4, 5, 1, array)`;
    /// idéntico en Control Center 4.0 `_0003_0003._0003(_0003)` (WriteAppSettings 1029 = 4*256+5).
    /// FnKey (`_0002_2001._0003(int)`) vuelve a enviar el modo guardado en (4,5) al cambiar de
    /// modo de energía, por eso se guarda igual que hace la app oficial.
    /// Registro de este portátil: "DebugFan:SetWMI CMD=121 SubCMD=1 Data=0".
    /// Para "personalizado" usar `set_fan_custom`, que manda antes la curva.
    pub fn set_fan_mode(&self, mode: FanMode) {
        if mode == FanMode::Custom {
            return;
        }
        locked(|| unsafe { self.send_fan_mode(mode) });
    }

    unsafe fn send_fan_mode(&self, mode: FanMode) {
        if quitting() {
            return;
        }
        FAN_NEEDS_RESTORE.store(mode != FanMode::Auto, Ordering::SeqCst);
        // En "máximo" no se quita antes: los ventiladores bajarían un momento.
        if mode != FanMode::Max {
            release_direct(self.set);
        }
        let v = mode.value();
        send_sub(self.set, SUB_FAN_MODE, v as u32);
        if let Some(w) = self.write_app {
            let b = [v, 0, 0, 0];
            w(4, 5, 1, b.as_ptr());
        }
    }

    /// Curva personalizada + modo 6, en el orden de la app oficial:
    /// 1. GetDCHU_Data_Buffer(13): punto fijo (T1, D1) de cada ventilador (`_0002_2002._0006()`).
    /// 2. Comprobación de la curva (fan::validate). Si algo no cuadra no se envía nada.
    /// 3. SetDCHU_Data(14, tabla, 256) (`_0002_2002._000F()`).
    /// 4. ReadAppSettings(4, 0, 256) + WriteAppSettings(4, 0, 256) con la curva (`_0005()`),
    ///    para que FnKey la vuelva a aplicar al arrancar. Si no se puede leer lo guardado,
    ///    no se escribe (no se inventan los demás bytes).
    /// 5. SetDCHU_Data(0x79, [6, 0, 0, 1]) + WriteAppSettings(4, 5, 1, [6]) (`_0006_0005._0003(Custom)`).
    pub fn set_fan_custom(&self, curves: &Curves) -> Result<(), String> {
        let buf = self
            .read_buffer(BUF_FAN_TABLE)
            .ok_or("La DLL no tiene GetDCHU_Data_Buffer")?;
        let bases: Bases = fan::parse_table(&buf)?;
        fan::validate(&bases.cpu, &curves.cpu).map_err(|e| format!("Procesador: {e}"))?;
        fan::validate(&bases.gpu, &curves.gpu).map_err(|e| format!("Gráfica: {e}"))?;
        let table = fan::build_table(&bases, curves);
        locked(|| unsafe {
            if quitting() {
                return;
            }
            FAN_NEEDS_RESTORE.store(true, Ordering::SeqCst);
            release_direct(self.set);
            (self.set)(CMD_FAN_TABLE, table.as_ptr(), 256);
            if let (Some(r), Some(w)) = (self.read_app, self.write_app) {
                let mut raw = vec![0u8; 4096];
                // Solo se escribe si la lectura salió bien (código >= 0 y datos no vacíos):
                // si no, se pisarían con ceros otros ajustes del firmware.
                let ok = r(4, 0, 256, raw.as_mut_ptr()) >= 0 && raw[..256].iter().any(|&b| b != 0);
                if ok {
                    let mut store = [0u8; 256];
                    store.copy_from_slice(&raw[..256]);
                    fan::patch_app_settings(&mut store, &bases, curves, FanMode::Custom.value());
                    w(4, 0, 256, store.as_ptr());
                }
            }
            send_sub(self.set, SUB_FAN_MODE, FanMode::Custom.value() as u32);
            if let Some(w) = self.write_app {
                let b = [FanMode::Custom.value(), 0, 0, 0];
                w(4, 5, 1, b.as_ptr());
            }
        });
        Ok(())
    }

    /// Lectura de rpm, % y temperaturas (búfer 12) desde el proceso de fondo.
    pub fn read_monitor(&self) -> Option<Reading> {
        parse_monitor(&self.read_buffer(BUF_MONITOR)?)
    }

    /// Velocidad fija de cada ventilador en % (procesador, gráfica): SetDCHU_Data(0x68, [cpu, gpu, 0, 0]).
    /// Es la orden del driver de Linux para estos Clevo (CLEVO_CMD_SET_FANSPEED_VALUE), probada en
    /// este portátil el 26/12/2026. Solo se usa unos segundos, en la subida a "máximo": cualquier
    /// cambio de modo posterior la anula con `release_direct`. No guarda nada en AppSettings.
    pub fn set_fan_duty(&self, cpu: u8, gpu: u8) {
        let raw = |p: u8| (p.min(100) as f32 * 2.55).round() as u8;
        locked(|| unsafe {
            if quitting() {
                return;
            }
            FAN_NEEDS_RESTORE.store(true, Ordering::SeqCst);
            FAN_DIRECT.store(true, Ordering::SeqCst);
            (self.set)(CMD_FAN_DUTY, [raw(cpu), raw(gpu), 0, 0].as_ptr(), 4);
        });
    }

    // ------------------------------------------------------ modo de energía

    /// Modo de energía: WriteAppSettings(1, 1, 1, [modo]) y SetDCHU_Data(0x79, [modo, 0, 0, 25], 4).
    /// Fuente: FnKey `_0006_0019._0003(uint)`: `_0003(1, 1, 1, bytes)` (WriteAppSettings) y
    /// `_0003(121, 25, modo)`; para rendimiento envía 2 más los bits 0x40 (ventilador turbo,
    /// AppSettings 1032) y 0x80 (dynamic boost, AppSettings 288), que aquí no se activan, igual
    /// que Control Center 3.0 `i1lill1iII1I` al desactivarlos (`_0003(121, 25, 2u)`).
    /// FnKey al arrancar hace "ChangePowerMode(GetPowerMode())" con el valor guardado en (1,1).
    /// Registro de este portátil: "Fnkey:WMI_Write cmd=121 SubCMD=25 SetData=2" (rendimiento)
    /// y "SetData=3" (entretenimiento).
    pub fn set_power_mode(&self, mode: PowerMode) {
        let v = mode.value();
        locked(|| unsafe {
            if let Some(w) = self.write_app {
                let b = (v as u32).to_le_bytes();
                w(1, 1, 1, b.as_ptr());
            }
            send_sub(self.set, SUB_POWER_MODE, v as u32);
        });
    }

    // -------------------------------------------------------------- batería

    /// FlexiCharger: SetDCHU_DataEx(4, [31, activo, inicio, fin], 256, salida).
    /// Fuente: Control Center 4.0 `l1Ii11l1ii1II._0003(byte, byte, byte)` (página FlexiCharger):
    /// `array[0] = 31; array[1] = estado; array[2] = inicio; array[3] = fin;
    /// _000F_0005._0002._0003(4, array, ref salida)` -> SetDCHU_DataEx(4, array, 256, salida[256]).
    /// Botones: "Maximum Battery Charge" -> (0, mayor inicio, 100); "Recommended" -> (1, 70, 80);
    /// "Custom" -> (1, inicio, fin). Registro: "Set Flexicharger status=0 start=95 stop=100".
    /// El búfer de entrada es de 256 bytes (como Control Center 3.0) porque la DLL recibe 256 de longitud.
    pub fn set_flexicharger(&self, enabled: bool, start: u8, stop: u8) -> bool {
        let Some(ex) = self.set_ex else { return false };
        let mut input = [0u8; 256];
        input[0] = PKG_FLEXICHARGER_SET;
        input[1] = enabled as u8;
        input[2] = start;
        input[3] = stop;
        let mut out = vec![0u8; 4096];
        // La DLL devuelve un código negativo si falla (no hay documentación del valor exacto).
        locked(|| unsafe { ex(CMD_PACKAGE_RW, input.as_ptr(), 256, out.as_mut_ptr()) >= 0 })
    }
}

/// Si el último modo enviado fue "máximo" o "personalizado", vuelve a automático
/// (orden + valor guardado). Se usa desde "Salir" de la bandeja y desde el gancho de pánico.
/// Es lo último que hace el proceso: desde aquí no se manda ninguna otra orden de ventiladores.
/// Devuelve true si ha enviado algo.
pub fn restore_fan_auto() -> bool {
    QUITTING.store(true, Ordering::SeqCst);
    let Some(&(set, write)) = FAN_RESTORE.get() else { return false };
    // Esperar un poco a que termine otra llamada en curso, sin bloquearse para siempre
    // (el hilo que tiene el cerrojo podría ser el que ha entrado en pánico).
    let deadline = Instant::now() + Duration::from_millis(300);
    let guard = loop {
        match EC_LOCK.try_lock() {
            Ok(g) => break Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => break Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(std::sync::TryLockError::WouldBlock) => break None,
        }
    };
    // Mismo mutex entre procesos, con espera corta; si no se consigue, se sigue igualmente.
    let named = named_acquire(300);
    // Se mira con el cerrojo tomado: una orden que estuviera a medias ya ha dejado su marca.
    if !FAN_NEEDS_RESTORE.swap(false, Ordering::SeqCst) {
        named_release(named);
        return false;
    }
    unsafe {
        release_direct(set);
        send_sub(set, SUB_FAN_MODE, FanMode::Auto.value() as u32);
        if let Some(w) = write {
            let b = [FanMode::Auto.value(), 0, 0, 0];
            w(4, 5, 1, b.as_ptr());
        }
    }
    named_release(named);
    drop(guard);
    true
}

// ------------------------------------------------------------------ lecturas

/// Lectura en vivo de ventiladores y temperaturas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub cpu_rpm: u32,
    pub gpu_rpm: u32,
    pub cpu_temp: u8,
    pub gpu_temp: u8,
    /// 0..=255
    pub cpu_duty: u8,
    pub gpu_duty: u8,
}

/// GetDCHU_Data_Buffer(12, buf[256]).
/// Fuente: FanSpeedSetting `_0002_2002._0003()` y Control Center 4.0 (`z-.cs` `_0006()`),
/// que lo consultan con un temporizador mientras la ventana está abierta:
///   periodo ventilador cpu = buf[2]<<8 | buf[3], gpu = buf[4]<<8 | buf[5]
///   rpm = 2 * 60 / (5.565217391304348e-5 * periodo)   (0 si periodo = 0)
///   uso cpu = buf[16], uso gpu = buf[19]  (0..255)
///   temperatura cpu = buf[18], gpu = buf[21]
/// Nota: las apps pasan buf[18] por una conversión que solo cambia el valor para cinco
/// nombres de modelo cifrados; la rama por defecto lo deja igual, que es lo que se usa aquí.
fn parse_monitor(buf: &[u8; 256]) -> Option<Reading> {
    if buf[2..25].iter().all(|&b| b == 0) {
        return None;
    }
    let period = |hi: usize| ((buf[hi] as u32) << 8) | buf[hi + 1] as u32;
    Some(Reading {
        cpu_rpm: rpm(period(2)),
        gpu_rpm: rpm(period(4)),
        cpu_temp: buf[18],
        gpu_temp: buf[21],
        cpu_duty: buf[16],
        gpu_duty: buf[19],
    })
}

/// GetDCHU_Data_Buffer no recibe la longitud: la DLL puede escribir más de 256 bytes.
/// En .NET eso cae en el montón sin hacer ruido; aquí corrompía la pila en las versiones
/// optimizadas. Se le da un búfer holgado en el montón y se devuelven los primeros 256.
unsafe fn safe_get_buffer(get: GetDchuDataBuffer, id: i32) -> [u8; 256] {
    let mut big = vec![0u8; 4096];
    get(id, big.as_mut_ptr());
    let mut out = [0u8; 256];
    out.copy_from_slice(&big[..256]);
    out
}

/// Solo lecturas (proceso del panel): búferes 12 y 13.
pub struct Monitor {
    _lib: Library,
    get: GetDchuDataBuffer,
    ex: Option<SetDchuDataEx>,
}

unsafe impl Send for Monitor {}

impl Monitor {
    pub fn load(path: &Path) -> Result<Self, String> {
        unsafe {
            let lib = Library::new(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let sym: Symbol<GetDchuDataBuffer> = lib
                .get(b"GetDCHU_Data_Buffer\0")
                .map_err(|e| format!("GetDCHU_Data_Buffer: {e}"))?;
            let get = *sym;
            let ex = lib.get::<SetDchuDataEx>(b"SetDCHU_DataEx\0").ok().map(|s| *s);
            Ok(Monitor { _lib: lib, get, ex })
        }
    }

    fn buffer(&self, id: i32) -> [u8; 256] {
        locked(|| unsafe { safe_get_buffer(self.get, id) })
    }

    pub fn read(&self) -> Option<Reading> {
        parse_monitor(&self.buffer(BUF_MONITOR))
    }

    /// Punto fijo y valores de fábrica de la curva (lo mismo que lee FanSpeedSetting al abrirse).
    pub fn fan_bases(&self) -> Result<Bases, String> {
        fan::parse_table(&self.buffer(BUF_FAN_TABLE))
    }

    /// Límite de carga que tiene ahora el portátil: (activo, inicio, fin).
    pub fn flexicharger(&self) -> Option<(bool, u8, u8)> {
        let ex = self.ex?;
        let mut input = [0u8; 256];
        input[0] = PKG_FLEXICHARGER_GET;
        let mut out = vec![0u8; 4096];
        locked(|| unsafe {
            ex(CMD_PACKAGE_RW, input.as_ptr(), 256, out.as_mut_ptr());
        });
        let (on, a, b) = (out[0], out[1], out[2]);
        (on <= 1 && b > 0 && b <= 100 && a < b).then_some((on == 1, a, b))
    }
}

fn rpm(period: u32) -> u32 {
    if period == 0 {
        0
    } else {
        (2.0 * 60.0 / (5.565217391304348e-5 * period as f64)).round() as u32
    }
}
