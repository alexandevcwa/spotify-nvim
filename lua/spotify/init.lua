local config = require("spotify.config")
local highlights = require("spotify.highlights")
local ipc = require("spotify.ipc")
local state = require("spotify.state")
local statusline = require("spotify.statusline")

local M = {}

local initialized = false

local function register_events()
  ipc.on_event("track.changed", function(trk)
    if config.options.notify_on_track_change and trk and trk.name then
      vim.notify(
        string.format("%s — %s\n💿 %s", trk.name or "", trk.artist or "", trk.album or ""),
        vim.log.levels.INFO,
        { title = "󰓇 Reproduciendo en Spotify" }
      )
    end
  end)

  ipc.on_event("auth.completed", function()
    vim.notify("¡Cuenta de Spotify vinculada exitosamente con Neovim!", vim.log.levels.INFO, {
      title = "󰓇 Spotify OAuth PKCE",
    })
  end)

  ipc.on_event("auth.error", function(err)
    vim.notify("Error en autenticación OAuth: " .. ((err and err.message) or "desconocido"), vim.log.levels.ERROR, {
      title = "󰓇 Spotify OAuth",
    })
  end)
end

local function register_commands()
  vim.api.nvim_create_user_command("Spotify", function()
    require("spotify.ui.dashboard").toggle()
  end, { desc = "Abrir / cerrar Spotify Floating Player Dashboard" })

  vim.api.nvim_create_user_command("SpotifyAuth", function()
    M.authenticate()
  end, { desc = "Iniciar sesión en Spotify vía OAuth 2.0 PKCE (127.0.0.1)" })

  vim.api.nvim_create_user_command("SpotifyLogout", function()
    ipc.request("auth.logout", {}, function(err)
      if not err then
        vim.notify("󰓇 Sesión de Spotify cerrada.", vim.log.levels.INFO)
      end
    end)
  end, { desc = "Cerrar sesión OAuth de Spotify" })

  vim.api.nvim_create_user_command("SpotifyPlayPause", function()
    M.play_pause()
  end, { desc = "Alternar Play / Pause en Spotify" })

  vim.api.nvim_create_user_command("SpotifyNext", function()
    M.next_track()
  end, { desc = "Siguiente canción en Spotify" })

  vim.api.nvim_create_user_command("SpotifyPrev", function()
    M.prev_track()
  end, { desc = "Canción anterior en Spotify" })

  vim.api.nvim_create_user_command("SpotifyLike", function()
    M.toggle_like()
  end, { desc = "Guardar / quitar canción actual de Favoritos (Liked Songs)" })

  vim.api.nvim_create_user_command("SpotifyShuffle", function()
    M.toggle_shuffle()
  end, { desc = "Alternar modo aleatorio (Shuffle)" })

  vim.api.nvim_create_user_command("SpotifyRepeat", function()
    M.cycle_repeat()
  end, { desc = "Ciclar modo repetición (off -> context -> track)" })

  vim.api.nvim_create_user_command("SpotifyVol", function(cmd_opts)
    local arg = vim.trim(cmd_opts.args or "")
    local n = tonumber(arg)
    if not n then
      vim.notify("Uso: :SpotifyVol +5 | -5 | 80", vim.log.levels.WARN)
      return
    end
    if arg:sub(1, 1) == "+" or arg:sub(1, 1) == "-" then
      M.volume_delta(n)
    else
      ipc.request("player.volume", { volume_percent = math.max(0, math.min(100, n)) })
    end
  end, { nargs = 1, desc = "Ajustar volumen de Spotify (+5, -5, o valor 0-100)" })

  vim.api.nvim_create_user_command("SpotifySeek", function(cmd_opts)
    local arg = vim.trim(cmd_opts.args or "")
    local secs = tonumber(arg)
    if not secs then
      vim.notify("Uso: :SpotifySeek +10 | -10 | 60", vim.log.levels.WARN)
      return
    end
    if arg:sub(1, 1) == "+" or arg:sub(1, 1) == "-" then
      M.seek_relative(secs * 1000)
    else
      ipc.request("player.seek", { position_ms = math.max(0, secs * 1000) })
    end
  end, { nargs = 1, desc = "Adelantar / retroceder en la canción actual (segundos)" })

  vim.api.nvim_create_user_command("SpotifySearch", function(cmd_opts)
    require("spotify.ui.picker").search(cmd_opts.args)
  end, { nargs = "*", desc = "Buscar música, álbumes o playlists en Spotify" })

  vim.api.nvim_create_user_command("SpotifyPlaylists", function()
    require("spotify.ui.picker").playlists()
  end, { desc = "Explorar tus Playlists de Spotify" })

  vim.api.nvim_create_user_command("SpotifyLiked", function()
    require("spotify.ui.picker").liked()
  end, { desc = "Explorar tus Canciones Favoritas" })

  vim.api.nvim_create_user_command("SpotifyQueue", function()
    require("spotify.ui.picker").queue()
  end, { desc = "Ver cola de reproducción de Spotify" })

  vim.api.nvim_create_user_command("SpotifyTop", function(cmd_opts)
    local range = vim.trim(cmd_opts.args or "")
    require("spotify.ui.picker").top(range ~= "" and range or "short_term")
  end, { nargs = "?", desc = "Ver tus Top Tracks en Spotify (short_term|medium_term|long_term)" })

  vim.api.nvim_create_user_command("SpotifyDevices", function()
    require("spotify.ui.picker").devices()
  end, { desc = "Cambiar dispositivo activo con Spotify Connect" })
