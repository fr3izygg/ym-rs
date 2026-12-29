use serde::Deserialize;

pub fn format_cover_url(uri: Option<&str>, size: &str) -> Option<String> {
    let raw = uri?.trim();
    if raw.is_empty() {
        return None;
    }
    let replaced = raw.replace("%%", size);
    if replaced.starts_with("http://") || replaced.starts_with("https://") {
        Some(replaced)
    } else {
        Some(format!("https://{replaced}"))
    }
}

#[derive(Debug, Clone)]
pub struct AccountInfo {
    pub uid: u64,
    #[allow(dead_code)]
    pub login: String,
    pub display_name: String,
    pub has_plus: bool,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    pub artist_list: Vec<(String, String)>,
    pub title: String,
    pub artists: String,
    pub album_title: String,
    pub duration_ms: u64,
    pub cover_uri: Option<String>,
    #[allow(dead_code)]
    pub available: bool,
    pub explicit: bool,
    pub r128_i: Option<f32>,
    pub r128_tp: Option<f32>,
}

impl Track {
    pub fn full_id(&self) -> String {
        match &self.album_id {
            Some(alb) if !alb.is_empty() => format!("{}:{}", self.id, alb),
            _ => self.id.clone(),
        }
    }

    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }

    pub fn format_duration(&self) -> String {
        format_ms(self.duration_ms)
    }

    /// Computes linear gain for EBU R128 loudness normalization to -14.0 LUFS with -0.5 dBTP ceiling.
    pub fn r128_gain_linear(&self) -> f32 {
        let Some(i_lufs) = self.r128_i else { return 1.0 };
        if !i_lufs.is_finite() || i_lufs < -60.0 || i_lufs > 6.0 {
            return 1.0;
        }
        let mut gain_db = (-14.0 - i_lufs).clamp(-12.0, 6.0);
        if let Some(tp) = self.r128_tp {
            if tp.is_finite() && tp > -30.0 && tp < 12.0 {
                let max_peak_gain = -0.5 - tp;
                if gain_db > max_peak_gain {
                    gain_db = max_peak_gain.clamp(-12.0, 6.0);
                }
            }
        }
        10.0f32.powf(gain_db / 20.0)
    }
}

pub fn format_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

