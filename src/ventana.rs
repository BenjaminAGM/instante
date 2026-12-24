//! Ventana principal (4 pestañas: Video, Jugadas, Sonido y clips, Escuadra) e icono de bandeja.

use crate::config::{carpeta_datos, Config};
use crate::dibujo::*;
use crate::motor::{App, WM_AJUSTES, WM_AVISO};
use crate::tecla::Tecla;
use crate::{aviso, captura, escuadra, version};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ApplicationInstallationAndServicing::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASE: PCWSTR = w!("InstanteVentana");
pub const WM_MOSTRAR: u32 = WM_APP + 2;
const WM_BANDEJA: u32 = WM_APP + 1;

const ID_GUARDAR: usize = 104;
const ID_ABRIR: usize = 105;
const ID_CARPETA: usize = 106;
const ID_GALERIA: usize = 107;
const ID_FONDO_ELEGIR: usize = 108;
const ID_FONDO_RESET: usize = 109;

// Interruptores (110..=119 y 140..=145)
const ID_AUDIO: usize = 110;
const ID_SONIDO: usize = 111;
const ID_INICIO: usize = 112;
const ID_OCULTO: usize = 113;
const ID_MICRO: usize = 114;
const ID_JUEGO: usize = 115;
const ID_AVISO: usize = 116;
const ID_SOLO_VENTANA: usize = 117;
const ID_CURSOR: usize = 118;
const ID_SOLO_AUDIO_JUEGO: usize = 119;
const ID_MEZCLAR_VOZ: usize = 140;
const ID_POR_JUEGO: usize = 141;
const ID_AUTO_LIMPIAR: usize = 142;
const ID_VERSION: usize = 143;

const ID_CREAR: usize = 120;
const ID_UNIR: usize = 121;
const ID_COPIAR: usize = 122;
const ID_DEJAR: usize = 123;
const ID_APODO: usize = 124;
const ID_CODIGO: usize = 125;
const ID_AMIGO_IP: usize = 126;
const ID_MI_IP: usize = 127;
const ID_AGREGAR_IP: usize = 128;
const ID_CFG_CS2: usize = 129;

const ID_RECORTAR: usize = 130;
const ID_TECLA: usize = 131;
const ID_PANTALLA: usize = 132;
const ID_ELEGIR: usize = 133;
const ID_UNIR_CLIPS: usize = 134;
const ID_TECLA_MARCA: usize = 135;

const ID_MONITOR: usize = 600;
const ID_INTRO: usize = 1;
const ID_MOSTRAR: usize = 201;
pub const ID_SALIR: usize = 202;
const ID_BAJAR: usize = 203;

/// Teclas globales: guardar el clip y marcar el momento.
const TECLA_GUARDAR: i32 = 1;
const TECLA_MARCAR: i32 = 2;
const PIE: i32 = 516;

// Grupos de opciones tipo radio
const G_PERFIL: usize = 300;
const G_ALTO: usize = 320;
const G_FPS: usize = 340;
const G_MBPS: usize = 360;
const G_SEGUNDOS: usize = 380;
const G_PAGINA: usize = 400;
const G_MANDO: usize = 410;
const G_LIMITE: usize = 420;
const G_AUTOKILLS: usize = 440;
const G_PREKILL: usize = 450;
const G_POSTCLIP: usize = 460;
const G_TEMA: usize = 470;
const G_BALANCE: usize = 480;
const G_FIN: usize = 500;

const PERFILES: [(u32, u32, u32); 3] = [(720, 30, 4), (1080, 30, 6), (1080, 60, 8)];
const ALTURAS: [u32; 5] = [480, 720, 1080, 1440, 2160];
const FPS: [u32; 3] = [30, 60, 120];
const MBPS: [u32; 6] = [2, 4, 6, 8, 12, 20];
const SEGUNDOS: [u32; 5] = [15, 30, 60, 120, 300];
const LIMITES: [u32; 5] = [0, 10, 25, 50, 100];
const PREKILLS: [u32; 4] = [5, 8, 12, 16];
const POSTCLIPS: [u32; 4] = [0, 2, 4, 6];
const BALANCES: [(u32, u32); 4] = [(100, 100), (80, 100), (60, 120), (100, 70)];

const ANCHO: i32 = 820;
const ALTO: i32 = 548;
const SIEMPRE: usize = 9;
const VIDEO: usize = 0;
const JUGADAS: usize = 1;
const CLIPS: usize = 2;
const ESCUADRA: usize = 3;

const COL1: i32 = 36;
const COL2: i32 = 432;
const COL_ANCHO: i32 = 352;
const FILAS: [i32; 4] = [204, 274, 344, 414];
const FRANJA: (i32, i32, i32, i32) = (36, 58, 542, 42);
const COLUMNAS_ONDA: i32 = 100;

const ACTCTX_FLAG_RESOURCE_NAME_VALID: u32 = 0x8;
const ACTCTX_FLAG_ASSEMBLY_DIRECTORY_VALID: u32 = 0x4;
const CLAVE_INICIO: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

struct Ui {
    app: Arc<App>,
    estilo: Estilo,
    controles: Vec<(HWND, [i32; 4], usize)>,
    pagina: usize,
    /// Cuál de las dos teclas se está eligiendo; 0 es ninguna.
    pidiendo_tecla: i32,
    icono: HICON,
    taskbar_creada: u32,
}

thread_local!(static UI: RefCell<Option<Ui>> = const { RefCell::new(None) });

fn con_ui<R>(f: impl FnOnce(&Ui) -> R) -> Option<R> {
    UI.with(|u| u.borrow().as_ref().map(f))
}

fn es_interruptor(id: usize) -> bool {
    (110..=119).contains(&id) || (140..=143).contains(&id)
}

pub fn estilos_visuales() {
    unsafe {
        let mut dir = [0u16; 260];
        let n = GetSystemDirectoryW(Some(&mut dir)) as usize;
        let carpeta = HSTRING::from_wide(&dir[..n]).unwrap_or_default();
        let fuente = HSTRING::from(format!("{carpeta}\\shell32.dll"));
        let ctx = ACTCTXW {
            cbSize: size_of::<ACTCTXW>() as u32,
            dwFlags: ACTCTX_FLAG_RESOURCE_NAME_VALID | ACTCTX_FLAG_ASSEMBLY_DIRECTORY_VALID,
            lpSource: PCWSTR(fuente.as_ptr()),
            lpAssemblyDirectory: PCWSTR(carpeta.as_ptr()),
            lpResourceName: PCWSTR(124 as *const u16),
            ..Default::default()
        };
        if let Ok(h) = CreateActCtxW(&ctx) {
            let mut galleta = 0;
            let _ = ActivateActCtx(h, &mut galleta);
        }
    }
}

pub fn crear_icono() -> HICON {
    let mut color = [0u8; 32 * 32 * 4];
    let mascara = [0u8; 32 * 4];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let (mut r_acc, mut g_acc, mut b_acc, mut a_acc) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (x as f32 + (sx as f32 + 0.5) / 4.0) / 16.0 - 1.0;
                    let fy = (y as f32 + (sy as f32 + 0.5) / 4.0) / 16.0 - 1.0;
                    let d = (fx * fx + fy * fy).sqrt();
                    let (med, anillo, hoja) = cobertura_trebol_icono(fx, fy);
                    if med {
                        let (r, g, b) = if d < 0.14 {
                            (0xF5, 0xCC, 0x5B)
                        } else if hoja {
                            (0xF4, 0x32, 0x58)
                        } else if anillo {
                            (0xD8, 0x1D, 0x44)
                        } else {
                            (0x0E, 0x0B, 0x15)
                        };
                        r_acc += r;
                        g_acc += g;
                        b_acc += b;
                        a_acc += 255;
                    }
                }
            }
            let i = ((y * 32 + x) * 4) as usize;
            let a = (a_acc / 16) as u8;
            if a > 0 {
                let n = (a_acc / 255).max(1);
                color[i] = (b_acc / n) as u8;
                color[i + 1] = (g_acc / n) as u8;
                color[i + 2] = (r_acc / n) as u8;
                color[i + 3] = a;
            }
        }
    }
    unsafe {
        CreateIcon(None, 32, 32, 1, 32, mascara.as_ptr(), color.as_ptr()).unwrap_or_default()
    }
}

