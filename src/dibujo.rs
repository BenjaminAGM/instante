//! Motor de dibujo limpio: tarjetas oscuras translúcidas, bordes sutiles, acentos por tema
//! Black Clover (Asta, Yami, Yuno, Noelle) y fondo atmosférico integrado o personalizado.

use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::System::Com::IStream;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Paleta limpia (0xRRGGBB): obsidiana neutra, texto nítido y acento reservado a lo activo.
pub const FONDO: u32 = 0x0B0C11;
pub const PISTA: u32 = 0x13151F;
pub const TEXTO: u32 = 0xF3F5F9;
pub const ROTULO: u32 = 0xCFD5E2;
pub const SUAVE: u32 = 0x8F97A8;
pub const ORO: u32 = 0xE5C158;
pub const ROJO_ENCIMA: u32 = 0xE11D48;
pub const AMBAR: u32 = 0xF0B454;

/// Superficies translúcidas limpias (ARGB).
pub const VIDRIO_TARJETA: u32 = 0xC810121A;
pub const VIDRIO_PISTA: u32 = 0xBA090A10;
pub const VIDRIO_BOTON: u32 = 0xCC1A1D29;
pub const VIDRIO_ENCIMA: u32 = 0xE025293A;
pub const BORDE_SUTIL: u32 = 0x1EFFFFFF;
pub const BORDE_PISTA: u32 = 0x14FFFFFF;

const FONDO_INTEGRADO: &[u8] = include_bytes!("fondo.jpg");

static TEMA_ACTUAL: AtomicU32 = AtomicU32::new(0);

/// (acento_brillante, grad_arriba, grad_abajo, secundario_suave, borde_hover_argb)
pub fn paleta_tema() -> (u32, u32, u32, u32, u32) {
    match TEMA_ACTUAL.load(Ordering::Relaxed) {
        // 1: Yami (Oscuridad)
        1 => (0xA855F7, 0xFF9333EA, 0xFF6B21A8, 0xD8B4FE, 0x66A855F7),
        // 2: Yuno (Espíritu del viento)
        2 => (0x10B981, 0xFF10B981, 0xFF059669, 0xA7F3D0, 0x6610B981),
        // 3: Noelle (Valquiria marina)
        3 => (0x3B82F6, 0xFF3B82F6, 0xFF1D4ED8, 0xBFDBFE, 0x663B82F6),
        // 0: Asta (Anti-Magia carmesí)
        _ => (0xE11D48, 0xFFE11D48, 0xFFB21236, 0xFDA4AF, 0x66E11D48),
    }
}

pub fn fijar_tema(tema: u32) {
    TEMA_ACTUAL.store(tema.min(3), Ordering::Relaxed);
}

pub fn color_acento() -> u32 {
    paleta_tema().0
}

pub fn color_suave_tema() -> u32 {
    paleta_tema().3
}

struct FuenteFondo {
    _flujo: IStream,
    imagen: *mut GpBitmap,
    ancho: i32,
    alto: i32,
    externo: bool,
}

impl Drop for FuenteFondo {
    fn drop(&mut self) {
        unsafe {
            if !self.imagen.is_null() {
                let _ = GdipDisposeImage(self.imagen as *mut GpImage);
            }
        }
    }
}

struct CacheFondo {
    fuente: Option<FuenteFondo>,
    cargado: bool,
    ancho: i32,
    alto: i32,
    dc: HDC,
    mapa: HBITMAP,
    viejo: HGDIOBJ,
}

impl Default for CacheFondo {
    fn default() -> Self {
        Self {
            fuente: None,
            cargado: false,
            ancho: 0,
            alto: 0,
            dc: HDC::default(),
            mapa: HBITMAP::default(),
            viejo: HGDIOBJ::default(),
        }
    }
}

thread_local!(static FONDO_CACHE: RefCell<CacheFondo> = RefCell::new(CacheFondo::default()));

