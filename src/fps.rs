//! FPS de la ventana en primer plano, como PresentMon: se escucha en tiempo real (ETW) el evento
//! «Present» que Windows emite por cada imagen que un juego presenta (DXGI para Direct3D 10/11/12
//! y D3D9). No se inyecta nada en el juego, así que no molesta al anticheat.
//!
//! Abrir una sesión ETW necesita administrador o pertenecer al grupo «Usuarios del registro de
//! rendimiento» (S-1-5-32-559). La app lo pide una vez (`allow()`), y vale tras cerrar sesión.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SUCCESS};
use windows_sys::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW, CONTROLTRACE_HANDLE,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
    EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, WNODE_FLAG_TRACED_GUID,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const SESSION: &str = "UnicCenterFps";

/// Microsoft-Windows-DXGI: evento 42 = Present (inicio), 55 = PresentMultiplaneOverlay.
const DXGI: GUID = GUID::from_u128(0xCA11C036_0102_4A2D_A6AD_F03CFED5D3C9);
/// Microsoft-Windows-D3D9: evento 1 = Present (inicio).
const D3D9: GUID = GUID::from_u128(0x783ACA0A_790E_4D7F_8451_AA850511C6B9);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Starting,
    Running,
    /// Falta el permiso (grupo de registro de rendimiento).
    NoPermission,
    Failed(u32),
}

/// Imágenes de un proceso: cuántas y las horas (unidades de 100 ns) de la primera y la última.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Presents {
    n: u32,
    first: i64,
    last: i64,
}

impl Presents {
    fn add(&mut self, t: i64) {
        self.n += 1;
        self.first = self.first.min(t);
        self.last = self.last.max(t);
    }

    /// FPS según las horas de los propios eventos: Windows los entrega a tandas, así que contar
    /// los que llegan en cada segundo daba saltos. La última imagen abre la cuenta siguiente.
    fn take(&mut self) -> Option<f32> {
        if self.n < 2 || self.last <= self.first {
            return None;
        }
        let fps = (self.n - 1) as f64 * 1e7 / (self.last - self.first) as f64;
        *self = Presents { n: 1, first: self.last, last: self.last };
        Some(fps as f32)
    }
}

/// Presentaciones por proceso desde la última lectura.
fn counts() -> &'static Mutex<HashMap<u32, Presents>> {
    static C: OnceLock<Mutex<HashMap<u32, Presents>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

static EVENTS: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
    let h = &(*rec).EventHeader;
    let id = h.EventDescriptor.Id;
    let p = h.ProviderId;
    let present = (eq(&p, &DXGI) && (id == 42 || id == 55)) || (eq(&p, &D3D9) && id == 1);
    if present {
        EVENTS.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut c) = counts().lock() {
            let t = h.TimeStamp;
            c.entry(h.ProcessId).and_modify(|p| p.add(t)).or_insert(Presents { n: 1, first: t, last: t });
        }
    }
}

fn eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Propiedades de la sesión con el nombre detrás (como pide la API).
fn props() -> Vec<u64> {
    let name = wide(SESSION);
    let base = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = base + name.len() * 2 + 2;
    let mut buf = vec![0u64; total.div_ceil(8)];
    unsafe {
        let p = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        (*p).Wnode.BufferSize = total as u32;
        (*p).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*p).Wnode.ClientContext = 1; // QPC
        (*p).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*p).FlushTimer = 1;
        (*p).LoggerNameOffset = base as u32;
    }
    buf
}

/// Cierra la sesión que haya podido dejar abierta un proceso anterior.
pub fn cleanup() {
    stop_session();
}

fn stop_session() {
    let name = wide(SESSION);
    let mut p = props();
    unsafe {
        ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, name.as_ptr(), p.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES, EVENT_TRACE_CONTROL_STOP);
    }
}

pub struct Fps {
    pub state: Arc<Mutex<State>>,
    last: Instant,
    value: Option<f32>,
    /// Última vez que hubo un dato y de qué proceso.
    seen: Instant,
    pid: u32,
}