fn icono_bandeja(hwnd: HWND, icono: HICON, accion: NOTIFY_ICON_MESSAGE) {
    let mut n = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_BANDEJA,
        hIcon: icono,
        ..Default::default()
    };
    for (d, s) in n.szTip.iter_mut().zip("Instante: grabando".encode_utf16()) {
        *d = s;
    }
    unsafe {
        let _ = Shell_NotifyIconW(accion, &n);
    }
}

fn inicia_con_windows() -> bool {
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, CLAVE_INICIO, w!("Instante"), RRF_RT_REG_SZ, None, None, None)
            .is_ok()
    }
}

fn poner_inicio(activo: bool) -> bool {
    unsafe {
        if !activo {
            return RegDeleteKeyValueW(HKEY_CURRENT_USER, CLAVE_INICIO, w!("Instante")).is_ok();
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let orden = HSTRING::from(format!("\"{}\" --oculto", exe.display()));
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            CLAVE_INICIO,
            w!("Instante"),
            REG_SZ.0,
            Some(orden.as_ptr() as *const c_void),
            (orden.len() as u32 + 1) * 2,
        )
        .is_ok()
    }
}

fn marcada(hwnd: HWND, id: usize) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, id as i32) == BST_CHECKED.0 }
}

fn mostrar_ajustes(hwnd: HWND, app: &App) {
    let c = app.config.lock().unwrap().clone();
    fijar_tema(c.tema);
    let grupos = [
        (G_PERFIL, PERFILES.len(), PERFILES.iter().position(|&p| p == (c.alto, c.fps, c.mbps))),
        (G_ALTO, ALTURAS.len(), ALTURAS.iter().position(|&a| a == c.alto)),
        (G_FPS, FPS.len(), FPS.iter().position(|&f| f == c.fps)),
        (G_MBPS, MBPS.len(), MBPS.iter().position(|&m| m == c.mbps)),
        (G_SEGUNDOS, SEGUNDOS.len(), SEGUNDOS.iter().position(|&s| s == c.segundos)),
        (G_PAGINA, 4, con_ui(|u| u.pagina)),
        (G_MANDO, 3, Some(c.mando as usize)),
        (G_LIMITE, LIMITES.len(), LIMITES.iter().position(|&l| l == c.limite)),
        (G_AUTOKILLS, 3, Some(c.auto_kills.min(2) as usize)),
        (G_PREKILL, PREKILLS.len(), PREKILLS.iter().position(|&p| p == c.pre_kill)),
        (G_POSTCLIP, POSTCLIPS.len(), POSTCLIPS.iter().position(|&p| p == c.post_segundos)),
        (G_TEMA, 4, Some(c.tema.min(3) as usize)),
        (G_BALANCE, BALANCES.len(), BALANCES.iter().position(|&b| b == (c.vol_juego, c.vol_micro))),
    ];
    unsafe {
        for (base, n, elegida) in grupos {
            for i in 0..n {
                let Ok(h) = GetDlgItem(hwnd, (base + i) as i32) else { continue };
                let quiere = elegida == Some(i);
                if marcada(hwnd, base + i) != quiere {
                    SendMessageW(h, BM_SETCHECK, WPARAM(quiere as usize), LPARAM(0));
                }
                let _ = InvalidateRect(h, None, false);
                let estilo = GetWindowLongPtrW(h, GWL_STYLE);
                let tab = WS_TABSTOP.0 as isize;
                let parada = quiere || (elegida.is_none() && i == 0);
                SetWindowLongPtrW(h, GWL_STYLE, if parada { estilo | tab } else { estilo & !tab });
            }
        }
        if let Some(controles) = con_ui(|u| u.controles.clone()) {
            for (h, _, _) in controles {
                let _ = InvalidateRect(h, None, false);
            }
        }
        let pidiendo = con_ui(|u| u.pidiendo_tecla).unwrap_or(0);
        let marca = c.tecla_marca.map_or("Sin elegir".into(), |t| t.to_string());
        for (id, cual, t) in [
            (ID_TECLA, TECLA_GUARDAR, c.tecla.to_string()),
            (ID_TECLA_MARCA, TECLA_MARCAR, marca),
        ] {
            let t = if pidiendo == cual { "Pulsa la tecla".into() } else { t };
            let _ = SetDlgItemTextW(hwnd, id as i32, &HSTRING::from(t));
        }
        let _ = SetDlgItemTextW(hwnd, ID_PANTALLA as i32, &HSTRING::from(nombre_pantalla(&c.pantalla)));
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn describir(m: &captura::Monitor) -> String {
    let n = m.nombre.trim_start_matches("\\\\.\\DISPLAY");
    let extra = if m.principal { ", principal" } else { "" };
    format!("Pantalla {n}: {} × {}{extra}", m.ancho, m.alto)
}

fn nombre_pantalla(elegida: &str) -> String {
    if elegida.is_empty() {
        return "La principal".into();
    }
    let lista = captura::monitores();
    match lista.iter().find(|m| m.nombre == elegida) {
        Some(m) => describir(m),
        None => "La principal (la elegida no está)".into(),
    }
}

fn elegir_pantalla(hwnd: HWND, app: &App) {
    let lista = captura::monitores();
    let actual = app.config.lock().unwrap().pantalla.clone();
    let elegida = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let marca = |si: bool| if si { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(m, marca(actual.is_empty()), ID_MONITOR, w!("La principal"));
        for (i, x) in lista.iter().enumerate() {
            let t = HSTRING::from(describir(x));
            let _ = AppendMenuW(m, marca(x.nombre == actual), ID_MONITOR + 1 + i, &t);
        }
        let mut r = RECT::default();
        if let Ok(h) = GetDlgItem(hwnd, ID_PANTALLA as i32) {
            let _ = GetWindowRect(h, &mut r);
        }
        let n = TrackPopupMenu(m, TPM_RETURNCMD, r.left, r.bottom, 0, hwnd, None).0 as usize;
        let _ = DestroyMenu(m);
        n
    };
    if elegida < ID_MONITOR {
        return;
    }
    let nueva = match elegida - ID_MONITOR {
        0 => String::new(),
        i => lista[i - 1].nombre.clone(),
    };
    if nueva != actual {
        let mut c = app.config.lock().unwrap();
        c.pantalla = nueva;
        c.guardar();
        drop(c);
        app.reiniciar_grabacion();
    }
}

fn elegir_imagen_fondo(hwnd: HWND, app: &App) {
    let elegida = || -> windows::core::Result<String> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
            d.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Imágenes (PNG, JPG, BMP)"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp"),
            }])?;
            d.Show(hwnd)?;
            let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            Ok(s)
        }
    };
    if let Ok(ruta_origen) = elegida() {
        if !ruta_origen.is_empty() {
            if let Some(dir) = carpeta_datos() {
                let _ = std::fs::create_dir_all(&dir);
                for viejo in ["fondo_usuario.png", "fondo_usuario.jpg", "fondo_usuario.bmp"] {
                    let _ = std::fs::remove_file(dir.join(viejo));
                }
                let ext = std::path::Path::new(&ruta_origen)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("jpg")
                    .to_ascii_lowercase();
                let ext_dest = if ext == "png" { "png" } else if ext == "bmp" { "bmp" } else { "jpg" };
                let dest = dir.join(format!("fondo_usuario.{ext_dest}"));
                if std::fs::copy(&ruta_origen, &dest).is_ok() {
                    recargar_fondo();
                    app.avisar("Fondo personalizado aplicado".into(), false);
                } else {
                    app.avisar("No se pudo copiar la imagen".into(), true);
                }
            }
        }
    }
}

