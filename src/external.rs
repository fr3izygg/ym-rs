//! External Music Providers (SoundCloud & YouTube / YouTube Music) + Playlist Export/Import + Dedupe.
use crate::api::url_encode;
use crate::config::{AppConfig, SavedTrack};
use crate::http::WinHttpClient;
use crate::models::{Track, value_to_string};
use std::collections::HashSet;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FALLBACK_SC_CLIENT_ID: &str = "wWpjnJprPZHR7iMxKjkXiVEcOEGPrC6t";

static SC_CLIENT_ID_CACHE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct ExternalPlaylistCard {
    pub id: String,
    pub source: &'static str, // "SC" | "YT"
    pub title: String,
    pub author: String,
    pub track_count: usize,
    pub cover_url: Option<String>,
    #[allow(dead_code)]
    pub permalink_url: String,
}

#[derive(Debug, Clone)]
pub enum ExternalResolveOutcome {
    SingleTrack(Track),
    Playlist {
        title: String,
        source: &'static str,
        tracks: Vec<Track>,
    },
    ArtistProfile {
        name: String,
        subtitle: String,
        source: &'static str,
        avatar_url: Option<String>,
        tracks: Vec<Track>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YandexUrlTarget {
    Track(String),
    Album(String),
    Artist(String),
    Playlist { owner: String, kind: u64 },
}

pub fn parse_yandex_url(url: &str) -> Option<YandexUrlTarget> {
    let raw = url.trim().split('?').next().unwrap_or(url).trim_end_matches('/');
    let lower = raw.to_lowercase();
    let idx = lower
        .find("music.yandex.ru/")
        .or_else(|| lower.find("music.yandex.com/"))
        .or_else(|| lower.find("music.yandex.by/"))
        .or_else(|| lower.find("music.yandex.kz/"))?;
    let after_host = &raw[idx..];
    let path = after_host.split_once('/')?.1;
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // /album/{album_id}/track/{track_id}
    if let Some(pos) = segs.iter().position(|&s| s.eq_ignore_ascii_case("track")) {
        if let Some(tid) = segs.get(pos + 1) {
            if !tid.is_empty() && tid.chars().all(|c| c.is_ascii_digit()) {
                return Some(YandexUrlTarget::Track((*tid).to_string()));
            }
        }
    }
    // /album/{album_id}
    if let Some(pos) = segs.iter().position(|&s| s.eq_ignore_ascii_case("album")) {
        if let Some(aid) = segs.get(pos + 1) {
            if !aid.is_empty() && aid.chars().all(|c| c.is_ascii_digit()) {
                return Some(YandexUrlTarget::Album((*aid).to_string()));
            }
        }
    }
    // /artist/{artist_id}
    if let Some(pos) = segs.iter().position(|&s| s.eq_ignore_ascii_case("artist")) {
        if let Some(aid) = segs.get(pos + 1) {
            if !aid.is_empty() && aid.chars().all(|c| c.is_ascii_digit()) {
                return Some(YandexUrlTarget::Artist((*aid).to_string()));
            }
        }
    }
    // /users/{owner}/playlists/{kind}
    if let Some(pos) = segs.iter().position(|&s| s.eq_ignore_ascii_case("users")) {
        if let (Some(owner), Some(pl_kw), Some(kind_s)) =
            (segs.get(pos + 1), segs.get(pos + 2), segs.get(pos + 3))
        {
            if pl_kw.eq_ignore_ascii_case("playlists") {
                if let Ok(kind) = kind_s.parse::<u64>() {
                    return Some(YandexUrlTarget::Playlist {
                        owner: (*owner).to_string(),
                        kind,
                    });
                }
            }
        }
    }
    None
}

/// Cleans noisy YouTube/SoundCloud suffixes like "(Official Music Video)", "[Lyrics]", etc.
pub fn clean_track_query(artist: &str, title: &str) -> String {
    let mut t = title.to_string();
    for noise in [
        "(Official Music Video)",
        "(Official Video)",
        "(Official Audio)",
        "(Official Lyric Video)",
        "(Music Video)",
        "(Lyric Video)",
        "(Lyrics)",
        "(Audio)",
        "(English Subtitles)",
        "[Official Music Video]",
        "[Official Video]",
        "[Official Audio]",
        "[Lyrics]",
        "Official Music Video",
        "Official Video",
        "Official Audio",
    ] {
        // Case-insensitive strip
        while let Some(pos) = t.to_lowercase().find(&noise.to_lowercase()) {
            let end = pos + noise.len();
            if end <= t.len() && t.is_char_boundary(pos) && t.is_char_boundary(end) {
                t.replace_range(pos..end, " ");
            } else {
                break;
            }
        }
    }
    let clean_t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean_a = artist
        .replace(" - Topic", "")
        .replace("VEVO", "")
        .trim()
        .to_string();
    if clean_a.is_empty()
        || clean_a.eq_ignore_ascii_case("YouTube")
        || clean_a.eq_ignore_ascii_case("SoundCloud")
        || clean_t.to_lowercase().contains(&clean_a.to_lowercase())
    {
        clean_t
    } else {
        format!("{clean_a} {clean_t}")
    }
}

#[derive(Debug, Clone)]
pub enum ExternalAudioStream {
    DirectUrl { url: String, badge: String },
    LocalFile { path: PathBuf, badge: String },
}

pub fn track_source_tag(track_id: &str) -> &'static str {
    if track_id.starts_with("sc:") {
        "SC"
    } else if track_id.starts_with("yt:") {
        "YT"
    } else {
        "YM"
    }
}

pub fn ext_cache_dir() -> PathBuf {
    AppConfig::app_dir().join("ext_cache")
}

pub fn prune_ext_cache() {
    let dir = ext_cache_dir();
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
    const MAX_BYTES: u64 = 65 * 1024 * 1024;
    if total <= MAX_BYTES {
        return;
    }
    items.sort_by_key(|x| x.2);
    for (p, sz, _) in items {
        if total <= MAX_BYTES * 75 / 100 {
            break;
        }
        if fs::remove_file(p).is_ok() {
            total = total.saturating_sub(sz);
        }
    }
}

fn make_ext_http() -> Result<WinHttpClient, String> {
    Ok(WinHttpClient::new(None))
}

// ============================================================================
// SoundCloud Provider (zero external tools: public client_id + HLS fMP4 / MP3)
// ============================================================================

fn extract_sc_client_id_from_js(js: &str) -> Option<String> {
    for needle in ["client_id:\"", "client_id=\""] {
        let mut rest = js;
        while let Some(pos) = rest.find(needle) {
            let after = &rest[pos + needle.len()..];
            if let Some(end) = after.find('"') {
                let cand = &after[..end];
                if cand.len() >= 20
                    && cand.len() <= 40
                    && cand.bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    return Some(cand.to_string());
                }
            }
            rest = after;
        }
    }
    None
}

