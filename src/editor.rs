//! Ventanas de Recortar (con vista previa en movimiento + sonido y cálculo de MB para Discord),
//! Unir clips de escuadra, y Galería visual de clips con favoritos.

use crate::aac::tipo_audio;
use crate::audio::{formato as formato_pcm, BLOQUE, HERCIOS};
use crate::buffer::SEGUNDO;
use crate::config::Config;
use crate::dibujo::*;
use crate::edicion::*;
use crate::motor::listar_mp4_recursivo;
use crate::ventana::{copiar_datos_al_portapapeles, crear_icono, estilos_visuales, vestir};
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::{w, Result, HSTRING, PCWSTR, PSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::{
    MFCreateSourceReaderFromURL, MFAudioFormat_PCM, MFMediaType_Audio, MFVideoFormat_RGB32,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_MAJOR_TYPE, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READER_ALL_STREAMS,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const ID_OTRO: usize = 1001;
const ID_VER: usize = 1002;
const ID_COPIAR: usize = 1003;
const ID_GUARDAR: usize = 1004;
const ID_VOZ: usize = 1005;
const ID_UNIR: usize = 1006;
const ID_ABRIR: usize = 1007;
const ID_PLAY: usize = 1008;
const ID_FAV: usize = 1009;
const ID_RECORTAR_GAL: usize = 1010;
const ID_BORRAR_GAL: usize = 1011;
const ID_SOLO_FAV: usize = 1012;
const ID_DISCORD: usize = 1013;
const ID_POR_REVISAR: usize = 1014;
const G_SONIDO: usize = 1100;

/// Discord gratis admite 10 MB por archivo.
const TOPE_DISCORD: u64 = 9_800_000;

const ANCHO: i32 = 760;
const ALTO_RECORTAR: i32 = 566;
const ALTO_UNIR: i32 = 270;
const ALTO_GALERIA: i32 = 520;
const VISTA: (i32, i32, i32, i32) = (24, 20, 712, 392);
const BARRA: (i32, i32, i32, i32) = (34, 434, 692, 28);

/// Reproductor ligero WinMM (`waveOut`) para oír el tramo recortado en tiempo real.
struct AudioPlay {
    hwo: HWAVEOUT,
    cabecera: Box<WAVEHDR>,
    _pcm: Box<[u8]>,
}

impl Drop for AudioPlay {
    fn drop(&mut self) {
        unsafe {
            if !self.hwo.is_invalid() {
                let _ = waveOutReset(self.hwo);
                let _ = waveOutUnprepareHeader(
                    self.hwo,
                    &mut *self.cabecera,
                    size_of::<WAVEHDR>() as u32,
                );
                let _ = waveOutClose(self.hwo);
            }
        }
    }
}

struct Recorte {
    clip: Clip,
    bytes_archivo: u64,
    imagenes: Lector,
    medidas: (u32, u32),
    imagen: Vec<u8>,
    desde: i64,
    hasta: i64,
    arrastre: u8,
    reproduciendo: Option<(Instant, i64, Option<AudioPlay>)>,
}

struct Union {
    angulos: Vec<Angulo>,
    sonido: usize,
    avance: Arc<AtomicU32>,
    cancelar: Arc<AtomicBool>,
    resultado: Arc<Mutex<Option<std::result::Result<PathBuf, String>>>>,
    hilo: Option<std::thread::JoinHandle<()>>,
    hecho: Option<PathBuf>,
}

/// Compresión en marcha para Discord.
struct Tarea {
    avance: Arc<AtomicU32>,
    cancelar: Arc<AtomicBool>,
    resultado: Arc<Mutex<Option<std::result::Result<PathBuf, String>>>>,
    hilo: std::thread::JoinHandle<()>,
}

#[derive(Clone)]
struct ItemGaleria {
    ruta: PathBuf,
    nombre: String,
    juego: String,
    mb: f64,
    favorito: bool,
}

struct Galeria {
    todos: Vec<ItemGaleria>,
    filtrados: Vec<usize>,
    elegido: usize,
    desplazamiento: usize,
    solo_favoritos: bool,
    /// Solo momentos marcados que aún no son favoritos.
    por_revisar: bool,
    miniatura: Option<((u32, u32), Vec<u8>, f64, u32, u32)>,
}

enum Trabajo {
    Recortar(Option<Recorte>),
    Unir(Union),
    Galeria(Galeria),
}

struct Ui {
    estilo: Estilo,
    controles: Vec<(HWND, [i32; 4])>,
    trabajo: Trabajo,
    tarea: Option<Tarea>,
    carpeta: PathBuf,
    mensaje: (String, bool),
}

thread_local!(static UI: RefCell<Option<Ui>> = const { RefCell::new(None) });

fn con<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok()?.as_mut().map(f))
}

fn repintar(h: HWND) {
    unsafe {
        let _ = InvalidateRect(h, None, false);
    }
}

fn decir(hwnd: HWND, s: impl Into<String>, error: bool) {
    con(|u| u.mensaje = (s.into(), error));
    repintar(hwnd);
}

fn tiempo(t: i64) -> String {
    let d = (t + SEGUNDO / 20) / (SEGUNDO / 10);
    format!("{}:{:02},{}", d / 600, d / 10 % 60, d % 10)
}

pub fn elegir_archivos(hwnd: HWND, carpeta: &Path, varios: bool) -> Vec<PathBuf> {
    let elegir = || -> Result<Vec<PathBuf>> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            let extra = if varios { FOS_ALLOWMULTISELECT } else { FILEOPENDIALOGOPTIONS(0) };
            d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | extra)?;
            d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Clips"), pszSpec: w!("*.mp4") }])?;
            let ruta = HSTRING::from(carpeta.as_os_str());
            if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&ruta, None) {
                let _ = d.SetDefaultFolder(&i);
            }
            d.Show(hwnd)?;
            let lista = d.GetResults()?;
            let mut r = vec![];
            for i in 0..lista.GetCount()? {
                let p = lista.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                r.push(p.to_string().unwrap_or_default().into());
                CoTaskMemFree(Some(p.0 as *const _));
            }
            Ok(r)
        }
    };
    elegir().unwrap_or_default()
}

fn copiar_archivo(hwnd: HWND, ruta: &Path) -> Result<()> {
    let cabecera = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        fWide: TRUE,
        ..Default::default()
    };
    let mut datos = unsafe {
        let p = &cabecera as *const _ as *const u8;
        std::slice::from_raw_parts(p, size_of::<DROPFILES>()).to_vec()
    };
    let nombre = HSTRING::from(ruta.as_os_str());
    datos.extend(nombre.as_wide().iter().chain(&[0, 0]).flat_map(|c| c.to_le_bytes()));
    copiar_datos_al_portapapeles(hwnd, 15, &datos)
}

fn abrir(ruta: &Path) {
    unsafe {
        let r = HSTRING::from(ruta.as_os_str());
        ShellExecuteW(None, w!("open"), &r, None, None, SW_SHOWNORMAL);
    }
}

