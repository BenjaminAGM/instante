//! Detección automática de kills y fin de ronda (Valorant, CS2 y otros shooters).
//!
//! 100 % seguro frente a Riot Vanguard y VAC:
//! - Nunca lee memoria del juego ni inyecta código.
//! - Para CS2 usa la integración oficial de Valve (Game State Integration por HTTP local 127.0.0.1:47809).
//! - Para Valorant y demás shooters analiza de forma pasiva pequeñas zonas de la textura ya capturada en la GPU.

use crate::buffer::SEGUNDO;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Registry::*;
use windows::core::{w, Result};

pub const PUERTO_GSI_CS2: u16 = 47809;

#[derive(Clone, Debug)]
pub enum Senal {
    Kill { juego: String },
    FinRonda { juego: String },
}

#[derive(Clone, Debug)]
pub struct OrdenAutoClip {
    pub juego: String,
    pub kills: u32,
    pub es_ronda: bool,
    pub tramos: Vec<(i64, i64)>,
}

/// Estado compartido del detector de jugadas.
pub struct DetectorJugadas {
    cola: Mutex<VecDeque<Senal>>,
    gsi_latido: AtomicU64,
    pub estado_texto: Mutex<String>,
    activo: AtomicBool,
    /// Clave que CS2 manda en cada mensaje. Sin ella, cualquier programa o web podría fingir kills.
    clave_cs2: Mutex<Option<String>>,
}

impl DetectorJugadas {
    /// Con `renovar`, actualiza la configuración de CS2 si la persona ya la tenía puesta.
    pub fn nuevo(renovar: bool) -> Arc<Self> {
        let d = Arc::new(Self {
            cola: Mutex::new(VecDeque::new()),
            gsi_latido: AtomicU64::new(0),
            estado_texto: Mutex::new("Visión HUD lista. Para CS2, pulsa Configurar CS2".into()),
            activo: AtomicBool::new(true),
            clave_cs2: Mutex::default(),
        });
        if renovar {
            let _ = d.configurar_cs2(false);
        }
        let hilo = d.clone();
        std::thread::spawn(move || hilo.escuchar_gsi_cs2());
        d
    }

    /// Escribe la configuración en la carpeta de CS2. Sin `instalar`, solo renueva la que ya exista.
    pub fn configurar_cs2(&self, instalar: bool) -> Option<PathBuf> {
        for carpeta in carpetas_cs2() {
            let destino = carpeta.join("gamestate_integration_instante.cfg");
            if !instalar && !destino.exists() {
                continue;
            }
            let clave = clave_guardada()?;
            if std::fs::write(&destino, configuracion_cs2(&clave)).is_ok() {
                *self.clave_cs2.lock().unwrap() = Some(clave);
                *self.estado_texto.lock().unwrap() = "Listo (GSI CS2 + Visión HUD)".into();
                return Some(destino);
            }
        }
        None
    }

    pub fn gsi_reciente(&self, ahora_qpc: i64) -> bool {
        let u = self.gsi_latido.load(Ordering::Relaxed) as i64;
        u > 0 && (ahora_qpc - u).abs() < 25 * SEGUNDO
    }

    pub fn empujar(&self, s: Senal) {
        let mut c = self.cola.lock().unwrap();
        if c.len() < 64 {
            c.push_back(s);
        }
    }

    pub fn sacar(&self) -> Option<Senal> {
        self.cola.lock().unwrap().pop_front()
    }

