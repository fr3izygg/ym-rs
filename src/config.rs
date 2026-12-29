use crate::crypto::LyricLine;
use crate::models::Track;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTrack {
    pub id: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    #[serde(default)]
    pub artist_list: Vec<(String, String)>,
    pub title: String,
    pub artists: String,
    pub album_title: String,
    pub duration_ms: u64,
    pub cover_uri: Option<String>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub r128_i: Option<f32>,
    #[serde(default)]
    pub r128_tp: Option<f32>,
}

impl From<&Track> for SavedTrack {
    fn from(t: &Track) -> Self {
        Self {
            id: t.id.clone(),
            album_id: t.album_id.clone(),
            artist_id: t.artist_id.clone(),
            artist_list: t.artist_list.clone(),
            title: t.title.clone(),
            artists: t.artists.clone(),
            album_title: t.album_title.clone(),
            duration_ms: t.duration_ms,
            cover_uri: t.cover_uri.clone(),
            explicit: t.explicit,
            r128_i: t.r128_i,
            r128_tp: t.r128_tp,
        }
    }
}

impl From<SavedTrack> for Track {
    fn from(s: SavedTrack) -> Self {
        let mut artist_list = s.artist_list;
        if artist_list.is_empty() {
            if let Some(ref aid) = s.artist_id {
                if !aid.is_empty() {
                    artist_list.push((aid.clone(), s.artists.clone()));
                }
            }
        }
        Self {
            id: s.id,
            album_id: s.album_id,
            artist_id: s.artist_id,
            artist_list,
            title: s.title,
            artists: s.artists,
            album_title: s.album_title,
            duration_ms: s.duration_ms,
            cover_uri: s.cover_uri,
            available: true,
            explicit: s.explicit,
            r128_i: s.r128_i,
            r128_tp: s.r128_tp,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedLyrics {
    pub source: String,
    pub is_synced: bool,
    pub lines: Vec<LyricLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub id: String,
    pub title: String,
    pub source: String, // "IMPORT" | "SC" | "YT" | "STATS"
    pub tracks: Vec<SavedTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub token: String,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub prefer_flac: bool,
    /// When true, replaces censored / explicit Yandex streams with uncensored originals (override or SC/YT)
    #[serde(default)]
    pub uncensored_mode: bool,
    /// 0 = Яндекс 2026, 1 = Графит, 2 = Светлая
    #[serde(default)]
    pub theme_mode: u8,
    /// 0..=8 preset index, 255 = custom
    #[serde(default)]
    pub eq_preset: u8,
    #[serde(default)]
    pub eq_bands: [f32; 5],
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub crossfade_enabled: bool,
    #[serde(default = "default_crossfade_secs")]
    pub crossfade_secs: u8,
    #[serde(default)]
    pub discord_rpc: bool,
    #[serde(default = "default_true")]
    pub normalize_loudness: bool,
    #[serde(default = "default_true")]
    pub auto_external_fallback: bool,
    #[serde(default)]
    pub audio_device: Option<String>,
    #[serde(default = "default_speed")]
    pub playback_speed: f32,
    #[serde(default)]
    pub reverb_enabled: bool,
    #[serde(default)]
    pub lyrics_offsets_ms: HashMap<String, i64>,
    #[serde(default)]
    pub last_track: Option<SavedTrack>,
    #[serde(default)]
    pub last_position_ms: u64,
    #[serde(default)]
    pub last_queue: Vec<SavedTrack>,
    #[serde(default)]
    pub win_x: Option<i32>,
    #[serde(default)]
    pub win_y: Option<i32>,
    #[serde(default)]
    pub win_w: Option<i32>,
    #[serde(default)]
    pub win_h: Option<i32>,
    #[serde(default)]
    pub recent_searches: Vec<String>,
    #[serde(default)]
    pub history: Vec<SavedTrack>,
    #[serde(default)]
    pub downloaded_meta: Vec<SavedTrack>,
    #[serde(default)]
    pub custom_playlists: Vec<LocalPlaylist>,
}

fn default_volume() -> f32 {
    0.75
}

fn default_crossfade_secs() -> u8 {
    3
}

fn default_true() -> bool {
    true
}

fn default_speed() -> f32 {
    1.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            volume: default_volume(),
            prefer_flac: false,
            uncensored_mode: false,
            theme_mode: 0,
            eq_preset: 0,
            eq_bands: [0.0; 5],
            minimize_to_tray: false,
            crossfade_enabled: false,
            crossfade_secs: default_crossfade_secs(),
            discord_rpc: false,
            normalize_loudness: true,
            auto_external_fallback: true,
            audio_device: None,
            playback_speed: 1.0,
            reverb_enabled: false,
            lyrics_offsets_ms: HashMap::new(),
            last_track: None,
            last_position_ms: 0,
            last_queue: Vec::new(),
            win_x: None,
            win_y: None,
            win_w: None,
            win_h: None,
            recent_searches: Vec::new(),
            history: Vec::new(),
            downloaded_meta: Vec::new(),
            custom_playlists: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn app_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ym-rs")
    }

    pub fn config_path() -> PathBuf {
        Self::app_dir().join("config.json")
    }

    pub fn downloads_dir() -> PathBuf {
        Self::app_dir().join("downloads")
    }

    pub fn covers_dir() -> PathBuf {
        Self::app_dir().join("covers")
    }

    pub fn lyrics_dir() -> PathBuf {
        Self::app_dir().join("lyrics")
    }

    fn cover_cache_path(url: &str) -> PathBuf {
        let digest = Md5::digest(url.as_bytes());
        let mut hex = String::with_capacity(32);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Self::covers_dir().join(format!("{hex}.img"))
    }

    pub fn read_cached_cover(url: &str) -> Option<Vec<u8>> {
        let p = Self::cover_cache_path(url);
        let data = fs::read(p).ok()?;
        if data.len() > 64 { Some(data) } else { None }
    }

    pub fn write_cached_cover(url: &str, bytes: &[u8]) {
        if bytes.len() < 64 || bytes.len() > 1_500_000 {
            return;
        }
        let dir = Self::covers_dir();
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::write(Self::cover_cache_path(url), bytes);
        }
    }

    /// Keeps disk cover cache strictly under 25 MB by evicting oldest entries.
    pub fn prune_cover_cache() {
        let dir = Self::covers_dir();
        let Ok(rd) = fs::read_dir(&dir) else { return };
        let mut items: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total = 0u64;
        for ent in rd.flatten() {
            if let Ok(m) = ent.metadata() {
                if m.is_file() {
                    let sz = m.len();
                    total = total.saturating_add(sz);
                    let mt = m.modified().unwrap_or(std::time::UNIX_EPOCH);
                    items.push((ent.path(), sz, mt));
                }
            }
        }
        const MAX_BYTES: u64 = 25 * 1024 * 1024;
        if total <= MAX_BYTES {
            return;
        }
        items.sort_by_key(|x| x.2);
        for (p, sz, _) in items {
            if total <= MAX_BYTES * 80 / 100 {
                break;
            }
            if fs::remove_file(p).is_ok() {
                total = total.saturating_sub(sz);
            }
        }
    }

    pub fn read_cached_lyrics(track_id: &str) -> Option<CachedLyrics> {
        let safe: String = track_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if safe.is_empty() {
            return None;
        }
        let raw = fs::read_to_string(Self::lyrics_dir().join(format!("{safe}.json"))).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn write_cached_lyrics(track_id: &str, source: &str, is_synced: bool, lines: &[LyricLine]) {
        if lines.is_empty() {
            return;
        }
        let safe: String = track_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if safe.is_empty() {
            return;
        }
        let dir = Self::lyrics_dir();
        if fs::create_dir_all(&dir).is_ok() {
            let entry = CachedLyrics {
                source: source.to_string(),
                is_synced,
                lines: lines.to_vec(),
            };
            if let Ok(json) = serde_json::to_string(&entry) {
                let _ = fs::write(dir.join(format!("{safe}.json")), json);
            }
        }
    }

    pub fn uncensored_overrides_path() -> PathBuf {
        Self::app_dir().join("uncensored_overrides.json")
    }

    /// Looks up a user-supplied uncensored audio override (local path or direct URL) for `track_id`.
    pub fn lookup_uncensored_override(track_id: &str) -> Option<String> {
        let raw = fs::read_to_string(Self::uncensored_overrides_path()).ok()?;
        let map: HashMap<String, String> = serde_json::from_str(&raw).ok()?;
        map.get(track_id).cloned().filter(|s| !s.trim().is_empty())
    }

    pub fn save_uncensored_override(track_id: &str, source: &str) -> Result<(), String> {
        let path = Self::uncensored_overrides_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("dir error: {e}"))?;
        }
        let mut map: HashMap<String, String> = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        map.insert(track_id.to_string(), source.trim().to_string());
        let json = serde_json::to_string_pretty(&map).map_err(|e| format!("json error: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write error: {e}"))
    }

