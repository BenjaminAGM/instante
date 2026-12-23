//! Escribe el MP4 (un tramo simple o múltiples kills concatenadas de una ronda).
//! El video ya viene comprimido en H.264, así que guardar o unir tramos de ronda casi no usa CPU.

use crate::aac::{self, muestra, CUADRO};
use crate::buffer::{Audio, Memoria, Video, SEGUNDO};
use crate::codificador::{duracion_fotograma, tipo_video};
use std::path::Path;
use std::sync::Mutex;
use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::*;

/// Fotogramas que cubren `desde..=hasta`, comenzando en el fotograma clave anterior.
fn recortar_tramo(todos: &[Video], (desde, hasta): (i64, i64)) -> Vec<Video> {
    let fin = todos.partition_point(|v| v.t <= hasta);
    let sub = &todos[..fin];
    let ini = sub.iter().rposition(|v| v.clave && v.t <= desde).unwrap_or(0);
    sub[ini..].to_vec()
}

/// Une los intervalos cuyos fotogramas clave se solapan para no duplicar cuadros en un montaje de ronda.
fn normalizar_tramos(todos: &[Video], pedidos: &[(i64, i64)]) -> Vec<Vec<Video>> {
    let mut segmentos: Vec<Vec<Video>> = Vec::new();
    let mut ordenados = pedidos.to_vec();
    ordenados.sort_by_key(|t| t.0);

    let mut rangos_reales: Vec<(i64, i64)> = Vec::new();
    for (desde, hasta) in ordenados {
        let seg = recortar_tramo(todos, (desde, hasta));
        let (Some(prim), Some(ult)) = (seg.first(), seg.last()) else { continue };
        let (r_ini, r_fin) = (prim.t, ult.t);
        if let Some((_, prev_fin)) = rangos_reales.last_mut() {
            if r_ini <= *prev_fin + SEGUNDO / 2 {
                *prev_fin = (*prev_fin).max(r_fin);
                continue;
            }
        }
        rangos_reales.push((r_ini, r_fin));
    }

    for (ini, fin) in rangos_reales {
        let seg = recortar_tramo(todos, (ini, fin));
        if !seg.is_empty() {
            segmentos.push(seg);
        }
    }
    segmentos
}

/// Una pista que no suena en ningún tramo (por ejemplo, la voz de antes de mezclarla) no se guarda.
fn suena_en(t: i64, segmentos: &[Vec<Video>]) -> bool {
    segmentos.iter().any(|s| match (s.first(), s.last()) {
        (Some(a), Some(b)) => (a.t..=b.t).contains(&t),
        _ => false,
    })
}

/// Guarda un clip simple (`tramo` opcional).
pub fn guardar(
    memoria: &Mutex<Memoria>,
    ruta: &Path,
    tramo: Option<(i64, i64)>,
) -> Result<(f64, i64)> {
    match tramo {
        Some(t) => guardar_tramos(memoria, ruta, Some(&[t])),
        None => guardar_tramos(memoria, ruta, None),
    }
}