fn get_sc_client_id(http: &WinHttpClient, force_refresh: bool) -> String {
    let lock = SC_CLIENT_ID_CACHE.get_or_init(|| Mutex::new(None));
    if !force_refresh {
        if let Ok(g) = lock.lock() {
            if let Some(ref cid) = *g {
                return cid.clone();
            }
        }
    }

    let mut found: Option<String> = None;
    if let Ok(resp) = http.get("https://soundcloud.com/discover", false) {
        if resp.status == 200 {
            let html = String::from_utf8_lossy(&resp.body);
            let mut js_urls: Vec<String> = Vec::new();
            let mut rest = html.as_ref();
            while let Some(pos) = rest.find("https://a-v2.sndcdn.com/assets/") {
                let after = &rest[pos..];
                if let Some(end) = after.find(".js") {
                    let url = after[..end + 3].to_string();
                    if url.len() < 180 {
                        js_urls.push(url);
                    }
                    rest = &after[end + 3..];
                } else {
                    break;
                }
            }
            for js_u in js_urls.into_iter().rev().take(6) {
                if let Ok(jresp) = http.get(&js_u, false) {
                    if jresp.status == 200 {
                        let js = String::from_utf8_lossy(&jresp.body);
                        if let Some(cid) = extract_sc_client_id_from_js(&js) {
                            found = Some(cid);
                            break;
                        }
                    }
                }
            }
        }
    }

    let cid = found.unwrap_or_else(|| FALLBACK_SC_CLIENT_ID.to_string());
    if let Ok(mut g) = lock.lock() {
        *g = Some(cid.clone());
    }
    cid
}

