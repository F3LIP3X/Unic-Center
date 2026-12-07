//! Métricas del sistema para el panel (solo lectura, APIs estándar de Windows).
//!
//! * CPU: deltas de GetSystemTimes.
//! * GPU: PDH "\GPU Engine(*)\Utilization Percentage", sumando las instancias "engtype_3D"
//!   por LUID; el LUID se asocia al adaptador con HKLM\SOFTWARE\Microsoft\DirectX\{GUID}
//!   ("Description", "AdapterLuid"). No se usa NVML ni nvidia-smi: despiertan la gráfica
//!   dedicada de su ahorro de energía (Optimus).
//! * RAM: GlobalMemoryStatusEx. Disco: GetDiskFreeSpaceExW("C:\") y PDH PhysicalDisk(_Total).
//! * Red: PDH "\Network Interface(*)\Bytes Received/sec" y "Bytes Sent/sec" (la más activa).
//! * Batería: GetSystemPowerStatus y, para los vatios, IOCTL_BATTERY_QUERY_STATUS.
//! * Tiempo encendido: GetTickCount64.
//!
//! Se muestrea en un hilo propio una vez por segundo, solo mientras el panel lo pide.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

/// Muestras guardadas para las líneas (60 s a 1 Hz).
pub const HISTORY: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Series {
    Cpu,
    Dgpu,
    Igpu,
    Ram,
    DiskRead,
    DiskWrite,
    NetDown,
    NetUp,
    Battery,
}

#[derive(Clone, Default, Debug)]
pub struct Sys {
    /// Cuenta de muestras (para saber cuándo hay una nueva).
    pub seq: u64,
    pub cpu: Option<f32>,
    pub dgpu: Option<f32>,
    pub igpu: Option<f32>,
    pub dgpu_name: Option<String>,
    pub igpu_name: Option<String>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub disk_total: u64,
    pub disk_free: u64,
    /// Bytes por segundo.
    pub disk_read: Option<f64>,
    pub disk_write: Option<f64>,
    pub net_down: Option<f64>,
    pub net_up: Option<f64>,
    pub net_name: Option<String>,
    pub bat_pct: Option<u8>,
    pub ac_online: Option<bool>,
    pub charging: bool,
    /// Vatios (positivo cargando, negativo descargando).
    pub bat_watts: Option<f32>,
    pub uptime_s: u64,
    /// Frecuencia actual del procesador (MHz), como la del Administrador de tareas.
    pub cpu_mhz: Option<f32>,
    /// Reloj de la gráfica dedicada (MHz). Solo se lee si ya está trabajando: preguntarle
    /// estando dormida la despertaría y gastaría batería.
    pub gpu_mhz: Option<u32>,
    pub history: HashMap<Series, VecDeque<f32>>,
}

impl Sys {
    pub fn series(&self, s: Series) -> Option<&VecDeque<f32>> {
        self.history.get(&s)
    }

    fn push(&mut self, s: Series, v: Option<f32>) {
        let q = self.history.entry(s).or_default();
        q.push_back(v.unwrap_or(0.0));
        while q.len() > HISTORY {
            q.pop_front();
        }
    }
}

pub struct Sampler {
    pub want: Arc<AtomicBool>,
    pub data: Arc<Mutex<Sys>>,
}

