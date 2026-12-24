//! Ajustes: se guardan en %APPDATA%\Instante y se pueden cambiar por línea de comandos.

use crate::escuadra::limpiar_nombre;
use crate::tecla::Tecla;
use std::path::PathBuf;

pub const AYUDA: &str = "\
Opciones de instante.exe:
  --oculto         arranca directamente en la bandeja
  --ligero         720p, 30 fps, 4 Mbps
  --segundos N     duración del clip
  --fps N          fotogramas por segundo
  --alto N         altura del video, p. ej. 720 o 1080
  --mbps N         calidad en megabits por segundo
  --tecla TECLA    tecla para guardar, p. ej. F8 o Alt+F10
  --carpeta RUTA   dónde guardar
  --cpu            comprime con el procesador, si la tarjeta gráfica da problemas
  --apodo NOMBRE   nombre en la escuadra
  --escuadra CODIGO  entra en esa escuadra al abrir
  --amigo IP       conecta la escuadra por Internet a esa IP o IP:puerto
  --autokills M    0 apagado, 1 clip por kill, 2 juntar kills al final de ronda
  --galeria        abre la galería de clips guardados
  --salir          cierra la copia que esté abierta
  --prueba N       graba N segundos, guarda un clip y sale";

#[derive(Clone)]
pub struct Config {
    pub segundos: u32,
    pub fps: u32,
    pub alto: u32,
    pub mbps: u32,
    pub tecla: Tecla,
    /// Marca un momento para revisarlo después. Sin elegir, no ocupa ninguna tecla.
    pub tecla_marca: Option<Tecla>,
    /// Preguntar a GitHub al abrir si hay una versión nueva.
    pub avisar_version: bool,
    pub carpeta: PathBuf,
    /// Grabar lo que suena en el PC.
    pub audio: bool,
    /// Aislar solo el sonido del juego activo (sin Spotify ni Discord).
    pub solo_audio_juego: bool,
    /// Grabar también la voz.
    pub micro: bool,
    /// Mezclar el micrófono en la pista principal para que suene directo en Discord/WhatsApp.
    pub mezclar_voz: bool,
    /// Volumen del juego (10..=150 %).
    pub vol_juego: u32,
    /// Volumen del micrófono (10..=200 %).
    pub vol_micro: u32,
    /// Grabar solo con un juego delante.
    pub juego: bool,
    /// Recortar solo la ventana del juego y ocultar superposiciones ajenas (privacidad).
    pub solo_ventana: bool,
    /// Dibujar el cursor del ratón en el video.
    pub cursor: bool,
    /// Ordenar clips en subcarpetas por juego con fecha y hora legibles.
    pub por_juego: bool,
    /// Segundos extra tras pulsar F8 o detectar una kill (post-clip).
    pub post_segundos: u32,
    /// Clips automáticos: 0 = Apagado, 1 = Por cada kill, 2 = Juntar kills al final de ronda.
    pub auto_kills: u32,
    /// Segundos previos a cada kill automática (5..=20 s).
    pub pre_kill: u32,
    /// Borrar automáticamente clips antiguos (no favoritos) si se supera el límite en GB.
    pub auto_limpiar: bool,
    /// Tema visual Black Clover: 0 = Asta, 1 = Yami, 2 = Yuno, 3 = Noelle.
    pub tema: u32,
    /// IP o IP:puerto de un amigo/relé para conectar la escuadra por Internet.
    pub amigo_ip: String,
    /// Programas que la persona marcó como juegos.
    pub juegos: Vec<String>,
    /// Mensaje en pantalla al guardar.
    pub aviso: bool,
    /// Combinación del mando para guardar; 0 es ninguna.
    pub mando: u32,
    /// Monitor que se graba; vacío es el principal.
    pub pantalla: String,
    /// Avisar (o limpiar) cuando los clips ocupen más de estos GB; 0 es nunca.
    pub limite: u32,
    /// Pitido al guardar.
    pub sonido: bool,
    /// Abrir directamente en la bandeja.
    pub oculto: bool,
    /// Nombre que ven los compañeros de escuadra.
    pub apodo: String,
    /// Comprimir con el procesador. Solo por argumento; no se guarda.
    pub cpu: bool,
    /// Primera vez que se abre: hay que elegir los ajustes. No se guarda.
    pub estreno: bool,
}

