//! Codificador H.264 de Media Foundation: usa NVENC, AMF o QuickSync si existen.

use crate::buffer::{extraer_cabecera, Formato, Memoria, Video, SEGUNDO};
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use windows::core::{Interface, Result, GUID, PWSTR, VARIANT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

const TEXTURAS: usize = 4;

pub struct Codificador {
    mft: IMFTransform,
    /// Solo los codificadores por hardware son asíncronos y avisan con eventos.
    eventos: Option<IMFMediaEventGenerator>,
    pedidos: u32,
    /// Fotogramas entregados que aún no han salido.
    en_vuelo: usize,
    api: Option<ICodecAPI>,
    ultima_clave: i64,
    pub nombre: String,
    _gestor: Option<IMFDXGIDeviceManager>,
}

pub fn tipo_video(subtipo: &GUID, f: Formato) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtipo)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (f.ancho as u64) << 32 | f.alto as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (f.fps as u64) << 32 | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
        Ok(t)
    }
}

fn candidatos(hardware: bool) -> Result<Vec<IMFActivate>> {
    unsafe {
        let entrada = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let salida = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };
        let banderas = if hardware { MFT_ENUM_FLAG_HARDWARE } else { MFT_ENUM_FLAG_SYNCMFT };
        let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            banderas | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&entrada),
            Some(&salida),
            &mut lista,
            &mut n,
        )?;
        let mut r = Vec::new();
        for i in 0..n as usize {
            if let Some(a) = std::ptr::read(lista.add(i)) {
                r.push(a);
            }
        }
        CoTaskMemFree(Some(lista as *const _));
        Ok(r)
    }
}

