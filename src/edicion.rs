//! Recorta clips sin volver a comprimir el video y une los de una escuadra en cuadrícula.

use crate::aac::{self, instante, muestra, tipo_audio, BYTES_POR_SEGUNDO, CUADRO};
use crate::audio::{BLOQUE, HERCIOS};
use crate::buffer::{Formato, SEGUNDO};
use crate::codificador::tipo_video;
use crate::dibujo::mascara_de_texto;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{Error, Result, GUID, HSTRING, PROPVARIANT};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::*;

fn fallo(s: &str) -> Error {
    Error::new(E_FAIL, s)
}

fn atributos(claves: &[&GUID]) -> Result<IMFAttributes> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, claves.len() as u32)?;
        let a: IMFAttributes = a.ok_or_else(|| fallo("sin memoria"))?;
        for c in claves {
            a.SetUINT32(*c, 1)?;
        }
        Ok(a)
    }
}

/// Lee una sola pista. Con `tipo` la descomprime a ese formato; sin él, la entrega tal cual.
pub struct Lector {
    lector: IMFSourceReader,
    pista: u32,
}

impl Lector {
    fn nuevo(ruta: &Path, pista: u32, tipo: Option<&IMFMediaType>) -> Result<Lector> {
        unsafe {
            let a = atributos(&[&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING])?;
            let lector = MFCreateSourceReaderFromURL(&HSTRING::from(ruta.as_os_str()), &a)?;
            lector.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            lector.SetStreamSelection(pista, true)?;
            if let Some(t) = tipo {
                lector.SetCurrentMediaType(pista, None, t)?;
            }
            Ok(Lector { lector, pista })
        }
    }

    pub fn ir_a(&self, t: i64) -> Result<()> {
        unsafe { self.lector.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(t.max(0))) }
    }

    pub fn leer(&self) -> Result<Option<(i64, IMFSample)>> {
        loop {
            let (mut banderas, mut t, mut s) = (0, 0, None);
            unsafe {
                self.lector.ReadSample(
                    self.pista,
                    0,
                    None,
                    Some(&mut banderas),
                    Some(&mut t),
                    Some(&mut s),
                )?;
            }
            if let Some(s) = s {
                return Ok(Some((t, s)));
            }
            if banderas & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

pub fn copiar_datos(s: &IMFSample, destino: &mut Vec<u8>) -> Result<()> {
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut n))?;
        destino.clear();
        destino.extend_from_slice(std::slice::from_raw_parts(p, n as usize));
        b.Unlock()
    }
}

pub struct Clip {
    pub ruta: PathBuf,
    video: u32,
    audios: Vec<u32>,
    tipo: IMFMediaType,
    pub ancho: u32,
    pub alto: u32,
    pub fps: f64,
    pub duracion: i64,
    /// Momentos donde se puede empezar sin volver a comprimir.
    pub claves: Vec<i64>,
}

impl Clip {
    pub fn abrir(ruta: &Path) -> Result<Clip> {
        unsafe {
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(ruta.as_os_str()), None)?;
            let (mut video, mut audios) = (None, vec![]);
            for i in 0..16 {
                let Ok(t) = r.GetNativeMediaType(i, 0) else { break };
                let clase = t.GetGUID(&MF_MT_MAJOR_TYPE)?;
                if clase == MFMediaType_Video && video.is_none() {
                    video = Some((i, t));
                } else if clase == MFMediaType_Audio {
                    audios.push(i);
                }
            }
            drop(r);
            // Windows entrega las pistas del MP4 al revés de como están en el archivo.
            // Así la primera vuelve a ser la del PC. Lo comprueba un test.
            if video.as_ref().is_some_and(|v| audios.first().is_some_and(|&a| a < v.0)) {
                audios.reverse();
            }
            let (video, tipo) = video.ok_or_else(|| fallo("ese archivo no tiene video"))?;
            if tipo.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_H264 {
                return Err(fallo("solo se pueden usar videos H.264, como los de Instante"));
            }
            let medidas = tipo.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let fps = tipo.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1);

