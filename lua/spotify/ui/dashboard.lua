local config = require("spotify.config")
local ipc = require("spotify.ipc")
local state = require("spotify.state")

local M = {}

local header_ns = vim.api.nvim_create_namespace("spotify_nvim_dashboard_header")
local list_ns = vim.api.nvim_create_namespace("spotify_nvim_dashboard_list")

local header_buf = nil
local header_win = nil
local list_buf = nil
local list_win = nil
local art_buf = nil
local art_win = nil
local art_chan = nil
local snacks_img = nil
local last_art_key = nil
local last_rendered_track_uri = nil
local resize_autocmd_id = nil

-- Tabs: 1=Queue, 2=Playlists, 3=Liked, 4=Top/Recent, 5=Devices
local active_tab = 1
local top_mode_idx = 1
local top_modes = {
  { key = "short_term", label = "Top 4 Semanas" },
  { key = "medium_term", label = "Top 6 Meses" },
  { key = "long_term", label = "Top Histórico" },
  { key = "recent", label = "Recientes" },
}

-- Drilldown state when viewing tracks inside a specific playlist in Tab 2
local opened_playlist = nil -- { id, name, uri }
local tab_items = {}
local tab_loading = false

local function truncate_cells(str, max_cells)
  str = (str or ""):gsub("[\r\n]", " ")
  if vim.fn.strdisplaywidth(str) <= max_cells then
    return str
  end
  local chars = vim.fn.strchars(str)
  local lo, hi = 0, chars
  local best = ""
  while lo <= hi do
    local mid = math.floor((lo + hi) / 2)
    local sub = vim.fn.strcharpart(str, 0, mid) .. "…"
    if vim.fn.strdisplaywidth(sub) <= max_cells then
      best = sub
      lo = mid + 1
    else
      hi = mid - 1
    end
  end
  return best
end

local function pad_cells(str, width)
  local truncated = truncate_cells(str, width)
  local cur = vim.fn.strdisplaywidth(truncated)
  if cur < width then
    return truncated .. string.rep(" ", width - cur)
  end
  return truncated
end

function M.is_open()
  return list_win ~= nil
    and vim.api.nvim_win_is_valid(list_win)
    and header_win ~= nil
    and vim.api.nvim_win_is_valid(header_win)
end

local function close_art()
  if snacks_img and snacks_img.close then
    pcall(function()
      snacks_img:close()
    end)
  end
  snacks_img = nil
  if art_win and vim.api.nvim_win_is_valid(art_win) then
    pcall(vim.api.nvim_win_close, art_win, true)
  end
  art_win = nil
  if art_buf and vim.api.nvim_buf_is_valid(art_buf) then
    pcall(vim.api.nvim_buf_delete, art_buf, { force = true })
  end
  art_buf = nil
  art_chan = nil
  last_art_key = nil
end

function M.close()
  if resize_autocmd_id then
    pcall(vim.api.nvim_del_autocmd, resize_autocmd_id)
    resize_autocmd_id = nil
  end
  close_art()
  if header_win and vim.api.nvim_win_is_valid(header_win) then
    pcall(vim.api.nvim_win_close, header_win, true)
  end
  header_win = nil
  if header_buf and vim.api.nvim_buf_is_valid(header_buf) then
    pcall(vim.api.nvim_buf_delete, header_buf, { force = true })
  end
  header_buf = nil

  if list_win and vim.api.nvim_win_is_valid(list_win) then
    pcall(vim.api.nvim_win_close, list_win, true)
  end
  list_win = nil
  if list_buf and vim.api.nvim_buf_is_valid(list_buf) then
    pcall(vim.api.nvim_buf_delete, list_buf, { force = true })
  end
  list_buf = nil
  last_rendered_track_uri = nil
end