#[derive(Default)]
pub struct Modo {
    pub oculto: bool,
    pub prueba: Option<u32>,
    /// Cierra la copia abierta. Lo usan el instalador y el desinstalador.
    pub salir: bool,
    /// Entra en esta escuadra al abrir.
    pub escuadra: Option<String>,
    /// Para probar dos copias en un mismo PC: red interna, segunda copia y reloj cambiado.
    pub doble: bool,
    /// Ventanas aparte: así su memoria se libera al cerrarlas.
    pub recortar: Option<PathBuf>,
    pub unir: Option<Vec<PathBuf>>,
    pub galeria: bool,
    pub desfase_ms: i64,
}

pub fn carpeta_datos() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Instante"))
}

fn archivo() -> Option<PathBuf> {
    carpeta_datos().map(|d| d.join("ajustes.txt"))
}

impl Config {
    fn de_fabrica() -> Config {
        let usuario = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Config {
            segundos: 30,
            fps: 60,
            alto: 1080,
            mbps: 8,
            tecla: Tecla::f(8),
            tecla_marca: None,
            avisar_version: true,
            carpeta: usuario.join("Videos").join("Instante"),
            audio: true,
            solo_audio_juego: false,
            sonido: true,
            oculto: false,
            micro: false,
            mezclar_voz: true,
            vol_juego: 100,
            vol_micro: 100,
            juego: false,
            solo_ventana: false,
            cursor: true,
            por_juego: true,
            post_segundos: 2,
            auto_kills: 0,
            pre_kill: 8,
            auto_limpiar: false,
            tema: 0,
            amigo_ip: String::new(),
            juegos: vec![],
            aviso: true,
            mando: 0,
            pantalla: String::new(),
            limite: 25,
            estreno: false,
            cpu: false,
            apodo: "Jugador".into(),
        }
    }

    /// Aplica un valor si es válido. Lo usan el archivo de ajustes y los argumentos.
    fn poner(&mut self, clave: &str, v: &str) -> Result<(), String> {
        let numero = |min: u32, max: u32| {
            v.trim_start_matches(['F', 'f'])
                .parse::<u32>()
                .ok()
                .filter(|n| (min..=max).contains(n))
                .ok_or(format!("{clave} debe estar entre {min} y {max}"))
        };
        match clave {
            "segundos" => self.segundos = numero(5, 300)?,
            "fps" => self.fps = numero(15, 120)?,
            "alto" => self.alto = numero(360, 2160)?,
            "mbps" => self.mbps = numero(1, 50)?,
            "tecla" => self.tecla = Tecla::leer(v).ok_or("Esa tecla no sirve para guardar")?,
            "tecla_marca" => {
                self.tecla_marca = match v {
                    "" | "0" => None,
                    v => Some(Tecla::leer(v).ok_or("Esa tecla no sirve para marcar")?),
                }
            }
            "avisar_version" => self.avisar_version = v != "0",
            "micro" => self.micro = v != "0",
            "solo_audio_juego" => self.solo_audio_juego = v != "0",
            "mezclar_voz" => self.mezclar_voz = v != "0",
            "vol_juego" => self.vol_juego = numero(10, 150)?,
            "vol_micro" => self.vol_micro = numero(10, 200)?,
            "juego" => self.juego = v != "0",
            "solo_ventana" => self.solo_ventana = v != "0",
            "cursor" => self.cursor = v != "0",
            "por_juego" => self.por_juego = v != "0",
            "post_segundos" => self.post_segundos = numero(0, 10)?,
            "auto_kills" | "autokills" => self.auto_kills = numero(0, 2)?,
            "pre_kill" => self.pre_kill = numero(3, 25)?,
            "auto_limpiar" => self.auto_limpiar = v != "0",
            "tema" => self.tema = numero(0, 3)?,
            "amigo" | "amigo_ip" => self.amigo_ip = v.trim().into(),
            "juegos" => {
                self.juegos = v.split('|').filter(|x| !x.is_empty()).map(str::to_lowercase).collect()
            }
            "aviso" => self.aviso = v != "0",
            "mando" => self.mando = numero(0, 2)?,
            "pantalla" => self.pantalla = v.into(),
            "limite" => self.limite = numero(0, 10_000)?,
            "carpeta" if !v.is_empty() => self.carpeta = v.into(),
            "apodo" => self.apodo = limpiar_nombre(v),
            "audio" => self.audio = v != "0",
            "sonido" => self.sonido = v != "0",
            "oculto" => self.oculto = v != "0",
            _ => return Err(format!("Opción desconocida: {clave}")),
        }
        Ok(())
    }