end

-- ---------------------------------------------------------------------------
-- Public API
-- ---------------------------------------------------------------------------

function M.setup(opts)
  config.setup(opts)
  highlights.setup()

  if not initialized then
    initialized = true
    vim.api.nvim_create_autocmd("ColorScheme", {
      group = vim.api.nvim_create_augroup("SpotifyNvimHighlights", { clear = true }),
      callback = highlights.setup,
    })
    vim.api.nvim_create_autocmd("VimLeavePre", {
      group = vim.api.nvim_create_augroup("SpotifyNvimCleanup", { clear = true }),
      callback = function()
        ipc.disconnect()
      end,
    })
    register_events()
    register_commands()
  end

  ipc.connect()
end

function M.lualine_component()
  return statusline.lualine_component()
end

function M.status()
  return statusline.get()
end

function M.authenticate()
  local function launch_login()
    ipc.request("auth.login", { open_browser = true }, function(err, res)
      if err then
        vim.notify("󰓇 " .. err, vim.log.levels.ERROR)
        return
      end
      if res and res.authorize_url then
        vim.fn.setreg("+", res.authorize_url)
        vim.notify(
          "Se abrió tu navegador para autorizar Spotify (URL copiada al portapapeles '+'):\n" .. res.authorize_url,
          vim.log.levels.INFO,
          { title = "󰓇 Spotify OAuth PKCE (127.0.0.1)" }
        )
      end
    end)
  end

  if (not config.options.client_id or config.options.client_id == "") and not state.snapshot.has_client_id then
    vim.ui.input({ prompt = "󰓇 Ingresa tu Spotify Client ID (se guardará automáticamente): " }, function(cid)
      if not cid or vim.trim(cid) == "" then
        return
      end
      config.options.client_id = vim.trim(cid)
      ipc.request("config.set", {
        client_id = config.options.client_id,
        callback_port = config.options.callback_port,
      }, function(err)
        if err then
          vim.notify("󰓇 Error guardando Client ID: " .. err, vim.log.levels.ERROR)
          return
        end
        launch_login()
      end)
    end)
    return
  end

  launch_login()
end

function M.play_pause()
  ipc.request("player.play_pause", {}, function(err)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    end
  end)
end

function M.next_track()
  ipc.request("player.next", {}, function(err)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    end
  end)
end

function M.prev_track()
  ipc.request("player.prev", {}, function(err)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    end
  end)
end

function M.seek_relative(delta_ms)
  ipc.request("player.seek", { delta_ms = delta_ms }, function(err)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    end
  end)
end

function M.volume_delta(delta)
  ipc.request("player.volume", { delta = delta }, function(err)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    end
  end)
end

function M.toggle_shuffle()
  ipc.request("player.shuffle", {}, function(err, snap)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    elseif snap then
      vim.notify("󰓇 Shuffle: " .. (snap.shuffle_state and "Activado" or "Desactivado"), vim.log.levels.INFO)
    end
  end)
end

function M.cycle_repeat()
  ipc.request("player.repeat", {}, function(err, snap)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    elseif snap then
      vim.notify("󰓇 Repeat: " .. tostring(snap.repeat_state), vim.log.levels.INFO)
    end
  end)
end

function M.toggle_like(track_id)
  ipc.request("library.toggle_like", { track_id = track_id }, function(err, res)
    if err then
      vim.notify("󰓇 " .. err, vim.log.levels.WARN)
    elseif res then
      local msg = res.is_liked and " Añadida a tus Canciones Favoritas" or "♡ Quitada de Canciones Favoritas"
      vim.notify(msg, vim.log.levels.INFO, { title = "󰓇 Spotify" })
    end
  end)
end

return M
