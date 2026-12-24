//! La grabación en segundo plano, detección automática de kills/rondas y guardado de clips.

use crate::audio::BandejaVoz;
use crate::buffer::{Formato, Memoria, SEGUNDO};
use crate::config::Config;
use crate::escuadra::{Escuadra, Evento};
use crate::jugadas::{CoordinadorJugadas, DetectorJugadas, OjoHud, OrdenAutoClip};
use crate::{audio, captura, codificador, edicion, guardar, juego, jugadas, version};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::Result;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, SetProcessWorkingSetSize, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, MB_ICONASTERISK, MB_ICONHAND, WM_APP,
};

/// Mensajes para la ventana: hay un aviso que enseñar, o cambiaron los ajustes.
pub const WM_AVISO: u32 = WM_APP + 3;
pub const WM_AJUSTES: u32 = WM_APP + 4;

const PAUSA_LARGA: Duration = Duration::from_secs(60);
const REPETIR: i64 = SEGUNDO / 10;
/// Al volver al juego, lo que se espera a que la pantalla deje de mostrar la ventana anterior.
const ASENTARSE: Duration = Duration::from_millis(300);

#[derive(Clone, Default)]
pub struct Estado {
    pub grabando: bool,
    pub titulo: String,
    pub detalle: String,
}

pub struct App {
    pub config: Mutex<Config>,
    pub memoria: Arc<Mutex<Memoria>>,
    generacion: AtomicU32,
    guardando: AtomicBool,
    pub estado: Mutex<Estado>,
    pub aviso: Mutex<(String, bool)>,
    pub audio: Arc<AtomicBool>,
    pub solo_audio_juego: Arc<AtomicBool>,
    pub pid_juego: Arc<AtomicU32>,
    pub hwnd_juego: AtomicIsize,
    pub juego_delante: AtomicBool,
    pub nombre_juego: Mutex<String>,
    pub micro: Arc<AtomicBool>,
    pub mezclar_voz: Arc<AtomicBool>,
    pub vol_juego: Arc<AtomicU32>,
    pub vol_micro: Arc<AtomicU32>,
    mezclando: Arc<AtomicBool>,
    pausa: Arc<AtomicBool>,
    probar: AtomicBool,
    nivel: AtomicU32,
    pub ventana: AtomicIsize,
    pub en_pantalla: Mutex<(String, bool)>,
    pub zona: Mutex<[i32; 4]>,
    pub ultimo: Mutex<Option<PathBuf>>,
    pub ocupado: AtomicU64,
    pub escuadra: Mutex<Option<Arc<Escuadra>>>,
    /// Momentos marcados en esta partida.
    marcas: AtomicU32,
    marcando: AtomicBool,
    pub version_nueva: Mutex<Option<String>>,
    pub detector: Arc<DetectorJugadas>,
    pub coordinador: Mutex<CoordinadorJugadas>,
    turno: Mutex<()>,
    solo_local: bool,
    desfase: i64,
}

struct Com(bool);