/// Guarda uno o varios tramos (por ejemplo todas las kills de una ronda concatenadas en un solo MP4).
pub fn guardar_tramos(
    memoria: &Mutex<Memoria>,
    ruta: &Path,
    tramos: Option<&[(i64, i64)]>,
) -> Result<(f64, i64)> {
    let (formato, cabecera, segmentos, sonidos, sonido) = {
        let m = memoria.lock().unwrap();
        let todos: Vec<Video> = m.video.iter().cloned().collect();
        let segmentos = match tramos {
            Some(lista) if !lista.is_empty() => normalizar_tramos(&todos, lista),
            _ => {
                if todos.is_empty() {
                    vec![]
                } else {
                    vec![todos]
                }
            }
        };
        let sonidos: Vec<Vec<Audio>> = [&m.audio, &m.micro]
            .into_iter()
            .filter(|c| c.iter().any(|a| suena_en(a.t, &segmentos)))
            .map(|c| c.iter().cloned().collect())
            .collect();
        (m.formato, m.cabecera.clone(), segmentos, sonidos, m.sonido.clone())
    };

    if segmentos.is_empty() || cabecera.is_empty() {
        return Err(windows::core::Error::new(E_FAIL, "todavía no hay nada grabado"));
    }

    let primer_instante = segmentos[0][0].t;
    let fotograma = duracion_fotograma(formato.fps);

    unsafe {
        let ruta_w = HSTRING::from(ruta.as_os_str());
        let escritor = MFCreateSinkWriterFromURL(&ruta_w, None, None)?;

        let h264 = tipo_video(&MFVideoFormat_H264, formato)?;
        h264.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &cabecera)?;
        let pv = escritor.AddStream(&h264)?;
        escritor.SetInputMediaType(pv, &h264, None)?;

        let mut streams_audio = vec![];
        if let Some(s) = &sonido {
            for _ in &sonidos {
                let tipo = aac::tipo_aac(s)?;
                let pa = escritor.AddStream(&tipo)?;
                escritor.SetInputMediaType(pa, &tipo, None)?;
                streams_audio.push(pa);
            }
        }

        escritor.BeginWriting()?;

        let mut cursor_salida = 0i64;

        for seg_video in &segmentos {
            let inicio_seg = seg_video[0].t;
            let duracion_seg = seg_video[seg_video.len() - 1].t - inicio_seg + fotograma;

            let mut pistas_seg = vec![];
            if let Some(s) = &sonido {
                for (pa, audio_src) in streams_audio.iter().zip(sonidos.iter()) {
                    pistas_seg.push((*pa, aac::pista(audio_src, s, inicio_seg, duracion_seg)));
                }
            }

            let mut hecho = 0usize;
            let total = pistas_seg.first().map_or(0, |p| p.1.len());
            let mut sonido_hasta = |limite_local: i64| -> Result<()> {
                while hecho < total {
                    let t_local = aac::instante(hecho as i64 * CUADRO);
                    if t_local > limite_local {
                        break;
                    }
                    let dur = aac::instante((hecho as i64 + 1) * CUADRO) - t_local;
                    let t_out = cursor_salida + t_local;
                    for (pa, cuadros) in &pistas_seg {
                        escritor.WriteSample(*pa, &muestra(&cuadros[hecho], t_out, dur)?)?;
                    }
                    hecho += 1;
                }
                Ok(())
            };

            for (i, v) in seg_video.iter().enumerate() {
                let t_local = v.t - inicio_seg;
                sonido_hasta(t_local)?;
                let dur = seg_video.get(i + 1).map_or(fotograma, |sig| sig.t - v.t);
                let s = muestra(&v.datos, cursor_salida + t_local, dur)?;
                if v.clave {
                    s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                }
                escritor.WriteSample(pv, &s)?;
            }
            sonido_hasta(duracion_seg)?;
            cursor_salida += duracion_seg;
        }

        escritor.Finalize()?;
        Ok((cursor_salida as f64 / SEGUNDO as f64, primer_instante))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn recorta_y_une_tramos_sin_solapar() {
        let todos: Vec<Video> = (100..250)
            .map(|t| Video { t: t * SEGUNDO, clave: t % 10 == 0, datos: Arc::from([0u8; 1]) })
            .collect();
        let segs = normalizar_tramos(
            &todos,
            &[(115 * SEGUNDO, 125 * SEGUNDO), (122 * SEGUNDO, 134 * SEGUNDO), (185 * SEGUNDO, 195 * SEGUNDO)],
        );
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0][0].t, 110 * SEGUNDO);
        assert_eq!(segs[0].last().unwrap().t, 134 * SEGUNDO);
        assert_eq!(segs[1][0].t, 180 * SEGUNDO);
        assert_eq!(segs[1].last().unwrap().t, 195 * SEGUNDO);
        assert!(suena_en(120 * SEGUNDO, &segs) && suena_en(190 * SEGUNDO, &segs));
        assert!(!suena_en(150 * SEGUNDO, &segs) && !suena_en(100 * SEGUNDO, &segs));
    }
}