            let l = Lector::nuevo(ruta, video, None)?;
            let (mut claves, mut duracion) = (vec![], 0);
            while let Some((t, s)) = l.leer()? {
                if s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0 {
                    claves.push(t);
                }
                duracion = duracion.max(t + s.GetSampleDuration().unwrap_or(0));
            }
            if claves.is_empty() {
                return Err(fallo("el video está vacío o dañado"));
            }
            Ok(Clip {
                ruta: ruta.into(),
                video,
                audios,
                tipo,
                ancho: (medidas >> 32) as u32,
                alto: medidas as u32,
                fps: (fps >> 32) as f64 / (fps as u32).max(1) as f64,
                duracion,
                claves,
            })
        }
    }

    pub fn tiene_voz(&self) -> bool {
        self.audios.len() > 1
    }

    /// Lector de imágenes ya reducidas al tamaño pedido.
    pub fn imagenes(&self, formato: &GUID, ancho: u32, alto: u32) -> Result<Lector> {
        let t = unsafe { MFCreateMediaType()? };
        unsafe {
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, formato)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (ancho as u64) << 32 | alto as u64)?;
        }
        Lector::nuevo(&self.ruta, self.video, Some(&t))
    }

    /// Medidas pares que caben en la caja sin deformar la imagen.
    pub fn encajar(&self, ancho: u32, alto: u32) -> (u32, u32) {
        let e = (ancho as f64 / self.ancho as f64).min(alto as f64 / self.alto as f64);
        let par = |v: u32| ((v as f64 * e).round() as u32).max(2) & !1;
        (par(self.ancho), par(self.alto))
    }

    /// El punto de inicio posible más cercano.
    pub fn clave_cercana(&self, t: i64) -> i64 {
        self.claves.iter().copied().min_by_key(|c| (c - t).abs()).unwrap_or(0)
    }
}

/// Sonido sin comprimir de una pista, a partir de un momento.
struct Pcm {
    lector: Lector,
    cola: VecDeque<i16>,
    /// Muestra que sigue al final de la cola, contando desde el inicio pedido.
    pos: i64,
    fin: bool,
}

impl Pcm {
    fn nuevo(ruta: &Path, pista: u32, desde: i64) -> Result<(Pcm, i64)> {
        let t = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE)?;
        unsafe { t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE)? };
        let lector = Lector::nuevo(ruta, pista, Some(&t))?;
        // Un poco antes: el primer cuadro que se descomprime sale incompleto.
        lector.ir_a(desde - SEGUNDO / 5)?;
        Ok((Pcm { lector, cola: VecDeque::new(), pos: 0, fin: false }, desde))
    }

    /// Suma `n` valores a `mezcla`, con silencio donde no haya sonido.
    fn sumar(&mut self, desde: i64, mezcla: &mut [i32]) -> Result<()> {
        let mut datos = vec![];
        while self.cola.len() < mezcla.len() && !self.fin {
            let Some((t, s)) = self.lector.leer()? else {
                self.fin = true;
                break;
            };
            copiar_datos(&s, &mut datos)?;
            let valores = datos.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]));
            let inicio = ((t - desde) as f64 * HERCIOS as f64 / SEGUNDO as f64).round() as i64;
            let sobra = (self.pos - inicio).max(0);
            let hueco = (inicio - self.pos).max(0);
            self.cola.extend(std::iter::repeat(0).take(hueco as usize * 2));
            let antes = self.cola.len();
            self.cola.extend(valores.skip(sobra as usize * 2));
            self.pos += hueco + ((self.cola.len() - antes) / 2) as i64;
        }
        for m in mezcla {
            *m += self.cola.pop_front().unwrap_or(0) as i32;
        }
        Ok(())
    }
}

/// Escribe en AAC la suma de una o más pistas.
struct Mezcla {
    fuentes: Vec<(Pcm, i64)>,
    pista: u32,
    hecho: i64,
    total: i64,
}

impl Mezcla {
    fn nueva(w: &IMFSinkWriter, fuentes: Vec<(Pcm, i64)>, duracion: i64, calidad: u32) -> Result<Mezcla> {
        unsafe {
            let pista = w.AddStream(&tipo_audio(&MFAudioFormat_AAC, calidad)?)?;
            let pcm = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE)?;
            w.SetInputMediaType(pista, &pcm, None)?;
            Ok(Mezcla { fuentes, pista, hecho: 0, total: aac::posicion(duracion) })
        }
    }

    fn hasta(&mut self, w: &IMFSinkWriter, limite: i64) -> Result<()> {
        while self.hecho < self.total && instante(self.hecho) <= limite {
            let mut mezcla = [0i32; CUADRO as usize * 2];
            for (f, desde) in &mut self.fuentes {
                f.sumar(*desde, &mut mezcla)?;
            }
            let datos: Vec<u8> = mezcla
                .iter()
                .flat_map(|&v| (v.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes())
                .collect();
            let m = muestra(&datos, instante(self.hecho), instante(CUADRO))?;
            unsafe { w.WriteSample(self.pista, &m)? };
            self.hecho += CUADRO;
        }
        Ok(())
    }
}