fn com() -> Com {
    Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub fn ahora() -> i64 {
    unsafe {
        let (mut c, mut f) = (0, 0);
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
        (c as i128 * SEGUNDO as i128 / f as i128) as i64
    }
}

fn ventana_memoria_para(c: &Config) -> i64 {
    // Si se juntan kills hasta el final de la ronda, mantenemos al menos 150 s (ronda entera de Valorant/CS2).
    let seg = if c.auto_kills == 2 { c.segundos.max(150) } else { c.segundos };
    // Un segundo más: al guardar se espera un poco a que termine de mezclarse la voz.
    (seg as i64 + c.post_segundos as i64 + 1) * SEGUNDO
}

impl App {
    pub fn nueva(config: Config, solo_local: bool, desfase_ms: i64) -> Arc<App> {
        let memoria = Memoria {
            ventana: ventana_memoria_para(&config),
            ..Default::default()
        };
        let audio_flag = Arc::new(AtomicBool::new(config.audio));
        let micro_flag = Arc::new(AtomicBool::new(config.micro));
        Arc::new(App {
            solo_audio_juego: Arc::new(AtomicBool::new(config.solo_audio_juego)),
            pid_juego: Arc::new(AtomicU32::new(0)),
            hwnd_juego: AtomicIsize::new(0),
            juego_delante: AtomicBool::new(false),
            nombre_juego: Mutex::new(String::new()),
            mezclar_voz: Arc::new(AtomicBool::new(config.mezclar_voz)),
            vol_juego: Arc::new(AtomicU32::new(config.vol_juego)),
            vol_micro: Arc::new(AtomicU32::new(config.vol_micro)),
            micro: micro_flag,
            mezclando: Arc::default(),
            pausa: Arc::new(AtomicBool::new(config.juego)),
            probar: AtomicBool::new(config.estreno),
            nivel: AtomicU32::new(0),
            ventana: AtomicIsize::new(0),
            en_pantalla: Mutex::default(),
            zona: Mutex::default(),
            ultimo: Mutex::default(),
            ocupado: AtomicU64::new(0),
            audio: audio_flag,
            escuadra: Mutex::default(),
            marcas: AtomicU32::new(0),
            marcando: AtomicBool::new(false),
            version_nueva: Mutex::default(),
            detector: DetectorJugadas::nuevo(!solo_local),
            coordinador: Mutex::default(),
            turno: Mutex::default(),
            solo_local,
            desfase: desfase_ms * 10_000,
            config: Mutex::new(config),
            memoria: Arc::new(Mutex::new(memoria)),
            generacion: AtomicU32::new(0),
            guardando: AtomicBool::new(false),
            estado: Mutex::new(Estado { titulo: "Preparando".into(), ..Default::default() }),
            aviso: Mutex::new(Default::default()),
        })
    }

    pub fn arrancar(self: &Arc<App>) {
        let app = self.clone();
        std::thread::spawn(move || {
            let _com = com();
            loop {
                while app.pausa.load(Ordering::Relaxed) {
                    app.poner_en_pausa();
                    std::thread::sleep(Duration::from_millis(250));
                }
                if let Err(e) = app.grabar_video() {
                    *app.estado.lock().unwrap() = Estado {
                        grabando: false,
                        titulo: "No se puede grabar. Reintentando".into(),
                        detalle: e.message(),
                    };
                    std::thread::sleep(Duration::from_secs(3));
                }
            }
        });

        let bandeja_voz = Arc::new(Mutex::new(BandejaVoz::default()));
        for micro in [false, true] {
            let app = self.clone();
            let f = audio::Fuente {
                memoria: self.memoria.clone(),
                activo: if micro { self.micro.clone() } else { self.audio.clone() },
                micro_activo: self.micro.clone(),
                pausa: self.pausa.clone(),
                micro,
                solo_juego: self.solo_audio_juego.clone(),
                pid_juego: self.pid_juego.clone(),
                mezclar_voz: self.mezclar_voz.clone(),
                vol_juego: self.vol_juego.clone(),
                vol_micro: self.vol_micro.clone(),
                bandeja_voz: bandeja_voz.clone(),
                mezclando: self.mezclando.clone(),
            };
            std::thread::spawn(move || {
                audio::grabar(f, |e| {
                    let que = if micro { "el micrófono" } else { "el sonido" };
                    app.avisar(format!("No se puede grabar {que}: {e}"), true);
                })
            });
        }
        let app = self.clone();
        std::thread::spawn(move || app.vigilar());
        let app = self.clone();
        std::thread::spawn(move || {
            app.medir_carpeta();
            if app.solo_local || !app.config.lock().unwrap().avisar_version {
                return;
            }
            std::thread::sleep(Duration::from_secs(10));
            if let Some(v) = version::buscar() {
                *app.version_nueva.lock().unwrap() = Some(v);
                app.mandar(WM_AJUSTES);
            }
        });
    }

    /// Vigila el juego en primer plano, procesa señales de kills/rondas y lee el mando.
    fn vigilar(self: &Arc<App>) {
        let mut mirado: Option<Instant> = None;
        let mut buscado: Option<Instant> = None;
        let mut mandos = [false; 4];
        let mut pulsado = false;
        loop {
            let (solo_juego, mando, auto_kills, pre_kill, post_seg, juegos) = {
                let c = self.config.lock().unwrap();
                (c.juego, c.mando, c.auto_kills, c.pre_kill, c.post_segundos, c.juegos.clone())
            };
            if mirado.is_none_or(|t| t.elapsed() >= Duration::from_millis(350)) {
                mirado = Some(Instant::now());
                if let Some(info) = juego::juego_actual(&juegos) {
                    self.juego_delante.store(true, Ordering::Relaxed);
                    self.hwnd_juego.store(info.hwnd, Ordering::Relaxed);
                    self.pid_juego.store(info.pid, Ordering::Relaxed);
                    *self.nombre_juego.lock().unwrap() = info.nombre_exe;
                    self.pausa.store(false, Ordering::Relaxed);
                } else {
                    self.juego_delante.store(false, Ordering::Relaxed);
                    self.hwnd_juego.store(0, Ordering::Relaxed);
                    // Conservamos el PID mientras el proceso del juego siga abierto (para Alt+Tab breves).
                    let pid_prev = self.pid_juego.load(Ordering::Relaxed);
                    if pid_prev != 0 && !pid_vivo(pid_prev) {
                        self.pid_juego.store(0, Ordering::Relaxed);
                        self.nombre_juego.lock().unwrap().clear();
                        match self.marcas.swap(0, Ordering::Relaxed) {
                            0 => {}
                            1 => self.anunciar("1 momento marcado: revísalo en Galería".into(), false),
                            n => self.anunciar(format!("{n} momentos marcados: revísalos en Galería"), false),
                        }
                    }
                    self.pausa.store(solo_juego, Ordering::Relaxed);
                }
            }

            // Atender eventos del detector automático de kills y fin de ronda
            let ahora_t = ahora();
            while let Some(senal) = self.detector.sacar() {
                let msg = self
                    .coordinador
                    .lock()
                    .unwrap()
                    .recibir(senal, auto_kills, ahora_t, pre_kill, post_seg);
                if let Some(m) = msg {
                    self.anunciar(m, false);
                }
            }
            let juego_abierto = self.pid_juego.load(Ordering::Relaxed) != 0
                || self.juego_delante.load(Ordering::Relaxed);
            let orden = self.coordinador.lock().unwrap().listo(auto_kills, ahora_t, juego_abierto);
            if let Some(orden) = orden {
                self.guardar_autoclip(orden);
            }

            let fallo = self.escuadra.lock().unwrap().as_ref().is_some_and(|e| e.tomar_fallo());
            if fallo {
                self.anunciar("No se pudo avisar a la escuadra por Internet".into(), true);
            }

            if mando == 0 {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            let todos = buscado.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
            if todos {
                buscado = Some(Instant::now());
            }
            let quiere = juego::combinacion(mando);
            let mut ahora_btn = false;
            for (i, conectado) in mandos.iter_mut().enumerate() {
                if *conectado || todos {
                    let b = juego::botones(i as u32);
                    *conectado = b.is_some();
                    ahora_btn |= b.is_some_and(|b| b & quiere == quiere);
                }
            }
            if ahora_btn && !pulsado {
                self.pedir_clip();
            }
            pulsado = ahora_btn;
            let espera = if mandos.contains(&true) { 30 } else { 200 };
            std::thread::sleep(Duration::from_millis(espera));
        }
    }

    fn poner_en_pausa(&self) {
        let mut e = self.estado.lock().unwrap();
        if e.titulo != "En pausa" {
            *e = Estado {
                grabando: false,
                titulo: "En pausa".into(),
                detalle: "Esperando a que juegues".into(),
            };
        }
    }

    /// Suma lo que ocupan los clips (incluyendo subcarpetas por juego) y limpia viejos si está activo.
    pub fn medir_carpeta(&self) -> bool {
        let (carpeta, limite, limpiar) = {
            let c = self.config.lock().unwrap();
            (c.carpeta.clone(), c.limite, c.auto_limpiar)
        };
        // La carpeta puede tener videos ajenos: ni se cuentan ni se tocan.
        let mut archivos = listar_mp4_recursivo(&carpeta);
        archivos.retain(|(ruta, _, _)| es_clip_de_instante(ruta));
        let mut total: u64 = archivos.iter().map(|(_, tam, _)| *tam).sum();
        let tope = limite as u64 * 1_000_000_000;

        if limpiar && limite > 0 && total > tope {
            // Ordenar del más antiguo al más reciente, respetando favoritos `[FAV]`.
            archivos.sort_by_key(|(_, _, mod_t)| *mod_t);
            for (ruta, tam, _) in &archivos {
                if total <= tope {
                    break;
                }
                let nombre = ruta.file_name().unwrap_or_default().to_string_lossy();
                if nombre.contains("[FAV]") || nombre.starts_with("fav-") {
                    continue;
                }
                if std::fs::remove_file(ruta).is_ok() {
                    total = total.saturating_sub(*tam);
                }
            }
        }

        self.ocupado.store(total, Ordering::Relaxed);
        limite > 0 && total > tope
    }

    fn mandar(&self, mensaje: u32) {
        let h = self.ventana.load(Ordering::Relaxed);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(HWND(h as *mut _), mensaje, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn anunciar(&self, texto: String, error: bool) {
        self.avisar(texto.clone(), error);
        if self.config.lock().unwrap().aviso {
            *self.en_pantalla.lock().unwrap() = (texto, error);
            self.mandar(WM_AVISO);
        }
    }

    pub fn elegir_ajustes(&self) {
        self.probar.store(true, Ordering::Relaxed);
        self.reiniciar_grabacion();
    }

    pub fn avisar(&self, texto: String, error: bool) {
        *self.aviso.lock().unwrap() = (texto, error);
    }

    pub fn reiniciar_grabacion(&self) {
        self.nivel.store(0, Ordering::Relaxed);
        self.generacion.fetch_add(1, Ordering::Relaxed);
    }

    pub fn actualizar_ventana_memoria(&self) {
        let v = {
            let c = self.config.lock().unwrap();
            ventana_memoria_para(&c)
        };
        self.memoria.lock().unwrap().ventana = v;
    }

    pub fn cambiar_duracion(&self, segundos: u32) {
        self.config.lock().unwrap().segundos = segundos;
        self.actualizar_ventana_memoria();
    }

    pub fn cambiar_audio(&self, activo: bool) {
        self.config.lock().unwrap().audio = activo;
        self.audio.store(activo, Ordering::Relaxed);
        if !activo {
            self.memoria.lock().unwrap().audio.clear();
        }
    }

    pub fn cambiar_solo_audio_juego(&self, activo: bool) {
        self.config.lock().unwrap().solo_audio_juego = activo;
        self.solo_audio_juego.store(activo, Ordering::Relaxed);
    }

    pub fn cambiar_micro(&self, activo: bool) {
        self.config.lock().unwrap().micro = activo;
        self.micro.store(activo, Ordering::Relaxed);
        if !activo {
            self.memoria.lock().unwrap().micro.clear();
        }
    }

    pub fn cambiar_mezcla_y_volumen(&self, mezclar: bool, vj: u32, vm: u32) {
        {
            let mut c = self.config.lock().unwrap();
            c.mezclar_voz = mezclar;
            c.vol_juego = vj;
            c.vol_micro = vm;
        }
        self.mezclar_voz.store(mezclar, Ordering::Relaxed);
        self.vol_juego.store(vj, Ordering::Relaxed);
        self.vol_micro.store(vm, Ordering::Relaxed);
    }

    pub fn onda(&self, columnas: usize) -> (Vec<Option<f32>>, i64) {
        let onda = self.memoria.lock().unwrap().onda(columnas);
        (onda, self.en_memoria().0)
    }

    pub fn en_memoria(&self) -> (i64, f64) {
        let m = self.memoria.lock().unwrap();
        let seg = match (m.video.front(), m.video.back()) {
            (Some(a), Some(b)) => (b.t - a.t + SEGUNDO / 2) / SEGUNDO,
            _ => 0,
        };
        let tope_seg = self.config.lock().unwrap().segundos as i64;
        (seg.min(tope_seg), m.bytes() as f64 / 1e6)
    }

    fn pico_audio_reciente(&self) -> f32 {
        let m = self.memoria.lock().unwrap();
        m.audio.iter().rev().take(12).map(|a| a.pico).fold(0.0f32, f32::max)
    }

    fn grabar_video(&self) -> Result<()> {
        let generacion = self.generacion.load(Ordering::Relaxed);
        let mut o = self.config.lock().unwrap().clone();
        let probar = self.probar.load(Ordering::Relaxed);
        if probar {
            (o.alto, o.fps, o.mbps) = (1080, 60, 8);
        }
        let nivel = self.nivel.load(Ordering::Relaxed);
        (o.alto, o.fps, o.mbps) = juego::rebajar(nivel, (o.alto, o.fps, o.mbps));
        let mut pantalla = captura::abrir(&o.pantalla)?;
        *self.zona.lock().unwrap() = pantalla.zona;
        let alto = o.alto.min(pantalla.alto) & !1;
        let ancho = (pantalla.ancho as u64 * alto as u64 / pantalla.alto as u64) as u32 & !1;
        let formato = Formato { ancho, alto, fps: o.fps, bitrate: o.mbps * 1_000_000 };

        let mut cod = codificador::Codificador::nuevo(&pantalla.dispositivo, formato, o.cpu)?;
        let mut conversor = pantalla.conversor(ancho, alto, o.fps, cod.texturas())?;
        let mut ojo_hud = OjoHud::nuevo(&pantalla.dispositivo).ok();
        self.memoria.lock().unwrap().reiniciar(formato);
        self.actualizar_ventana_memoria();

        let estado = Estado {
            grabando: true,
            titulo: if probar { "Probando tu PC" } else { "Grabando" }.into(),
            detalle: format!(
                "{ancho} × {alto}, {} fps, {}{}",
                o.fps,
                if cod.por_hardware() { "tarjeta gráfica" } else { "procesador" },
                if nivel > 0 { " (bajado)" } else { "" }
            ),
        };
        *self.estado.lock().unwrap() = estado.clone();

        let paso = Duration::from_nanos(1_000_000_000 / o.fps as u64);
        let duracion = codificador::duracion_fotograma(o.fps);
        let mut siguiente = Instant::now();
        let mut vuelta = 0u32;
        let mut pendiente = false;
        let mut ultimo = 0i64;
        let mut fallos = 0u32;
        let mut parada: Option<Instant> = None;
        let mut carga = juego::Carga::default();
        let (mut atrasos, mut apuros) = (0u32, 0u32);
        let (mut cursor_cfg, mut solo_ventana_cfg, mut auto_kills_cfg) =
            (o.cursor, o.solo_ventana, o.auto_kills);

        // Con "Solo ventana del juego": desde cuándo está delante, y si la copia ya es solo del juego.
        let mut delante_desde: Option<Instant> = None;
        let mut limpia = false;

        while generacion == self.generacion.load(Ordering::Relaxed) {
            if vuelta % 15 == 0 || !limpia {
                let c = self.config.lock().unwrap();
                cursor_cfg = c.cursor;
                solo_ventana_cfg = c.solo_ventana;
                auto_kills_cfg = c.auto_kills;
            }

            if self.pausa.load(Ordering::Relaxed) && !probar {
                self.poner_en_pausa();
                cod.atender(&self.memoria)?;
                if parada.get_or_insert_with(Instant::now).elapsed() > PAUSA_LARGA {
                    self.memoria.lock().unwrap().reiniciar(formato);
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            if parada.take().is_some() {
                *self.estado.lock().unwrap() = estado.clone();
                siguiente = Instant::now();
            }

            // Privacidad "Solo ventana del juego": si otra ventana (Discord/escritorio) está delante,
            // congela la captura para no filtrar conversaciones privadas, y recorta al área cliente del juego.
            // Se mira en cada imagen, antes y después de copiarla, y no cada 350 ms como el resto.
            let pid = self.pid_juego.load(Ordering::Relaxed);
            let en_frente = self.juego_delante.load(Ordering::Relaxed) && juego::en_primer_plano(pid);
            let privada = solo_ventana_cfg && !probar;
            let caja = if privada && en_frente {
                juego::caja_ventana_en_monitor(self.hwnd_juego.load(Ordering::Relaxed), pantalla.zona)
            } else {
                None
            };
            if privada && caja.is_some() {
                if delante_desde.is_none() {
                    (delante_desde, limpia) = (Some(Instant::now()), false);
                }
            } else {
                (delante_desde, limpia) = (None, !privada);
            }
            let mut cambio = false;
            // Sin caja (el juego está tapado, minimizado o en otra pantalla) no se copia nada.
            if !privada || caja.is_some() {
                conversor.fijar_recorte(caja);
                cambio = pantalla.actualizar(&conversor, cursor_cfg);
                if privada && !juego::en_primer_plano(pid) {
                    (delante_desde, limpia) = (None, false);
                } else if cambio && delante_desde.is_some_and(|d| d.elapsed() >= ASENTARSE) {
                    limpia = true;
                }
            }
            if !limpia {
                pendiente = false;
                cod.atender(&self.memoria)?;
                std::thread::sleep(paso);
                siguiente = Instant::now();
                continue;
            }
            pendiente |= cambio || probar;
            let t = ahora();

            // Análisis pasivo de kills y fin de ronda (4 Hz, solo con juego delante y modo activo).
            if auto_kills_cfg > 0 && en_frente && cambio {
                if let Some(ojo) = &mut ojo_hud {
                    let nom = self.nombre_juego.lock().unwrap().clone();
                    let pico = self.pico_audio_reciente();
                    let gsi_ok = self.detector.gsi_reciente(t);
                    ojo.inspeccionar(
                        &pantalla.contexto,
                        &conversor.copia,
                        pantalla.ancho,
                        pantalla.alto,
                        &nom,
                        pico,
                        gsi_ok,
                        &self.detector,
                    );
                }
            }

            if pendiente || t - ultimo >= REPETIR {
                if cod.codificar(|| conversor.convertir(), t, duracion, &self.memoria)? {
                    pendiente = false;
                    ultimo = t;
                } else {
                    fallos += 1;
                }
            } else {
                cod.atender(&self.memoria)?;
            }

            vuelta = vuelta.wrapping_add(1);
            if vuelta == o.fps * 3 {
                unsafe {
                    let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
                }
            }
            if vuelta % o.fps == 0 && pantalla.cambio_de_tamano() {
                break;
            }
            if probar && vuelta == o.fps * 4 {
                self.aplicar_perfil(cod.por_hardware(), fallos as f64 / vuelta as f64);
                break;
            }
            if vuelta % o.fps == 0 && !cod.por_hardware() {
                let apurado = carga.medir() > 0.85 || atrasos > o.fps / 5;
                apuros = if apurado { apuros + 1 } else { 0 };
                atrasos = 0;
                let actual = (o.alto, o.fps, o.mbps);
                if apuros >= 3 {
                    if let Some(n) = (nivel + 1..=3).find(|&n| juego::rebajar(n, actual) != actual) {
                        self.nivel.store(n, Ordering::Relaxed);
                        self.avisar("El procesador va justo: bajo la calidad".into(), true);
                        break;
                    }
                }
            }
            siguiente += paso;
            match siguiente.checked_duration_since(Instant::now()) {
                Some(espera) => std::thread::sleep(espera),
                None => {
                    atrasos += 1;
                    siguiente = Instant::now();
                }
            }
        }
        Ok(())
    }

    fn aplicar_perfil(&self, tarjeta: bool, fallos: f64) {
        let hilos = std::thread::available_parallelism().map_or(4, |n| n.get());
        let ram = juego::ram_gb();
        let p = juego::elegir_perfil(tarjeta, ram, hilos, fallos);
        {
            let mut c = self.config.lock().unwrap();
            (c.alto, c.fps, c.mbps) = p;
            c.estreno = false;
            c.guardar();
        }
        self.probar.store(false, Ordering::Relaxed);
        self.avisar(format!("Elegido para tu PC: {}p a {} fps", p.0, p.1), false);
        self.mandar(WM_AJUSTES);
    }

    fn destino_clip(&self, evento: Option<&Evento>, etiqueta_auto: Option<(&str, &str)>) -> PathBuf {
        let (base, por_juego) = {
            let c = self.config.lock().unwrap();
            (c.carpeta.clone(), c.por_juego)
        };
        if evento.is_some() {
            let marca = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
            return base.join(format!("clip-{marca}-{}.mp4", std::process::id()));
        }
        if !por_juego && etiqueta_auto.is_none() {
            let marca = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
            return base.join(format!("clip-{marca}.mp4"));
        }

        let juego_detectado = match etiqueta_auto {
            Some((j, _)) if !j.is_empty() => j.to_string(),
            _ => {
                let exe = self.nombre_juego.lock().unwrap().clone();
                if exe.is_empty() {
                    String::new()
                } else {
                    jugadas::nombre_bonito_juego(&exe)
                }
            }
        };
        let subcarpeta = if por_juego && !juego_detectado.is_empty() && juego_detectado != "Escritorio" {
            base.join(&juego_detectado)
        } else {
            base
        };
        let fecha = juego::fecha_hora_legible();
        let sufijo = etiqueta_auto.map_or(String::new(), |(_, s)| format!("_{s}"));
        let mut ruta = subcarpeta.join(format!("clip-{fecha}{sufijo}.mp4"));
        let mut n = 2u32;
        while ruta.exists() {
            ruta = subcarpeta.join(format!("clip-{fecha}{sufijo}_{n}.mp4"));
            n += 1;
        }
        ruta
    }

    pub fn guardar_ahora(&self) -> bool {
        let fin = ahora();
        let dur = self.config.lock().unwrap().segundos as i64 * SEGUNDO;
        self.guardar_interno(None, Some(&[(fin - dur, fin)]), None)
    }

    fn guardar_autoclip(self: &Arc<App>, orden: OrdenAutoClip) {
        let app = self.clone();
        std::thread::spawn(move || {
            let _com = com();
            let _turno = app.turno.lock().unwrap();
            let sufijo = if orden.es_ronda {
                format!("ronda-{}kills", orden.kills)
            } else if orden.kills > 1 {
                format!("{}kills", orden.kills)
            } else {
                "kill".into()
            };
            app.guardar_interno(None, Some(&orden.tramos), Some((&orden.juego, &sufijo)));
        });
    }

    /// Guarda el momento sin interrumpir, para decidir después en la Galería si vale la pena.
    pub fn marcar(self: &Arc<App>) {
        if self.memoria.lock().unwrap().video.is_empty() {
            return self.anunciar("Todavía no hay nada que marcar".into(), true);
        }
        if self.marcando.swap(true, Ordering::SeqCst) {
            return;
        }
        let (dur, post) = {
            let c = self.config.lock().unwrap();
            (c.segundos as i64 * SEGUNDO, c.post_segundos as i64 * SEGUNDO)
        };
        let fin = ahora() + post;
        let n = self.marcas.load(Ordering::Relaxed) + 1;
        self.anunciar(format!("Momento {n} marcado"), false);
        let app = self.clone();
        std::thread::spawn(move || {
            let _com = com();
            esperar_hasta(fin);
            {
                let _turno = app.turno.lock().unwrap();
                if app.guardar_interno(None, Some(&[(fin - dur, fin)]), Some(("", MARCA))) {
                    app.marcas.fetch_add(1, Ordering::Relaxed);
                }
            }
            app.marcando.store(false, Ordering::SeqCst);
        });
    }

    /// La pista mezclada va algo retrasada: espera a que llegue al final del clip.
    fn esperar_mezcla(&self, fin: Option<i64>) {
        if let (Some(fin), true) = (fin, self.mezclando.load(Ordering::Relaxed)) {
            let falta = fin + audio::ESPERA_MEZCLA + SEGUNDO / 7 - ahora();
            std::thread::sleep(Duration::from_millis((falta / 10_000).clamp(0, 1000) as u64));
        }
    }

    fn guardar_interno(
        &self,
        evento: Option<&Evento>,
        tramos: Option<&[(i64, i64)]>,
        etiqueta_auto: Option<(&str, &str)>,
    ) -> bool {
        let (carpeta_raiz, sonido) = {
            let c = self.config.lock().unwrap();
            (c.carpeta.clone(), c.sonido)
        };
        let fin = evento.map(|e| e.fin).or(tramos.and_then(|t| t.iter().map(|x| x.1).max()));
        self.esperar_mezcla(fin);
        let ruta = self.destino_clip(evento, etiqueta_auto);
        let padre = ruta.parent().unwrap_or(&carpeta_raiz);
        let resultado = std::fs::create_dir_all(padre)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                let tramos_reales = match evento {
                    Some(e) => Some(vec![(e.fin - e.duracion, e.fin)]),
                    None => tramos.map(|t| t.to_vec()),
                };
                guardar::guardar_tramos(&self.memoria, &ruta, tramos_reales.as_deref())
                    .map_err(|e| e.message())
            });

        let mut ruta = ruta;
        if let (Some(e), Ok((_, inicio))) = (evento, &resultado) {
            let saltar = (e.fin - e.duracion - inicio) / 10_000;
            let nombre = self
                .escuadra
                .lock()
                .unwrap()
                .as_ref()
                .map(|x| x.nombre_archivo())
                .unwrap_or_else(|| "Jugador".into());
            let clave = (e.id >> 32) as u32;
            let final_ = carpeta_raiz.join(format!("escuadra-{clave:08X}-{nombre}-{saltar}ms.mp4"));
            if std::fs::rename(&ruta, &final_).is_ok() {
                ruta = final_;
            }
        }

        let ok = resultado.is_ok();
        let marca = etiqueta_auto.is_some_and(|(_, s)| s == MARCA);
        let texto = match resultado {
            Ok((seg, _)) => {
                let mb = std::fs::metadata(&ruta).map_or(0.0, |m| m.len() as f64 / 1e6);
                match (evento, etiqueta_auto) {
                    (Some(e), _) => format!("Clip de {}: {seg:.0} s, {mb:.0} MB", e.quien),
                    (_, Some((j, s))) if s.starts_with("ronda-") => {
                        format!("{j} ({s}): {seg:.0} s, {mb:.0} MB")
                    }
                    (_, Some((_, s))) if s == MARCA => format!("Momento marcado: {seg:.0} s, {mb:.0} MB"),
                    (_, Some((j, _))) => format!("Kill en {j}: {seg:.0} s, {mb:.0} MB"),
                    _ => format!("Clip guardado: {seg:.0} s, {mb:.0} MB"),
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&ruta);
                format!("No se pudo guardar: {e}")
            }
        };
        if ok {
            *self.ultimo.lock().unwrap() = Some(ruta);
        }
        if ok && self.medir_carpeta() {
            let gb = self.ocupado.load(Ordering::Relaxed) as f64 / 1e9;
            self.anunciar(format!("Clip guardado. Ya ocupan {gb:.0} GB"), true);
        } else if marca && ok {
            // Ya se anunció al pulsar la tecla.
            self.avisar(texto, false);
        } else {
            self.anunciar(texto, !ok);
        }
        if sonido && !(marca && ok) {
            unsafe {
                let _ = MessageBeep(if ok { MB_ICONASTERISK } else { MB_ICONHAND });
            }
        }
        ok
    }

    pub fn entrar_en_escuadra(self: &Arc<App>, codigo: &str) -> std::result::Result<(), String> {
        self.dejar_escuadra();
        let (apodo, amigo_ip) = {
            let c = self.config.lock().unwrap();
            (c.apodo.clone(), c.amigo_ip.clone())
        };
        let desfase = self.desfase;
        let app = Arc::downgrade(self);
        let e = Escuadra::entrar_con_remoto(
            codigo,
            &apodo,
            &amigo_ip,
            self.solo_local,
            Box::new(move || ahora() + desfase),
            Box::new(move |mut e| {
                if let Some(app) = app.upgrade() {
                    e.fin -= desfase;
                    app.guardar_evento(e);
                }
            }),
        )?;
        self.memoria.lock().unwrap().margen = 3 * SEGUNDO;
        *self.escuadra.lock().unwrap() = Some(e);
        Ok(())
    }

    fn aprender_juego(&self) {
        let Some(nombre) = juego::aprender() else {
            return self.anunciar("En pausa: no hay ningún juego delante".into(), true);
        };
        {
            let mut c = self.config.lock().unwrap();
            c.juegos.push(nombre.clone());
            c.guardar();
        }
        self.pausa.store(false, Ordering::Relaxed);
        self.anunciar(format!("Grabando {nombre} desde ahora"), false);
    }

    pub fn dejar_escuadra(&self) {
        if let Some(e) = self.escuadra.lock().unwrap().take() {
            e.salir();
        }
        self.memoria.lock().unwrap().margen = 0;
    }

    fn guardar_evento(self: &Arc<App>, e: Evento) {
        self.avisar(format!("Guardando el clip de {}", e.quien), false);
        let app = self.clone();
        std::thread::spawn(move || {
            let _com = com();
            // Con margen extra, el final del clip aún no ha llegado.
            esperar_hasta(e.fin);
            std::thread::sleep(Duration::from_millis(200));
            let _turno = app.turno.lock().unwrap();
            app.guardar_interno(Some(&e), None, None);
        });
    }

    pub fn pedir_clip(self: &Arc<App>) {
        if self.pausa.load(Ordering::Relaxed) && self.memoria.lock().unwrap().video.is_empty() {
            return self.aprender_juego();
        }
        let escuadra = self.escuadra.lock().unwrap().clone();
        if let Some(escuadra) = escuadra {
            if self.guardando.swap(true, Ordering::SeqCst) {
                return;
            }
            let (duracion, post) = {
                let c = self.config.lock().unwrap();
                (c.segundos as i64 * SEGUNDO, c.post_segundos as i64 * SEGUNDO)
            };
            let fin = ahora() + post;
            let app = self.clone();
            std::thread::spawn(move || {
                esperar_hasta(fin);
                app.guardando.store(false, Ordering::SeqCst);
            });
            let mut e = escuadra.avisar(fin + self.desfase, duracion);
            e.fin -= self.desfase;
            return self.guardar_evento(e);
        }
        if self.guardando.swap(true, Ordering::SeqCst) {
            return;
        }
        let post = self.config.lock().unwrap().post_segundos;
        if post > 0 {
            self.avisar(format!("Capturando +{post} s de reacción..."), false);
        } else {
            self.avisar("Guardando".into(), false);
        }
        let app = self.clone();
        std::thread::spawn(move || {
            let _com = com();
            if post > 0 {
                std::thread::sleep(Duration::from_secs(post as u64));
            }
            let _turno = app.turno.lock().unwrap();
            app.guardar_ahora();
            app.guardando.store(false, Ordering::SeqCst);
        });
    }
}

/// Etiqueta en el nombre de los momentos marcados.
pub const MARCA: &str = "marca";

/// Duerme hasta ese instante, con un tope por si llega una hora absurda de otro PC.
fn esperar_hasta(t: i64) {
    let ms = ((t - ahora()) / 10_000).clamp(0, 15_000);
    std::thread::sleep(Duration::from_millis(ms as u64));
}

fn pid_vivo(pid: u32) -> bool {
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

/// Verdadero si el nombre es de los que pone Instante. Ante la duda, no: la limpieza borra para siempre.
fn es_clip_de_instante(ruta: &Path) -> bool {
    let Some(nombre) = ruta.file_name().and_then(|n| n.to_str()) else { return false };
    let nombre = nombre.to_ascii_lowercase().replace(" [fav]", "").replace("[fav]", "");
    let Some(mut n) = nombre.strip_suffix(".mp4") else { return false };
    n = n.strip_prefix("fav-").unwrap_or(n);
    let cifras = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut recorte = false;
    while let Some(r) = n.strip_prefix("recorte-") {
        (n, recorte) = (r, true);
    }
    let sin_numero = n.rsplit_once('-').filter(|(_, x)| recorte && cifras(x)).map(|(a, _)| a);
    let propio = |n: &str| {
        if let Some(r) = n.strip_prefix("escuadra-") {
            let clave = r.split('-').next().unwrap_or("");
            return clave.len() == 8
                && clave.bytes().all(|b| b.is_ascii_hexdigit())
                && (&r[8..] == "-unido" || edicion::leer_angulo(Path::new(&format!("{n}.mp4"))).is_some());
        }
        let Some(r) = n.strip_prefix("clip-") else { return false };
        // clip-<milisegundos> o clip-<milisegundos>-<proceso>
        let (marca, proceso) = r.split_once('-').unwrap_or((r, "0"));
        if marca.len() == 13 && cifras(marca) && cifras(proceso) {
            return true;
        }
        // clip-2026-12-23_03-25-10, con _kill, _3kills, _ronda-4kills y _2 detrás
        const FORMA: &[u8] = b"0000-00-00_00-00-00";
        let b = r.as_bytes();
        b.len() >= FORMA.len()
            && b.iter().zip(FORMA).all(|(c, f)| if *f == b'0' { c.is_ascii_digit() } else { c == f })
            && (b.len() == FORMA.len()
                || r[FORMA.len()..].strip_prefix('_').is_some_and(|cola| {
                    cola.split('_').all(|p| {
                        let p = p.strip_prefix("ronda-").unwrap_or(p);
                        p == "kill" || p == MARCA || cifras(p.strip_suffix("kills").unwrap_or(p))
                    })
                }))
    };
    propio(n) || sin_numero.is_some_and(propio)
}

pub fn listar_mp4_recursivo(raiz: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut salida = Vec::new();
    let Ok(entradas) = std::fs::read_dir(raiz) else { return salida };
    for e in entradas.flatten() {
        let ruta = e.path();
        if ruta.is_dir() {
            if let Ok(sub) = std::fs::read_dir(&ruta) {
                for se in sub.flatten() {
                    let sr = se.path();
                    if sr.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                        if let Ok(m) = se.metadata() {
                            salida.push((sr, m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
                        }
                    }
                }
            }
        } else if ruta.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
            if let Ok(m) = e.metadata() {
                salida.push((ruta, m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
            }
        }
    }
    salida
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_limpieza_solo_reconoce_clips_propios() {
        for n in [
            "clip-1797909477751.mp4",
            "clip-1797909477751-4321.mp4",
            "clip-2026-12-23_03-25-10.mp4",
            "clip-2026-12-23_03-25-10_2.mp4",
            "clip-2026-12-23_03-25-10_kill.mp4",
            "clip-2026-12-23_03-25-10_marca_2.mp4",
            "clip-2026-12-23_03-25-10_3kills_2.mp4",
            "clip-2026-12-23_03-25-10_ronda-4kills [FAV].mp4",
            "fav-clip-1797909477751.mp4",
            "recorte-clip-2026-12-23_03-25-10.mp4",
            "recorte-clip-2026-12-23_03-25-10_kill-2.mp4",
            "escuadra-22D1025A-Ana-7034-936ms.mp4",
            "escuadra-22D1025A-unido.mp4",
        ] {
            assert!(es_clip_de_instante(Path::new(n)), "{n}");
        }
        for n in [
            "boda.mp4",
            "clip-boda.mp4",
            "clip-2026.mp4",
            "clip-2026-12-23_03-25-10 cumple de Ana.mp4",
            "clip-2026-12-23_03-25-10_boda.mp4",
            "clip-ñandú-largo-de-verdad.mp4",
            "clip-1797909477751.txt",
            "recorte-boda.mp4",
            "escuadra-vacaciones.mp4",
            "escuadra-ñandúes-unido.mp4",
            "2026-12-23 03-25-10.mp4",
        ] {
            assert!(!es_clip_de_instante(Path::new(n)), "{n}");
        }
    }
}
