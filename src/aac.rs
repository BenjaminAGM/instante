//! Comprime el sonido a AAC mientras se graba, para no guardarlo sin comprimir en memoria.
//!
//! El AAC va en cuadros de 1024 muestras. Todos caen en una rejilla fija de tiempo, así que un
//! hueco se rellena al guardar repitiendo un cuadro de silencio, sin gastar memoria.

use crate::audio::{BLOQUE, CANALES, HERCIOS};
use crate::buffer::{Audio, Sonido, SEGUNDO};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::core::{Result, GUID};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// Muestras estéreo por cuadro.
pub const CUADRO: i64 = 1024;
const BYTES_CUADRO: usize = CUADRO as usize * BLOQUE as usize;
/// 160 kbps.
pub const BYTES_POR_SEGUNDO: u32 = 20_000;
/// Cuadros que tarda el sonido en salir del compresor. Lo comprueba un test.
const RETRASO: usize = 0;

/// Número de muestra que corresponde a un instante, y al revés.
pub fn posicion(t: i64) -> i64 {
    (t as i128 * HERCIOS as i128 / SEGUNDO as i128) as i64
}

pub fn instante(muestra: i64) -> i64 {
    (muestra as i128 * SEGUNDO as i128 / HERCIOS as i128) as i64
}

pub fn tipo_audio(subtipo: &GUID, bytes_por_segundo: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtipo)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CANALES)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, HERCIOS)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_por_segundo)?;
        Ok(t)
    }
}

pub fn muestra(datos: &[u8], t: i64, duracion: i64) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(datos.len() as u32)?;
        let mut p = std::ptr::null_mut();
        buffer.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(datos.as_ptr(), p, datos.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(datos.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buffer)?;
        s.SetSampleTime(t)?;
        s.SetSampleDuration(duracion)?;
        Ok(s)
    }
}

pub struct Compresor {
    mft: IMFTransform,
    salida: IMFSample,
    /// Muestra que toca meter a continuación.
    pos: i64,
    /// Sonido que aún no completa un cuadro.
    resto: Vec<u8>,
    /// Qué cuadro del sonido sale en cada cuadro comprimido, y su volumen.
    cola: VecDeque<Option<(i64, f32)>>,
}

