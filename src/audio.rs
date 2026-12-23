//! Graba el sonido del PC o aísla solo el proceso del juego (WASAPI Process Loopback),
//! captura el micrófono y permite mezclar ambos en la pista principal con volúmenes separados.

use crate::aac::{posicion, Compresor};
use crate::buffer::{Memoria, SEGUNDO};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::core::{Error, Interface, Result, GUID, HRESULT, IUnknown, IUnknown_Vtbl, PROPVARIANT};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

pub const HERCIOS: u32 = 48_000;
pub const CANALES: u32 = 2;
/// Bytes por muestra estéreo de 16 bits.
pub const BLOQUE: u32 = 4;

const IID_AGILE_OBJECT: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);

pub fn formato() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: CANALES as u16,
        nSamplesPerSec: HERCIOS,
        nAvgBytesPerSec: HERCIOS * BLOQUE,
        nBlockAlign: BLOQUE as u16,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// Pequeño búfer circular de muestras PCM del micrófono para mezclarlas en vivo con el juego.
#[derive(Default)]
pub struct BandejaVoz {
    tramos: VecDeque<(i64, Vec<i16>)>,
}

impl BandejaVoz {
    fn depositar(&mut self, pos_muestra: i64, pcm_bytes: &[u8], ganancia: f32) {
        let muestras: Vec<i16> = pcm_bytes
            .chunks_exact(2)
            .map(|b| {
                let v = i16::from_le_bytes([b[0], b[1]]) as f32 * ganancia;
                v.clamp(i16::MIN as f32, i16::MAX as f32) as i16
            })
            .collect();
        self.tramos.push_back((pos_muestra, muestras));
        let corte = pos_muestra - (HERCIOS as i64 * 2);
        while self.tramos.front().is_some_and(|(p, m)| *p + (m.len() as i64 / 2) < corte) {
            self.tramos.pop_front();
        }
    }

    fn mezclar_en(&self, pos_destino: i64, pcm_juego: &mut [u8]) {
        let n_estereo = pcm_juego.len() / 4;
        if n_estereo == 0 || self.tramos.is_empty() {
            return;
        }
        let fin_destino = pos_destino + n_estereo as i64;
        for (p_ini, datos) in &self.tramos {
            let n_tramo = (datos.len() / 2) as i64;
            let p_fin = *p_ini + n_tramo;
            if p_fin <= pos_destino || *p_ini >= fin_destino {
                continue;
            }
            let desde = pos_destino.max(*p_ini);
            let hasta = fin_destino.min(p_fin);
            for m in desde..hasta {
                let idx_dst = ((m - pos_destino) as usize) * 4;
                let idx_src = ((m - *p_ini) as usize) * 2;
                for canal in 0..2 {
                    let off = idx_dst + canal * 2;
                    let base = i16::from_le_bytes([pcm_juego[off], pcm_juego[off + 1]]) as i32;
                    let suma = (base + datos[idx_src + canal] as i32)
                        .clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                    let bytes = suma.to_le_bytes();
                    pcm_juego[off] = bytes[0];
                    pcm_juego[off + 1] = bytes[1];
                }
            }
        }
    }
}

/// Lo que se espera a que llegue la voz antes de mezclar: cada hilo recoge su sonido a su ritmo.
pub const ESPERA_MEZCLA: i64 = SEGUNDO * 3 / 10;

/// Junta juego y voz en una pista continua. Avanza con el reloj y no con los paquetes del juego,
/// porque Windows no entrega ninguno cuando el PC está en silencio y la voz se perdería.
#[derive(Default)]
struct Mezclador {
    juego: BandejaVoz,
    /// Muestra hasta la que ya se mezcló.
    hecho: Option<i64>,
}

impl Mezclador {
    /// Sonido mezclado desde la última vez hasta la muestra `limite`.
    fn sacar(&mut self, limite: i64, voz: &BandejaVoz) -> Option<(i64, Vec<u8>)> {
        let desde = self.hecho.unwrap_or(limite).max(limite - HERCIOS as i64 * 2);
        if self.hecho.is_some() && limite <= desde {
            return None;
        }
        self.hecho = Some(limite);
        let mut pcm = vec![0u8; ((limite - desde) * BLOQUE as i64) as usize];
        self.juego.mezclar_en(desde, &mut pcm);
        voz.mezclar_en(desde, &mut pcm);
        (!pcm.is_empty()).then_some((desde, pcm))
    }
}

/// Marca que la pista principal lleva la voz. Al soltarla, también por un error, deja de ser así.
struct Mezclando<'a>(&'a AtomicBool);

impl Drop for Mezclando<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