pub fn recargar_fondo() {
    FONDO_CACHE.with(|celda| {
        let mut c = celda.borrow_mut();
        unsafe {
            if !c.dc.is_invalid() {
                SelectObject(c.dc, c.viejo);
                let _ = DeleteObject(c.mapa);
                let _ = DeleteDC(c.dc);
            }
        }
        c.dc = HDC::default();
        c.mapa = HBITMAP::default();
        c.viejo = HGDIOBJ::default();
        c.ancho = 0;
        c.alto = 0;
        c.fuente = None;
        c.cargado = false;
    });
}

pub fn colorref(c: u32) -> COLORREF {
    COLORREF((c & 0xff) << 16 | (c & 0xff00) | c >> 16)
}

pub fn iniciar() {
    unsafe {
        let mut ficha = 0;
        let entrada = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut ficha, &entrada, null_mut());
    }
}

pub fn rutas_fondo_personalizado() -> Vec<PathBuf> {
    let mut rutas = Vec::new();
    if let Some(app) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(app).join("Instante");
        for n in ["fondo_usuario.png", "fondo_usuario.jpg", "fondo_usuario.bmp", "fondo.png", "fondo.jpg", "fondo.jpeg"] {
            rutas.push(dir.join(n));
        }
    }
    if let Result::Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for n in ["fondo.png", "fondo.jpg", "fondo.jpeg"] {
                rutas.push(dir.join(n));
            }
        }
    }
    rutas
}

fn decodificar_imagen(datos: &[u8], externo: bool) -> Option<FuenteFondo> {
    unsafe {
        let flujo = SHCreateMemStream(Some(datos))?;
        let mut bmp = null_mut();
        if GdipCreateBitmapFromStream(&flujo, &mut bmp) != Ok || bmp.is_null() {
            return None;
        }
        let (mut an, mut al) = (0u32, 0u32);
        let _ = GdipGetImageWidth(bmp as *mut GpImage, &mut an);
        let _ = GdipGetImageHeight(bmp as *mut GpImage, &mut al);
        if an == 0 || al == 0 {
            let _ = GdipDisposeImage(bmp as *mut GpImage);
            return None;
        }
        Some(FuenteFondo { _flujo: flujo, imagen: bmp, ancho: an as i32, alto: al as i32, externo })
    }
}

fn cargar_fuente_fondo() -> Option<FuenteFondo> {
    for ruta in rutas_fondo_personalizado() {
        if let std::result::Result::Ok(datos) = std::fs::read(&ruta) {
            if let Some(f) = decodificar_imagen(&datos, true) {
                return Some(f);
            }
        }
    }
    decodificar_imagen(FONDO_INTEGRADO, false)
}

fn con_fondo_escalado<R>(referencia: HDC, an: i32, al: i32, f: impl FnOnce(HDC) -> R) -> Option<R> {
    if an <= 0 || al <= 0 {
        return None;
    }
    FONDO_CACHE.with(|celda| {
        let mut c = celda.borrow_mut();
        if !c.cargado {
            c.fuente = cargar_fuente_fondo();
            c.cargado = true;
        }
        if c.ancho != an || c.alto != al || c.dc.is_invalid() {
            unsafe {
                if !c.dc.is_invalid() {
                    SelectObject(c.dc, c.viejo);
                    let _ = DeleteObject(c.mapa);
                    let _ = DeleteDC(c.dc);
                }
                let dc = CreateCompatibleDC(referencia);
                let mapa = CreateCompatibleBitmap(referencia, an, al);
                let viejo = SelectObject(dc, mapa);
                rellenar(dc, RECT { left: 0, top: 0, right: an, bottom: al }, FONDO);

                if let Some(fuente) = &c.fuente {
                    let mut g = null_mut();
                    GdipCreateFromHDC(dc, &mut g);
                    GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
                    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);

                    let esc_x = an as f32 / fuente.ancho as f32;
                    let esc_y = al as f32 / fuente.alto as f32;
                    let esc = esc_x.max(esc_y);
                    let dw = (fuente.ancho as f32 * esc).ceil() as i32;
                    let dh = (fuente.alto as f32 * esc).ceil() as i32;
                    let dx = (an - dw) / 2;
                    let dy = (al - dh) / 2;
                    GdipDrawImageRectI(g, fuente.imagen as *mut GpImage, dx, dy, dw, dh);

                    let velo = if fuente.externo { 0x9C0A0B10u32 } else { 0x200A0B10u32 };
                    let mut brocha = null_mut();
                    GdipCreateSolidFill(velo, &mut brocha);
                    GdipFillRectangleI(g, brocha as *mut GpBrush, 0, 0, an, al);
                    GdipDeleteBrush(brocha as *mut GpBrush);
                    GdipDeleteGraphics(g);
                }

                c.ancho = an;
                c.alto = al;
                c.dc = dc;
                c.mapa = mapa;
                c.viejo = viejo;
            }
        }
        Some(f(c.dc))
    })
}