/// Decodifica el sonido del tramo `[desde..hasta]` (mezclando micrófono si `incluir_voz`) y lo reproduce.
fn iniciar_audio_tramo(ruta: &Path, desde: i64, hasta: i64, incluir_voz: bool) -> Option<AudioPlay> {
    unsafe {
        let sr = MFCreateSourceReaderFromURL(&HSTRING::from(ruta.as_os_str()), None).ok()?;
        let mut pistas_audio = Vec::new();
        for i in 0..16u32 {
            let Ok(nt) = sr.GetNativeMediaType(i, 0) else { break };
            if nt.GetGUID(&MF_MT_MAJOR_TYPE).ok() == Some(MFMediaType_Audio) {
                pistas_audio.push(i);
            }
        }
        if pistas_audio.is_empty() {
            return None;
        }
        if !incluir_voz && pistas_audio.len() > 1 {
            // La pista del juego suele quedar en último índice nativo si hay varias
            pistas_audio = vec![*pistas_audio.last().unwrap()];
        }

        let dur_seg = ((hasta - desde).max(0) as f64 / SEGUNDO as f64).min(120.0);
        let total_muestras = (dur_seg * HERCIOS as f64) as usize;
        if total_muestras == 0 {
            return None;
        }
        let mut acumulador = vec![0i32; total_muestras * 2];

        for &pa in &pistas_audio {
            let Ok(sr_p) = MFCreateSourceReaderFromURL(&HSTRING::from(ruta.as_os_str()), None) else { continue };
            let _ = sr_p.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            let _ = sr_p.SetStreamSelection(pa, true);
            let Ok(pcm_mt) = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE) else { continue };
            let _ = pcm_mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE);
            if sr_p.SetCurrentMediaType(pa, None, &pcm_mt).is_err() {
                continue;
            }
            let _ = sr_p.SetCurrentPosition(
                &windows::core::GUID::zeroed(),
                &windows::core::PROPVARIANT::from((desde - SEGUNDO / 8).max(0)),
            );
            let mut tmp = Vec::new();
            loop {
                let (mut flags, mut t, mut s) = (0, 0, None);
                if sr_p
                    .ReadSample(pa, 0, None, Some(&mut flags), Some(&mut t), Some(&mut s))
                    .is_err()
                {
                    break;
                }
                if let Some(sample) = s {
                    if t >= hasta {
                        break;
                    }
                    if copiar_datos(&sample, &mut tmp).is_ok() && t + SEGUNDO / 4 >= desde {
                        let off_m = ((t - desde) as f64 * HERCIOS as f64 / SEGUNDO as f64).round() as isize;
                        for (k, par) in tmp.chunks_exact(2).enumerate() {
                            let idx = off_m * 2 + k as isize;
                            if idx >= 0 && (idx as usize) < acumulador.len() {
                                acumulador[idx as usize] += i16::from_le_bytes([par[0], par[1]]) as i32;
                            }
                        }
                    }
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || t >= hasta {
                    break;
                }
            }
        }

        let mut bytes = Vec::with_capacity(acumulador.len() * 2);
        for v in acumulador {
            let s = v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let mut pcm_box = bytes.into_boxed_slice();
        let mut hwo = HWAVEOUT::default();
        let fmt = formato_pcm();
        if waveOutOpen(
            Some(&mut hwo),
            WAVE_MAPPER,
            &fmt,
            0,
            0,
            CALLBACK_NULL,
        ) != 0
        {
            return None;
        }
        let mut hdr = Box::new(WAVEHDR {
            lpData: PSTR(pcm_box.as_mut_ptr()),
            dwBufferLength: pcm_box.len() as u32,
            ..Default::default()
        });
        if waveOutPrepareHeader(hwo, &mut *hdr, size_of::<WAVEHDR>() as u32) != 0 {
            let _ = waveOutClose(hwo);
            return None;
        }
        if waveOutWrite(hwo, &mut *hdr, size_of::<WAVEHDR>() as u32) != 0 {
            let _ = waveOutUnprepareHeader(hwo, &mut *hdr, size_of::<WAVEHDR>() as u32);
            let _ = waveOutClose(hwo);
            return None;
        }
        Some(AudioPlay { hwo, cabecera: hdr, _pcm: pcm_box })
    }
}

fn detener_preview(hwnd: HWND) {
    let estaba = con(|u| {
        if let Trabajo::Recortar(Some(r)) = &mut u.trabajo {
            if r.reproduciendo.take().is_some() {
                return true;
            }
        }
        false
    }) == Some(true);
    if estaba {
        unsafe {
            let _ = KillTimer(hwnd, 2);
            if let Ok(h) = GetDlgItem(hwnd, ID_PLAY as i32) {
                let _ = SetWindowTextW(h, w!("▶ Previsualizar"));
                let _ = InvalidateRect(h, None, false);
            }
        }
    }
}

fn alternar_preview(hwnd: HWND) {
    let voz = unsafe { IsDlgButtonChecked(hwnd, ID_VOZ as i32) == BST_CHECKED.0 };
    let activo = con(|u| matches!(&u.trabajo, Trabajo::Recortar(Some(r)) if r.reproduciendo.is_some())) == Some(true);
    if activo {
        detener_preview(hwnd);
        repintar(hwnd);
        return;
    }
    let iniciado = con(|u| {
        let Trabajo::Recortar(Some(r)) = &mut u.trabajo else { return false };
        let _ = r.imagenes.ir_a(r.desde);
        let audio = iniciar_audio_tramo(&r.clip.ruta, r.desde, r.hasta, voz);
        r.reproduciendo = Some((Instant::now(), r.desde, audio));
        true
    }) == Some(true);
    if iniciado {
        unsafe {
            SetTimer(hwnd, 2, 33, None);
            if let Ok(h) = GetDlgItem(hwnd, ID_PLAY as i32) {
                let _ = SetWindowTextW(h, w!("⏹ Detener"));
                let _ = InvalidateRect(h, None, false);
            }
        }
    }
}

fn paso_preview(hwnd: HWND) {
    let fin = con(|u| {
        let Trabajo::Recortar(Some(r)) = &mut u.trabajo else { return true };
        let Some((inicio_inst, base_t, _)) = &r.reproduciendo else { return true };
        let objetivo = *base_t + (inicio_inst.elapsed().as_nanos() / 100) as i64;
        if objetivo >= r.hasta {
            return true;
        }
        while let Ok(Some((hora, s))) = r.imagenes.leer() {
            let _ = copiar_datos(&s, &mut r.imagen);
            if hora >= objetivo {
                break;
            }
        }
        false
    })
    .unwrap_or(true);

    if fin {
        detener_preview(hwnd);
        con(|u| {
            if let Trabajo::Recortar(Some(r)) = &mut u.trabajo {
                traer(r, r.desde, true);
            }
        });
    }
    repintar(hwnd);
}

fn traer(r: &mut Recorte, t: i64, exacta: bool) {
    let mut buscar = || -> Result<()> {
        r.imagenes.ir_a(t)?;
        let mut mejor = None;
        while let Some((hora, s)) = r.imagenes.leer()? {
            if hora > t && mejor.is_some() {
                break;
            }
            mejor = Some(s);
            if !exacta {
                break;
            }
        }
        if let Some(s) = mejor {
            copiar_datos(&s, &mut r.imagen)?;
        }
        Ok(())
    };
    let _ = buscar();
}

fn cargar(hwnd: HWND, ruta: &Path) {
    detener_preview(hwnd);
    let escala = con(|u| u.estilo.px(1000)).unwrap_or(1000) as u32;
    let bytes_archivo = std::fs::metadata(ruta).map_or(0, |m| m.len());
    let abierto = || -> Result<Recorte> {
        let clip = Clip::abrir(ruta)?;
        let medidas = clip.encajar(VISTA.2 as u32 * escala / 1000, VISTA.3 as u32 * escala / 1000);
        let imagenes = clip.imagenes(&MFVideoFormat_RGB32, medidas.0, medidas.1)?;
        let (desde, hasta) = (clip.claves[0], clip.duracion);
        let mut r = Recorte {
            clip,
            bytes_archivo,
            imagenes,
            medidas,
            imagen: vec![],
            desde,
            hasta,
            arrastre: 0,
            reproduciendo: None,
        };
        traer(&mut r, desde, true);
        Ok(r)
    };
    match abierto() {
        Ok(r) => {
            let voz = r.clip.tiene_voz();
            con(|u| u.trabajo = Trabajo::Recortar(Some(r)));
            unsafe {
                if let Ok(h) = GetDlgItem(hwnd, ID_VOZ as i32) {
                    let _ = ShowWindow(h, if voz { SW_SHOWNA } else { SW_HIDE });
                }
            }
            decir(hwnd, "Espacio para previsualizar con sonido • Arrastra los extremos para recortar", false);
        }
        Err(e) => decir(hwnd, format!("No se pudo abrir: {}", e.message()), true),
    }
}