impl Sampler {
    pub fn start() -> Self {
        let want = Arc::new(AtomicBool::new(true));
        let data = Arc::new(Mutex::new(Sys::default()));
        let (w, d) = (want.clone(), data.clone());
        std::thread::spawn(move || {
            let mut state = State::new();
            loop {
                if w.load(Ordering::Relaxed) {
                    let mut snap = d.lock().map(|g| g.clone()).unwrap_or_default();
                    state.sample(&mut snap);
                    if let Ok(mut g) = d.lock() {
                        *g = snap;
                    }
                    std::thread::sleep(Duration::from_millis(1000));
                } else {
                    // Al ocultarse se cierra PDH; al volver se abre de nuevo.
                    state.pdh = None;
                    state.prev_cpu = None;
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        });
        Sampler { want, data }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

// ------------------------------------------------------------------ PDH

struct Pdh {
    query: isize,
    gpu: isize,
    disk_read: isize,
    disk_write: isize,
    net_down: isize,
    net_up: isize,
    cpu_perf: isize,
    cpu_freq: isize,
    /// La primera recogida no da tasas.
    primed: bool,
}

impl Pdh {
    fn open() -> Option<Self> {
        unsafe {
            let mut q = 0isize;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut q) != 0 {
                return None;
            }
            let add = |path: &str| {
                let mut c = 0isize;
                let w = wide(path);
                if PdhAddEnglishCounterW(q, w.as_ptr(), 0, &mut c) == 0 {
                    c
                } else {
                    0
                }
            };
            let p = Pdh {
                query: q,
                gpu: add("\\GPU Engine(*)\\Utilization Percentage"),
                disk_read: add("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"),
                disk_write: add("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"),
                net_down: add("\\Network Interface(*)\\Bytes Received/sec"),
                net_up: add("\\Network Interface(*)\\Bytes Sent/sec"),
                // Frecuencia real = base × % de rendimiento (lo mismo que el Administrador de tareas).
                cpu_perf: add("\\Processor Information(_Total)\\% Processor Performance"),
                cpu_freq: add("\\Processor Information(_Total)\\Processor Frequency"),
                primed: false,
            };
            PdhCollectQueryData(q);
            Some(p)
        }
    }

    fn collect(&mut self) -> bool {
        let ok = unsafe { PdhCollectQueryData(self.query) } == 0;
        let was = self.primed;
        self.primed = true;
        ok && was
    }

    /// (instancia, valor) de un contador con comodín. Búfer en el montón con el tamaño
    /// que pide la primera llamada.
    fn array(&self, counter: isize) -> Vec<(String, f64)> {
        if counter == 0 {
            return Vec::new();
        }
        unsafe {
            let mut size = 0u32;
            let mut count = 0u32;
            let r = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
            if r != PDH_MORE_DATA || size == 0 {
                return Vec::new();
            }
            // u64 para que el búfer quede alineado a 8 bytes. Si entre las dos llamadas aparecen
            // instancias nuevas (un juego al arrancar crea decenas), se pide de nuevo con más sitio.
            let mut buf;
            let mut items;
            let mut tries = 0;
            loop {
                buf = vec![0u64; (size as usize).div_ceil(8) + 64];
                size = (buf.len() * 8) as u32;
                items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                let r = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items);
                if r == 0 {
                    break;
                }
                tries += 1;
                if r != PDH_MORE_DATA || tries > 3 {
                    return Vec::new();
                }
            }
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count as usize {
                let it = &*items.add(i);
                if it.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA || it.szName.is_null() {
                    continue;
                }
                let mut n = 0;
                while *it.szName.add(n) != 0 {
                    n += 1;
                }
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n));
                out.push((name, it.FmtValue.Anonymous.doubleValue));
            }
            out
        }
    }