pub struct Fuente {
    pub memoria: Arc<Mutex<Memoria>>,
    pub activo: Arc<AtomicBool>,
    pub micro_activo: Arc<AtomicBool>,
    pub pausa: Arc<AtomicBool>,
    pub micro: bool,
    pub solo_juego: Arc<AtomicBool>,
    pub pid_juego: Arc<AtomicU32>,
    pub mezclar_voz: Arc<AtomicBool>,
    pub vol_juego: Arc<AtomicU32>,
    pub vol_micro: Arc<AtomicU32>,
    pub bandeja_voz: Arc<Mutex<BandejaVoz>>,
    /// La pista principal está mezclando la voz ahora mismo.
    pub mezclando: Arc<AtomicBool>,
}

impl Fuente {
    fn grabando(&self) -> bool {
        self.activo.load(Ordering::Relaxed) && !self.pausa.load(Ordering::Relaxed)
    }
}

pub fn grabar(f: Fuente, avisar: impl Fn(String)) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut avisado = false;
    loop {
        if !f.grabando() {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        match sesion(&f) {
            Ok(()) => avisado = false,
            Err(e) => {
                if !avisado {
                    avisar(e.message());
                    avisado = true;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn dispositivo_actual(lista: &IMMDeviceEnumerator, micro: bool) -> Result<(IMMDevice, String)> {
    unsafe {
        let d = lista.GetDefaultAudioEndpoint(if micro { eCapture } else { eRender }, eConsole)?;
        let p = d.GetId()?;
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok((d, id))
    }
}

// --- Manejador COM ágil para ActivateAudioInterfaceAsync (Process Loopback en Windows 10 2004+/11) ---

#[repr(C)]
struct ActivadorLoopback {
    vtbl: *const IActivateAudioInterfaceCompletionHandler_Vtbl,
    refs: AtomicU32,
    estado: Mutex<bool>,
    aviso: Condvar,
}

static VTBL_ACTIVADOR: IActivateAudioInterfaceCompletionHandler_Vtbl =
    IActivateAudioInterfaceCompletionHandler_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: act_qi,
            AddRef: act_add_ref,
            Release: act_release,
        },
        ActivateCompleted: act_completado,
    };

unsafe extern "system" fn act_qi(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let g = *iid;
    if g == IActivateAudioInterfaceCompletionHandler::IID || g == IUnknown::IID || g == IID_AGILE_OBJECT {
        *out = this;
        act_add_ref(this);
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn act_add_ref(this: *mut c_void) -> u32 {
    let a = &*(this as *const ActivadorLoopback);
    a.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn act_release(this: *mut c_void) -> u32 {
    let a = &*(this as *const ActivadorLoopback);
    let prev = a.refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(this as *mut ActivadorLoopback));
    }
    prev - 1
}

unsafe extern "system" fn act_completado(this: *mut c_void, _op: *mut c_void) -> HRESULT {
    let a = &*(this as *const ActivadorLoopback);
    *a.estado.lock().unwrap() = true;
    a.aviso.notify_all();
    S_OK
}

#[repr(C)]
struct PropVariantBlobRaw {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    cb_size: u32,
    _pad: u32,
    p_blob: *const u8,
}

unsafe fn cliente_de_proceso(pid: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        ..Default::default()
    };
    params.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
        TargetProcessId: pid,
        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    };
    let pv = PropVariantBlobRaw {
        vt: 65, // VT_BLOB
        r1: 0,
        r2: 0,
        r3: 0,
        cb_size: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        _pad: 0,
        p_blob: &params as *const _ as *const u8,
    };

    let caja = Box::new(ActivadorLoopback {
        vtbl: &VTBL_ACTIVADOR,
        refs: AtomicU32::new(2), // 1 para nuestro puntero local, 1 para el wrapper COM
        estado: Mutex::new(false),
        aviso: Condvar::new(),
    });
    let crudo = Box::into_raw(caja);
    let manejador = IActivateAudioInterfaceCompletionHandler::from_raw(crudo as *mut c_void);

    let res_op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&pv as *const _ as *const PROPVARIANT),
        &manejador,
    );
    drop(manejador);

    let op = match res_op {
        Ok(o) => o,
        Err(e) => {
            act_release(crudo as *mut c_void);
            return Err(e);
        }
    };

    {
        let a = &*crudo;
        let listo = a.estado.lock().unwrap();
        if !*listo {
            let _ = a.aviso.wait_timeout(listo, Duration::from_millis(1500));
        }
    }
    act_release(crudo as *mut c_void);

    let mut hr = HRESULT::default();
    let mut unk: Option<IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unk)?;
    hr.ok()?;
    unk.ok_or_else(|| Error::new(E_FAIL, "sin cliente de audio de proceso"))?.cast()
}

fn proceso_sigue_vivo(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let _ = CloseHandle(h);
            true
        } else {
            false
        }
    }
}