fn mover(r: &mut Recorte, extremo: u8, t: i64, exacta: bool) {
    r.reproduciendo = None;
    if extremo == 1 {
        let tope = r.hasta - SEGUNDO;
        let c = r.clip.clave_cercana(t.min(tope));
        if c <= tope {
            r.desde = c;
        }
        traer(r, r.desde, exacta);
    } else {
        r.hasta = t.clamp((r.desde + SEGUNDO).min(r.clip.duracion), r.clip.duracion);
        traer(r, r.hasta - SEGUNDO / 60, exacta);
    }
}

/// Primer nombre libre para un recorte de ese clip.
fn ruta_recorte(clip: &Path, carpeta: &Path) -> PathBuf {
    let base = clip.file_stem().unwrap_or_default().to_string_lossy();
    let carpeta = clip.parent().unwrap_or(carpeta);
    let mut i = 1;
    loop {
        let n = if i == 1 { String::new() } else { format!("-{i}") };
        let ruta = carpeta.join(format!("recorte-{base}{n}.mp4"));
        if !ruta.exists() {
            return ruta;
        }
        i += 1;
    }
}

/// Deja el tramo en menos de 10 MB, en otro hilo. Si ya está en ello, lo cancela.
fn para_discord(hwnd: HWND) {
    let cancelado = con(|u| match &u.tarea {
        Some(t) => {
            t.cancelar.store(true, Ordering::Relaxed);
            true
        }
        None => false,
    });
    if cancelado != Some(false) {
        return;
    }
    detener_preview(hwnd);
    let voz = unsafe { IsDlgButtonChecked(hwnd, ID_VOZ as i32) == BST_CHECKED.0 };
    let empezo = con(|u| {
        let Trabajo::Recortar(Some(r)) = &u.trabajo else { return false };
        let (origen, desde, hasta) = (r.clip.ruta.clone(), r.desde, r.hasta);
        let destino = ruta_recorte(&origen, &u.carpeta);
        let avance = Arc::new(AtomicU32::new(0));
        let cancelar = Arc::new(AtomicBool::new(false));
        let resultado = Arc::new(Mutex::new(None));
        let (av, ca, re) = (avance.clone(), cancelar.clone(), resultado.clone());
        let hilo = std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let hacer = || -> Result<()> {
                let c = Clip::abrir(&origen)?;
                // Si el tramo ya cabe tal cual, no pierde calidad.
                exportar(&c, &destino, desde, hasta, voz)?;
                if std::fs::metadata(&destino).is_ok_and(|m| m.len() <= TOPE_DISCORD) {
                    return Ok(());
                }
                let progreso = |p: f64| av.store((p * 100.0) as u32, Ordering::Relaxed);
                comprimir(&c, &destino, desde, hasta, voz, TOPE_DISCORD, progreso, &ca)
            };
            let r = hacer().map_err(|e| e.message());
            if r.is_err() {
                let _ = std::fs::remove_file(&destino);
            }
            *re.lock().unwrap() = Some(r.map(|()| destino));
        });
        u.tarea = Some(Tarea { avance, cancelar, resultado, hilo });
        true
    });
    if empezo == Some(true) {
        boton_discord(hwnd, true);
        decir(hwnd, "Preparando para Discord", false);
        unsafe {
            SetTimer(hwnd, 3, 200, None);
        }
    } else {
        decir(hwnd, "Primero elige un clip", true);
    }
}

fn boton_discord(hwnd: HWND, trabajando: bool) {
    unsafe {
        if let Ok(h) = GetDlgItem(hwnd, ID_DISCORD as i32) {
            let _ = SetWindowTextW(h, if trabajando { w!("Cancelar") } else { w!("Discord 10 MB") });
            let _ = InvalidateRect(h, None, false);
        }
    }
}

fn mirar_tarea(hwnd: HWND) {
    let fin = con(|u| {
        let t = u.tarea.as_ref()?;
        // Si el hilo se cae sin dejar resultado, tampoco hay que quedarse esperando.
        let r = t.resultado.lock().unwrap().take();
        if r.is_none() && !t.hilo.is_finished() {
            return None;
        }
        u.tarea = None;
        Some(r.unwrap_or_else(|| Err("fallo inesperado".into())))
    });
    match fin.flatten() {
        None => {
            let p = con(|u| u.tarea.as_ref().map_or(0, |t| t.avance.load(Ordering::Relaxed))).unwrap_or(0);
            if p > 0 {
                decir(hwnd, format!("Comprimiendo para Discord: {p} %"), false);
            }
        }
        Some(r) => {
            unsafe {
                let _ = KillTimer(hwnd, 3);
            }
            boton_discord(hwnd, false);
            match r {
                Err(e) => decir(hwnd, format!("No se pudo preparar: {e}"), true),
                Ok(ruta) => {
                    let mb = std::fs::metadata(&ruta).map_or(0.0, |m| m.len() as f64 / 1e6);
                    if copiar_archivo(hwnd, &ruta).is_ok() {
                        decir(hwnd, format!("Listo y copiado ({mb:.1} MB). Pégalo en Discord con Ctrl+V"), false)
                    } else {
                        decir(hwnd, format!("Guardado ({mb:.1} MB), pero no se pudo copiar"), true)
                    }
                }
            }
        }
    }
}

fn exportar_recorte(hwnd: HWND, copiar: bool) {
    detener_preview(hwnd);
    let voz = unsafe { IsDlgButtonChecked(hwnd, ID_VOZ as i32) == BST_CHECKED.0 };
    unsafe {
        SetCursor(LoadCursorW(None, IDC_WAIT).unwrap_or_default());
    }
    let r = con(|u| {
        let Trabajo::Recortar(Some(r)) = &u.trabajo else { return None };
        let ruta = ruta_recorte(&r.clip.ruta, &u.carpeta);
        let r = exportar(&r.clip, &ruta, r.desde, r.hasta, voz);
        if r.is_err() {
            let _ = std::fs::remove_file(&ruta);
        }
        Some(r.map(|()| ruta))
    });
    match r.flatten() {
        None => decir(hwnd, "Primero elige un clip", true),
        Some(Err(e)) => decir(hwnd, format!("No se pudo recortar: {}", e.message()), true),
        Some(Ok(ruta)) => {
            let nombre = ruta.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let mb = std::fs::metadata(&ruta).map_or(0.0, |m| m.len() as f64 / 1e6);
            if !copiar {
                decir(hwnd, format!("Guardado: {nombre}, {mb:.1} MB"), false)
            } else if copiar_archivo(hwnd, &ruta).is_ok() {
                decir(hwnd, format!("Copiado ({mb:.1} MB). Pégalo en Discord con Ctrl+V"), false)
            } else {
                decir(hwnd, format!("Guardado, pero no se pudo copiar: {nombre}"), true)
            }
        }
    }
}

// --- Galería de clips ---