/// Guarda el tramo `desde..hasta`. `desde` debe ser una de las claves del clip.
/// Con `voz`, mezcla el micrófono con el sonido del PC; sin ella, lo deja fuera.
pub fn exportar(c: &Clip, destino: &Path, desde: i64, hasta: i64, voz: bool) -> Result<()> {
    unsafe {
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(destino.as_os_str()), None, None)?;
        let pv = w.AddStream(&c.tipo)?;
        w.SetInputMediaType(pv, &c.tipo, None)?;
        let video = Lector::nuevo(&c.ruta, c.video, None)?;
        video.ir_a(desde)?;

        let mut mezcla = None;
        let mut directo = None;
        if voz && c.tiene_voz() {
            let f = c.audios.iter().map(|&a| Pcm::nuevo(&c.ruta, a, desde));
            mezcla = Some(Mezcla::nueva(&w, f.collect::<Result<_>>()?, hasta - desde, BYTES_POR_SEGUNDO)?);
        } else if let Some(&a) = c.audios.first() {
            let l = Lector::nuevo(&c.ruta, a, None)?;
            let t = l.lector.GetNativeMediaType(a, 0)?;
            let pa = w.AddStream(&t)?;
            w.SetInputMediaType(pa, &t, None)?;
            l.ir_a(desde)?;
            directo = Some((l, pa));
        }
        w.BeginWriting()?;

        let mut sonido = |limite: i64| -> Result<()> {
            if let Some(m) = &mut mezcla {
                m.hasta(&w, limite - desde)?;
            }
            while let Some((l, pa)) = &directo {
                let Some((t, s)) = l.leer()? else {
                    directo = None;
                    break;
                };
                // Se admite medio cuadro antes, que es lo que se redondea.
                if t >= desde - instante(CUADRO) / 2 {
                    s.SetSampleTime((t - desde).max(0))?;
                    w.WriteSample(*pa, &s)?;
                }
                if t >= hasta {
                    directo = None;
                } else if t > limite {
                    break;
                }
            }
            Ok(())
        };
        let mut escritos = 0;
        while let Some((t, s)) = video.leer()? {
            if t >= hasta {
                break;
            }
            // Tolerancia por el redondeo de los tiempos en el MP4.
            if t < desde - SEGUNDO / 1000 {
                continue;
            }
            sonido(t)?;
            s.SetSampleTime((t - desde).max(0))?;
            w.WriteSample(pv, &s)?;
            escritos += 1;
        }
        if escritos == 0 {
            return Err(fallo("ese tramo no tiene imagen"));
        }
        sonido(hasta)?;
        w.Finalize()
    }
}

/// Sonido de los videos que se comprimen: 96 kbps.
const SONIDO_LIGERO: u32 = 12_000;
/// Por debajo de esto la imagen ya no se entiende.
const VIDEO_MINIMO: f64 = 350_000.0;

/// Altura y fotogramas por segundo que se ven bien con esos bits por segundo.
fn calidad_para(bps: f64, alto: u32, fps: f64) -> (u32, u32) {
    let tope = match bps as u32 {
        4_500_000.. => 1080,
        1_800_000.. => 720,
        900_000.. => 540,
        _ => 360,
    };
    (alto.min(tope), if fps > 45.0 && bps >= 4_000_000.0 { 60 } else { 30 })
}

/// Vuelve a comprimir el tramo para que el archivo no pase de `tope` bytes.
#[allow(clippy::too_many_arguments)]
pub fn comprimir(
    c: &Clip,
    destino: &Path,
    desde: i64,
    hasta: i64,
    voz: bool,
    tope: u64,
    progreso: impl Fn(f64),
    cancelar: &AtomicBool,
) -> Result<()> {
    let segundos = (hasta - desde).max(1) as f64 / SEGUNDO as f64;
    let sonido = if c.audios.is_empty() { 0.0 } else { SONIDO_LIGERO as f64 * 8.0 };
    // Algo menos que el tope: el MP4 también ocupa, y el compresor no acierta exacto.
    let mut util = tope as f64 * 0.94;
    let mut alto = c.alto;
    for intento in 0..5 {
        let bps = util * 8.0 / segundos - sonido;
        if bps < VIDEO_MINIMO && intento > 0 {
            break;
        }
        if bps < VIDEO_MINIMO {
            let maximo = tope as f64 * 0.94 * 8.0 / (VIDEO_MINIMO + sonido);
            return Err(fallo(&format!("el tramo es muy largo: deja menos de {maximo:.0} s")));
        }
        comprimir_a(c, destino, (desde, hasta), voz, bps, alto, &progreso, cancelar)?;
        let ocupa = std::fs::metadata(destino).map_or(u64::MAX, |m| m.len());
        if ocupa <= tope {
            return Ok(());
        }
        #[cfg(test)]
        println!("intento {intento}: {ocupa} bytes de {tope}");
        util *= tope as f64 / ocupa as f64 * 0.93;
        // Si pedir menos bits no bastó, el compresor está en su mínimo: toca reducir la imagen.
        if intento > 0 {
            alto = (calidad_para(bps, alto, c.fps).0 * 3 / 4).max(240).min(c.alto);
        }
    }
    Err(fallo("no se pudo bajar de tamaño: prueba un tramo más corto"))
}

