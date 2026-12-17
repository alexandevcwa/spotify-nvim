use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImageObject {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub width: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistSimplified {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumSimplified {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default)]
    pub images: Vec<ImageObject>,
    #[serde(default)]
    pub artists: Vec<ArtistSimplified>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShowSimplified {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub images: Vec<ImageObject>,
}

/// Raw track OR podcast episode returned by Spotify Web API (`/me/player?additional_types=track,episode`,
/// `/search`, `/playlists/{id}/tracks`, `/me/player/queue`, `/me/tracks`, etc.).
/// All fields use `#[serde(default)]` to stay resilient against 2026 Personal Tier field removals (e.g. `popularity`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawPlayableObject {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, rename = "type")]
    pub item_type: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub is_local: bool,
    // Track fields
    #[serde(default)]
    pub artists: Vec<ArtistSimplified>,
    #[serde(default)]
    pub album: Option<AlbumSimplified>,
    // Episode fields
    #[serde(default)]
    pub images: Vec<ImageObject>,
    #[serde(default)]
    pub show: Option<ShowSimplified>,
    #[serde(default)]
    pub release_date: Option<String>,
}

impl RawPlayableObject {
    pub fn into_track_info(self) -> TrackInfo {
        let is_episode = self.item_type == "episode" || (self.artists.is_empty() && self.show.is_some());

        let artist = if !self.artists.is_empty() {
            self.artists
                .iter()
                .map(|a| a.name.as_str())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        } else if let Some(show) = &self.show {
            show.publisher
                .clone()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| show.name.clone())
        } else {
            "Unknown Artist".to_string()
        };

        let album = if let Some(alb) = &self.album {
            alb.name.clone()
        } else if let Some(show) = &self.show {
            show.name.clone()
        } else {
            String::new()
        };

        let album_uri = self
            .album
            .as_ref()
            .and_then(|a| a.uri.clone())
            .or_else(|| self.show.as_ref().and_then(|s| s.uri.clone()));

        // Prefer ~300px medium image for crisp fast cover rendering, fallback to first image
        let cover_url = pick_best_image(
            self.album
                .as_ref()
                .map(|a| a.images.as_slice())
                .filter(|imgs| !imgs.is_empty())
                .or_else(|| {
                    if !self.images.is_empty() {
                        Some(self.images.as_slice())
                    } else {
                        self.show.as_ref().map(|s| s.images.as_slice())
                    }
                })
                .unwrap_or(&[]),
        );

        TrackInfo {
            id: self.id,
            name: if self.name.is_empty() {
                "Unknown Track".to_string()
            } else {
                self.name
            },
            artist,
            album,
            album_uri,
            uri: self.uri.unwrap_or_default(),
            duration_ms: self.duration_ms,
            cover_url,
            is_episode,
            is_local: self.is_local,
        }
    }
}

pub fn pick_best_image(images: &[ImageObject]) -> Option<String> {
    if images.is_empty() {
        return None;
    }
    images
        .iter()
        .find(|img| {
            img.width
                .map(|w| (200..=400).contains(&w))
                .unwrap_or(false)
        })
        .or_else(|| images.first())
        .map(|img| img.url.clone())
        .filter(|u| !u.is_empty())
}