    fn escuchar_gsi_cs2(&self) {
        let Ok(servidor) = TcpListener::bind(("127.0.0.1", PUERTO_GSI_CS2)) else {
            *self.estado_texto.lock().unwrap() = "Visión HUD activa (puerto CS2 ocupado)".into();
            return;
        };
        let mut kills_ronda_prev: Option<u32> = None;
        let mut fase_ronda_prev = String::new();

        while self.activo.load(Ordering::Relaxed) {
            let Ok((mut cliente, _)) = servidor.accept() else { continue };
            let _ = cliente.set_read_timeout(Some(Duration::from_millis(400)));
            let mut buf = vec![0u8; 16384];
            let mut leido = 0usize;
            while leido < buf.len() {
                match cliente.read(&mut buf[leido..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        leido += n;
                        if let Some((cab, largo)) = largo_http(&buf[..leido]) {
                            if leido >= cab + largo {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = cliente.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            if leido == 0 {
                continue;
            }
            let texto = String::from_utf8_lossy(&buf[..leido]);
            let cuerpo = texto.split("\r\n\r\n").nth(1).unwrap_or(&texto);

            self.procesar_gsi(cuerpo, &mut kills_ronda_prev, &mut fase_ronda_prev);
        }
    }

    fn procesar_gsi(&self, cuerpo: &str, kills_prev: &mut Option<u32>, fase_prev: &mut String) {
        {
            let clave = self.clave_cs2.lock().unwrap();
            if clave.is_none() || json_cadena(cuerpo, &["auth", "token"]) != clave.as_deref() {
                return;
            }
        }
        // Solo contar kills del propio jugador, no de compañeros al espectar.
        let Some(prov_id) = json_cadena(cuerpo, &["provider", "steamid"]) else { return };
        // Mientras haya latido se apaga la visión del HUD: solo vale un mensaje que se entiende.
        self.gsi_latido.store(crate::motor::ahora() as u64, Ordering::Relaxed);
        let es_propio = json_cadena(cuerpo, &["player", "steamid"]).is_none_or(|j| j == prov_id);

        let fase = json_cadena(cuerpo, &["round", "phase"]).unwrap_or_default();
        let fase_mapa = json_cadena(cuerpo, &["map", "phase"]).unwrap_or_default();

        if es_propio {
            let kills = json_valor(cuerpo, &["player", "state", "round_kills"]);
            if let Some(rk) = kills.and_then(|v| v.parse::<u32>().ok()) {
                if let Some(prev) = *kills_prev {
                    if rk > prev && (fase == "live" || fase == "over") {
                        for _ in 0..(rk - prev).min(5) {
                            self.empujar(Senal::Kill { juego: "CS2".into() });
                        }
                    }
                }
                *kills_prev = Some(rk);
            }
        }

        if !fase.is_empty() && fase != *fase_prev {
            if (*fase_prev == "live" && (fase == "over" || fase == "freezetime"))
                || fase_mapa == "gameover"
            {
                self.empujar(Senal::FinRonda { juego: "CS2".into() });
            }
            if fase == "freezetime" {
                *kills_prev = Some(0);
            }
            *fase_prev = fase.to_string();
        }
    }
}
fn largo_http(b: &[u8]) -> Option<(usize, usize)> {
    let s = std::str::from_utf8(b).ok()?;
    let pos = s.find("\r\n\r\n")?;
    let cab = &s[..pos];
    for linea in cab.lines() {
        if let Some(resto) = linea.to_ascii_lowercase().strip_prefix("content-length:") {
            let n: usize = resto.trim().parse().ok()?;
            return Some((pos + 4, n));
        }
    }
    Some((pos + 4, 0))
}

fn saltar_blancos(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// Posición justo después del valor JSON que empieza en `i`.
fn fin_valor(b: &[u8], mut i: usize) -> Option<usize> {
    let mut hondo = 0usize;
    loop {
        match *b.get(i)? {
            b'"' => {
                i += 1;
                while *b.get(i)? != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'{' | b'[' => {
                hondo += 1;
                i += 1;
            }
            b'}' | b']' => {
                hondo = hondo.checked_sub(1)?;
                i += 1;
            }
            _ if hondo > 0 => i += 1,
            _ => {
                while b.get(i).is_some_and(|c| !matches!(c, b',' | b'}' | b']') && !c.is_ascii_whitespace()) {
                    i += 1;
                }
            }
        }
        if hondo == 0 {
            return Some(i);
        }
    }
}

/// Valor en bruto que hay en esa ruta de claves. Respeta el anidado: `map` también tiene
/// un campo `round`, que no es el bloque `round`.
fn json_valor<'a>(json: &'a str, ruta: &[&str]) -> Option<&'a str> {
    let Some((clave, resto)) = ruta.split_first() else { return Some(json) };
    let b = json.as_bytes();
    let mut i = saltar_blancos(b, 0);
    if *b.get(i)? != b'{' {
        return None;
    }
    i += 1;
    loop {
        i = saltar_blancos(b, i);
        if *b.get(i)? != b'"' {
            return None;
        }
        let fin_clave = fin_valor(b, i)?;
        let actual = json.get(i + 1..fin_clave - 1)?;
        i = saltar_blancos(b, fin_clave);
        if *b.get(i)? != b':' {
            return None;
        }
        i = saltar_blancos(b, i + 1);
        let fin = fin_valor(b, i)?;
        if actual == *clave {
            return json_valor(json.get(i..fin)?, resto);
        }
        i = saltar_blancos(b, fin);
        if *b.get(i)? != b',' {
            return None;
        }
        i += 1;
    }
}

pub fn json_cadena<'a>(json: &'a str, ruta: &[&str]) -> Option<&'a str> {
    json_valor(json, ruta)?.strip_prefix('"')?.strip_suffix('"')
}
/// Clave de este PC para CS2; se crea la primera vez.
fn clave_guardada() -> Option<String> {
    let ruta = crate::config::carpeta_datos()?.join("cs2.txt");
    let vale = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if let Some(s) = std::fs::read_to_string(&ruta).ok().filter(|s| vale(s)) {
        return Some(s);
    }
    let mut b = [0u8; 16];
    if !crate::escuadra::aleatorio(&mut b) {
        return None;
    }
    let clave = crate::escuadra::a_hex(&b);
    let _ = std::fs::create_dir_all(ruta.parent()?);
    std::fs::write(&ruta, &clave).ok()?;
    Some(clave)
}

fn configuracion_cs2(clave: &str) -> String {
    format!(
        r#""Instante AutoClips"
{{
    "uri" "http://127.0.0.1:{PUERTO_GSI_CS2}"
    "timeout" "2.0"
    "buffer"  "0.05"
    "throttle" "0.05"
    "heartbeat" "15.0"
    "auth"
    {{
        "token" "{clave}"
    }}
    "data"
    {{
        "provider"            "1"
        "map"                 "1"
        "round"               "1"
        "player_id"           "1"
        "player_state"        "1"
        "player_match_stats"  "1"
    }}
}}
"#
    )
}

/// Carpetas `cfg` de CS2 en las bibliotecas de Steam.
fn carpetas_cs2() -> Vec<PathBuf> {
    let mut raices = vec![
        PathBuf::from(r"C:\Program Files (x86)\Steam"),
        PathBuf::from(r"D:\steam"),
        PathBuf::from(r"D:\Steam"),
        PathBuf::from(r"D:\SteamLibrary"),
        PathBuf::from(r"C:\SteamLibrary"),
        PathBuf::from(r"E:\SteamLibrary"),
    ];
    unsafe {
        let mut buf = [0u16; 520];
        let mut tam = (buf.len() * 2) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut tam),
        )
        .is_ok()
        {
            let s = String::from_utf16_lossy(&buf[..(tam as usize / 2).saturating_sub(1)]);
            if !s.is_empty() {
                raices.insert(0, PathBuf::from(s.replace('/', "\\")));
            }
        }
    }

    let mut bibliotecas = Vec::new();
    for r in raices {
        if r.exists() {
            bibliotecas.push(r.clone());
            let vdf = r.join("steamapps").join("libraryfolders.vdf");
            if let Ok(txt) = std::fs::read_to_string(vdf) {
                for linea in txt.lines() {
                    let t = linea.trim();
                    if t.starts_with("\"path\"") {
                        if let Some(ruta) = t.split('"').nth(3) {
                            let limpia = PathBuf::from(ruta.replace("\\\\", "\\"));
                            if limpia.exists() {
                                bibliotecas.push(limpia);
                            }
                        }
                    }
                }
            }
        }
    }

    bibliotecas
        .into_iter()
        .map(|b| b.join(r"steamapps\common\Counter-Strike Global Offensive\game\csgo\cfg"))
        .filter(|c| c.is_dir())
        .collect()
}

/// Analizador pasivo en GPU de emblemas de kill y carteles de fin de ronda (128x128 staging).
pub struct OjoHud {
    staging: ID3D11Texture2D,
    ultimo_muestreo: Instant,
    base_emblema: f32,
    racha_emblema: u8,
    enfriamiento_kill: Instant,
    filas_rojas_cs2: u32,
    racha_banner_ronda: u8,
    enfriamiento_ronda: Instant,
}

impl OjoHud {
    pub fn nuevo(dispositivo: &ID3D11Device) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 128,
            Height: 128,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut tex = None;
        unsafe { dispositivo.CreateTexture2D(&desc, None, Some(&mut tex))? };
        let ahora = Instant::now();
        Ok(Self {
            staging: tex.unwrap(),
            ultimo_muestreo: ahora,
            base_emblema: 0.0,
            racha_emblema: 0,
            enfriamiento_kill: ahora,
            filas_rojas_cs2: 0,
            racha_banner_ronda: 0,
            enfriamiento_ronda: ahora,
        })
    }