#[allow(clippy::too_many_arguments)]
fn comprimir_a(
    c: &Clip,
    destino: &Path,
    (desde, hasta): (i64, i64),
    voz: bool,
    bps: f64,
    alto: u32,
    progreso: &impl Fn(f64),
    cancelar: &AtomicBool,
) -> Result<()> {
    let (alto, fps) = calidad_para(bps, alto, c.fps);
    let (an, al) = c.encajar(c.ancho, alto);
    let paso = SEGUNDO / fps as i64;
    unsafe {
        let a = atributos(&[&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS])?;
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(destino.as_os_str()), None, &a)?;
        let f = Formato { ancho: an, alto: al, fps, bitrate: bps as u32 };
        let pv = w.AddStream(&tipo_video(&MFVideoFormat_H264, f)?)?;
        w.SetInputMediaType(pv, &tipo_video(&MFVideoFormat_NV12, f)?, None)?;
        let pistas = if voz { &c.audios[..] } else { &c.audios[..c.audios.len().min(1)] };
        let mut mezcla = None;
        if !pistas.is_empty() {
            let f = pistas.iter().map(|&p| Pcm::nuevo(&c.ruta, p, desde));
            mezcla = Some(Mezcla::nueva(&w, f.collect::<Result<_>>()?, hasta - desde, SONIDO_LIGERO)?);
        }
        w.BeginWriting()?;

        let lector = c.imagenes(&MFVideoFormat_NV12, an, al)?;
        lector.ir_a(desde)?;
        let tam = (an * al * 3 / 2) as usize;
        let (mut imagen, mut siguiente, mut escritos) = (vec![], 0i64, 0u32);
        while let Some((t, s)) = lector.leer()? {
            if cancelar.load(Ordering::Relaxed) {
                return Err(fallo("cancelado"));
            }
            if t >= hasta {
                break;
            }
            // Se descartan los fotogramas que sobran al bajar de 60 a 30.
            let local = t - desde;
            if local < -SEGUNDO / 1000 || local + paso / 4 < siguiente {
                continue;
            }
            copiar_datos(&s, &mut imagen)?;
            if imagen.len() < tam {
                return Err(fallo("Windows entregó una imagen con otro tamaño"));
            }
            let local = local.max(0);
            if let Some(m) = &mut mezcla {
                m.hasta(&w, local)?;
            }
            w.WriteSample(pv, &muestra(&imagen[..tam], local, paso)?)?;
            siguiente = if local > siguiente + paso { local + paso } else { siguiente + paso };
            escritos += 1;
            if escritos % 10 == 0 {
                progreso(local as f64 / (hasta - desde) as f64);
            }
        }
        if escritos == 0 {
            return Err(fallo("ese tramo no tiene imagen"));
        }
        if let Some(m) = &mut mezcla {
            m.hasta(&w, i64::MAX)?;
        }
        w.Finalize()
    }
}

/// Clip de una escuadra, según su nombre de archivo.
#[derive(Clone, Debug, PartialEq)]
pub struct Angulo {
    pub ruta: PathBuf,
    pub clave: String,
    pub nombre: String,
    /// Milisegundos que hay que saltar para que todos empiecen a la vez.
    pub saltar: i64,
}

/// Entiende `escuadra-22D1025A-Ana-7034-936ms.mp4`, y también copias como `...ms (1).mp4`.
pub fn leer_angulo(ruta: &Path) -> Option<Angulo> {
    let n = ruta.file_name()?.to_str()?;
    let n = n.strip_suffix(".mp4").or(n.strip_suffix(".MP4"))?;
    let resto = n.strip_prefix("escuadra-")?;
    let (clave, resto) = resto.split_once('-')?;
    let corte = resto.rfind("ms")?;
    let cola = resto[corte + 2..].trim_matches([' ', '(', ')', '_']);
    if clave.len() != 8 || !cola.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let resto = &resto[..corte];
    let cifras = resto.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (antes, numero) = resto.split_at(resto.len() - cifras);
    let numero: i64 = numero.parse().ok()?;
    let (antes, signo) = match antes.strip_suffix("--") {
        Some(a) => (a, -1),
        None => (antes.strip_suffix('-')?, 1),
    };
    let nombre = antes.rsplit_once('-').map_or(antes, |(a, _)| a);
    Some(Angulo {
        ruta: ruta.into(),
        clave: clave.into(),
        nombre: nombre.replace('_', " "),
        saltar: numero * signo,
    })
}