/// Normalized track/episode payload sent over IPC to Neovim Lua UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub id: Option<String>,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub album_uri: Option<String>,
    pub uri: String,
    pub duration_ms: u64,
    pub cover_url: Option<String>,
    pub is_episode: bool,
    pub is_local: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_private_session: bool,
    #[serde(default)]
    pub is_restricted: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub device_type: String,
    #[serde(default)]
    pub volume_percent: Option<u8>,
    #[serde(default)]
    pub supports_volume: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaybackContext {
    #[serde(default, rename = "type")]
    pub context_type: String,
    #[serde(default)]
    pub uri: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlaybackState {
    #[serde(default)]
    pub device: Option<DeviceInfo>,
    #[serde(default)]
    pub repeat_state: String,
    #[serde(default)]
    pub shuffle_state: bool,
    #[serde(default)]
    pub context: Option<PlaybackContext>,
    #[serde(default)]
    pub progress_ms: Option<u64>,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub item: Option<RawPlayableObject>,
}

/// Complete, UI-ready player snapshot pushed in real time to all connected Neovim instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub authenticated: bool,
    pub has_client_id: bool,
    pub active: bool,
    pub is_playing: bool,
    pub shuffle_state: bool,
    pub repeat_state: String,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub volume_percent: u8,
    pub is_liked: bool,
    pub track: Option<TrackInfo>,
    pub device: Option<DeviceInfo>,
    pub context_uri: Option<String>,
    pub cover_png_path: Option<String>,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            authenticated: false,
            has_client_id: false,
            active: false,
            is_playing: false,
            shuffle_state: false,
            repeat_state: "off".to_string(),
            progress_ms: 0,
            duration_ms: 0,
            volume_percent: 100,
            is_liked: false,
            track: None,
            device: None,
            context_uri: None,
            cover_png_path: None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct DevicesEnvelope {
    #[serde(default)]
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Deserialize)]
pub struct RawQueueResponse {
    #[serde(default)]
    pub currently_playing: Option<RawPlayableObject>,
    #[serde(default)]
    pub queue: Vec<RawPlayableObject>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub currently_playing: Option<TrackInfo>,
    pub queue: Vec<TrackInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PagingObject<T> {
    #[serde(default)]
    pub items: Vec<T>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlaylistTracksRef {
    #[serde(default)]
    pub total: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlaylistOwner {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlaylistSimplified {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default)]
    pub collaborative: bool,
    #[serde(default)]
    pub owner: PlaylistOwner,
    #[serde(default)]
    pub tracks: Option<PlaylistTracksRef>,
    #[serde(default)]
    pub items: Option<PlaylistTracksRef>,
    #[serde(default)]
    pub images: Vec<ImageObject>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub uri: String,
    pub owner: String,
    pub total_tracks: u32,
    pub public: bool,
    pub collaborative: bool,
    pub cover_url: Option<String>,
}

impl RawPlaylistSimplified {
    pub fn into_info(self) -> PlaylistInfo {
        let total_tracks = self
            .tracks
            .or(self.items)
            .map(|t| t.total)
            .unwrap_or(0);
        let owner = self
            .owner
            .display_name
            .filter(|s| !s.is_empty())
            .unwrap_or(self.owner.id);
        PlaylistInfo {
            id: self.id,
            name: self.name,
            description: self.description.unwrap_or_default(),
            uri: self.uri,
            owner,
            total_tracks,
            public: self.public.unwrap_or(false),
            collaborative: self.collaborative,
            cover_url: pick_best_image(&self.images),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlaylistTrackItem {
    #[serde(default)]
    pub track: Option<RawPlayableObject>,
    #[serde(default)]
    pub item: Option<RawPlayableObject>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawSavedTrackItem {
    #[serde(default)]
    pub track: Option<RawPlayableObject>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawSavedAlbumItem {
    #[serde(default)]
    pub album: Option<AlbumSimplified>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlayHistoryItem {
    #[serde(default)]
    pub track: Option<RawPlayableObject>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CursorPaging<T> {
    #[serde(default)]
    pub items: Vec<T>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumInfo {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub uri: String,
    pub release_date: String,
    pub total_tracks: u32,
    pub cover_url: Option<String>,
}

impl AlbumSimplified {
    pub fn into_info(self) -> AlbumInfo {
        let artist = self
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        AlbumInfo {
            id: self.id.unwrap_or_default(),
            name: self.name,
            artist,
            uri: self.uri.unwrap_or_default(),
            release_date: self.release_date.unwrap_or_default(),
            total_tracks: self.total_tracks.unwrap_or(0),
            cover_url: pick_best_image(&self.images),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawArtistFull {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub images: Vec<ImageObject>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistInfo {
    pub id: String,
    pub name: String,
    pub uri: String,
    pub genres: Vec<String>,
    pub cover_url: Option<String>,
}

impl RawArtistFull {
    pub fn into_info(self) -> ArtistInfo {
        ArtistInfo {
            id: self.id,
            name: self.name,
            uri: self.uri,
            genres: self.genres,
            cover_url: pick_best_image(&self.images),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawSearchResponse {
    #[serde(default)]
    pub tracks: Option<PagingObject<Option<RawPlayableObject>>>,
    #[serde(default)]
    pub albums: Option<PagingObject<Option<AlbumSimplified>>>,
    #[serde(default)]
    pub artists: Option<PagingObject<Option<RawArtistFull>>>,
    #[serde(default)]
    pub playlists: Option<PagingObject<Option<RawPlaylistSimplified>>>,
    #[serde(default)]
    pub episodes: Option<PagingObject<Option<RawPlayableObject>>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchBundle {
    pub tracks: Vec<TrackInfo>,
    pub albums: Vec<AlbumInfo>,
    pub artists: Vec<ArtistInfo>,
    pub playlists: Vec<PlaylistInfo>,
    pub episodes: Vec<TrackInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlayCommand {
    #[serde(default)]
    pub uris: Option<Vec<String>>,
    #[serde(default)]
    pub context_uri: Option<String>,
    #[serde(default)]
    pub offset_uri: Option<String>,
    #[serde(default)]
    pub offset_position: Option<u32>,
    #[serde(default)]
    pub position_ms: Option<u64>,
    #[serde(default)]
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserProfile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_2026_track_and_episode_deserialization_without_popularity() {
        let track_json = r#"{
            "is_playing": true,
            "shuffle_state": false,
            "repeat_state": "context",
            "progress_ms": 134000,
            "device": {
                "id": "dev-1",
                "is_active": true,
                "name": "Linux Workstation",
                "type": "Computer",
                "volume_percent": 80,
                "supports_volume": true
            },
            "item": {
                "id": "trk-42",
                "name": "Veridis Quo",
                "uri": "spotify:track:trk-42",
                "type": "track",
                "duration_ms": 345000,
                "artists": [{"id": "art-1", "name": "Daft Punk"}],
                "album": {
                    "id": "alb-1",
                    "name": "Discovery",
                    "uri": "spotify:album:alb-1",
                    "images": [
                        {"url": "https://i.scdn.co/image/large", "width": 640, "height": 640},
                        {"url": "https://i.scdn.co/image/med", "width": 300, "height": 300}
                    ]
                }
            }
        }"#;

        let parsed: RawPlaybackState = serde_json::from_str(track_json).unwrap();
        assert!(parsed.is_playing);
        let info = parsed.item.unwrap().into_track_info();
        assert_eq!(info.name, "Veridis Quo");
        assert_eq!(info.artist, "Daft Punk");
        assert_eq!(info.album, "Discovery");
        assert_eq!(info.cover_url.as_deref(), Some("https://i.scdn.co/image/med"));
        assert!(!info.is_episode);

        let episode_json = r#"{
            "id": "ep-99",
            "name": "Rust Async Deep Dive",
            "uri": "spotify:episode:ep-99",
            "type": "episode",
            "duration_ms": 1800000,
            "show": {
                "name": "Rustacean Station",
                "publisher": "Community",
                "images": [{"url": "https://i.scdn.co/image/pod", "width": 300, "height": 300}]
            }
        }"#;
        let ep: RawPlayableObject = serde_json::from_str(episode_json).unwrap();
        let ep_info = ep.into_track_info();
        assert!(ep_info.is_episode);
        assert_eq!(ep_info.album, "Rustacean Station");
        assert_eq!(ep_info.artist, "Community");
    }

    #[test]
    fn test_search_response_tolerates_null_entries_in_playlists() {
        // Spotify API frequently returns `null` entries inside `playlists.items` array
        let search_json = r#"{
            "playlists": {
                "items": [
                    null,
                    {
                        "id": "pl-1",
                        "name": "Coding Focus",
                        "uri": "spotify:playlist:pl-1",
                        "owner": {"id": "spotify", "display_name": "Spotify"},
                        "tracks": {"total": 75}
                    }
                ],
                "total": 2,
                "limit": 10
            }
        }"#;
        let parsed: RawSearchResponse = serde_json::from_str(search_json).unwrap();
        let items: Vec<_> = parsed
            .playlists
            .unwrap()
            .items
            .into_iter()
            .flatten()
            .map(|p| p.into_info())
            .collect();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Coding Focus");
        assert_eq!(items[0].total_tracks, 75);
    }
}
