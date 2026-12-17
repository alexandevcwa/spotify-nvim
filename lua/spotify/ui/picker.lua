local ipc = require("spotify.ipc")
local state = require("spotify.state")

local M = {}

local function has_snacks_picker()
  local ok, Snacks = pcall(require, "snacks")
  return ok and Snacks and Snacks.picker ~= nil
end

local function open_picker(opts)
  if has_snacks_picker() then
    local Snacks = require("snacks")
    Snacks.picker.pick({
      title = opts.title,
      items = opts.items,
      format = "text",
      preview = function(ctx)
        if not ctx or not ctx.item then
          return
        end
        local lines = ctx.item.preview_lines or { ctx.item.text or "" }
        ctx.preview:reset()
        ctx.preview:set_lines(lines)
      end,
      confirm = function(picker, item)
        picker:close()
        if item and opts.on_confirm then
          opts.on_confirm(item)
        end
      end,
      actions = {
        enqueue_item = function(_picker, item)
          if item and item.uri and item.kind == "track" then
            ipc.request("queue.add", { uri = item.uri }, function(err)
              if not err then
                vim.notify("󰲸 Encolada: " .. (item.name or ""), vim.log.levels.INFO)
              end
            end)
          end
        end,
        like_item = function(_picker, item)
          if item and item.track_id then
            ipc.request("library.toggle_like", { track_id = item.track_id }, function(err, res)
              if not err and res then
                local msg = res.is_liked and " Guardada en Favoritos: " or "♡ Eliminada de Favoritos: "
                vim.notify(msg .. (item.name or ""), vim.log.levels.INFO)
              end
            end)
          end
        end,
        add_playlist_item = function(picker, item)
          if item and item.uri and item.kind == "track" then
            picker:close()
            M.add_track_to_playlist(item.uri, item.name)
          end
        end,
        drill_playlist = function(picker, item)
          if item and item.kind == "playlist" and item.playlist_id then
            picker:close()
            M.playlist_tracks(item.playlist_id, item.name, item.uri)
          end
        end,
      },
      win = {
        input = {
          keys = {
            ["<C-q>"] = { "enqueue_item", mode = { "i", "n" }, desc = "Añadir a la cola" },
            ["<C-l>"] = { "like_item", mode = { "i", "n" }, desc = "Like / Unlike" },
            ["<C-a>"] = { "add_playlist_item", mode = { "i", "n" }, desc = "Añadir a Playlist" },
            ["<C-o>"] = { "drill_playlist", mode = { "i", "n" }, desc = "Ver pistas de Playlist" },
          },
        },
      },
    })
    return
  end

  -- Fallback nativo con vim.ui.select si Snacks no estuviera activo
  vim.ui.select(opts.items, {
    prompt = opts.title,
    format_item = function(it)
      return it.text
    end,
  }, function(choice)
    if choice and opts.on_confirm then
      opts.on_confirm(choice)
    end
  end)
end

local function collect_track_uris(items, chosen_idx, chosen_uri)
  local uris = {}
  local pos = 0
  for idx, it in ipairs(items or {}) do
    if it.kind == "track" and it.uri and it.uri ~= "" then
      table.insert(uris, it.uri)
      if idx == chosen_idx or (pos == 0 and it.uri == chosen_uri) then
        pos = #uris - 1
      end
    end
  end
  return uris, pos
end

local function track_to_picker_item(idx, trk, playlist_uri)
  local dur = state.format_ms(trk.duration_ms or 0)
  local badge = trk.is_episode and " Podcast" or "🎵 Track"
  return {
    idx = idx,
    kind = "track",
    name = trk.name,
    uri = trk.uri,
    track_id = trk.id,
    album_uri = trk.album_uri,
    playlist_uri = playlist_uri,
    text = string.format("[%s] %s — %s (%s)", dur, trk.name or "", trk.artist or "", trk.album or ""),
    preview_lines = {
      "󰓇  " .. badge,
      "────────────────────────────────────────",
      "Título:   " .. (trk.name or ""),
      "Artista:  " .. (trk.artist or ""),
      "Álbum:    " .. (trk.album or ""),
      "Duración: " .. dur,
      "URI:      " .. (trk.uri or ""),
      "",
      "Atajos rápidos en el Picker:",
      "  <CR>   Reproducir ahora",
      "  <C-q>  Añadir a la cola (Queue)",
      "  <C-l>  Guardar / quitar de Favoritos ()",
      "  <C-a>  Añadir a una de tus Playlists",
    },
  }