/// Los ángulos del momento más reciente que tenga al menos dos.
pub fn grupo_reciente(carpeta: &Path) -> Vec<Angulo> {
    let mut todos: Vec<_> = std::fs::read_dir(carpeta)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, leer_angulo(&f.path())?)))
        .collect();
    todos.sort_by(|a, b| b.0.cmp(&a.0));
    let clave = todos
        .iter()
        .map(|a| &a.1.clave)
        .find(|c| todos.iter().filter(|x| x.1.clave == **c).count() > 1)
        .cloned();
    let mut r: Vec<Angulo> =
        todos.into_iter().map(|a| a.1).filter(|a| Some(&a.clave) == clave.as_ref()).collect();
    r.sort_by(|a, b| a.nombre.cmp(&b.nombre));
    r
}

/// Posición y tamaño de cada celda, y tamaño total, para `n` ángulos.
fn cuadricula(n: usize) -> (Vec<(u32, u32)>, (u32, u32), (u32, u32)) {
    let columnas = (n as f64).sqrt().ceil() as u32;
    let filas = (n as u32).div_ceil(columnas);
    let an = (1920 / columnas) & !1;
    let al = (an * 9 / 16) & !1;
    let celdas = (0..n as u32)
        .map(|i| {
            let fila = i / columnas;
            // La última fila se centra si queda incompleta.
            let en_fila = (n as u32 - fila * columnas).min(columnas);
            let margen = ((columnas - en_fila) * an / 2) & !1;
            (margen + i % columnas * an, fila * al)
        })
        .collect();
    (celdas, (an, al), (an * columnas, al * filas))
}

/// Une los ángulos en un video con el sonido de `sonido`. `progreso` va de 0 a 1.
pub fn unir(
    angulos: &[Angulo],
    sonido: usize,
    destino: &Path,
    progreso: impl Fn(f64),
    cancelar: &AtomicBool,
) -> Result<()> {
    if !(2..=9).contains(&angulos.len()) {
        return Err(fallo("elige entre 2 y 9 clips"));
    }
    if angulos.iter().any(|a| a.clave != angulos[0].clave) {
        return Err(fallo("esos clips son de momentos distintos"));
    }
    struct Celda {
        lector: Lector,
        siguiente: Option<(i64, IMFSample)>,
        imagen: Vec<u8>,
        x: usize,
        y: usize,
        an: usize,
        al: usize,
        saltar: i64,
    }
    let (sitios, (can, cal), (ancho, alto)) = cuadricula(angulos.len());
    let (w, h) = (ancho as usize, alto as usize);
    let mut celdas = vec![];
    let mut duracion = i64::MAX;
    let mut fps = 30u32;
    let mut clips = vec![];
    for (a, (x, y)) in angulos.iter().zip(&sitios) {
        let c = Clip::abrir(&a.ruta)?;
        let saltar = a.saltar * 10_000;
        duracion = duracion.min(c.duracion - saltar);
        if c.fps > 45.0 {
            fps = 60;
        }
        let (an, al) = c.encajar(can, cal);
        let lector = c.imagenes(&MFVideoFormat_NV12, an, al)?;
        lector.ir_a(saltar)?;
        celdas.push(Celda {
            siguiente: lector.leer()?,
            lector,
            imagen: vec![],
            x: (x + (can - an) / 2) as usize & !1,
            y: (y + (cal - al) / 2) as usize & !1,
            an: an as usize,
            al: al as usize,
            saltar,
        });
        clips.push(c);
    }
    if duracion < SEGUNDO {
        return Err(fallo("los clips no coinciden en el tiempo"));
    }

    let rotulos: Vec<_> = angulos.iter().map(|a| mascara_de_texto(&a.nombre)).collect();
    unsafe {
        let a = atributos(&[&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS])?;
        let escritor = MFCreateSinkWriterFromURL(&HSTRING::from(destino.as_os_str()), None, &a)?;
        let bitrate = if h > 700 { 14_000_000 } else { 9_000_000 };
        let f = Formato { ancho, alto, fps, bitrate };
        let pv = escritor.AddStream(&tipo_video(&MFVideoFormat_H264, f)?)?;
        escritor.SetInputMediaType(pv, &tipo_video(&MFVideoFormat_NV12, f)?, None)?;
        let mut mezcla = match (clips.get(sonido), angulos.get(sonido)) {
            (Some(c), Some(a)) if !c.audios.is_empty() => {
                let desde = a.saltar * 10_000;
                let f = c.audios.iter().map(|&p| Pcm::nuevo(&c.ruta, p, desde));
                Some(Mezcla::nueva(&escritor, f.collect::<Result<_>>()?, duracion, BYTES_POR_SEGUNDO)?)
            }
            _ => None,
        };
        escritor.BeginWriting()?;

        // Negro en NV12.
        let mut lienzo = vec![16u8; w * h];
        lienzo.resize(w * h * 3 / 2, 128);
        let total = duracion * fps as i64 / SEGUNDO;
        for k in 0..total {
            if cancelar.load(Ordering::Relaxed) {
                return Err(fallo("cancelado"));
            }
            let t = k * SEGUNDO / fps as i64;
            for (c, r) in celdas.iter_mut().zip(&rotulos) {
                let mut elegida = None;
                while c.siguiente.as_ref().is_some_and(|s| s.0 <= t + c.saltar + SEGUNDO / 1000) {
                    elegida = c.siguiente.take();
                    c.siguiente = c.lector.leer()?;
                }
                let Some((_, s)) = elegida else { continue };
                copiar_datos(&s, &mut c.imagen)?;
                if c.imagen.len() < c.an * c.al * 3 / 2 {
                    return Err(fallo("Windows entregó una imagen con otro tamaño"));
                }
                for y in 0..c.al {
                    let d = (c.y + y) * w + c.x;
                    lienzo[d..d + c.an].copy_from_slice(&c.imagen[y * c.an..(y + 1) * c.an]);
                }
                for y in 0..c.al / 2 {
                    let o = (c.al + y) * c.an;
                    let d = (h + c.y / 2 + y) * w + c.x;
                    lienzo[d..d + c.an].copy_from_slice(&c.imagen[o..o + c.an]);
                }
                rotular(&mut lienzo[..w * h], w, c.x + 12, c.y + c.al - 12, c.an - 24, r);
            }
            if let Some(m) = &mut mezcla {
                m.hasta(&escritor, t)?;
            }
            escritor.WriteSample(pv, &muestra(&lienzo, t, SEGUNDO / fps as i64)?)?;
            if k % 10 == 0 {
                progreso(k as f64 / total as f64);
            }
        }
        if let Some(m) = &mut mezcla {
            m.hasta(&escritor, i64::MAX)?;
        }
        escritor.Finalize()?;
    }
    progreso(1.0);
    Ok(())
}