fn restaurar_fondo_original(app: &App) {
    for ruta in rutas_fondo_personalizado() {
        if let Some(nom) = ruta.file_name().and_then(|n| n.to_str()) {
            if nom.starts_with("fondo_usuario.") {
                let _ = std::fs::remove_file(&ruta);
            }
        }
    }
    recargar_fondo();
    app.avisar("Fondo Black Clover original restaurado".into(), false);
}

fn mostrar_pagina(hwnd: HWND, app: &App) {
    let Some((pagina, controles)) = con_ui(|u| (u.pagina, u.controles.clone())) else { return };
    for (h, _, p) in controles {
        unsafe {
            let _ = ShowWindow(h, if p == SIEMPRE || p == pagina { SW_SHOWNA } else { SW_HIDE });
        }
    }
    if pagina == ESCUADRA {
        mostrar_escuadra(hwnd, app);
    }
}

fn herramienta(app: &App, args: &[&std::ffi::OsStr]) {
    let r = std::env::current_exe().and_then(|e| std::process::Command::new(e).args(args).spawn());
    if let Err(e) = r {
        app.avisar(format!("No se pudo abrir: {e}"), true);
    }
}

fn capturar_tecla(hwnd: HWND, vk: u16) -> bool {
    let cual = con_ui(|u| u.pidiendo_tecla).unwrap_or(0);
    if cual == 0 {
        return false;
    }
    let abajo = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let solo_modificador = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN];
    if solo_modificador.iter().any(|m| m.0 == vk) {
        return true;
    }
    let Some(app) = con_ui(|u| u.app.clone()) else { return true };
    let fin = || {
        UI.with(|u| {
            if let Some(u) = u.borrow_mut().as_mut() {
                u.pidiendo_tecla = 0;
            }
        })
    };
    if vk == VK_ESCAPE.0 {
        fin();
        registrar_tecla(hwnd, &app);
    } else if cual == TECLA_MARCAR && vk == VK_DELETE.0 {
        fin();
        {
            let mut c = app.config.lock().unwrap();
            c.tecla_marca = None;
            c.guardar();
        }
        registrar_tecla(hwnd, &app);
    } else {
        let t = Tecla { alt: abajo(VK_MENU), ctrl: abajo(VK_CONTROL), mayus: abajo(VK_SHIFT), vk };
        let repetida = {
            let c = app.config.lock().unwrap();
            if cual == TECLA_MARCAR { c.tecla == t } else { c.tecla_marca == Some(t) }
        };
        match t.problema().or(repetida.then_some("Esa ya la usas: elige otra")) {
            Some(p) => app.avisar(p.into(), true),
            None => {
                fin();
                {
                    let mut c = app.config.lock().unwrap();
                    if cual == TECLA_MARCAR {
                        c.tecla_marca = Some(t);
                    } else {
                        c.tecla = t;
                    }
                    c.guardar();
                }
                registrar_tecla(hwnd, &app);
            }
        }
    }
    mostrar_ajustes(hwnd, &app);
    true
}

fn registrar_tecla(hwnd: HWND, app: &App) {
    let (tecla, marca) = {
        let c = app.config.lock().unwrap();
        (c.tecla, c.tecla_marca)
    };
    unsafe {
        soltar_teclas(hwnd);
        let poner = |id, t: Tecla| RegisterHotKey(hwnd, id, t.modificadores(), t.vk as u32).is_ok();
        let ok = poner(TECLA_GUARDAR, tecla);
        match marca {
            _ if !ok => app.avisar(format!("Otro programa usa {tecla}: elige otra"), true),
            Some(m) if !poner(TECLA_MARCAR, m) => {
                app.avisar(format!("Otro programa usa {m}: elige otra"), true)
            }
            _ => app.avisar(format!("Pulsa {tecla} mientras juegas"), false),
        }
    }
}

fn soltar_teclas(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, TECLA_GUARDAR);
        let _ = UnregisterHotKey(hwnd, TECLA_MARCAR);
    }
}

fn abrir_descarga() {
    unsafe {
        ShellExecuteW(None, w!("open"), version::PAGINA, None, None, SW_SHOWNORMAL);
    }
}

