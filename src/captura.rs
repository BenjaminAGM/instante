//! Copia una pantalla, dibuja opcionalmente el cursor, recorta a la ventana del juego si se pide
//! y convierte a NV12 sin salir de la tarjeta gráfica.

use std::mem::ManuallyDrop;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{BOOL, FALSE, HMODULE, RECT, TRUE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
};

pub struct Pantalla {
    pub dispositivo: ID3D11Device,
    pub contexto: ID3D11DeviceContext,
    salida: IDXGIOutput1,
    duplicado: Option<IDXGIOutputDuplication>,
    pub ancho: u32,
    pub alto: u32,
    /// Izquierda, arriba, derecha y abajo dentro del escritorio.
    pub zona: [i32; 4],
}

/// Un monitor conectado: su nombre para Windows, su tamaño y si es el principal.
#[derive(Clone)]
pub struct Monitor {
    pub nombre: String,
    pub ancho: i32,
    pub alto: i32,
    pub principal: bool,
}

fn nombre_de(d: &DXGI_OUTPUT_DESC) -> String {
    String::from_utf16_lossy(&d.DeviceName).trim_end_matches(char::from(0)).into()
}

pub fn monitores() -> Vec<Monitor> {
    let mut r = vec![];
    unsafe {
        let Ok(fabrica) = CreateDXGIFactory1::<IDXGIFactory1>() else { return r };
        for a in 0.. {
            let Ok(adaptador) = fabrica.EnumAdapters1(a) else { break };
            for s in 0.. {
                let Ok(salida) = adaptador.EnumOutputs(s) else { break };
                let Ok(d) = salida.GetDesc() else { continue };
                let c = d.DesktopCoordinates;
                if d.AttachedToDesktop.as_bool() {
                    r.push(Monitor {
                        nombre: nombre_de(&d),
                        ancho: c.right - c.left,
                        alto: c.bottom - c.top,
                        principal: c.left == 0 && c.top == 0,
                    });
                }
            }
        }
    }
    r
}

/// Abre el monitor pedido o, si ya no está, el principal. Crea el dispositivo en la tarjeta
/// que lo maneja.
pub fn abrir(nombre: &str) -> Result<Pantalla> {
    let existe = monitores().iter().any(|m| m.nombre == nombre);
    unsafe {
        let fabrica: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        loop {
            let adaptador = fabrica.EnumAdapters1(a)?;
            a += 1;
            let mut s = 0;
            while let Ok(salida) = adaptador.EnumOutputs(s) {
                s += 1;
                let desc = salida.GetDesc()?;
                let r = desc.DesktopCoordinates;
                let es = if existe { nombre_de(&desc) == nombre } else { r.left == 0 && r.top == 0 };
                if !desc.AttachedToDesktop.as_bool() || !es {
                    continue;
                }
                let mut dispositivo = None;
                let mut contexto = None;
                D3D11CreateDevice(
                    &adaptador,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT
                        | D3D11_CREATE_DEVICE_VIDEO_SUPPORT
                        | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut dispositivo),
                    None,
                    Some(&mut contexto),
                )?;
                let dispositivo: ID3D11Device = dispositivo.unwrap();
                let _ = dispositivo.cast::<ID3D11Multithread>()?.SetMultithreadProtected(TRUE);
                return Ok(Pantalla {
                    dispositivo,
                    contexto: contexto.unwrap(),
                    salida: salida.cast()?,
                    duplicado: None,
                    ancho: (r.right - r.left) as u32,
                    alto: (r.bottom - r.top) as u32,
                    zona: [r.left, r.top, r.right, r.bottom],
                });
            }
        }
    }
}

pub struct Conversor {
    pub copia: ID3D11Texture2D,
    admite_gdi: bool,
    video: ID3D11VideoContext,
    procesador: ID3D11VideoProcessor,
    entrada: ID3D11VideoProcessorInputView,
    destinos: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    siguiente: usize,
    recorte_actual: Option<RECT>,
}

impl Pantalla {
    /// `texturas` NV12 en rotación: el codificador se queda con cada una un rato.
    pub fn conversor(&self, ancho: u32, alto: u32, fps: u32, texturas: usize) -> Result<Conversor> {
        unsafe {
            let dv: ID3D11VideoDevice = self.dispositivo.cast()?;
            let video: ID3D11VideoContext = self.contexto.cast()?;

            let contenido = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                InputWidth: self.ancho,
                InputHeight: self.alto,
                OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                OutputWidth: ancho,
                OutputHeight: alto,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let lista = dv.CreateVideoProcessorEnumerator(&contenido)?;
            let procesador = dv.CreateVideoProcessor(&lista, 0)?;
            video.VideoProcessorSetOutputColorSpace(
                &procesador,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x14 },
            );

            let vista_in = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };

