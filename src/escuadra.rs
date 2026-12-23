//! Escuadra en red local (UDP) y por Internet (relé HTTPS saliente por puerto 443).
//!
//! Solo viajan avisos diminutos firmados con HMAC-SHA256, nunca video.
//! El código de la escuadra no se envía: de él sale una clave (PBKDF2 200.000 vueltas) que firma
//! cada mensaje y deriva el identificador secreto del canal de Internet, de modo que funciona
//! automáticamente incluso detrás de CGNAT, NAT simétrico y firewalls sin abrir puertos ni usar VPN.

use crate::buffer::SEGUNDO;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

const PUERTOS: std::ops::Range<u16> = 47801..47805;
const LETRAS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const MAXIMO: usize = 16;
const FIRMA: usize = 16;
const CABECERA: &[u8] = b"INST\x01";
const STUN_COOKIE: u32 = 0x2112_A442;

const HOLA: u8 = 1;
const PING: u8 = 2;
const PONG: u8 = 3;
const GUARDAR: u8 = 4;
const ADIOS: u8 = 5;

#[derive(Clone, Debug)]
pub struct Evento {
    pub id: u64,
    pub fin: i64,
    pub duracion: i64,
    pub quien: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    Udp(SocketAddr),
    Internet,
}

struct Miembro {
    id: u64,
    nombre: String,
    via: Via,
    visto: Instant,
    ping: i64,
    ultimo_ping: Instant,
    medidas: VecDeque<(i64, i64)>,
}

impl Miembro {
    fn mejor(&self) -> Option<(i64, i64)> {
        self.medidas.iter().min_by_key(|m| m.0).copied()
    }
}

pub struct Escuadra {
    pub codigo: String,
    nombre: String,
    id: u64,
    clave: [u8; 32],
    canal_internet: String,
    solo_local: bool,
    socket: UdpSocket,
    destinos: Mutex<Vec<SocketAddr>>,
    miembros: Mutex<Vec<Miembro>>,
    repetir: Mutex<Vec<(Instant, u8, Vec<u8>)>>,
    pub endpoint_publico: Mutex<Option<SocketAddr>>,
    pub internet_conectado: AtomicBool,
    req_internet: AtomicIsize,
    vistos: Mutex<VecDeque<u64>>,
    ultimo_guardar: Mutex<Option<Instant>>,
    activa: AtomicBool,
    reloj: Box<dyn Fn() -> i64 + Send + Sync>,
}

fn aleatorio(b: &mut [u8]) -> bool {
    unsafe { BCryptGenRandom(None, b, BCRYPT_USE_SYSTEM_PREFERRED_RNG).is_ok() }
}

fn numero_aleatorio() -> u64 {
    let mut b = [0; 8];
    aleatorio(&mut b);
    u64::from_le_bytes(b)
}

pub fn codigo_nuevo() -> Option<String> {
    let mut letras = String::new();
    while letras.len() < 8 {
        let mut b = [0u8; 1];
        if !aleatorio(&mut b) {
            return None;
        }
        let limite = 256 / LETRAS.len() * LETRAS.len();
        if (b[0] as usize) < limite {
            letras.push(LETRAS[b[0] as usize % LETRAS.len()] as char);
        }
    }
    Some(format!("{}-{}", &letras[..4], &letras[4..]))
}

pub fn leer_codigo(s: &str) -> Option<String> {
    let c: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let bien = c.len() == 8 && c.bytes().all(|b| LETRAS.contains(&b));
    bien.then(|| format!("{}-{}", &c[..4], &c[4..]))
}

pub fn limpiar_nombre(s: &str) -> String {
    let n: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_'))
        .take(16)
        .collect();
    let n = n.trim();
    if n.is_empty() { "Jugador".into() } else { n.into() }
}

fn hmac() -> BCRYPT_ALG_HANDLE {
    BCRYPT_ALG_HANDLE(0xB1 as *mut _)
}

fn clave_de(codigo: &str) -> Option<[u8; 32]> {
    let mut k = [0u8; 32];
    let sal = b"instante-escuadra-1";
    let r = unsafe {
        BCryptDeriveKeyPBKDF2(hmac(), Some(codigo.as_bytes()), Some(sal), 200_000, &mut k, 0)
    };
    r.is_ok().then_some(k)
}

fn firmar(clave: &[u8; 32], datos: &[u8]) -> Option<[u8; FIRMA]> {
    let mut h = [0u8; 32];
    let r = unsafe { BCryptHash(hmac(), Some(clave), datos, &mut h) };
    r.is_ok().then(|| h[..FIRMA].try_into().unwrap())
}

