local config = require("spotify.config")
local state = require("spotify.state")

local M = {}

function M.check()
  local health = vim.health or require("health")
  health.start("spotify-nvim (Rust Async Daemon + LazyVim)")

  if vim.fn.has("nvim-0.10") == 1 then
    health.ok("Neovim >= 0.10 detectado (" .. tostring(vim.version()) .. ")")
  else
    health.error("Se requiere Neovim >= 0.10 para vim.uv y vim.system")
  end

  local bin = config.resolve_binary()
  local stat = (vim.uv or vim.loop).fs_stat(bin)
  if stat then
    health.ok("Binario Rust compilado encontrado: " .. bin)
  else
    health.error("Binario spotify-nvimd no encontrado en " .. bin, {
      "Ejecuta: cargo build --release --manifest-path " .. config.plugin_root() .. "/Cargo.toml",
    })
  end

  local sock = config.resolve_socket_path()
  if state.connected then
    health.ok("Conectado al daemon IPC por Unix Domain Socket: " .. sock)
  else
    health.warn("Aún no conectado al socket IPC (" .. sock .. ")", {
      "Ejecuta :Spotify o cualquier comando :Spotify* para auto-iniciar el daemon.",
    })
  end

  local snap = state.snapshot
  if snap.has_client_id or (config.options.client_id and config.options.client_id ~= "") then
    health.ok("Spotify Client ID configurado")
  else
    health.warn("Spotify Client ID pendiente de configurar", {
      "Crea tu app en https://developer.spotify.com/dashboard con Redirect URI: http://127.0.0.1:"
        .. tostring(config.options.callback_port or 8888)
        .. "/callback",
      "Agrega client_id = 'TU_CLIENT_ID' en ~/.config/nvim/lua/plugins/spotify.lua o exporta SPOTIFY_CLIENT_ID.",
    })
  end

  if snap.authenticated then
    health.ok("Sesión OAuth 2.0 PKCE autenticada con Spotify")
  else
    health.info("Sesión OAuth pendiente: ejecuta :SpotifyAuth (<leader>ma) para vincular tu cuenta Premium")
  end

  if package.loaded["snacks"] then
    health.ok("Integración con folke/snacks.nvim activa (Snacks.picker)")
  else
    health.info("snacks.nvim no cargado todavía (se usará vim.ui.select como respaldo)")
  end

  if package.loaded["lualine"] then
    health.ok("Integración con lualine.nvim disponible")
  else
    health.info("lualine.nvim no cargado en esta sesión")
  end
end

return M
