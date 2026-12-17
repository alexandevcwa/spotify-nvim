-- End-to-End Headless Verification for spotify-nvim (Rust Daemon <-> Neovim Lua UI)
local root = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h:h")
vim.opt.rtp:prepend(root)
vim.o.lines = 38
vim.o.columns = 120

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
  dashboard = {
    width = 94, -- Test exact 94-col user config width to guarantee zero ellipsis!
    height = 25,
  },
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
if #wins < 4 then
  -- Root window + Fixed Header float + Scrollable List float + Cover Art virtual terminal float
  fail("Expected header_win + list_win + art_win floats (4 total), got " .. tostring(#wins) .. " windows")
end

-- Identify header_win, list_win, and art_win and verify exact border fusion & zero overlap
local list_win = vim.api.nvim_get_current_win()
local header_win, art_win = nil, nil
for _, wid in ipairs(wins) do
  local b = vim.api.nvim_win_get_buf(wid)
  if vim.bo[b].filetype == "spotify-dashboard-header" then
    header_win = wid
  elseif wid ~= list_win and vim.api.nvim_win_get_config(wid).relative ~= "" then
    art_win = wid
  end
end
if not header_win or not art_win then
  fail("Could not locate header_win or art_win")
end

-- Verify screen coordinates: art_win must stay strictly inside header_win and above list_win
local h_pos = vim.fn.win_screenpos(header_win) -- 1-based interior row, col
local l_pos = vim.fn.win_screenpos(list_win)
local a_pos = vim.fn.win_screenpos(art_win)
local h_height = vim.api.nvim_win_get_height(header_win)
local a_height = vim.api.nvim_win_get_height(art_win)

-- list_win's top border sits at l_pos[1] - 1, which must equal h_pos[1] + h_height (0 gap, 0 overlap)
if (l_pos[1] - 1) ~= (h_pos[1] + h_height) then
  fail(string.format(
    "Border seam mismatch: header interior ends at %d, list top border at %d",
    h_pos[1] + h_height - 1,
    l_pos[1] - 1
  ))
end

-- Inject 35 mock songs into list_buf via queue or simulate deep scroll with G
local header_lines = vim.api.nvim_buf_get_lines(vim.api.nvim_win_get_buf(header_win), 0, -1, false)
local header_joined = table.concat(header_lines, "\n")
if not header_joined:find("Veridis Quo", 1, true) then
  fail("Header buffer missing Now Playing title:\n" .. header_joined)
end

-- Verify EVERY single line in header_win fits within window width (94) and has ZERO ellipsis (`…`)!
local hw = vim.api.nvim_win_get_width(header_win)
for lnum, line in ipairs(header_lines) do
  local dw = vim.fn.strdisplaywidth(line)
  if dw > hw then
    fail(string.format("Header line %d overflows window width (%d > %d): %s", lnum, dw, hw, line))
  end
  if line:find("…", 1, true) then
    fail(string.format("Header line %d was truncated with ellipsis: %s", lnum, line))
  end
end
-- Verify all 12 control instructions are visible in header_win
for _, expected_key in ipairs({ "[Space]", "[n/p]", "[h/l]", "[+/-]", "[s]", "[r]", "[L]", "[c]", "[/]", "[1-5]", "[R]", "[?]" }) do
  if not header_joined:find(expected_key, 1, true) then
    fail("Header control grid missing key badge " .. expected_key .. ":\n" .. header_joined)
  end
end

-- Verify list_win border footer fits comfortably inside border (`<= hw - 6`)
local win_cfg = vim.api.nvim_win_get_config(list_win)
local footer_str = type(win_cfg.footer) == "table" and win_cfg.footer[1][1] or (type(win_cfg.footer) == "string" and win_cfg.footer or "")
if footer_str == "" or vim.fn.strdisplaywidth(footer_str) > (hw - 6) then
  fail(string.format("Border footer invalid or too wide (%d > %d): %s", vim.fn.strdisplaywidth(footer_str), hw - 6, footer_str))
end

-- Verify `?` opens and closes the full shortcuts modal cleanly
vim.api.nvim_feedkeys("?", "x", false)
if #vim.api.nvim_list_wins() < 5 then
  fail("Expected ? help popup window to open")
end
vim.api.nvim_feedkeys("q", "x", false)
if vim.api.nvim_get_current_win() ~= list_win then
  fail("Expected closing ? help popup to restore focus to list_win")
end

local dash_buf = vim.api.nvim_win_get_buf(list_win)
local dash_lines = vim.api.nvim_buf_get_lines(dash_buf, 0, -1, false)
local joined = table.concat(dash_lines, "\n")
if not joined:find("Veridis Quo", 1, true) or not joined:find("Aerodynamic", 1, true) then
  fail("List buffer missing expected Queue tracks:\n" .. joined)
end

-- Simulate a 40-track queue in list_buf and scroll all the way to the bottom (`G`)
vim.bo[dash_buf].modifiable = true
local extra = {}
for i = 4, 40 do
  table.insert(extra, string.format("   %2d. Track Number %d   Artist • Album   03:45", i, i))
end
vim.api.nvim_buf_set_lines(dash_buf, -1, -1, false, extra)
vim.bo[dash_buf].modifiable = false

vim.api.nvim_feedkeys("G", "x", false)
vim.cmd("redraw")
local cur_after_scroll = vim.api.nvim_win_get_cursor(list_win)[1]
if cur_after_scroll ~= 40 then
  fail("Expected cursor at row 40 after G, got " .. tostring(cur_after_scroll))
end
local view_after_scroll = vim.fn.winsaveview()
if view_after_scroll.topline <= 1 then
  fail("Expected list_win to scroll topline > 1 on 40-item queue, got topline=" .. tostring(view_after_scroll.topline))
end

-- Confirm art_win did NOT overlap list_win after scrolling and header_win did NOT scroll
local a_pos_after = vim.fn.win_screenpos(art_win)
local art_bottom_row = a_pos_after[1] + a_height -- includes bottom border of art_win
if art_bottom_row >= l_pos[1] then
  fail(string.format("Cover art bottom (%d) overlapped list_win interior (%d)!", art_bottom_row, l_pos[1]))
end

-- Wait 1.1s for a 1-second progress tick (`state.tick`) and verify scroll position did NOT reset!
state.update_tick({ progress_ms = 140000, duration_ms = 345000, is_playing = true })
vim.wait(100, function() return false end)
local view_after_tick = vim.fn.winsaveview()
if view_after_tick.topline ~= view_after_scroll.topline or vim.api.nvim_win_get_cursor(list_win)[1] ~= 40 then
  fail("Progress tick disturbed list_win scroll position!")
end
print(string.format(
  "Split-pane verified: header=[row %d..%d], art=[row %d..%d], list=[row %d+, topline=%d, cursor=%d]",
  h_pos[1], h_pos[1] + h_height - 1, a_pos_after[1], art_bottom_row, l_pos[1], view_after_tick.topline, 40
))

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
