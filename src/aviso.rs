//! Mensaje pequeño sobre el juego al guardar. No roba el foco, deja pasar los clics y no
//! aparece en los clips.

use crate::dibujo::*;
use std::cell::RefCell;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASE: PCWSTR = w!("InstanteAviso");
const ANCHO: i32 = 320;
const ALTO: i32 = 48;

struct Mensaje {
    hwnd: HWND,
    estilo: Estilo,
    texto: String,
    error: bool,
}

thread_local!(static MENSAJE: RefCell<Option<Mensaje>> = const { RefCell::new(None) });

unsafe extern "system" fn proceso(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            MENSAJE.with(|m| {
                let Some(m) = &*m.borrow() else { return };
                let e = &m.estilo;
                sin_parpadeo(dc, e.caja(0, 0, ANCHO, ALTO), |dc| {
                    let todo = e.caja(0, 0, ANCHO, ALTO);
                    rellenar(dc, todo, FONDO);
                    let punto = if m.error { AMBAR } else { color_acento() };
                    {
                        let l = Lienzo::nuevo(dc);
                        l.redondo_alfa(todo, e.px(10), 0xF011131B);
                        l.contorno_alfa(todo, e.px(10), BORDE_SUTIL, 1.0);
                        l.trebol(e.px(22) as f32, e.px(24) as f32, e.px(9) as f32, punto);
                    }
                    let caja = e.caja(42, 0, ANCHO - 54, ALTO);
                    texto(dc, caja, &m.texto, e.fuerte, TEXTO, DT_LEFT | DT_END_ELLIPSIS);
                });
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_TIMER => {
            let _ = KillTimer(hwnd, 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub fn crear() -> Result<()> {
    unsafe {
        let modulo: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proceso),
            hInstance: modulo,
            lpszClassName: CLASE,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            CLASE,
            w!("Aviso de Instante"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            modulo,
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 240, LWA_ALPHA)?;
        // En Windows anteriores a 10 2004 no existe: el aviso saldría en el clip siguiente.
        if std::env::var_os("INSTANTE_PRUEBA").is_none() {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        let estilo = Estilo::nuevo(GetDpiForSystem());
        MENSAJE.with(|m| {
            *m.borrow_mut() = Some(Mensaje { hwnd, estilo, texto: String::new(), error: false })
        });
        Ok(())
    }
}

/// `pantalla` es la zona que se está grabando: izquierda, arriba, derecha y abajo.
pub fn mostrar(texto: String, error: bool, pantalla: [i32; 4]) {
    let datos = MENSAJE.with(|m| {
        m.borrow_mut().as_mut().map(|m| {
            m.texto = texto;
            m.error = error;
            (m.hwnd, m.estilo)
        })
    });
    let Some((hwnd, e)) = datos else { return };
    unsafe {
        let (an, al, margen) = (e.px(ANCHO), e.px(ALTO), e.px(24));
        let (x, y) = (pantalla[2] - an - margen, pantalla[1] + margen);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, an, al, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(hwnd, None, false);
        SetTimer(hwnd, 1, if error { 5000 } else { 2500 }, None);
    }
}
