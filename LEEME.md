# Instante

Guarda los últimos segundos de tu partida al pulsar **F8** o automáticamente al conseguir **kills / fin de ronda** en Valorant, CS2 y otros shooters.

## Novedades de la 0.4.0

- **Marcar momentos:** elige una tecla en «Sonido y clips». Guarda el momento sin interrumpirte y lo dejas para después en Galería > «Por revisar».
- **Discord 10 MB:** en Recortar, comprime el tramo para que quepa en Discord gratis y lo deja copiado.
- **Escuadra cifrada:** ya no se puede leer tu apodo en el servidor. El margen extra también se aplica en escuadra.
- **Privacidad:** «Solo ventana del juego» comprueba cada imagen antes de grabarla.
- **Galería:** «Borrar» envía el clip a la papelera.
- **CS2:** se configura solo si pulsas «Configurar CS2», y con una clave propia de tu PC.
- **Aviso de versión nueva**, que se puede apagar.

Toda la escuadra debe usar la 0.4.0.

## Correcciones importantes desde la 0.3.0

- **Auto-limpieza:** solo borra clips con los nombres que pone Instante. Antes podía borrar otros `.mp4` de la carpeta elegida.
- **CS2:** se corrige la lectura de las kills y del fin de ronda.
- **Voz:** ya no se corta al mezclarla, ni se pierde con el PC en silencio o con el sonido del PC apagado.
- **Escuadra por Internet:** gasta muchos menos mensajes y avisa si algo falla.

**Qué sale de tu PC:** la escuadra por Internet usa el servidor público [ntfy.sh](https://ntfy.sh), por el que pasan avisos pequeños y cifrados (AES-256-GCM), nunca video ni sonido. Al entrar en una escuadra o pulsar «Mi IP pública» se consulta tu IP a los servidores STUN de Cloudflare y Google. Al abrirse, Instante pregunta a GitHub si hay una versión nueva; se puede apagar en «Sonido y clips».

## Novedades de la 0.3 (Edición Black Clover)

- **Cuatro pestañas y temas Black Clover:** fondo integrado del grimorio de cinco hojas, selector de fondo personalizado y cuatro variantes de color en vivo (**Asta**, **Yami**, **Yuno** y **Noelle**).
- **Clips automáticos de kills y montaje de fin de ronda (100 % seguro con Riot Vanguard y VAC):**
  - **Cada kill:** guarda un clip individual en cada eliminación (uniendo dobles/triples rápidas).
  - **Juntar ronda:** anota el momento de cada kill durante la ronda y, al terminar la ronda, arma un **único `.mp4` sin tiempos muertos** con todas las kills conseguidas, sin recomprimir el video.
  - Usa **Valve Game State Integration (GSI)** oficial en CS2 (`127.0.0.1:47809`, instalable con un clic) y análisis visual pasivo de la textura en GPU para Valorant y otros shooters (sin leer memoria ni tocar el proceso del juego).
- **Privacidad y captura:** opción de **Solo ventana del juego** (recorta al juego y congela la captura si pasas a Discord o al escritorio), interruptor para **Mostrar cursor del ratón**, margen extra *post-clip* (`0–6 s`) y organización en **subcarpetas por juego con fecha legible**.
- **Sonido listo para Discord:** aislamiento **Solo audio del juego** (WASAPI *Process Loopback*, excluyendo Spotify y llamadas de Discord) y **mezcla directa de micrófono + juego** en la pista principal con balance de volumen.
- **Galería y Recortador mejorado:** nueva ventana **Galería** con miniatura, filtro de **★ Favoritos** (protegidos frente a auto-limpieza) y copia directa al portapapeles para pegar con `Ctrl+V` en Discord; recortador con **reproducción en vivo con sonido (`Espacio`)** y aviso de límite de `10 MB` para Discord.
- **Escuadra en LAN y por Internet:** conexión automática por Internet solo con el código de 8 letras (relé HTTPS puerto 443 cifrado con `AES-256-GCM`, atraviesa CGNAT/NAT simétrico sin abrir puertos ni VPN) más LAN UDP directa y opción manual por IP/STUN.

## Compilar

```powershell
cargo build --release
```

Para crear el instalador (necesita [Inno Setup 6](https://jrsoftware.org/isdl.php)):

```powershell
powershell -ExecutionPolicy Bypass -File instalador\empaquetar.ps1
```