fn sc_best_artwork(item: &serde_json::Value) -> Option<String> {
    let raw = item
        .get("artwork_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.get("user")
                .and_then(|u| u.get("avatar_url"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })?;
    Some(raw.replace("-large.", "-t300x300."))
}

fn parse_sc_track(item: &serde_json::Value) -> Option<Track> {
    let id_str = value_to_string(item.get("id")?);
    if id_str.is_empty() {
        return None;
    }
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let artist = item
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud")
        .trim()
        .to_string();
    let duration_ms = item.get("duration").and_then(|v| v.as_u64()).unwrap_or(0);
    let cover_uri = sc_best_artwork(item);
    let permalink = item
        .get("permalink_url")
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud")
        .to_string();

    Some(Track {
        id: format!("sc:{id_str}"),
        album_id: None,
        artist_id: None,
        artist_list: Vec::new(),
        title,
        artists: artist,
        album_title: if permalink.starts_with("http") {
            "SoundCloud".to_string()
        } else {
            permalink
        },
        duration_ms,
        cover_uri,
        available: true,
        explicit: false,
        r128_i: None,
        r128_tp: None,
    })
}

pub fn sc_search(query: &str) -> Result<(Vec<Track>, Vec<ExternalPlaylistCard>), String> {
    let http = make_ext_http()?;
    let mut cid = get_sc_client_id(&http, false);
    let q = url_encode(query.trim());

    let tr_url = format!(
        "https://api-v2.soundcloud.com/search/tracks?q={q}&client_id={cid}&limit=16"
    );
    let mut resp = http.get(&tr_url, false)?;
    if resp.status == 401 || resp.status == 403 {
        cid = get_sc_client_id(&http, true);
        let tr_url2 = format!(
            "https://api-v2.soundcloud.com/search/tracks?q={q}&client_id={cid}&limit=16"
        );
        resp = http.get(&tr_url2, false)?;
    }
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("SoundCloud search HTTP {}", resp.status));
    }

    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("SC JSON: {e}"))?;
    let mut tracks = Vec::new();
    if let Some(arr) = val.get("collection").and_then(|c| c.as_array()) {
        for item in arr {
            if let Some(tr) = parse_sc_track(item) {
                tracks.push(tr);
            }
        }
    }

    // Also fetch matching SoundCloud playlists (compact top 6)
    let mut playlists = Vec::new();
    let pl_url = format!(
        "https://api-v2.soundcloud.com/search/playlists_without_albums?q={q}&client_id={cid}&limit=6"
    );
    if let Ok(pr) = http.get(&pl_url, false) {
        if pr.status == 200 {
            if let Ok(pval) = serde_json::from_slice::<serde_json::Value>(&pr.body) {
                if let Some(arr) = pval.get("collection").and_then(|c| c.as_array()) {
                    for item in arr {
                        let pid = item.get("id").map(value_to_string).unwrap_or_default();
                        let title = item
                            .get("title")
                            .and_then(|v| v.as_str())
                            .unwrap_or("SoundCloud Playlist")
                            .to_string();
                        let author = item
                            .get("user")
                            .and_then(|u| u.get("username"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("SoundCloud")
                            .to_string();
                        let cnt = item
                            .get("track_count")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        let perm = item
                            .get("permalink_url")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !pid.is_empty() {
                            playlists.push(ExternalPlaylistCard {
                                id: pid,
                                source: "SC",
                                title,
                                author,
                                track_count: cnt,
                                cover_url: sc_best_artwork(item),
                                permalink_url: perm,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok((tracks, playlists))
}

fn hydrate_sc_playlist_json(
    http: &WinHttpClient,
    cid: &str,
    pl_val: &serde_json::Value,
) -> (String, Vec<Track>) {
    let title = pl_val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud плейлист")
        .to_string();
    let mut tracks: Vec<Track> = Vec::new();
    let mut missing_ids: Vec<String> = Vec::new();
    if let Some(arr) = pl_val.get("tracks").and_then(|t| t.as_array()) {
        for item in arr.iter().take(60) {
            if let Some(tr) = parse_sc_track(item) {
                tracks.push(tr);
            } else if let Some(id_v) = item.get("id") {
                let s = value_to_string(id_v);
                if !s.is_empty() {
                    missing_ids.push(s);
                }
            }
        }
    }
    // Batch-fetch remaining stubbed track IDs (SoundCloud returns only first 5 hydrated!)
    for chunk in missing_ids.chunks(25) {
        let joined = chunk.join(",");
        let url = format!(
            "https://api-v2.soundcloud.com/tracks?ids={}&client_id={cid}",
            url_encode(&joined)
        );
        if let Ok(r) = http.get(&url, false) {
            if r.status == 200 {
                if let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&r.body) {
                    for item in &arr {
                        if let Some(tr) = parse_sc_track(item) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }
    }
    (title, tracks)
}

pub fn sc_playlist_tracks(playlist_id: &str) -> Result<(String, Vec<Track>), String> {
    let http = make_ext_http()?;
    let cid = get_sc_client_id(&http, false);
    let url = format!("https://api-v2.soundcloud.com/playlists/{playlist_id}?client_id={cid}");
    let resp = http.get(&url, false)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("SoundCloud playlist HTTP {}", resp.status));
    }
    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("SC pl JSON: {e}"))?;
    Ok(hydrate_sc_playlist_json(&http, &cid, &val))
}

pub fn sc_resolve_url(sc_url: &str) -> Result<ExternalResolveOutcome, String> {
    let http = make_ext_http()?;
    let cid = get_sc_client_id(&http, false);
    let trimmed = sc_url.trim().trim_end_matches('/');
    let lower = trimmed.to_lowercase();
    let wants_likes = lower.ends_with("/likes");
    let resolve_target = if wants_likes {
        &trimmed[..trimmed.len() - 6]
    } else if lower.ends_with("/tracks") {
        &trimmed[..trimmed.len() - 7]
    } else if lower.ends_with("/popular-tracks") {
        &trimmed[..trimmed.len() - 15]
    } else {
        trimmed
    };

    let url = format!(
        "https://api-v2.soundcloud.com/resolve?url={}&client_id={cid}",
        url_encode(resolve_target)
    );
    let resp = http.get(&url, false)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("SoundCloud resolve HTTP {}", resp.status));
    }
    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("SC resolve JSON: {e}"))?;
    let kind = val.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "playlist" || kind == "system-playlist" {
        let (title, tracks) = hydrate_sc_playlist_json(&http, &cid, &val);
        Ok(ExternalResolveOutcome::Playlist {
            title,
            source: "SC",
            tracks,
        })
    } else if kind == "user" {
        let uid = val.get("id").map(value_to_string).unwrap_or_default();
        let name = val
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("SoundCloud")
            .to_string();
        let avatar_url = val
            .get("avatar_url")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.replace("-large.", "-t300x300."));
        if uid.is_empty() {
            return Err("Не удалось получить ID профиля SoundCloud".into());
        }
        let mut tracks = Vec::new();
        if wants_likes {
            let lurl = format!(
                "https://api-v2.soundcloud.com/users/{uid}/track_likes?client_id={cid}&limit=50"
            );
            if let Ok(lr) = http.get(&lurl, false) {
                if lr.status == 200 {
                    if let Ok(lval) = serde_json::from_slice::<serde_json::Value>(&lr.body) {
                        if let Some(arr) = lval.get("collection").and_then(|c| c.as_array()) {
                            for item in arr {
                                if let Some(tr_v) = item.get("track") {
                                    if let Some(tr) = parse_sc_track(tr_v) {
                                        tracks.push(tr);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Ok(ExternalResolveOutcome::ArtistProfile {
                name: format!("{name} — Лайки"),
                subtitle: "SoundCloud · Лайки профиля".into(),
                source: "SC",
                avatar_url,
                tracks,
            })
        } else {
            let turl = format!(
                "https://api-v2.soundcloud.com/users/{uid}/tracks?client_id={cid}&limit=50"
            );
            if let Ok(tr_resp) = http.get(&turl, false) {
                if tr_resp.status == 200 {
                    if let Ok(tval) = serde_json::from_slice::<serde_json::Value>(&tr_resp.body) {
                        if let Some(arr) = tval.get("collection").and_then(|c| c.as_array()) {
                            for item in arr {
                                if let Some(tr) = parse_sc_track(item) {
                                    tracks.push(tr);
                                }
                            }
                        }
                    }
                }
            }
            let followers = val.get("followers_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let sub = if followers > 0 {
                format!("SoundCloud · {followers} подписчиков")
            } else {
                "SoundCloud · Исполнитель".to_string()
            };
            Ok(ExternalResolveOutcome::ArtistProfile {
                name,
                subtitle: sub,
                source: "SC",
                avatar_url,
                tracks,
            })
        }
    } else if let Some(tr) = parse_sc_track(&val) {
        Ok(ExternalResolveOutcome::SingleTrack(tr))
    } else {
        Err("Не удалось распознать ссылку SoundCloud".to_string())
    }
}

/// Resolves & prepares a playable audio stream for a `sc:<id>` track (progressive MP3 or pure-Rust fMP4->ADTS AAC).
pub fn sc_prepare_audio(sc_numeric_id: &str) -> Result<ExternalAudioStream, String> {
    // Check disk cache first (0ms replay! Uses pure ADTS .aac to avoid rodio 0.19 fMP4 seek panic)
    let cache_path = ext_cache_dir().join(format!("sc_{sc_numeric_id}.aac"));
    if cache_path.exists() {
        if let Ok(m) = fs::metadata(&cache_path) {
            if m.len() > 8192 {
                return Ok(ExternalAudioStream::LocalFile {
                    path: cache_path,
                    badge: "SC AAC".into(),
                });
            }
        }
    }

    let http = make_ext_http()?;
    let mut cid = get_sc_client_id(&http, false);
    let url = format!("https://api-v2.soundcloud.com/tracks/{sc_numeric_id}?client_id={cid}");
    let mut resp = http.get(&url, false)?;
    if resp.status == 401 || resp.status == 403 {
        cid = get_sc_client_id(&http, true);
        let url2 = format!("https://api-v2.soundcloud.com/tracks/{sc_numeric_id}?client_id={cid}");
        resp = http.get(&url2, false)?;
    }
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("SoundCloud track HTTP {}", resp.status));
    }
    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("SC track JSON: {e}"))?;
    let tauth = val
        .get("track_authorization")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let transcodings = val
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())
        .ok_or_else(|| "У трека SoundCloud нет доступного аудиопотока".to_string())?;

    // 1. Prefer direct progressive MP3 if offered
    for tc in transcodings {
        let proto = tc
            .get("format")
            .and_then(|f| f.get("protocol"))
            .and_then(|s| s.as_str())
            .unwrap_or("");
        let tc_url = tc.get("url").and_then(|s| s.as_str()).unwrap_or("");
        if proto == "progressive" && !tc_url.is_empty() {
            let sep = if tc_url.contains('?') { "&" } else { "?" };
            let req_u = format!("{tc_url}{sep}client_id={cid}&track_authorization={tauth}");
            if let Ok(r) = http.get(&req_u, false) {
                if r.status == 200 {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&r.body) {
                        if let Some(direct) = v.get("url").and_then(|u| u.as_str()) {
                            return Ok(ExternalAudioStream::DirectUrl {
                                url: direct.to_string(),
                                badge: "SC MP3".into(),
                            });
                        }
                    }
                }
            }
        }
    }

    // 2. Native unencrypted HLS fMP4 (aac_160k / aac_96k) -> demux to pure ADTS .aac!
    // Skip DRM-encrypted (`cbc-encrypted-hls` / `ctr-encrypted-hls`) transcodings so fallback moves to a clean mirror.
    let mut mp4_candidates: Vec<&serde_json::Value> = transcodings
        .iter()
        .filter(|tc| {
            let proto = tc
                .get("format")
                .and_then(|f| f.get("protocol"))
                .and_then(|s| s.as_str())
                .unwrap_or("");
            let mime = tc
                .get("format")
                .and_then(|f| f.get("mime_type"))
                .and_then(|s| s.as_str())
                .unwrap_or("");
            !proto.contains("encrypted") && (mime.contains("mp4") || mime.contains("aac"))
        })
        .collect();
    // Prefer higher quality (160k over 96k)
    mp4_candidates.sort_by_key(|tc| {
        let preset = tc.get("preset").and_then(|s| s.as_str()).unwrap_or("");
        if preset.contains("160") {
            0
        } else if preset.contains("96") {
            1
        } else {
            2
        }
    });

    for tc in mp4_candidates {
        let tc_url = tc.get("url").and_then(|s| s.as_str()).unwrap_or("");
        if tc_url.is_empty() {
            continue;
        }
        let sep = if tc_url.contains('?') { "&" } else { "?" };
        let req_u = format!("{tc_url}{sep}client_id={cid}&track_authorization={tauth}");
        let Ok(r) = http.get(&req_u, false) else { continue };
        if r.status != 200 {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&r.body) else { continue };
        let Some(m3u_url) = v.get("url").and_then(|u| u.as_str()) else { continue };
        let Ok(m3u_resp) = http.get(m3u_url, false) else { continue };
        if m3u_resp.status != 200 {
            continue;
        }
        let m3u_txt = String::from_utf8_lossy(&m3u_resp.body);
        let (init_uri, segs) = parse_hls_m3u8(&m3u_txt);
        if segs.is_empty() {
            continue;
        }

        let dir = ext_cache_dir();
        let _ = fs::create_dir_all(&dir);
        let tmp_path = dir.join(format!("sc_{sc_numeric_id}.tmp"));
        let mut out_bytes: Vec<u8> = Vec::with_capacity(512 * 1024);

        if let Some(init_u) = init_uri {
            if let Ok(ir) = http.get(&init_u, false) {
                if ir.status == 200 {
                    out_bytes.extend_from_slice(&ir.body);
                }
            }
        }
        for seg_u in segs.iter().take(120) {
            if let Ok(sr) = http.get(seg_u, false) {
                if sr.status == 200 {
                    out_bytes.extend_from_slice(&sr.body);
                }
            }
        }
        if out_bytes.len() > 8192 {
            // Demux fragmented MP4 (init.mp4 + m4s) directly into pure ADTS AAC in Rust (zero ffmpeg needed!)
            let adts = fmp4_to_adts_aac(&out_bytes)?;
            let _ = fs::write(&tmp_path, &adts);
            let _ = fs::rename(&tmp_path, &cache_path);
            prune_ext_cache();
            let preset = tc.get("preset").and_then(|s| s.as_str()).unwrap_or("");
            let badge = if preset.contains("160") {
                "SC 160K"
            } else {
                "SC AAC"
            };
            return Ok(ExternalAudioStream::LocalFile {
                path: cache_path,
                badge: badge.into(),
            });
        }
    }

    Err("SoundCloud трек недоступен в этом регионе или требует Go+".to_string())
}

fn be_u32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn find_box<'a>(data: &'a [u8], target: &[u8; 4]) -> Option<&'a [u8]> {
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let mut sz = be_u32(data, off) as usize;
        let hdr = if sz == 1 && off + 16 <= data.len() {
            sz = u64::from_be_bytes([
                data[off + 8], data[off + 9], data[off + 10], data[off + 11],
                data[off + 12], data[off + 13], data[off + 14], data[off + 15],
            ]) as usize;
            16
        } else if sz == 0 {
            sz = data.len() - off;
            8
        } else {
            8
        };
        if sz < hdr || off + sz > data.len() {
            break;
        }
        if &data[off + 4..off + 8] == target {
            return Some(&data[off + hdr..off + sz]);
        }
        off += sz;
    }
    None
}

fn find_aac_config_in_moov(moov: &[u8]) -> (u8, u8, u8) {
    // Search for `esds` box anywhere inside moov and extract AudioSpecificConfig (objectType, freqIdx, channels)
    let mut i = 0usize;
    while i + 12 < moov.len() {
        if &moov[i + 4..i + 8] == b"esds" {
            let sz = be_u32(moov, i) as usize;
            if sz >= 16 && i + sz <= moov.len() {
                let body = &moov[i + 12..i + sz];
                // Scan for DecoderSpecificInfo tag 0x05
                for j in 0..body.len().saturating_sub(4) {
                    if body[j] == 0x05 {
                        // Skip optional ISO 14496-1 0x80 0x80 0x80 size prefix
                        let mut k = j + 1;
                        while k < body.len() && (body[k] & 0x80) != 0 {
                            k += 1;
                        }
                        k += 1; // skip length byte
                        if k + 2 <= body.len() {
                            let b0 = body[k];
                            let b1 = body[k + 1];
                            let obj_type = (b0 >> 3) & 0x1F;
                            let freq_idx = ((b0 & 0x07) << 1) | ((b1 >> 7) & 0x01);
                            let channels = (b1 >> 3) & 0x0F;
                            if (1..=4).contains(&obj_type) && freq_idx <= 12 && (1..=7).contains(&channels) {
                                return (obj_type - 1, freq_idx, channels);
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    (1, 4, 2) // Default: AAC-LC (profile 1), 44100 Hz (index 4), Stereo (2)
}

/// Pure-Rust zero-dependency demuxer: converts SoundCloud HLS fragmented MP4 (`init.mp4 + data*.m4s`)
/// into a clean standard ADTS `.aac` stream playable natively by `rodio`/`symphonia-aac`.
pub fn fmp4_to_adts_aac(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut profile = 1u8;
    let mut freq_idx = 4u8;
    let mut channels = 2u8;
    let mut trex_default_size = 0usize;
    let mut pending_sizes: Vec<usize> = Vec::new();
    let mut out = Vec::with_capacity(data.len());

    let mut off = 0usize;
    while off + 8 <= data.len() {
        let mut sz = be_u32(data, off) as usize;
        let hdr = if sz == 1 && off + 16 <= data.len() {
            sz = u64::from_be_bytes([
                data[off + 8], data[off + 9], data[off + 10], data[off + 11],
                data[off + 12], data[off + 13], data[off + 14], data[off + 15],
            ]) as usize;
            16
        } else if sz == 0 {
            sz = data.len() - off;
            8
        } else {
            8
        };
        if sz < hdr || off + sz > data.len() {
            break;
        }
        let btype = &data[off + 4..off + 8];
        let body = &data[off + hdr..off + sz];

        if btype == b"moov" {
            // Reject CENC/DRM-encrypted MP4 streams (`enca` / `sinf` / `schm`)
            if body.windows(4).any(|w| w == b"enca" || w == b"sinf") {
                return Err("SoundCloud поток защищён DRM (encrypted)".to_string());
            }
            let (p, f, c) = find_aac_config_in_moov(body);
            profile = p;
            freq_idx = f;
            channels = c;
            if let Some(mvex) = find_box(body, b"mvex") {
                if let Some(trex) = find_box(mvex, b"trex") {
                    if trex.len() >= 20 {
                        trex_default_size = be_u32(trex, 16) as usize;
                    }
                }
            }
        } else if btype == b"moof" {
            pending_sizes.clear();
            if let Some(traf) = find_box(body, b"traf") {
                let mut def_sz = trex_default_size;
                if let Some(tfhd) = find_box(traf, b"tfhd") {
                    if tfhd.len() >= 8 {
                        let flags = be_u32(tfhd, 0) & 0x00FF_FFFF;
                        let mut p = 8usize;
                        if (flags & 0x000001) != 0 { p += 8; } // base_data_offset
                        if (flags & 0x000002) != 0 { p += 4; } // sample_description_index
                        if (flags & 0x000008) != 0 { p += 4; } // default_sample_duration
                        if (flags & 0x000010) != 0 && p + 4 <= tfhd.len() {
                            def_sz = be_u32(tfhd, p) as usize;
                        }
                    }
                }
                if let Some(trun) = find_box(traf, b"trun") {
                    if trun.len() >= 8 {
                        let flags = be_u32(trun, 0) & 0x00FF_FFFF;
                        let count = be_u32(trun, 4) as usize;
                        let mut p = 8usize;
                        if (flags & 0x000001) != 0 { p += 4; } // data_offset
                        if (flags & 0x000004) != 0 { p += 4; } // first_sample_flags
                        let has_dur = (flags & 0x000100) != 0;
                        let has_size = (flags & 0x000200) != 0;
                        let has_flags = (flags & 0x000400) != 0;
                        let has_cto = (flags & 0x000800) != 0;
                        for _ in 0..count {
                            if has_dur { p += 4; }
                            let ssz = if has_size && p + 4 <= trun.len() {
                                let v = be_u32(trun, p) as usize;
                                p += 4;
                                v
                            } else {
                                def_sz
                            };
                            if has_flags { p += 4; }
                            if has_cto { p += 4; }
                            if ssz > 0 {
                                pending_sizes.push(ssz);
                            }
                        }
                    }
                }
            }
        } else if btype == b"mdat" && !pending_sizes.is_empty() {
            let mut mpos = 0usize;
            for &ssz in &pending_sizes {
                if mpos + ssz > body.len() {
                    break;
                }
                let flen = ssz + 7;
                if flen < 8192 {
                    out.push(0xFF);
                    out.push(0xF1);
                    out.push(((profile & 0x03) << 6) | ((freq_idx & 0x0F) << 2) | ((channels >> 2) & 0x01));
                    out.push(((channels & 0x03) << 6) | (((flen >> 11) & 0x03) as u8));
                    out.push(((flen >> 3) & 0xFF) as u8);
                    out.push((((flen & 0x07) as u8) << 5) | 0x1F);
                    out.push(0xFC);
                    out.extend_from_slice(&body[mpos..mpos + ssz]);
                }
                mpos += ssz;
            }
            pending_sizes.clear();
        }
        off += sz;
    }

    if out.len() < 1024 {
        return Err("Не удалось извлечь AAC-фреймы из SoundCloud fMP4".to_string());
    }
    Ok(out)
}

pub fn parse_hls_m3u8(m3u: &str) -> (Option<String>, Vec<String>) {
    let mut init_uri = None;
    let mut segs = Vec::new();
    for line in m3u.lines() {
        let t = line.trim();
        if t.starts_with("#EXT-X-MAP:") {
            if let Some(pos) = t.find("URI=\"") {
                let after = &t[pos + 5..];
                if let Some(end) = after.find('"') {
                    init_uri = Some(after[..end].to_string());
                }
            }
        } else if t.starts_with("http://") || t.starts_with("https://") {
            segs.push(t.to_string());
        }
    }
    (init_uri, segs)
}

// ============================================================================
// YouTube / YouTube Music Provider (Native InnerTube search + Piped / yt-dlp)
// ============================================================================

fn parse_duration_hms(s: &str) -> u64 {
    let parts: Vec<u64> = s
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [m, s] => (m * 60 + s) * 1000,
        [h, m, s] => (h * 3600 + m * 60 + s) * 1000,
        _ => 0,
    }
}

fn yt_text(val: Option<&serde_json::Value>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) {
        return s.trim().to_string();
    }
    if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
        let mut out = String::new();
        for r in runs {
            if let Some(t) = r.get("text").and_then(|x| x.as_str()) {
                out.push_str(t);
            }
        }
        return out.trim().to_string();
    }
    String::new()
}

fn collect_yt_videos(val: &serde_json::Value, out: &mut Vec<Track>, seen: &mut HashSet<String>) {
    if out.len() >= 18 {
        return;
    }
    match val {
        serde_json::Value::Object(map) => {
            if let Some(vr) = map
                .get("videoRenderer")
                .or_else(|| map.get("playlistVideoRenderer"))
            {
                if let Some(vid) = vr.get("videoId").and_then(|v| v.as_str()) {
                    if vid.len() == 11 && seen.insert(vid.to_string()) {
                        let title = yt_text(vr.get("title"));
                        let author = {
                            let a = yt_text(vr.get("ownerText"));
                            if !a.is_empty() {
                                a
                            } else {
                                let b = yt_text(vr.get("shortBylineText"));
                                if !b.is_empty() { b } else { "YouTube".into() }
                            }
                        };
                        let dur_ms = parse_duration_hms(&yt_text(vr.get("lengthText")));
                        if !title.is_empty() {
                            out.push(Track {
                                id: format!("yt:{vid}"),
                                album_id: None,
                                artist_id: None,
                                artist_list: Vec::new(),
                                title,
                                artists: author.replace(" - Topic", ""),
                                album_title: "YouTube".to_string(),
                                duration_ms: dur_ms,
                                cover_uri: Some(format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg")),
                                available: true,
                                explicit: false,
                                r128_i: None,
                                r128_tp: None,
                            });
                        }
                    }
                }
            }
            for v in map.values() {
                collect_yt_videos(v, out, seen);
                if out.len() >= 18 {
                    break;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                collect_yt_videos(v, out, seen);
                if out.len() >= 18 {
                    break;
                }
            }
        }
        _ => {}
    }
}

pub fn yt_search(query: &str) -> Result<Vec<Track>, String> {
    let http = make_ext_http()?;
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": "ru",
                "gl": "RU"
            }
        },
        "query": query.trim()
    });
    let resp = http.post_json(
        "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
        &payload.to_string(),
    )?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("YouTube search HTTP {}", resp.status));
    }
    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("YT JSON: {e}"))?;
    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    collect_yt_videos(&val, &mut tracks, &mut seen);
    Ok(tracks)
}

pub fn extract_yt_video_id(url: &str) -> Option<String> {
    let u = url.trim();
    if let Some(pos) = u.find("v=") {
        let cand: String = u[pos + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if cand.len() == 11 {
            return Some(cand);
        }
    }
    for prefix in ["youtu.be/", "youtube.com/shorts/", "music.youtube.com/watch?v="] {
        if let Some(pos) = u.find(prefix) {
            let cand: String = u[pos + prefix.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if cand.len() == 11 {
                return Some(cand);
            }
        }
    }
    None
}

pub fn extract_yt_playlist_id(url: &str) -> Option<String> {
    let pos = url.find("list=")?;
    let cand: String = url[pos + 5..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cand.len() >= 10 {
        Some(cand)
    } else {
        None
    }
}

pub fn extract_yt_channel_id(url: &str) -> Option<String> {
    let raw = url.trim().split('?').next().unwrap_or(url);
    if let Some(pos) = raw.find("/channel/") {
        let cand: String = raw[pos + 9..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if cand.starts_with("UC") && cand.len() >= 16 {
            return Some(cand);
        }
    }
    None
}

fn yt_is_channel_url(url: &str) -> bool {
    let l = url.to_lowercase();
    l.contains("/@") || l.contains("/channel/") || l.contains("/c/") || l.contains("/user/")
}

pub fn yt_resolve_url(yt_url: &str) -> Result<ExternalResolveOutcome, String> {
    let http = make_ext_http()?;
    if let Some(list_id) = extract_yt_playlist_id(yt_url) {
        let payload = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20250101.00.00",
                    "hl": "ru",
                    "gl": "RU"
                }
            },
            "browseId": format!("VL{list_id}")
        });
        let resp = http.post_json(
            "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false",
            &payload.to_string(),
        )?;
        if resp.status == 200 {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                let mut tracks = Vec::new();
                let mut seen = HashSet::new();
                collect_yt_videos(&val, &mut tracks, &mut seen);
                if !tracks.is_empty() {
                    let title = val
                        .pointer("/metadata/playlistMetadataRenderer/title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("YouTube плейлист")
                        .to_string();
                    return Ok(ExternalResolveOutcome::Playlist {
                        title,
                        source: "YT",
                        tracks,
                    });
                }
            }
        }
    }

    if let Some(vid) = extract_yt_video_id(yt_url) {
        let oembed = format!(
            "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={vid}&format=json"
        );
        let (title, author) = if let Ok(r) = http.get(&oembed, false) {
            if r.status == 200 {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&r.body) {
                    (
                        v.get("title").and_then(|s| s.as_str()).unwrap_or("YouTube трек").to_string(),
                        v.get("author_name").and_then(|s| s.as_str()).unwrap_or("YouTube").to_string(),
                    )
                } else {
                    ("YouTube трек".into(), "YouTube".into())
                }
            } else {
                ("YouTube трек".into(), "YouTube".into())
            }
        } else {
            ("YouTube трек".into(), "YouTube".into())
        };
        return Ok(ExternalResolveOutcome::SingleTrack(Track {
            id: format!("yt:{vid}"),
            album_id: None,
            artist_id: None,
            artist_list: Vec::new(),
            title,
            artists: author.replace(" - Topic", ""),
            album_title: "YouTube".into(),
            duration_ms: 0,
            cover_uri: Some(format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg")),
            available: true,
            explicit: false,
            r128_i: None,
            r128_tp: None,
        }));
    }

    // YouTube / YouTube Music Channel or Artist Profile (@handle, /channel/UC..., /c/..., /user/...)
    if yt_is_channel_url(yt_url) {
        let mut browse_id = extract_yt_channel_id(yt_url);
        if browse_id.is_none() {
            let norm_url = yt_url
                .trim()
                .replace("music.youtube.com/", "www.youtube.com/");
            let nav_payload = serde_json::json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": "2.20250101.00.00",
                        "hl": "ru",
                        "gl": "RU"
                    }
                },
                "url": norm_url
            });
            if let Ok(nr) = http.post_json(
                "https://www.youtube.com/youtubei/v1/navigation/resolve_url?prettyPrint=false",
                &nav_payload.to_string(),
            ) {
                if nr.status == 200 {
                    if let Ok(nv) = serde_json::from_slice::<serde_json::Value>(&nr.body) {
                        browse_id = nv
                            .pointer("/endpoint/browseEndpoint/browseId")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                    }
                }
            }
        }

        if let Some(bid) = browse_id {
            // Request Videos tab ("EgZ2aWRlb3PyBgQKAjoA") for clean channel video/track list
            let browse_payload = serde_json::json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": "2.20250101.00.00",
                        "hl": "ru",
                        "gl": "RU"
                    }
                },
                "browseId": bid,
                "params": "EgZ2aWRlb3PyBgQKAjoA"
            });
            let mut val_opt: Option<serde_json::Value> = None;
            if let Ok(br) = http.post_json(
                "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false",
                &browse_payload.to_string(),
            ) {
                if br.status == 200 {
                    val_opt = serde_json::from_slice(&br.body).ok();
                }
            }
            let mut tracks = Vec::new();
            let mut seen = HashSet::new();
            let mut name = "YouTube канал".to_string();
            let mut avatar_url: Option<String> = None;

            if let Some(ref val) = val_opt {
                collect_yt_videos(val, &mut tracks, &mut seen);
                if let Some(t) = val
                    .pointer("/metadata/channelMetadataRenderer/title")
                    .and_then(|v| v.as_str())
                {
                    name = t.replace(" - Topic", "");
                }
                avatar_url = val
                    .pointer("/metadata/channelMetadataRenderer/avatar/thumbnails/0/url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            }
            // Fallback to default channel home tab if videos tab was empty (e.g. Topic channels)
            if tracks.is_empty() {
                let home_payload = serde_json::json!({
                    "context": {
                        "client": {
                            "clientName": "WEB",
                            "clientVersion": "2.20250101.00.00",
                            "hl": "ru",
                            "gl": "RU"
                        }
                    },
                    "browseId": bid
                });
                if let Ok(br) = http.post_json(
                    "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false",
                    &home_payload.to_string(),
                ) {
                    if br.status == 200 {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&br.body) {
                            collect_yt_videos(&val, &mut tracks, &mut seen);
                            if let Some(t) = val
                                .pointer("/metadata/channelMetadataRenderer/title")
                                .and_then(|v| v.as_str())
                            {
                                name = t.replace(" - Topic", "");
                            }
                            if avatar_url.is_none() {
                                avatar_url = val
                                    .pointer("/metadata/channelMetadataRenderer/avatar/thumbnails/0/url")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string);
                            }
                        }
                    }
                }
            }
            // Fill missing channel author names on videoRenderer entries from channel home
            for tr in &mut tracks {
                if tr.artists.is_empty() || tr.artists == "YouTube" {
                    tr.artists = name.clone();
                }
            }
            if !tracks.is_empty() {
                return Ok(ExternalResolveOutcome::ArtistProfile {
                    name,
                    subtitle: "YouTube · Канал / Исполнитель".into(),
                    source: "YT",
                    avatar_url,
                    tracks,
                });
            }
        }
    }

    Err("Не удалось распознать ссылку YouTube".to_string())
}

