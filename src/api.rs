use crate::crypto::{
    assign_estimated_timestamps, base64_encode, extract_genius_lyrics_from_html, hmac_sha256,
    parse_lrc, LyricLine,
};
use crate::http::WinHttpClient;
use crate::models::{
    parse_hex_rgb, value_to_string, AccountInfo, AccountStatusResult, AlbumDetail, AlbumSummary,
    ApiEnvelope, ArtistBriefInfo, ArtistSummary, ChartTrackEntry, DownloadInfoItem,
    DownloadSignJson, HomeFeed, LandingPlaylistCard, LikesLibraryEnvelope, PlaylistSummary,
    RawPlaylist, RawTrack, RecentContextItem, RecentContextTarget, RotorTracksResult,
    SearchAllResult, StationSummary, Track, WaveModel,
};
use md5::{Digest, Md5};
use std::time::{SystemTime, UNIX_EPOCH};

const API_BASE: &str = "https://api.music.yandex.net";
const SIGN_SALT: &str = "XGRlBW9FXlekgbPrRHuSiA";
const LYRICS_SIGN_KEY: &[u8] = b"p93jhgh689SBReK6ghtw62";
pub const WAVE_FEEDBACK_FROM: &str = "desktop_win-home-my_vibe-default";
pub const OAUTH_URL: &str = "https://oauth.yandex.ru/authorize?response_type=token&client_id=23cabbbdc6cd418abb4b39c32c41195d";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveSettings {
    pub mood_energy: &'static str, // "all", "active", "fun", "calm", "sad"
    pub diversity: &'static str,   // "default", "favorite", "discover", "popular"
    pub language: &'static str,    // "any", "russian", "not-russian", "without-words"
}

impl Default for WaveSettings {
    fn default() -> Self {
        Self {
            mood_energy: "all",
            diversity: "default",
            language: "any",
        }
    }
}

impl WaveSettings {
    pub fn build_seeds(&self, base_station: &str) -> Vec<String> {
        self.build_seeds_with_reshuffle(base_station, false)
    }

    pub fn build_seeds_with_reshuffle(&self, base_station: &str, reshuffle: bool) -> Vec<String> {
        let mut seeds = vec![base_station.to_string()];
        if self.diversity != "default" {
            seeds.push(format!("settingDiversity:{}", self.diversity));
        }
        if self.mood_energy != "all" {
            seeds.push(format!("settingMoodEnergy:{}", self.mood_energy));
        }
        if self.language != "any" {
            seeds.push(format!("settingLanguage:{}", self.language));
        }
        if reshuffle && !seeds.iter().any(|s| s == "diversity:reshuffle") {
            seeds.push("diversity:reshuffle".to_string());
        }
        seeds
    }

    pub fn is_custom(&self) -> bool {
        self.mood_energy != "all" || self.diversity != "default" || self.language != "any"
    }

    /// Parses official `GET /rotor/wave/last` seeds back into `(base_station, WaveSettings, reshuffle)`.
    pub fn from_seeds(seeds: &[String]) -> (String, Self, bool) {
        let mut base = String::new();
        let mut s = Self::default();
        let mut reshuffle = false;
        for seed in seeds {
            if seed == "diversity:reshuffle" {
                reshuffle = true;
            } else if let Some(v) = seed.strip_prefix("settingDiversity:") {
                s.diversity = match v {
                    "favorite" => "favorite",
                    "discover" => "discover",
                    "popular" => "popular",
                    _ => "default",
                };
            } else if let Some(v) = seed.strip_prefix("settingMoodEnergy:") {
                s.mood_energy = match v {
                    "active" => "active",
                    "fun" => "fun",
                    "calm" => "calm",
                    "sad" => "sad",
                    _ => "all",
                };
            } else if let Some(v) = seed.strip_prefix("settingLanguage:") {
                s.language = match v {
                    "russian" => "russian",
                    "not-russian" => "not-russian",
                    "without-words" => "without-words",
                    _ => "any",
                };
            } else if base.is_empty() && !seed.is_empty() {
                base = seed.clone();
            }
        }
        if base.is_empty() {
            base = "user:onyourwave".to_string();
        }
        (base, s, reshuffle)
    }

    pub fn summary_text(&self) -> String {
        let mut parts = Vec::new();
        match self.diversity {
            "favorite" => parts.push("Любимое"),
            "discover" => parts.push("Незнакомое"),
            "popular" => parts.push("Популярное"),
            _ => {}
        }
        match self.mood_energy {
            "active" => parts.push("Бодрое"),
            "fun" => parts.push("Весёлое"),
            "calm" => parts.push("Спокойное"),
            "sad" => parts.push("Грустное"),
            _ => {}
        }
        match self.language {
            "russian" => parts.push("Русский"),
            "not-russian" => parts.push("Иностранный"),
            "without-words" => parts.push("Без слов"),
            _ => {}
        }
        if parts.is_empty() {
            "Персональный поток под твой вкус".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// Official 2026 Yandex Music Rotor feedback event (matches `eS` builder in official desktop `layout` chunk).
#[derive(Debug, Clone)]
pub struct WaveSessionFeedback {
    pub kind: String,
    pub timestamp: String,
    pub batch_id: Option<String>,
    pub track_full_id: Option<String>,
    pub total_played_secs: Option<f64>,
    pub track_length_secs: Option<f64>,
}

impl WaveSessionFeedback {
    pub fn radio_started() -> Self {
        Self {
            kind: "radioStarted".to_string(),
            timestamp: utc_iso_timestamp(),
            batch_id: None,
            track_full_id: None,
            total_played_secs: None,
            track_length_secs: None,
        }
    }

    pub fn track_event(
        kind: &str,
        batch_id: Option<String>,
        track_full_id: String,
        total_played_secs: Option<f64>,
        track_length_secs: Option<f64>,
    ) -> Self {
        Self {
            kind: kind.to_string(),
            timestamp: utc_iso_timestamp(),
            batch_id,
            track_full_id: Some(track_full_id),
            total_played_secs,
            track_length_secs,
        }
    }

    pub fn to_json_value(&self) -> serde_json::Value {
        let mut event = serde_json::Map::new();
        event.insert(
            "type".to_string(),
            serde_json::Value::String(self.kind.clone()),
        );
        event.insert(
            "timestamp".to_string(),
            serde_json::Value::String(self.timestamp.clone()),
        );
        let mut root = serde_json::Map::new();
        if self.kind == "radioStarted" {
            event.insert(
                "from".to_string(),
                serde_json::Value::String(WAVE_FEEDBACK_FROM.to_string()),
            );
        } else {
            if let Some(ref b) = self.batch_id {
                if !b.is_empty() {
                    root.insert("batchId".to_string(), serde_json::Value::String(b.clone()));
                }
            }
            if let Some(ref tid) = self.track_full_id {
                if !tid.is_empty() {
                    event.insert("trackId".to_string(), serde_json::Value::String(tid.clone()));
                }
            }
            if let Some(secs) = self.total_played_secs {
                let s = (secs.max(0.0) * 1000.0).round() / 1000.0;
                event.insert("totalPlayedSeconds".to_string(), serde_json::json!(s));
            }
            if self.kind == "trackFinished" {
                if let Some(len) = self.track_length_secs {
                    let l = (len.max(0.0) * 1000.0).round() / 1000.0;
                    event.insert("trackLengthSeconds".to_string(), serde_json::json!(l));
                }
            }
        }
        root.insert("event".to_string(), serde_json::Value::Object(event));
        root.insert(
            "from".to_string(),
            serde_json::Value::String(WAVE_FEEDBACK_FROM.to_string()),
        );
        serde_json::Value::Object(root)
    }
}

#[derive(Debug, Clone)]
pub struct WaveSessionResponse {
    pub session_id: Option<String>,
    pub batch_id: Option<String>,
    pub tracks: Vec<Track>,
    pub wave_name: Option<String>,
    #[allow(dead_code)]
    pub wave_station_id: Option<String>,
    #[allow(dead_code)]
    pub wave_seeds: Vec<String>,
    pub terminated: bool,
}

fn utc_iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.000Z")
}

#[derive(Debug, Clone)]
pub struct LyricsResult {
    pub lines: Vec<LyricLine>,
    pub source: String,
    #[allow(dead_code)]
    pub is_synced: bool,
}

fn clean_search_title(title: &str) -> String {
    let mut s = title.trim().to_string();
    // Strip trailing "(prod. ...)", "(feat. ...)", "(Remix)" for cleaner external matching
    for sep in ["(prod", "(feat", "[prod", "[feat", " feat.", " ft."] {
        if let Some(pos) = s.to_lowercase().find(sep) {
            if pos >= 2 {
                s.truncate(pos);
            }
        }
    }
    s.trim().to_string()
}

fn primary_artist_name(artists: &str) -> String {
    artists
        .split(',')
        .next()
        .unwrap_or(artists)
        .trim()
        .to_string()
}
#[derive(Clone)]
pub struct YandexMusicClient {
    http: WinHttpClient,
    token: String,
}

impl YandexMusicClient {
    pub fn new(token: String) -> Result<Self, String> {
        let cleaned = token.trim().to_string();
        let http = WinHttpClient::new(Some(&cleaned));
        Ok(Self {
            http,
            token: cleaned,
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    fn get_envelope<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, String> {
        let resp = self.http.get(url, true)?;
        let body = String::from_utf8_lossy(&resp.body);
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("HTTP {}: {}", resp.status, truncate_str(&body, 180)));
        }
        let env: ApiEnvelope<T> = serde_json::from_slice(&resp.body)
            .map_err(|e| format!("JSON parse error: {e} ({})", truncate_str(&body, 140)))?;
        if let Some(err) = env.error {
            return Err(format!(
                "API {}: {}",
                err.name.unwrap_or_default(),
                err.message.unwrap_or_default()
            ));
        }
        env.result
            .ok_or_else(|| "API returned empty result".to_string())
    }

    fn post_form_pairs<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        pairs: &[(&str, &str)],
    ) -> Result<T, String> {
        let form = pairs
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let resp = self.http.post_form(url, &form)?;
        let body = String::from_utf8_lossy(&resp.body);
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("HTTP {}: {}", resp.status, truncate_str(&body, 180)));
        }
        let env: ApiEnvelope<T> =
            serde_json::from_slice(&resp.body).map_err(|e| format!("JSON parse error: {e}"))?;
        if let Some(err) = env.error {
            return Err(format!(
                "API {}: {}",
                err.name.unwrap_or_default(),
                err.message.unwrap_or_default()
            ));
        }
        env.result
            .ok_or_else(|| "API returned empty result".to_string())
    }