pub fn pintar_fondo(dc: HDC, hwnd: HWND) {
    let mut cr = RECT::default();
    unsafe {
        if GetClientRect(hwnd, &mut cr).is_err() || cr.right <= 0 || cr.bottom <= 0 {
            return;
        }
        let ok = con_fondo_escalado(dc, cr.right, cr.bottom, |fondo_dc| {
            let _ = BitBlt(dc, 0, 0, cr.right, cr.bottom, fondo_dc, 0, 0, SRCCOPY);
        });
        if ok.is_none() {
            rellenar(dc, cr, FONDO);
        }
    }
}

fn pintar_fondo_control(dc: HDC, hijo: HWND, r: RECT) {
    unsafe {
        if let std::result::Result::Ok(padre) = GetParent(hijo) {
            let mut cr = RECT::default();
            if GetClientRect(padre, &mut cr).is_ok() && cr.right > 0 && cr.bottom > 0 {
                let mut pt = [POINT { x: 0, y: 0 }];
                MapWindowPoints(hijo, padre, &mut pt);
                let (ox, oy) = (pt[0].x, pt[0].y);
                let (an, al) = (r.right - r.left, r.bottom - r.top);
                let ok = con_fondo_escalado(dc, cr.right, cr.bottom, |fondo_dc| {
                    let _ = BitBlt(dc, r.left, r.top, an, al, fondo_dc, ox + r.left, oy + r.top, SRCCOPY);
                });
                if ok.is_some() {
                    return;
                }
            }
        }
    }
    rellenar(dc, r, FONDO);
}

#[derive(Clone, Copy)]
pub struct Estilo {
    escala: i32,
    pub normal: HFONT,
    pub fuerte: HFONT,
    pub titulo: HFONT,
    pub chica: HFONT,
}

impl Estilo {
    pub fn nuevo(escala: u32) -> Estilo {
        let escala = escala as i32;
        let letra = |alto: i32, peso: i32| unsafe {
            let alto = -alto * escala / 96;
            CreateFontW(alto, 0, 0, 0, peso, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"))
        };
        Estilo {
            escala,
            normal: letra(13, 400),
            fuerte: letra(13, 600),
            titulo: letra(21, 600),
            chica: letra(12, 400),
        }
    }

    pub fn soltar(&self) {
        for f in [self.normal, self.fuerte, self.titulo, self.chica] {
            unsafe {
                let _ = DeleteObject(f);
            }
        }
    }

    pub fn px(&self, v: i32) -> i32 {
        v * self.escala / 96
    }

    pub fn caja(&self, x: i32, y: i32, an: i32, al: i32) -> RECT {
        RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + an),
            bottom: self.px(y + al),
        }
    }
}

pub fn sin_parpadeo(destino: HDC, r: RECT, f: impl FnOnce(HDC)) {
    unsafe {
        let (an, al) = (r.right - r.left, r.bottom - r.top);
        let dc = CreateCompatibleDC(destino);
        let mapa = CreateCompatibleBitmap(destino, an, al);
        let viejo = SelectObject(dc, mapa);
        let _ = SetViewportOrgEx(dc, -r.left, -r.top, None);
        SetBkMode(dc, TRANSPARENT);
        f(dc);
        let _ = BitBlt(destino, r.left, r.top, an, al, dc, r.left, r.top, SRCCOPY);
        SelectObject(dc, viejo);
        let _ = DeleteObject(mapa);
        let _ = DeleteDC(dc);
    }
}