fn mostrar(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn abrir_carpeta(app: &App) {
    let carpeta = app.config.lock().unwrap().carpeta.clone();
    let _ = std::fs::create_dir_all(&carpeta);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(carpeta.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn elegir_carpeta(hwnd: HWND, app: &App) {
    let elegida = || -> windows::core::Result<String> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            d.Show(hwnd)?;
            let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            Ok(s)
        }
    };
    if let Ok(s) = elegida() {
        if !s.is_empty() {
            let mut c = app.config.lock().unwrap();
            c.carpeta = s.into();
            c.guardar();
            drop(c);
            app.medir_carpeta();
        }
    }
}

fn menu(hwnd: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, ID_GUARDAR, w!("Guardar clip"));
        let _ = AppendMenuW(m, MF_STRING, ID_GALERIA, w!("Galería de clips"));
        let _ = AppendMenuW(m, MF_STRING, ID_ABRIR, w!("Abrir carpeta de clips"));
        let _ = AppendMenuW(m, MF_STRING, ID_MOSTRAR, w!("Mostrar ventana"));
        let nueva = con_ui(|u| u.app.version_nueva.lock().unwrap().clone()).flatten();
        if let Some(v) = nueva {
            let _ = AppendMenuW(m, MF_STRING, ID_BAJAR, &HSTRING::from(format!("Descargar la versión {v}")));
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, ID_SALIR, w!("Salir"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(m, TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, None);
        let _ = DestroyMenu(m);
    }
}

fn orden(hwnd: HWND, id: usize) {
    let Some(app) = con_ui(|u| u.app.clone()) else { return };
    match id {
        ID_GUARDAR => app.pedir_clip(),
        ID_GALERIA => herramienta(&app, &["--galeria".as_ref()]),
        ID_ABRIR => abrir_carpeta(&app),
        ID_CARPETA => elegir_carpeta(hwnd, &app),
        ID_FONDO_ELEGIR => elegir_imagen_fondo(hwnd, &app),
        ID_FONDO_RESET => restaurar_fondo_original(&app),
        ID_BAJAR => abrir_descarga(),
        ID_CFG_CS2 => match app.detector.configurar_cs2(true) {
            Some(_) => app.avisar("CS2 listo. Si está abierto, reinícialo".into(), false),
            None => app.avisar("No se encontró CS2 instalado en Steam (usa visión HUD)".into(), true),
        },
        ID_CREAR => entrar(hwnd, &app, escuadra::codigo_nuevo()),
        ID_UNIR => entrar(hwnd, &app, Some(leer_campo(hwnd, ID_CODIGO))),
        ID_INTRO if unsafe { GetDlgItem(hwnd, ID_CODIGO as i32).is_ok_and(|h| GetFocus() == h) } => {
            entrar(hwnd, &app, Some(leer_campo(hwnd, ID_CODIGO)))
        }
        ID_MI_IP => {
            let ip_txt = app
                .escuadra
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|e| e.texto_endpoint())
                .or_else(escuadra::descubrir_ip_publica_rapida);
            match ip_txt {
                Some(ep) => {
                    if copiar(hwnd, &ep).is_ok() {
                        app.avisar(format!("Copiada: {ep} (pásala a tu amigo)"), false);
                    } else {
                        app.avisar(format!("Tu IP pública: {ep}"), false);
                    }
                }
                None => app.avisar("No se pudo consultar STUN (revisa Internet)".into(), true),
            }
        }
        ID_AGREGAR_IP => {
            let ip = leer_campo(hwnd, ID_AMIGO_IP);
            {
                let mut c = app.config.lock().unwrap();
                c.amigo_ip = ip.trim().to_string();
                c.guardar();
            }
            let n = app
                .escuadra
                .lock()
                .unwrap()
                .as_ref()
                .map_or(0, |e| e.agregar_amigo(&ip));
            if n > 0 {
                app.avisar("IP de amigo añadida: buscando conexión...".into(), false);
            } else {
                app.avisar("Escribe una IP o IP:puerto válida".into(), true);
            }
        }
        ID_COPIAR => {
            let codigo = app.escuadra.lock().unwrap().as_ref().map(|e| e.codigo.clone());
            match codigo.map(|c| copiar(hwnd, &c)) {
                Some(Ok(())) => app.avisar("Código copiado".into(), false),
                _ => app.avisar("No se pudo copiar el código".into(), true),
            }
        }
        ID_DEJAR => {
            app.dejar_escuadra();
            app.avisar("Saliste de la escuadra".into(), false);
            mostrar_escuadra(hwnd, &app);
        }
        ID_RECORTAR => {
            let ultimo = app.ultimo.lock().unwrap().clone().filter(|p| p.exists());
            herramienta(&app, &["--recortar".as_ref(), ultimo.unwrap_or_default().as_os_str()]);
        }
        ID_UNIR_CLIPS => herramienta(&app, &["--unir".as_ref()]),
        ID_PANTALLA => elegir_pantalla(hwnd, &app),
        ID_ELEGIR => app.elegir_ajustes(),
        ID_TECLA | ID_TECLA_MARCA => {
            soltar_teclas(hwnd);
            let cual = if id == ID_TECLA { TECLA_GUARDAR } else { TECLA_MARCAR };
            UI.with(|u| {
                if let Some(u) = u.borrow_mut().as_mut() {
                    u.pidiendo_tecla = cual;
                }
            });
            let ayuda = if id == ID_TECLA { "Esc: dejarla como estaba" } else { "Esc: dejarla. Supr: quitarla" };
            app.avisar(ayuda.into(), false);
        }
        ID_MICRO => {
            app.cambiar_micro(marcada(hwnd, ID_MICRO));
            app.config.lock().unwrap().guardar();
        }
        ID_SOLO_AUDIO_JUEGO => {
            app.cambiar_solo_audio_juego(marcada(hwnd, ID_SOLO_AUDIO_JUEGO));
            app.config.lock().unwrap().guardar();
        }
        ID_MEZCLAR_VOZ => {
            let (vj, vm) = {
                let c = app.config.lock().unwrap();
                (c.vol_juego, c.vol_micro)
            };
            app.cambiar_mezcla_y_volumen(marcada(hwnd, ID_MEZCLAR_VOZ), vj, vm);
            app.config.lock().unwrap().guardar();
        }
        ID_JUEGO | ID_SOLO_VENTANA | ID_CURSOR | ID_POR_JUEGO | ID_AUTO_LIMPIAR => {
            let mut c = app.config.lock().unwrap();
            c.juego = marcada(hwnd, ID_JUEGO);
            c.solo_ventana = marcada(hwnd, ID_SOLO_VENTANA);
            c.cursor = marcada(hwnd, ID_CURSOR);
            c.por_juego = marcada(hwnd, ID_POR_JUEGO);
            c.auto_limpiar = marcada(hwnd, ID_AUTO_LIMPIAR);
            c.guardar();
            drop(c);
            if id == ID_AUTO_LIMPIAR {
                app.medir_carpeta();
            }
        }
        ID_MOSTRAR => return mostrar(hwnd),
        ID_SALIR => unsafe {
            let _ = DestroyWindow(hwnd);
            return;
        },
        ID_AUDIO => {
            app.cambiar_audio(marcada(hwnd, ID_AUDIO));
            app.config.lock().unwrap().guardar();
        }
        ID_SONIDO | ID_OCULTO | ID_AVISO | ID_VERSION => {
            let mut c = app.config.lock().unwrap();
            c.sonido = marcada(hwnd, ID_SONIDO);
            c.oculto = marcada(hwnd, ID_OCULTO);
            c.aviso = marcada(hwnd, ID_AVISO);
            c.avisar_version = marcada(hwnd, ID_VERSION);
            c.guardar();
        }
        ID_INICIO => {
            if !poner_inicio(marcada(hwnd, ID_INICIO)) {
                app.avisar("Windows no dejó cambiar el inicio".into(), true);
            }
        }
        G_PERFIL..G_FIN if marcada(hwnd, id) => opcion(hwnd, &app, id),
        _ => return,
    }
    mostrar_ajustes(hwnd, &app);
}

fn opcion(hwnd: HWND, app: &App, id: usize) {
    if (G_PAGINA..G_MANDO).contains(&id) {
        UI.with(|u| {
            if let Some(u) = u.borrow_mut().as_mut() {
                u.pagina = id - G_PAGINA;
            }
        });
        return mostrar_pagina(hwnd, app);
    }
    let antes = app.config.lock().unwrap().clone();
    let mut c: Config = antes.clone();
    match id {
        G_BALANCE.. => {
            let (vj, vm) = BALANCES[id - G_BALANCE];
            c.vol_juego = vj;
            c.vol_micro = vm;
            app.cambiar_mezcla_y_volumen(c.mezclar_voz, vj, vm);
        }
        G_TEMA.. => {
            c.tema = (id - G_TEMA) as u32;
            fijar_tema(c.tema);
            vestir(hwnd);
        }
        G_POSTCLIP.. => c.post_segundos = POSTCLIPS[id - G_POSTCLIP],
        G_PREKILL.. => c.pre_kill = PREKILLS[id - G_PREKILL],
        G_AUTOKILLS.. => {
            c.auto_kills = (id - G_AUTOKILLS) as u32;
            if c.auto_kills == 0 {
                app.coordinador.lock().unwrap().limpiar();
            }
        }
        G_LIMITE.. => c.limite = LIMITES[id - G_LIMITE],
        G_MANDO.. => c.mando = (id - G_MANDO) as u32,
        G_SEGUNDOS.. => c.segundos = SEGUNDOS[id - G_SEGUNDOS],
        G_MBPS.. => c.mbps = MBPS[id - G_MBPS],
        G_FPS.. => c.fps = FPS[id - G_FPS],
        G_ALTO.. => c.alto = ALTURAS[id - G_ALTO],
        _ => (c.alto, c.fps, c.mbps) = PERFILES[id - G_PERFIL],
    }
    c.guardar();
    *app.config.lock().unwrap() = c.clone();
    if c.segundos != antes.segundos
        || c.auto_kills != antes.auto_kills
        || c.post_segundos != antes.post_segundos
    {
        app.actualizar_ventana_memoria();
    }
    if (c.alto, c.fps, c.mbps) != (antes.alto, antes.fps, antes.mbps) {
        app.reiniciar_grabacion();
    }
}

fn duracion(s: u32) -> String {
    if s < 60 || s % 60 != 0 { format!("{s} s") } else { format!("{} min", s / 60) }
}

