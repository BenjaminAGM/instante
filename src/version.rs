//! Pregunta a GitHub, una vez al abrir, si hay una versión más nueva. No descarga ni instala nada.

use crate::escuadra::codigo_http;
use crate::jugadas::json_cadena;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

/// Siempre esta página: nunca se abre una dirección que venga en la respuesta.
pub const PAGINA: PCWSTR = w!("https://github.com/BenjaminAGM/instante/releases/latest");

fn numeros(v: &str) -> Option<[u32; 3]> {
    let mut n = v.trim_start_matches('v').split('.').map(|x| x.parse::<u32>().ok());
    let r = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(r)
}

fn mas_nueva(etiqueta: &str, actual: &str) -> Option<String> {
    let n = numeros(etiqueta)?;
    (n > numeros(actual)?).then(|| format!("{}.{}.{}", n[0], n[1], n[2]))
}

/// Número de la última versión publicada, si es posterior a esta.
pub fn buscar() -> Option<String> {
    let texto = pedir()?;
    mas_nueva(json_cadena(&texto, &["tag_name"])?, env!("CARGO_PKG_VERSION"))
}

fn pedir() -> Option<String> {
    unsafe {
        let nada = PCWSTR::null();
        let sesion = WinHttpOpen(w!("Instante"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, nada, nada, 0);
        if sesion.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(sesion, 5000, 5000, 5000, 8000);
        let conn = WinHttpConnect(sesion, w!("api.github.com"), 443, 0);
        let mut r = None;
        if !conn.is_null() {
            let req = WinHttpOpenRequest(
                conn,
                w!("GET"),
                w!("/repos/BenjaminAGM/instante/releases/latest"),
                nada,
                nada,
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if !req.is_null() {
                if WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
                    && WinHttpReceiveResponse(req, null_mut()).is_ok()
                    && codigo_http(req) == 200
                {
                    r = leer(req);
                }
                let _ = WinHttpCloseHandle(req);
            }
            let _ = WinHttpCloseHandle(conn);
        }
        let _ = WinHttpCloseHandle(sesion);
        r
    }
}

unsafe fn leer(req: *mut c_void) -> Option<String> {
    let mut datos = vec![];
    let mut trozo = [0u8; 4096];
    loop {
        let mut n = 0;
        WinHttpReadData(req, trozo.as_mut_ptr() as *mut c_void, trozo.len() as u32, &mut n).ok()?;
        if n == 0 {
            return String::from_utf8(datos).ok();
        }
        datos.extend_from_slice(&trozo[..n as usize]);
        if datos.len() > 1 << 20 {
            return None;
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn compara_versiones() {
        assert_eq!(mas_nueva("v0.4.1", "0.4.0"), Some("0.4.1".into()));
        assert_eq!(mas_nueva("0.10.0", "0.9.9"), Some("0.10.0".into()));
        for vieja in ["v0.4.0", "v0.3.9", "v0.4", "v0.4.1.2", "v1.0.0-beta", "", "hola"] {
            assert_eq!(mas_nueva(vieja, "0.4.0"), None, "{vieja}");
        }
    }

    /// `cargo test -- --ignored github_en_vivo`
    #[test]
    #[ignore]
    fn github_en_vivo() {
        let t = pedir().unwrap();
        assert!(numeros(json_cadena(&t, &["tag_name"]).unwrap()).is_some());
    }
}
