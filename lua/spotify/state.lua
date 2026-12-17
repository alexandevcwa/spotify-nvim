local M = {}

M.connected = false

M.snapshot = {
  authenticated = false,
  has_client_id = false,
  active = false,
  is_playing = false,
  shuffle_state = false,
  repeat_state = "off",
  progress_ms = 0,
  duration_ms = 0,
  volume_percent = 100,
  is_liked = false,
  track = nil,
  device = nil,
  context_uri = nil,
  cover_png_path = nil,
}

local listeners = {}
local redraw_scheduled = false

local function schedule_redraw()
  if redraw_scheduled then
    return
  end
  redraw_scheduled = true
  vim.schedule(function()
    redraw_scheduled = false
    vim.cmd("redrawstatus")
    for _, cb in ipairs(listeners) do
      pcall(cb, M.snapshot)
    end
  end)
end

function M.on_change(cb)
  table.insert(listeners, cb)
end

function M.set_connected(val)
  M.connected = val
  schedule_redraw()
end

function M.update_full(new_snap)
  if type(new_snap) ~= "table" then
    return
  end
  -- Clean vim.NIL values coming from JSON null decoding
  local function sanitize(v)
    if v == vim.NIL then
      return nil
    end
    if type(v) == "table" then
      local out = {}
      for k, inner in pairs(v) do
        local sv = sanitize(inner)
        if sv ~= nil then
          out[k] = sv
        end
      end
      return out
    end
    return v
  end

  M.snapshot = vim.tbl_extend("force", M.snapshot, sanitize(new_snap))
  if new_snap.track == vim.NIL or new_snap.track == nil then
    M.snapshot.track = nil
  end
  if new_snap.device == vim.NIL or new_snap.device == nil then
    M.snapshot.device = nil
  end
  schedule_redraw()
end

function M.update_tick(tick)
  if type(tick) ~= "table" then
    return
  end
  if type(tick.progress_ms) == "number" then
    M.snapshot.progress_ms = tick.progress_ms
  end
  if type(tick.duration_ms) == "number" then
    M.snapshot.duration_ms = tick.duration_ms
  end
  if type(tick.is_playing) == "boolean" then
    M.snapshot.is_playing = tick.is_playing
  end
  schedule_redraw()
end

function M.format_ms(ms)
  if not ms or ms < 0 then
    return "00:00"
  end
  local total_secs = math.floor(ms / 1000)
  local mins = math.floor(total_secs / 60)
  local secs = total_secs % 60
  if mins >= 60 then
    local hrs = math.floor(mins / 60)
    mins = mins % 60
    return string.format("%d:%02d:%02d", hrs, mins, secs)
  end
  return string.format("%02d:%02d", mins, secs)
end

return M