            // Primero intentamos con soporte GDI en GPU para poder pintar el cursor de Windows sin copias extra.
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: self.ancho,
                Height: self.alto,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                MiscFlags: D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32,
                ..Default::default()
            };

            let (copia, entrada, admite_gdi) = {
                let mut tex = None;
                let mut vin = None;
                let gdi_ok = self.dispositivo.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok()
                    && tex.as_ref().is_some_and(|t| {
                        dv.CreateVideoProcessorInputView(t, &lista, &vista_in, Some(&mut vin)).is_ok()
                    });
                if gdi_ok {
                    (tex.unwrap(), vin.unwrap(), true)
                } else {
                    desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
                    desc.MiscFlags = 0;
                    let mut tex2 = None;
                    self.dispositivo.CreateTexture2D(&desc, None, Some(&mut tex2))?;
                    let tex2 = tex2.unwrap();
                    let mut vin2 = None;
                    dv.CreateVideoProcessorInputView(&tex2, &lista, &vista_in, Some(&mut vin2))?;
                    (tex2, vin2.unwrap(), false)
                }
            };

            desc.Width = ancho;
            desc.Height = alto;
            desc.Format = DXGI_FORMAT_NV12;
            desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
            desc.MiscFlags = 0;
            let vista = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut destinos = Vec::with_capacity(texturas);
            for _ in 0..texturas {
                let mut t = None;
                self.dispositivo.CreateTexture2D(&desc, None, Some(&mut t))?;
                let t: ID3D11Texture2D = t.unwrap();
                let mut v = None;
                dv.CreateVideoProcessorOutputView(&t, &lista, &vista, Some(&mut v))?;
                destinos.push((t, v.unwrap()));
            }

            Ok(Conversor {
                copia,
                admite_gdi,
                video,
                procesador,
                entrada,
                destinos,
                siguiente: 0,
                recorte_actual: None,
            })
        }
    }

    /// Trae el último fotograma y dibuja el cursor si está activado. Verdadero si la imagen cambió.
    pub fn actualizar(&mut self, c: &Conversor, dibujar_cursor: bool) -> bool {
        let mut nuevo = false;
        unsafe {
            if self.duplicado.is_none() {
                self.duplicado = self.salida.DuplicateOutput(&self.dispositivo).ok();
            }
            let Some(dup) = &self.duplicado else { return false };
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut recurso = None;
            match dup.AcquireNextFrame(0, &mut info, &mut recurso) {
                Ok(()) => {
                    if info.LastPresentTime != 0 {
                        if let Some(tex) = recurso.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                            let mut d = D3D11_TEXTURE2D_DESC::default();
                            tex.GetDesc(&mut d);
                            if d.Width == self.ancho && d.Height == self.alto {
                                self.contexto.CopyResource(&c.copia, &tex);
                                if dibujar_cursor && c.admite_gdi {
                                    self.pintar_cursor(&c.copia);
                                }
                                nuevo = true;
                            }
                        }
                    }
                    let _ = dup.ReleaseFrame();
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                Err(_) => self.duplicado = None,
            }
        }
        nuevo
    }

    unsafe fn pintar_cursor(&self, destino: &ID3D11Texture2D) {
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags != CURSOR_SHOWING || ci.hCursor.is_invalid() {
            return;
        }
        let [mx1, my1, mx2, my2] = self.zona;
        if ci.ptScreenPos.x < mx1
            || ci.ptScreenPos.x >= mx2
            || ci.ptScreenPos.y < my1
            || ci.ptScreenPos.y >= my2
        {
            return;
        }
        let (mut hx, mut hy) = (0i32, 0i32);
        let mut ii = ICONINFO::default();
        if GetIconInfo(ci.hCursor, &mut ii).is_ok() {
            hx = ii.xHotspot as i32;
            hy = ii.yHotspot as i32;
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask);
            }
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor);
            }
        }
        if let Ok(sup) = destino.cast::<IDXGISurface1>() {
            if let Ok(hdc) = sup.GetDC(FALSE) {
                let x = ci.ptScreenPos.x - mx1 - hx;
                let y = ci.ptScreenPos.y - my1 - hy;
                let _ = DrawIconEx(hdc, x, y, ci.hCursor, 0, 0, 0, None, DI_NORMAL);
                let _ = sup.ReleaseDC(None);
            }
        }
    }

    /// Verdadero si el monitor cambió de resolución y hay que empezar de nuevo.
    pub fn cambio_de_tamano(&self) -> bool {
        unsafe {
            self.salida.GetDesc().is_ok_and(|d| {
                let r = d.DesktopCoordinates;
                (r.right - r.left) as u32 != self.ancho || (r.bottom - r.top) as u32 != self.alto
            })
        }
    }
}

impl Conversor {
    /// Recorta en GPU la captura únicamente al rectángulo del juego cuando "Solo ventana del juego" está activo.
    pub fn fijar_recorte(&mut self, rect: Option<RECT>) {
        if self.recorte_actual == rect {
            return;
        }
        self.recorte_actual = rect;
        unsafe {
            match rect {
                Some(r) => {
                    self.video.VideoProcessorSetStreamSourceRect(
                        &self.procesador,
                        0,
                        BOOL(1),
                        Some(&r),
                    );
                }
                None => {
                    self.video.VideoProcessorSetStreamSourceRect(&self.procesador, 0, BOOL(0), None);
                }
            }
        }
    }

    pub fn convertir(&mut self) -> Result<ID3D11Texture2D> {
        unsafe {
            let (textura, vista) = &self.destinos[self.siguiente];
            self.siguiente = (self.siguiente + 1) % self.destinos.len();
            let mut flujo = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: TRUE,
                pInputSurface: ManuallyDrop::new(Some(self.entrada.clone())),
                ..Default::default()
            }];
            let r = self.video.VideoProcessorBlt(&self.procesador, vista, 0, &flujo);
            ManuallyDrop::drop(&mut flujo[0].pInputSurface);
            r?;
            Ok(textura.clone())
        }
    }
}