fn pintar(dc: HDC, hwnd: HWND, app: &App, e: &Estilo) {
    pintar_fondo(dc, hwnd);
    let c = app.config.lock().unwrap().clone();
    let estado = app.estado.lock().unwrap().clone();
    let (aviso, error) = app.aviso.lock().unwrap().clone();
    let (onda, seg) = app.onda(COLUMNAS_ONDA as usize);
    let (fx, fy, fan, fal) = FRANJA;
    let pagina = con_ui(|u| u.pagina).unwrap_or(0);
    let acento = color_acento();
    let acento_suave = color_suave_tema();

    {
        let l = Lienzo::nuevo(dc);

        // Tarjeta superior de estado, onda y botón Guardar
        l.tarjeta(e.caja(20, 14, 780, 114), e.px(12));

        // Emblema del trébol de cinco hojas
        let emblema_color = if estado.grabando { acento } else { AMBAR };
        l.trebol(e.px(44) as f32, e.px(35) as f32, e.px(10) as f32, emblema_color);

        // Franja de audio hundida
        l.cristal(e.caja(fx, fy, fan, fal), e.px(8));
        let paso = (fan - 14) as f32 / COLUMNAS_ONDA as f32;
        for (i, nivel) in onda.iter().enumerate() {
            let Some(nivel) = nivel else { continue };
            let alto = 3 + ((fal - 14) as f32 * nivel) as i32;
            let x = fx + 7 + (i as f32 * paso) as i32;
            let barra_color = if *nivel > 0.72 { acento_suave } else { acento };
            l.redondo(e.caja(x, fy + (fal - alto) / 2, 3, alto), e.px(1), barra_color);
        }

        // Barra de 4 pestañas
        l.cristal(e.caja(20, 140, 468, 34), e.px(9));

        // Tarjetas de contenido principales (recuadros limpios y simétricos)
        if pagina == ESCUADRA {
            l.tarjeta(e.caja(20, 186, 780, 208), e.px(12));
            l.tarjeta(e.caja(20, 406, 780, 100), e.px(12));
        } else {
            l.tarjeta(e.caja(20, 186, 384, 320), e.px(12));
            l.tarjeta(e.caja(416, 186, 384, 320), e.px(12));
        }

        let grupos: &[(i32, i32)] = match pagina {
            VIDEO => &[
                (COL1, FILAS[0] + 20),
                (COL1, FILAS[1] + 20),
                (COL1, FILAS[2] + 20),
                (COL1, FILAS[3] + 20),
                (COL2, FILAS[0] + 20),
                (COL2, 418),
            ],
            JUGADAS => &[
                (COL1, FILAS[0] + 20),
                (COL1, FILAS[1] + 20),
                (COL1, FILAS[2] + 20),
            ],
            CLIPS => &[
                (COL1, FILAS[2] + 20),
                (COL1, FILAS[3] + 20),
                (COL2, FILAS[3] + 20),
            ],
            _ => &[],
        };
        for &(col, y) in grupos {
            l.cristal(e.caja(col, y, COL_ANCHO, 34), e.px(8));
        }
    }

    texto(dc, e.caja(62, 20, 440, 30), &estado.titulo, e.titulo, TEXTO, DT_LEFT | DT_END_ELLIPSIS);
    texto(dc, e.caja(430, 22, 354, 28), &estado.detalle, e.normal, SUAVE, DT_RIGHT);

    let bajo = fy + fal + 3;
    texto(dc, e.caja(fx, bajo, 160, 18), &format!("hace {}", duracion(c.segundos)), e.chica, SUAVE, DT_LEFT);
    let listo = if seg >= c.segundos as i64 {
        format!("{} listos", duracion(c.segundos))
    } else {
        format!("{seg} s listos")
    };
    texto(dc, e.caja(fx, bajo, fan, 18), &listo, e.chica, TEXTO, DT_CENTER);
    texto(dc, e.caja(fx, bajo, fan, 18), "ahora", e.chica, SUAVE, DT_RIGHT);
    let color_av = if error { AMBAR } else { SUAVE };
    texto(dc, e.caja(590, bajo, 194, 18), &aviso, e.chica, color_av, DT_CENTER | DT_END_ELLIPSIS);

    let rotulo = |col, fila: usize, s: &str| {
        texto(dc, e.caja(col, FILAS[fila] - 2, COL_ANCHO, 18), s, e.fuerte, ROTULO, DT_LEFT);
    };

    match pagina {
        VIDEO => {
            rotulo(COL1, 0, "Perfil");
            rotulo(COL1, 1, "Resolución");
            rotulo(COL1, 2, "Fotogramas por segundo");
            rotulo(COL1, 3, "Calidad (Mbps)");
            rotulo(COL2, 0, "Duración del clip");
            rotulo(COL2, 1, "Pantalla que se graba");
            texto(dc, e.caja(COL2, 396, COL_ANCHO, 18), "Tema Black Clover", e.fuerte, ROTULO, DT_LEFT);
        }
        JUGADAS => {
            rotulo(COL1, 0, "Clips automáticos (Valorant / CS2)");
            rotulo(COL1, 1, "Segundos antes de cada kill");
            rotulo(COL1, 2, "Margen extra tras F8 o kill (post-clip)");
            rotulo(COL1, 3, "Estado del detector");
            rotulo(COL2, 0, "Organización y mantenimiento");

            let gsi_activo = app.detector.gsi_reciente(crate::motor::ahora());
            let kills_ronda = app.coordinador.lock().unwrap().kills_en_ronda();
            let det = if c.auto_kills == 0 {
                "Apagado (guardado manual con tecla o mando)".into()
            } else if c.auto_kills == 2 && kills_ronda > 0 {
                format!("Ronda activa: {kills_ronda} kills — esperando fin de ronda")
            } else if gsi_activo {
                "CS2 GSI oficial activo + Visión HUD lista".into()
            } else {
                app.detector.estado_texto.lock().unwrap().clone()
            };
            {
                let l = Lienzo::nuevo(dc);
                l.cristal(e.caja(COL1, FILAS[3] + 20, COL_ANCHO, 34), e.px(8));
            }
            texto(
                dc,
                e.caja(COL1 + 10, FILAS[3] + 20, COL_ANCHO - 20, 34),
                &det,
                e.chica,
                TEXTO,
                DT_LEFT | DT_END_ELLIPSIS,
            );

            let explicacion = match c.auto_kills {
                1 => "Guarda un clip por cada eliminación (une dobles/triples rápidas).",
                2 => "Anota cada kill y arma 1 solo MP4 al terminar la ronda.",
                _ => "Seguro con Vanguard y VAC: Valve GSI en CS2 y HUD pasivo.",
            };
            texto(dc, e.caja(COL2, FILAS[2] + 20, COL_ANCHO, 20), explicacion, e.chica, SUAVE, DT_LEFT | DT_END_ELLIPSIS);
            texto(
                dc,
                e.caja(COL2, FILAS[2] + 42, COL_ANCHO, 20),
                "No lee memoria ni inyecta código en ningún juego.",
                e.chica,
                acento_suave,
                DT_LEFT,
            );
        }
        CLIPS => {
            rotulo(COL1, 0, "Carpeta");
            rotulo(COL1, 1, "Tecla para guardar");
            let caja = e.caja(COL1 + 180, FILAS[1] - 2, 172, 18);
            texto(dc, caja, "Tecla para marcar", e.fuerte, ROTULO, DT_LEFT);
            rotulo(COL1, 2, "También con el mando");
            rotulo(COL1, 3, "Límite de carpeta (GB)");
            rotulo(COL2, 3, "Balance Juego % / Voz %");
            let ruta = c.carpeta.display().to_string();
            let caja = e.caja(COL1, FILAS[0] + 20, 186, 34);
            texto(dc, caja, &ruta, e.normal, SUAVE, DT_LEFT | DT_PATH_ELLIPSIS);
            let gb = app.ocupado.load(Ordering::Relaxed) as f64 / 1e9;
            let color = if c.limite > 0 && gb > c.limite as f64 { AMBAR } else { SUAVE };
            let t = format!("Ahora: {gb:.1} GB").replace('.', ",");
            texto(dc, e.caja(COL1, FILAS[3] - 2, COL_ANCHO, 18), &t, e.chica, color, DT_RIGHT);
        }
        _ => pintar_escuadra(dc, app, e),
    }

    let pistas = c.audio as u8 + (c.micro && !(c.audio && c.mezclar_voz)) as u8;
    let seg_reales = if c.auto_kills == 2 { c.segundos.max(150) } else { c.segundos } + c.post_segundos;
    let ram = (c.mbps as f64 + 0.16 * pistas as f64) * seg_reales as f64 / 8.0;
    let clip_mb = (c.mbps as f64 + 0.16 * pistas as f64) * c.segundos as f64 / 8.0;
    let (pie, color) = if ram > 240.0 {
        (
            format!("Reserva ~{ram:.0} MB de RAM (modo ronda/calidad alta). Cada clip base ocupa hasta {clip_mb:.0} MB."),
            AMBAR,
        )
    } else {
        (
            format!("Reserva ~{ram:.0} MB de RAM para el búfer circular. Cada clip ocupa hasta {clip_mb:.0} MB."),
            SUAVE,
        )
    };
    let (pie, color) = match app.version_nueva.lock().unwrap().as_ref() {
        Some(v) => (format!("Hay una versión nueva, la {v}. Haz clic aquí para descargarla"), acento_suave),
        None => (pie, color),
    };
    texto(dc, e.caja(24, PIE, ANCHO - 48, 20), &pie, e.chica, color, DT_LEFT | DT_END_ELLIPSIS);
}

