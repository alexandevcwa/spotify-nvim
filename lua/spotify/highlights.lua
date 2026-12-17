local M = {}

function M.setup()
  local groups = {
    SpotifyGreen = { fg = "#1DB954", bold = true },
    SpotifyPaused = { fg = "#7F849C" },
    SpotifyWarn = { fg = "#F9E2AF", bold = true },
    SpotifyLiked = { fg = "#F38BA8", bold = true },
    SpotifyTitle = { fg = "#CDD6F4", bold = true },
    SpotifyArtist = { fg = "#89B4FA", bold = true },
    SpotifyAlbum = { fg = "#A6ADC8", italic = true },
    SpotifyDevice = { fg = "#A6E3A1" },
    SpotifyProgressFilled = { fg = "#1DB954", bold = true },
    SpotifyProgressKnob = { fg = "#FFFFFF", bold = true },
    SpotifyProgressEmpty = { fg = "#45475A" },
    SpotifyBadgeOn = { fg = "#1DB954", bold = true },
    SpotifyBadgeOff = { fg = "#6C7086" },
    SpotifyTabActive = { fg = "#11111B", bg = "#1DB954", bold = true },
    SpotifyTabInactive = { fg = "#BAC2DE", bg = "#313244" },
    SpotifyRowCurrent = { fg = "#1DB954", bold = true },
    SpotifyKey = { fg = "#89DCEB", bold = true },
    SpotifyHint = { fg = "#BAC2DE" },
    SpotifyMuted = { fg = "#6C7086" },
    SpotifyBorder = { fg = "#1DB954" },
  }

  for name, spec in pairs(groups) do
    spec.default = true
    vim.api.nvim_set_hl(0, name, spec)
  end
end

return M