impl Compresor {
    pub fn nuevo() -> Result<(Compresor, Sonido)> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let pcm = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE)?;
            mft.SetInputType(0, &pcm, 0)?;
            mft.SetOutputType(0, &tipo_audio(&MFAudioFormat_AAC, BYTES_POR_SEGUNDO)?, 0)?;

            let tipo = mft.GetOutputCurrentType(0)?;
            let mut cabecera = vec![0u8; tipo.GetBlobSize(&MF_MT_USER_DATA)? as usize];
            tipo.GetBlob(&MF_MT_USER_DATA, &mut cabecera, None)?;

            let salida = MFCreateSample()?;
            let tam = mft.GetOutputStreamInfo(0)?.cbSize.max(8192);
            salida.AddBuffer(&MFCreateMemoryBuffer(tam)?)?;
            let mut c = Compresor {
                mft,
                salida,
                pos: 0,
                resto: Vec::with_capacity(BYTES_CUADRO * 2),
                cola: std::iter::repeat(None).take(RETRASO).collect(),
            };
            // Los primeros cuadros arrancan el compresor; el último ya es silencio normal.
            let mut silencio = None;
            for _ in 0..8 {
                c.cola.push_back(None);
                c.comprimir(&[0; BYTES_CUADRO], |_, d| silencio = Some(Arc::from(d)))?;
            }
            let silencio = silencio.ok_or_else(|| {
                windows::core::Error::new(E_FAIL, "el compresor de sonido no responde")
            })?;
            Ok((c, Sonido { cabecera, silencio }))
        }
    }

    /// Mete sonido que empieza en la muestra `pos` y añade a `listos` los cuadros terminados.
    pub fn meter(&mut self, pos: i64, pcm: &[u8], listos: &mut Vec<Audio>) -> Result<()> {
        if pos - self.pos > 8 * CUADRO {
            self.cerrar(listos)?;
            self.pos = pos / CUADRO * CUADRO;
        }
        let bloque = BLOQUE as usize;
        if pos > self.pos {
            let hueco = (pos - self.pos) as usize * bloque;
            self.resto.resize(self.resto.len() + hueco, 0);
            self.pos = pos;
        }
        // Lo que pise sonido ya metido se descarta.
        let sobra = ((self.pos - pos) as usize * bloque).min(pcm.len());
        self.resto.extend_from_slice(&pcm[sobra..]);
        self.pos += ((pcm.len() - sobra) / bloque) as i64;
        self.vaciar(listos)
    }

    /// Saca lo pendiente cuando deja de llegar sonido.
    pub fn cerrar(&mut self, listos: &mut Vec<Audio>) -> Result<()> {
        if !self.resto.is_empty() {
            self.pos += ((BYTES_CUADRO - self.resto.len()) / BLOQUE as usize) as i64;
            self.resto.resize(BYTES_CUADRO, 0);
            self.vaciar(listos)?;
        }
        for _ in 0..8 {
            if self.cola.iter().all(|c| c.is_none()) {
                break;
            }
            self.cola.push_back(None);
            self.comprimir(&[0; BYTES_CUADRO], |c, d| anotar(listos, c, d))?;
        }
        Ok(())
    }

    fn vaciar(&mut self, listos: &mut Vec<Audio>) -> Result<()> {
        let resto = std::mem::take(&mut self.resto);
        let mut cuadros = resto.chunks_exact(BYTES_CUADRO);
        let mut k = (self.pos - (resto.len() / BLOQUE as usize) as i64) / CUADRO;
        for c in cuadros.by_ref() {
            let pico = c
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
                .max()
                .unwrap_or(0) as f32
                / 32768.0;
            self.cola.push_back(Some((k, pico)));
            self.comprimir(c, |c, d| anotar(listos, c, d))?;
            k += 1;
        }
        self.resto.extend_from_slice(cuadros.remainder());
        Ok(())
    }

    fn comprimir(
        &mut self,
        cuadro: &[u8],
        mut listo: impl FnMut(Option<(i64, f32)>, &[u8]),
    ) -> Result<()> {
        unsafe {
            self.mft.ProcessInput(0, &muestra(cuadro, 0, instante(CUADRO))?, 0)?;
            loop {
                let mut salida = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self.salida.clone())),
                    ..Default::default()
                }];
                let mut estado = 0;
                let r = self.mft.ProcessOutput(0, &mut salida, &mut estado);
                drop(ManuallyDrop::take(&mut salida[0].pSample));
                drop(ManuallyDrop::take(&mut salida[0].pEvents));
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                let b = self.salida.GetBufferByIndex(0)?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                let cual = self.cola.pop_front().flatten();
                listo(cual, std::slice::from_raw_parts(p, n as usize));
                b.Unlock()?;
                b.SetCurrentLength(0)?;
            }
        }
    }
}

fn anotar(listos: &mut Vec<Audio>, cual: Option<(i64, f32)>, d: &[u8]) {
    if let Some((k, pico)) = cual {
        listos.push(Audio { t: instante(k * CUADRO), pico, datos: Arc::from(d) });
    }
}

/// Cuadros seguidos que cubren el clip, con silencio donde no hay sonido.
pub fn pista(audio: &[Audio], sonido: &Sonido, inicio: i64, duracion: i64) -> Vec<Arc<[u8]>> {
    let numero = |t: i64| (t as f64 * HERCIOS as f64 / (SEGUNDO * CUADRO) as f64).round() as i64;
    let primero = numero(inicio);
    let mut r = vec![sonido.silencio.clone(); numero(duracion).max(1) as usize];
    for a in audio {
        if let Some(x) = usize::try_from(numero(a.t) - primero).ok().and_then(|i| r.get_mut(i)) {
            *x = a.datos.clone();
        }
    }
    r
}