fn a_hex(datos: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(datos.len() * 2);
    for &b in datos {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

fn de_hex(s: &str) -> Option<Vec<u8>> {
    let t = s.trim();
    if t.len() < 10 || t.len() % 2 != 0 {
        return None;
    }
    let b = t.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    for par in b.chunks_exact(2) {
        let hi = (par[0] as char).to_digit(16)?;
        let lo = (par[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn cerrar_mensaje(clave: &[u8; 32], tipo: u8, id: u64, cuerpo: &[u8]) -> Vec<u8> {
    let mut m = CABECERA.to_vec();
    m.push(tipo);
    m.extend_from_slice(&id.to_le_bytes());
    m.extend_from_slice(cuerpo);
    let f = firmar(clave, &m).unwrap_or_default();
    m.extend_from_slice(&f);
    m
}

fn abrir_mensaje<'a>(clave: &[u8; 32], m: &'a [u8]) -> Option<(u8, u64, &'a [u8])> {
    let inicio = CABECERA.len() + 9;
    if m.len() < inicio + FIRMA || !m.starts_with(CABECERA) {
        return None;
    }
    let (datos, firma) = m.split_at(m.len() - FIRMA);
    let buena = firmar(clave, datos)?;
    if buena.iter().zip(firma).fold(0, |a, (x, y)| a | (x ^ y)) != 0 {
        return None;
    }
    let id = u64::from_le_bytes(datos[CABECERA.len() + 1..inicio].try_into().ok()?);
    Some((datos[CABECERA.len()], id, &datos[inicio..]))
}

fn entero(d: &[u8], n: usize) -> Option<i64> {
    Some(i64::from_le_bytes(d.get(n * 8..n * 8 + 8)?.try_into().ok()?))
}

fn enteros(v: &[i64]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn parsear_destinos_remotos(texto: &str) -> Vec<SocketAddr> {
    let mut res = Vec::new();
    for parte in texto.split([',', ';', ' ']) {
        let p = parte.trim();
        if p.is_empty() {
            continue;
        }
        if p.contains(':') {
            if let Ok(iter) = p.to_socket_addrs() {
                for a in iter.filter(|a| a.is_ipv4()) {
                    if !res.contains(&a) {
                        res.push(a);
                    }
                }
            }
        } else {
            for puerto in PUERTOS {
                if let Ok(iter) = (p, puerto).to_socket_addrs() {
                    for a in iter.filter(|a| a.is_ipv4()) {
                        if !res.contains(&a) {
                            res.push(a);
                        }
                    }
                }
            }
        }
    }
    res
}

fn paquete_stun() -> [u8; 20] {
    let mut p = [0u8; 20];
    p[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    p[2..4].copy_from_slice(&0x0000u16.to_be_bytes());
    p[4..8].copy_from_slice(&STUN_COOKIE.to_be_bytes());
    let mut tx = [0u8; 12];
    aleatorio(&mut tx);
    p[8..20].copy_from_slice(&tx);
    p
}

fn leer_respuesta_stun(b: &[u8]) -> Option<SocketAddr> {
    if b.len() < 20 || u16::from_be_bytes([b[0], b[1]]) != 0x0101 {
        return None;
    }
    if u32::from_be_bytes([b[4], b[5], b[6], b[7]]) != STUN_COOKIE {
        return None;
    }
    let largo = u16::from_be_bytes([b[2], b[3]]) as usize;
    let fin = (20 + largo).min(b.len());
    let mut i = 20;
    while i + 4 <= fin {
        let tipo = u16::from_be_bytes([b[i], b[i + 1]]);
        let tam = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        i += 4;
        if i + tam > fin {
            break;
        }
        if tipo == 0x0020 && tam >= 8 && b[i + 1] == 0x01 {
            let puerto = u16::from_be_bytes([b[i + 2], b[i + 3]]) ^ ((STUN_COOKIE >> 16) as u16);
            let ip_raw = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) ^ STUN_COOKIE;
            return Some(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip_raw), puerto)));
        } else if tipo == 0x0001 && tam >= 8 && b[i + 1] == 0x01 {
            let puerto = u16::from_be_bytes([b[i + 2], b[i + 3]]);
            let ip = Ipv4Addr::new(b[i + 4], b[i + 5], b[i + 6], b[i + 7]);
            return Some(SocketAddr::V4(SocketAddrV4::new(ip, puerto)));
        }
        i += (tam + 3) & !3;
    }
    None
}

pub fn descubrir_ip_publica_rapida() -> Option<String> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(900)));
    let req = paquete_stun();
    for srv in ["stun.cloudflare.com:3478", "stun.l.google.com:19302"] {
        if let Ok(mut dirs) = srv.to_socket_addrs() {
            if let Some(d) = dirs.find(|a| a.is_ipv4()) {
                let _ = s.send_to(&req, d);
                let mut buf = [0u8; 256];
                if let Ok((n, _)) = s.recv_from(&mut buf) {
                    if let Some(pub_addr) = leer_respuesta_stun(&buf[..n]) {
                        return Some(pub_addr.ip().to_string());
                    }
                }
            }
        }
    }
    None
}