    /// Muestrea a 4 Hz tres micro-regiones del fotograma ya capturado.
    pub fn inspeccionar(
        &mut self,
        ctx: &ID3D11DeviceContext,
        fuente: &ID3D11Texture2D,
        ancho: u32,
        alto: u32,
        juego_actual: &str,
        pico_audio: f32,
        gsi_cs2_activo: bool,
        detector: &DetectorJugadas,
    ) {
        if self.ultimo_muestreo.elapsed() < Duration::from_millis(240) || ancho < 640 || alto < 480 {
            return;
        }
        self.ultimo_muestreo = Instant::now();

        let nombre = juego_actual.to_ascii_lowercase();
        let es_cs2 = nombre.contains("cs2");
        if es_cs2 && gsi_cs2_activo {
            // CS2 ya envía telemetría exacta por GSI oficial.
            return;
        }
        let etiqueta = nombre_bonito_juego(juego_actual);

        // 1) Emblema inferior central (Valorant skull/crest, Apex, OW2, Fortnite, Warzone): 64x48
        let e_x = ((ancho as f32 * 0.50) as u32).saturating_sub(32).min(ancho - 64);
        let e_y = ((alto as f32 * 0.835) as u32).saturating_sub(24).min(alto - 48);

        // 2) Killfeed superior derecho (borde propio en Valorant / borde rojo en CS2): 64x64
        let k_x = ((ancho as f32 * 0.89) as u32).saturating_sub(32).min(ancho - 64);
        let k_y = ((alto as f32 * 0.11) as u32).saturating_sub(32).min(alto - 64);

        // 3) Cartel central superior de fin de ronda (VICTORIA / DERROTA / ACE): 64x40
        let r_x = ((ancho as f32 * 0.50) as u32).saturating_sub(32).min(ancho - 64);
        let r_y = ((alto as f32 * 0.225) as u32).saturating_sub(20).min(alto - 40);

        unsafe {
            let copiar = |sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32| {
                let caja = D3D11_BOX { left: sx, top: sy, front: 0, right: sx + w, bottom: sy + h, back: 1 };
                ctx.CopySubresourceRegion(&self.staging, 0, dx, dy, 0, fuente, 0, Some(&caja));
            };
            copiar(e_x, e_y, 64, 48, 0, 0);
            copiar(k_x, k_y, 64, 64, 64, 0);
            copiar(r_x, r_y, 64, 40, 0, 64);

            let mut mapa = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapa)).is_err() {
                return;
            }
            let paso = mapa.RowPitch as usize;
            let datos = std::slice::from_raw_parts(mapa.pData as *const u8, paso * 128);