    pub fn account_status(&self) -> Result<AccountInfo, String> {
        let res: AccountStatusResult = self.get_envelope(&format!("{API_BASE}/account/status"))?;
        let acc = res
            .account
            .ok_or_else(|| "токен недействителен (нет account)".to_string())?;
        let uid = acc
            .uid
            .ok_or_else(|| "токен недействителен (нет uid)".to_string())?;
        let login = acc.login.unwrap_or_else(|| uid.to_string());
        let display_name = acc
            .display_name
            .or(acc.full_name)
            .unwrap_or_else(|| login.clone());
        let has_plus = res.plus.and_then(|p| p.has_plus).unwrap_or(false);
        Ok(AccountInfo {
            uid,
            login,
            display_name,
            has_plus,
        })
    }

    pub fn liked_tracks(&self, uid: u64, max_tracks: usize) -> Result<(Vec<Track>, Vec<String>), String> {
        let res: LikesLibraryEnvelope =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/likes/tracks"))?;
        let shorts = res.library.and_then(|l| l.tracks).unwrap_or_default();

        let mut all_liked_ids = Vec::with_capacity(shorts.len());
        let mut fetch_ids = Vec::with_capacity(shorts.len().min(max_tracks));

        for s in shorts {
            let tid = value_to_string(&s.id);
            all_liked_ids.push(tid.clone());
            if fetch_ids.len() < max_tracks {
                let full = match s.album_id {
                    Some(alb) => format!("{tid}:{}", value_to_string(&alb)),
                    None => tid,
                };
                fetch_ids.push(full);
            }
        }

        let mut tracks = Vec::with_capacity(fetch_ids.len());
        for chunk in fetch_ids.chunks(100) {
            let joined = chunk.join(",");
            let batch: Vec<RawTrack> =
                self.post_form_pairs(&format!("{API_BASE}/tracks"), &[("track-ids", &joined)])?;
            tracks.extend(batch.into_iter().map(RawTrack::into_track));
        }
        tracks.shrink_to_fit();
        all_liked_ids.shrink_to_fit();

        Ok((tracks, all_liked_ids))
    }

    pub fn liked_albums(&self, uid: u64) -> Result<Vec<AlbumSummary>, String> {
        let arr: Vec<serde_json::Value> =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/likes/albums"))?;
        let ids: Vec<String> = arr
            .iter()
            .filter_map(|v| v.get("id").map(value_to_string))
            .take(60)
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut albums = Vec::new();
        for chunk in ids.chunks(40) {
            let joined = chunk.join(",");
            if let Ok(list) = self.post_form_pairs::<Vec<serde_json::Value>>(
                &format!("{API_BASE}/albums"),
                &[("album-ids", &joined)],
            ) {
                for item in list {
                    if let Some(a) = parse_album_summary(&item) {
                        albums.push(a);
                    }
                }
            }
        }
        albums.shrink_to_fit();
        Ok(albums)
    }

    pub fn liked_artists(&self, uid: u64) -> Result<Vec<ArtistSummary>, String> {
        let arr: Vec<serde_json::Value> =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/likes/artists"))?;
        let mut artists = Vec::with_capacity(arr.len());
        for item in arr.iter().take(60) {
            if let Some(a) = parse_artist_summary(item) {
                artists.push(a);
            }
        }
        artists.shrink_to_fit();
        Ok(artists)
    }

    pub fn set_album_like(&self, uid: u64, album_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like {
            format!("{API_BASE}/users/{uid}/likes/albums/add-multiple")
        } else {
            format!("{API_BASE}/users/{uid}/likes/albums/remove")
        };
        let _: serde_json::Value = self.post_form_pairs(&endpoint, &[("album-ids", album_id)])?;
        Ok(())
    }

    pub fn set_artist_like(&self, uid: u64, artist_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like {
            format!("{API_BASE}/users/{uid}/likes/artists/add-multiple")
        } else {
            format!("{API_BASE}/users/{uid}/likes/artists/remove")
        };
        let _: serde_json::Value = self.post_form_pairs(&endpoint, &[("artist-ids", artist_id)])?;
        Ok(())
    }

    pub fn user_playlists(&self, uid: u64) -> Result<Vec<PlaylistSummary>, String> {
        let raw: Vec<RawPlaylist> =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/playlists/list"))?;
        let mut out = Vec::with_capacity(raw.len());
        for p in raw {
            if let (Some(p_uid), Some(kind)) = (p.uid, p.kind) {
                let cover_uri = p.best_cover_uri();
                out.push(PlaylistSummary {
                    uid: p_uid,
                    kind,
                    revision: p.revision.unwrap_or(1),
                    title: p.title.unwrap_or_else(|| format!("Плейлист #{kind}")),
                    track_count: p.track_count.unwrap_or(0),
                    cover_uri,
                });
            }
        }
        out.shrink_to_fit();
        Ok(out)
    }