pub fn rellenar(dc: HDC, r: RECT, color: u32) {
    unsafe {
        let b = CreateSolidBrush(colorref(color));
        FillRect(dc, &r, b);
        let _ = DeleteObject(b);
    }
}

pub fn texto(dc: HDC, r: RECT, s: &str, letra: HFONT, color: u32, formato: DRAW_TEXT_FORMAT) {
    if s.is_empty() || r.right <= r.left || r.bottom <= r.top {
        return;
    }
    unsafe {
        let viejo = SelectObject(dc, letra);
        let mut u: Vec<u16> = s.encode_utf16().collect();
        if !u.is_empty() {
            let mut r = r;
            SetTextColor(dc, colorref(color));
            DrawTextW(dc, &mut u, &mut r, formato | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        }
        SelectObject(dc, viejo);
    }
}

pub struct Lienzo(*mut GpGraphics);

impl Lienzo {
    pub fn nuevo(dc: HDC) -> Lienzo {
        let mut g = null_mut();
        unsafe {
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        }
        Lienzo(g)
    }

    fn camino(r: RECT, radio: i32, borde: f32) -> *mut GpPath {
        let mut p = null_mut();
        let (x, y) = (r.left as f32 + borde, r.top as f32 + borde);
        let an = (r.right - r.left) as f32 - 2.0 * borde;
        let al = (r.bottom - r.top) as f32 - 2.0 * borde;
        let d = (2.0 * radio as f32).min(an).min(al).max(0.1);
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut p);
            GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p, x + an - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(p, x + an - d, y + al - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p, x, y + al - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p);
        }
        p
    }

    pub fn redondo(&self, r: RECT, radio: i32, color: u32) {
        self.redondo_alfa(r, radio, 0xFF00_0000 | color);
    }

    pub fn redondo_alfa(&self, r: RECT, radio: i32, argb: u32) {
        unsafe {
            let mut b = null_mut();
            GdipCreateSolidFill(argb, &mut b);
            if radio <= 0 {
                GdipFillRectangleI(
                    self.0,
                    b as *mut GpBrush,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                );
            } else {
                let p = Self::camino(r, radio, 0.0);
                GdipFillPath(self.0, b as *mut GpBrush, p);
                GdipDeletePath(p);
            }
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn degradado(&self, r: RECT, radio: i32, arriba_argb: u32, abajo_argb: u32) {
        if r.bottom <= r.top || r.right <= r.left {
            return;
        }
        unsafe {
            let p1 = Point { X: r.left, Y: r.top };
            let p2 = Point { X: r.left, Y: r.bottom };
            let mut b = null_mut();
            if GdipCreateLineBrushI(&p1, &p2, arriba_argb, abajo_argb, WrapModeTileFlipXY, &mut b) == Ok
                && !b.is_null()
            {
                let p = Self::camino(r, radio, 0.0);
                GdipFillPath(self.0, b as *mut GpBrush, p);
                GdipDeletePath(p);
                GdipDeleteBrush(b as *mut GpBrush);
            } else {
                self.redondo_alfa(r, radio, arriba_argb);
            }
        }
    }

    pub fn contorno(&self, r: RECT, radio: i32, color: u32, grosor: i32) {
        self.contorno_alfa(r, radio, 0xFF00_0000 | color, grosor as f32);
    }

    pub fn contorno_alfa(&self, r: RECT, radio: i32, argb: u32, grosor: f32) {
        unsafe {
            let mut l = null_mut();
            GdipCreatePen1(argb, grosor, UnitPixel, &mut l);
            let p = Self::camino(r, radio, grosor / 2.0);
            GdipDrawPath(self.0, l, p);
            GdipDeletePath(p);
            GdipDeletePen(l);
        }
    }

    /// Tarjeta principal translúcida limpia con borde sutil de 1 px.
    pub fn tarjeta(&self, r: RECT, radio: i32) {
        self.redondo_alfa(r, radio, VIDRIO_TARJETA);
        self.contorno_alfa(r, radio, BORDE_SUTIL, 1.0);
    }

    /// Contenedor interior hundido para grupos de opciones y franja de audio.
    pub fn cristal(&self, r: RECT, radio: i32) {
        self.redondo_alfa(r, radio, VIDRIO_PISTA);
        self.contorno_alfa(r, radio, BORDE_PISTA, 1.0);
    }

    /// Alias limpio para paneles destacados (vista previa de galería/editor).
    pub fn cristal_destacado(&self, r: RECT, radio: i32) {
        self.tarjeta(r, radio);
    }

    /// Emblema limpio del trébol de cinco hojas (Black Clover).
    pub fn trebol(&self, cx: f32, cy: f32, radio: f32, color: u32) {
        unsafe {
            let halo_r = (radio * 1.38) as i32;
            let mut b_halo = null_mut();
            GdipCreateSolidFill(0x2A00_0000 | color, &mut b_halo);
            GdipFillEllipseI(
                self.0,
                b_halo as *mut GpBrush,
                cx as i32 - halo_r,
                cy as i32 - halo_r,
                halo_r * 2,
                halo_r * 2,
            );
            GdipDeleteBrush(b_halo as *mut GpBrush);

            let mut p = null_mut();
            GdipCreatePath(FillModeWinding, &mut p);
            for k in 0..5 {
                let rot = -PI / 2.0 + (k as f32) * (TAU / 5.0);
                let mut hoja = Vec::with_capacity(23);
                hoja.push(PointF { X: cx, Y: cy });
                for paso in 0..=20 {
                    let t = -1.0 + 2.0 * (paso as f32 / 20.0);
                    let da = t * (PI / 5.0) * 0.88;
                    let perfil = (t * PI * 0.5).cos().max(0.0).powf(0.42);
                    let hendidura = 1.0 - 0.20 * (-(t * 4.2).powi(2)).exp();
                    let r = radio * (0.12 + 0.88 * perfil * hendidura);
                    let a = rot + da;
                    hoja.push(PointF { X: cx + a.cos() * r, Y: cy + a.sin() * r });
                }
                GdipAddPathPolygon(p, hoja.as_ptr(), hoja.len() as i32);
            }

            let mut b_hoja = null_mut();
            GdipCreateSolidFill(0xFF00_0000 | color, &mut b_hoja);
            GdipFillPath(self.0, b_hoja as *mut GpBrush, p);
            GdipDeleteBrush(b_hoja as *mut GpBrush);
            GdipDeletePath(p);

            let nucleo = (radio * 0.18).max(1.5) as i32;
            let mut b_centro = null_mut();
            GdipCreateSolidFill(0xFFF3F5F9, &mut b_centro);
            GdipFillEllipseI(
                self.0,
                b_centro as *mut GpBrush,
                cx as i32 - nucleo,
                cy as i32 - nucleo,
                nucleo * 2,
                nucleo * 2,
            );
            GdipDeleteBrush(b_centro as *mut GpBrush);
        }
    }
}

impl Drop for Lienzo {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteGraphics(self.0);
        }
    }
}