/// Escribe un nombre sobre la luz de la imagen, con el fondo oscurecido para que se lea.
fn rotular(luz: &mut [u8], w: usize, x: usize, base: usize, max: usize, r: &(usize, usize, Vec<u8>)) {
    let (an, al) = (r.0.min(max), r.1);
    for y in 0..al {
        for i in 0..an {
            let p = &mut luz[(base - al + y) * w + x + i];
            let fondo = *p as u32 * 2 / 5 + 10;
            let letra = r.2[y * r.0 + i] as u32;
            *p = ((fondo * (255 - letra) + 235 * letra) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn entiende_los_nombres() {
        let l = |s: &str| leer_angulo(Path::new(s)).map(|a| (a.clave, a.nombre, a.saltar));
        let si = |n: &str, m| Some(("22D1025A".to_string(), n.to_string(), m));
        assert_eq!(l("escuadra-22D1025A-Ana-7034-936ms.mp4"), si("Ana", 936));
        assert_eq!(l("escuadra-22D1025A-Ana-7034-936ms (1).mp4"), si("Ana", 936));
        assert_eq!(l("escuadra-22D1025A-El_Leo-0F70--120ms.mp4"), si("El Leo", -120));
        assert_eq!(l("recorte-escuadra-22D1025A-Ana-7034-936ms.mp4"), None);
        assert_eq!(l("escuadra-22D1025A-unido.mp4"), None);
        assert_eq!(l("clip-1797909477751.mp4"), None);
    }

    #[test]
    fn reparte_la_pantalla() {
        assert_eq!(cuadricula(2), (vec![(0, 0), (960, 0)], (960, 540), (1920, 540)));
        assert_eq!(cuadricula(3).0, vec![(0, 0), (960, 0), (480, 540)]);
        assert_eq!(cuadricula(4).2, (1920, 1080));
        assert_eq!(cuadricula(9).2, (1920, 1080));
    }

    /// Luz de la imagen en un instante: cambia cada 100 ms y se repite cada 1,6 s.
    fn luz(ms: i64) -> u8 {
        (40 + ms.rem_euclid(1600) / 100 * 12) as u8
    }

    fn preparar() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        }
    }

    /// Video de 6 s cuya luz dice la hora, que empieza `antes` ms antes del momento común.
    /// Lleva un chasquido en el segundo 3 de la primera pista y en el 4 de la segunda.
    fn fabricar(ruta: &Path, antes: i64) {
        fabricar_con(ruta, antes, false)
    }

    /// Con `ruido`, bloques al azar que cambian en cada imagen: más difícil que cualquier juego.
    fn fabricar_con(ruta: &Path, antes: i64, ruido: bool) {
        let mut azar = 1u32;
        let f = Formato { ancho: 640, alto: 360, fps: 30, bitrate: 2_000_000 };
        unsafe {
            let w = MFCreateSinkWriterFromURL(&HSTRING::from(ruta.as_os_str()), None, None).unwrap();
            let t = tipo_video(&MFVideoFormat_H264, f).unwrap();
            t.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, 30).unwrap();
            let v = w.AddStream(&t).unwrap();
            w.SetInputMediaType(v, &tipo_video(&MFVideoFormat_NV12, f).unwrap(), None).unwrap();
            let pcm = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE).unwrap();
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE).unwrap();
            let pistas = [3, 4].map(|golpe| {
                let a = w.AddStream(&tipo_audio(&MFAudioFormat_AAC, BYTES_POR_SEGUNDO).unwrap());
                let a = a.unwrap();
                w.SetInputMediaType(a, &pcm, None).unwrap();
                (a, golpe)
            });
            w.BeginWriting().unwrap();
            for i in 0..180i64 {
                let t = i * SEGUNDO / 30;
                let mut d = vec![luz(t / 10_000 - antes); 640 * 360];
                if ruido {
                    let bloques: Vec<u8> = (0..40 * 23)
                        .map(|_| {
                            azar = azar.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            (azar >> 24) as u8
                        })
                        .collect();
                    for (i, p) in d.iter_mut().enumerate() {
                        *p = bloques[i / 640 / 16 * 40 + i % 640 / 16];
                    }
                }
                d.resize(640 * 540, 128);
                w.WriteSample(v, &muestra(&d, t, SEGUNDO / 30).unwrap()).unwrap();
                for (a, golpe) in pistas {
                    let mut d = vec![0u8; 1600 * 4];
                    if i == golpe * 30 {
                        d[..4].copy_from_slice(&[0, 96, 0, 96]);
                    }
                    w.WriteSample(a, &muestra(&d, t, SEGUNDO / 30).unwrap()).unwrap();
                }
            }
            w.Finalize().unwrap();
        }
    }

    /// Momentos con sonido fuerte, en muestras.
    fn golpes(c: &Clip, pista: usize) -> Vec<i64> {
        let (mut p, d) = Pcm::nuevo(&c.ruta, c.audios[pista], 0).unwrap();
        let n = aac::posicion(c.duracion) as usize;
        let mut m = vec![0i32; n * 2];
        p.sumar(d, &mut m).unwrap();
        let mut r: Vec<i64> = vec![];
        for (i, v) in m.chunks(2).enumerate() {
            if v[0].abs() > 9000 && r.last().is_none_or(|u| i as i64 - u > 4000) {
                r.push(i as i64);
            }
        }
        r
    }

    #[test]
    fn recorta_y_mezcla_en_su_sitio() {
        preparar();
        let base = std::env::temp_dir().join(format!("instante-r{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (a, b, solo) = (base.join("a.mp4"), base.join("b.mp4"), base.join("c.mp4"));
        fabricar(&a, 0);
        let c = Clip::abrir(&a).unwrap();
        assert!(c.tiene_voz() && c.claves.len() >= 3, "claves: {:?}", c.claves);
        let desde = c.clave_cercana(2 * SEGUNDO);
        exportar(&c, &b, desde, 5 * SEGUNDO, true).unwrap();
        exportar(&c, &solo, desde, 5 * SEGUNDO, false).unwrap();

        let r = Clip::abrir(&b).unwrap();
        assert!((r.duracion - (5 * SEGUNDO - desde)).abs() < SEGUNDO / 10, "dura {}", r.duracion);
        let (_, s) = r.imagenes(&MFVideoFormat_NV12, 640, 360).unwrap().leer().unwrap().unwrap();
        let mut d = vec![];
        copiar_datos(&s, &mut d).unwrap();
        assert!(d[640 * 180 + 320].abs_diff(luz(desde / 10_000)) <= 4);
        let quiere = [3, 4].map(|x| aac::posicion(x * SEGUNDO - desde));
        let hay = golpes(&r, 0);
        println!("con voz: {hay:?}, esperado {quiere:?}");
        assert!(hay.len() == 2 && hay.iter().zip(quiere).all(|(h, q)| (h - q).abs() < 600));
        let hay = golpes(&Clip::abrir(&solo).unwrap(), 0);
        println!("sin voz: {hay:?}");
        assert!(hay.len() == 1 && (hay[0] - quiere[0]).abs() < 600);
        drop((c, r));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn comprime_sin_pasarse() {
        preparar();
        let base = std::env::temp_dir().join(format!("instante-d{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (liso, ruido, sale) = (base.join("a.mp4"), base.join("b.mp4"), base.join("c.mp4"));
        let sigue = AtomicBool::new(false);
        fabricar(&liso, 0);
        let c = Clip::abrir(&liso).unwrap();
        let desde = c.clave_cercana(2 * SEGUNDO);
        let largo = 5 * SEGUNDO - desde;
        comprimir(&c, &sale, desde, 5 * SEGUNDO, true, 400_000, |_| (), &sigue).unwrap();
        assert!(std::fs::metadata(&sale).unwrap().len() <= 400_000);
        let r = Clip::abrir(&sale).unwrap();
        assert!((r.duracion - largo).abs() < SEGUNDO / 10, "dura {}", r.duracion);
        assert!(!r.tiene_voz(), "queda una sola pista, ya mezclada");
        let quiere = [3, 4].map(|x| aac::posicion(x * SEGUNDO - desde));
        let hay = golpes(&r, 0);
        assert!(hay.len() == 2 && hay.iter().zip(quiere).all(|(h, q)| (h - q).abs() < 600), "{hay:?}");
        let (_, s) = r.imagenes(&MFVideoFormat_NV12, 640, 360).unwrap().leer().unwrap().unwrap();
        let mut d = vec![];
        copiar_datos(&s, &mut d).unwrap();
        assert!(d[640 * 180 + 320].abs_diff(luz(desde / 10_000)) <= 6);

        fabricar_con(&ruido, 0, true);
        let c = Clip::abrir(&ruido).unwrap();
        let antes = std::fs::metadata(&ruido).unwrap().len();
        comprimir(&c, &sale, 0, c.duracion, false, 600_000, |_| (), &sigue).unwrap();
        let queda = std::fs::metadata(&sale).unwrap().len();
        println!("ruido: de {antes} a {queda} bytes");
        assert!(antes > 600_000 && queda <= 600_000);

        let e = comprimir(&c, &sale, 0, c.duracion, false, 100_000, |_| (), &sigue).unwrap_err();
        assert!(e.message().contains("muy largo"), "{e}");
        sigue.store(true, Ordering::Relaxed);
        let e = comprimir(&c, &sale, 0, c.duracion, false, 600_000, |_| (), &sigue).unwrap_err();
        assert!(e.message().contains("cancelado"), "{e}");
        drop((c, r));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn elige_calidad() {
        assert_eq!(calidad_para(6e6, 1440, 60.0), (1080, 60));
        assert_eq!(calidad_para(2.3e6, 1080, 60.0), (720, 30));
        assert_eq!(calidad_para(4e5, 1080, 60.0), (360, 30));
        assert_eq!(calidad_para(6e6, 480, 30.0), (480, 30));
    }

    #[test]
    fn une_a_la_vez() {
        preparar();
        let base = std::env::temp_dir().join(format!("instante-u{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        for (n, antes) in [("Ana-7034", 500), ("Leo-0F70", 1300)] {
            fabricar(&base.join(format!("escuadra-22D1025A-{n}-{antes}ms.mp4")), antes);
        }
        let g = grupo_reciente(&base);
        assert_eq!(g.len(), 2);
        let salida = base.join("escuadra-22D1025A-unido.mp4");
        unir(&g, 1, &salida, |_| (), &AtomicBool::new(false)).unwrap();
        let c = Clip::abrir(&salida).unwrap();
        assert_eq!((c.ancho, c.alto), (1920, 540));
        assert!((c.duracion - 47 * SEGUNDO / 10).abs() < SEGUNDO / 10, "dura {}", c.duracion);
        let l = c.imagenes(&MFVideoFormat_NV12, 1920, 540).unwrap();
        let (mut d, mut peor, mut n, mut distintas) = (vec![], 0, 0, 0);
        while let Some((t, s)) = l.leer().unwrap() {
            copiar_datos(&s, &mut d).unwrap();
            let (a, b) = (d[1920 * 200 + 480], d[1920 * 200 + 1440]);
            distintas += (a.abs_diff(b) > 5) as i32;
            // Se admite un fotograma de margen con la hora real.
            let ms = t / 10_000;
            let cerca = (-40..=40).step_by(20).map(|x| a.abs_diff(luz(ms + x))).min().unwrap();
            peor = peor.max(cerca);
            n += 1;
        }
        println!("fotogramas {n}, distintos entre angulos {distintas}, peor error de luz {peor}");
        assert!(n > 130 && peor <= 6 && distintas * 20 < n);
        // El sonido es el del segundo: sus chasquidos, 1,3 s antes.
        let hay = golpes(&c, 0);
        println!("sonido: {hay:?}");
        assert!(hay.len() == 2 && (hay[0] - 81_600).abs() < 600);
        drop(l);
        let _ = std::fs::remove_dir_all(&base);
    }
}