/// Scores how closely an external candidate matches the original track,
/// rejecting remixes / slowed / sped-up / covers / wrong duration when not in the original title.
pub fn score_external_match(
    orig_artist: &str,
    orig_title: &str,
    orig_dur_ms: u64,
    cand_artist: &str,
    cand_title: &str,
    cand_dur_ms: u64,
) -> Option<i32> {
    let ot = orig_title.trim().to_lowercase();
    let oa = orig_artist
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let ct = cand_title.trim().to_lowercase();
    let ca = cand_artist.trim().to_lowercase();
    let combined = format!("{ca} {ct}");

    // Reject obvious edits/remixes/covers unless the original track itself contains that word
    for bad in [
        "slowed",
        "sped up",
        "speed up",
        "nightcore",
        "remix",
        "instrumental",
        "type beat",
        "karaoke",
        "караоке",
        "минус",
        "cover",
        "кавер",
        "8d audio",
        "bass boosted",
        "reverb",
        "mashup",
        "snippet",
        "сниппет",
        "demo",
        "reaction",
        "реакция",
        "разбор",
    ] {
        if ct.contains(bad) && !ot.contains(bad) {
            return None;
        }
    }

    // Must match at least one meaningful word from the original title
    let title_words: Vec<&str> = ot
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .collect();
    if !title_words.is_empty() {
        let matched = title_words.iter().filter(|w| ct.contains(**w)).count();
        if matched * 2 < title_words.len() {
            return None;
        }
    } else if !ot.is_empty() && !ct.contains(&ot) {
        return None;
    }

    // Reject wild duration mismatches (> 20s difference when both durations are known)
    let mut score = 0i32;
    if orig_dur_ms > 20_000 && cand_dur_ms > 20_000 {
        let diff_s = orig_dur_ms.abs_diff(cand_dur_ms) / 1000;
        if diff_s > 20 {
            return None;
        }
        score += (diff_s as i32) * 3;
    }

    // Exact title & artist bonuses (lower score = better match)
    if ct == ot {
        score -= 40;
    } else if ct.contains(&ot) {
        score -= 20;
    }
    if !oa.is_empty() && (ca.contains(&oa) || combined.contains(&oa)) {
        score -= 25;
    } else if !oa.is_empty() {
        score += 35;
    }

    Some(score)
}

