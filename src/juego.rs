//! Reconoce si hay un juego delante, obtiene su ventana/PID, lee el mando y elige ajustes según el PC.

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, POINT, RECT, SYSTEMTIME};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::XboxController::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Carpetas donde las tiendas instalan juegos.
const CARPETAS: [&str; 6] = [
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\riot games\\",
    "\\xboxgames\\",
    "\\gog games\\",
    "\\ea games\\",
];

/// Ejecutables conocidos de juegos populares (incluso en modo ventana o rutas personalizadas).
const JUEGOS_CONOCIDOS: [&str; 14] = [
    "robloxplayerbeta.exe",
    "valorant-win64-shipping.exe",
    "cs2.exe",
    "csgo.exe",
    "fortniteclient-win64-shipping.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "overwatch.exe",
    "cod.exe",
    "league of legends.exe",
    "rocketleague.exe",
    "minecraft.windows.exe",
    "javaw.exe",
    "gta5.exe",
];

/// Nunca son juegos, aunque estén a pantalla completa o en esas carpetas.
const NO_SON: [&str; 25] = [
    "instante.exe", "explorer.exe", "chrome.exe", "msedge.exe", "firefox.exe", "opera.exe",
    "brave.exe", "vivaldi.exe", "vlc.exe", "mpc-hc64.exe", "wmplayer.exe", "microsoft.media.player.exe",
    "powerpnt.exe", "applicationframehost.exe", "searchhost.exe", "startmenuexperiencehost.exe",
    "shellexperiencehost.exe", "lockapp.exe", "logonui.exe", "obs64.exe", "discord.exe",
    "epicgameslauncher.exe", "leagueclientux.exe", "wallpaper32.exe", "wallpaper64.exe",
];

#[derive(Clone, Debug)]
pub struct InfoJuego {
    pub hwnd: isize,
    pub pid: u32,
    pub nombre_exe: String,
    pub ruta: String,
}

pub fn nombre_exe(ruta: &str) -> String {
    ruta.rsplit('\\').next().unwrap_or(ruta).to_lowercase()
}

fn es_juego(ruta: &str, pantalla_completa: bool, aprendidos: &[String]) -> bool {
    let nombre = nombre_exe(ruta);
    if aprendidos.contains(&nombre) {
        return true;
    }
    let baja = ruta.to_lowercase();
    if NO_SON.contains(&nombre.as_str()) || baja.contains("\\riot client\\") {
        return false;
    }
    pantalla_completa
        || JUEGOS_CONOCIDOS.contains(&nombre.as_str())
        || nombre.starts_with("fivem")
        || CARPETAS.iter().any(|c| baja.contains(c))
}

/// Programa que tiene la ventana de delante, junto con su HWND y PID.
fn delante() -> Option<(HWND, u32, String)> {
    unsafe {
        let h = GetForegroundWindow();
        if h.0.is_null() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut t = [0u16; 1024];
        let mut n = t.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(t.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some((h, pid, String::from_utf16_lossy(&t[..n as usize])))
    }
}

/// Verdadero si la ventana de delante es de ese proceso en este mismo instante.
pub fn en_primer_plano(pid: u32) -> bool {
    let mut actual = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut actual));
    }
    pid != 0 && actual == pid
}

/// Verdadero si la ventana tapa el monitor entero, barra de tareas incluida.
fn llena_la_pantalla(h: HWND) -> bool {
    unsafe {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        let ok = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool()
            && GetWindowRect(h, &mut r).is_ok();
        ok && !IsZoomed(h).as_bool() && r == m.rcMonitor
    }
}

/// Información del juego actualmente en primer plano, si lo hay.
pub fn juego_actual(aprendidos: &[String]) -> Option<InfoJuego> {
    let (h, pid, ruta) = delante()?;
    if es_juego(&ruta, llena_la_pantalla(h), aprendidos) {
        Some(InfoJuego {
            hwnd: h.0 as isize,
            pid,
            nombre_exe: nombre_exe(&ruta),
            ruta,
        })
    } else {
        None
    }
}

pub fn hay_juego(aprendidos: &[String]) -> bool {
    juego_actual(aprendidos).is_some()
}

