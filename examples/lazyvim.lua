-- Archivo de integración para LazyVim: ~/.config/nvim/lua/plugins/spotify.lua
return {
  -- 1. Plugin principal spotify-nvim (motor asíncrono en Rust + UI nativa Lua)
  {
    dir = "~/Projects/Proyectos-Personales/spotify-nvim",
    name = "spotify-nvim",
    lazy = false,
    build = "cargo build --release",
    opts = {
      -- Opcional: pega aquí tu Client ID, usa SPOTIFY_CLIENT_ID, o ingrésalo al pulsar <leader>ma
      client_id = nil,
      callback_port = 8888, -- Redirect URI en Spotify Dashboard: http://127.0.0.1:8888/callback
      notify_on_track_change = true,
      statusline = {
        icon = "󰓇",
        play_icon = "",
        pause_icon = "",
        liked_icon = "",
        max_length = 42,
        show_progress = true,
        show_when_idle = false,
      },
      dashboard = {
        width = 94,
        height = 25,
        art_cols = 22,
        art_rows = 10,
        border = "rounded",
        use_snacks_image = false, -- Cambia a true si usas Kitty / Ghostty / WezTerm con Snacks.image
      },
    },
    keys = {
      { "<leader>mm", "<cmd>Spotify<cr>", desc = "󰓇 Abrir Spotify Dashboard" },
      { "<leader>m<space>", "<cmd>SpotifyPlayPause<cr>", desc = "/ Play / Pause" },
      { "<leader>mn", "<cmd>SpotifyNext<cr>", desc = "󰒭 Siguiente canción" },
      { "<leader>mp", "<cmd>SpotifyPrev<cr>", desc = "󰒮 Canción anterior" },
      { "<leader>ml", "<cmd>SpotifyLike<cr>", desc = " Like / Unlike canción actual" },
      { "<leader>ms", "<cmd>SpotifySearch<cr>", desc = " Buscar en Spotify (Snacks)" },
      { "<leader>mP", "<cmd>SpotifyPlaylists<cr>", desc = "󰓇 Mis Playlists" },
      { "<leader>mq", "<cmd>SpotifyQueue<cr>", desc = "󰲸 Cola de reproducción" },
      { "<leader>mf", "<cmd>SpotifyLiked<cr>", desc = " Canciones Favoritas" },
      { "<leader>mt", "<cmd>SpotifyTop<cr>", desc = "󰄧 Mis Top Tracks" },
      { "<leader>md", "<cmd>SpotifyDevices<cr>", desc = "󰓃 Dispositivos (Spotify Connect)" },
      { "<leader>m+", "<cmd>SpotifyVol +5<cr>", desc = " Subir volumen +5%" },
      { "<leader>m-", "<cmd>SpotifyVol -5<cr>", desc = " Bajar volumen -5%" },
      { "<leader>m>", "<cmd>SpotifySeek +10<cr>", desc = "󰈑 Adelantar +10s" },
      { "<leader>m<", "<cmd>SpotifySeek -10<cr>", desc = "󰈒 Retroceder -10s" },
      { "<leader>mS", "<cmd>SpotifyShuffle<cr>", desc = " Alternar Shuffle" },
      { "<leader>mr", "<cmd>SpotifyRepeat<cr>", desc = " Ciclar Repeat" },
      { "<leader>ma", "<cmd>SpotifyAuth<cr>", desc = "󰌋 Autenticar cuenta Spotify (PKCE)" },
    },
  },

  -- 2. Canción actual en la parte inferior derecha de LazyVim (lualine_x)
  {
    "nvim-lualine/lualine.nvim",
    optional = true,
    opts = function(_, opts)
      opts.sections = opts.sections or {}
      opts.sections.lualine_x = opts.sections.lualine_x or {}
      table.insert(opts.sections.lualine_x, 1, require("spotify.statusline").lualine_component())
    end,
  },

  -- 3. Grupo +music/spotify con icono en Which-Key (<leader>m)
  {
    "folke/which-key.nvim",
    optional = true,
    opts = {
      spec = {
        { "<leader>m", group = "music/spotify", icon = { icon = "󰓇 ", color = "green" } },
      },
    },
  },
}
