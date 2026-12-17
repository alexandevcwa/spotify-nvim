local config = require("spotify.config")
local state = require("spotify.state")

local M = {}

local function truncate_utf8(str, max_chars)
  if not str or str == "" then
    return ""
  end
  local len = vim.fn.strchars(str)
  if len <= max_chars then
    return str
  end
  return vim.fn.strcharpart(str, 0, math.max(1, max_chars - 1)) .. "…"
end

function M.has_status()
  local opts = config.options.statusline
  if not state.connected then
    return opts.show_when_idle
  end
  local snap = state.snapshot
  if not snap.authenticated and snap.has_client_id then
    return true
  end
  if snap.active and snap.track ~= nil then
    return true
  end
  return opts.show_when_idle
end

function M.get()
  local opts = config.options.statusline
  local snap = state.snapshot

  if not state.connected then
    return opts.show_when_idle and (opts.icon .. " Offline") or ""
  end

  if not snap.authenticated then
    if snap.has_client_id then
      return opts.icon .. " Login (<leader>ma)"
    end
    return opts.show_when_idle and (opts.icon .. " Set client_id") or ""
  end

  local trk = snap.track
  if not snap.active or not trk then
    return opts.show_when_idle and (opts.icon .. " Idle") or ""
  end

  local state_icon = snap.is_playing and opts.play_icon or opts.pause_icon
  local media_badge = ""
  if trk.is_episode then
    media_badge = " " .. opts.podcast_icon
  elseif snap.is_liked then
    media_badge = " " .. opts.liked_icon
  end

  local label = string.format("%s - %s", trk.artist or "", trk.name or "")
  label = truncate_utf8(label, opts.max_length or 42)

  local progress = ""
  if opts.show_progress and (snap.duration_ms or 0) > 0 then
    progress = string.format(" [%s/%s]", state.format_ms(snap.progress_ms), state.format_ms(snap.duration_ms))
  end

  return string.format("%s %s%s %s%s", opts.icon, state_icon, media_badge, label, progress)
end

function M.color()
  local snap = state.snapshot
  if not state.connected then
    return { fg = "#6C7086" }
  end
  if not snap.authenticated then
    return { fg = "#F9E2AF", gui = "bold" }
  end
  if snap.active and snap.is_playing then
    return { fg = "#1DB954", gui = "bold" }
  end
  return { fg = "#7F849C" }
end

--- Componente listo para insertar en `opts.sections.lualine_x` de LazyVim
function M.lualine_component()
  return {
    function()
      return M.get()
    end,
    cond = function()
      return M.has_status()
    end,
    color = function()
      return M.color()
    end,
    on_click = function(_clicks, button, _modifiers)
      if button == "l" then
        require("spotify.ui.dashboard").toggle()
      elseif button == "r" then
        require("spotify").play_pause()
      elseif button == "m" then
        require("spotify").next_track()
      end
    end,
  }
end

return M