fn pintar_escuadra(dc: HDC, app: &App, e: &Estilo) {
    let nota = "Cuando uno guarda, guardan todos. Funciona por Internet y en red local usando solo el código.";
    texto(dc, e.caja(36, 200, 748, 20), nota, e.chica, SUAVE, DT_LEFT | DT_END_ELLIPSIS);
    let y = 252;
    let escuadra = app.escuadra.lock().unwrap().clone();
    match escuadra {
        None => {
            texto(dc, e.caja(36, y - 22, 146, 18), "Tu apodo", e.fuerte, ROTULO, DT_LEFT);
            texto(dc, e.caja(192, y - 22, 146, 18), "Código", e.fuerte, ROTULO, DT_LEFT);
            texto(dc, e.caja(348, y - 22, 210, 18), "IP directa (opcional)", e.fuerte, ROTULO, DT_LEFT);
            let l = Lienzo::nuevo(dc);
            for (x, an) in [(36, 146), (192, 146), (348, 178)] {
                l.redondo(e.caja(x, y, an, 34), e.px(8), PISTA);
                l.contorno_alfa(e.caja(x, y, an, 34), e.px(8), BORDE_SUTIL, 1.0);
            }
        }
        Some(s) => {
            texto(dc, e.caja(36, y, 146, 34), &s.codigo, e.titulo, TEXTO, DT_LEFT);
            let quienes = s.companeros();
            let online = s.internet_conectado.load(Ordering::Relaxed);
            let lista = if quienes.is_empty() {
                if s.internet_limitado() {
                    "Internet saturado: demasiados mensajes por hoy (LAN lista)".to_string()
                } else if online {
                    "En línea (Internet + LAN) • Pasa el código a tus amigos".to_string()
                } else {
                    "Conectando canal de Internet... (LAN lista)".to_string()
                }
            } else {
                let n: Vec<String> =
                    quienes.iter().map(|(n, ms)| format!("{n} (±{ms:.0} ms)")).collect();
                format!("Conectados: {}", n.join(", "))
            };
            texto(dc, e.caja(186, y, 344, 34), &lista, e.normal, color_suave_tema(), DT_LEFT | DT_END_ELLIPSIS);

            let y2 = 332;
            texto(dc, e.caja(36, y2 - 22, 340, 18), "IP directa opcional (si prefieres LAN/VPN)", e.fuerte, ROTULO, DT_LEFT);
            let l = Lienzo::nuevo(dc);
            l.redondo(e.caja(36, y2, 206, 34), e.px(8), PISTA);
            l.contorno_alfa(e.caja(36, y2, 206, 34), e.px(8), BORDE_SUTIL, 1.0);
        }
    }
    texto(dc, e.caja(36, 422, 700, 18), "Un solo video con todos los ángulos", e.fuerte, ROTULO, DT_LEFT);
    let nota2 = "Junta tu clip con los que te pasen tus amigos en pantalla dividida sincronizada.";
    texto(dc, e.caja(216, 450, 560, 34), nota2, e.normal, SUAVE, DT_LEFT | DT_END_ELLIPSIS);
}