/// Coordenadas del área cliente de la ventana del juego dentro del monitor capturado `(0..ancho, 0..alto)`.
pub fn caja_ventana_en_monitor(hwnd_raw: isize, zona_monitor: [i32; 4]) -> Option<RECT> {
    if hwnd_raw == 0 {
        return None;
    }
    let h = HWND(hwnd_raw as *mut _);
    unsafe {
        let mut cr = RECT::default();
        if GetClientRect(h, &mut cr).is_err() || cr.right < 160 || cr.bottom < 120 {
            return None;
        }
        let mut pt = POINT { x: 0, y: 0 };
        if !ClientToScreen(h, &mut pt).as_bool() {
            return None;
        }
        let [mx1, my1, mx2, my2] = zona_monitor;
        let mw = mx2 - mx1;
        let mh = my2 - my1;
        let left = (pt.x - mx1).clamp(0, mw) & !1;
        let top = (pt.y - my1).clamp(0, mh) & !1;
        let right = (pt.x + cr.right - mx1).clamp(0, mw) & !1;
        let bottom = (pt.y + cr.bottom - my1).clamp(0, mh) & !1;
        if right - left >= 160 && bottom - top >= 120 {
            Some(RECT { left, top, right, bottom })
        } else {
            None
        }
    }
}

/// Fecha y hora local formateada para nombres legibles (`2026-12-23_03-25-10`).
pub fn fecha_hora_legible() -> String {
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// Nombre del programa de delante, si tiene sentido recordarlo como juego.
pub fn aprender() -> Option<String> {
    let nombre = nombre_exe(&delante()?.2);
    (!NO_SON.contains(&nombre.as_str())).then_some(nombre)
}

/// Combinaciones del mando: Vista + RB, o los dos sticks pulsados.
pub fn combinacion(opcion: u32) -> u16 {
    match opcion {
        1 => XINPUT_GAMEPAD_BACK.0 | XINPUT_GAMEPAD_RIGHT_SHOULDER.0,
        2 => XINPUT_GAMEPAD_LEFT_THUMB.0 | XINPUT_GAMEPAD_RIGHT_THUMB.0,
        _ => 0,
    }
}

/// Botones pulsados, o nada si ese mando no está conectado.
pub fn botones(mando: u32) -> Option<u16> {
    let mut e = XINPUT_STATE::default();
    let r = unsafe { XInputGetState(mando, &mut e) };
    (r == 0).then_some(e.Gamepad.wButtons.0)
}

pub fn ram_gb() -> f64 {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut m);
    }
    m.ullTotalPhys as f64 / (1u64 << 30) as f64
}

/// (altura, fps, Mbps) para este PC.
pub fn elegir_perfil(tarjeta: bool, ram_gb: f64, hilos: usize, fallos: f64) -> (u32, u32, u32) {
    if !tarjeta {
        (480, 30, 2)
    } else if ram_gb < 6.5 || hilos <= 4 || fallos > 0.10 {
        (720, 30, 4)
    } else if ram_gb < 11.0 || hilos <= 6 || fallos > 0.02 {
        (1080, 30, 6)
    } else {
        (1080, 60, 8)
    }
}

/// Con el procesador, cada nivel baja un poco más la calidad.
pub fn rebajar(nivel: u32, (alto, fps, mbps): (u32, u32, u32)) -> (u32, u32, u32) {
    match nivel {
        0 => (alto, fps, mbps),
        1 => (alto, fps.min(30), mbps),
        2 => (alto.min(720), fps.min(30), mbps.min(4)),
        _ => (alto.min(480), fps.min(30), mbps.min(2)),
    }
}

/// Uso global del procesador entre dos llamadas, de 0 a 1.
#[derive(Default)]
pub struct Carga {
    ocio: u64,
    total: u64,
}

impl Carga {
    pub fn medir(&mut self) -> f64 {
        let (mut ocio, mut nucleo, mut usuario) = (Default::default(), Default::default(), Default::default());
        unsafe {
            if GetSystemTimes(Some(&mut ocio), Some(&mut nucleo), Some(&mut usuario)).is_err() {
                return 0.0;
            }
        }
        let f = |t: windows::Win32::Foundation::FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        let (o, t) = (f(ocio), f(nucleo) + f(usuario));
        let (do_, dt) = (o.wrapping_sub(self.ocio), t.wrapping_sub(self.total));
        (self.ocio, self.total) = (o, t);
        if dt == 0 || self.total == dt { 0.0 } else { 1.0 - do_ as f64 / dt as f64 }
    }
}

#[allow(dead_code)]
fn _qpc_check() -> i64 {
    let mut c = 0;
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    c + f
}