pub fn format_total_duration(tracks: &[Track]) -> String {
    let total_secs: u64 = tracks.iter().map(|t| t.duration_ms / 1000).sum();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    if hours > 0 {
        format!("{hours} ч {mins} мин")
    } else {
        format!("{mins} мин")
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistSummary {
    pub uid: u64,
    pub kind: u64,
    #[allow(dead_code)]
    pub revision: u64,
    pub title: String,
    pub track_count: usize,
    pub cover_uri: Option<String>,
}

impl PlaylistSummary {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub struct ArtistSummary {
    pub id: String,
    pub name: String,
    pub cover_uri: Option<String>,
    #[allow(dead_code)]
    pub likes_count: Option<u64>,
}

impl ArtistSummary {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub struct AlbumSummary {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
    pub cover_uri: Option<String>,
    #[allow(dead_code)]
    pub track_count: Option<usize>,
}

impl AlbumSummary {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub struct LandingPlaylistCard {
    pub uid: u64,
    pub kind: u64,
    pub title: String,
    pub subtitle: String,
    pub cover_uri: Option<String>,
}

impl LandingPlaylistCard {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub enum RecentContextTarget {
    Likes,
    Playlist { uid: u64, kind: u64, title: String },
    Album { id: String, title: String },
    Artist { id: String, name: String },
}

#[derive(Debug, Clone)]
pub struct RecentContextItem {
    pub title: String,
    pub subtitle: String,
    pub cover_uri: Option<String>,
    pub is_circle: bool,
    pub target: RecentContextTarget,
}

impl RecentContextItem {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub struct ChartTrackEntry {
    pub position: usize,
    pub progress: String,
    pub track: Track,
}

#[derive(Debug, Clone, Default)]
pub struct HomeFeed {
    pub personal_playlists: Vec<LandingPlaylistCard>,
    pub recent_contexts: Vec<RecentContextItem>,
    pub new_releases: Vec<AlbumSummary>,
    pub chart_preview: Vec<ChartTrackEntry>,
}

#[derive(Debug, Clone)]
pub struct StationSummary {
    pub id: String,
    pub name: String,
    pub group: String,
    pub bg_color: (u8, u8, u8),
}

pub fn parse_hex_rgb(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        ) {
            return (r, g, b);
        }
    }
    (76, 86, 168)
}

#[derive(Debug, Clone)]
pub struct ArtistBriefInfo {
    pub id: String,
    pub name: String,
    pub cover_uri: Option<String>,
    pub likes_count: Option<u64>,
    pub popular_tracks: Vec<Track>,
    pub albums: Vec<AlbumSummary>,
    pub singles: Vec<AlbumSummary>,
    pub similar_artists: Vec<ArtistSummary>,
}

impl ArtistBriefInfo {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone)]
pub struct AlbumDetail {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub year: Option<i32>,
    pub cover_uri: Option<String>,
    pub tracks: Vec<Track>,
}

impl AlbumDetail {
    pub fn cover_url(&self, size: &str) -> Option<String> {
        format_cover_url(self.cover_uri.as_deref(), size)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchAllResult {
    pub tracks: Vec<Track>,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiEnvelope<T> {
    pub result: Option<T>,
    pub error: Option<ApiErrorBody>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiErrorBody {
    pub name: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatusResult {
    pub account: Option<RawAccount>,
    pub plus: Option<RawPlus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAccount {
    pub uid: Option<u64>,
    pub login: Option<String>,
    pub display_name: Option<String>,
    pub full_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawPlus {
    pub has_plus: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct LikesLibraryEnvelope {
    pub library: Option<LikesLibrary>,
}

#[derive(Debug, Deserialize)]
pub struct LikesLibrary {
    pub tracks: Option<Vec<LikedTrackShort>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LikedTrackShort {
    pub id: serde_json::Value,
    pub album_id: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct RawR128 {
    pub i: Option<f32>,
    pub tp: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawTrack {
    pub id: serde_json::Value,
    pub title: Option<String>,
    pub version: Option<String>,
    pub artists: Option<Vec<RawArtist>>,
    pub albums: Option<Vec<RawAlbum>>,
    pub duration_ms: Option<u64>,
    pub cover_uri: Option<String>,
    pub og_image: Option<String>,
    pub available: Option<bool>,
    pub content_warning: Option<String>,
    pub disclaimers: Option<Vec<String>>,
    pub r128: Option<RawR128>,
}

#[derive(Debug, Deserialize)]
pub struct RawArtist {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAlbum {
    pub id: Option<serde_json::Value>,
    pub title: Option<String>,
    pub cover_uri: Option<String>,
}

impl RawTrack {
    pub fn into_track(self) -> Track {
        let id = value_to_string(&self.id);
        let base_title = self.title.unwrap_or_else(|| "Без названия".to_string());
        let title = match self.version {
            Some(v) if !v.is_empty() => format!("{base_title} ({v})"),
            _ => base_title,
        };
        let raw_artists = self.artists.unwrap_or_default();
        let mut artist_list: Vec<(String, String)> = Vec::new();
        let mut artist_names: Vec<String> = Vec::new();
        for a in raw_artists {
            let aid = a.id.as_ref().map(value_to_string).unwrap_or_default();
            if let Some(name) = a.name.filter(|s| !s.trim().is_empty()) {
                artist_names.push(name.clone());
                if !aid.is_empty() {
                    artist_list.push((aid, name));
                }
            }
        }
        let artist_id = artist_list.first().map(|(id, _)| id.clone());
        let artists = if artist_names.is_empty() {
            "Неизвестный исполнитель".to_string()
        } else {
            artist_names.join(", ")
        };

        let first_album = self.albums.and_then(|mut a| {
            if a.is_empty() {
                None
            } else {
                Some(a.remove(0))
            }
        });
        let album_id = first_album
            .as_ref()
            .and_then(|a| a.id.as_ref().map(value_to_string));
        let album_title = first_album
            .as_ref()
            .and_then(|a| a.title.clone())
            .unwrap_or_default();
        let cover_uri = self
            .cover_uri
            .or_else(|| first_album.and_then(|a| a.cover_uri))
            .or(self.og_image);

        let explicit = self
            .content_warning
            .as_deref()
            .map(|w| w.eq_ignore_ascii_case("explicit"))
            .unwrap_or(false)
            || self
                .disclaimers
                .as_ref()
                .map(|d| d.iter().any(|s| s.eq_ignore_ascii_case("explicit")))
                .unwrap_or(false);

        let r128_i = self.r128.as_ref().and_then(|r| r.i);
        let r128_tp = self.r128.as_ref().and_then(|r| r.tp);

        Track {
            id,
            album_id,
            artist_id,
            artist_list,
            title,
            artists,
            album_title,
            duration_ms: self.duration_ms.unwrap_or(0),
            cover_uri,
            available: self.available.unwrap_or(true),
            explicit,
            r128_i,
            r128_tp,
        }
    }
}

pub fn value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCover {
    pub uri: Option<String>,
    pub items_uri: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawPlaylist {
    pub uid: Option<u64>,
    pub kind: Option<u64>,
    pub revision: Option<u64>,
    pub title: Option<String>,
    pub track_count: Option<usize>,
    pub cover: Option<RawCover>,
    pub og_image: Option<String>,
    pub tracks: Option<Vec<RawPlaylistTrackItem>>,
}

impl RawPlaylist {
    pub fn best_cover_uri(&self) -> Option<String> {
        if let Some(ref c) = self.cover {
            if let Some(ref u) = c.uri {
                if !u.is_empty() {
                    return Some(u.clone());
                }
            }
            if let Some(ref items) = c.items_uri {
                if let Some(first) = items.iter().find(|s| !s.is_empty()) {
                    return Some(first.clone());
                }
            }
        }
        self.og_image.clone().filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Deserialize)]
pub struct RawPlaylistTrackItem {
    pub track: Option<RawTrack>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WaveModel {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub station_id: Option<String>,
    #[serde(default)]
    pub seeds: Option<Vec<String>>,
    #[allow(dead_code)]
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotorTracksResult {
    #[serde(default)]
    pub radio_session_id: Option<String>,
    pub batch_id: Option<String>,
    pub sequence: Option<Vec<RotorSequenceItem>>,
    #[serde(default)]
    pub wave: Option<WaveModel>,
    #[serde(default)]
    pub terminated: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct RotorSequenceItem {
    pub track: Option<RawTrack>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadInfoItem {
    pub codec: String,
    pub bitrate_in_kbps: u32,
    pub download_info_url: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub direct: bool,
}

#[derive(Debug, Deserialize)]
pub struct DownloadSignJson {
    pub host: String,
    pub path: String,
    pub ts: String,
    pub s: String,
}