            // --- A) Respaldo visual de CS2: recuadros rojos del jugador en killfeed ---
            if es_cs2 {
                let mut filas_rojas = 0u32;
                let mut en_fila = false;
                for y in 0..64usize {
                    let fila = &datos[y * paso..];
                    let mut rojos = 0;
                    for x in 64..128usize {
                        let b = fila[x * 4] as i32;
                        let g = fila[x * 4 + 1] as i32;
                        let r = fila[x * 4 + 2] as i32;
                        if r > 175 && g < 52 && b < 58 && (r - g) > 130 {
                            rojos += 1;
                        }
                    }
                    if rojos >= 18 {
                        if !en_fila {
                            filas_rojas += 1;
                            en_fila = true;
                        }
                    } else if rojos <= 3 {
                        en_fila = false;
                    }
                }
                let entradas = filas_rojas / 2;
                if entradas > self.filas_rojas_cs2 && Instant::now() >= self.enfriamiento_kill {
                    detector.empujar(Senal::Kill { juego: "CS2".into() });
                    self.enfriamiento_kill = Instant::now() + Duration::from_millis(1800);
                }
                self.filas_rojas_cs2 = entradas;
            } else {
                // --- B) Emblema simétrico de kill (Valorant y shooters modernos) ---
                let mut nucleo_brillo = 0f32;
                let mut borde_oscuro = 0f32;
                let mut simetria = 0f32;
                let mut muestras_sim = 0f32;

                for y in 6..42usize {
                    let fila = &datos[y * paso..];
                    for x in 8..32usize {
                        let x_espejo = 63 - x;
                        let l1 = luma(&fila[x * 4..x * 4 + 4]);
                        let l2 = luma(&fila[x_espejo * 4..x_espejo * 4 + 4]);
                        simetria += 1.0 - ((l1 - l2).abs() / 255.0);
                        muestras_sim += 1.0;

                        if (18..46).contains(&x) && (12..36).contains(&y) {
                            if l1 > 195.0 || l2 > 195.0 {
                                nucleo_brillo += 1.0;
                            }
                        } else {
                            borde_oscuro += (l1 + l2) * 0.5;
                        }
                    }
                }
                let sim = if muestras_sim > 0.0 { simetria / muestras_sim } else { 0.0 };
                let prom_borde = borde_oscuro / 420.0;
                // Puntuación alta cuando aparece un icono brillante, centrado y simétrico sobre fondo más oscuro.
                let puntaje = (nucleo_brillo / 60.0) * if sim > 0.79 && prom_borde < 165.0 { 1.0 } else { 0.25 };

                // Resalte en killfeed superior derecha como refuerzo
                let mut brillo_kf = 0u32;
                for y in 2..58usize {
                    let fila = &datos[y * paso..];
                    for x in 68..124usize {
                        let b = fila[x * 4] as i32;
                        let g = fila[x * 4 + 1] as i32;
                        let r = fila[x * 4 + 2] as i32;
                        if (r > 205 && g > 185) || (g > 200 && b > 175 && r < 130) || (r > 210 && g < 85) {
                            brillo_kf += 1;
                        }
                    }
                }

                let salto = puntaje - self.base_emblema;
                let umbral = if nombre.contains("valorant") { 0.40 } else { 0.48 };
                if salto > umbral && puntaje > 0.52 && (pico_audio > 0.03 || brillo_kf > 38) {
                    self.racha_emblema = self.racha_emblema.saturating_add(1);
                    if self.racha_emblema >= 2 && Instant::now() >= self.enfriamiento_kill {
                        detector.empujar(Senal::Kill { juego: etiqueta.clone() });
                        self.enfriamiento_kill = Instant::now() + Duration::from_millis(2400);
                        self.racha_emblema = 0;
                        self.base_emblema = puntaje * 0.85;
                    }
                } else {
                    self.racha_emblema = 0;
                    self.base_emblema = self.base_emblema * 0.82 + puntaje * 0.18;
                }
            }