    pub fn remove_uncensored_override(track_id: &str) -> Result<(), String> {
        let path = Self::uncensored_overrides_path();
        let mut map: HashMap<String, String> = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        map.remove(track_id);
        let json = serde_json::to_string_pretty(&map).map_err(|e| format!("json error: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write error: {e}"))
    }

    pub fn count_uncensored_overrides() -> usize {
        fs::read_to_string(Self::uncensored_overrides_path())
            .ok()
            .and_then(|raw| serde_json::from_str::<HashMap<String, String>>(&raw).ok())
            .map(|m| m.len())
            .unwrap_or(0)
    }

    pub fn find_downloaded_track(track_id: &str) -> Option<PathBuf> {
        let dir = Self::downloads_dir();
        for ext in ["flac", "mp3", "aac", "m4a", "ogg"] {
            let p = dir.join(format!("{track_id}.{ext}"));
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    pub fn list_downloaded_track_ids() -> HashSet<String> {
        let mut set = HashSet::new();
        if let Ok(rd) = fs::read_dir(Self::downloads_dir()) {
            for ent in rd.flatten() {
                if let Some(stem) = ent.path().file_stem().and_then(|s| s.to_str()) {
                    set.insert(stem.to_string());
                }
            }
        }
        set
    }

    pub fn downloads_cache_bytes() -> u64 {
        let mut total = 0u64;
        if let Ok(rd) = fs::read_dir(Self::downloads_dir()) {
            for ent in rd.flatten() {
                if let Ok(m) = ent.metadata() {
                    if m.is_file() {
                        total = total.saturating_add(m.len());
                    }
                }
            }
        }
        total
    }

    pub fn clear_downloads_cache() -> Result<usize, String> {
        let dir = Self::downloads_dir();
        if !dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        let rd = fs::read_dir(&dir).map_err(|e| format!("read_dir: {e}"))?;
        for ent in rd.flatten() {
            if ent.path().is_file() && fs::remove_file(ent.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<Self>(&raw) {
                cfg.volume = cfg.volume.clamp(0.0, 1.0);
                cfg.theme_mode = cfg.theme_mode.min(2);
                cfg.crossfade_secs = cfg.crossfade_secs.clamp(1, 8);
                cfg.playback_speed = cfg.playback_speed.clamp(0.5, 2.0);
                for b in &mut cfg.eq_bands {
                    *b = b.clamp(-12.0, 12.0);
                }
                cfg.recent_searches.truncate(8);
                cfg.history.truncate(40);
                cfg.last_queue.truncate(30);
                cfg.downloaded_meta.truncate(500);
                return cfg;
            }
        }
        Self::default()
    }

    pub fn push_history(&mut self, track: &Track) {
        self.history.retain(|t| t.id != track.id);
        self.history.insert(0, SavedTrack::from(track));
        self.history.truncate(40);
    }

    pub fn record_downloaded_track(&mut self, track: &Track) {
        self.downloaded_meta.retain(|t| t.id != track.id);
        self.downloaded_meta.insert(0, SavedTrack::from(track));
        self.downloaded_meta.truncate(500);
    }

    pub fn push_search(&mut self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            return;
        }
        self.recent_searches.retain(|s| !s.eq_ignore_ascii_case(q));
        self.recent_searches.insert(0, q.to_string());
        self.recent_searches.truncate(8);
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create config dir: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize error: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("failed to write config: {e}"))
    }
}