fn escalar_pcm(datos: &[u8], ganancia: f32, salida: &mut Vec<u8>) {
    salida.clear();
    salida.reserve(datos.len());
    if (ganancia - 1.0).abs() < 0.01 {
        salida.extend_from_slice(datos);
        return;
    }
    for par in datos.chunks_exact(2) {
        let v = (i16::from_le_bytes([par[0], par[1]]) as f32 * ganancia)
            .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        salida.extend_from_slice(&v.to_le_bytes());
    }
}

/// Termina cuando cambia el dispositivo o el PID del juego aislado.
fn sesion(f: &Fuente) -> Result<()> {
    unsafe {
        let lista: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let (dispositivo, id) = dispositivo_actual(&lista, f.micro)?;

        let quiere_aislar = !f.micro && f.solo_juego.load(Ordering::Relaxed);
        let pid_inicial = if quiere_aislar { f.pid_juego.load(Ordering::Relaxed) } else { 0 };

        // Si pide solo audio del juego pero aún no hay juego abierto, esperamos sin grabar Spotify/Discord.
        if quiere_aislar && !proceso_sigue_vivo(pid_inicial) {
            let (_, sonido) = Compresor::nuevo()?;
            f.memoria.lock().unwrap().sonido = Some(sonido);
            while f.grabando()
                && f.solo_juego.load(Ordering::Relaxed)
                && !proceso_sigue_vivo(f.pid_juego.load(Ordering::Relaxed))
            {
                std::thread::sleep(Duration::from_millis(250));
            }
            return Ok(());
        }

        let (cliente, usando_proceso) = if quiere_aislar && pid_inicial != 0 {
            match cliente_de_proceso(pid_inicial) {
                Ok(c) => (c, true),
                Err(_) => (dispositivo.Activate::<IAudioClient>(CLSCTX_ALL, None)?, false),
            }
        } else {
            (dispositivo.Activate::<IAudioClient>(CLSCTX_ALL, None)?, false)
        };

        let banderas_init = if f.micro { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK }
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let dur_buf = if usando_proceso { 0 } else { SEGUNDO };
        if cliente
            .Initialize(AUDCLNT_SHAREMODE_SHARED, banderas_init, dur_buf, 0, &formato(), None)
            .is_err()
        {
            cliente.Initialize(AUDCLNT_SHAREMODE_SHARED, banderas_init, SEGUNDO, 0, &formato(), None)?;
        }

        let captura: IAudioCaptureClient = cliente.GetService()?;
        let (mut compresor, sonido) = Compresor::nuevo()?;
        f.memoria.lock().unwrap().sonido = Some(sonido);
        cliente.Start()?;

        let mut esperado = 0i64;
        let mut ultimo = Instant::now();
        let mut listos = vec![];
        let mut revisado = Instant::now();
        let mut buf_trabajo = Vec::with_capacity(16384);
        let mut mezclador: Option<Mezclador> = None;
        let _marca = (!f.micro).then(|| Mezclando(&f.mezclando));

        while f.grabando() {
            std::thread::sleep(Duration::from_millis(45));
            let mezclar = f.mezclar_voz.load(Ordering::Relaxed);
            if !f.micro {
                let junta = mezclar && f.micro_activo.load(Ordering::Relaxed);
                if junta && mezclador.is_none() {
                    mezclador = Some(Mezclador::default());
                } else if !junta {
                    // Al dejar de mezclar, sale lo que quedaba pendiente.
                    if let Some(mut m) = mezclador.take() {
                        let resto = m.sacar(esperado, &f.bandeja_voz.lock().unwrap());
                        if let Some((pos, pcm)) = resto {
                            compresor.meter(pos, &pcm, &mut listos)?;
                        }
                    }
                }
                f.mezclando.store(junta, Ordering::Relaxed);
            }
            while captura.GetNextPacketSize()? > 0 {
                let mut p = std::ptr::null_mut();
                let mut muestras = 0;
                let mut banderas = 0;
                let mut qpc = 0u64;
                captura.GetBuffer(&mut p, &mut muestras, &mut banderas, None, Some(&mut qpc))?;
                let n = (muestras * BLOQUE) as usize;
                let mut pos = posicion(qpc as i64);
                if pos == 0 {
                    pos = posicion(crate::motor::ahora());
                }
                if (pos - esperado).abs() < HERCIOS as i64 / 20 {
                    pos = esperado;
                }
                esperado = pos + muestras as i64;

                let silencio = banderas & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;

                if f.micro {
                    let gan = f.vol_micro.load(Ordering::Relaxed) as f32 / 100.0;
                    if silencio {
                        buf_trabajo.clear();
                        buf_trabajo.resize(n, 0);
                    } else {
                        escalar_pcm(std::slice::from_raw_parts(p, n), gan, &mut buf_trabajo);
                    }
                    if mezclar {
                        f.bandeja_voz.lock().unwrap().depositar(pos, &buf_trabajo, 1.0);
                    }
                    let r = compresor.meter(pos, &buf_trabajo, &mut listos);
                    captura.ReleaseBuffer(muestras)?;
                    r?;
                } else {
                    let gan = f.vol_juego.load(Ordering::Relaxed) as f32 / 100.0;
                    if silencio {
                        buf_trabajo.clear();
                        buf_trabajo.resize(n, 0);
                    } else {
                        escalar_pcm(std::slice::from_raw_parts(p, n), gan, &mut buf_trabajo);
                    }
                    let r = match &mut mezclador {
                        Some(m) => {
                            m.juego.depositar(pos, &buf_trabajo, 1.0);
                            Ok(())
                        }
                        None => compresor.meter(pos, &buf_trabajo, &mut listos),
                    };
                    captura.ReleaseBuffer(muestras)?;
                    r?;
                }
                ultimo = Instant::now();
            }

            if let Some(m) = &mut mezclador {
                let limite = posicion(crate::motor::ahora() - ESPERA_MEZCLA);
                let mezcla = m.sacar(limite, &f.bandeja_voz.lock().unwrap());
                if let Some((pos, pcm)) = mezcla {
                    compresor.meter(pos, &pcm, &mut listos)?;
                }
            } else if ultimo.elapsed() > Duration::from_millis(200) {
                compresor.cerrar(&mut listos)?;
            }
            if !listos.is_empty() {
                let mut m = f.memoria.lock().unwrap();
                for a in listos.drain(..) {
                    if f.grabando() {
                        // Si la pista principal no está en marcha (sonido del PC apagado, sin juego
                        // o con un fallo), la voz va en su propia pista para no perderla.
                        if f.micro && mezclar && f.mezclando.load(Ordering::Relaxed) {
                            continue;
                        }
                        m.meter_audio(a, f.micro);
                    }
                }
            }
            if revisado.elapsed() > Duration::from_secs(1) {
                revisado = Instant::now();
                if !f.micro {
                    let ahora_aislar = f.solo_juego.load(Ordering::Relaxed);
                    let pid_actual = f.pid_juego.load(Ordering::Relaxed);
                    if ahora_aislar != quiere_aislar
                        || (ahora_aislar && (pid_actual != pid_inicial || !proceso_sigue_vivo(pid_inicial)))
                    {
                        return Ok(());
                    }
                }
                if !usando_proceso && dispositivo_actual(&lista, f.micro)?.1 != id {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const PAQUETE: i64 = 480;

    fn paquete(v: i16) -> Vec<u8> {
        v.to_le_bytes().repeat(PAQUETE as usize * 2)
    }

    /// El juego suena solo a ratos y la voz llega siempre tarde: no debe faltar ni una muestra.
    #[test]
    fn la_voz_no_se_corta() {
        let espera = crate::aac::posicion(ESPERA_MEZCLA);
        for tarde in [0, 45, 90, 200] {
            let tarde = tarde * 48;
            let (mut m, mut voz) = (Mezclador::default(), BandejaVoz::default());
            let (mut voz_hasta, mut juego_hasta) = (0, 0);
            let mut salida: Vec<i16> = vec![];
            let mut inicio = None;
            for vuelta in 1..=60i64 {
                let ahora = vuelta * 45 * 48;
                while juego_hasta + PAQUETE <= ahora {
                    // Entre los segundos 1 y 2 el PC está en silencio: no llega nada.
                    if !(48_000..96_000).contains(&juego_hasta) {
                        m.juego.depositar(juego_hasta, &paquete(100), 1.0);
                    }
                    juego_hasta += PAQUETE;
                }
                while voz_hasta + PAQUETE <= ahora - tarde {
                    voz.depositar(voz_hasta, &paquete(1000), 1.0);
                    voz_hasta += PAQUETE;
                }
                if let Some((pos, pcm)) = m.sacar(ahora - espera, &voz) {
                    let desde = *inicio.get_or_insert(pos);
                    assert_eq!(pos, desde + salida.len() as i64 / 2, "la pista es continua");
                    salida.extend(pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                }
            }
            let desde = inicio.unwrap();
            assert!(salida.len() > 48_000 * 2 * 2);
            for (i, &v) in salida.iter().enumerate() {
                let pos = desde + i as i64 / 2;
                if pos >= 0 {
                    let juego = if (48_000..96_000).contains(&pos) { 0 } else { 100 };
                    assert_eq!(v, 1000 + juego, "muestra {pos}, voz {tarde} tarde");
                }
            }
        }
    }

    #[test]
    fn la_marca_se_quita_sola() {
        let b = AtomicBool::new(true);
        drop(Mezclando(&b));
        assert!(!b.load(Ordering::Relaxed));
    }
}