impl Fps {
    /// Abre la sesión en un hilo propio (ProcessTrace bloquea).
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(State::Starting));
        let st = state.clone();
        std::thread::spawn(move || {
            let set = |s: State| {
                if let Ok(mut g) = st.lock() {
                    *g = s;
                }
            };
            unsafe {
                let name = wide(SESSION);
                let mut handle: CONTROLTRACE_HANDLE = CONTROLTRACE_HANDLE { Value: 0 };
                let mut p = props();
                let mut r = StartTraceW(&mut handle, name.as_ptr(), p.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES);
                if r == ERROR_ALREADY_EXISTS {
                    // Quedó abierta de una vez anterior (la app se cerró de golpe).
                    stop_session();
                    p = props();
                    r = StartTraceW(&mut handle, name.as_ptr(), p.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES);
                }
                if r != ERROR_SUCCESS {
                    set(if r == ERROR_ACCESS_DENIED { State::NoPermission } else { State::Failed(r) });
                    return;
                }
                let on = [DXGI, D3D9].map(|g| EnableTraceEx2(handle, &g, EVENT_CONTROL_CODE_ENABLE_PROVIDER, 4, 0, 0, 0, std::ptr::null()));
                if on.iter().all(|r| *r != ERROR_SUCCESS) {
                    stop_session();
                    set(State::Failed(on[0]));
                    return;
                }
                let mut log: EVENT_TRACE_LOGFILEW = std::mem::zeroed();
                let mut lname = wide(SESSION);
                log.LoggerName = lname.as_mut_ptr();
                log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
                log.Anonymous2.EventRecordCallback = Some(on_event);
                let th = OpenTraceW(&mut log);
                if th.Value == u64::MAX {
                    stop_session();
                    set(State::Failed(1));
                    return;
                }
                set(State::Running);
                // Solo vuelve cuando se cierra la sesión: al soltar `Fps` (nadie mira ya el estado)
                // o porque la ha cerrado otro programa.
                let r = ProcessTrace(&th, 1, std::ptr::null(), std::ptr::null());
                CloseTrace(th);
                set(State::Failed(r));
            }
        });
        Fps { state, last: Instant::now(), value: None, seen: Instant::now(), pid: 0 }
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|g| *g).unwrap_or(State::Failed(0))
    }

    /// FPS de la ventana en primer plano (se recalcula cada segundo). None si no presenta imágenes.
    pub fn read(&mut self) -> Option<f32> {
        if self.last.elapsed() >= Duration::from_millis(1000) {
            self.last = Instant::now();
            let pid = unsafe {
                let mut pid = 0u32;
                GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
                pid
            };
            let fps = counts().lock().ok().and_then(|mut c| {
                c.retain(|p, _| *p == pid); // solo interesa la ventana en primer plano
                c.get_mut(&pid).and_then(Presents::take)
            });
            if pid != self.pid {
                self.pid = pid;
                self.value = None;
            }
            if fps.is_some() {
                self.value = fps;
                self.seen = Instant::now();
            } else if self.seen.elapsed() >= Duration::from_millis(2500) {
                self.value = None; // ya no presenta imágenes (no es solo una tanda que tarda)
            }
        }
        self.value
    }
}

impl Drop for Fps {
    fn drop(&mut self) {
        stop_session();
    }
}

/// Mete al usuario en «Usuarios del registro de rendimiento»: abre esta misma app como
/// administrador (`--grant-fps`, un aviso de Windows) y espera a que termine. Bloquea: llamar
/// desde un hilo. El permiso vale al volver a iniciar sesión.
pub fn allow() -> Result<(), String> {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // El SID de quien lo pide: si el aviso se acepta con otra cuenta, el permiso es para esta.
    let sid = my_sid().ok_or("No se pudo identificar tu usuario de Windows")?;
    let (verb, file, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&format!("--grant-fps {sid}")));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = args.as_ptr();
        info.nShow = SW_HIDE;
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return Err("Has cancelado el aviso de Windows".into());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        windows_sys::Win32::Foundation::CloseHandle(info.hProcess);
        if code == 0 {
            Ok(())
        } else {
            Err(format!("Windows no dejó añadir el permiso (error {code})"))
        }
    }
}

/// SID (texto) del usuario de este proceso.
fn my_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as *mut _, (buf.len() * 8) as u32, &mut len) != 0;
        windows_sys::Win32::Foundation::CloseHandle(tok);
        if !ok {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return None;
        }
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        LocalFree(text as *mut _);
        Some(s)
    }
}

/// Lo que hace el proceso elevado: añade ese usuario (SID) al grupo S-1-5-32-559.
/// Devuelve 0 si quedó dentro (también si ya lo estaba).
pub fn grant(sid: &str) -> u32 {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::NetworkManagement::NetManagement::{NetLocalGroupAddMembers, LOCALGROUP_MEMBERS_INFO_0};
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    const ERROR_MEMBER_IN_ALIAS: u32 = 1378;
    unsafe {
        let Some(group) = group_name() else { return 2 };
        let mut psid = std::ptr::null_mut();
        if ConvertStringSidToSidW(wide(sid).as_ptr(), &mut psid) == 0 {
            return 3;
        }
        let member = LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid: psid };
        let g = wide(&group);
        let r = NetLocalGroupAddMembers(std::ptr::null(), g.as_ptr(), 0, &member as *const _ as *const u8, 1);
        LocalFree(psid as *mut _);
        if r == 0 || r == ERROR_MEMBER_IN_ALIAS {
            0
        } else {
            r
        }
    }
}