/// Cross-service original/fallback resolver: searches SoundCloud first (fast ADTS AAC,
/// almost always uncensored original masters), then YouTube.
/// `strict` requires close title + duration match and rejects remixes/slowed edits.
pub fn find_external_fallback_audio(
    artist: &str,
    title: &str,
    orig_dur_ms: u64,
    strict: bool,
) -> Result<(ExternalAudioStream, String), String> {
    let query = clean_track_query(artist, title);

    // 1. Try SoundCloud first (fastest + clean original audio)
    if let Ok((sc_tracks, _)) = sc_search(&query) {
        let mut ranked: Vec<(i32, Track)> = sc_tracks
            .into_iter()
            .filter_map(|t| {
                let sc = score_external_match(artist, title, orig_dur_ms, &t.artists, &t.title, t.duration_ms);
                match sc {
                    Some(s) => Some((s, t)),
                    None if !strict => Some((100, t)),
                    None => None,
                }
            })
            .collect();
        ranked.sort_by_key(|(s, _)| *s);
        for (_, cand) in ranked.into_iter().take(3) {
            if let Some(sc_id) = cand.id.strip_prefix("sc:") {
                if let Ok(stream) = sc_prepare_audio(sc_id) {
                    return Ok((stream, "ORIG SC".to_string()));
                }
            }
        }
    }

    // 2. Fallback to YouTube / YouTube Music
    if let Ok(yt_tracks) = yt_search(&query) {
        let mut ranked: Vec<(i32, Track)> = yt_tracks
            .into_iter()
            .filter_map(|t| {
                let sc = score_external_match(artist, title, orig_dur_ms, &t.artists, &t.title, t.duration_ms);
                match sc {
                    Some(s) => Some((s, t)),
                    None if !strict => Some((100, t)),
                    None => None,
                }
            })
            .collect();
        ranked.sort_by_key(|(s, _)| *s);
        for (_, cand) in ranked.into_iter().take(2) {
            if let Some(yt_id) = cand.id.strip_prefix("yt:") {
                if let Ok(stream) = yt_prepare_audio(yt_id) {
                    return Ok((stream, "ORIG YT".to_string()));
                }
            }
        }
    }

    Err(format!("Оригинал «{query}» не найден на SoundCloud и YouTube"))
}