/// Extrae el campo `"message":"<hex>"` de una línea NDJSON de ntfy.sh cuando `"event":"message"`.
fn extraer_paquete_ntfy(linea: &str) -> Option<Vec<u8>> {
    if !linea.contains("\"event\":\"message\"") {
        return None;
    }
    let pos = linea.find("\"message\":\"")?;
    let resto = &linea[pos + 11..];
    let fin = resto.find('"')?;
    de_hex(&resto[..fin])
}

fn escuchar_internet_ruta(canal: &str) -> HSTRING {
    HSTRING::from(format!("/{canal}/json"))
}

/// Publica un paquete firmado (en hex) al canal HTTPS secreto de la escuadra en ntfy.sh.
fn publicar_https(canal: &str, datos: &[u8]) -> bool {
    let cuerpo = a_hex(datos);
    let ruta = HSTRING::from(format!("/{canal}"));
    unsafe {
        let sesion = WinHttpOpen(
            w!("Instante/0.3"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if sesion.is_null() {
            return false;
        }
        let _ = WinHttpSetTimeouts(sesion, 4000, 4000, 5000, 5000);
        let conn = WinHttpConnect(sesion, w!("ntfy.sh"), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(sesion);
            return false;
        }
        let req = WinHttpOpenRequest(
            conn,
            w!("POST"),
            &ruta,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        let mut ok = false;
        if !req.is_null() {
            let b = cuerpo.as_bytes();
            let hdrs: Vec<u16> = "Content-Type: text/plain\r\nCache: no\r\n"
                .encode_utf16()
                .collect();
            if WinHttpSendRequest(
                req,
                Some(&hdrs),
                Some(b.as_ptr() as *const c_void),
                b.len() as u32,
                b.len() as u32,
                0,
            )
            .is_ok()
                && WinHttpReceiveResponse(req, null_mut()).is_ok()
            {
                let mut status = 0u32;
                let mut sz = size_of::<u32>() as u32;
                let _ = WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut c_void),
                    &mut sz,
                    null_mut(),
                );
                ok = (200..300).contains(&status);
            }
            let _ = WinHttpCloseHandle(req);
        }
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(sesion);
        ok
    }
}

impl Escuadra {
    #[allow(dead_code)]
    pub fn entrar(
        codigo: &str,
        nombre: &str,
        solo_local: bool,
        reloj: Box<dyn Fn() -> i64 + Send + Sync>,
        al_guardar: Box<dyn Fn(Evento) + Send>,
    ) -> Result<Arc<Escuadra>, String> {
        Self::entrar_con_remoto(codigo, nombre, "", solo_local, reloj, al_guardar)
    }

    pub fn entrar_con_remoto(
        codigo: &str,
        nombre: &str,
        amigo_ip: &str,
        solo_local: bool,
        reloj: Box<dyn Fn() -> i64 + Send + Sync>,
        al_guardar: Box<dyn Fn(Evento) + Send>,
    ) -> Result<Arc<Escuadra>, String> {
        let codigo = leer_codigo(codigo).ok_or("Ese código no es válido")?;
        let clave = clave_de(&codigo).ok_or("Windows no pudo preparar la clave")?;
        let canal_hash = firmar(&clave, b"instante-rele-internet-v1").unwrap_or_default();
        let canal_internet = format!("instante-{}", a_hex(&canal_hash));

        let yo = if solo_local { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let socket = PUERTOS
            .filter_map(|p| UdpSocket::bind((yo, p)).ok())
            .next()
            .or_else(|| UdpSocket::bind((yo, 0)).ok())
            .ok_or("No se pudo abrir la red")?;
        let preparar = || -> std::io::Result<()> {
            socket.set_broadcast(true)?;
            socket.set_read_timeout(Some(Duration::from_millis(50)))
        };
        preparar().map_err(|e| format!("Fallo de red: {e}"))?;

        let mut ips = vec![];
        if solo_local {
            ips.push(Ipv4Addr::LOCALHOST);
        } else {
            ips.push(Ipv4Addr::BROADCAST);
            let salida = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
                .and_then(|s| s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).and(s.local_addr()));
            if let Ok(SocketAddr::V4(a)) = salida {
                let [a, b, c, _] = a.ip().octets();
                ips.push(Ipv4Addr::new(a, b, c, 255));
            }
        }
        let mut destinos: Vec<SocketAddr> = ips
            .into_iter()
            .flat_map(|ip| PUERTOS.map(move |p| SocketAddr::from((ip, p))))
            .collect();

        if !solo_local && !amigo_ip.trim().is_empty() {
            for rem in parsear_destinos_remotos(amigo_ip) {
                if !destinos.contains(&rem) {
                    destinos.push(rem);
                }
            }
        }

        let e = Arc::new(Escuadra {
            codigo,
            nombre: limpiar_nombre(nombre),
            id: numero_aleatorio(),
            clave,
            canal_internet,
            solo_local,
            socket,
            destinos: Mutex::new(destinos),
            miembros: Mutex::default(),
            repetir: Mutex::default(),
            endpoint_publico: Mutex::default(),
            internet_conectado: AtomicBool::new(false),
            req_internet: AtomicIsize::new(0),
            vistos: Mutex::default(),
            ultimo_guardar: Mutex::default(),
            activa: AtomicBool::new(true),
            reloj,
        });

        let al_guardar_arc: Arc<Mutex<Box<dyn Fn(Evento) + Send>>> =
            Arc::new(Mutex::new(al_guardar));

        // Hilo 1: LAN UDP + IP directa
        let hilo_udp = e.clone();
        let cb_udp = al_guardar_arc.clone();
        std::thread::spawn(move || hilo_udp.escuchar_udp(cb_udp));

        // Hilo 2: Relé HTTPS automático por Internet (funciona con CGNAT / NAT simétrico solo con el código)
        if !solo_local {
            let stun_clon = e.clone();
            std::thread::spawn(move || stun_clon.pedir_stun());

            let hilo_net = e.clone();
            let cb_net = al_guardar_arc;
            std::thread::spawn(move || hilo_net.escuchar_internet(cb_net));
        }

        Ok(e)
    }

    pub fn agregar_amigo(&self, amigo_ip: &str) -> usize {
        let nuevos = parsear_destinos_remotos(amigo_ip);
        let mut d = self.destinos.lock().unwrap();
        let mut agregados = 0;
        for n in nuevos {
            if !d.contains(&n) {
                d.push(n);
                agregados += 1;
            }
        }
        agregados
    }

    fn pedir_stun(&self) {
        let req = paquete_stun();
        for srv in ["stun.cloudflare.com:3478", "stun.l.google.com:19302"] {
            if let Ok(mut dirs) = srv.to_socket_addrs() {
                if let Some(d) = dirs.find(|a| a.is_ipv4()) {
                    let _ = self.socket.send_to(&req, d);
                }
            }
        }
    }

    pub fn texto_endpoint(&self) -> Option<String> {
        if let Some(ep) = *self.endpoint_publico.lock().unwrap() {
            return Some(ep.to_string());
        }
        self.pedir_stun();
        std::thread::sleep(Duration::from_millis(350));
        self.endpoint_publico.lock().unwrap().map(|e| e.to_string())
    }

    pub fn salir(&self) {
        self.activa.store(false, Ordering::Relaxed);
        let m = self.mensaje(ADIOS, &[]);
        for d in self.direcciones_udp() {
            let _ = self.socket.send_to(&m, d);
        }
        if !self.solo_local {
            let canal = self.canal_internet.clone();
            std::thread::spawn(move || {
                let _ = publicar_https(&canal, &m);
            });
        }
        let h = self.req_internet.swap(0, Ordering::SeqCst);
        if h != 0 {
            unsafe {
                let _ = WinHttpCloseHandle(h as *mut c_void);
            }
        }
    }

    pub fn companeros(&self) -> Vec<(String, f64)> {
        let m = self.miembros.lock().unwrap();
        m.iter()
            .filter_map(|m| Some((m.nombre.clone(), m.mejor()?.0 as f64 / 2.0 / 10_000.0)))
            .collect()
    }

    pub fn avisar(&self, fin: i64, duracion: i64) -> Evento {
        let id = numero_aleatorio();
        let m = self.mensaje(GUARDAR, &enteros(&[id as i64, fin, duracion]));
        for d in self.direcciones_udp() {
            let _ = self.socket.send_to(&m, d);
        }
        let pronto = Instant::now() + Duration::from_millis(100);
        self.repetir.lock().unwrap().push((pronto, 4, m.clone()));
        if !self.solo_local && self.tiene_miembros_internet() {
            let canal = self.canal_internet.clone();
            std::thread::spawn(move || {
                let _ = publicar_https(&canal, &m);
            });
        }
        Evento { id, fin, duracion, quien: self.nombre.clone() }
    }

    pub fn nombre_archivo(&self) -> String {
        format!("{}-{:04X}", self.nombre, self.id as u16)
    }

    fn mensaje(&self, tipo: u8, cuerpo: &[u8]) -> Vec<u8> {
        cerrar_mensaje(&self.clave, tipo, self.id, cuerpo)
    }

    fn direcciones_udp(&self) -> Vec<SocketAddr> {
        let m = self.miembros.lock().unwrap();
        m.iter()
            .filter(|m| !m.medidas.is_empty())
            .filter_map(|m| match m.via {
                Via::Udp(d) => Some(d),
                Via::Internet => None,
            })
            .collect()
    }

    fn tiene_miembros_internet(&self) -> bool {
        let m = self.miembros.lock().unwrap();
        m.iter().any(|x| x.via == Via::Internet)
    }

    fn enviar_internet_async(&self, m: Vec<u8>) {
        if self.solo_local || !self.activa.load(Ordering::Relaxed) {
            return;
        }
        let canal = self.canal_internet.clone();
        std::thread::spawn(move || {
            let _ = publicar_https(&canal, &m);
        });
    }

    fn escuchar_internet(&self, al_guardar: Arc<Mutex<Box<dyn Fn(Evento) + Send>>>) {
        let ruta = escuchar_internet_ruta(&self.canal_internet);
        while self.activa.load(Ordering::Relaxed) {
            unsafe {
                let sesion = WinHttpOpen(
                    w!("Instante/0.3"),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                );
                if sesion.is_null() {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                let _ = WinHttpSetTimeouts(sesion, 5000, 5000, 10000, 0);
                let conn = WinHttpConnect(sesion, w!("ntfy.sh"), 443, 0);
                if conn.is_null() {
                    let _ = WinHttpCloseHandle(sesion);
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                let req = WinHttpOpenRequest(
                    conn,
                    w!("GET"),
                    &ruta,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_SECURE,
                );
                if req.is_null() {
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(sesion);
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                self.req_internet.store(req as isize, Ordering::SeqCst);

                let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
                    && WinHttpReceiveResponse(req, null_mut()).is_ok();
                if ok {
                    self.internet_conectado.store(true, Ordering::Relaxed);
                    self.enviar_internet_async(self.mensaje(HOLA, self.nombre.as_bytes()));

                    let mut linea = Vec::with_capacity(512);
                    let mut chunk = [0u8; 512];
                    while self.activa.load(Ordering::Relaxed) {
                        let mut disp = 0u32;
                        if WinHttpQueryDataAvailable(req, &mut disp).is_err() || disp == 0 {
                            break;
                        }
                        let mut leidos = 0u32;
                        let pedir = disp.min(chunk.len() as u32);
                        if WinHttpReadData(
                            req,
                            chunk.as_mut_ptr() as *mut c_void,
                            pedir,
                            &mut leidos,
                        )
                        .is_err()
                            || leidos == 0
                        {
                            break;
                        }
                        for &b in &chunk[..leidos as usize] {
                            if b == b'\n' {
                                if let Ok(txt) = std::str::from_utf8(&linea) {
                                    if let Some(paq) = extraer_paquete_ntfy(txt) {
                                        let llegada = (self.reloj)();
                                        self.procesar_paquete(Via::Internet, &paq, llegada, &al_guardar);
                                    }
                                }
                                linea.clear();
                            } else if b != b'\r' && linea.len() < 4096 {
                                linea.push(b);
                            }
                        }
                    }
                }
                self.internet_conectado.store(false, Ordering::Relaxed);
                let prev = self.req_internet.swap(0, Ordering::SeqCst);
                if prev != 0 {
                    let _ = WinHttpCloseHandle(prev as *mut c_void);
                }
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(sesion);
            }
            if self.activa.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }

    fn escuchar_udp(&self, al_guardar: Arc<Mutex<Box<dyn Fn(Evento) + Send>>>) {
        let mut buf = [0u8; 512];
        let mut hola_udp = Instant::now();
        let mut hola_net = Instant::now() + Duration::from_secs(7);
        let mut stun_refresco = Instant::now() + Duration::from_secs(25);
        while self.activa.load(Ordering::Relaxed) {
            if Instant::now() >= hola_udp {
                hola_udp = Instant::now() + Duration::from_secs(1);
                self.saludar_udp();
            }
            if !self.solo_local && Instant::now() >= hola_net {
                hola_net = Instant::now() + Duration::from_secs(9);
                self.saludar_internet();
            }
            if !self.solo_local && Instant::now() >= stun_refresco {
                stun_refresco = Instant::now() + Duration::from_secs(30);
                self.pedir_stun();
            }
            self.repetir_avisos();

            let (n, de) = match self.socket.recv_from(&mut buf) {
                Ok(x) => x,
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::TimedOut {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    continue;
                }
            };
            if let Some(pub_ep) = leer_respuesta_stun(&buf[..n]) {
                *self.endpoint_publico.lock().unwrap() = Some(pub_ep);
                continue;
            }
            let llegada = (self.reloj)();
            self.procesar_paquete(Via::Udp(de), &buf[..n], llegada, &al_guardar);
        }
    }

    fn procesar_paquete(
        &self,
        via: Via,
        buf: &[u8],
        llegada: i64,
        al_guardar: &Arc<Mutex<Box<dyn Fn(Evento) + Send>>>,
    ) {
        let Some((tipo, id, d)) = abrir_mensaje(&self.clave, buf) else { return };
        if id == self.id {
            return;
        }
        match tipo {
            HOLA => self.conocer(id, via, d),
            PING => {
                if let Some(t) = entero(d, 0) {
                    let r = self.mensaje(PONG, &enteros(&[t, (self.reloj)()]));
                    match via {
                        Via::Udp(de) => {
                            let _ = self.socket.send_to(&r, de);
                        }
                        Via::Internet => self.enviar_internet_async(r),
                    }
                }
            }
            PONG => {
                if let (Some(t1), Some(suyo)) = (entero(d, 0), entero(d, 1)) {
                    self.medir(id, via, t1, suyo, llegada);
                }
            }
            ADIOS => self.miembros.lock().unwrap().retain(|m| m.id != id),
            GUARDAR => {
                let Some(e) = self.traducir(id, d) else { return };
                let viejo = (llegada - e.0).abs() > 20 * SEGUNDO;
                let mut vistos = self.vistos.lock().unwrap();
                let mut ultimo = self.ultimo_guardar.lock().unwrap();
                let rafaga = ultimo.is_some_and(|u| u.elapsed() < Duration::from_secs(2));
                if vistos.contains(&e.1.id) || viejo || rafaga {
                    return;
                }
                vistos.push_back(e.1.id);
                if vistos.len() > 64 {
                    vistos.pop_front();
                }
                *ultimo = Some(Instant::now());
                drop(ultimo);
                drop(vistos);
                (al_guardar.lock().unwrap())(e.1);
            }
            _ => {}
        }
    }

    fn saludar_udp(&self) {
        let m = self.mensaje(HOLA, self.nombre.as_bytes());
        let destinos = self.destinos.lock().unwrap().clone();
        for d in &destinos {
            let _ = self.socket.send_to(&m, d);
        }
        let mut miembros = self.miembros.lock().unwrap();
        miembros.retain(|m| match m.via {
            Via::Udp(_) => m.visto.elapsed() < Duration::from_secs(10),
            Via::Internet => m.visto.elapsed() < Duration::from_secs(35),
        });
        for m in miembros.iter_mut() {
            if let Via::Udp(dir) = m.via {
                m.ping = (self.reloj)();
                m.ultimo_ping = Instant::now();
                let p = self.mensaje(PING, &enteros(&[m.ping]));
                let _ = self.socket.send_to(&p, dir);
            }
        }
    }

    fn saludar_internet(&self) {
        if !self.internet_conectado.load(Ordering::Relaxed) {
            return;
        }
        let mut necesita_ping = false;
        {
            let mut miembros = self.miembros.lock().unwrap();
            for m in miembros.iter_mut() {
                if m.via == Via::Internet && m.ultimo_ping.elapsed() >= Duration::from_secs(12) {
                    m.ping = (self.reloj)();
                    m.ultimo_ping = Instant::now();
                    necesita_ping = true;
                    self.enviar_internet_async(self.mensaje(PING, &enteros(&[m.ping])));
                    break;
                }
            }
        }
        if !necesita_ping {
            self.enviar_internet_async(self.mensaje(HOLA, self.nombre.as_bytes()));
        }
    }

    fn repetir_avisos(&self) {
        let mut r = self.repetir.lock().unwrap();
        for (cuando, faltan, m) in r.iter_mut() {
            if Instant::now() >= *cuando {
                *cuando = Instant::now() + Duration::from_millis(150);
                *faltan -= 1;
                for d in self.direcciones_udp() {
                    let _ = self.socket.send_to(m, d);
                }
            }
        }
        r.retain(|x| x.1 > 0);
    }

    fn conocer(&self, id: u64, via: Via, nombre: &[u8]) {
        if let Via::Udp(dir) = via {
            let mut d = self.destinos.lock().unwrap();
            if !d.contains(&dir) && d.len() < 128 {
                d.push(dir);
            }
        }
        let mut miembros = self.miembros.lock().unwrap();
        if let Some(existente) = miembros.iter_mut().find(|m| m.id == id) {
            existente.visto = Instant::now();
            // Si ya tenemos conexión UDP directa (menor latencia), no degradamos a Internet.
            if matches!(via, Via::Udp(_)) {
                existente.via = via;
            }
            return;
        }
        if miembros.len() >= MAXIMO {
            return;
        }
        let ping = (self.reloj)();
        let p = self.mensaje(PING, &enteros(&[ping]));
        match via {
            Via::Udp(dir) => {
                let _ = self.socket.send_to(&p, dir);
            }
            Via::Internet => {
                // Respondemos con nuestro HOLA + PING para descubrirnos mutuamente en < 1 segundo.
                self.enviar_internet_async(self.mensaje(HOLA, self.nombre.as_bytes()));
                self.enviar_internet_async(p);
            }
        }
        miembros.push(Miembro {
            id,
            nombre: limpiar_nombre(&String::from_utf8_lossy(nombre)),
            via,
            visto: Instant::now(),
            ping,
            ultimo_ping: Instant::now(),
            medidas: VecDeque::new(),
        });
    }

    fn medir(&self, id: u64, via: Via, t1: i64, suyo: i64, llegada: i64) {
        let mut miembros = self.miembros.lock().unwrap();
        let Some(m) = miembros.iter_mut().find(|m| m.id == id && m.ping == t1) else { return };
        m.ping = i64::MIN;
        if matches!(via, Via::Udp(_)) {
            m.via = via;
        }
        m.visto = Instant::now();
        m.medidas.push_back(medida(t1, suyo, llegada));
        if m.medidas.len() > 20 {
            m.medidas.pop_front();
        }
    }

    fn traducir(&self, id: u64, d: &[u8]) -> Option<(i64, Evento)> {
        let miembros = self.miembros.lock().unwrap();
        let m = miembros.iter().find(|m| m.id == id)?;
        let (_, diferencia) = m.mejor()?;
        let fin = entero(d, 1)?.checked_sub(diferencia)?;
        let duracion = entero(d, 2)?.clamp(SEGUNDO, 300 * SEGUNDO);
        let evento = entero(d, 0)? as u64;
        Some((fin, Evento { id: evento, fin, duracion, quien: m.nombre.clone() }))
    }
}

fn medida(salida: i64, suyo: i64, llegada: i64) -> (i64, i64) {
    (llegada - salida, suyo - (salida + (llegada - salida) / 2))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn codigos() {
        let c = codigo_nuevo().unwrap();
        assert_eq!(leer_codigo(&c.to_lowercase().replace('-', " ")), Some(c));
        assert_eq!(leer_codigo("ABC"), None);
        assert_eq!(leer_codigo("ABCD-EFG0"), None);
        assert_eq!(limpiar_nombre("../Ana:<>"), "Ana");
    }

    #[test]
    fn firma() {
        let (a, b) = (clave_de("ABCD-EFGH").unwrap(), clave_de("ABCD-EFGJ").unwrap());
        let mut m = cerrar_mensaje(&a, GUARDAR, 7, b"hola");
        assert_eq!(abrir_mensaje(&a, &m), Some((GUARDAR, 7, &b"hola"[..])));
        assert_eq!(abrir_mensaje(&b, &m), None);
        m[15] ^= 1;
        assert_eq!(abrir_mensaje(&a, &m), None);
        assert_eq!(abrir_mensaje(&a, b"INST"), None);
    }

    #[test]
    fn mide_la_diferencia() {
        assert_eq!(medida(1000, 6100, 1200), (200, 5000));
    }

    #[test]
    fn dos_companeros_y_un_intruso() {
        let base = Instant::now();
        let reloj = move |extra: i64| -> Box<dyn Fn() -> i64 + Send + Sync> {
            Box::new(move || (base.elapsed().as_nanos() / 100) as i64 + extra)
        };
        let (tx, rx) = channel();
        let (tx2, rx2) = channel();
        let nada = || Box::new(|_| {});
        let hora = 3600 * SEGUNDO;
        let a = Escuadra::entrar("ABCD-EFGH", "Ana", true, reloj(0), nada()).unwrap();
        let entrada = Box::new(move |e| tx.send(e).unwrap());
        let b = Escuadra::entrar("abcdefgh", "Leo", true, reloj(hora), entrada).unwrap();
        let ajena = Box::new(move |e| tx2.send(e).unwrap());
        let c = Escuadra::entrar("ABCD-EFGJ", "Intruso", true, reloj(0), ajena).unwrap();

        let limite = Instant::now() + Duration::from_secs(5);
        while (a.companeros().is_empty() || b.companeros().is_empty()) && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(a.companeros()[0].0, "Leo");
        assert_eq!(b.companeros()[0].0, "Ana");
        assert!(c.companeros().is_empty());

        let fin = (base.elapsed().as_nanos() / 100) as i64;
        let propio = a.avisar(fin, 30 * SEGUNDO);
        let e = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!((e.id, e.quien.as_str(), e.duracion), (propio.id, "Ana", 30 * SEGUNDO));
        let error = (e.fin - (fin + hora)).abs();
        assert!(error < SEGUNDO / 100, "error de {} ms", error as f64 / 1e4);
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
        assert!(rx2.try_recv().is_err());

        a.salir();
        std::thread::sleep(Duration::from_millis(200));
        assert!(b.companeros().is_empty());
        b.salir();
        c.salir();
    }

    #[test]
    fn rele_https_internet_en_vivo() {
        let codigo = codigo_nuevo().unwrap();
        let clave = clave_de(&codigo).unwrap();
        let canal = format!("instante-{}", a_hex(&firmar(&clave, b"instante-rele-internet-v1").unwrap()));
        let (tx, rx) = channel();
        let canal_sub = canal.clone();
        let activo = Arc::new(AtomicBool::new(true));
        let activo_h = activo.clone();
        std::thread::spawn(move || {
            let ruta = escuchar_internet_ruta(&canal_sub);
            unsafe {
                let ses = WinHttpOpen(w!("InstanteTest/0.3"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
                let _ = WinHttpSetTimeouts(ses, 5000, 5000, 10000, 6000);
                let conn = WinHttpConnect(ses, w!("ntfy.sh"), 443, 0);
                let req = WinHttpOpenRequest(conn, w!("GET"), &ruta, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
                if WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok() && WinHttpReceiveResponse(req, null_mut()).is_ok() {
                    let _ = tx.send(b"READY".to_vec());
                    let mut buf = [0u8; 512];
                    let mut linea = Vec::new();
                    while activo_h.load(Ordering::Relaxed) {
                        let mut disp = 0u32;
                        if WinHttpQueryDataAvailable(req, &mut disp).is_err() || disp == 0 {
                            break;
                        }
                        let mut n = 0u32;
                        if WinHttpReadData(
                            req,
                            buf.as_mut_ptr() as *mut c_void,
                            disp.min(buf.len() as u32),
                            &mut n,
                        )
                        .is_err()
                            || n == 0
                        {
                            break;
                        }
                        for &b in &buf[..n as usize] {
                            if b == b'\n' {
                                if let Ok(s) = std::str::from_utf8(&linea) {
                                    if let Some(d) = extraer_paquete_ntfy(s) {
                                        let _ = tx.send(d);
                                        break;
                                    }
                                }
                                linea.clear();
                            } else if b != b'\r' {
                                linea.push(b);
                            }
                        }
                    }
                }
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(ses);
            }
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(6)).unwrap(), b"READY");
        let msg = cerrar_mensaje(&clave, HOLA, 42, b"Amigo");
        assert!(publicar_https(&canal, &msg));
        let recibido = rx.recv_timeout(Duration::from_secs(6)).unwrap();
        activo.store(false, Ordering::Relaxed);
        assert_eq!(abrir_mensaje(&clave, &recibido), Some((HOLA, 42, &b"Amigo"[..])));
    }
}