fn mostrar_escuadra(hwnd: HWND, app: &App) {
    if con_ui(|u| u.pagina) != Some(ESCUADRA) {
        return;
    }
    let dentro = app.escuadra.lock().unwrap().is_some();
    let y = 252;
    let y2 = 332;
    unsafe {
        for (id, vis) in [
            (ID_CREAR, !dentro),
            (ID_UNIR, !dentro),
            (ID_APODO, !dentro),
            (ID_CODIGO, !dentro),
            (ID_COPIAR, dentro),
            (ID_DEJAR, dentro),
            (ID_AGREGAR_IP, dentro),
            (ID_AMIGO_IP, true),
            (ID_MI_IP, true),
        ] {
            if let Ok(h) = GetDlgItem(hwnd, id as i32) {
                let _ = ShowWindow(h, if vis { SW_SHOWNA } else { SW_HIDE });
            }
        }
        if let Some(e) = con_ui(|u| u.estilo) {
            if let Ok(h_ip) = GetDlgItem(hwnd, ID_AMIGO_IP as i32) {
                let r = if dentro {
                    e.caja(46, y2 + 8, 186, 20)
                } else {
                    e.caja(358, y + 8, 158, 20)
                };
                let _ = SetWindowPos(
                    h_ip,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if let Ok(h_mi) = GetDlgItem(hwnd, ID_MI_IP as i32) {
                let r = if dentro {
                    e.caja(366, y2, 168, 34)
                } else {
                    e.caja(36, 332, 174, 34)
                };
                let _ = SetWindowPos(
                    h_mi,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

fn leer_campo(hwnd: HWND, id: usize) -> String {
    let mut t = [0u16; 96];
    let n = unsafe { GetDlgItemTextW(hwnd, id as i32, &mut t) } as usize;
    String::from_utf16_lossy(&t[..n])
}

fn entrar(hwnd: HWND, app: &Arc<App>, codigo: Option<String>) {
    let Some(codigo) = codigo else {
        return app.avisar("No se pudo crear el código".into(), true);
    };
    {
        let mut c = app.config.lock().unwrap();
        c.apodo = escuadra::limpiar_nombre(&leer_campo(hwnd, ID_APODO));
        c.amigo_ip = leer_campo(hwnd, ID_AMIGO_IP).trim().to_string();
        c.guardar();
    }
    match app.entrar_en_escuadra(&codigo) {
        Ok(()) => app.avisar("Estás en una escuadra".into(), false),
        Err(e) => app.avisar(e, true),
    }
    mostrar_escuadra(hwnd, app);
}

fn copiar(hwnd: HWND, s: &str) -> windows::core::Result<()> {
    let datos: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    copiar_datos_al_portapapeles(hwnd, 13, &datos)
}

pub fn copiar_datos_al_portapapeles(hwnd: HWND, tipo: u32, datos: &[u8]) -> windows::core::Result<()> {
    unsafe {
        OpenClipboard(hwnd)?;
        let r = (|| {
            EmptyClipboard()?;
            let m = GlobalAlloc(GMEM_MOVEABLE, datos.len())?;
            let p = GlobalLock(m) as *mut u8;
            std::ptr::copy_nonoverlapping(datos.as_ptr(), p, datos.len());
            let _ = GlobalUnlock(m);
            SetClipboardData(tipo, HANDLE(m.0)).map(|_| ())
        })();
        let _ = CloseClipboard();
        r
    }
}

pub fn vestir(hwnd: HWND) {
    let si = TRUE;
    let color = colorref(FONDO).0;
    let borde = colorref(color_acento()).0;
    unsafe {
        let p = &si as *const _ as *const c_void;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, p, 4);
        let p = &color as *const _ as *const c_void;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, p, 4);
        let p = &borde as *const _ as *const c_void;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, p, 4);
    }
}

unsafe extern "system" fn proceso(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if (wp.0 >> 16) as u32 == BN_CLICKED => orden(hwnd, wp.0 & 0xffff),
        WM_NOTIFY => {
            let n = &*(lp.0 as *const NMCUSTOMDRAW);
            if n.hdr.code == NM_CUSTOMDRAW {
                if n.dwDrawStage == CDDS_PREERASE || n.dwDrawStage == CDDS_PREPAINT {
                    if let Some((app, e)) = con_ui(|u| (u.app.clone(), u.estilo)) {
                        let id = n.hdr.idFrom;
                        let fuera_tarjeta = (G_PAGINA..G_PAGINA + 4).contains(&id)
                            || id == ID_GALERIA
                            || id == ID_RECORTAR;
                        let en_tarjeta = !fuera_tarjeta;
                        let tipo = if id == ID_GUARDAR {
                            {
                            // Un atajo largo taparía el texto del botón.
                            let t = app.config.lock().unwrap().tecla.to_string();
                            Control::Principal(Some(t).filter(|t| t.chars().count() <= 7), true)
                        }
                        } else if es_interruptor(id) {
                            Control::Interruptor { en_tarjeta }
                        } else if (G_PERFIL..G_FIN).contains(&id) {
                            Control::Opcion { en_tarjeta }
                        } else {
                            Control::Boton { en_tarjeta }
                        };
                        pintar_control(n, &e, tipo);
                    }
                }
                return LRESULT(CDRF_SKIPDEFAULT as isize);
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            if let Some((app, e)) = con_ui(|u| (u.app.clone(), u.estilo)) {
                sin_parpadeo(dc, ps.rcPaint, |dc| pintar(dc, hwnd, &app, &e));
            }
            let _ = EndPaint(hwnd, &ps);
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as *mut c_void);
            SetTextColor(dc, colorref(TEXTO));
            SetBkColor(dc, colorref(PISTA));
            SetDCBrushColor(dc, colorref(PISTA));
            return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_HOTKEY => {
            if let Some(app) = con_ui(|u| u.app.clone()) {
                if wp.0 as i32 == TECLA_MARCAR {
                    app.marcar();
                } else {
                    app.pedir_clip();
                }
            }
        }
        WM_LBUTTONDOWN => {
            if let Some((app, e)) = con_ui(|u| (u.app.clone(), u.estilo)) {
                let y = (lp.0 >> 16) as i16 as i32;
                if y >= e.px(PIE) && app.version_nueva.lock().unwrap().is_some() {
                    abrir_descarga();
                }
            }
        }
        WM_TIMER => {
            if let Some((e, pagina)) = con_ui(|u| (u.estilo, u.pagina)) {
                let _ = InvalidateRect(hwnd, Some(&e.caja(0, 0, ANCHO, 134)), false);
                if pagina == ESCUADRA {
                    let _ = InvalidateRect(hwnd, Some(&e.caja(0, FILAS[1] - 20, ANCHO, 42)), false);
                } else if pagina == JUGADAS {
                    let _ = InvalidateRect(hwnd, Some(&e.caja(COL1, FILAS[3] + 18, COL_ANCHO, 38)), false);
                }
            }
        }
        WM_SHOWWINDOW => {
            if wp.0 != 0 {
                SetTimer(hwnd, 1, 500, None);
            } else {
                let _ = KillTimer(hwnd, 1);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_DPICHANGED => {
            let nuevo = Estilo::nuevo(wp.0 as u32 & 0xffff);
            UI.with(|u| {
                if let Some(u) = u.borrow_mut().as_mut() {
                    std::mem::replace(&mut u.estilo, nuevo).soltar();
                }
            });
            let r = &*(lp.0 as *const RECT);
            let (an, al) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, an, al, SWP_NOZORDER | SWP_NOACTIVATE);
            colocar();
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_BANDEJA => match lp.0 as u32 {
            WM_LBUTTONUP => mostrar(hwnd),
            WM_RBUTTONUP => menu(hwnd),
            _ => {}
        },
        WM_MOSTRAR => mostrar(hwnd),
        WM_AJUSTES => {
            if let Some(app) = con_ui(|u| u.app.clone()) {
                mostrar_ajustes(hwnd, &app);
            }
        }
        WM_AVISO => {
            if let Some(app) = con_ui(|u| u.app.clone()) {
                let (t, error) = app.en_pantalla.lock().unwrap().clone();
                aviso::mostrar(t, error, *app.zona.lock().unwrap());
            }
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        WM_SIZE if wp.0 as u32 == SIZE_MINIMIZED => {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        WM_DESTROY => {
            if let Some((icono, app)) = con_ui(|u| (u.icono, u.app.clone())) {
                app.dejar_escuadra();
                icono_bandeja(hwnd, icono, NIM_DELETE);
            }
            PostQuitMessage(0);
        }
        _ => {
            if let Some((icono, creada)) = con_ui(|u| (u.icono, u.taskbar_creada)) {
                if msg == creada {
                    icono_bandeja(hwnd, icono, NIM_ADD);
                }
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
    }
    LRESULT(0)
}

fn colocar() {
    let Some((e, controles)) = con_ui(|u| (u.estilo, u.controles.clone())) else { return };
    for (h, [x, y, an, al], _) in controles {
        let r = e.caja(x, y, an, al);
        unsafe {
            let (an, al) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(h, None, r.left, r.top, an, al, SWP_NOZORDER | SWP_NOACTIVATE);
            SendMessageW(h, WM_SETFONT, WPARAM(e.normal.0 as usize), LPARAM(1));
        }
    }
}

pub fn ejecutar(app: Arc<App>, oculto: bool) -> windows::core::Result<()> {
    estilos_visuales();
    iniciar();
    fijar_tema(app.config.lock().unwrap().tema);
    unsafe {
        let escala = GetDpiForSystem();
        let estilo = Estilo::nuevo(escala);
        let modulo: HINSTANCE = GetModuleHandleW(None)?.into();
        let icono = crear_icono();

        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proceso),
            hInstance: modulo,
            hIcon: icono,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASE,
            ..Default::default()
        });

        let marco = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut r = estilo.caja(0, 0, ANCHO, ALTO);
        AdjustWindowRectExForDpi(&mut r, marco, false, WINDOW_EX_STYLE(0), escala)?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASE,
            w!("Instante"),
            marco,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            modulo,
            None,
        )?;
        vestir(hwnd);

        let mut controles = Vec::new();
        let mut crear = |p: usize, t: &str, tipo: i32, extra: WINDOW_STYLE, id: usize, caja: [i32; 4]| {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                &HSTRING::from(t),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(tipo as u32) | extra,
                0,
                0,
                0,
                0,
                hwnd,
                HMENU(id as *mut c_void),
                modulo,
                None,
            )
            .unwrap_or_default();
            controles.push((h, caja, p));
            h
        };
        let foco = WS_TABSTOP | WS_GROUP;

        // Cabecera dentro de la tarjeta superior
        crear(SIEMPRE, "Guardar clip", BS_PUSHBUTTON, foco, ID_GUARDAR, [590, 58, 194, 42]);

        let f = |n: usize| FILAS[n] + 20;

        // Todos los grupos de opciones primero
        {
            let mut grupo_ancho = |p: usize, base: usize, col: i32, y: i32, ancho: i32, nombres: &[&str]| {
                let n = nombres.len() as i32;
                let util = ancho - 6;
                for (i, t) in nombres.iter().enumerate() {
                    let i = i as i32;
                    let (a, b) = (util * i / n, util * (i + 1) / n);
                    let extra = if i == 0 { foco } else { WINDOW_STYLE(0) };
                    let caja = [col + 3 + a, y + 3, b - a, 28];
                    crear(p, t, BS_AUTORADIOBUTTON, extra, base + i as usize, caja);
                }
            };

            grupo_ancho(
                SIEMPRE,
                G_PAGINA,
                20,
                140,
                468,
                &["Video", "Jugadas", "Sonido y clips", "Escuadra"],
            );
            // Video
            grupo_ancho(VIDEO, G_PERFIL, COL1, f(0), COL_ANCHO, &["PC modesto", "Equilibrado", "Alta calidad"]);
            grupo_ancho(VIDEO, G_ALTO, COL1, f(1), COL_ANCHO, &["480p", "720p", "1080p", "1440p", "Pantalla"]);
            grupo_ancho(VIDEO, G_FPS, COL1, f(2), COL_ANCHO, &["30", "60", "120"]);
            grupo_ancho(VIDEO, G_MBPS, COL1, f(3), COL_ANCHO, &["2", "4", "6", "8", "12", "20"]);
            grupo_ancho(VIDEO, G_SEGUNDOS, COL2, f(0), COL_ANCHO, &["15 s", "30 s", "1 min", "2 min", "5 min"]);
            grupo_ancho(VIDEO, G_TEMA, COL2, 418, COL_ANCHO, &["Asta", "Yami", "Yuno", "Noelle"]);
            // Jugadas
            grupo_ancho(
                JUGADAS,
                G_AUTOKILLS,
                COL1,
                f(0),
                COL_ANCHO,
                &["Apagado", "Cada kill", "Juntar ronda"],
            );
            grupo_ancho(JUGADAS, G_PREKILL, COL1, f(1), COL_ANCHO, &["5 s", "8 s", "12 s", "16 s"]);
            grupo_ancho(JUGADAS, G_POSTCLIP, COL1, f(2), COL_ANCHO, &["0 s", "2 s", "4 s", "6 s"]);
            // Sonido y clips
            grupo_ancho(CLIPS, G_MANDO, COL1, f(2), COL_ANCHO, &["No", "Vista + RB", "Los 2 sticks"]);
            grupo_ancho(CLIPS, G_LIMITE, COL1, f(3), COL_ANCHO, &["Nunca", "10", "25", "50", "100"]);
            grupo_ancho(
                CLIPS,
                G_BALANCE,
                COL2,
                f(3),
                COL_ANCHO,
                &["100 / 100", "80 / 100", "60 / 120", "100 / 70"],
            );
        }

        let b = BS_PUSHBUTTON;
        // Cabecera rápida
        crear(SIEMPRE, "Galería", b, foco, ID_GALERIA, [502, 140, 138, 34]);
        crear(SIEMPRE, "Recortar último", b, foco, ID_RECORTAR, [648, 140, 152, 34]);
        // Video
        crear(VIDEO, "", b, foco, ID_PANTALLA, [COL2, f(1), COL_ANCHO, 34]);
        crear(VIDEO, "Elegir fondo", b, foco, ID_FONDO_ELEGIR, [COL2, 462, 114, 30]);
        crear(VIDEO, "Original", b, foco, ID_FONDO_RESET, [COL2 + 120, 462, 112, 30]);
        crear(VIDEO, "Auto PC", b, foco, ID_ELEGIR, [COL2 + 238, 462, 114, 30]);
        // Jugadas
        crear(JUGADAS, "Configurar CS2 (Valve GSI oficial)", b, foco, ID_CFG_CS2, [COL2, FILAS[1] + 20, COL_ANCHO, 34]);
        // Sonido y clips
        crear(CLIPS, "Cambiar", b, foco, ID_CARPETA, [COL1 + 194, f(0), 75, 34]);
        crear(CLIPS, "Abrir", b, foco, ID_ABRIR, [COL1 + 277, f(0), 75, 34]);
        crear(CLIPS, "", b, foco, ID_TECLA, [COL1, f(1), 172, 34]);
        crear(CLIPS, "", b, foco, ID_TECLA_MARCA, [COL1 + 180, f(1), 172, 34]);

        let c = app.config.lock().unwrap().clone();
        for (p, t, id, x, y, an, activa) in [
            (VIDEO, "Grabar solo cuando juego", ID_JUEGO, COL2, 332, COL_ANCHO, c.juego),
            (VIDEO, "Solo ventana del juego (privacidad)", ID_SOLO_VENTANA, COL2, 353, COL_ANCHO, c.solo_ventana),
            (VIDEO, "Mostrar cursor del ratón", ID_CURSOR, COL2, 374, COL_ANCHO, c.cursor),
            (JUGADAS, "Subcarpetas por juego y fecha legible", ID_POR_JUEGO, COL2, FILAS[0] + 22, COL_ANCHO, c.por_juego),
            (JUGADAS, "Auto-limpiar viejos al superar GB (respeta ★)", ID_AUTO_LIMPIAR, COL2, FILAS[0] + 50, COL_ANCHO, c.auto_limpiar),
            (CLIPS, "Sonido del PC", ID_AUDIO, COL2, FILAS[0] - 2, 172, c.audio),
            (CLIPS, "Solo audio del juego", ID_SOLO_AUDIO_JUEGO, COL2 + 178, FILAS[0] - 2, 174, c.solo_audio_juego),
            (CLIPS, "Mi voz (micrófono)", ID_MICRO, COL2, FILAS[0] + 29, 172, c.micro),
            (CLIPS, "Mezclar voz (Discord)", ID_MEZCLAR_VOZ, COL2 + 178, FILAS[0] + 29, 174, c.mezclar_voz),
            (CLIPS, "Pitar al guardar", ID_SONIDO, COL2, FILAS[0] + 60, 172, c.sonido),
            (CLIPS, "Aviso en pantalla", ID_AVISO, COL2 + 178, FILAS[0] + 60, 174, c.aviso),
            (CLIPS, "Abrir con Windows", ID_INICIO, COL2, FILAS[0] + 91, 172, inicia_con_windows()),
            (CLIPS, "Empezar oculto", ID_OCULTO, COL2 + 178, FILAS[0] + 91, 174, c.oculto),
            (CLIPS, "Avisar si hay una versión nueva (consulta a GitHub)", ID_VERSION, COL2, FILAS[0] + 122, COL_ANCHO, c.avisar_version),
        ] {
            let h = crear(p, t, BS_AUTOCHECKBOX, foco, id, [x, y, an, 22]);
            SendMessageW(h, BM_SETCHECK, WPARAM(activa as usize), LPARAM(0));
        }

        // --- Pestaña 3: ESCUADRA (LAN + Internet) ---
        let y_esc = 252;
        crear(ESCUADRA, "Unirse", b, foco, ID_UNIR, [536, y_esc, 104, 34]);
        crear(ESCUADRA, "Crear escuadra", b, foco, ID_CREAR, [648, y_esc, 136, 34]);
        crear(ESCUADRA, "Copiar código", b, foco, ID_COPIAR, [536, y_esc, 132, 34]);
        crear(ESCUADRA, "Salir", b, foco, ID_DEJAR, [676, y_esc, 108, 34]);
        crear(ESCUADRA, "Mi IP pública (STUN)", b, foco, ID_MI_IP, [36, 332, 174, 34]);
        crear(ESCUADRA, "Conectar IP", b, foco, ID_AGREGAR_IP, [252, 332, 104, 34]);
        crear(ESCUADRA, "Unir clips", b, foco, ID_UNIR_CLIPS, [36, 450, 168, 34]);

        for (id, x, ancho_campo, inicial, pista, largo) in [
            (ID_APODO, 36, 126, c.apodo.as_str(), w!("Tu apodo"), 16),
            (ID_CODIGO, 192, 126, "", w!("ABCD-EFGH"), 9),
            (ID_AMIGO_IP, 348, 158, c.amigo_ip.as_str(), w!("IP o IP:puerto"), 64),
        ] {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(inicial),
                WS_CHILD | WS_VISIBLE | foco | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                0,
                0,
                hwnd,
                HMENU(id as *mut c_void),
                modulo,
                None,
            )?;
            SendMessageW(h, EM_SETCUEBANNER, WPARAM(1), LPARAM(pista.as_ptr() as isize));
            SendMessageW(h, EM_LIMITTEXT, WPARAM(largo), LPARAM(0));
            controles.push((h, [x + 10, y_esc + 8, ancho_campo, 20], ESCUADRA));
        }

        UI.with(|u| {
            *u.borrow_mut() = Some(Ui {
                app: app.clone(),
                estilo,
                controles,
                pagina: VIDEO,
                pidiendo_tecla: 0,
                icono,
                taskbar_creada: RegisterWindowMessageW(w!("TaskbarCreated")),
            })
        });
        colocar();
        mostrar_pagina(hwnd, &app);
        mostrar_ajustes(hwnd, &app);
        let _ = aviso::crear();
        app.ventana.store(hwnd.0 as isize, Ordering::Relaxed);
        icono_bandeja(hwnd, icono, NIM_ADD);
        registrar_tecla(hwnd, &app);
        if !oculto {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN)
                && capturar_tecla(hwnd, msg.wParam.0 as u16)
            {
                continue;
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}
