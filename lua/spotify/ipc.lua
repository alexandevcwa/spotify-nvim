local config = require("spotify.config")
local state = require("spotify.state")

local M = {}

local uv = vim.uv or vim.loop
local pipe = nil
local connecting = false
local spawned_once = false
local read_buf = ""
local next_id = 1
local pending = {}
local event_handlers = {}
local reconnect_timer = nil

local function sanitize_json(v)
  if v == vim.NIL then
    return nil
  end
  if type(v) == "table" then
    local is_arr = vim.islist and vim.islist(v) or (#v > 0)
    if is_arr then
      local arr = {}
      for i = 1, #v do
        arr[i] = sanitize_json(v[i])
      end
      return arr
    end
    local out = {}
    for k, inner in pairs(v) do
      local sv = sanitize_json(inner)
      if sv ~= nil then
        out[k] = sv
      end
    end
    return out
  end
  return v
end

function M.on_event(method, cb)
  event_handlers[method] = event_handlers[method] or {}
  table.insert(event_handlers[method], cb)
end

local function emit_event(method, params)
  local list = event_handlers[method]
  if not list then
    return
  end
  for _, cb in ipairs(list) do
    pcall(cb, params)
  end
end

local function close_pipe()
  if pipe then
    pcall(function()
      pipe:read_stop()
      if not pipe:is_closing() then
        pipe:close()
      end
    end)
    pipe = nil
  end
  connecting = false
  state.set_connected(false)

  for id, cb in pairs(pending) do
    pending[id] = nil
    vim.schedule(function()
      cb("IPC disconnected", nil)
    end)
  end
end

local function schedule_reconnect(delay_ms)
  if reconnect_timer then
    return
  end
  reconnect_timer = uv.new_timer()
  reconnect_timer:start(delay_ms, 0, function()
    reconnect_timer:stop()
    reconnect_timer:close()
    reconnect_timer = nil
    vim.schedule(function()
      M.connect()
    end)
  end)
end

local function spawn_daemon()
  local bin = config.resolve_binary()
  if not uv.fs_stat(bin) then
    return false
  end
  local env = nil
  if config.options.socket_path then
    env = { SPOTIFY_NVIM_SOCKET = config.resolve_socket_path() }
  end
  vim.system({ bin, "daemon" }, { detach = true, env = env })
  return true
end

local function handle_line(line)
  if line == "" then
    return
  end
  local ok, msg = pcall(vim.json.decode, line)
  if not ok or type(msg) ~= "table" then
    return
  end

  if msg.id ~= nil and msg.id ~= vim.NIL then
    local cb = pending[msg.id]
    if cb then
      pending[msg.id] = nil
      local err = msg.error and (msg.error.message or "RPC error") or nil
      local res = sanitize_json(msg.result)
      vim.schedule(function()
        cb(err, res)
      end)
    end
    return
  end

  if type(msg.method) == "string" then
    local params = sanitize_json(msg.params) or {}
    if msg.method == "state.updated" then
      state.update_full(params)
    elseif msg.method == "state.tick" then
      state.update_tick(params)
    end
    vim.schedule(function()
      emit_event(msg.method, params)
    end)
  end
end

local function start_reading()
  if not pipe then
    return
  end
  pipe:read_start(function(err, chunk)
    if err or not chunk then
      close_pipe()
      schedule_reconnect(1500)
      return
    end
    read_buf = read_buf .. chunk
    while true do
      local nl = read_buf:find("\n", 1, true)
      if not nl then
        break
      end
      local line = read_buf:sub(1, nl - 1)
      read_buf = read_buf:sub(nl + 1)
      handle_line(line)
    end
  end)
end

local function push_initial_config()
  local cid = config.options.client_id
  local port = config.options.callback_port
  if (cid and cid ~= "") or port then
    M.request("config.set", {
      client_id = cid,
      callback_port = port,
    }, function(_, res)
      if res then
        state.update_full(res)
      end
    end)
  end
end

function M.connect(on_connected)
  if pipe and state.connected then
    if on_connected then
      on_connected(true)
    end
    return
  end
  if connecting then
    return
  end

  connecting = true
  read_buf = ""
  local sock_path = config.resolve_socket_path()
  local candidate = uv.new_pipe(false)

  candidate:connect(sock_path, function(err)
    if err then
      pcall(function()
        candidate:close()
      end)
      connecting = false
      if not spawned_once then
        spawned_once = true
        if spawn_daemon() then
          schedule_reconnect(180)
          return
        end
      end
      if on_connected then
        vim.schedule(function()
          on_connected(false)
        end)
      end
      schedule_reconnect(2500)
      return
    end

    pipe = candidate
    connecting = false
    spawned_once = false
    state.set_connected(true)
    start_reading()
    vim.schedule(function()
      push_initial_config()
      if on_connected then
        on_connected(true)
      end
    end)
  end)
end

---@param method string
---@param params table|nil
---@param cb fun(err: string|nil, result: any)|nil
function M.request(method, params, cb)
  local function send_now()
    if not pipe or not state.connected then
      if cb then
        cb("Daemon spotify-nvimd no conectado", nil)
      end
      return
    end

    local id = next_id
    next_id = next_id + 1
    if cb then
      pending[id] = cb
      vim.defer_fn(function()
        if pending[id] then
          local timed_out_cb = pending[id]
          pending[id] = nil
          timed_out_cb("Timeout esperando respuesta de spotify-nvimd (" .. method .. ")", nil)
        end
      end, 15000)
    end

    local payload = vim.json.encode({
      jsonrpc = "2.0",
      id = id,
      method = method,
      params = params or vim.empty_dict(),
    }) .. "\n"

    pipe:write(payload, function(write_err)
      if write_err then
        close_pipe()
        schedule_reconnect(500)
      end
    end)
  end

  if not pipe or not state.connected then
    M.connect(function(ok)
      if ok then
        send_now()
      elseif cb then
        cb("No se pudo conectar con spotify-nvimd", nil)
      end
    end)
    return
  end

  send_now()
end

function M.disconnect()
  if reconnect_timer then
    pcall(function()
      reconnect_timer:stop()
      reconnect_timer:close()
    end)
    reconnect_timer = nil
  end
  close_pipe()
end

return M