            // --- C) Cartel superior central de fin de ronda (Valorant / shooters por rondas) ---
            let mut franja_sim = 0f32;
            let mut franja_contraste = 0f32;
            for y in 70..98usize {
                let fila = &datos[y * paso..];
                for x in 4..32usize {
                    let l1 = luma(&fila[x * 4..x * 4 + 4]);
                    let l2 = luma(&fila[(63 - x) * 4..(63 - x) * 4 + 4]);
                    franja_sim += 1.0 - ((l1 - l2).abs() / 255.0);
                    if (l1 > 185.0 && l2 > 185.0) || (fila[x * 4 + 2] > 175 && fila[(63 - x) * 4 + 2] > 175) {
                        franja_contraste += 1.0;
                    }
                }
            }
            let sim_ronda = franja_sim / (28.0 * 28.0);
            let propor_contraste = franja_contraste / (28.0 * 28.0);
            if sim_ronda > 0.84 && (0.14..=0.72).contains(&propor_contraste) {
                self.racha_banner_ronda = self.racha_banner_ronda.saturating_add(1);
                if self.racha_banner_ronda >= 5 && Instant::now() >= self.enfriamiento_ronda {
                    detector.empujar(Senal::FinRonda { juego: etiqueta });
                    self.enfriamiento_ronda = Instant::now() + Duration::from_secs(12);
                    self.racha_banner_ronda = 0;
                }
            } else {
                self.racha_banner_ronda = 0;
            }