end

function M.search(initial_query)
  local function execute_query(q)
    if not q or vim.trim(q) == "" then
      return
    end
    ipc.request("search.query", {
      query = q,
      types = "track,album,playlist,episode",
      limit = 10,
    }, function(err, res)
      if err then
        vim.notify("󰓇 Error buscando en Spotify: " .. err, vim.log.levels.ERROR)
        return
      end
      local items = {}
      for _, t in ipairs(res.tracks or {}) do
        table.insert(items, track_to_picker_item(#items + 1, t))
      end
      for _, alb in ipairs(res.albums or {}) do
        table.insert(items, {
          idx = #items + 1,
          kind = "album",
          name = alb.name,
          uri = alb.uri,
          text = string.format("[💿 Álbum] %s — %s (%d pistas)", alb.name or "", alb.artist or "", alb.total_tracks or 0),
          preview_lines = {
            "💿  Álbum en Spotify",
            "────────────────────────────────────────",
            "Nombre:      " .. (alb.name or ""),
            "Artista:     " .. (alb.artist or ""),
            "Lanzamiento: " .. (alb.release_date or ""),
            "Canciones:   " .. tostring(alb.total_tracks or 0),
            "URI:         " .. (alb.uri or ""),
            "",
            "<CR> Reproducir álbum completo",
          },
        })
      end
      for _, pl in ipairs(res.playlists or {}) do
        table.insert(items, {
          idx = #items + 1,
          kind = "playlist",
          playlist_id = pl.id,
          name = pl.name,
          uri = pl.uri,
          text = string.format("[󰓇 Playlist] %s — por %s (%d pistas)", pl.name or "", pl.owner or "", pl.total_tracks or 0),
          preview_lines = {
            "󰓇  Playlist",
            "────────────────────────────────────────",
            "Nombre:    " .. (pl.name or ""),
            "Autor:     " .. (pl.owner or ""),
            "Canciones: " .. tostring(pl.total_tracks or 0),
            "Detalle:   " .. (pl.description or ""),
            "",
            "<CR>  Reproducir Playlist",
            "<C-o> Explorar canciones dentro de la Playlist",
          },
        })
      end
      for _, ep in ipairs(res.episodes or {}) do
        table.insert(items, track_to_picker_item(#items + 1, ep))
      end

      if #items == 0 then
        vim.notify("󰓇 Sin resultados para '" .. q .. "'", vim.log.levels.WARN)
        return
      end

      open_picker({
        title = "󰓇 Spotify Search: " .. q,
        items = items,
        on_confirm = function(choice)
          if choice.kind == "track" then
            if choice.album_uri and choice.album_uri ~= "" then
              ipc.request("player.play", {
                context_uri = choice.album_uri,
                offset_uri = choice.uri,
              })
            else
              ipc.request("player.play", { uris = { choice.uri } })
            end
          elseif choice.uri then
            ipc.request("player.play", { context_uri = choice.uri })
          end
        end,
      })
    end)
  end

  if initial_query and vim.trim(initial_query) ~= "" then
    execute_query(initial_query)
    return
  end

  vim.ui.input({ prompt = "󰓇 Buscar en Spotify (canción, artista, álbum, playlist): " }, function(input)
    if input and vim.trim(input) ~= "" then
      execute_query(input)
    end
  end)
end

function M.playlists()
  ipc.request("playlists.list", { limit = 50 }, function(err, list)
    if err then
      vim.notify("󰓇 Error cargando playlists: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    for idx, pl in ipairs(list or {}) do
      table.insert(items, {
        idx = idx,
        kind = "playlist",
        playlist_id = pl.id,
        name = pl.name,
        uri = pl.uri,
        text = string.format("󰓇 %s  (%d pistas • %s)", pl.name or "", pl.total_tracks or 0, pl.owner or ""),
        preview_lines = {
          "󰓇  Tu Playlist",
          "────────────────────────────────────────",
          "Nombre:    " .. (pl.name or ""),
          "Autor:     " .. (pl.owner or ""),
          "Canciones: " .. tostring(pl.total_tracks or 0),
          "Pública:   " .. (pl.public and "Sí" or "Privada"),
          "Detalle:   " .. (pl.description or ""),
          "",
          "<CR>  Reproducir Playlist completa",
          "<C-o> Ver y elegir canciones individuales",
        },
      })
    end
    open_picker({
      title = "󰓇 Mis Playlists (<CR> Reproducir │ <C-o> Ver pistas)",
      items = items,
      on_confirm = function(choice)
        ipc.request("player.play", { context_uri = choice.uri })
      end,
    })
  end)
end

function M.playlist_tracks(playlist_id, playlist_name, playlist_uri)
  ipc.request("playlists.tracks", { playlist_id = playlist_id, limit = 50 }, function(err, tracks)
    if err then
      vim.notify("󰓇 Error cargando pistas: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    for idx, t in ipairs(tracks or {}) do
      table.insert(items, track_to_picker_item(idx, t, playlist_uri))
    end
    open_picker({
      title = "󰓇 Playlist: " .. (playlist_name or playlist_id),
      items = items,
      on_confirm = function(choice)
        if choice.playlist_uri then
          ipc.request("player.play", {
            context_uri = choice.playlist_uri,
            offset_uri = choice.uri,
          })
        else
          ipc.request("player.play", { uris = { choice.uri } })
        end
      end,
    })
  end)
end

function M.liked()
  ipc.request("library.saved_tracks", { limit = 50 }, function(err, tracks)
    if err then
      vim.notify("󰓇 Error cargando Favoritos: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    for idx, t in ipairs(tracks or {}) do
      table.insert(items, track_to_picker_item(idx, t))
    end
    open_picker({
      title = " Canciones Favoritas (Liked Songs)",
      items = items,
      on_confirm = function(choice)
        local uris, pos = collect_track_uris(items, choice.idx, choice.uri)
        if #uris > 1 then
          ipc.request("player.play", { uris = uris, offset_position = pos })
        else
          ipc.request("player.play", { uris = { choice.uri } })
        end
      end,
    })
  end)
end

function M.queue()
  ipc.request("queue.get", {}, function(err, q)
    if err then
      vim.notify("󰓇 Error cargando cola: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    if q and q.currently_playing then
      local cur = track_to_picker_item(1, q.currently_playing)
      cur.text = "▶ [Reproduciendo] " .. cur.text
      table.insert(items, cur)
    end
    for _, t in ipairs((q and q.queue) or {}) do
      table.insert(items, track_to_picker_item(#items + 1, t))
    end
    open_picker({
      title = "󰲸 Cola de Reproducción (Queue)",
      items = items,
      on_confirm = function(choice)
        local uris, pos = collect_track_uris(items, choice.idx, choice.uri)
        if #uris > 1 then
          ipc.request("player.play", { uris = uris, offset_position = pos })
        else
          ipc.request("player.play", { uris = { choice.uri } })
        end
      end,
    })
  end)
end

function M.top(time_range)
  local range = time_range or "short_term"
  ipc.request("top.tracks", { time_range = range, limit = 40 }, function(err, tracks)
    if err then
      vim.notify("󰓇 Error cargando Top Tracks: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    for idx, t in ipairs(tracks or {}) do
      table.insert(items, track_to_picker_item(idx, t))
    end
    open_picker({
      title = "󰄧 Mis Top Tracks (" .. range .. ")",
      items = items,
      on_confirm = function(choice)
        local uris, pos = collect_track_uris(items, choice.idx, choice.uri)
        if #uris > 1 then
          ipc.request("player.play", { uris = uris, offset_position = pos })
        else
          ipc.request("player.play", { uris = { choice.uri } })
        end
      end,
    })
  end)
end

function M.devices()
  ipc.request("player.devices", {}, function(err, devices)
    if err then
      vim.notify("󰓇 Error obteniendo dispositivos: " .. err, vim.log.levels.ERROR)
      return
    end
    if not devices or #devices == 0 then
      vim.notify("󰓇 No hay dispositivos Spotify activos. Abre la app de Spotify primero.", vim.log.levels.WARN)
      return
    end
    local items = {}
    for idx, d in ipairs(devices) do
      local dot = d.is_active and "● [Activo]" or "○"
      table.insert(items, {
        idx = idx,
        kind = "device",
        device_id = d.id,
        name = d.name,
        text = string.format("%s %s (%s •  %d%%)", dot, d.name or "", d.type or "", d.volume_percent or 0),
        preview_lines = {
          "󰓃  Spotify Connect Device",
          "────────────────────────────────────────",
          "Dispositivo: " .. (d.name or ""),
          "Tipo:        " .. (d.type or ""),
          "Estado:      " .. (d.is_active and "Reproduciendo aquí" or "Disponible"),
          "Volumen:     " .. tostring(d.volume_percent or 0) .. "%",
          "",
          "<CR> Transferir reproducción a este dispositivo",
        },
      })
    end
    open_picker({
      title = "󰓃 Dispositivos Spotify Connect",
      items = items,
      on_confirm = function(choice)
        if choice.device_id then
          ipc.request("player.transfer", { device_id = choice.device_id, play = true }, function(terr)
            if not terr then
              vim.notify("󰓇 Reproducción transferida a " .. (choice.name or ""), vim.log.levels.INFO)
            end
          end)
        end
      end,
    })
  end)
end

function M.add_track_to_playlist(track_uri, track_name)
  ipc.request("playlists.list", { limit = 50 }, function(err, list)
    if err then
      vim.notify("󰓇 Error listando playlists: " .. err, vim.log.levels.ERROR)
      return
    end
    local items = {}
    for idx, pl in ipairs(list or {}) do
      table.insert(items, {
        idx = idx,
        playlist_id = pl.id,
        name = pl.name,
        text = string.format("󰓇 %s (%d pistas)", pl.name or "", pl.total_tracks or 0),
      })
    end
    open_picker({
      title = "➕ Añadir '" .. (track_name or "canción") .. "' a Playlist:",
      items = items,
      on_confirm = function(choice)
        ipc.request("playlists.add_tracks", {
          playlist_id = choice.playlist_id,
          uris = { track_uri },
        }, function(aerr)
          if not aerr then
            vim.notify("󰓇 Añadida a '" .. choice.name .. "'", vim.log.levels.INFO)
          else
            vim.notify("󰓇 No se pudo añadir: " .. aerr, vim.log.levels.ERROR)
          end
        end)
      end,
    })
  end)
end

function M.create_playlist_prompt(on_created)
  vim.ui.input({ prompt = "󰓇 Nombre de la nueva Playlist: " }, function(name)
    if not name or vim.trim(name) == "" then
      return
    end
    ipc.request("playlists.create", {
      name = vim.trim(name),
      description = "Creada desde Neovim con spotify-nvim",
      public = false,
    }, function(err, created)
      if err then
        vim.notify("󰓇 Error creando playlist: " .. err, vim.log.levels.ERROR)
        return
      end
      vim.notify("󰓇 Playlist creada: " .. (created.name or name), vim.log.levels.INFO)
      if on_created then
        on_created(created)
      end
    end)
  end)
end

return M