fn construir_items_galeria(carpeta: &Path) -> Vec<ItemGaleria> {
    let mut brutos = listar_mp4_recursivo(carpeta);
    brutos.sort_by(|a, b| b.2.cmp(&a.2));
    brutos
        .into_iter()
        .map(|(ruta, bytes, _)| {
            let nombre = ruta
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let padre = ruta.parent().unwrap_or(carpeta);
            let juego = if padre != carpeta {
                padre
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else if nombre.starts_with("escuadra-") {
                "Escuadra".into()
            } else {
                "General".into()
            };
            let favorito = nombre.contains("[FAV]") || nombre.starts_with("fav-");
            ItemGaleria { ruta, nombre, juego, mb: bytes as f64 / 1e6, favorito }
        })
        .collect()
}

fn actualizar_miniatura_galeria() {
    let datos = con(|u| {
        let escala = u.estilo.px(1000) as u32;
        let Trabajo::Galeria(g) = &u.trabajo else { return None };
        let idx = *g.filtrados.get(g.elegido)?;
        Some((g.todos.get(idx)?.ruta.clone(), escala))
    })
    .flatten();

    let mini = datos.and_then(|(ruta, escala)| {
        let clip = Clip::abrir(&ruta).ok()?;
        let med = clip.encajar(376 * escala / 1000, 212 * escala / 1000);
        let lector = clip.imagenes(&MFVideoFormat_RGB32, med.0, med.1).ok()?;
        let mitad = clip.clave_cercana(clip.duracion / 2);
        let _ = lector.ir_a(mitad);
        let (_, muestra) = lector.leer().ok()??;
        let mut buf = Vec::new();
        copiar_datos(&muestra, &mut buf).ok()?;
        Some((med, buf, clip.duracion as f64 / SEGUNDO as f64, clip.ancho, clip.alto))
    });

    con(|u| {
        if let Trabajo::Galeria(g) = &mut u.trabajo {
            g.miniatura = mini;
        }
    });
}

fn recargar_galeria(hwnd: HWND) {
    con(|u| {
        let carpeta = u.carpeta.clone();
        if let Trabajo::Galeria(g) = &mut u.trabajo {
            g.todos = construir_items_galeria(&carpeta);
            g.aplicar_filtro();
        }
    });
    actualizar_miniatura_galeria();
    actualizar_boton_fav(hwnd);
    repintar(hwnd);
}

impl Galeria {
    fn aplicar_filtro(&mut self) {
        self.filtrados = self
            .todos
            .iter()
            .enumerate()
            .filter(|(_, it)| !self.solo_favoritos || it.favorito)
            .filter(|(_, it)| !self.por_revisar || (!it.favorito && it.nombre.contains("_marca")))
            .map(|(i, _)| i)
            .collect();
        if self.elegido >= self.filtrados.len() {
            self.elegido = self.filtrados.len().saturating_sub(1);
        }
        if self.elegido < self.desplazamiento {
            self.desplazamiento = self.elegido;
        } else if self.elegido >= self.desplazamiento + 8 {
            self.desplazamiento = self.elegido + 1 - 8;
        }
    }
}

fn actualizar_boton_fav(hwnd: HWND) {
    let es_fav = con(|u| {
        let Trabajo::Galeria(g) = &u.trabajo else { return false };
        g.filtrados
            .get(g.elegido)
            .and_then(|&i| g.todos.get(i))
            .is_some_and(|it| it.favorito)
    }) == Some(true);
    unsafe {
        if let Ok(h) = GetDlgItem(hwnd, ID_FAV as i32) {
            let txt = if es_fav { w!("★ Quitar fav") } else { w!("☆ Favorito") };
            let _ = SetWindowTextW(h, txt);
            let _ = InvalidateRect(h, None, false);
        }
    }
}

fn alternar_favorito_galeria(hwnd: HWND) {
    let cambio = con(|u| {
        let Trabajo::Galeria(g) = &mut u.trabajo else { return None };
        let &idx = g.filtrados.get(g.elegido)?;
        let item = g.todos.get(idx)?;
        let padre = item.ruta.parent()?;
        let nuevo_nombre = if item.favorito {
            item.nombre.replace(" [FAV]", "").replace("[FAV]", "").trim_start_matches("fav-").to_string()
        } else {
            let base = item.ruta.file_stem()?.to_string_lossy();
            format!("{base} [FAV].mp4")
        };
        let nueva_ruta = padre.join(&nuevo_nombre);
        std::fs::rename(&item.ruta, &nueva_ruta).ok()?;
        Some(!item.favorito)
    })
    .flatten();

    match cambio {
        Some(true) => {
            recargar_galeria(hwnd);
            decir(hwnd, "Marcado como ★ Favorito (protegido frente a auto-limpieza)", false);
        }
        Some(false) => {
            recargar_galeria(hwnd);
            decir(hwnd, "Quitado de favoritos", false);
        }
        None => decir(hwnd, "No se pudo cambiar el estado de favorito", true),
    }
}

fn borrar_de_galeria(hwnd: HWND) {
    // Fuera de `con`: si Windows pregunta algo, la ventana tiene que seguir viva.
    let elegido = con(|u| {
        let Trabajo::Galeria(g) = &u.trabajo else { return None };
        let &idx = g.filtrados.get(g.elegido)?;
        Some(g.todos.get(idx)?.ruta.clone())
    });
    let borrado = elegido.flatten().filter(|r| a_la_papelera(hwnd, r));
    if borrado.is_some() {
        recargar_galeria(hwnd);
        decir(hwnd, "Clip enviado a la papelera", false);
    } else {
        decir(hwnd, "No se borró ningún clip", true);
    }
}

/// Manda el archivo a la papelera. Si ese disco no tiene, Windows pregunta antes de borrarlo.
fn a_la_papelera(hwnd: HWND, ruta: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    // La lista de archivos acaba en dos ceros.
    let lista: Vec<u16> = ruta.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(lista.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() && !ruta.exists() }
}

// --- Escuadra: unión ---

fn botones_de_sonido(hwnd: HWND) {
    let nombres: Vec<String> = con(|u| match &u.trabajo {
        Trabajo::Unir(t) => t.angulos.iter().map(|a| a.nombre.clone()).collect(),
        _ => vec![],
    })
    .unwrap_or_default();
    unsafe {
        for i in 0..9 {
            let Ok(h) = GetDlgItem(hwnd, (G_SONIDO + i) as i32) else { continue };
            let nombre = nombres.get(i).cloned().unwrap_or_default();
            let _ = SetWindowTextW(h, &HSTRING::from(nombre));
            let _ = ShowWindow(h, if i < nombres.len() { SW_SHOWNA } else { SW_HIDE });
            SendMessageW(h, BM_SETCHECK, WPARAM((i == 0) as usize), LPARAM(0));
            let e = con(|u| u.estilo);
            if let (Some(e), true) = (e, i < nombres.len()) {
                let an = 706 / nombres.len() as i32;
                let c = e.caja(27 + i as i32 * an, 93, an, 28);
                let (an, al) = (c.right - c.left, c.bottom - c.top);
                let _ = SetWindowPos(h, None, c.left, c.top, an, al, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
    repintar(hwnd);
}

fn poner_angulos(hwnd: HWND, rutas: &[PathBuf]) {
    let angulos: Vec<Angulo> = rutas.iter().filter_map(|r| leer_angulo(r)).collect();
    let raros = rutas.len() - angulos.len();
    if raros > 0 {
        return decir(hwnd, "Hay clips que no son de escuadra, o les cambiaron el nombre", true);
    }
    usar(hwnd, angulos);
}

fn usar(hwnd: HWND, mut angulos: Vec<Angulo>) {
    angulos.sort_by(|a, b| a.nombre.cmp(&b.nombre));
    let n = angulos.len();
    con(|u| {
        if let Trabajo::Unir(t) = &mut u.trabajo {
            (t.angulos, t.sonido, t.hecho) = (angulos, 0, None);
        }
    });
    botones_de_sonido(hwnd);
    match n {
        0 | 1 => decir(hwnd, "Elige los clips del mismo momento: el tuyo y los de tus amigos", false),
        _ => decir(hwnd, format!("{n} clips del mismo momento. Elige de quién es el sonido"), false),
    }
}

fn empezar_union(hwnd: HWND) {
    let r = con(|u| {
        let carpeta = u.carpeta.clone();
        let Trabajo::Unir(t) = &mut u.trabajo else { return false };
        if t.hilo.is_some() || t.angulos.len() < 2 {
            return false;
        }
        let (angulos, sonido) = (t.angulos.clone(), t.sonido);
        let (avance, cancelar, resultado) =
            (t.avance.clone(), t.cancelar.clone(), t.resultado.clone());
        avance.store(0, Ordering::Relaxed);
        cancelar.store(false, Ordering::Relaxed);
        t.hilo = Some(std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let ruta = carpeta.join(format!("escuadra-{}-unido.mp4", angulos[0].clave));
            let _ = std::fs::create_dir_all(&carpeta);
            let parcial = ruta.with_file_name(format!("uniendo-{}.mp4", std::process::id()));
            let progreso = |p: f64| avance.store((p * 1000.0) as u32, Ordering::Relaxed);
            let r = unir(&angulos, sonido, &parcial, progreso, &cancelar)
                .map_err(|e| e.message())
                .and_then(|()| std::fs::rename(&parcial, &ruta).map_err(|e| e.to_string()));
            if r.is_err() {
                let _ = std::fs::remove_file(&parcial);
            }
            *resultado.lock().unwrap() = Some(r.map(|()| ruta));
        }));
        true
    });
    if r == Some(true) {
        decir(hwnd, "Uniendo", false);
        unsafe {
            SetTimer(hwnd, 1, 200, None);
        }
    } else {
        decir(hwnd, "Elige al menos dos clips del mismo momento", true);
    }
}

fn mirar_union(hwnd: HWND) {
    let fin = con(|u| {
        let Trabajo::Unir(t) = &mut u.trabajo else { return None };
        let r = t.resultado.lock().unwrap().take()?;
        if let Some(h) = t.hilo.take() {
            let _ = h.join();
        }
        t.hecho = r.as_ref().ok().cloned();
        Some(r)
    })
    .flatten();
    if let Some(r) = fin {
        unsafe {
            let _ = KillTimer(hwnd, 1);
        }
        match r {
            Ok(p) => {
                let mb = std::fs::metadata(p).map_or(0.0, |m| m.len() as f64 / 1e6);
                decir(hwnd, format!("Listo: {mb:.0} MB. Ya puedes verlo o copiarlo"), false)
            }
            Err(e) => decir(hwnd, format!("No se pudo unir: {e}"), true),
        }
    }
    repintar(hwnd);
}

fn orden(hwnd: HWND, id: usize) {
    let tipo_trab = con(|u| match &u.trabajo {
        Trabajo::Recortar(_) => 0,
        Trabajo::Unir(_) => 1,
        Trabajo::Galeria(_) => 2,
    })
    .unwrap_or(0);
    let ocupado = con(|u| {
        matches!(&u.trabajo, Trabajo::Unir(t) if t.hilo.is_some())
            || (u.tarea.is_some() && id != ID_DISCORD)
    }) == Some(true);
    if ocupado {
        return;
    }
    let hecho = con(|u| match &u.trabajo {
        Trabajo::Unir(t) => t.hecho.clone(),
        Trabajo::Recortar(r) => r.as_ref().map(|r| r.clip.ruta.clone()),
        Trabajo::Galeria(g) => g.filtrados.get(g.elegido).and_then(|&i| g.todos.get(i)).map(|it| it.ruta.clone()),
    })
    .flatten();

    match id {
        ID_PLAY => alternar_preview(hwnd),
        ID_FAV => alternar_favorito_galeria(hwnd),
        ID_BORRAR_GAL => borrar_de_galeria(hwnd),
        ID_DISCORD => para_discord(hwnd),
        ID_SOLO_FAV | ID_POR_REVISAR => {
            // Los dos filtros se excluyen.
            let otro = if id == ID_SOLO_FAV { ID_POR_REVISAR } else { ID_SOLO_FAV };
            let marcado = unsafe {
                let _ = CheckDlgButton(hwnd, otro as i32, BST_UNCHECKED);
                IsDlgButtonChecked(hwnd, id as i32) == BST_CHECKED.0
            };
            con(|u| {
                if let Trabajo::Galeria(g) = &mut u.trabajo {
                    g.solo_favoritos = marcado && id == ID_SOLO_FAV;
                    g.por_revisar = marcado && id == ID_POR_REVISAR;
                    g.elegido = 0;
                    g.desplazamiento = 0;
                    g.aplicar_filtro();
                }
            });
            actualizar_miniatura_galeria();
            actualizar_boton_fav(hwnd);
            repintar(hwnd);
        }
        ID_RECORTAR_GAL => {
            if let Some(r) = hecho {
                let _ = std::env::current_exe()
                    .and_then(|e| std::process::Command::new(e).arg("--recortar").arg(r).spawn());
            } else {
                decir(hwnd, "Elige primero un clip de la lista", true);
            }
        }
        ID_OTRO => {
            let carpeta = con(|u| u.carpeta.clone()).unwrap_or_default();
            let elegidos = elegir_archivos(hwnd, &carpeta, tipo_trab == 1);
            match (tipo_trab, elegidos.first()) {
                (_, None) => {}
                (0, Some(r)) => cargar(hwnd, r),
                (1, _) => poner_angulos(hwnd, &elegidos),
                _ => {}
            }
        }
        ID_VER => match hecho {
            Some(r) => abrir(&r),
            None => decir(hwnd, "Todavía no hay nada que ver", true),
        },
        ID_COPIAR if tipo_trab == 0 => exportar_recorte(hwnd, true),
        ID_COPIAR => match hecho.map(|r| copiar_archivo(hwnd, &r)) {
            Some(Ok(())) => decir(hwnd, "Copiado al portapapeles. Pégalo en Discord con Ctrl+V", false),
            Some(Err(_)) => decir(hwnd, "No se pudo copiar", true),
            None => decir(hwnd, "Primero elige o une un clip", true),
        },
        ID_GUARDAR => exportar_recorte(hwnd, false),
        ID_UNIR => empezar_union(hwnd),
        ID_ABRIR => abrir(&con(|u| u.carpeta.clone()).unwrap_or_default()),
        G_SONIDO..=1108 => {
            con(|u| {
                if let Trabajo::Unir(t) = &mut u.trabajo {
                    t.sonido = id - G_SONIDO;
                }
            });
        }
        _ => {}
    }
}

fn x_de(t: i64, duracion: i64) -> i32 {
    BARRA.0 + (BARRA.2 as f64 * t as f64 / duracion.max(1) as f64) as i32
}

fn pintar_dib(dc: HDC, caja: RECT, an: i32, al: i32, datos: &[u8]) {
    if datos.len() < (an * al * 4) as usize {
        return;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: an,
            biHeight: -al,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let x = caja.left + (caja.right - caja.left - an) / 2;
    let y = caja.top + (caja.bottom - caja.top - al) / 2;
    unsafe {
        SetDIBitsToDevice(
            dc,
            x,
            y,
            an as u32,
            al as u32,
            0,
            0,
            0,
            al as u32,
            datos.as_ptr() as *const c_void,
            &info,
            DIB_RGB_COLORS,
        );
    }
}

fn pintar(dc: HDC, hwnd: HWND, u: &Ui) {
    let e = &u.estilo;
    pintar_fondo(dc, hwnd);
    let acento = color_acento();

    let y_mensaje = match &u.trabajo {
        Trabajo::Recortar(r) => {
            {
                let l = Lienzo::nuevo(dc);
                l.cristal_destacado(e.caja(VISTA.0 - 2, VISTA.1 - 2, VISTA.2 + 4, VISTA.3 + 4), e.px(8));
            }
            rellenar(dc, e.caja(VISTA.0, VISTA.1, VISTA.2, VISTA.3), 0x0A090F);
            let Some(r) = r else {
                let c = e.caja(VISTA.0, VISTA.1, VISTA.2, VISTA.3);
                texto(dc, c, "Pulsa Otro clip para elegir uno", e.normal, SUAVE, DT_CENTER);
                texto(dc, e.caja(24, 478, 700, 22), &u.mensaje.0, e.chica, if u.mensaje.1 { AMBAR } else { SUAVE }, DT_LEFT);
                return;
            };
            pintar_dib(
                dc,
                e.caja(VISTA.0, VISTA.1, VISTA.2, VISTA.3),
                r.medidas.0 as i32,
                r.medidas.1 as i32,
                &r.imagen,
            );
            let (bx, by, ban, bal) = BARRA;
            let d = r.clip.duracion;
            let (a, b) = (x_de(r.desde, d), x_de(r.hasta, d));
            {
                let l = Lienzo::nuevo(dc);
                l.cristal(e.caja(bx, by + 8, ban, bal - 16), e.px(6));
                l.degradado(e.caja(a, by + 8, (b - a).max(1), bal - 16), e.px(3), 0xFF00_0000 | acento, 0xFFB01234);
                for x in [a, b] {
                    l.redondo(e.caja(x - 5, by, 10, bal), e.px(4), ORO);
                }
                if let Some((ini, base_t, _)) = &r.reproduciendo {
                    let actual = (*base_t + (ini.elapsed().as_nanos() / 100) as i64).min(r.hasta);
                    let px_act = x_de(actual, d);
                    l.redondo(e.caja(px_act - 1, by - 2, 3, bal + 4), e.px(1), 0xFFFFFF);
                }
            }
            let y = by + bal + 4;
            let (i, f) = (tiempo(r.desde), tiempo(r.hasta));
            texto(dc, e.caja(24, y, 100, 20), &i, e.fuerte, TEXTO, DT_LEFT);
            texto(dc, e.caja(636, y, 100, 20), &f, e.fuerte, TEXTO, DT_RIGHT);

            let prop = (r.hasta - r.desde).max(1) as f64 / d.max(1) as f64;
            let est_mb = (r.bytes_archivo as f64 / 1e6) * prop;
            let discord = if est_mb <= 9.8 {
                format!("Quedan {}  •  ~{est_mb:.1} MB (Entra en Discord <10 MB)", tiempo(r.hasta - r.desde))
            } else {
                format!("Quedan {}  •  ~{est_mb:.1} MB (Para Discord gratis, usa Discord 10 MB)", tiempo(r.hasta - r.desde))
            };
            let col_est = if est_mb <= 9.8 { ORO } else { AMBAR };
            texto(dc, e.caja(126, y, 508, 20), &discord, e.chica, col_est, DT_CENTER);
            y + 24
        }
        Trabajo::Unir(t) => {
            texto(dc, e.caja(24, 16, 700, 34), "Unir clips de escuadra", e.titulo, TEXTO, DT_LEFT);
            texto(dc, e.caja(24, 66, 700, 20), "Sonido de", e.fuerte, ORO, DT_LEFT);
            {
                let l = Lienzo::nuevo(dc);
                l.cristal(e.caja(24, 90, 712, 34), e.px(8));
                if t.hilo.is_some() {
                    let p = t.avance.load(Ordering::Relaxed) as i32;
                    l.cristal(e.caja(24, 144, 712, 8), e.px(4));
                    l.redondo(e.caja(24, 144, (712 * p / 1000).max(8), 8), e.px(4), acento);
                }
            }
            if t.angulos.is_empty() {
                texto(dc, e.caja(36, 90, 690, 34), "Sin clips", e.normal, SUAVE, DT_LEFT);
            }
            164
        }
        Trabajo::Galeria(g) => {
            texto(dc, e.caja(24, 14, 340, 30), "Galería de clips", e.titulo, TEXTO, DT_LEFT);
            let total_txt = format!("{} clips", g.filtrados.len());
            texto(dc, e.caja(220, 18, 120, 24), &total_txt, e.normal, ORO, DT_RIGHT);

            {
                let l = Lienzo::nuevo(dc);
                // Lista izquierda (320 x 376)
                l.cristal_destacado(e.caja(24, 52, 320, 376), e.px(8));
                // Panel vista previa derecha (380 x 216)
                l.cristal_destacado(e.caja(356, 52, 380, 216), e.px(8));

                for vis in 0..8usize {
                    let pos = g.desplazamiento + vis;
                    if pos >= g.filtrados.len() {
                        break;
                    }
                    let ry = 58 + (vis as i32) * 45;
                    let rc = e.caja(30, ry, 308, 41);
                    if pos == g.elegido {
                        l.degradado(rc, e.px(6), 0xFF00_0000 | acento, 0xFF8C1430);
                        l.contorno_alfa(rc, e.px(6), 0x38FFFFFF, 1.0);
                    } else {
                        l.redondo_alfa(rc, e.px(6), 0x55161822);
                    }
                }
            }

            rellenar(dc, e.caja(358, 54, 376, 212), 0x0A090F);

            if g.filtrados.is_empty() {
                texto(
                    dc,
                    e.caja(34, 210, 300, 30),
                    if g.por_revisar { "No queda ningún momento por revisar" } else { "Todavía no hay clips aquí" },
                    e.normal,
                    SUAVE,
                    DT_CENTER,
                );
            } else {
                for vis in 0..8usize {
                    let pos = g.desplazamiento + vis;
                    let Some(&idx) = g.filtrados.get(pos) else { break };
                    let it = &g.todos[idx];
                    let ry = 58 + (vis as i32) * 45;
                    let estrella = if it.favorito { "★ " } else { "" };
                    let limpio = it.nombre.trim_end_matches(".mp4").replace(" [FAV]", "");
                    let tit = format!("{estrella}[{}] {limpio}", it.juego);
                    let col_t = if pos == g.elegido { 0xFFFFFF } else { TEXTO };
                    texto(dc, e.caja(38, ry + 3, 232, 19), &tit, e.fuerte, col_t, DT_LEFT | DT_END_ELLIPSIS);
                    let sub = format!("{:.1} MB", it.mb);
                    let col_s = if pos == g.elegido { 0xFFF2C6 } else { ORO };
                    texto(dc, e.caja(270, ry + 11, 60, 19), &sub, e.chica, col_s, DT_RIGHT);
                }

                if let Some(&idx) = g.filtrados.get(g.elegido) {
                    let it = &g.todos[idx];
                    if let Some(((mw, mh), buf, seg, w, h)) = &g.miniatura {
                        pintar_dib(dc, e.caja(358, 54, 376, 212), *mw as i32, *mh as i32, buf);
                        let det = format!(
                            "{}  •  {w}×{h}  •  {seg:.1} s  •  {:.1} MB{}",
                            it.juego,
                            it.mb,
                            if it.favorito { "  •  ★ Favorito" } else { "" }
                        );
                        texto(dc, e.caja(356, 278, 380, 22), &det, e.fuerte, ORO, DT_LEFT | DT_END_ELLIPSIS);
                    }
                    texto(
                        dc,
                        e.caja(356, 302, 380, 20),
                        &it.nombre,
                        e.normal,
                        TEXTO,
                        DT_LEFT | DT_END_ELLIPSIS,
                    );
                    let aviso_dc = if it.mb <= 9.8 {
                        "Listo para pegar directo en Discord gratis (< 10 MB)"
                    } else {
                        "Supera 10 MB: en Recortar puedes dejarlo listo para Discord"
                    };
                    texto(
                        dc,
                        e.caja(356, 326, 380, 20),
                        aviso_dc,
                        e.chica,
                        if it.mb <= 9.8 { SUAVE } else { AMBAR },
                        DT_LEFT | DT_END_ELLIPSIS,
                    );
                }
            }
            436
        }
    };
    let color = if u.mensaje.1 { AMBAR } else { SUAVE };
    texto(dc, e.caja(24, y_mensaje, 712, 20), &u.mensaje.0, e.chica, color, DT_LEFT | DT_END_ELLIPSIS);
}

fn raton(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) {
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);

    // Interacción con la lista de Galería (clic y rueda del ratón)
    let en_galeria = con(|u| matches!(u.trabajo, Trabajo::Galeria(_))) == Some(true);
    if en_galeria {
        let mut cambio_sel = false;
        if msg == WM_LBUTTONDOWN {
            con(|u| {
                let e = u.estilo;
                let Trabajo::Galeria(g) = &mut u.trabajo else { return };
                let lista = e.caja(30, 58, 308, 8 * 45);
                if x >= lista.left && x <= lista.right && y >= lista.top && y < lista.bottom {
                    let fila = ((y - lista.top) / e.px(45).max(1)) as usize;
                    let nuevo = g.desplazamiento + fila;
                    if nuevo < g.filtrados.len() && nuevo != g.elegido {
                        g.elegido = nuevo;
                        cambio_sel = true;
                    }
                }
            });
        } else if msg == WM_MOUSEWHEEL {
            let delta = ((wp.0 >> 16) as i16) as i32;
            con(|u| {
                let Trabajo::Galeria(g) = &mut u.trabajo else { return };
                if g.filtrados.is_empty() {
                    return;
                }
                if delta < 0 && g.elegido + 1 < g.filtrados.len() {
                    g.elegido += 1;
                    g.aplicar_filtro();
                    cambio_sel = true;
                } else if delta > 0 && g.elegido > 0 {
                    g.elegido -= 1;
                    g.aplicar_filtro();
                    cambio_sel = true;
                }
            });
        }
        if cambio_sel {
            actualizar_miniatura_galeria();
            actualizar_boton_fav(hwnd);
            repintar(hwnd);
        }
        return;
    }

    let cambio = con(|u| {
        let e = u.estilo;
        let Trabajo::Recortar(Some(r)) = &mut u.trabajo else { return false };
        let d = r.clip.duracion;
        let b = e.caja(BARRA.0, BARRA.1, BARRA.2, BARRA.3);
        let t = ((x - b.left) as f64 / (b.right - b.left) as f64 * d as f64) as i64;
        match msg {
            WM_LBUTTONDOWN => {
                if y < b.top - e.px(6) || y > b.bottom + e.px(6) {
                    return false;
                }
                r.arrastre = if (t - r.desde).abs() <= (t - r.hasta).abs() { 1 } else { 2 };
                unsafe {
                    SetCapture(hwnd);
                }
                mover(r, r.arrastre, t, false);
            }
            WM_MOUSEMOVE if r.arrastre > 0 => mover(r, r.arrastre, t, false),
            WM_LBUTTONUP if r.arrastre > 0 => {
                mover(r, r.arrastre, t, true);
                r.arrastre = 0;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            _ => return false,
        }
        true
    });
    if cambio == Some(true) {
        detener_preview(hwnd);
        repintar(hwnd);
    }
}

fn teclado_especial(hwnd: HWND, tecla: VIRTUAL_KEY) -> bool {
    let modo = con(|u| match &u.trabajo {
        Trabajo::Recortar(_) => 0,
        Trabajo::Galeria(_) => 2,
        _ => 1,
    })
    .unwrap_or(1);

    if modo == 0 {
        if tecla == VK_SPACE {
            alternar_preview(hwnd);
            return true;
        }
        if tecla == VK_LEFT || tecla == VK_RIGHT {
            detener_preview(hwnd);
            let derecha = tecla == VK_RIGHT;
            let mayus = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let hecho = con(|u| {
                let Trabajo::Recortar(Some(r)) = &mut u.trabajo else { return false };
                if mayus {
                    let paso = if derecha { SEGUNDO / 10 } else { -SEGUNDO / 10 };
                    mover(r, 2, r.hasta + paso, true);
                } else {
                    let c = &r.clip.claves;
                    let i = c.iter().position(|&k| k == r.desde).unwrap_or(0);
                    let j = if derecha { (i + 1).min(c.len() - 1) } else { i.saturating_sub(1) };
                    mover(r, 1, c[j], true);
                }
                true
            }) == Some(true);
            if hecho {
                repintar(hwnd);
            }
            return hecho;
        }
    } else if modo == 2 && (tecla == VK_UP || tecla == VK_DOWN) {
        let mut cambio = false;
        con(|u| {
            let Trabajo::Galeria(g) = &mut u.trabajo else { return };
            if tecla == VK_DOWN && g.elegido + 1 < g.filtrados.len() {
                g.elegido += 1;
                g.aplicar_filtro();
                cambio = true;
            } else if tecla == VK_UP && g.elegido > 0 {
                g.elegido -= 1;
                g.aplicar_filtro();
                cambio = true;
            }
        });
        if cambio {
            actualizar_miniatura_galeria();
            actualizar_boton_fav(hwnd);
            repintar(hwnd);
        }
        return true;
    }
    false
}

fn colocar(hwnd: HWND) {
    let Some((e, controles)) = con(|u| (u.estilo, u.controles.clone())) else { return };
    for (h, [x, y, an, al]) in controles {
        let r = e.caja(x, y, an, al);
        unsafe {
            let (an, al) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(h, None, r.left, r.top, an, al, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    if con(|u| matches!(u.trabajo, Trabajo::Unir(_))) == Some(true) {
        botones_de_sonido(hwnd);
    }
}

unsafe extern "system" fn proceso(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if (wp.0 >> 16) as u32 == BN_CLICKED => orden(hwnd, wp.0 & 0xffff),
        WM_NOTIFY => {
            let n = &*(lp.0 as *const NMCUSTOMDRAW);
            if n.hdr.code == NM_CUSTOMDRAW {
                if n.dwDrawStage == CDDS_PREERASE || n.dwDrawStage == CDDS_PREPAINT {
                    if let Some(e) = con(|u| u.estilo) {
                        let tipo = match n.hdr.idFrom {
                            ID_VOZ | ID_SOLO_FAV | ID_POR_REVISAR => Control::Interruptor { en_tarjeta: false },
                            ID_GUARDAR | ID_UNIR => Control::Principal(None, false),
                            ID_COPIAR if con(|u| matches!(u.trabajo, Trabajo::Galeria(_))) == Some(true) => {
                                Control::Principal(None, false)
                            }
                            G_SONIDO.. => Control::Opcion { en_tarjeta: false },
                            _ => Control::Boton { en_tarjeta: false },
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
            con(|u| sin_parpadeo(dc, ps.rcPaint, |dc| pintar(dc, hwnd, u)));
            let _ = EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | WM_MOUSEWHEEL => raton(hwnd, msg, wp, lp),
        WM_TIMER => {
            match wp.0 {
                2 => paso_preview(hwnd),
                3 => mirar_tarea(hwnd),
                _ => mirar_union(hwnd),
            }
        }
        WM_DPICHANGED => {
            let nuevo = Estilo::nuevo(wp.0 as u32 & 0xffff);
            con(|u| std::mem::replace(&mut u.estilo, nuevo).soltar());
            let r = &*(lp.0 as *const RECT);
            let (an, al) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, an, al, SWP_NOZORDER | SWP_NOACTIVATE);
            colocar(hwnd);
            repintar(hwnd);
        }
        WM_DESTROY => {
            detener_preview(hwnd);
            if let Some(t) = con(|u| u.tarea.take()).flatten() {
                t.cancelar.store(true, Ordering::Relaxed);
                let _ = t.hilo.join();
            }
            let hilo = con(|u| match &mut u.trabajo {
                Trabajo::Unir(t) => {
                    t.cancelar.store(true, Ordering::Relaxed);
                    t.hilo.take()
                }
                _ => None,
            });
            if let Some(h) = hilo.flatten() {
                let _ = h.join();
            }
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

fn ejecutar(
    titulo: PCWSTR,
    alto: i32,
    trabajo: Trabajo,
    botones: &[(&str, i32, usize, [i32; 4])],
    al_abrir: impl FnOnce(HWND),
) -> Result<()> {
    let cfg = Config::cargar();
    estilos_visuales();
    iniciar();
    fijar_tema(cfg.tema);
    unsafe {
        let escala = GetDpiForSystem();
        let estilo = Estilo::nuevo(escala);
        let modulo: HINSTANCE = GetModuleHandleW(None)?.into();
        let clase = w!("InstanteEditor");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proceso),
            hInstance: modulo,
            hIcon: crear_icono(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: clase,
            ..Default::default()
        });
        let marco = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut r = estilo.caja(0, 0, ANCHO, alto);
        AdjustWindowRectExForDpi(&mut r, marco, false, WINDOW_EX_STYLE(0), escala)?;
        let (an, al) = (r.right - r.left, r.bottom - r.top);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            clase,
            titulo,
            marco,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            an,
            al,
            None,
            None,
            modulo,
            None,
        )?;
        vestir(hwnd);
        let mut controles = vec![];
        for (t, tipo, id, caja) in botones {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                &HSTRING::from(*t),
                WS_CHILD
                    | WS_TABSTOP
                    | if *id >= G_SONIDO { WINDOW_STYLE(0) } else { WS_VISIBLE }
                    | if *id > G_SONIDO { WINDOW_STYLE(0) } else { WS_GROUP }
                    | WINDOW_STYLE(*tipo as u32),
                0,
                0,
                0,
                0,
                hwnd,
                HMENU(*id as *mut c_void),
                modulo,
                None,
            )?;
            controles.push((h, *caja));
        }
        let carpeta = cfg.carpeta;
        UI.with(|u| {
            *u.borrow_mut() =
                Some(Ui { estilo, controles, trabajo, tarea: None, carpeta, mensaje: Default::default() })
        });
        let _ = CheckDlgButton(hwnd, ID_VOZ as i32, BST_CHECKED);
        colocar(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        al_abrir(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let tecla = VIRTUAL_KEY(msg.wParam.0 as u16);
            if msg.message == WM_KEYDOWN && teclado_especial(hwnd, tecla) {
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

fn ultimo_clip(carpeta: &Path) -> Option<PathBuf> {
    listar_mp4_recursivo(carpeta)
        .into_iter()
        .max_by_key(|(_, _, t)| *t)
        .map(|(r, _, _)| r)
}

pub fn recortar(ruta: PathBuf) -> Result<()> {
    let ruta = Some(ruta)
        .filter(|r| !r.as_os_str().is_empty())
        .or_else(|| ultimo_clip(&Config::cargar().carpeta));
    let y = 518;
    let botones = [
        ("Otro clip", BS_PUSHBUTTON, ID_OTRO, [24, y, 84, 34]),
        ("▶ Previsualizar", BS_PUSHBUTTON, ID_PLAY, [114, y, 126, 34]),
        ("Mi voz", BS_AUTOCHECKBOX, ID_VOZ, [250, y + 4, 92, 26]),
        ("Ver entero", BS_PUSHBUTTON, ID_VER, [348, y, 90, 34]),
        ("Copiar", BS_PUSHBUTTON, ID_COPIAR, [444, y, 72, 34]),
        ("Discord 10 MB", BS_PUSHBUTTON, ID_DISCORD, [522, y, 118, 34]),
        ("Guardar", BS_PUSHBUTTON, ID_GUARDAR, [646, y, 90, 34]),
    ];
    ejecutar(w!("Recortar clip"), ALTO_RECORTAR, Trabajo::Recortar(None), &botones, |hwnd| {
        unsafe {
            if let Ok(h) = GetDlgItem(hwnd, ID_VOZ as i32) {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        match ruta {
            Some(r) => cargar(hwnd, &r),
            None => decir(hwnd, "Todavía no hay clips en tu carpeta", false),
        }
    })
}

pub fn unir_escuadra(rutas: Vec<PathBuf>) -> Result<()> {
    let trabajo = Trabajo::Unir(Union {
        angulos: vec![],
        sonido: 0,
        avance: Default::default(),
        cancelar: Default::default(),
        resultado: Default::default(),
        hilo: None,
        hecho: None,
    });
    let y = 212;
    let mut botones = vec![
        ("Elegir clips", BS_PUSHBUTTON, ID_OTRO, [24, y, 110, 34]),
        ("Abrir carpeta", BS_PUSHBUTTON, ID_ABRIR, [142, y, 118, 34]),
        ("Ver", BS_PUSHBUTTON, ID_VER, [396, y, 80, 34]),
        ("Copiar", BS_PUSHBUTTON, ID_COPIAR, [484, y, 90, 34]),
        ("Unir", BS_PUSHBUTTON, ID_UNIR, [582, y, 154, 34]),
    ];
    for i in 0..9 {
        botones.push(("", BS_AUTORADIOBUTTON, G_SONIDO + i, [0, 0, 0, 0]));
    }
    ejecutar(w!("Unir clips de escuadra"), ALTO_UNIR, trabajo, &botones, |hwnd| {
        if rutas.is_empty() {
            usar(hwnd, grupo_reciente(&Config::cargar().carpeta));
        } else {
            poner_angulos(hwnd, &rutas);
        }
    })
}

pub fn galeria() -> Result<()> {
    let g = Galeria {
        todos: vec![],
        filtrados: vec![],
        elegido: 0,
        desplazamiento: 0,
        solo_favoritos: false,
        por_revisar: false,
        miniatura: None,
    };
    let botones = [
        ("★ Favoritos", BS_AUTOCHECKBOX, ID_SOLO_FAV, [356, 18, 124, 26]),
        ("Por revisar", BS_AUTOCHECKBOX, ID_POR_REVISAR, [486, 18, 126, 26]),
        ("Abrir carpeta", BS_PUSHBUTTON, ID_ABRIR, [618, 14, 118, 30]),
        ("Copiar (Discord)", BS_PUSHBUTTON, ID_COPIAR, [356, 356, 186, 34]),
        ("Recortar", BS_PUSHBUTTON, ID_RECORTAR_GAL, [550, 356, 186, 34]),
        ("☆ Favorito", BS_PUSHBUTTON, ID_FAV, [356, 396, 122, 32]),
        ("Ver video", BS_PUSHBUTTON, ID_VER, [485, 396, 122, 32]),
        ("Borrar", BS_PUSHBUTTON, ID_BORRAR_GAL, [614, 396, 122, 32]),
    ];
    ejecutar(w!("Galería de clips — Instante"), ALTO_GALERIA, Trabajo::Galeria(g), &botones, |hwnd| {
        recargar_galeria(hwnd);
        decir(hwnd, "Usa la rueda del ratón o ↑/↓ • Copiar deja el archivo listo para Ctrl+V en Discord", false);
    })
}