local function compute_geometry()
  local dcfg = config.options.dashboard
  local art_rows = dcfg.art_rows or 10
  -- art_win has rounded border (+2 rows) + 1 blank row + 1 tab bar row = art_rows + 4
  local header_h = math.max(art_rows + 2, 10) + 2
  local desired_total = math.max(header_h + 6, dcfg.height or 28)
  -- Account for 3 border lines total: top of header (1) + middle divider (1) + bottom of list (1)
  local max_total = math.max(header_h + 5, vim.o.lines - 5)
  local total_inner_h = math.min(desired_total, max_total)
  local list_h = math.max(5, total_inner_h - header_h)

  local w = math.min(dcfg.width or 94, math.max(60, vim.o.columns - 4))
  local total_outer_h = header_h + list_h + 3
  local top_row = math.max(0, math.floor((vim.o.lines - total_outer_h) / 2))
  local col = math.max(0, math.floor((vim.o.columns - (w + 2)) / 2))

  -- header_win has top border (+1) and NO bottom border (+0), so list_win starts at top_row + 1 + header_h
  local list_row = top_row + 1 + header_h
  return w, header_h, list_h, top_row, list_row, col
end

local function refresh_cover_art(force)
  if not M.is_open() or not art_win or not vim.api.nvim_win_is_valid(art_win) then
    return
  end
  local snap = state.snapshot
  local cover_url = snap.track and snap.track.cover_url or ""
  local dcfg = config.options.dashboard
  local cols = dcfg.art_cols or 22
  local rows = dcfg.art_rows or 10
  local key = string.format("%s:%dx%d", cover_url, cols, rows)

  if not force and key == last_art_key then
    return
  end
  last_art_key = key

  ipc.request("art.render", {
    cover_url = cover_url ~= "" and cover_url or nil,
    cols = cols,
    rows = rows,
  }, function(err, res)
    if err or not res or not M.is_open() then
      return
    end

    if dcfg.use_snacks_image and res.png_path and package.loaded["snacks"] then
      local ok, Snacks = pcall(require, "snacks")
      if ok and Snacks.image and Snacks.image.placement and art_buf and vim.api.nvim_buf_is_valid(art_buf) then
        if snacks_img and snacks_img.close then
          pcall(function()
            snacks_img:close()
          end)
        end
        local pok, placement = pcall(Snacks.image.placement.new, art_buf, res.png_path, {
          pos = { 1, 0 },
          width = cols,
          height = rows,
        })
        if pok and placement then
          snacks_img = placement
          return
        end
      end
    end

    if art_chan and res.ansi then
      pcall(vim.api.nvim_chan_send, art_chan, "\x1b[?25l\x1b[2J\x1b[H" .. res.ansi)
    end
  end)
end

local function add_hl(buf, ns_id, line0, col_start, col_end, group)
  pcall(vim.api.nvim_buf_set_extmark, buf, ns_id, line0, col_start, {
    end_col = col_end,
    hl_group = group,
  })
end

