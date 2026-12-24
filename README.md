# Instante

Grabador de repeticiones instantáneas ligero en **Rust puro + Win32 / Direct3D 11** para Windows. Guarda los últimos segundos de tu partida al pulsar **F8** o automáticamente al conseguir **kills / fin de ronda** en Valorant, CS2 y otros shooters.

> **Descarga directa:** Ve a [Releases](https://github.com/BenjaminAGM/instante/releases/latest) y descarga **`Instalar-Instante.exe`**.

> **¿Vienes de la 0.3.0?** Actualiza: la auto-limpieza podía borrar otros `.mp4` de la carpeta elegida. Además, toda la escuadra debe usar la 0.4.0.

> **Qué sale de tu PC:** la escuadra por Internet usa el servidor público [ntfy.sh](https://ntfy.sh), por el que pasan avisos pequeños y cifrados (AES-256-GCM), nunca video ni sonido. Al entrar en una escuadra o pulsar «Mi IP pública» se consulta tu IP a los servidores STUN de Cloudflare y Google. Al abrirse, Instante pregunta a GitHub si hay una versión nueva; se puede apagar en «Sonido y clips».

## Características principales (v0.4 — Edición Black Clover)

- **Ultra ligero y 100 % nativo:** binario único en Rust sin Electron ni navegadores embebidos. Usa **DXGI Desktop Duplication + Media Foundation (GPU)** en búfer circular en RAM.
- **Interfaz Black Clover:** fondo integrado del grimorio de cinco hojas, selector de fondo personalizado y cuatro temas en vivo (**Asta**, **Yami**, **Yuno** y **Noelle**).
- **Clips automáticos de kills y montaje de fin de ronda (100 % seguro con Riot Vanguard y VAC):**
  - **Cada kill:** guarda un clip individual en cada eliminación (uniendo dobles/triples rápidas).
  - **Juntar ronda:** anota cada kill durante la ronda y, al terminar la ronda, arma un **único `.mp4` sin tiempos muertos** con todas las kills conseguidas, sin recomprimir el video.
  - Usa **Valve Game State Integration (GSI)** oficial en CS2 (`127.0.0.1:47809`, instalable con un clic) y análisis visual pasivo en GPU para Valorant y otros shooters (sin leer memoria ni inyectar DLLs).
- **Escuadra sincronizada (Internet + LAN):**
  - Cuando uno pulsa `F8`, **todos guardan el clip sincronizado** al mismo instante.
  - **Conexión automática por Internet solo con el código de 8 letras** (relé HTTPS puerto 443 cifrado con `AES-256-GCM`, funciona detrás de CGNAT / NAT simétrico sin abrir puertos ni VPN), con prioridad automática a UDP directo si están en la misma red LAN.
  - Incluye **Unir clips** para combinar los ángulos de toda la escuadra en pantalla dividida sincronizada.
- **Marcar momentos:** una tecla guarda el momento sin interrumpirte, y en Galería > «Por revisar» decides después cuáles valen la pena.
- **Discord 10 MB:** comprime el recorte para que quepa en Discord gratis y lo deja copiado.
- **Privacidad y captura:** recorte automático a **Solo ventana del juego**, opción de **Mostrar cursor del ratón**, margen extra *post-clip* (`0–6 s`) y subcarpetas por juego con fecha legible.
- **Sonido listo para Discord:** aislamiento **Solo audio del juego** (WASAPI *Process Loopback*, excluye Spotify/Discord) y **mezcla en vivo de micrófono + juego** con balance de volumen.
- **Galería y Recortador integrados:** ventana **Galería** con miniaturas, **★ Favoritos** protegidos y copia al portapapeles (`Ctrl+V` directo en Discord); recortador con **reproducción en vivo con sonido (`Espacio`)** y aviso del límite de `10 MB` de Discord.

## Compilar desde el código fuente

Requiere Rust en Windows (`x86_64-pc-windows-gnu` o `x86_64-pc-windows-msvc`):

```powershell
cargo build --release
```

Para generar el instalador (`Instalar-Instante.exe`, requiere [Inno Setup 6](https://jrsoftware.org/isdl.php)):

```powershell
powershell -ExecutionPolicy Bypass -File instalador\empaquetar.ps1
```
