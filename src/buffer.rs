//! Memoria circular: guarda solo video ya comprimido y audio de los últimos segundos.

use std::collections::VecDeque;
use std::sync::Arc;

/// Los tiempos van en unidades de 100 ns, como en Media Foundation.
pub const SEGUNDO: i64 = 10_000_000;

#[derive(Clone)]
pub struct Video {
    pub t: i64,
    pub clave: bool,
    pub datos: Arc<[u8]>,
}

#[derive(Clone)]
pub struct Audio {
    pub t: i64,
    /// Volumen máximo del trozo, de 0 a 1.
    pub pico: f32,
    pub datos: Arc<[u8]>,
}

/// Lo que necesita el MP4 para llevar el sonido ya comprimido.
#[derive(Clone)]
pub struct Sonido {
    pub cabecera: Vec<u8>,
    /// Un cuadro mudo, para rellenar huecos.
    pub silencio: Arc<[u8]>,
}

#[derive(Clone, Copy, Default)]
pub struct Formato {
    pub ancho: u32,
    pub alto: u32,
    pub fps: u32,
    pub bitrate: u32,
}

#[derive(Default)]
pub struct Memoria {
    pub formato: Formato,
    /// SPS y PPS del H.264; el MP4 los necesita.
    pub cabecera: Vec<u8>,
    pub video: VecDeque<Video>,
    pub audio: VecDeque<Audio>,
    /// La voz va aparte, para poder quitarla después.
    pub micro: VecDeque<Audio>,
    pub sonido: Option<Sonido>,
    pub ventana: i64,
    /// Tiempo extra que se conserva para avisos de la escuadra que llegan tarde.
    pub margen: i64,
}

impl Memoria {
    pub fn reiniciar(&mut self, formato: Formato) {
        self.formato = formato;
        self.cabecera.clear();
        self.video.clear();
        self.audio.clear();
        self.micro.clear();
    }

    pub fn meter_video(&mut self, v: Video) {
        let (t, clave) = (v.t, v.clave);
        // Un clip solo puede empezar en un fotograma clave.
        if self.video.is_empty() && !clave {
            return;
        }
        self.video.push_back(v);
        if clave {
            let corte = t - self.ventana - self.margen;
            if let Some(i) = self.video.iter().rposition(|p| p.clave && p.t <= corte) {
                self.video.drain(..i);
            }
        }
    }

    pub fn meter_audio(&mut self, a: Audio, micro: bool) {
        let limite = a.t - self.ventana - 3 * SEGUNDO;
        let cola = if micro { &mut self.micro } else { &mut self.audio };
        cola.push_back(a);
        while cola.front().is_some_and(|x| x.t < limite) {
            cola.pop_front();
        }
    }

    /// Volumen por tramos de la ventana, del más viejo al más nuevo. `None` si aún no hay video.
    pub fn onda(&self, columnas: usize) -> Vec<Option<f32>> {
        let mut r = vec![None; columnas];
        let (Some(a), Some(b)) = (self.video.front(), self.video.back()) else { return r };
        let paso = (self.ventana / columnas as i64).max(1);
        // Tramos fijos en el tiempo: las barras avanzan enteras y no tiemblan.
        let primero = b.t / paso - columnas as i64 + 1;
        for (i, x) in r.iter_mut().enumerate() {
            if (primero + i as i64 + 1) * paso > a.t {
                *x = Some(0.0);
            }
        }
        for s in &self.audio {
            let i = s.t / paso - primero;
            if let Some(Some(x)) = usize::try_from(i).ok().and_then(|i| r.get_mut(i)) {
                *x = x.max(s.pico.sqrt());
            }
        }
        r
    }

    pub fn bytes(&self) -> usize {
        self.video.iter().map(|v| v.datos.len()).sum::<usize>()
            + self.audio.iter().chain(&self.micro).map(|a| a.datos.len()).sum::<usize>()
    }
}

/// Saca los NAL de tipo SPS (7) y PPS (8) de un fotograma en formato Annex B.
pub fn extraer_cabecera(d: &[u8]) -> Vec<u8> {
    let mut inicios = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i..i + 3] == [0, 0, 1] {
            inicios.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut salida = Vec::new();
    for (n, &ini) in inicios.iter().enumerate() {
        let mut fin = inicios.get(n + 1).map_or(d.len(), |&s| s - 3);
        while fin > ini && d[fin - 1] == 0 {
            fin -= 1;
        }
        if ini < fin && matches!(d[ini] & 0x1f, 7 | 8) {
            salida.extend_from_slice(&[0, 0, 0, 1]);
            salida.extend_from_slice(&d[ini..fin]);
        }
    }
    salida
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn v(seg: i64, clave: bool) -> Video {
        Video { t: seg * SEGUNDO, clave, datos: Arc::from([0u8; 1]) }
    }

    #[test]
    fn conserva_la_ventana_y_empieza_en_clave() {
        let mut m = Memoria { ventana: 5 * SEGUNDO, ..Default::default() };
        for s in 0..60 {
            m.meter_video(v(s, s % 2 == 0));
        }
        let primero = m.video.front().unwrap();
        assert!(primero.clave);
        assert!(m.video.back().unwrap().t - primero.t >= 5 * SEGUNDO);
        assert!(m.video.len() <= 9);
    }

    #[test]
    fn la_onda_marca_solo_lo_grabado() {
        let mut m = Memoria { ventana: 10 * SEGUNDO, ..Default::default() };
        for s in 100..=104 {
            m.meter_video(v(s, true));
        }
        m.meter_audio(Audio { t: 104 * SEGUNDO, pico: 1.0, datos: Arc::from([0u8; 4]) }, false);
        let o = m.onda(10);
        assert_eq!(o.iter().filter(|x| x.is_some()).count(), 5);
        assert_eq!((o[4], o[5], o[9]), (None, Some(0.0), Some(1.0)));
    }

    #[test]
    fn extrae_sps_y_pps() {
        let d = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9];
        assert_eq!(extraer_cabecera(&d), [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
    }
}