pub fn cobertura_trebol_icono(u: f32, v: f32) -> (bool, bool, bool) {
    let r = (u * u + v * v).sqrt();
    let en_medallon = r <= 0.95;
    let en_anillo = (0.81..=0.95).contains(&r);
    let mut en_hoja = false;
    if r >= 0.09 && r <= 0.75 {
        let a = v.atan2(u) + PI / 2.0;
        let paso = TAU / 5.0;
        let sector = (a.rem_euclid(TAU) / paso + 0.5).floor();
        let mut da = a.rem_euclid(TAU) - sector * paso;
        if da > PI {
            da -= TAU;
        }
        if da < -PI {
            da += TAU;
        }
        let max_a = (PI / 5.0) * 0.86;
        if da.abs() < max_a {
            let t = da / max_a;
            let perfil = (t * PI * 0.5).cos().max(0.0).powf(0.42);
            let hendidura = 1.0 - 0.20 * (-(t * 4.0).powi(2)).exp();
            let tope = 0.10 + 0.64 * perfil * hendidura;
            en_hoja = r <= tope;
        }
    }
    (en_medallon, en_anillo, en_hoja)
}

pub enum Control {
    Opcion { en_tarjeta: bool },
    Interruptor { en_tarjeta: bool },
    Boton { en_tarjeta: bool },
    Principal(Option<String>, bool),
}