/// Nombre del grupo S-1-5-32-559 en el idioma de Windows («Usuarios del registro de rendimiento»).
fn group_name() -> Option<String> {
    use windows_sys::Win32::Security::{AllocateAndInitializeSid, FreeSid, LookupAccountSidW, SECURITY_NT_AUTHORITY};
    unsafe {
        let mut sid = std::ptr::null_mut();
        if AllocateAndInitializeSid(&SECURITY_NT_AUTHORITY, 2, 32, 559, 0, 0, 0, 0, 0, 0, &mut sid) == 0 {
            return None;
        }
        let mut name = [0u16; 256];
        let mut dom = [0u16; 256];
        let (mut nl, mut dl, mut use_) = (256u32, 256u32, 0);
        let ok = LookupAccountSidW(std::ptr::null(), sid, name.as_mut_ptr(), &mut nl, dom.as_mut_ptr(), &mut dl, &mut use_) != 0;
        FreeSid(sid);
        ok.then(|| String::from_utf16_lossy(&name[..nl as usize]))
    }
}

/// ¿Está ya en el grupo aunque esta sesión aún no lo sepa? (falta cerrar sesión).
pub fn granted_pending() -> bool {
    use windows_sys::Win32::NetworkManagement::NetManagement::{NetApiBufferFree, NetUserGetLocalGroups, LG_INCLUDE_INDIRECT, LOCALGROUP_USERS_INFO_0};
    let Some(group) = group_name() else { return false };
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let u = wide(&user);
    unsafe {
        let mut buf: *mut u8 = std::ptr::null_mut();
        let (mut read, mut total) = (0u32, 0u32);
        if NetUserGetLocalGroups(std::ptr::null(), u.as_ptr(), 0, LG_INCLUDE_INDIRECT, &mut buf, u32::MAX, &mut read, &mut total) != 0 {
            return false;
        }
        if buf.is_null() || read == 0 {
            if !buf.is_null() {
                NetApiBufferFree(buf as *const _);
            }
            return false;
        }
        let items = std::slice::from_raw_parts(buf as *const LOCALGROUP_USERS_INFO_0, read as usize);
        let found = items.iter().any(|g| {
            let mut n = 0;
            while *g.lgrui0_name.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(g.lgrui0_name, n)).eq_ignore_ascii_case(&group)
        });
        NetApiBufferFree(buf as *const _);
        found
    }
}

/// ¿El usuario ya está en el grupo (con la sesión actual)?
pub fn has_permission() -> bool {
    use windows_sys::Win32::Security::{AllocateAndInitializeSid, CheckTokenMembership, FreeSid, SECURITY_NT_AUTHORITY};
    unsafe {
        let mut sid = std::ptr::null_mut();
        // SECURITY_BUILTIN_DOMAIN_RID = 32, DOMAIN_ALIAS_RID_MONITORING_USERS... el 559 es LOGGING_USERS.
        if AllocateAndInitializeSid(&SECURITY_NT_AUTHORITY, 2, 32, 559, 0, 0, 0, 0, 0, 0, &mut sid) == 0 {
            return false;
        }
        let mut member = 0;
        let ok = CheckTokenMembership(std::ptr::null_mut(), sid, &mut member) != 0 && member != 0;
        FreeSid(sid);
        ok || is_elevated()
    }
}

fn is_elevated() -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let mut e: TOKEN_ELEVATION = std::mem::zeroed();
        let mut len = 0;
        let ok = GetTokenInformation(tok, TokenElevation, &mut e as *mut _ as *mut _, std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len) != 0;
        windows_sys::Win32::Foundation::CloseHandle(tok);
        ok && e.TokenIsElevated != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_by_event_time() {
        // 60 FPS exactos, lleguen como lleguen: una tanda de 90 imágenes y otra de 30.
        let step = 10_000_000 / 60;
        let mut p = Presents { n: 1, first: 0, last: 0 };
        (1..90).for_each(|i| p.add(i * step));
        assert!((p.take().unwrap() - 60.0).abs() < 0.1);
        assert_eq!(p.take(), None);
        (90..120).for_each(|i| p.add(i * step));
        assert!((p.take().unwrap() - 60.0).abs() < 0.1);
    }

    #[test]
    fn own_sid() {
        assert!(my_sid().unwrap().starts_with("S-1-"));
    }

    #[test]
    #[ignore]
    fn fps_probe() {
        let mut f = Fps::start();
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(1000));
            println!("{:?} events={} fps={:?} perm={} group={:?} pending={}", f.state(), EVENTS.load(Ordering::Relaxed), f.read(), has_permission(), group_name(), granted_pending());
        }
    }
}