--- Renders ONLY the sticky upper pane (Now Playing, Progress Bar, Transport, and Tab Bar).
--- Runs every 1s on progress ticks without touching `list_buf` or disturbing user scroll!
function M.render_header()
  if not M.is_open() or not header_buf or not vim.api.nvim_buf_is_valid(header_buf) then
    return
  end

  local w = vim.api.nvim_win_get_width(header_win)
  local header_h = vim.api.nvim_win_get_height(header_win)
  local dcfg = config.options.dashboard
  local left_pad = (dcfg.art_cols or 22) + 6 -- space reserved on the left for docked cover art float
  local right_w = math.max(24, w - left_pad - 2)

  local snap = state.snapshot
  local trk = snap.track
  local lines = {}
  local hls = {} -- { line0, start_byte, end_byte, group }

  local function push_right(text, hl_specs)
    local prefix = string.rep(" ", left_pad)
    local line_idx = #lines
    local full = prefix .. text
    table.insert(lines, full)
    if hl_specs then
      local base = #prefix
      for _, sp in ipairs(hl_specs) do
        table.insert(hls, { line_idx, base + sp[1], base + sp[2], sp[3] })
      end
    end
  end

  -- Row 1: Device & Volume status
  local dev_name = (snap.device and snap.device.name)
    or (snap.authenticated and "Sin dispositivo activo" or "No autenticado")
  local dev_line = string.format("󰌢 %s  •   %d%%", truncate_cells(dev_name, right_w - 16), snap.volume_percent or 0)
  push_right(dev_line, { { 0, #dev_line, "SpotifyDevice" } })

  -- Row 2: Blank spacer
  push_right("")

  -- Row 3: Track Title + Liked Heart
  if not snap.authenticated then
    local msg = "󰓇 Pulsa <leader>ma o :SpotifyAuth para conectar tu cuenta Premium"
    push_right(truncate_cells(msg, right_w), { { 0, #msg, "SpotifyWarn" } })
  elseif trk then
    local heart = snap.is_liked and "   Liked" or ""
    local title_str = "🎵  " .. truncate_cells(trk.name, right_w - 14)
    local full_t = title_str .. heart
    local specs = { { 0, #title_str, "SpotifyTitle" } }
    if heart ~= "" then
      table.insert(specs, { #title_str, #full_t, "SpotifyLiked" })
    end
    push_right(full_t, specs)
  else
    local idle_msg = "󰓇 Abre Spotify en cualquier dispositivo o elige una pista abajo"
    push_right(truncate_cells(idle_msg, right_w), { { 0, #idle_msg, "SpotifyMuted" } })
  end

  -- Row 4: Artist
  local artist_str = trk and ("👤  " .. truncate_cells(trk.artist, right_w - 6)) or ""
  push_right(artist_str, artist_str ~= "" and { { 0, #artist_str, "SpotifyArtist" } } or nil)

  -- Row 5: Album / Podcast Show
  local album_icon = (trk and trk.is_episode) and "  " or "💿  "
  local album_str = (trk and trk.album and trk.album ~= "") and (album_icon .. truncate_cells(trk.album, right_w - 6))
    or ""
  push_right(album_str, album_str ~= "" and { { 0, #album_str, "SpotifyAlbum" } } or nil)

  -- Row 6: Blank
  push_right("")

  -- Row 7: Real-Time Progress Bar
  local cur_str = state.format_ms(snap.progress_ms)
  local dur_str = state.format_ms(snap.duration_ms)
  local bar_cells = math.max(12, right_w - vim.fn.strdisplaywidth(cur_str) - vim.fn.strdisplaywidth(dur_str) - 6)
  local ratio = 0
  if (snap.duration_ms or 0) > 0 then
    ratio = math.min(1, math.max(0, (snap.progress_ms or 0) / snap.duration_ms))
  end
  local filled_cells = math.floor(ratio * (bar_cells - 1))
  local empty_cells = math.max(0, (bar_cells - 1) - filled_cells)
  local s_filled = string.rep("━", filled_cells)
  local s_knob = "●"
  local s_empty = string.rep("─", empty_cells)
  local p_left = cur_str .. "  "
  local p_right = "  " .. dur_str
  local prog_line = p_left .. s_filled .. s_knob .. s_empty .. p_right
  local b0 = #p_left
  local b1 = b0 + #s_filled
  local b2 = b1 + #s_knob
  local b3 = b2 + #s_empty
  push_right(prog_line, {
    { 0, #p_left, "SpotifyMuted" },
    { b0, b1, "SpotifyProgressFilled" },
    { b1, b2, "SpotifyProgressKnob" },
    { b2, b3, "SpotifyProgressEmpty" },
    { b3, #prog_line, "SpotifyMuted" },
  })

  -- Row 8: Blank
  push_right("")

  -- Row 9: Transport & Mode Badges
  local shuf_txt = snap.shuffle_state and " Shuffle:ON " or " Shuffle:OFF"
  local play_txt = snap.is_playing and " Pause" or " Play "
  local rep_map = { off = " Repeat:OFF", context = " Repeat:ALL", track = "󰑘 Repeat:ONE" }
  local rep_txt = rep_map[snap.repeat_state] or " Repeat:OFF"
  local sep = "   "
  local transport = shuf_txt .. sep .. "󰒮 Prev" .. sep .. play_txt .. sep .. "󰒭 Next" .. sep .. rep_txt
  local ts1 = #shuf_txt
  local ts2 = ts1 + #sep + #"󰒮 Prev" + #sep
  local ts3 = ts2 + #play_txt
  local ts4 = ts3 + #sep + #"󰒭 Next" + #sep
  push_right(transport, {
    { 0, ts1, snap.shuffle_state and "SpotifyBadgeOn" or "SpotifyBadgeOff" },
    { ts2, ts3, snap.is_playing and "SpotifyGreen" or "SpotifyPaused" },
    { ts4, #transport, snap.repeat_state ~= "off" and "SpotifyBadgeOn" or "SpotifyBadgeOff" },
  })

  -- Row 10: Quick control hints
  local hints = "[Space] Play/Pause  [n/p] Next/Prev  [h/l] -/+10s  [+/-] Vol  [s] Shuf  [r] Rep  [L] "
  push_right(truncate_cells(hints, right_w), { { 0, #hints, "SpotifyMuted" } })

  -- Pad remaining rows above Tab Bar so art_win (height = art_rows + 2) sits completely inside header_win
  while #lines < (header_h - 1) do
    table.insert(lines, "")
  end

  -- Bottom Row of Header Pane: Interactive Tab Bar (sits directly above list_win's ├───┤ border!)
  local count_badge = (#tab_items > 0) and string.format(" (%d)", #tab_items) or ""
  local tab_defs = {
    " 1 󰲸 Cola" .. (active_tab == 1 and count_badge or "") .. " ",
    opened_playlist and (" 2 󰓇 " .. truncate_cells(opened_playlist.name, 16) .. (active_tab == 2 and count_badge or "") .. " ")
      or (" 2 󰓇 Playlists" .. (active_tab == 2 and count_badge or "") .. " "),
    " 3  Favoritos" .. (active_tab == 3 and count_badge or "") .. " ",
    " 4 󰄧 " .. top_modes[top_mode_idx].label .. (active_tab == 4 and count_badge or "") .. " ",
    " 5 󰓃 Dispositivos" .. (active_tab == 5 and count_badge or "") .. " ",
  }
  local tab_line = "  "
  local tab_line_idx = #lines
  local cursor_b = #tab_line
  local tab_hls = {}
  for idx, label in ipairs(tab_defs) do
    tab_line = tab_line .. label
    local grp = (idx == active_tab) and "SpotifyTabActive" or "SpotifyTabInactive"
    table.insert(tab_hls, { tab_line_idx, cursor_b, cursor_b + #label, grp })
    cursor_b = cursor_b + #label
    if idx < #tab_defs then
      tab_line = tab_line .. "  "
      cursor_b = cursor_b + 2
    end
  end
  table.insert(lines, tab_line)
  for _, th in ipairs(tab_hls) do
    table.insert(hls, th)
  end

  vim.bo[header_buf].modifiable = true
  vim.api.nvim_buf_set_lines(header_buf, 0, -1, false, lines)
  vim.bo[header_buf].modifiable = false

  vim.api.nvim_buf_clear_namespace(header_buf, header_ns, 0, -1)
  for _, hl in ipairs(hls) do
    add_hl(header_buf, header_ns, hl[1], hl[2], hl[3], hl[4])
  end

  refresh_cover_art(false)
end

--- Renders ONLY the scrollable lower list pane (`list_buf`), preserving scroll viewport unless `reset_cursor` is true.
function M.render_list(reset_cursor)
  if not M.is_open() or not list_buf or not vim.api.nvim_buf_is_valid(list_buf) then
    return
  end

  local saved_view = nil
  if not reset_cursor and vim.api.nvim_get_current_win() == list_win then
    saved_view = vim.fn.winsaveview()
  end

  local w = vim.api.nvim_win_get_width(list_win)
  local snap = state.snapshot
  local trk = snap.track
  local curr_uri = trk and trk.uri or ""
  last_rendered_track_uri = curr_uri

  local lines = {}
  local hls = {}

  if tab_loading then
    local loading_str = "   󰔟 Cargando datos desde Spotify Web API..."
    table.insert(lines, loading_str)
    table.insert(hls, { 0, 0, #loading_str, "SpotifyMuted" })
  elseif #tab_items == 0 then
    local empty_str = "   (Sin elementos para mostrar en esta pestaña)"
    table.insert(lines, empty_str)
    table.insert(hls, { 0, 0, #empty_str, "SpotifyMuted" })
  else
    for i, it in ipairs(tab_items) do
      local row_text = ""
      local is_active_row = false

      if it.kind == "track" then
        is_active_row = (it.uri ~= nil and it.uri ~= "" and it.uri == curr_uri)
        local marker = is_active_row and " ▶ " or "   "
        local num = string.format("%2d. ", i)
        local dur = state.format_ms(it.duration_ms or 0)
        local avail = math.max(20, w - 18)
        local col_title = math.floor(avail * 0.46)
        local col_meta = avail - col_title
        local meta = (it.artist or "") .. ((it.album and it.album ~= "") and (" • " .. it.album) or "")
        row_text = marker
          .. num
          .. pad_cells(it.name or "", col_title)
          .. "  "
          .. pad_cells(meta, col_meta)
          .. "  "
          .. dur
      elseif it.kind == "playlist" then
        is_active_row = (snap.context_uri ~= nil and snap.context_uri == it.uri)
        local marker = is_active_row and " ▶ " or "   "
        local num = string.format("%2d. ", i)
        local avail = math.max(20, w - 22)
        local badge = string.format("%3d pistas", it.total_tracks or 0)
        row_text = marker
          .. num
          .. pad_cells("󰓇 " .. (it.name or ""), math.floor(avail * 0.58))
          .. "  "
          .. pad_cells("por " .. (it.owner or ""), avail - math.floor(avail * 0.58))
          .. "  "
          .. badge
      elseif it.kind == "device" then
        is_active_row = it.is_active == true
        local marker = is_active_row and " ● " or " ○ "
        local vol = it.volume_percent and string.format(" %3d%%", it.volume_percent) or "      "
        row_text = string.format(
          "%s %s  (%s)   %s",
          marker,
          pad_cells(it.name or "Device", math.max(20, w - 34)),
          pad_cells(it.type or "Speaker", 12),
          vol
        )
      end

      table.insert(lines, row_text)
      if is_active_row then
        table.insert(hls, { #lines - 1, 0, #row_text, "SpotifyRowCurrent" })
      end
    end
  end

  vim.bo[list_buf].modifiable = true
  vim.api.nvim_buf_set_lines(list_buf, 0, -1, false, lines)
  vim.bo[list_buf].modifiable = false

  vim.api.nvim_buf_clear_namespace(list_buf, list_ns, 0, -1)
  for _, hl in ipairs(hls) do
    add_hl(list_buf, list_ns, hl[1], hl[2], hl[3], hl[4])
  end

  if reset_cursor then
    pcall(vim.api.nvim_win_set_cursor, list_win, { 1, 0 })
  elseif saved_view and vim.api.nvim_get_current_win() == list_win then
    pcall(vim.fn.winrestview, saved_view)
  end
end

function M.render()
  M.render_header()
  M.render_list(false)
end

function M.load_active_tab()
  if not M.is_open() then
    return
  end
  tab_loading = true
  tab_items = {}
  M.render_header()
  M.render_list(true)

  if active_tab == 1 then
    ipc.request("queue.get", {}, function(err, res)
      tab_loading = false
      if not err and type(res) == "table" then
        local out = {}
        local seen_first = false
        if res.currently_playing then
          local cp = res.currently_playing
          cp.kind = "track"
          table.insert(out, cp)
          seen_first = true
        end
        for idx, t in ipairs(res.queue or {}) do
          if not (seen_first and idx == 1 and res.currently_playing and t.uri == res.currently_playing.uri) then
            t.kind = "track"
            table.insert(out, t)
          end
        end
        tab_items = out
      end
      M.render_header()
      M.render_list(true)
    end)
  elseif active_tab == 2 then
    if opened_playlist then
      ipc.request("playlists.tracks", { playlist_id = opened_playlist.id, limit = 50 }, function(err, res)
        tab_loading = false
        if not err and type(res) == "table" then
          for _, t in ipairs(res) do
            t.kind = "track"
            t.playlist_uri = opened_playlist.uri
            t.playlist_id = opened_playlist.id
          end
          tab_items = res
        end
        M.render_header()
        M.render_list(true)
      end)
    else
      ipc.request("playlists.list", { limit = 50 }, function(err, res)
        tab_loading = false
        if not err and type(res) == "table" then
          for _, pl in ipairs(res) do
            pl.kind = "playlist"
          end
          tab_items = res
        end
        M.render_header()
        M.render_list(true)
      end)
    end
  elseif active_tab == 3 then
    ipc.request("library.saved_tracks", { limit = 50 }, function(err, res)
      tab_loading = false
      if not err and type(res) == "table" then
        for _, t in ipairs(res) do
          t.kind = "track"
        end
        tab_items = res
      end
      M.render_header()
      M.render_list(true)
    end)
  elseif active_tab == 4 then
    local mode = top_modes[top_mode_idx]
    local method = (mode.key == "recent") and "player.recently_played" or "top.tracks"
    local params = (mode.key == "recent") and { limit = 40 } or { time_range = mode.key, limit = 40 }
    ipc.request(method, params, function(err, res)
      tab_loading = false
      if not err and type(res) == "table" then
        for _, t in ipairs(res) do
          t.kind = "track"
        end
        tab_items = res
      end
      M.render_header()
      M.render_list(true)
    end)
  elseif active_tab == 5 then
    ipc.request("player.devices", {}, function(err, res)
      tab_loading = false
      if not err and type(res) == "table" then
        for _, d in ipairs(res) do
          d.kind = "device"
        end
        tab_items = res
      end
      M.render_header()
      M.render_list(true)
    end)
  end
end

local function selected_item()
  if not M.is_open() then
    return nil, nil
  end
  local cursor = vim.api.nvim_win_get_cursor(list_win)
  local idx = cursor[1]
  if idx >= 1 and idx <= #tab_items then
    return tab_items[idx], idx
  end
  return nil, nil
end

local function setup_keymaps(buf)
  local function map(lhs, fn, desc)
    vim.keymap.set("n", lhs, fn, { buffer = buf, nowait = true, silent = true, desc = desc })
  end

  map("q", M.close, "Cerrar Spotify Dashboard")
  map("<Esc>", M.close, "Cerrar Spotify Dashboard")
  map("<Space>", function()
    require("spotify").play_pause()
  end, "Play / Pause")
  map("n", function()
    require("spotify").next_track()
  end, "Siguiente canción")
  map("p", function()
    require("spotify").prev_track()
  end, "Canción anterior")
  map("h", function()
    require("spotify").seek_relative(-10000)
  end, "Retroceder 10s")
  map("l", function()
    require("spotify").seek_relative(10000)
  end, "Adelantar 10s")
  map("<Left>", function()
    require("spotify").seek_relative(-10000)
  end, "Retroceder 10s")
  map("<Right>", function()
    require("spotify").seek_relative(10000)
  end, "Adelantar 10s")
  map("+", function()
    require("spotify").volume_delta(5)
  end, "Subir volumen +5%")
  map("=", function()
    require("spotify").volume_delta(5)
  end, "Subir volumen +5%")
  map("-", function()
    require("spotify").volume_delta(-5)
  end, "Bajar volumen -5%")
  map("s", function()
    require("spotify").toggle_shuffle()
  end, "Alternar Shuffle")
  map("r", function()
    require("spotify").cycle_repeat()
  end, "Ciclar Repeat")
  map("L", function()
    local item = selected_item()
    local trk_id = (item and item.kind == "track" and item.id) or nil
    require("spotify").toggle_like(trk_id)
  end, "Dar/quitar Like")

  for i = 1, 5 do
    map(tostring(i), function()
      if i ~= 2 then
        opened_playlist = nil
      end
      active_tab = i
      M.load_active_tab()
    end, "Ir a pestaña " .. i)
  end

  map("<Tab>", function()
    active_tab = (active_tab % 5) + 1
    M.load_active_tab()
  end, "Siguiente pestaña")

  map("<S-Tab>", function()
    active_tab = ((active_tab - 2) % 5) + 1
    M.load_active_tab()
  end, "Pestaña anterior")

  map("t", function()
    active_tab = 4
    top_mode_idx = (top_mode_idx % #top_modes) + 1
    M.load_active_tab()
  end, "Cambiar rango de Top Tracks / Recientes")

  map("<BS>", function()
    if active_tab == 2 and opened_playlist then
      opened_playlist = nil
      M.load_active_tab()
    end
  end, "Regresar a lista de Playlists")

  map("u", function()
    if active_tab == 2 and opened_playlist then
      opened_playlist = nil
      M.load_active_tab()
    end
  end, "Regresar a lista de Playlists")

  map("o", function()
    local item = selected_item()
    if item and item.kind == "playlist" then
      opened_playlist = { id = item.id, name = item.name, uri = item.uri }
      M.load_active_tab()
    end
  end, "Ver canciones de la Playlist")

  map("<CR>", function()
    local item = selected_item()
    if not item then
      return
    end
    if item.kind == "track" and item.uri then
      if item.playlist_uri then
        ipc.request("player.play", {
          context_uri = item.playlist_uri,
          offset_uri = item.uri,
        })
      else
        ipc.request("player.play", { uris = { item.uri } })
      end
    elseif item.kind == "playlist" and item.uri then
      ipc.request("player.play", { context_uri = item.uri })
    elseif item.kind == "device" and item.id then
      ipc.request("player.transfer", { device_id = item.id, play = true }, function(err)
        if not err then
          vim.notify("󰓇 Audio transferido a " .. (item.name or "dispositivo"), vim.log.levels.INFO)
          vim.defer_fn(function()
            M.load_active_tab()
          end, 450)
        end
      end)
    end
  end, "Reproducir selección / Activar dispositivo")

  map("Q", function()
    local item = selected_item()
    if item and item.kind == "track" and item.uri then
      ipc.request("queue.add", { uri = item.uri }, function(err)
        if not err then
          vim.notify("󰲸 Añadida a la cola: " .. item.name, vim.log.levels.INFO)
        end
      end)
    end
  end, "Añadir canción seleccionada a la cola")

  map("a", function()
    local item = selected_item()
    local target_uri = (item and item.kind == "track" and item.uri)
      or (state.snapshot.track and state.snapshot.track.uri)
    local target_name = (item and item.kind == "track" and item.name)
      or (state.snapshot.track and state.snapshot.track.name)
    if target_uri then
      require("spotify.ui.picker").add_track_to_playlist(target_uri, target_name)
    end
  end, "Añadir canción a una Playlist")

  map("c", function()
    require("spotify.ui.picker").create_playlist_prompt(function()
      if active_tab == 2 and not opened_playlist then
        M.load_active_tab()
      end
    end)
  end, "Crear nueva Playlist")

  map("d", function()
    local item = selected_item()
    if active_tab == 2 and opened_playlist and item and item.kind == "track" and item.uri then
      ipc.request("playlists.remove_tracks", {
        playlist_id = opened_playlist.id,
        uris = { item.uri },
      }, function(err)
        if not err then
          vim.notify("󰓇 Eliminada de " .. opened_playlist.name .. ": " .. item.name, vim.log.levels.INFO)
          M.load_active_tab()
        end
      end)
    end
  end, "Quitar canción de la Playlist abierta")

  map("/", function()
    M.close()
    require("spotify.ui.picker").search()
  end, "Buscar en Spotify con Snacks.picker")

  map("R", function()
    ipc.request("player.state", { refresh = true })
    M.load_active_tab()
  end, "Refrescar estado y pestaña")
end

local function reposition_windows()
  if not M.is_open() then
    return
  end
  local w, header_h, list_h, top_row, list_row, col = compute_geometry()
  pcall(vim.api.nvim_win_set_config, header_win, {
    relative = "editor",
    row = top_row,
    col = col,
    width = w,
    height = header_h,
  })
  pcall(vim.api.nvim_win_set_config, list_win, {
    relative = "editor",
    row = list_row,
    col = col,
    width = w,
    height = list_h,
  })
  M.render()
end

function M.open()
  if M.is_open() then
    vim.api.nvim_set_current_win(list_win)
    return
  end

  ipc.connect()
  local w, header_h, list_h, top_row, list_row, col = compute_geometry()
  local dcfg = config.options.dashboard

  -- 1. Fixed Upper Pane (Now Playing + Progress + Controls + Tabs, never scrolls!)
  header_buf = vim.api.nvim_create_buf(false, true)
  vim.bo[header_buf].buftype = "nofile"
  vim.bo[header_buf].bufhidden = "wipe"
  vim.bo[header_buf].swapfile = false
  vim.bo[header_buf].filetype = "spotify-dashboard-header"

  header_win = vim.api.nvim_open_win(header_buf, false, {
    relative = "editor",
    row = top_row,
    col = col,
    width = w,
    height = header_h,
    style = "minimal",
    -- Top rounded frame without bottom border so it fuses seamlessly into list_win's ├───┤ top border
    border = { "╭", "─", "╮", "│", "", "", "", "│" },
    title = " 󰓇 Spotify Player ",
    title_pos = "left",
    focusable = false,
    zindex = 50,
  })
  vim.wo[header_win].wrap = false
  vim.wo[header_win].winhl = "FloatBorder:SpotifyBorder,FloatTitle:SpotifyGreen"

  -- 2. Scrollable Lower List Pane (focused; scrolls songs independently below the header!)
  list_buf = vim.api.nvim_create_buf(false, true)
  vim.bo[list_buf].buftype = "nofile"
  vim.bo[list_buf].bufhidden = "wipe"
  vim.bo[list_buf].swapfile = false
  vim.bo[list_buf].filetype = "spotify-dashboard"

  list_win = vim.api.nvim_open_win(list_buf, true, {
    relative = "editor",
    row = list_row,
    col = col,
    width = w,
    height = list_h,
    style = "minimal",
    -- T-junction top border joins header_win's side walls into a single continuous rounded box
    border = { "├", "─", "┤", "│", "╯", "─", "╰", "│" },
    footer = " <CR> Play │ o Abrir Playlist │ <BS> Atrás │ Q Encolar │ a +Playlist │ c Crear │ / Buscar │ q Cerrar ",
    footer_pos = "center",
    zindex = 50,
  })
  vim.wo[list_win].cursorline = true
  vim.wo[list_win].wrap = false
  vim.wo[list_win].scrolloff = 2
  vim.wo[list_win].winhl = "FloatBorder:SpotifyBorder,FloatFooter:SpotifyMuted"

  -- 3. Docked Cover Art Virtual Terminal Sub-Window (anchored inside fixed `header_win`)
  art_buf = vim.api.nvim_create_buf(false, true)
  vim.bo[art_buf].bufhidden = "wipe"
  art_win = vim.api.nvim_open_win(art_buf, false, {
    relative = "win",
    win = header_win,
    row = 0,
    col = 2,
    width = dcfg.art_cols or 22,
    height = dcfg.art_rows or 10,
    style = "minimal",
    border = "rounded",
    focusable = false,
    zindex = 55,
  })
  vim.wo[art_win].winhl = "FloatBorder:SpotifyMuted"
  art_chan = vim.api.nvim_open_term(art_buf, {})

  setup_keymaps(list_buf)

  vim.api.nvim_create_autocmd("WinClosed", {
    buffer = list_buf,
    once = true,
    callback = function()
      vim.schedule(M.close)
    end,
  })

  resize_autocmd_id = vim.api.nvim_create_autocmd("VimResized", {
    callback = function()
      reposition_windows()
    end,
  })

  M.render_header()
  M.load_active_tab()
  last_art_key = nil
  refresh_cover_art(true)
end

function M.toggle()
  if M.is_open() then
    M.close()
  else
    M.open()
  end
end

state.on_change(function(snap)
  if not M.is_open() then
    return
  end
  -- Always update the sticky header (progress bar, play/pause icon, volume, liked heart)
  M.render_header()
  -- Only re-render the list buffer if the currently playing track URI changed (to move the `▶` marker)
  local curr_uri = snap and snap.track and snap.track.uri or ""
  if curr_uri ~= last_rendered_track_uri then
    M.render_list(false)
  end
end)

return M