pub fn pintar_control(n: &NMCUSTOMDRAW, e: &Estilo, tipo: Control) {
    let h = n.hdr.hwndFrom;
    let r = n.rc;
    let encima = n.uItemState.0 & CDIS_HOT.0 != 0;
    let abajo = n.uItemState.0 & CDIS_SELECTED.0 != 0;
    let (nombre, activa, foco) = unsafe {
        let mut t = [0u16; 128];
        let k = GetWindowTextW(h, &mut t) as usize;
        let activa = SendMessageW(h, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1;
        let ui = SendMessageW(h, WM_QUERYUISTATE, WPARAM(0), LPARAM(0)).0 as u32;
        let foco = GetFocus() == h && ui & UISF_HIDEFOCUS == 0;
        (String::from_utf16_lossy(&t[..k]), activa, foco)
    };
    let (acento, g_arr, g_aba, _, borde_hover) = paleta_tema();
    let en_tarjeta = match &tipo {
        Control::Opcion { en_tarjeta }
        | Control::Interruptor { en_tarjeta }
        | Control::Boton { en_tarjeta }
        | Control::Principal(_, en_tarjeta) => *en_tarjeta,
    };

    sin_parpadeo(n.hdc, r, |dc| {
        pintar_fondo_control(dc, h, r);

        if matches!(tipo, Control::Opcion { .. }) {
            {
                let l = Lienzo::nuevo(dc);
                if en_tarjeta {
                    l.redondo_alfa(r, 0, VIDRIO_TARJETA);
                }
                l.redondo_alfa(r, 0, VIDRIO_PISTA);
                if activa {
                    l.degradado(r, e.px(6), g_arr, g_aba);
                    l.contorno_alfa(r, e.px(6), 0x38FFFFFF, 1.0);
                } else if encima || abajo {
                    l.redondo_alfa(r, e.px(6), 0x1EFFFFFF);
                }
                if foco {
                    l.contorno_alfa(r, e.px(6), 0x99FFFFFF, e.px(2) as f32);
                }
            }
            let (letra, color) = if activa {
                (e.fuerte, 0xFFFFFF)
            } else if encima {
                (e.normal, TEXTO)
            } else {
                (e.normal, SUAVE)
            };
            texto(dc, r, &nombre, letra, color, DT_CENTER);
        } else if matches!(tipo, Control::Interruptor { .. }) {
            let (an, al) = (e.px(32), e.px(18));
            let y = r.top + (r.bottom - r.top - al) / 2;
            let x = r.left + e.px(1);
            {
                let l = Lienzo::nuevo(dc);
                if en_tarjeta {
                    l.redondo_alfa(r, 0, VIDRIO_TARJETA);
                }
                let base = RECT { left: x, top: y, right: x + an, bottom: y + al };
                if activa {
                    l.degradado(base, al / 2, g_arr, g_aba);
                } else {
                    let fondo_sw = if encima { VIDRIO_ENCIMA } else { VIDRIO_PISTA };
                    l.redondo_alfa(base, al / 2, fondo_sw);
                    l.contorno_alfa(base, al / 2, 0x30FFFFFF, 1.0);
                }
                let m = e.px(3).max(2);
                let bola = al - 2 * m;
                let bx = if activa { x + an - m - bola } else { x + m };
                let punto = RECT { left: bx, top: y + m, right: bx + bola, bottom: y + m + bola };
                l.redondo(punto, bola / 2, if activa { 0xFFFFFF } else { SUAVE });
                if foco {
                    l.contorno_alfa(r, e.px(6), 0x80FFFFFF, 1.5);
                }
            }
            let t = RECT { left: x + an + e.px(9), ..r };
            texto(dc, t, &nombre, e.normal, if activa { TEXTO } else { SUAVE }, DT_LEFT | DT_END_ELLIPSIS);
        } else {
            let principal = matches!(tipo, Control::Principal(..));
            let tecla = if let Control::Principal(t, _) = &tipo { t.as_deref() } else { None };
            let an_tecla = e.px(tecla.map_or(0, |t| 24 + 8 * t.chars().count() as i32));
            let tapa = RECT {
                left: r.right - e.px(10) - an_tecla,
                right: r.right - e.px(10),
                top: r.top + e.px(9),
                bottom: r.bottom - e.px(9),
            };
            {
                let l = Lienzo::nuevo(dc);
                if en_tarjeta {
                    l.redondo_alfa(r, 0, VIDRIO_TARJETA);
                }
                if principal {
                    let (c1, c2) = match (abajo, encima) {
                        (true, _) => (g_aba, 0xFF1A0D20),
                        (_, true) => (0xFF00_0000 | acento, g_arr),
                        _ => (g_arr, g_aba),
                    };
                    l.degradado(r, e.px(8), c1, c2);
                    l.contorno_alfa(r, e.px(8), 0x3AFFFFFF, 1.0);
                } else {
                    let fondo_btn = if encima || abajo { VIDRIO_ENCIMA } else { VIDRIO_BOTON };
                    let borde_btn = if encima || abajo { borde_hover } else { BORDE_SUTIL };
                    l.redondo_alfa(r, e.px(8), fondo_btn);
                    l.contorno_alfa(r, e.px(8), borde_btn, 1.0);
                }
                if tecla.is_some() {
                    l.redondo_alfa(tapa, e.px(5), 0x5A000000);
                    l.contorno_alfa(tapa, e.px(5), 0x45FFFFFF, 1.0);
                }
                if foco {
                    l.contorno_alfa(r, e.px(8), 0x99FFFFFF, e.px(2) as f32);
                }
            }
            if let Some(tecla) = tecla {
                let t = RECT { left: r.left + e.px(14), ..r };
                texto(dc, t, &nombre, e.fuerte, 0xFFFFFF, DT_LEFT);
                texto(dc, tapa, tecla, e.fuerte, 0xFFFFFF, DT_CENTER);
            } else if principal {
                texto(dc, r, &nombre, e.fuerte, 0xFFFFFF, DT_CENTER);
            } else {
                let col = if encima { 0xFFFFFF } else { TEXTO };
                texto(dc, r, &nombre, e.normal, col, DT_CENTER);
            }
        }
    });
}

pub fn mascara_de_texto(s: &str) -> (usize, usize, Vec<u8>) {
    let e = Estilo::nuevo(144);
    let (an, al) = (20 + s.chars().count() as i32 * 16, 34);
    let mut r = vec![];
    unsafe {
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
        let dc = CreateCompatibleDC(None);
        let mut p = null_mut();
        let caja = RECT { left: 0, top: 0, right: an, bottom: al };
        if let Result::Ok(mapa) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut p, None, 0) {
            let viejo = SelectObject(dc, mapa);
            SetBkMode(dc, TRANSPARENT);
            rellenar(dc, caja, 0);
            texto(dc, caja, s, e.fuerte, 0xFFFFFF, DT_CENTER);
            let _ = GdiFlush();
            let datos = std::slice::from_raw_parts(p as *const u8, (an * al * 4) as usize);
            r = datos.chunks_exact(4).map(|c| c[1]).collect();
            SelectObject(dc, viejo);
            let _ = DeleteObject(mapa);
        }
        let _ = DeleteDC(dc);
    }
    e.soltar();
    let ancho = medida_util(&r, an as usize).min(an as usize);
    recortar_mascara(r, an as usize, ancho, al as usize)
}

fn medida_util(m: &[u8], an: usize) -> usize {
    let usada = |x: usize| m.iter().skip(x).step_by(an).any(|&v| v > 0);
    let (a, b) = ((0..an).find(|&x| usada(x)), (0..an).rfind(|&x| usada(x)));
    b.unwrap_or(0) - a.unwrap_or(0) + 17
}

fn recortar_mascara(m: Vec<u8>, an: usize, nuevo: usize, al: usize) -> (usize, usize, Vec<u8>) {
    let x = (an - nuevo) / 2;
    let r = m.chunks_exact(an).flat_map(|f| f[x..x + nuevo].to_vec()).collect();
    (nuevo, al, r)
}