            ctx.Unmap(&self.staging, 0);
        }
    }
}

fn luma(bgra: &[u8]) -> f32 {
    0.114 * bgra[0] as f32 + 0.587 * bgra[1] as f32 + 0.299 * bgra[2] as f32
}

/// Convierte el nombre de un `.exe` en un nombre limpio para carpetas y avisos.
pub fn nombre_bonito_juego(exe: &str) -> String {
    let b = exe.rsplit('\\').next().unwrap_or(exe).to_ascii_lowercase();
    let limpio = match b.as_str() {
        s if s.contains("valorant") => "Valorant",
        "cs2.exe" | "csgo.exe" => "CS2",
        "robloxplayerbeta.exe" => "Roblox",
        s if s.contains("fortnite") => "Fortnite",
        "r5apex.exe" | "r5apex_dx12.exe" => "Apex Legends",
        "overwatch.exe" => "Overwatch 2",
        "cod.exe" => "Call of Duty",
        "league of legends.exe" => "League of Legends",
        "rocketleague.exe" => "Rocket League",
        "minecraft.windows.exe" | "javaw.exe" => "Minecraft",
        "gta5.exe" => "GTA V",
        s if s.starts_with("fivem") => "GTA V",
        _ => {
            let base = b.trim_end_matches(".exe").trim_end_matches("-win64-shipping");
            if base.is_empty() {
                return "Escritorio".into();
            }
            let mut chars = base.chars();
            return match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Juego".into(),
            };
        }
    };
    limpio.into()
}

/// Coordina los tramos de cada kill individual o los acumula hasta el final de la ronda.
pub struct CoordinadorJugadas {
    juego: String,
    /// Modo 1: clip individual pendiente esperando su margen `post_segundos`.
    individual: Option<(i64, i64, u32)>,
    /// Modo 2: tramos `(desde, hasta)` acumulados durante la ronda actual.
    ronda_tramos: Vec<(i64, i64)>,
    ronda_kills: u32,
    primera_kill_ronda: Option<Instant>,
    ultima_kill_ronda: Option<Instant>,
    cierre_ronda_en: Option<i64>,
}

impl Default for CoordinadorJugadas {
    fn default() -> Self {
        Self {
            juego: String::new(),
            individual: None,
            ronda_tramos: Vec::new(),
            ronda_kills: 0,
            primera_kill_ronda: None,
            ultima_kill_ronda: None,
            cierre_ronda_en: None,
        }
    }
}

impl CoordinadorJugadas {
    pub fn kills_en_ronda(&self) -> u32 {
        self.ronda_kills
    }