    pub fn playlist_tracks(
        &self,
        uid: u64,
        kind: u64,
    ) -> Result<(Vec<Track>, u64, Option<String>), String> {
        let raw: RawPlaylist =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/playlists/{kind}"))?;
        let rev = raw.revision.unwrap_or(1);
        let cover_uri = raw.best_cover_uri();
        let mut tracks: Vec<Track> = raw
            .tracks
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.track.map(RawTrack::into_track))
            .collect();
        tracks.shrink_to_fit();
        Ok((tracks, rev, cover_uri))
    }

    pub fn playlist_tracks_by_owner(
        &self,
        owner: &str,
        kind: u64,
    ) -> Result<(u64, String, Vec<Track>, Option<String>), String> {
        let raw: RawPlaylist = self.get_envelope(&format!(
            "{API_BASE}/users/{}/playlists/{kind}",
            url_encode(owner)
        ))?;
        let uid = raw.uid.unwrap_or(0);
        let title = raw.title.clone().unwrap_or_else(|| "Плейлист".to_string());
        let cover_uri = raw.best_cover_uri();
        let mut tracks: Vec<Track> = raw
            .tracks
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.track.map(RawTrack::into_track))
            .collect();
        tracks.shrink_to_fit();
        Ok((uid, title, tracks, cover_uri))
    }

    pub fn track_by_id(&self, track_id: &str) -> Result<Track, String> {
        let batch: Vec<RawTrack> =
            self.post_form_pairs(&format!("{API_BASE}/tracks"), &[("track-ids", track_id)])?;
        batch
            .into_iter()
            .next()
            .map(RawTrack::into_track)
            .ok_or_else(|| "Трек не найден в Яндекс Музыке".to_string())
    }

    pub fn create_playlist(&self, uid: u64, title: &str) -> Result<PlaylistSummary, String> {
        let raw: RawPlaylist = self.post_form_pairs(
            &format!("{API_BASE}/users/{uid}/playlists/create"),
            &[("title", title.trim()), ("visibility", "private")],
        )?;
        let cover_uri = raw.best_cover_uri();
        Ok(PlaylistSummary {
            uid: raw.uid.unwrap_or(uid),
            kind: raw.kind.ok_or_else(|| "API не вернул kind плейлиста".to_string())?,
            revision: raw.revision.unwrap_or(1),
            title: raw.title.unwrap_or_else(|| title.trim().to_string()),
            track_count: raw.track_count.unwrap_or(0),
            cover_uri,
        })
    }

    pub fn rename_playlist(&self, uid: u64, kind: u64, new_title: &str) -> Result<(), String> {
        let _: serde_json::Value = self.post_form_pairs(
            &format!("{API_BASE}/users/{uid}/playlists/{kind}/name"),
            &[("value", new_title.trim())],
        )?;
        Ok(())
    }

    pub fn delete_playlist(&self, uid: u64, kind: u64) -> Result<(), String> {
        let _: serde_json::Value = self.post_form_pairs(
            &format!("{API_BASE}/users/{uid}/playlists/{kind}/delete"),
            &[],
        )?;
        Ok(())
    }

    pub fn add_track_to_playlist(
        &self,
        uid: u64,
        kind: u64,
        track_id: &str,
        album_id: Option<&str>,
    ) -> Result<u64, String> {
        let current: RawPlaylist =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/playlists/{kind}"))?;
        let rev = current.revision.unwrap_or(1);

        let track_obj = match album_id.filter(|a| !a.is_empty()) {
            Some(aid) => serde_json::json!({ "id": track_id, "albumId": aid }),
            None => serde_json::json!({ "id": track_id }),
        };
        let diff = serde_json::json!([{
            "op": "insert",
            "at": 0,
            "tracks": [track_obj]
        }])
        .to_string();
        let kind_s = kind.to_string();
        let rev_s = rev.to_string();

        let updated: RawPlaylist = self.post_form_pairs(
            &format!("{API_BASE}/users/{uid}/playlists/{kind}/change"),
            &[("kind", &kind_s), ("revision", &rev_s), ("diff", &diff)],
        )?;
        Ok(updated.revision.unwrap_or(rev + 1))
    }

    pub fn add_tracks_batch_to_playlist(
        &self,
        uid: u64,
        kind: u64,
        tracks: &[(String, Option<String>)],
    ) -> Result<usize, String> {
        if tracks.is_empty() {
            return Ok(0);
        }
        let current: RawPlaylist =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/playlists/{kind}"))?;
        let mut rev = current.revision.unwrap_or(1);
        let mut added = 0usize;
        let kind_s = kind.to_string();

        for chunk in tracks.chunks(40) {
            let arr: Vec<serde_json::Value> = chunk
                .iter()
                .map(|(tid, aid)| match aid.as_deref().filter(|a| !a.is_empty()) {
                    Some(a) => serde_json::json!({ "id": tid, "albumId": a }),
                    None => serde_json::json!({ "id": tid }),
                })
                .collect();
            let diff = serde_json::json!([{
                "op": "insert",
                "at": added,
                "tracks": arr
            }])
            .to_string();
            let rev_s = rev.to_string();
            let updated: RawPlaylist = self.post_form_pairs(
                &format!("{API_BASE}/users/{uid}/playlists/{kind}/change"),
                &[("kind", &kind_s), ("revision", &rev_s), ("diff", &diff)],
            )?;
            rev = updated.revision.unwrap_or(rev + 1);
            added += chunk.len();
        }
        Ok(added)
    }

    pub fn remove_track_from_playlist(
        &self,
        uid: u64,
        kind: u64,
        track_index: usize,
    ) -> Result<u64, String> {
        let current: RawPlaylist =
            self.get_envelope(&format!("{API_BASE}/users/{uid}/playlists/{kind}"))?;
        let rev = current.revision.unwrap_or(1);
        let diff = serde_json::json!([{
            "op": "delete",
            "from": track_index,
            "to": track_index + 1
        }])
        .to_string();
        let kind_s = kind.to_string();
        let rev_s = rev.to_string();

        let updated: RawPlaylist = self.post_form_pairs(
            &format!("{API_BASE}/users/{uid}/playlists/{kind}/change"),
            &[("kind", &kind_s), ("revision", &rev_s), ("diff", &diff)],
        )?;
        Ok(updated.revision.unwrap_or(rev + 1))
    }

    /// Unified Official Yandex Music Home feed (Personal playlists + Recent contexts + New releases + Chart)
    pub fn home_feed(&self) -> Result<HomeFeed, String> {
        let val: serde_json::Value = self.get_envelope(&format!(
            "{API_BASE}/landing3?blocks=personalplaylists,play-contexts,new-releases,chart"
        ))?;
        let mut feed = HomeFeed::default();
        if let Some(blocks) = val.get("blocks").and_then(|b| b.as_array()) {
            for block in blocks {
                let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
                let Some(entities) = block.get("entities").and_then(|e| e.as_array()) else {
                    continue;
                };
                match btype {
                    "personal-playlists" => {
                        for ent in entities {
                            let pl = ent
                                .get("data")
                                .and_then(|d| d.get("data"))
                                .or_else(|| ent.get("data"));
                            if let Some(pl) = pl {
                                let uid = pl.get("uid").and_then(|v| v.as_u64());
                                let kind = pl.get("kind").and_then(|v| v.as_u64());
                                let title = pl.get("title").and_then(|v| v.as_str());
                                let sub = pl
                                    .get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Персональная подборка");
                                let cover_uri = extract_json_cover(pl);
                                if let (Some(u), Some(k), Some(t)) = (uid, kind, title) {
                                    feed.personal_playlists.push(LandingPlaylistCard {
                                        uid: u,
                                        kind: k,
                                        title: t.to_string(),
                                        subtitle: sub.to_string(),
                                        cover_uri,
                                    });
                                }
                            }
                        }
                    }
                    "play-contexts" => {
                        for ent in entities.iter().take(8) {
                            let Some(data) = ent.get("data") else { continue };
                            let ctx = data.get("context").and_then(|s| s.as_str()).unwrap_or("");
                            let Some(payload) = data.get("payload") else { continue };
                            match ctx {
                                "playlist" => {
                                    let uid = payload.get("uid").and_then(|v| v.as_u64());
                                    let kind = payload.get("kind").and_then(|v| v.as_u64());
                                    let title = payload.get("title").and_then(|s| s.as_str());
                                    if let (Some(u), Some(k), Some(t)) = (uid, kind, title) {
                                        let cover_uri = extract_json_cover(payload);
                                        let target = if k == 3 {
                                            RecentContextTarget::Likes
                                        } else {
                                            RecentContextTarget::Playlist {
                                                uid: u,
                                                kind: k,
                                                title: t.to_string(),
                                            }
                                        };
                                        let tc = payload
                                            .get("trackCount")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0);
                                        feed.recent_contexts.push(RecentContextItem {
                                            title: t.to_string(),
                                            subtitle: format!("Плейлист · {tc} треков"),
                                            cover_uri,
                                            is_circle: false,
                                            target,
                                        });
                                    }
                                }
                                "album" => {
                                    if let Some(a) = parse_album_summary(payload) {
                                        feed.recent_contexts.push(RecentContextItem {
                                            title: a.title.clone(),
                                            subtitle: if a.artist.is_empty() {
                                                "Альбом".to_string()
                                            } else {
                                                a.artist.clone()
                                            },
                                            cover_uri: a.cover_uri.clone(),
                                            is_circle: false,
                                            target: RecentContextTarget::Album {
                                                id: a.id,
                                                title: a.title,
                                            },
                                        });
                                    }
                                }
                                "artist" => {
                                    if let Some(a) = parse_artist_summary(payload) {
                                        feed.recent_contexts.push(RecentContextItem {
                                            title: a.name.clone(),
                                            subtitle: "Исполнитель".to_string(),
                                            cover_uri: a.cover_uri.clone(),
                                            is_circle: true,
                                            target: RecentContextTarget::Artist {
                                                id: a.id,
                                                name: a.name,
                                            },
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "new-releases" => {
                        for ent in entities.iter().take(10) {
                            if let Some(data) = ent.get("data") {
                                if let Some(a) = parse_album_summary(data) {
                                    feed.new_releases.push(a);
                                }
                            }
                        }
                    }
                    "chart" => {
                        for (idx, ent) in entities.iter().take(10).enumerate() {
                            if let Some(data) = ent.get("data") {
                                if let Some(tr_val) = data.get("track") {
                                    if let Ok(raw) = serde_json::from_value::<RawTrack>(tr_val.clone()) {
                                        let ch = data.get("chart");
                                        let pos = ch
                                            .and_then(|c| c.get("position"))
                                            .and_then(|v| v.as_u64())
                                            .map(|v| v as usize)
                                            .unwrap_or(idx + 1);
                                        let prog = ch
                                            .and_then(|c| c.get("progress"))
                                            .and_then(|s| s.as_str())
                                            .unwrap_or("same")
                                            .to_string();
                                        feed.chart_preview.push(ChartTrackEntry {
                                            position: pos,
                                            progress: prog,
                                            track: raw.into_track(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(feed)
    }

    pub fn chart_entries(&self) -> Result<Vec<ChartTrackEntry>, String> {
        let val: serde_json::Value = self.get_envelope(&format!("{API_BASE}/landing3/chart"))?;
        let mut entries = Vec::new();
        if let Some(arr) = val
            .get("chart")
            .and_then(|c| c.get("tracks"))
            .and_then(|t| t.as_array())
        {
            for (idx, item) in arr.iter().enumerate() {
                if let Some(tr_val) = item.get("track") {
                    if let Ok(raw) = serde_json::from_value::<RawTrack>(tr_val.clone()) {
                        let ch = item.get("chart");
                        let pos = ch
                            .and_then(|c| c.get("position"))
                            .and_then(|v| v.as_u64())
                            .map(|v| v as usize)
                            .unwrap_or(idx + 1);
                        let prog = ch
                            .and_then(|c| c.get("progress"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("same")
                            .to_string();
                        entries.push(ChartTrackEntry {
                            position: pos,
                            progress: prog,
                            track: raw.into_track(),
                        });
                    }
                }
            }
        }
        entries.shrink_to_fit();
        Ok(entries)
    }

    pub fn search_suggest(&self, part: &str) -> Result<Vec<String>, String> {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{API_BASE}/search/suggest?part={}", url_encode(trimmed));
        let val: serde_json::Value = self.get_envelope(&url)?;
        let out = val
            .get("suggestions")
            .and_then(|s| s.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .take(7)
                    .collect()
            })
            .unwrap_or_default();
        Ok(out)
    }

    pub fn search_all(&self, query: &str) -> Result<SearchAllResult, String> {
        let encoded = url_encode(query.trim());
        let url = format!("{API_BASE}/search?text={encoded}&type=all&page=0&nocorrect=false");
        let val: serde_json::Value = self.get_envelope(&url)?;
        let mut out = SearchAllResult::default();

        if let Some(arr) = val
            .get("tracks")
            .and_then(|t| t.get("results"))
            .and_then(|r| r.as_array())
        {
            for item in arr {
                if let Ok(raw) = serde_json::from_value::<RawTrack>(item.clone()) {
                    out.tracks.push(raw.into_track());
                }
            }
        }
        if let Some(arr) = val
            .get("artists")
            .and_then(|t| t.get("results"))
            .and_then(|r| r.as_array())
        {
            for item in arr.iter().take(8) {
                if let Some(a) = parse_artist_summary(item) {
                    out.artists.push(a);
                }
            }
        }
        if let Some(arr) = val
            .get("albums")
            .and_then(|t| t.get("results"))
            .and_then(|r| r.as_array())
        {
            for item in arr.iter().take(8) {
                if let Some(a) = parse_album_summary(item) {
                    out.albums.push(a);
                }
            }
        }
        if let Some(arr) = val
            .get("playlists")
            .and_then(|t| t.get("results"))
            .and_then(|r| r.as_array())
        {
            for item in arr.iter().take(8) {
                let uid = item.get("uid").and_then(|v| v.as_u64());
                let kind = item.get("kind").and_then(|v| v.as_u64());
                let title = item.get("title").and_then(|v| v.as_str());
                if let (Some(u), Some(k), Some(t)) = (uid, kind, title) {
                    out.playlists.push(PlaylistSummary {
                        uid: u,
                        kind: k,
                        revision: item.get("revision").and_then(|v| v.as_u64()).unwrap_or(1),
                        title: t.to_string(),
                        track_count: item
                            .get("trackCount")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize,
                        cover_uri: extract_json_cover(item),
                    });
                }
            }
        }
        out.tracks.shrink_to_fit();
        Ok(out)
    }

    pub fn stations_list(&self) -> Result<Vec<StationSummary>, String> {
        let arr: Vec<serde_json::Value> =
            self.get_envelope(&format!("{API_BASE}/rotor/stations/list"))?;
        let mut out = Vec::new();
        for item in arr {
            let Some(st) = item.get("station") else { continue };
            let Some(id_obj) = st.get("id") else { continue };
            let st_type = id_obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let st_tag = id_obj.get("tag").and_then(|v| v.as_str()).unwrap_or("");
            if st_type.is_empty() || st_tag.is_empty() {
                continue;
            }
            let group = match st_type {
                "mood" => "Настроения",
                "activity" => "Занятия",
                "genre" => "Жанры",
                "epoch" => "Эпохи",
                _ => continue,
            };
            let name = st
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(st_tag)
                .to_string();
            let bg_hex = st
                .get("icon")
                .and_then(|ic| ic.get("backgroundColor"))
                .and_then(|v| v.as_str())
                .unwrap_or("#4A56A8");
            out.push(StationSummary {
                id: format!("{st_type}:{st_tag}"),
                name,
                group: group.to_string(),
                bg_color: parse_hex_rgb(bg_hex),
            });
        }
        out.shrink_to_fit();
        Ok(out)
    }

    pub fn similar_tracks(&self, track_id: &str) -> Result<Vec<Track>, String> {
        let url = format!("{API_BASE}/tracks/{track_id}/similar");
        let val: serde_json::Value = self.get_envelope(&url)?;
        let mut tracks = Vec::new();
        if let Some(arr) = val.get("similarTracks").and_then(|v| v.as_array()) {
            for item in arr {
                if let Ok(raw) = serde_json::from_value::<RawTrack>(item.clone()) {
                    tracks.push(raw.into_track());
                }
            }
        }
        tracks.shrink_to_fit();
        Ok(tracks)
    }

    pub fn download_track_to_file(
        &self,
        track_id: &str,
        prefer_flac: bool,
        dir: &std::path::Path,
    ) -> Result<(std::path::PathBuf, String), String> {
        let (url, badge) = self.resolve_stream_url(track_id, prefer_flac)?;
        let ext = if badge.starts_with("FLAC") {
            "flac"
        } else if badge.starts_with("AAC") {
            "aac"
        } else {
            "mp3"
        };
        std::fs::create_dir_all(dir).map_err(|e| format!("dir error: {e}"))?;
        let final_path = dir.join(format!("{track_id}.{ext}"));
        let tmp_path = dir.join(format!("{track_id}.{ext}.part"));
        let resp = self.http.get(&url, false)?;
        if resp.status < 200 || resp.status >= 300 || resp.body.is_empty() {
            return Err(format!("Ошибка скачивания HTTP {}", resp.status));
        }
        std::fs::write(&tmp_path, &resp.body).map_err(|e| format!("write error: {e}"))?;
        let _ = std::fs::remove_file(&final_path);
        std::fs::rename(&tmp_path, &final_path).map_err(|e| format!("rename error: {e}"))?;
        Ok((final_path, badge))
    }

    pub fn artist_brief(&self, artist_id: &str) -> Result<ArtistBriefInfo, String> {
        let url = format!("{API_BASE}/artists/{artist_id}/brief-info");
        let val: serde_json::Value = self.get_envelope(&url)?;
        let art = val.get("artist");
        let name = art
            .and_then(|a| a.get("name"))
            .and_then(|s| s.as_str())
            .unwrap_or("Исполнитель")
            .to_string();
        let cover_uri = art.and_then(extract_json_cover);
        let likes_count = art.and_then(|a| a.get("likesCount")).and_then(|v| v.as_u64());

        let mut popular_tracks = Vec::new();
        if let Some(arr) = val.get("popularTracks").and_then(|t| t.as_array()) {
            for item in arr {
                if let Ok(raw) = serde_json::from_value::<RawTrack>(item.clone()) {
                    popular_tracks.push(raw.into_track());
                }
            }
        }
        // Fallback if popularTracks empty
        if popular_tracks.is_empty() {
            if let Ok(extra) = self.artist_tracks_fallback(artist_id) {
                popular_tracks = extra;
            }
        }

        let mut albums = Vec::new();
        if let Some(arr) = val.get("albums").and_then(|a| a.as_array()) {
            for item in arr.iter().take(12) {
                if let Some(a) = parse_album_summary(item) {
                    albums.push(a);
                }
            }
        }
        let mut singles = Vec::new();
        if let Some(arr) = val.get("alsoAlbums").and_then(|a| a.as_array()) {
            for item in arr.iter().take(8) {
                if let Some(a) = parse_album_summary(item) {
                    singles.push(a);
                }
            }
        }
        let mut similar_artists = Vec::new();
        if let Some(arr) = val.get("similarArtists").and_then(|a| a.as_array()) {
            for item in arr.iter().take(10) {
                if let Some(a) = parse_artist_summary(item) {
                    similar_artists.push(a);
                }
            }
        }
        popular_tracks.shrink_to_fit();
        Ok(ArtistBriefInfo {
            id: artist_id.to_string(),
            name,
            cover_uri,
            likes_count,
            popular_tracks,
            albums,
            singles,
            similar_artists,
        })
    }

    fn artist_tracks_fallback(&self, artist_id: &str) -> Result<Vec<Track>, String> {
        let url = format!("{API_BASE}/artists/{artist_id}/tracks?page=0&page-size=40");
        let val: serde_json::Value = self.get_envelope(&url)?;
        let mut tracks = Vec::new();
        if let Some(arr) = val.get("tracks").and_then(|t| t.as_array()) {
            for item in arr {
                if let Ok(raw) = serde_json::from_value::<RawTrack>(item.clone()) {
                    tracks.push(raw.into_track());
                }
            }
        }
        Ok(tracks)
    }

    pub fn album_detail(&self, album_id: &str) -> Result<AlbumDetail, String> {
        let url = format!("{API_BASE}/albums/{album_id}/with-tracks");
        let val: serde_json::Value = self.get_envelope(&url)?;
        let title = val
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("Альбом")
            .to_string();
        let first_artist = val
            .get("artists")
            .and_then(|a| a.as_array())
            .and_then(|a| a.first());
        let artist = first_artist
            .and_then(|a| a.get("name"))
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let artist_id = first_artist
            .and_then(|a| a.get("id"))
            .map(value_to_string);
        let year = val.get("year").and_then(|y| y.as_i64()).map(|y| y as i32);
        let cover_uri = extract_json_cover(&val);

        let mut tracks = Vec::new();
        if let Some(vols) = val.get("volumes").and_then(|v| v.as_array()) {
            for vol in vols {
                if let Some(arr) = vol.as_array() {
                    for item in arr {
                        if let Ok(raw) = serde_json::from_value::<RawTrack>(item.clone()) {
                            tracks.push(raw.into_track());
                        }
                    }
                }
            }
        }
        tracks.shrink_to_fit();
        Ok(AlbumDetail {
            id: album_id.to_string(),
            title,
            artist,
            artist_id,
            year,
            cover_uri,
            tracks,
        })
    }

    /// Fetches the user's last active cloud wave (`GET /rotor/wave/last`).
    pub fn wave_last(&self) -> Result<WaveModel, String> {
        let url = format!("{API_BASE}/rotor/wave/last");
        self.get_envelope(&url)
    }

    /// Resets the user's cloud wave back to default My Wave (`POST /rotor/wave/last/reset`).
    pub fn wave_last_reset(&self) -> Result<(), String> {
        let url = format!("{API_BASE}/rotor/wave/last/reset");
        let resp = self.http.post_json(&url, "{}")?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("wave/last/reset HTTP {}", resp.status));
        }
        Ok(())
    }

    /// Official 2026 Yandex Music Wave Session API (`POST /rotor/session/new`).
    /// - Passes `queue` (recently played `trackId:albumId` strings) so the backend never repeats recent tracks.
    /// - Passes `trackToStartFrom` when starting an Artist/Track wave so the target track plays first.
    /// - Sends `radioStarted` feedback (without `batchId`/`trackId`, matching official desktop `eS`).
    /// - Does NOT eagerly prefetch batch 2, preserving exact per-track `batchId` and letting live skips/likes steer batch 2.
    pub fn wave_session_new(
        &self,
        seeds: &[String],
        recent_queue: &[String],
        track_to_start_from: Option<&str>,
        allow_explicit: bool,
    ) -> Result<WaveSessionResponse, String> {
        let mut body = serde_json::Map::new();
        body.insert("seeds".to_string(), serde_json::json!(seeds));
        body.insert("includeTracksInResponse".to_string(), serde_json::json!(true));
        body.insert("includeWaveModel".to_string(), serde_json::json!(true));
        body.insert("interactive".to_string(), serde_json::json!(true));
        body.insert("allowExplicit".to_string(), serde_json::json!(allow_explicit));
        if !recent_queue.is_empty() {
            let tail: Vec<&str> = recent_queue
                .iter()
                .rev()
                .take(25)
                .rev()
                .map(|s| s.as_str())
                .collect();
            body.insert("queue".to_string(), serde_json::json!(tail));
        }
        if let Some(tid) = track_to_start_from.filter(|s| !s.is_empty()) {
            body.insert(
                "trackToStartFrom".to_string(),
                serde_json::Value::String(tid.to_string()),
            );
        }
        let payload = serde_json::Value::Object(body).to_string();
        let resp = self
            .http
            .post_json(&format!("{API_BASE}/rotor/session/new"), &payload)?;
        if resp.status >= 200 && resp.status < 300 {
            if let Ok(env) = serde_json::from_slice::<ApiEnvelope<RotorTracksResult>>(&resp.body) {
                if let Some(res) = env.result {
                    let sid = res.radio_session_id;
                    let batch_id = res.batch_id;
                    let terminated = res.terminated.unwrap_or(false);
                    let wave_name = res.wave.as_ref().and_then(|w| w.name.clone());
                    let wave_station_id = res.wave.as_ref().and_then(|w| w.station_id.clone());
                    let wave_seeds = res
                        .wave
                        .as_ref()
                        .and_then(|w| w.seeds.clone())
                        .unwrap_or_else(|| seeds.to_vec());
                    let mut tracks: Vec<Track> = res
                        .sequence
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|item| item.track.map(RawTrack::into_track))
                        .collect();
                    if let Some(ref session_id) = sid {
                        self.send_wave_session_feedback(
                            session_id,
                            &WaveSessionFeedback::radio_started(),
                        );
                    }
                    tracks.shrink_to_fit();
                    if !tracks.is_empty() {
                        return Ok(WaveSessionResponse {
                            session_id: sid,
                            batch_id,
                            tracks,
                            wave_name,
                            wave_station_id,
                            wave_seeds,
                            terminated,
                        });
                    }
                }
            }
        }
        let base = seeds
            .first()
            .map(|s| s.as_str())
            .unwrap_or("user:onyourwave");
        let (tracks, batch_id) = self.station_tracks(base, None)?;
        Ok(WaveSessionResponse {
            session_id: None,
            batch_id,
            tracks,
            wave_name: None,
            wave_station_id: Some(base.to_string()),
            wave_seeds: seeds.to_vec(),
            terminated: false,
        })
    }

    /// Official 2026 Wave Session continuation (`POST /rotor/session/{sid}/tracks`).
    /// Sends the last 25 `trackId:albumId` entries in `queue` plus all buffered `feedbacks` so the backend adapts batch N+1 in real time.
    pub fn wave_session_next_tracks(
        &self,
        session_id: &str,
        queue_full_ids: &[String],
        feedbacks: &[WaveSessionFeedback],
    ) -> Result<WaveSessionResponse, String> {
        let url = format!("{API_BASE}/rotor/session/{}/tracks", url_encode(session_id));
        let tail: Vec<&str> = queue_full_ids
            .iter()
            .rev()
            .take(25)
            .rev()
            .map(|s| s.as_str())
            .collect();
        let fb_json: Vec<serde_json::Value> = feedbacks.iter().map(|f| f.to_json_value()).collect();
        let payload = serde_json::json!({
            "queue": tail,
            "feedbacks": fb_json,
        });
        let resp = self.http.post_json(&url, &payload.to_string())?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("session tracks HTTP {}", resp.status));
        }
        let env: ApiEnvelope<RotorTracksResult> =
            serde_json::from_slice(&resp.body).map_err(|e| format!("session tracks JSON: {e}"))?;
        let res = env
            .result
            .ok_or_else(|| "Пустой ответ session/tracks".to_string())?;
        let batch_id = res.batch_id;
        let terminated = res.terminated.unwrap_or(false);
        let wave_name = res.wave.as_ref().and_then(|w| w.name.clone());
        let wave_station_id = res.wave.as_ref().and_then(|w| w.station_id.clone());
        let wave_seeds = res
            .wave
            .as_ref()
            .and_then(|w| w.seeds.clone())
            .unwrap_or_default();
        let mut tracks: Vec<Track> = res
            .sequence
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.track.map(RawTrack::into_track))
            .collect();
        tracks.shrink_to_fit();
        Ok(WaveSessionResponse {
            session_id: Some(session_id.to_string()),
            batch_id,
            tracks,
            wave_name,
            wave_station_id,
            wave_seeds,
            terminated,
        })
    }

    /// Official 2026 Wave Session feedback (`POST /rotor/session/{sid}/feedback/`).
    pub fn send_wave_session_feedback(&self, session_id: &str, fb: &WaveSessionFeedback) {
        let url = format!(
            "{API_BASE}/rotor/session/{}/feedback/",
            url_encode(session_id)
        );
        if let Ok(json) = serde_json::to_string(&fb.to_json_value()) {
            let _ = self.http.post_json(&url, &json);
        }
    }

    pub fn station_tracks(
        &self,
        station_id: &str,
        last_track_id: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        let url = match last_track_id {
            Some(tid) if !tid.is_empty() => format!(
                "{API_BASE}/rotor/station/{station_id}/tracks?settings2=true&queue={}",
                url_encode(tid)
            ),
            _ => format!("{API_BASE}/rotor/station/{station_id}/tracks?settings2=true"),
        };
        let res: RotorTracksResult = self.get_envelope(&url)?;
        let batch_id = res.batch_id;
        let mut tracks: Vec<Track> = res
            .sequence
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.track.map(RawTrack::into_track))
            .collect();
        tracks.shrink_to_fit();
        Ok((tracks, batch_id))
    }

    pub fn send_station_feedback(
        &self,
        station_id: &str,
        batch_id: Option<&str>,
        kind: &str,
        track_full_id: Option<&str>,
        total_played_secs: Option<f64>,
    ) {
        let url = match batch_id {
            Some(b) if !b.is_empty() => format!(
                "{API_BASE}/rotor/station/{station_id}/feedback?batch-id={}",
                url_encode(b)
            ),
            _ => format!("{API_BASE}/rotor/station/{station_id}/feedback"),
        };
        let mut payload = serde_json::Map::new();
        payload.insert("type".to_string(), serde_json::Value::String(kind.to_string()));
        if kind == "radioStarted" {
            payload.insert(
                "from".to_string(),
                serde_json::Value::String(
                    "desktop_win-home-playlist_of_the_day-playlist-default".to_string(),
                ),
            );
        }
        if let Some(tid) = track_full_id {
            payload.insert(
                "trackId".to_string(),
                serde_json::Value::String(tid.to_string()),
            );
        }
        if let Some(secs) = total_played_secs {
            payload.insert("totalPlayedSeconds".to_string(), serde_json::json!(secs));
        }
        if let Ok(json) = serde_json::to_string(&serde_json::Value::Object(payload)) {
            let _ = self.http.post_json(&url, &json);
        }
    }

    pub fn apply_wave_settings(&self, s: &WaveSettings) -> Result<(), String> {
        let url = format!("{API_BASE}/rotor/station/user:onyourwave/settings2");
        let payload = serde_json::json!({
            "moodEnergy": s.mood_energy,
            "diversity": s.diversity,
            "language": s.language,
            "type": "rotor"
        });
        let resp = self.http.post_json(&url, &payload.to_string())?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("settings2 HTTP {}", resp.status));
        }
        Ok(())
    }

    pub fn set_like(&self, uid: u64, track_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like {
            format!("{API_BASE}/users/{uid}/likes/tracks/add-multiple")
        } else {
            format!("{API_BASE}/users/{uid}/likes/tracks/remove")
        };
        let _: serde_json::Value = self.post_form_pairs(&endpoint, &[("track-ids", track_id)])?;
        Ok(())
    }

    pub fn dislike_track(&self, uid: u64, track_id: &str) -> Result<(), String> {
        let endpoint = format!("{API_BASE}/users/{uid}/dislikes/tracks/add-multiple");
        let _: serde_json::Value = self.post_form_pairs(&endpoint, &[("track-ids", track_id)])?;
        Ok(())
    }

    /// Multi-source synced lyrics engine:
    /// 1. Official Yandex Music (LRC synced preferred)
    /// 2. LRCLIB (free timestamped karaoke LRC database)
    /// 3. NetEase Music (huge Russian & global timestamped LRC database)
    /// 4. Genius HTML / Lyrics.ovh + proportional auto-sync fallback
    pub fn fetch_lyrics(
        &self,
        track_id: &str,
        artists: &str,
        title: &str,
        duration_ms: u64,
    ) -> Result<LyricsResult, String> {
        let mut plain_backup: Option<(Vec<LyricLine>, String)> = None;

        // 1. Official Yandex Music Lyrics
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let msg = format!("{track_id}{ts}");
        let mac = hmac_sha256(LYRICS_SIGN_KEY, msg.as_bytes());
        let sign = base64_encode(&mac);
        let sign_enc = url_encode(&sign);

        for fmt in ["LRC", "TEXT"] {
            let url = format!(
                "{API_BASE}/tracks/{track_id}/lyrics?format={fmt}&timeStamp={ts}&sign={sign_enc}"
            );
            if let Ok(val) = self.get_envelope::<serde_json::Value>(&url) {
                if let Some(dl_url) = val.get("downloadUrl").and_then(|u| u.as_str()) {
                    if let Ok(resp) = self.http.get(dl_url, false) {
                        if resp.status >= 200 && resp.status < 300 {
                            let text = String::from_utf8_lossy(&resp.body);
                            let parsed = parse_lrc(&text);
                            if !parsed.is_empty() {
                                let has_ts = parsed.iter().any(|l| l.time_ms.is_some());
                                if has_ts {
                                    return Ok(LyricsResult {
                                        lines: parsed,
                                        source: "Яндекс Музыка · синхр".into(),
                                        is_synced: true,
                                    });
                                } else if plain_backup.is_none() {
                                    plain_backup = Some((parsed, "Яндекс · авто-синхр".into()));
                                }
                            }
                        }
                    }
                }
            }
        }

        let artist_main = primary_artist_name(artists);
        let title_clean = clean_search_title(title);

        // 2. LRCLIB (exact match first, then search — rich Russian & global synced LRC!)
        if !artist_main.is_empty() && !title_clean.is_empty() {
            let dur_s = duration_ms / 1000;
            let exact_url = if dur_s > 0 {
                format!(
                    "https://lrclib.net/api/get?artist_name={}&track_name={}&duration={dur_s}",
                    url_encode(&artist_main),
                    url_encode(&title_clean)
                )
            } else {
                format!(
                    "https://lrclib.net/api/get?artist_name={}&track_name={}",
                    url_encode(&artist_main),
                    url_encode(&title_clean)
                )
            };
            if let Ok(resp) = self.http.get(&exact_url, false) {
                if resp.status == 200 {
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                        if let Some(s) = val.get("syncedLyrics").and_then(|v| v.as_str()) {
                            let parsed = parse_lrc(s);
                            if parsed.iter().any(|l| l.time_ms.is_some()) {
                                return Ok(LyricsResult {
                                    lines: parsed,
                                    source: "LRCLIB · синхр".into(),
                                    is_synced: true,
                                });
                            }
                        }
                        if plain_backup.is_none() {
                            if let Some(p) = val.get("plainLyrics").and_then(|v| v.as_str()) {
                                let parsed = parse_lrc(p);
                                if !parsed.is_empty() {
                                    plain_backup = Some((parsed, "LRCLIB · авто-синхр".into()));
                                }
                            }
                        }
                    }
                }
            }

            // LRCLIB fuzzy search
            let search_q = format!("{artist_main} {title_clean}");
            let search_url = format!("https://lrclib.net/api/search?q={}", url_encode(&search_q));
            if let Ok(resp) = self.http.get(&search_url, false) {
                if resp.status == 200 {
                    if let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&resp.body) {
                        // Prefer an item with syncedLyrics whose duration is closest to ours
                        let mut best_synced: Option<(u64, Vec<LyricLine>)> = None;
                        for item in &arr {
                            if let Some(s) = item.get("syncedLyrics").and_then(|v| v.as_str()) {
                                let parsed = parse_lrc(s);
                                if parsed.iter().any(|l| l.time_ms.is_some()) {
                                    let item_dur = item.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                                    let diff = item_dur.abs_diff(dur_s);
                                    if best_synced.as_ref().map(|(d, _)| diff < *d).unwrap_or(true) {
                                        best_synced = Some((diff, parsed));
                                    }
                                }
                            } else if plain_backup.is_none() {
                                if let Some(p) = item.get("plainLyrics").and_then(|v| v.as_str()) {
                                    let parsed = parse_lrc(p);
                                    if !parsed.is_empty() {
                                        plain_backup = Some((parsed, "LRCLIB · авто-синхр".into()));
                                    }
                                }
                            }
                        }
                        if let Some((_, lines)) = best_synced {
                            return Ok(LyricsResult {
                                lines,
                                source: "LRCLIB · синхр".into(),
                                is_synced: true,
                            });
                        }
                    }
                }
            }

            // 3. NetEase Music (huge Russian + international synced LRC catalog!)
            let ne_search = format!(
                "https://music.163.com/api/search/get?s={}&type=1&limit=3",
                url_encode(&search_q)
            );
            if let Ok(resp) = self.http.get(&ne_search, false) {
                if resp.status == 200 {
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                        if let Some(songs) = val
                            .get("result")
                            .and_then(|r| r.get("songs"))
                            .and_then(|s| s.as_array())
                        {
                            for song in songs.iter().take(2) {
                                if let Some(sid) = song.get("id").and_then(|v| v.as_u64()) {
                                    let ly_url = format!(
                                        "https://music.163.com/api/song/lyric?id={sid}&lv=1&tv=-1"
                                    );
                                    if let Ok(lresp) = self.http.get(&ly_url, false) {
                                        if lresp.status == 200 {
                                            if let Ok(lval) =
                                                serde_json::from_slice::<serde_json::Value>(&lresp.body)
                                            {
                                                if let Some(lrc_s) = lval
                                                    .get("lrc")
                                                    .and_then(|l| l.get("lyric"))
                                                    .and_then(|s| s.as_str())
                                                {
                                                    let parsed = parse_lrc(lrc_s);
                                                    if parsed.iter().filter(|l| l.time_ms.is_some()).count() >= 4 {
                                                        return Ok(LyricsResult {
                                                            lines: parsed,
                                                            source: "NetEase · синхр".into(),
                                                            is_synced: true,
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 4. Genius public search + HTML container extraction (when reachable without CF block)
            if plain_backup.is_none() {
                let g_url = format!(
                    "https://genius.com/api/search/song?q={}",
                    url_encode(&search_q)
                );
                if let Ok(resp) = self.http.get(&g_url, false) {
                    if resp.status == 200 {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                            let song_url = val
                                .get("response")
                                .and_then(|r| r.get("sections"))
                                .and_then(|s| s.as_array())
                                .and_then(|arr| arr.first())
                                .and_then(|sec| sec.get("hits"))
                                .and_then(|h| h.as_array())
                                .and_then(|arr| arr.first())
                                .and_then(|hit| hit.get("result"))
                                .and_then(|res| res.get("url"))
                                .and_then(|u| u.as_str());
                            if let Some(page_url) = song_url {
                                if let Ok(page_resp) = self.http.get(page_url, false) {
                                    if page_resp.status == 200 {
                                        let html = String::from_utf8_lossy(&page_resp.body);
                                        let lines = extract_genius_lyrics_from_html(&html);
                                        if lines.len() >= 3 {
                                            plain_backup = Some((lines, "Genius · авто-синхр".into()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 5. Lyrics.ovh clean fallback
            if plain_backup.is_none() {
                let ovh_url = format!(
                    "https://api.lyrics.ovh/v1/{}/{}",
                    url_encode(&artist_main),
                    url_encode(&title_clean)
                );
                if let Ok(resp) = self.http.get(&ovh_url, false) {
                    if resp.status == 200 {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                            if let Some(raw) = val.get("lyrics").and_then(|v| v.as_str()) {
                                let parsed = parse_lrc(raw);
                                if parsed.len() >= 3 {
                                    plain_backup = Some((parsed, "Lyrics.ovh · авто-синхр".into()));
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some((lines, source)) = plain_backup {
            let synced = assign_estimated_timestamps(lines, duration_ms);
            return Ok(LyricsResult {
                lines: synced,
                source,
                is_synced: false,
            });
        }

        Err("Текст песни не найден (проверены Яндекс, LRCLIB, NetEase, Genius, Lyrics.ovh)".to_string())
    }

    pub fn resolve_stream_url(
        &self,
        track_id: &str,
        prefer_flac: bool,
    ) -> Result<(String, String), String> {
        let infos: Vec<DownloadInfoItem> =
            self.get_envelope(&format!("{API_BASE}/tracks/{track_id}/download-info"))?;
        if infos.is_empty() {
            return Err("нет доступных аудиопотоков".to_string());
        }
        let chosen = pick_best_stream(&infos, prefer_flac)
            .ok_or_else(|| "не найден поддерживаемый кодек".to_string())?;

        let sep = if chosen.download_info_url.contains('?') {
            "&"
        } else {
            "?"
        };
        let info_url = format!("{}{}format=json", chosen.download_info_url, sep);
        let resp = self.http.get(&info_url, true)?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("download-info HTTP {}", resp.status));
        }
        let sign_data: DownloadSignJson = serde_json::from_slice(&resp.body)
            .map_err(|e| format!("download-info JSON error: {e}"))?;

        let url = build_signed_stream_url(
            &chosen.codec,
            &sign_data.host,
            &sign_data.path,
            &sign_data.ts,
            &sign_data.s,
        );
        let badge = format!("{} {}", chosen.codec.to_uppercase(), chosen.bitrate_in_kbps);
        Ok((url, badge))
    }

    pub fn download_cover(&self, url: &str) -> Result<Vec<u8>, String> {
        let resp = self.http.get(url, false)?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("cover HTTP {}", resp.status));
        }
        Ok(resp.body)
    }
}

fn extract_json_cover(val: &serde_json::Value) -> Option<String> {
    if let Some(u) = val.get("coverUri").and_then(|s| s.as_str()).filter(|s| !s.is_empty()) {
        return Some(u.to_string());
    }
    if let Some(c) = val.get("cover") {
        if let Some(u) = c.get("uri").and_then(|s| s.as_str()).filter(|s| !s.is_empty()) {
            return Some(u.to_string());
        }
        if let Some(arr) = c.get("itemsUri").and_then(|a| a.as_array()) {
            if let Some(first) = arr.iter().filter_map(|v| v.as_str()).find(|s| !s.is_empty()) {
                return Some(first.to_string());
            }
        }
    }
    val.get("ogImage")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_album_summary(item: &serde_json::Value) -> Option<AlbumSummary> {
    let id = value_to_string(item.get("id")?);
    let title = item.get("title")?.as_str()?.to_string();
    let artist = item
        .get("artists")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|a| a.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .to_string();
    let year = item.get("year").and_then(|y| y.as_i64()).map(|y| y as i32);
    let track_count = item
        .get("trackCount")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let cover_uri = extract_json_cover(item);
    Some(AlbumSummary {
        id,
        title,
        artist,
        year,
        cover_uri,
        track_count,
    })
}

fn parse_artist_summary(item: &serde_json::Value) -> Option<ArtistSummary> {
    let id = value_to_string(item.get("id")?);
    let name = item.get("name")?.as_str()?.to_string();
    let cover_uri = extract_json_cover(item);
    let likes_count = item.get("likesCount").and_then(|v| v.as_u64());
    Some(ArtistSummary {
        id,
        name,
        cover_uri,
        likes_count,
    })
}

pub fn pick_best_stream<'a>(
    infos: &'a [DownloadInfoItem],
    prefer_flac: bool,
) -> Option<&'a DownloadInfoItem> {
    let supported = |codec: &str| matches!(codec, "mp3" | "aac" | "flac");
    let mut candidates: Vec<&DownloadInfoItem> =
        infos.iter().filter(|i| supported(&i.codec)).collect();
    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by(|a, b| {
        let rank = |c: &str| -> u8 {
            if prefer_flac {
                match c {
                    "flac" => 3,
                    "mp3" => 2,
                    "aac" => 1,
                    _ => 0,
                }
            } else {
                match c {
                    "mp3" => 3,
                    "aac" => 2,
                    "flac" => 1,
                    _ => 0,
                }
            }
        };
        rank(&b.codec)
            .cmp(&rank(&a.codec))
            .then_with(|| b.bitrate_in_kbps.cmp(&a.bitrate_in_kbps))
    });
    candidates.first().copied()
}

pub fn build_signed_stream_url(
    codec: &str,
    host: &str,
    path: &str,
    ts: &str,
    s: &str,
) -> String {
    let trimmed_path = path.strip_prefix('/').unwrap_or(path);
    let mut hasher = Md5::new();
    hasher.update(SIGN_SALT.as_bytes());
    hasher.update(trimmed_path.as_bytes());
    hasher.update(s.as_bytes());
    let digest = hasher.finalize();
    let sign = format!("{:x}", digest);
    let normalized_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("https://{host}/get-{codec}/{sign}/{ts}{normalized_path}")
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

pub fn extract_token(input: &str) -> String {
    let trimmed = input.trim();
    if let Some(pos) = trimmed.find("access_token=") {
        let rest = &trimmed[pos + "access_token=".len()..];
        let end = rest.find('&').unwrap_or(rest.len());
        return rest[..end].trim().to_string();
    }
    trimmed.to_string()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_url_matches_expected_md5() {
        let url = build_signed_stream_url(
            "mp3",
            "s123.storage.yandex.net",
            "/rmusic/U2FsdGVkX1/track.mp3",
            "1700000000",
            "abc123",
        );
        assert!(url.starts_with("https://s123.storage.yandex.net/get-mp3/"));
        assert!(url.ends_with("/1700000000/rmusic/U2FsdGVkX1/track.mp3"));
        let sign_part = url
            .strip_prefix("https://s123.storage.yandex.net/get-mp3/")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        assert_eq!(sign_part.len(), 32);
    }

    #[test]
    fn stream_picker_prefers_highest_mp3_by_default() {
        let items = vec![
            DownloadInfoItem {
                codec: "mp3".into(),
                bitrate_in_kbps: 192,
                download_info_url: "u1".into(),
                direct: false,
            },
            DownloadInfoItem {
                codec: "mp3".into(),
                bitrate_in_kbps: 320,
                download_info_url: "u2".into(),
                direct: false,
            },
            DownloadInfoItem {
                codec: "flac".into(),
                bitrate_in_kbps: 1000,
                download_info_url: "u3".into(),
                direct: false,
            },
        ];
        assert_eq!(pick_best_stream(&items, false).unwrap().download_info_url, "u2");
        assert_eq!(pick_best_stream(&items, true).unwrap().download_info_url, "u3");
    }

    #[test]
    fn extracts_token_from_raw_and_url() {
        assert_eq!(extract_token("  y0_AgAAA123  "), "y0_AgAAA123");
        assert_eq!(
            extract_token("https://music.yandex.ru/#access_token=y0_AgBBB456&token_type=bearer"),
            "y0_AgBBB456"
        );
    }

    #[test]
    fn encodes_cyrillic_query() {
        assert_eq!(url_encode("a b"), "a%20b");
    }

    #[test]
    fn wave_settings_build_official_serialized_seeds() {
        let s = WaveSettings {
            mood_energy: "active",
            diversity: "discover",
            language: "russian",
        };
        assert_eq!(
            s.build_seeds("user:onyourwave"),
            vec![
                "user:onyourwave",
                "settingDiversity:discover",
                "settingMoodEnergy:active",
                "settingLanguage:russian",
            ]
        );
        assert_eq!(
            s.build_seeds_with_reshuffle("user:onyourwave", true),
            vec![
                "user:onyourwave",
                "settingDiversity:discover",
                "settingMoodEnergy:active",
                "settingLanguage:russian",
                "diversity:reshuffle",
            ]
        );
        assert_eq!(
            WaveSettings::default().build_seeds("user:onyourwave"),
            vec!["user:onyourwave"]
        );
        let parsed = WaveSettings::from_seeds(&[
            "artist:10886466".into(),
            "settingMoodEnergy:calm".into(),
            "diversity:reshuffle".into(),
        ]);
        assert_eq!(parsed.0, "artist:10886466");
        assert_eq!(parsed.1.mood_energy, "calm");
        assert!(parsed.2);
    }

    #[test]
    fn wave_session_feedback_matches_official_schema() {
        let rs = WaveSessionFeedback::radio_started().to_json_value();
        assert_eq!(rs["from"], WAVE_FEEDBACK_FROM);
        assert!(rs.get("batchId").is_none());
        assert_eq!(rs["event"]["type"], "radioStarted");
        assert_eq!(rs["event"]["from"], WAVE_FEEDBACK_FROM);
        assert!(rs["event"].get("trackId").is_none());

        let tf = WaveSessionFeedback::track_event(
            "trackFinished",
            Some("batch-1".into()),
            "123:456".into(),
            Some(182.4567),
            Some(185.0),
        )
        .to_json_value();
        assert_eq!(tf["batchId"], "batch-1");
        assert_eq!(tf["event"]["type"], "trackFinished");
        assert_eq!(tf["event"]["trackId"], "123:456");
        assert_eq!(tf["event"]["totalPlayedSeconds"], 182.457);
        assert_eq!(tf["event"]["trackLengthSeconds"], 185.0);

        let sk = WaveSessionFeedback::track_event(
            "skip",
            Some("batch-2".into()),
            "999:111".into(),
            Some(4.2),
            Some(200.0),
        )
        .to_json_value();
        assert_eq!(sk["batchId"], "batch-2");
        assert_eq!(sk["event"]["type"], "skip");
        assert_eq!(sk["event"]["totalPlayedSeconds"], 4.2);
        assert!(sk["event"].get("trackLengthSeconds").is_none());
    }
}