    fn single(&self, counter: isize) -> Option<f64> {
        self.array(counter).first().map(|(_, v)| *v)
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// "pid_12116_luid_0x00000000_0x0000d893_phys_0_eng_0_engtype_3d" -> 0xd893
fn luid_low(name: &str) -> Option<u32> {
    let i = name.find("luid_0x")?;
    let rest = &name[i + 7..];
    let j = rest.find("_0x")?;
    let hex: String = rest[j + 3..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u32::from_str_radix(&hex, 16).ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dedicated,
    Integrated,
}

/// LUID (parte baja) -> (tipo, nombre), desde HKLM\SOFTWARE\Microsoft\DirectX\{GUID}.
fn gpu_adapters() -> HashMap<u32, (Kind, String)> {
    let mut map = HashMap::new();
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let Ok(dx) = hklm.open_subkey("SOFTWARE\\Microsoft\\DirectX") else { return map };
    for name in dx.enum_keys().flatten() {
        let Ok(k) = dx.open_subkey(&name) else { continue };
        let Ok(desc) = k.get_value::<String, _>("Description") else { continue };
        let Ok(luid) = k.get_value::<u64, _>("AdapterLuid") else { continue };
        let lower = desc.to_lowercase();
        let kind = if lower.contains("nvidia") || lower.contains("radeon") && !lower.contains("graphics") {
            Kind::Dedicated
        } else if lower.contains("intel") || lower.contains("radeon(tm) graphics") {
            Kind::Integrated
        } else {
            continue; // Microsoft Basic Render y otros
        };
        map.insert(luid as u32, (kind, desc));
    }
    map
}

fn short_gpu_name(desc: &str) -> String {
    desc.replace("NVIDIA ", "")
        .replace("GeForce ", "")
        .replace("Laptop GPU", "")
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("Graphics", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------ NVIDIA

/// nvml.dll del driver de NVIDIA, solo para el reloj. Se abre y se cierra en cada lectura
/// (nvmlInit/nvmlShutdown) para no mantener despierta la gráfica.
struct Nvml {
    lib: Option<libloading::Library>,
}

impl Nvml {
    fn load() -> Self {
        // Ruta absoluta (nunca el nombre suelto, para no cargar una DLL falsa del directorio actual).
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let candidates = [
            format!(r"{root}\System32\nvml.dll"),
            r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll".to_string(),
        ];
        let lib = candidates
            .iter()
            .filter(|p| std::path::Path::new(p).is_file())
            .find_map(|p| unsafe { libloading::Library::new(p).ok() });
        Nvml { lib }
    }

    fn clock(&self) -> Option<u32> {
        type Init = unsafe extern "C" fn() -> i32;
        type ByIndex = unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32;
        type Clock = unsafe extern "C" fn(*mut std::ffi::c_void, i32, *mut u32) -> i32;
        let lib = self.lib.as_ref()?;
        unsafe {
            let init = lib.get::<Init>(b"nvmlInit_v2\0").ok()?;
            let shutdown = lib.get::<Init>(b"nvmlShutdown\0").ok()?;
            let by_index = lib.get::<ByIndex>(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
            let clock = lib.get::<Clock>(b"nvmlDeviceGetClockInfo\0").ok()?;
            if init() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            let mut mhz = 0u32;
            // NVML_CLOCK_GRAPHICS = 0
            let ok = by_index(0, &mut dev) == 0 && clock(dev, 0, &mut mhz) == 0;
            shutdown();
            (ok && mhz > 0).then_some(mhz)
        }
    }
}

// ------------------------------------------------------------------ batería

/// Vatios de la batería (IOCTL_BATTERY_QUERY_STATUS). None si el driver no da el dato.
fn battery_watts() -> Option<f32> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
        SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W,
    };
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Power::{
        BATTERY_STATUS, BATTERY_UNKNOWN_RATE, BATTERY_WAIT_STATUS, GUID_DEVICE_BATTERY,
        IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    unsafe {
        let set = SetupDiGetClassDevsW(&GUID_DEVICE_BATTERY, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set as isize == -1 {
            return None;
        }
        let mut result = None;
        let mut did: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
        did.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &GUID_DEVICE_BATTERY, 0, &mut did) != 0 {
            let mut need = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &did, std::ptr::null_mut(), 0, &mut need, std::ptr::null_mut());
            if need > 0 {
                let mut buf = vec![0u64; (need as usize).div_ceil(8) + 1];
                let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(set, &did, detail, need, std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                    let path = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
                    let h = CreateFileW(
                        path,
                        GENERIC_READ | GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        std::ptr::null_mut(),
                    );
                    if h != INVALID_HANDLE_VALUE {
                        let wait = 0u32;
                        let mut tag = 0u32;
                        let mut ret = 0u32;
                        if DeviceIoControl(h, IOCTL_BATTERY_QUERY_TAG, &wait as *const u32 as _, 4, &mut tag as *mut u32 as _, 4, &mut ret, std::ptr::null_mut()) != 0
                            && tag != 0
                        {
                            let ws = BATTERY_WAIT_STATUS { BatteryTag: tag, Timeout: 0, PowerState: 0, LowCapacity: 0, HighCapacity: 0 };
                            let mut st: BATTERY_STATUS = std::mem::zeroed();
                            if DeviceIoControl(
                                h,
                                IOCTL_BATTERY_QUERY_STATUS,
                                &ws as *const _ as _,
                                std::mem::size_of::<BATTERY_WAIT_STATUS>() as u32,
                                &mut st as *mut _ as _,
                                std::mem::size_of::<BATTERY_STATUS>() as u32,
                                &mut ret,
                                std::ptr::null_mut(),
                            ) != 0
                                && st.Rate != BATTERY_UNKNOWN_RATE as i32
                            {
                                result = Some(st.Rate as f32 / 1000.0);
                            }
                        }
                        CloseHandle(h);
                    }
                }
            }
        }
        SetupDiDestroyDeviceInfoList(set);
        result
    }
}

// ------------------------------------------------------------------ muestreo

struct State {
    pdh: Option<Pdh>,
    prev_cpu: Option<(u64, u64, u64)>,
    adapters: HashMap<u32, (Kind, String)>,
    tick: u64,
    watts: Option<f32>,
    nvml: Option<Nvml>,
}

impl State {
    fn new() -> Self {
        State { pdh: None, prev_cpu: None, adapters: gpu_adapters(), tick: 0, watts: None, nvml: None }
    }

    fn sample(&mut self, s: &mut Sys) {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        use windows_sys::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
        use windows_sys::Win32::System::Threading::GetSystemTimes;

        s.seq += 1;
        self.tick += 1;

        // CPU.
        unsafe {
            let (mut i, mut k, mut u) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
            if GetSystemTimes(&mut i, &mut k, &mut u) != 0 {
                let now = (ft(i), ft(k), ft(u));
                s.cpu = self.prev_cpu.and_then(|(pi, pk, pu)| {
                    let idle = now.0.saturating_sub(pi) as f64;
                    let total = (now.1.saturating_sub(pk) + now.2.saturating_sub(pu)) as f64;
                    (total > 0.0).then(|| ((1.0 - idle / total) * 100.0).clamp(0.0, 100.0) as f32)
                });
                self.prev_cpu = Some(now);
            }
        }

        // RAM.
        unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut m) != 0 {
                s.ram_total = m.ullTotalPhys;
                s.ram_used = m.ullTotalPhys.saturating_sub(m.ullAvailPhys);
            }
        }

        // Disco C:.
        unsafe {
            let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
            let root = wide("C:\\");
            if GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) != 0 {
                s.disk_total = total;
                s.disk_free = free;
            }
        }

        // Batería.
        unsafe {
            let mut p: SYSTEM_POWER_STATUS = std::mem::zeroed();
            if GetSystemPowerStatus(&mut p) != 0 {
                s.bat_pct = (p.BatteryLifePercent <= 100).then_some(p.BatteryLifePercent);
                s.ac_online = match p.ACLineStatus {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
                s.charging = p.BatteryFlag != 255 && p.BatteryFlag & 8 != 0;
            }
        }
        // Los vatios cambian despacio: cada 5 s.
        if self.tick % 5 == 1 {
            self.watts = battery_watts();
        }
        s.bat_watts = self.watts;

        s.uptime_s = unsafe { GetTickCount64() } / 1000;

        // PDH.
        if self.pdh.is_none() {
            self.pdh = Pdh::open();
        }
        if let Some(pdh) = self.pdh.as_mut() {
            if pdh.collect() {
                let mut by_luid: HashMap<u32, f64> = HashMap::new();
                for (name, v) in pdh.array(pdh.gpu) {
                    if name.to_lowercase().contains("engtype_3d") {
                        if let Some(l) = luid_low(&name) {
                            *by_luid.entry(l).or_default() += v;
                        }
                    }
                }
                // Si hay actividad 3D en un LUID que no conocemos (el driver de NVIDIA se reinició
                // o la gráfica se registró después de abrir la app), se vuelve a leer el registro.
                if self.tick % 10 == 0
                    && by_luid.iter().any(|(l, v)| *v > 0.5 && !self.adapters.contains_key(l))
                {
                    self.adapters = gpu_adapters();
                }
                s.dgpu = None;
                s.igpu = None;
                // El registro guarda entradas viejas de la misma gráfica (LUID 0 u otro de un
                // arranque anterior): se ignora el 0 y, si hay varias, cuenta la que más uso tenga.
                for (luid, (kind, desc)) in &self.adapters {
                    if *luid == 0 {
                        continue;
                    }
                    let v = by_luid.get(luid).copied().unwrap_or(0.0).clamp(0.0, 100.0) as f32;
                    let (slot, name) = match kind {
                        Kind::Dedicated => (&mut s.dgpu, &mut s.dgpu_name),
                        Kind::Integrated => (&mut s.igpu, &mut s.igpu_name),
                    };
                    // El nombre va junto al valor máximo: si no, nombre y % podrían ser de gráficas distintas.
                    if slot.is_none_or(|old| v > old) {
                        *slot = Some(v);
                        *name = Some(short_gpu_name(desc));
                    }
                }
                s.cpu_mhz = pdh.single(pdh.cpu_freq).zip(pdh.single(pdh.cpu_perf)).map(|(f, p)| (f * p / 100.0) as f32);
                s.gpu_mhz = if s.dgpu.is_some_and(|v| v >= 1.0) { self.nvml.get_or_insert_with(Nvml::load).clock() } else { None };
                s.disk_read = pdh.single(pdh.disk_read);
                s.disk_write = pdh.single(pdh.disk_write);
                let down = pdh.array(pdh.net_down);
                let up: HashMap<String, f64> = pdh.array(pdh.net_up).into_iter().collect();
                let best = down
                    .iter()
                    .filter(|(n, _)| !n.to_lowercase().contains("loopback"))
                    .map(|(n, d)| (n.clone(), *d, up.get(n).copied().unwrap_or(0.0)))
                    .max_by(|a, b| (a.1 + a.2).total_cmp(&(b.1 + b.2)));
                match best {
                    Some((n, d, u)) => {
                        s.net_down = Some(d);
                        s.net_up = Some(u);
                        s.net_name = Some(n);
                    }
                    None => {
                        s.net_down = None;
                        s.net_up = None;
                    }
                }
            }
        }

        let ram_pct = (s.ram_total > 0).then(|| s.ram_used as f32 / s.ram_total as f32 * 100.0);
        s.push(Series::Cpu, s.cpu);
        s.push(Series::Dgpu, s.dgpu);
        s.push(Series::Igpu, s.igpu);
        s.push(Series::Ram, ram_pct);
        s.push(Series::DiskRead, s.disk_read.map(|v| v as f32));
        s.push(Series::DiskWrite, s.disk_write.map(|v| v as f32));
        s.push(Series::NetDown, s.net_down.map(|v| v as f32));
        s.push(Series::NetUp, s.net_up.map(|v| v as f32));
        s.push(Series::Battery, s.bat_pct.map(|v| v as f32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_luid() {
        assert_eq!(luid_low("pid_12116_luid_0x00000000_0x0000d893_phys_0_eng_0_engtype_3d"), Some(0xd893));
        assert_eq!(luid_low("pid_1_luid_0x00000000_0x0000DCB9_phys_0_eng_5_engtype_Copy"), Some(0xdcb9));
        assert_eq!(luid_low("_Total"), None);
    }

    #[test]
    fn short_names() {
        assert_eq!(short_gpu_name("NVIDIA GeForce RTX 4060 Laptop GPU"), "RTX 4060");
        assert_eq!(short_gpu_name("Intel(R) Iris(R) Xe Graphics"), "Intel Iris Xe");
    }
}