    /// Registra una señal nueva. Devuelve un mensaje opcional para mostrar en estado/aviso.
    pub fn recibir(
        &mut self,
        senal: Senal,
        modo: u32,
        ahora_qpc: i64,
        pre_seg: u32,
        post_seg: u32,
    ) -> Option<String> {
        if modo == 0 {
            self.limpiar();
            return None;
        }
        let pre = (pre_seg.max(3) as i64) * SEGUNDO;
        let post = (post_seg.max(2) as i64) * SEGUNDO;

        match senal {
            Senal::Kill { juego } => {
                self.juego = juego.clone();
                if modo == 1 {
                    // Clip por kill: si entra otra kill seguida, amplía el mismo clip (doble/triple kill).
                    match &mut self.individual {
                        Some((_, hasta, n)) if ahora_qpc <= *hasta + 3 * SEGUNDO => {
                            *hasta = ahora_qpc + post;
                            *n += 1;
                            Some(format!("{juego}: racha de {} kills detectada", *n))
                        }
                        _ => {
                            self.individual = Some((ahora_qpc - pre, ahora_qpc + post, 1));
                            Some(format!("{juego}: kill detectada — preparando clip"))
                        }
                    }
                } else {
                    // Modo 2: acumular kills hasta el final de la ronda.
                    let nuevo_desde = ahora_qpc - pre;
                    let nuevo_hasta = ahora_qpc + post;
                    if let Some((_, ultimo_hasta)) = self.ronda_tramos.last_mut() {
                        if nuevo_desde <= *ultimo_hasta + 3 * SEGUNDO {
                            *ultimo_hasta = (*ultimo_hasta).max(nuevo_hasta);
                        } else {
                            self.ronda_tramos.push((nuevo_desde, nuevo_hasta));
                        }
                    } else {
                        self.ronda_tramos.push((nuevo_desde, nuevo_hasta));
                        self.primera_kill_ronda = Some(Instant::now());
                    }
                    self.ronda_kills += 1;
                    self.ultima_kill_ronda = Some(Instant::now());
                    self.cierre_ronda_en = None;
                    Some(format!(
                        "{juego}: kill #{} anotada para el clip de fin de ronda",
                        self.ronda_kills
                    ))
                }
            }
            Senal::FinRonda { juego } => {
                if modo == 2 && self.ronda_kills > 0 && self.cierre_ronda_en.is_none() {
                    // Evita cierres falsos si la primera kill acaba de ocurrir hace menos de 2 s
                    let valida = self
                        .primera_kill_ronda
                        .is_some_and(|t| t.elapsed() >= Duration::from_secs(2));
                    if valida {
                        if !juego.is_empty() {
                            self.juego = juego;
                        }
                        let ultimo_tope = self
                            .ronda_tramos
                            .last()
                            .map_or(ahora_qpc, |t| t.1)
                            .max(ahora_qpc + (post_seg.max(1) as i64) * SEGUNDO);
                        self.cierre_ronda_en = Some(ultimo_tope);
                        return Some(format!(
                            "Fin de ronda: armando clip con {} kills...",
                            self.ronda_kills
                        ));
                    }
                }
                None
            }
        }
    }

