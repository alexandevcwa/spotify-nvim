-- End-to-End Headless Verification for spotify-nvim (Rust Daemon <-> Neovim Lua UI)
local root = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h:h")
vim.opt.rtp:prepend(root)

local sock = string.format("/tmp/spotify-nvim-e2e-%d.sock", vim.fn.getpid())
local data_dir = string.format("/tmp/spotify-nvim-e2e-data-%d", vim.fn.getpid())
local cache_dir = string.format("/tmp/spotify-nvim-e2e-cache-%d", vim.fn.getpid())
local bin = root .. "/target/release/spotify-nvimd"

local function fail(msg)
  io.stderr:write("E2E FAILURE: " .. msg .. "\n")
  vim.cmd("cquit 1")
end

local function wait_until(timeout_ms, predicate)
  local ok = vim.wait(timeout_ms, predicate, 25)
  return ok
end

-- 1. Launch real compiled Rust daemon in mock mode over isolated Unix socket
vim.system({ bin, "--mock", "daemon" }, {
  detach = true,
  env = {
    SPOTIFY_NVIM_SOCKET = sock,
    SPOTIFY_NVIM_DATA_DIR = data_dir,
    SPOTIFY_NVIM_CACHE_DIR = cache_dir,
  },
})

-- Wait for socket file creation
if not wait_until(3000, function()
  return (vim.uv or vim.loop).fs_stat(sock) ~= nil
end) then
  fail("Daemon socket did not appear at " .. sock)
end

-- 2. Initialize plugin
local spotify = require("spotify")
local state = require("spotify.state")
local statusline = require("spotify.statusline")
local dashboard = require("spotify.ui.dashboard")
local ipc = require("spotify.ipc")

spotify.setup({
  socket_path = sock,
  notify_on_track_change = false,
})

-- 3. Wait for async IPC connection + initial push state hydration
if not wait_until(3000, function()
  return state.connected and state.snapshot.track ~= nil
end) then
  fail("Lua client failed to receive initial PlayerSnapshot from Rust daemon")
end

-- 4. Verify bottom-right Lualine statusline output
local sl_playing = statusline.get()
print("Lualine (playing): " .. sl_playing)
if not sl_playing:find("Veridis Quo", 1, true) or not sl_playing:find("Daft Punk", 1, true) then
  fail("Unexpected statusline string: " .. sl_playing)
end
if not sl_playing:find("", 1, true) or not sl_playing:find("", 1, true) then
  fail("Missing play or liked heart icons in statusline: " .. sl_playing)
end

-- 5. Verify optimistic Play/Pause toggle over IPC
vim.cmd("SpotifyPlayPause")
if not wait_until(2000, function()
  return state.snapshot.is_playing == false
end) then
  fail("Play/Pause toggle did not update Lua state to paused")
end
local sl_paused = statusline.get()
print("Lualine (paused):  " .. sl_paused)
if not sl_paused:find("", 1, true) then
  fail("Paused icon missing after toggle: " .. sl_paused)
end

-- 6. Open Floating Player Dashboard & verify layout + cover art + tabs
vim.cmd("Spotify")
if not dashboard.is_open() then
  fail("Dashboard window failed to open")
end

-- Wait for async Queue tab & cover art RPC responses
vim.wait(350, function()
  return false
end)

local wins = vim.api.nvim_list_wins()
if #wins < 3 then
  -- Root window + Main Dashboard float + Cover Art virtual terminal float
  fail("Expected main dashboard + docked cover art sub-window, got " .. tostring(#wins) .. " windows")
end

local dash_buf = vim.api.nvim_win_get_buf( vim.api.nvim_get_current_win() )
local dash_lines = vim.api.nvim_buf_get_lines(dash_buf, 0, -1, false)
local joined = table.concat(dash_lines, "\n")
if not joined:find("Veridis Quo", 1, true) or not joined:find("Aerodynamic", 1, true) then
  fail("Dashboard buffer missing expected Now Playing / Queue tracks:\n" .. joined)
end
print("Dashboard rendered " .. tostring(#dash_lines) .. " lines cleanly.")

-- Switch to Tab 2 (Playlists) and Tab 5 (Devices) via keymaps
vim.api.nvim_feedkeys("2", "x", false)
vim.wait(200, function() return false end)
local pl_joined = table.concat(vim.api.nvim_buf_get_lines(dash_buf, 0, -1, false), "\n")
if not pl_joined:find("Rust & Neovim Flow", 1, true) then
  fail("Playlists tab did not load mock playlist:\n" .. pl_joined)
end

vim.api.nvim_feedkeys("5", "x", false)
vim.wait(200, function() return false end)
local dev_joined = table.concat(vim.api.nvim_buf_get_lines(dash_buf, 0, -1, false), "\n")
if not dev_joined:find("Desktop%-Linux") then
  fail("Devices tab did not load Spotify Connect devices:\n" .. dev_joined)
end

-- Close dashboard and verify both main & cover art floats closed cleanly
dashboard.close()
if dashboard.is_open() then
  fail("Dashboard failed to close")
end

-- 7. Verify healthcheck runs without error
local h_ok, h_err = pcall(function()
  require("spotify.health").check()
end)
if not h_ok then
  fail("health.check threw error: " .. tostring(h_err))
end

-- 8. Shut down test daemon cleanly
local shutdown_done = false
ipc.request("daemon.shutdown", {}, function()
  shutdown_done = true
end)
wait_until(1500, function()
  return shutdown_done
end)
vim.fn.delete(data_dir, "rf")
vim.fn.delete(cache_dir, "rf")

print("ALL E2E HEADLESS NEOVIM + RUST IPC VERIFICATIONS PASSED!")
vim.cmd("qall!")
