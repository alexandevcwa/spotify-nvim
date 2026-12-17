# 󰓇 spotify-nvim (Rust Async Daemon + LazyVim UI)

Integración ultra-eficiente de **Spotify Web API (especificación 2026)** para **Neovim (`>= 0.10`)** y **LazyVim**, construida con un motor asíncrono en **Rust (`tokio` + Unix Domain Socket)** y una interfaz nativa en Lua (`lualine.nvim`, **Floating Player Dashboard** con carátula TrueColor ANSI / `Snacks.image` y buscador en **`Snacks.picker`**).

---

## ✨ Características Principales

* **0.00 ms de bloqueo en Neovim:** El componente en la esquina inferior derecha (`lualine_x`) lee directamente de memoria RAM alimentada por notificaciones *push* (`NDJSON-RPC 2.0`) sobre un Unix Domain Socket.
* **Multi-instancia sin errores `429`:** Todas tus ventanas/paneles de `nvim` comparten un único daemon ligero (`spotify-nvimd`), con interpolación local de progreso de 1 segundo sin saturar la red.
* **100% compatible con las reglas 2026 de Spotify:**
  * Autenticación **OAuth 2.0 Authorization Code + PKCE (`S256`)** sin `Client Secret`.
  * Callback estricto sobre IP loopback literal `http://127.0.0.1:8888/callback` (cumpliendo la prohibición de `localhost`).
  * Paginación segura `limit <= 10` en `/v1/search` y creación de listas con `POST /v1/me/playlists`.
* **Portadas TrueColor 24-bit renderizadas en Rust:** Medios bloques Unicode (`▀`) renderizados en un buffer virtual `nvim_open_term` (o píxeles nativos con `Snacks.image`).

---

## 🚀 Configuración Rápida con tu Cuenta de Spotify (60 segundos)

1. Abre [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) e inicia sesión con tu cuenta **Spotify Premium**.
2. Haz clic en **Create App**:
   * **App name:** `spotify-nvim`
   * **Redirect URIs:** `http://127.0.0.1:8888/callback` *(¡Importante! Usa `127.0.0.1`, nunca `localhost`)*.
   * Marca **Web API** y guarda.
3. En la pestaña **User Management** de tu app en el dashboard, asegúrate de que tu correo de Spotify esté autorizado.
4. Copia tu **Client ID** en Settings.
5. Abre `nvim` y presiona **`<Space> m a`** (o ejecuta `:SpotifyAuth`):
   * Si aún no configuraste `client_id`, Neovim te lo pedirá una sola vez y lo guardará automáticamente en `~/.config/spotify-nvim/config.toml`.
   * Se abrirá tu navegador para autorizar tu cuenta y, al aceptar, verás de inmediato tu canción actual en la **parte inferior derecha** de LazyVim.

---

## ⌨️ Atajos en LazyVim (`<Space> m` -> `+music/spotify`)

| Atajo | Comando | Acción |
| :--- | :--- | :--- |
| `<Space> m m` | `:Spotify` | Abrir / cerrar el **Floating Player Dashboard** |
| `<Space> m <Space>` | `:SpotifyPlayPause` | Alternar **Play / Pause** |
| `<Space> m n` / `p` | `:SpotifyNext` / `Prev` | Siguiente / anterior canción |
| `<Space> m l` | `:SpotifyLike` | Guardar / quitar de **Canciones Favoritas (``)** |
| `<Space> m s` | `:SpotifySearch` | Buscar canciones, álbumes, playlists o podcasts (`Snacks.picker`) |
| `<Space> m P` | `:SpotifyPlaylists` | Explorar tus **Playlists** |
| `<Space> m q` | `:SpotifyQueue` | Ver **Cola de reproducción** |
| `<Space> m f` | `:SpotifyLiked` | Buscar en tus **Canciones Favoritas** |
| `<Space> m t` | `:SpotifyTop` | Ver tus **Top Tracks** |
| `<Space> m d` | `:SpotifyDevices` | Cambiar dispositivo activo (**Spotify Connect**) |
| `<Space> m +` / `-` | `:SpotifyVol +5` / `-5` | Subir / bajar volumen `5%` |
| `<Space> m >` / `<` | `:SpotifySeek +10` / `-10` | Adelantar / retroceder `10s` |
| `<Space> m S` | `:SpotifyShuffle` | Alternar modo aleatorio (*Shuffle*) |
| `<Space> m r` | `:SpotifyRepeat` | Ciclar repetición (`off` ➔ `context` ➔ `track`) |
| `<Space> m a` | `:SpotifyAuth` | Autenticar cuenta vía OAuth PKCE |

### Controles dentro del Floating Dashboard (`<Space> m m`)
* `Space`: Play / Pause
* `n` / `p`: Siguiente / Anterior
* `h` / `l` (o flechas `←`/`→`): Retroceder / Adelantar `10s`
* `+` / `-`: Volumen `±5%`
* `s` / `r` / `L`: Shuffle / Repeat / Like (``)
* `1`..`5` (o `Tab` / `Shift+Tab`): Cambiar pestaña (`Cola`, `Playlists`, `Favoritos`, `Top/Recientes`, `Dispositivos`)
* `t`: Cambiar periodo en pestaña 4 (`Top 4 Semanas` ➔ `Top 6 Meses` ➔ `Top Histórico` ➔ `Recientes`)
* `Enter`: Reproducir pista/playlist seleccionada o activar dispositivo Connect
* `o` / `Backspace`: Entrar a ver las pistas de una Playlist / regresar a la lista de Playlists
* `Q`: Añadir pista seleccionada a la cola
* `a` / `c` / `d`: Añadir a Playlist / Crear nueva Playlist / Quitar de Playlist
* `/` / `R`: Abrir buscador `Snacks.picker` / Refrescar datos
* `?` (o `g?`): Abrir la **Guía Completa de Atajos** dentro del reproductor
* `q` o `Esc`: Cerrar Dashboard

---

## 🛠️ Diagnóstico y Uso desde Terminal / Waybar

Dentro de Neovim puedes verificar toda la instalación ejecutando:
```vim
:checkhealth spotify
```

También puedes controlar el mismo daemon desde tu terminal o gestor de ventanas (Hyprland/i3/Waybar/tmux):
```bash
~/Projects/Proyectos-Personales/spotify-nvim/target/release/spotify-nvimd status
~/Projects/Proyectos-Personales/spotify-nvim/target/release/spotify-nvimd play-pause
~/Projects/Proyectos-Personales/spotify-nvim/target/release/spotify-nvimd next
~/Projects/Proyectos-Personales/spotify-nvim/target/release/spotify-nvimd like
```