    /// Comprueba si ya venció el margen posterior de la kill o del fin de ronda para guardar el MP4.
    pub fn listo(&mut self, modo: u32, ahora_qpc: i64, juego_activo: bool) -> Option<OrdenAutoClip> {
        if modo == 0 {
            self.limpiar();
            return None;
        }

        if let Some((desde, hasta, kills)) = self.individual {
            if ahora_qpc >= hasta {
                self.individual = None;
                return Some(OrdenAutoClip {
                    juego: self.juego.clone(),
                    kills,
                    es_ronda: false,
                    tramos: vec![(desde, hasta)],
                });
            }
        }

        if self.ronda_kills > 0 {
            let fin_explicito = self.cierre_ronda_en.is_some_and(|tope| ahora_qpc >= tope);
            // Red de seguridad: si pasan 95 s sin otra kill o se cierra el juego, guarda igual para no perder nada.
            let fin_por_tiempo = self
                .ultima_kill_ronda
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(95))
                || (!juego_activo
                    && self
                        .ultima_kill_ronda
                        .is_some_and(|t| t.elapsed() >= Duration::from_secs(6)));

            if fin_explicito || fin_por_tiempo {
                let tramos = std::mem::take(&mut self.ronda_tramos);
                let kills = self.ronda_kills;
                let juego = self.juego.clone();
                self.limpiar();
                return Some(OrdenAutoClip { juego, kills, es_ronda: true, tramos });
            }
        }
        None
    }

    pub fn limpiar(&mut self) {
        self.individual = None;
        self.ronda_tramos.clear();
        self.ronda_kills = 0;
        self.primera_kill_ronda = None;
        self.ultima_kill_ronda = None;
        self.cierre_ronda_en = None;
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn detector() -> DetectorJugadas {
        DetectorJugadas {
            cola: Mutex::default(),
            gsi_latido: AtomicU64::new(0),
            estado_texto: Mutex::default(),
            activo: AtomicBool::new(true),
            clave_cs2: Mutex::new(Some("secreta".into())),
        }
    }

    /// `map` lleva un número `round`, y el nombre del jugador puede traer llaves y comillas.
    fn carga(fase: &str, jugador: &str, kills: u32, mapa_antes: bool) -> String {
        let mapa = r#""map":{"phase":"live","round":3,"team_ct":{"score":1},"team_t":{"score":2}}"#;
        let ronda = format!(r#""round": {{ "phase": "{fase}" }}"#);
        let (a, b) = if mapa_antes { (mapa, &ronda[..]) } else { (&ronda[..], mapa) };
        format!(
            r#"{{"auth":{{"token":"secreta"}},"provider":{{"name":"CS","appid":730,"steamid":"765"}},{a},{b},
            "player":{{"steamid":"{jugador}","name":"}}\"round\":{{","state":{{"health":100,"round_kills":{kills}}}}},
            "previously":{{"player":{{"state":{{"round_kills":9}}}}}}}}"#
        )
    }

    #[test]
    fn cs2_detecta_kills_y_fin_de_ronda() {
        for mapa_antes in [true, false] {
            let d = detector();
            let (mut kills, mut fase) = (None, String::new());
            for (f, jugador, k) in [
                ("freezetime", "765", 0),
                ("live", "765", 0),
                ("live", "765", 1),
                ("live", "999", 4), // mirando a un compañero
                ("live", "765", 3),
                ("over", "765", 3),
                ("freezetime", "765", 0),
            ] {
                d.procesar_gsi(&carga(f, jugador, k, mapa_antes), &mut kills, &mut fase);
            }
            let mut s = String::new();
            while let Some(x) = d.sacar() {
                s.push(if matches!(x, Senal::Kill { .. }) { 'k' } else { 'F' });
            }
            assert_eq!(s, "kkkF", "mapa antes: {mapa_antes}");
            assert!(d.gsi_latido.load(Ordering::Relaxed) > 0);
        }
    }

    #[test]
    fn sin_la_clave_no_se_hace_caso() {
        let d = detector();
        let (mut kills, mut fase) = (None, String::new());
        for k in [0, 1, 2] {
            let m = carga("live", "765", k, true).replace("secreta", "otra");
            d.procesar_gsi(&m, &mut kills, &mut fase);
        }
        *d.clave_cs2.lock().unwrap() = None;
        d.procesar_gsi(&carga("live", "765", 3, true), &mut kills, &mut fase);
        assert!(d.sacar().is_none() && d.gsi_latido.load(Ordering::Relaxed) == 0);
        assert!(configuracion_cs2("abc").contains("\"token\" \"abc\""));
    }

    #[test]
    fn nombres_de_juegos() {
        for (exe, n) in [
            ("FiveM.exe", "GTA V"),
            ("FiveM_b2699_GTAProcess.exe", "GTA V"),
            ("cs2.exe", "CS2"),
            ("VALORANT-Win64-Shipping.exe", "Valorant"),
        ] {
            assert_eq!(nombre_bonito_juego(exe), n);
        }
    }

    #[test]
    fn un_mensaje_raro_no_apaga_la_vision() {
        let d = detector();
        let entera = carga("live", "765", 1, true);
        for m in ["", "hola", "{", "{}", "[1]", "{\"provider\":", "{\"a\":\"\\", &entera[..20]] {
            d.procesar_gsi(m, &mut None, &mut String::new());
        }
        assert_eq!(d.gsi_latido.load(Ordering::Relaxed), 0);
        assert!(d.sacar().is_none());
    }
}