/// Tipo del AAC ya comprimido, para escribirlo tal cual en el MP4.
pub fn tipo_aac(sonido: &Sonido) -> Result<IMFMediaType> {
    let t = tipo_audio(&MFAudioFormat_AAC, BYTES_POR_SEGUNDO)?;
    unsafe {
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
        t.SetBlob(&MF_MT_USER_DATA, &sonido.cabecera)?;
    }
    Ok(t)
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    /// Escribe chasquidos en momentos conocidos, los comprime y mide dónde suenan en el MP4.
    #[test]
    fn el_sonido_queda_en_su_sitio() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        }
        let base = 5000 * CUADRO;
        // Tres en un tramo seguido y uno tras más de un segundo sin que llegue sonido.
        let golpes = [9_600i64, 20_333, 40_000, 110_777];
        let (mut c, sonido) = Compresor::nuevo().unwrap();
        let mut audio = vec![];
        for tramo in [0..48_000i64, 100_000..130_000] {
            let mut pos = tramo.start;
            while pos < tramo.end {
                let mut p = vec![0u8; 480 * 4];
                for g in golpes {
                    if (pos..pos + 480).contains(&g) {
                        let i = (g - pos) as usize * 4;
                        p[i..i + 4].copy_from_slice(&[0, 96, 0, 96]);
                    }
                }
                c.meter(base + pos, &p, &mut audio).unwrap();
                pos += 480;
            }
        }
        c.cerrar(&mut audio).unwrap();
        assert!(audio.windows(2).all(|w| w[0].t < w[1].t));

        let carpeta = std::env::var("INSTANTE_PRUEBA").map_or(std::env::temp_dir(), Into::into);
        let ruta = carpeta.join(format!("instante-sonido-{}.mp4", std::process::id()));
        let nombre = HSTRING::from(ruta.as_os_str());
        let mut pcm: Vec<i16> = vec![];
        unsafe {
            let w = MFCreateSinkWriterFromURL(&nombre, None, None).unwrap();
            let t = tipo_aac(&sonido).unwrap();
            let pa = w.AddStream(&t).unwrap();
            w.SetInputMediaType(pa, &t, None).unwrap();
            w.BeginWriting().unwrap();
            let cuadros = pista(&audio, &sonido, instante(base), 3 * SEGUNDO);
            for (i, d) in cuadros.iter().enumerate() {
                let t = instante(i as i64 * CUADRO);
                w.WriteSample(pa, &muestra(d, t, instante(CUADRO)).unwrap()).unwrap();
            }
            w.Finalize().unwrap();
            drop(w);

            let r = MFCreateSourceReaderFromURL(&nombre, None).unwrap();
            let t = tipo_audio(&MFAudioFormat_PCM, HERCIOS * BLOQUE).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOQUE).unwrap();
            let pista = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            r.SetCurrentMediaType(pista, None, &t).unwrap();
            loop {
                let (mut banderas, mut t, mut s) = (0, 0, None);
                r.ReadSample(pista, 0, None, Some(&mut banderas), Some(&mut t), Some(&mut s))
                    .unwrap();
                if let Some(s) = s {
                    // Se coloca por su hora, como hace un reproductor.
                    let i = (t as f64 * HERCIOS as f64 / SEGUNDO as f64).round() as usize * 2;
                    let b = s.ConvertToContiguousBuffer().unwrap();
                    let (mut p, mut n) = (std::ptr::null_mut(), 0);
                    b.Lock(&mut p, None, Some(&mut n)).unwrap();
                    let d = std::slice::from_raw_parts(p as *const i16, n as usize / 2);
                    pcm.resize(pcm.len().max(i + d.len()), 0);
                    pcm[i..i + d.len()].copy_from_slice(d);
                    b.Unlock().unwrap();
                }
                if banderas & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
        }
        if std::env::var_os("INSTANTE_PRUEBA").is_none() {
            let _ = std::fs::remove_file(&ruta);
        }
        let errores: Vec<i64> = golpes
            .iter()
            .map(|&g| {
                let (a, b) = ((g - 4000).max(0) as usize, (g + 5000) as usize);
                let mejor = (a..b.min(pcm.len() / 2)).max_by_key(|&i| pcm[i * 2].unsigned_abs());
                mejor.unwrap() as i64 - g
            })
            .collect();
        println!("error en muestras: {errores:?}");
        assert!(errores.iter().all(|e| e.abs() <= 48), "desfase en muestras: {errores:?}");
    }
}