    pub fn cargar() -> Config {
        let mut c = Config::de_fabrica();
        match archivo().and_then(|a| std::fs::read_to_string(a).ok()) {
            Some(texto) => {
                for (k, v) in texto.lines().filter_map(|l| l.split_once('=')) {
                    let _ = c.poner(k, v);
                }
            }
            None => c.estreno = true,
        }
        c
    }

    pub fn guardar(&self) {
        let Some(ruta) = archivo() else { return };
        if let Some(carpeta) = ruta.parent() {
            let _ = std::fs::create_dir_all(carpeta);
        }
        let _ = std::fs::write(
            ruta,
            format!(
                "segundos={}\nfps={}\nalto={}\nmbps={}\ntecla={}\ncarpeta={}\naudio={}\nsonido={}\noculto={}\napodo={}\n\
                 micro={}\njuego={}\njuegos={}\naviso={}\nmando={}\npantalla={}\nlimite={}\n\
                 solo_audio_juego={}\nmezclar_voz={}\nvol_juego={}\nvol_micro={}\nsolo_ventana={}\ncursor={}\n\
                 por_juego={}\npost_segundos={}\nauto_kills={}\npre_kill={}\nauto_limpiar={}\ntema={}\namigo_ip={}\n\
                 tecla_marca={}\navisar_version={}\n",
                self.segundos,
                self.fps,
                self.alto,
                self.mbps,
                self.tecla,
                self.carpeta.display(),
                self.audio as u8,
                self.sonido as u8,
                self.oculto as u8,
                self.apodo,
                self.micro as u8,
                self.juego as u8,
                self.juegos.join("|"),
                self.aviso as u8,
                self.mando,
                self.pantalla,
                self.limite,
                self.solo_audio_juego as u8,
                self.mezclar_voz as u8,
                self.vol_juego,
                self.vol_micro,
                self.solo_ventana as u8,
                self.cursor as u8,
                self.por_juego as u8,
                self.post_segundos,
                self.auto_kills,
                self.pre_kill,
                self.auto_limpiar as u8,
                self.tema,
                self.amigo_ip,
                self.tecla_marca.map(|t| t.to_string()).unwrap_or_default(),
                self.avisar_version as u8
            ),
        );
    }

    pub fn argumentos(&mut self) -> Result<Modo, String> {
        let mut modo = Modo::default();
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--ligero" => {
                    (self.alto, self.fps, self.mbps) = (720, 30, 4);
                    self.estreno = false;
                }
                "--recortar" => modo.recortar = Some(args.next().unwrap_or_default().into()),
                "--unir" => modo.unir = Some(args.by_ref().map(PathBuf::from).collect()),
                "--galeria" => modo.galeria = true,
                "--oculto" => modo.oculto = true,
                "--doble" => modo.doble = true,
                "--salir" => modo.salir = true,
                "--cpu" => self.cpu = true,
                "--ayuda" | "--help" => return Err(AYUDA.into()),
                _ => {
                    let v = args.next().ok_or(format!("Falta el valor de {a}\n\n{AYUDA}"))?;
                    if a == "--escuadra" {
                        modo.escuadra = Some(v);
                    } else if a == "--desfase" {
                        modo.desfase_ms = v.parse().map_err(|_| "--desfase va en milisegundos")?;
                    } else if a == "--prueba" {
                        modo.prueba = v.parse().ok().filter(|n| (2..=300).contains(n));
                        if modo.prueba.is_none() {
                            return Err("--prueba debe estar entre 2 y 300".into());
                        }
                    } else {
                        self.poner(a.trim_start_matches("--"), &v)?;
                        if ["--alto", "--fps", "--mbps"].contains(&a.as_str()) {
                            self.estreno = false;
                        }
                    }
                }
            }
        }
        Ok(modo)
    }
}