fn nombre_de(a: &IMFActivate) -> String {
    unsafe {
        let mut p = PWSTR::null();
        let mut n = 0;
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_err() {
            return "H.264".into();
        }
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn preparar(
    a: &IMFActivate,
    hardware: bool,
    dispositivo: &ID3D11Device,
    f: Formato,
) -> Result<Codificador> {
    unsafe {
        let mft: IMFTransform = a.ActivateObject()?;
        let mut gestor = None;
        let mut eventos = None;
        if hardware {
            mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let mut ficha = 0;
            let mut g = None;
            MFCreateDXGIDeviceManager(&mut ficha, &mut g)?;
            let g: IMFDXGIDeviceManager = g.unwrap();
            g.ResetDevice(dispositivo, ficha)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, g.as_raw() as usize)?;
            gestor = Some(g);
            eventos = Some(mft.cast::<IMFMediaEventGenerator>()?);
        }

        if let Ok(api) = mft.cast::<ICodecAPI>() {
            // Ajustes opcionales: si un codificador no admite alguno, sigue igual.
            let poner = |clave: &GUID, valor: VARIANT| {
                let _ = api.SetValue(clave, &valor);
            };
            poner(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(0u32)); // CBR
            poner(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(f.bitrate));
            // Las claves se piden por tiempo, una por segundo; esto es solo un tope.
            poner(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(f.fps * 2));
            poner(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
            poner(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
        }

        let salida = tipo_video(&MFVideoFormat_H264, f)?;
        salida.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        mft.SetOutputType(0, &salida, 0)?;
        mft.SetInputType(0, &tipo_video(&MFVideoFormat_NV12, f)?, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        Ok(Codificador { eventos, pedidos: 0, en_vuelo: 0, api: mft.cast().ok(), ultima_clave: 0, nombre: nombre_de(a), mft, _gestor: gestor })
    }
}

impl Codificador {
    /// Prueba primero los codificadores de la tarjeta gráfica y, si no hay, el de CPU.
    pub fn nuevo(dispositivo: &ID3D11Device, f: Formato, cpu: bool) -> Result<Codificador> {
        let mut ultimo = windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND);
        for hardware in [true, false] {
            if hardware && cpu {
                continue;
            }
            for a in candidatos(hardware)? {
                match preparar(&a, hardware, dispositivo, f) {
                    Ok(c) => return Ok(c),
                    Err(e) => ultimo = e,
                }
            }
        }
        Err(ultimo)
    }

    pub fn por_hardware(&self) -> bool {
        self.eventos.is_some()
    }

    /// Texturas que necesita. Con hardware se controla cuántas están en uso y bastan pocas.
    pub fn texturas(&self) -> usize {
        if self.por_hardware() { TEXTURAS } else { 8 }
    }

    /// Entrega un fotograma. Falso si el codificador va atrasado y hay que esperar.
    pub fn codificar(
        &mut self,
        textura: impl FnOnce() -> Result<ID3D11Texture2D>,
        t: i64,
        duracion: i64,
        memoria: &Mutex<Memoria>,
    ) -> Result<bool> {
        self.atender(memoria)?;
        if self.eventos.is_some() && (self.pedidos == 0 || self.en_vuelo + 1 >= TEXTURAS) {
            return Ok(false);
        }
        if t - self.ultima_clave >= SEGUNDO {
            self.ultima_clave = t;
            if let Some(api) = &self.api {
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))
                };
            }
        }
        unsafe {
            let buffer =
                MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &textura()?, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let muestra = MFCreateSample()?;
            muestra.AddBuffer(&buffer)?;
            muestra.SetSampleTime(t)?;
            muestra.SetSampleDuration(duracion)?;
            self.mft.ProcessInput(0, &muestra, 0)?;
        }
        if self.eventos.is_some() {
            self.pedidos -= 1;
        }
        self.en_vuelo += 1;
        self.atender(memoria)?;
        Ok(true)
    }

    /// Recoge lo que el codificador ya tenga listo.
    pub fn atender(&mut self, memoria: &Mutex<Memoria>) -> Result<()> {
        let Some(eventos) = self.eventos.clone() else {
            while self.sacar(memoria)? {}
            return Ok(());
        };
        loop {
            let evento = match unsafe { eventos.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e),
            };
            let tipo = unsafe { evento.GetType()? } as i32;
            if tipo == METransformNeedInput.0 {
                self.pedidos += 1;
            } else if tipo == METransformHaveOutput.0 {
                self.sacar(memoria)?;
            }
        }
    }

    /// Mueve un fotograma comprimido a la memoria. Falso si no había ninguno.
    fn sacar(&mut self, memoria: &Mutex<Memoria>) -> Result<bool> {
        unsafe {
            let info = self.mft.GetOutputStreamInfo(0)?;
            let propias = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            let muestra = if info.dwFlags & propias != 0 {
                None
            } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 20))?)?;
                Some(s)
            };
            let mut salida = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(muestra),
                ..Default::default()
            }];
            let mut estado = 0;
            let r = self.mft.ProcessOutput(0, &mut salida, &mut estado);
            let muestra = ManuallyDrop::take(&mut salida[0].pSample);
            drop(ManuallyDrop::take(&mut salida[0].pEvents));

            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let tipo = self.mft.GetOutputAvailableType(0, 0)?;
                    self.mft.SetOutputType(0, &tipo, 0)?;
                    return Ok(true);
                }
                Err(e) => return Err(e),
            }
            let Some(muestra) = muestra else { return Ok(false) };
            self.en_vuelo = self.en_vuelo.saturating_sub(1);

            let buffer = muestra.ConvertToContiguousBuffer()?;
            let mut p = std::ptr::null_mut();
            let mut n = 0;
            buffer.Lock(&mut p, None, Some(&mut n))?;
            let datos: std::sync::Arc<[u8]> = std::slice::from_raw_parts(p, n as usize).into();
            buffer.Unlock()?;

            let clave = muestra.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let t = muestra.GetSampleTime()?;

            let mut m = memoria.lock().unwrap();
            if m.cabecera.is_empty() && clave {
                m.cabecera = extraer_cabecera(&datos);
                if m.cabecera.is_empty() {
                    m.cabecera = self.cabecera_del_tipo().unwrap_or_default();
                }
            }
            m.meter_video(Video { t, clave, datos });
            Ok(true)
        }
    }

    fn cabecera_del_tipo(&self) -> Result<Vec<u8>> {
        unsafe {
            let tipo = self.mft.GetOutputCurrentType(0)?;
            let n = tipo.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
            let mut v = vec![0; n as usize];
            tipo.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut v, None)?;
            Ok(v)
        }
    }
}

pub fn duracion_fotograma(fps: u32) -> i64 {
    SEGUNDO / fps as i64
}