fn find_or_download_ytdlp() -> Option<PathBuf> {
    // 1. Check %APPDATA%\ym-rs\yt-dlp.exe first
    let local = AppConfig::app_dir().join("yt-dlp.exe");
    if local.exists() {
        return Some(local);
    }
    // 2. Check PATH
    if Command::new("yt-dlp")
        .arg("--version")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("yt-dlp"));
    }
    // 3. Auto-download official yt-dlp.exe once into %APPDATA%\ym-rs\yt-dlp.exe (zero manual setup!)
    let http = make_ext_http().ok()?;
    let resp = http
        .get(
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            false,
        )
        .ok()?;
    if resp.status == 200 && resp.body.len() > 2_000_000 {
        let _ = fs::create_dir_all(AppConfig::app_dir());
        let tmp = AppConfig::app_dir().join("yt-dlp.tmp");
        if fs::write(&tmp, &resp.body).is_ok() && fs::rename(&tmp, &local).is_ok() {
            return Some(local);
        }
    }
    None
}

pub fn yt_prepare_audio(video_id: &str) -> Result<ExternalAudioStream, String> {
    let http = make_ext_http()?;
    // 1. Try fast Piped instances first (0 external tools, ~300ms)
    for base in [
        "https://api.piped.private.coffee",
        "https://pipedapi.adminforge.de",
    ] {
        let url = format!("{base}/streams/{video_id}");
        if let Ok(resp) = http.get(&url, false) {
            if resp.status == 200 {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                    if let Some(streams) = val.get("audioStreams").and_then(|s| s.as_array()) {
                        let best = streams
                            .iter()
                            .filter(|s| {
                                s.get("mimeType")
                                    .and_then(|m| m.as_str())
                                    .map(|m| m.starts_with("audio/mp4"))
                                    .unwrap_or(false)
                            })
                            .max_by_key(|s| s.get("bitrate").and_then(|b| b.as_u64()).unwrap_or(0));
                        if let Some(st) = best {
                            if let Some(u) = st.get("url").and_then(|x| x.as_str()) {
                                return Ok(ExternalAudioStream::DirectUrl {
                                    url: u.to_string(),
                                    badge: "YT M4A".into(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Reliable fallback via yt-dlp.exe (auto-downloaded once into %APPDATA%\ym-rs\yt-dlp.exe!)
    let bin = find_or_download_ytdlp()
        .ok_or_else(|| "YouTube требует yt-dlp (не удалось скачать yt-dlp.exe)".to_string())?;
    let watch_url = format!("https://www.youtube.com/watch?v={video_id}");
    let out = Command::new(&bin)
        .args([
            "-f",
            "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio",
            "-g",
            "--no-playlist",
            "--no-warnings",
            &watch_url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("yt-dlp launch: {e}"))?;
    if out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = stdout.lines().find(|l| l.trim().starts_with("http")) {
            return Ok(ExternalAudioStream::DirectUrl {
                url: line.trim().to_string(),
                badge: "YT M4A".into(),
            });
        }
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let short_err: String = err.lines().last().unwrap_or("ошибка yt-dlp").chars().take(120).collect();
    Err(format!("YouTube поток недоступен: {short_err}"))
}

// ============================================================================
// Playlist Export / Import (.m3u8, .txt, .json) & Duplicate Detector
// ============================================================================

pub fn export_playlist_file(path: &Path, title: &str, tracks: &[Track]) -> Result<usize, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m3u8")
        .to_lowercase();

    let content = match ext.as_str() {
        "json" => {
            let saved: Vec<SavedTrack> = tracks.iter().map(SavedTrack::from).collect();
            let obj = serde_json::json!({
                "title": title,
                "exported_by": "ym-rs",
                "tracks": saved
            });
            serde_json::to_string_pretty(&obj).map_err(|e| format!("JSON: {e}"))?
        }
        "txt" => {
            let mut s = format!("# {title}\n");
            for tr in tracks {
                s.push_str(&format!("{} — {}\n", tr.artists, tr.title));
            }
            s
        }
        _ => {
            // Standard Extended M3U8
            let mut s = format!("#EXTM3U\n#PLAYLIST:{title}\n");
            for tr in tracks {
                let secs = tr.duration_ms / 1000;
                s.push_str(&format!("#EXTINF:{secs},{} - {}\n", tr.artists, tr.title));
                if let Some(sc_id) = tr.id.strip_prefix("sc:") {
                    s.push_str(&format!("https://soundcloud.com/tracks/{sc_id}\n"));
                } else if let Some(yt_id) = tr.id.strip_prefix("yt:") {
                    s.push_str(&format!("https://www.youtube.com/watch?v={yt_id}\n"));
                } else if let Some(ref alid) = tr.album_id {
                    s.push_str(&format!(
                        "https://music.yandex.ru/album/{alid}/track/{}\n",
                        tr.id
                    ));
                } else {
                    s.push_str(&format!("https://music.yandex.ru/track/{}\n", tr.id));
                }
            }
            s
        }
    };

    fs::write(path, content).map_err(|e| format!("Ошибка записи файла: {e}"))?;
    Ok(tracks.len())
}

pub enum ImportedPlaylistData {
    ReadyTracks { title: String, tracks: Vec<Track> },
    SearchQueries { title: String, queries: Vec<String> },
}

pub fn parse_imported_playlist(path: &Path) -> Result<ImportedPlaylistData, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("Чтение файла: {e}"))?;
    let default_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Импортированный плейлист")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    if ext == "json" || raw.trim_start().starts_with('{') || raw.trim_start().starts_with('[') {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            let title = val
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| default_title.clone());
            let arr_val = if val.is_array() {
                Some(&val)
            } else {
                val.get("tracks")
            };
            if let Some(arr) = arr_val {
                if let Ok(saved) = serde_json::from_value::<Vec<SavedTrack>>(arr.clone()) {
                    let tracks: Vec<Track> = saved.into_iter().map(Track::from).collect();
                    if !tracks.is_empty() {
                        return Ok(ImportedPlaylistData::ReadyTracks { title, tracks });
                    }
                }
            }
        }
    }

    let mut title = default_title;
    let mut queries = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(pl) = t.strip_prefix("#PLAYLIST:") {
            if !pl.trim().is_empty() {
                title = pl.trim().to_string();
            }
            continue;
        }
        if let Some(extinf) = t.strip_prefix("#EXTINF:") {
            if let Some((_, name)) = extinf.split_once(',') {
                let n = name.trim();
                if !n.is_empty() {
                    queries.push(n.to_string());
                }
            }
            continue;
        }
        if t.starts_with('#') || t.starts_with("http://") || t.starts_with("https://") {
            continue;
        }
        queries.push(t.to_string());
    }

    if queries.is_empty() {
        return Err("В файле не найдено треков для импорта".to_string());
    }
    Ok(ImportedPlaylistData::SearchQueries { title, queries })
}

/// Returns indices of duplicate tracks (keeps first occurrence, flags subsequent exact-ID or artist+title dupes).
pub fn find_duplicate_indices(tracks: &[Track]) -> Vec<usize> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut dupes = Vec::new();

    for (idx, tr) in tracks.iter().enumerate() {
        let norm_title = tr.title.trim().to_lowercase();
        let norm_art = tr
            .artists
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let key = format!("{norm_art}|{norm_title}");
        let id_new = seen_ids.insert(tr.id.clone());
        let key_new = norm_title.is_empty() || seen_keys.insert(key);
        if !id_new || !key_new {
            dupes.push(idx);
        }
    }
    dupes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_track(id: &str, artist: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            album_id: None,
            artist_id: None,
            artist_list: Vec::new(),
            title: title.into(),
            artists: artist.into(),
            album_title: String::new(),
            duration_ms: 120_000,
            cover_uri: None,
            available: true,
            explicit: false,
            r128_i: None,
            r128_tp: None,
        }
    }

    #[test]
    fn parses_hls_map_and_segments() {
        let m3u = "#EXTM3U\n#EXT-X-MAP:URI=\"https://cdn/init.mp4\"\n#EXTINF:10.0,\nhttps://cdn/data000.m4s\nhttps://cdn/data001.m4s\n";
        let (init, segs) = parse_hls_m3u8(m3u);
        assert_eq!(init.as_deref(), Some("https://cdn/init.mp4"));
        assert_eq!(segs.len(), 2);
    }

    #[test]
    fn detects_id_and_normalized_title_duplicates() {
        let list = vec![
            mk_track("1", "Платина", "Король"),
            mk_track("2", "Kai Angel", "1 more"),
            mk_track("1", "Платина", "Король"),
            mk_track("99", "платина, Big Baby Tape", "  Король "),
        ];
        assert_eq!(find_duplicate_indices(&list), vec![2, 3]);
    }

    #[test]
    fn extracts_youtube_video_and_playlist_ids() {
        assert_eq!(
            extract_yt_video_id("https://www.youtube.com/watch?v=RJFaG9cXz00&list=PL1234567890"),
            Some("RJFaG9cXz00".into())
        );
        assert_eq!(
            extract_yt_video_id("https://youtu.be/dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_yt_playlist_id("https://music.youtube.com/playlist?list=PLabcdef12345"),
            Some("PLabcdef12345".into())
        );
        assert_eq!(
            extract_yt_channel_id("https://www.youtube.com/channel/UC1234567890abcdef1234"),
            Some("UC1234567890abcdef1234".into())
        );
    }

    #[test]
    fn parses_yandex_music_urls_and_cleans_queries() {
        assert_eq!(
            parse_yandex_url("https://music.yandex.ru/album/12345/track/998877?utm=1"),
            Some(YandexUrlTarget::Track("998877".into()))
        );
        assert_eq!(
            parse_yandex_url("https://music.yandex.ru/album/554433"),
            Some(YandexUrlTarget::Album("554433".into()))
        );
        assert_eq!(
            parse_yandex_url("https://music.yandex.ru/artist/771122/tracks"),
            Some(YandexUrlTarget::Artist("771122".into()))
        );
        assert_eq!(
            parse_yandex_url("https://music.yandex.ru/users/fr3izy9/playlists/1003"),
            Some(YandexUrlTarget::Playlist {
                owner: "fr3izy9".into(),
                kind: 1003
            })
        );
        assert_eq!(
            clean_track_query("Kai Angel - Topic", "gladiator (Official Music Video)"),
            "Kai Angel gladiator"
        );
        // Rejects slowed/remix edits, accepts exact original master
        assert!(score_external_match("Kai Angel", "gladiator", 103_000, "random", "gladiator (slowed + reverb)", 125_000).is_none());
        assert!(score_external_match("Kai Angel", "gladiator", 103_000, "Kai Angel", "gladiator", 104_000).is_some());
    }
}
