use serde::{Deserialize, Deserializer, Serialize};

/// Deserializes explicit JSON `null` (as well as missing fields when paired with `#[serde(default)]`)
/// into `T::default()` (`""`, `false`, `0`, empty struct, etc.).
pub fn null_to_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Deserializes a JSON array that may itself be `null` (e.g. `"images": null` on empty Spotify playlists)
/// OR contain `null` elements inside the sequence (e.g. `"items": [null, {...}]`) into a clean `Vec<T>`.
pub fn vec_skip_nulls<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let opt = Option::<Vec<Option<T>>>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default().into_iter().flatten().collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImageObject {
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumSimplified {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub images: Vec<ImageObject>,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub artists: Vec<ArtistSimplified>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShowSimplified {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub images: Vec<ImageObject>,
}

/// Raw track OR podcast episode returned by Spotify Web API (`/me/player?additional_types=track,episode`,
/// `/search`, `/playlists/{id}/items`, `/me/player/queue`, `/me/tracks`, etc.).
/// All fields tolerate both omission and explicit `null` values per 2026 Personal Tier responses.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawPlayableObject {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, rename = "type", deserialize_with = "null_to_default")]
    pub item_type: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub duration_ms: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub is_local: bool,
    // Track fields
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub artists: Vec<ArtistSimplified>,
    #[serde(default)]
    pub album: Option<AlbumSimplified>,
    // Episode fields
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub images: Vec<ImageObject>,
    #[serde(default)]
    pub show: Option<ShowSimplified>,
    #[serde(default)]
    pub release_date: Option<String>,
}

impl RawPlayableObject {
    pub fn into_track_info(self) -> TrackInfo {
        let is_episode =
            self.item_type == "episode" || (self.artists.is_empty() && self.show.is_some());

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
        .filter(|img| !img.url.is_empty())
        .find(|img| img.width.map(|w| (200..=400).contains(&w)).unwrap_or(false))
        .or_else(|| images.iter().find(|img| !img.url.is_empty()))
        .map(|img| img.url.clone())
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub is_active: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub is_private_session: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub is_restricted: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, rename = "type", deserialize_with = "null_to_default")]
    pub device_type: String,
    #[serde(default)]
    pub volume_percent: Option<u8>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub supports_volume: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaybackContext {
    #[serde(default, rename = "type", deserialize_with = "null_to_default")]
    pub context_type: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub uri: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackDisallows {
    #[serde(default, deserialize_with = "null_to_default")]
    pub toggling_shuffle: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub toggling_repeat_context: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub toggling_repeat_track: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub seeking: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlaybackActions {
    #[serde(default, deserialize_with = "null_to_default")]
    pub disallows: PlaybackDisallows,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlaybackState {
    #[serde(default)]
    pub device: Option<DeviceInfo>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub repeat_state: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub shuffle_state: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub smart_shuffle: bool,
    #[serde(default)]
    pub context: Option<PlaybackContext>,
    #[serde(default)]
    pub progress_ms: Option<u64>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub is_playing: bool,
    #[serde(default)]
    pub item: Option<RawPlayableObject>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub actions: PlaybackActions,
}

/// Complete, UI-ready player snapshot pushed in real time to all connected Neovim instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub authenticated: bool,
    pub has_client_id: bool,
    pub active: bool,
    pub is_playing: bool,
    pub shuffle_state: bool,
    #[serde(default)]
    pub smart_shuffle: bool,
    pub repeat_state: String,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub volume_percent: u8,
    pub is_liked: bool,
    pub track: Option<TrackInfo>,
    pub device: Option<DeviceInfo>,
    pub context_uri: Option<String>,
    pub cover_png_path: Option<String>,
    #[serde(default)]
    pub disallows: PlaybackDisallows,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            authenticated: false,
            has_client_id: false,
            active: false,
            is_playing: false,
            shuffle_state: false,
            smart_shuffle: false,
            repeat_state: "off".to_string(),
            progress_ms: 0,
            duration_ms: 0,
            volume_percent: 100,
            is_liked: false,
            track: None,
            device: None,
            context_uri: None,
            cover_png_path: None,
            disallows: PlaybackDisallows::default(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct DevicesEnvelope {
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RawQueueResponse {
    #[serde(default)]
    pub currently_playing: Option<RawPlayableObject>,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub queue: Vec<RawPlayableObject>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub currently_playing: Option<TrackInfo>,
    pub queue: Vec<TrackInfo>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct PagingObject<T> {
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub items: Vec<T>,
}

impl<T> Default for PagingObject<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlaylistTracksRef {
    #[serde(default, deserialize_with = "null_to_default")]
    pub total: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlaylistOwner {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RawPlaylistSimplified {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub uri: String,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub collaborative: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub owner: PlaylistOwner,
    #[serde(default)]
    pub tracks: Option<PlaylistTracksRef>,
    #[serde(default)]
    pub items: Option<PlaylistTracksRef>,
    /// Spotify returns `"images": null` (not `[]`) when a user playlist is empty or has no cover art!
    #[serde(default, deserialize_with = "vec_skip_nulls")]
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
        let total_tracks = self.tracks.or(self.items).map(|t| t.total).unwrap_or(0);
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

#[derive(Debug, Clone, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct CursorPaging<T> {
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub items: Vec<T>,
}

impl<T> Default for CursorPaging<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub uri: String,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
    pub genres: Vec<String>,
    #[serde(default, deserialize_with = "vec_skip_nulls")]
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
    pub tracks: Option<PagingObject<RawPlayableObject>>,
    #[serde(default)]
    pub albums: Option<PagingObject<AlbumSimplified>>,
    #[serde(default)]
    pub artists: Option<PagingObject<RawArtistFull>>,
    #[serde(default)]
    pub playlists: Option<PagingObject<RawPlaylistSimplified>>,
    #[serde(default)]
    pub episodes: Option<PagingObject<RawPlayableObject>>,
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
    #[serde(default, deserialize_with = "null_to_default")]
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
        assert_eq!(
            info.cover_url.as_deref(),
            Some("https://i.scdn.co/image/med")
        );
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
            .map(|p| p.into_info())
            .collect();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Coding Focus");
        assert_eq!(items[0].total_tracks, 75);
    }

    #[test]
    fn test_me_playlists_with_null_images_and_null_fields() {
        // Regression test for exact Spotify GET /me/playlists payload where empty playlists return `"images": null`
        let me_playlists_json = r#"{
            "href": "https://api.spotify.com/v1/me/playlists?offset=0&limit=50",
            "limit": 50,
            "next": null,
            "offset": 0,
            "previous": null,
            "total": 2,
            "items": [
                {
                    "collaborative": false,
                    "description": null,
                    "external_urls": {"spotify": "https://open.spotify.com/playlist/empty123"},
                    "href": "https://api.spotify.com/v1/playlists/empty123",
                    "id": "empty123",
                    "images": null,
                    "name": "Mi Playlist Vacía",
                    "owner": {"display_name": null, "id": "rmachicm"},
                    "primary_color": null,
                    "public": false,
                    "snapshot_id": "abc",
                    "items": {"href": "https://api.spotify.com/v1/playlists/empty123/items", "total": 0},
                    "tracks": null,
                    "type": "playlist",
                    "uri": "spotify:playlist:empty123"
                },
                null
            ]
        }"#;

        let page: PagingObject<RawPlaylistSimplified> =
            serde_json::from_str(me_playlists_json).unwrap();
        assert_eq!(page.items.len(), 1);
        let pl = page.items.into_iter().next().unwrap().into_info();
        assert_eq!(pl.id, "empty123");
        assert_eq!(pl.name, "Mi Playlist Vacía");
        assert_eq!(pl.owner, "rmachicm");
        assert_eq!(pl.total_tracks, 0);
        assert_eq!(pl.cover_url, None);
    }

    #[test]
    fn test_playback_state_smart_shuffle_and_disallows() {
        let state_json = r#"{
            "is_playing": true,
            "shuffle_state": true,
            "smart_shuffle": true,
            "repeat_state": "off",
            "context": null,
            "actions": {
                "disallows": {
                    "toggling_shuffle": true,
                    "toggling_repeat_context": true,
                    "toggling_repeat_track": false
                }
            }
        }"#;
        let parsed: RawPlaybackState = serde_json::from_str(state_json).unwrap();
        assert!(parsed.smart_shuffle);
        assert!(parsed.actions.disallows.toggling_shuffle);
        assert!(parsed.actions.disallows.toggling_repeat_context);
        assert!(!parsed.actions.disallows.toggling_repeat_track);
    }
}
