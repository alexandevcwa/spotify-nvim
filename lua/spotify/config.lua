local M = {}

---@class SpotifyConfig
M.defaults = {
  --- Tu Spotify Client ID del Developer Dashboard (o usa la variable de entorno SPOTIFY_CLIENT_ID)
  client_id = nil,
  --- Puerto loopback local para http://127.0.0.1:<port>/callback (reglas OAuth PKCE 2026)
  callback_port = 8888,
  --- Ruta explícita al binario spotify-nvimd (se autodetecta en target/release/spotify-nvimd)
  binary = nil,
  --- Ruta explícita al Unix Domain Socket (se autodetecta en $XDG_RUNTIME_DIR/spotify-nvim.sock)
  socket_path = nil,
  --- Mostrar notificación elegante al cambiar de canción
  notify_on_track_change = true,
  --- Configuración del componente en la parte inferior derecha (Lualine)
  statusline = {
    icon = "󰓇",
    play_icon = "",
    pause_icon = "",
    liked_icon = "",
    podcast_icon = "",
    max_length = 42,
    show_progress = true,
    show_when_idle = false,
  },
  --- Configuración del Floating Player Dashboard (<leader>mm)
  dashboard = {
    width = 98,
    height = 28,
    art_cols = 22,
    art_rows = 10,
    border = "rounded",
    --- Si es true y tu terminal soporta protocolo Kitty (Ghostty/Kitty/WezTerm), usa Snacks.image
    use_snacks_image = false,
  },
}

M.options = vim.deepcopy(M.defaults)

function M.plugin_root()
  local src = debug.getinfo(1, "S").source:sub(2)
  -- src = <root>/lua/spotify/config.lua -> subir 3 niveles
  return vim.fn.fnamemodify(src, ":p:h:h:h")
end

function M.resolve_binary()
  if M.options.binary and M.options.binary ~= "" then
    return vim.fn.expand(M.options.binary)
  end
  local root = M.plugin_root()
  local release_bin = root .. "/target/release/spotify-nvimd"
  if vim.uv.fs_stat(release_bin) then
    return release_bin
  end
  local debug_bin = root .. "/target/debug/spotify-nvimd"
  if vim.uv.fs_stat(debug_bin) then
    return debug_bin
  end
  local path_bin = vim.fn.exepath("spotify-nvimd")
  if path_bin ~= "" then
    return path_bin
  end
  return release_bin
end

function M.resolve_socket_path()
  if M.options.socket_path and M.options.socket_path ~= "" then
    return vim.fn.expand(M.options.socket_path)
  end
  if vim.env.SPOTIFY_NVIM_SOCKET and vim.env.SPOTIFY_NVIM_SOCKET ~= "" then
    return vim.env.SPOTIFY_NVIM_SOCKET
  end
  if vim.env.XDG_RUNTIME_DIR and vim.env.XDG_RUNTIME_DIR ~= "" then
    return vim.env.XDG_RUNTIME_DIR .. "/spotify-nvim.sock"
  end
  local uid = vim.uv.getuid and vim.uv.getuid() or 1000
  return string.format("/tmp/spotify-nvim-%d.sock", uid)
end

function M.setup(opts)
  M.options = vim.tbl_deep_extend("force", vim.deepcopy(M.defaults), opts or {})
  if (not M.options.client_id or M.options.client_id == "") and vim.env.SPOTIFY_CLIENT_ID then
    M.options.client_id = vim.env.SPOTIFY_CLIENT_ID
  end
end

return M
