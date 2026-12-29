//! Local Spotify-Wrapped / Yandex-Year-in-Review listening statistics engine (`%APPDATA%\ym-rs\stats.json`).
use crate::config::AppConfig;
use crate::external::track_source_tag;
use crate::models::Track;
use crate::win_ffi::local_time_parts;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayEvent {
    pub track_id: String,
    pub title: String,
    pub artists: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub cover_uri: Option<String>,
    #[serde(default = "default_src")]
    pub source: String, // "YM" | "SC" | "YT"
    pub listened_ms: u64,
    pub duration_ms: u64,
    pub completed: bool,
    pub skipped: bool,
    pub ts_unix: u64,
    pub local_hour: u8,
    pub weekday: u8, // 0=Sun..6=Sat
    pub day_key: u32, // YYYYMMDD
    #[serde(default)]
    pub explicit: bool,
}

fn default_src() -> String {
    "YM".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatsStore {
    pub events: Vec<PlayEvent>,
}

impl StatsStore {
    pub fn path() -> PathBuf {
        AppConfig::app_dir().join("stats.json")
    }

    pub fn load() -> Self {
        let Ok(raw) = fs::read_to_string(Self::path()) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn record(&mut self, track: &Track, listened_ms: u64) {
        if listened_ms < 3_000 {
            return;
        }
        let dur = track.duration_ms.max(listened_ms);
        let completed = listened_ms >= 30_000 || (dur > 0 && listened_ms * 100 / dur >= 65);
        let skipped = !completed && listened_ms < 15_000;
        let ts_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (y, m, d, wd, hr) = local_time_parts();
        let day_key = (y as u32) * 10_000 + (m as u32) * 100 + (d as u32);

        self.events.push(PlayEvent {
            track_id: track.id.clone(),
            title: track.title.clone(),
            artists: track.artists.clone(),
            album: track.album_title.clone(),
            cover_uri: track.cover_uri.clone(),
            source: track_source_tag(&track.id).to_string(),
            listened_ms,
            duration_ms: dur,
            completed,
            skipped,
            ts_unix,
            local_hour: (hr as u8).min(23),
            weekday: (wd as u8).min(6),
            day_key,
            explicit: track.explicit,
        });
        if self.events.len() > 5000 {
            let drain = self.events.len() - 5000;
            self.events.drain(0..drain);
        }
        self.save();
    }
}

#[derive(Debug, Clone)]
pub struct RankedArtist {
    pub name: String,
    pub plays: usize,
    pub total_ms: u64,
    pub share_pct: f32,
}

#[derive(Debug, Clone)]
pub struct RankedTrack {
    pub track_id: String,
    pub title: String,
    pub artists: String,
    pub album: String,
    pub cover_uri: Option<String>,
    pub duration_ms: u64,
    pub plays: usize,
    pub total_ms: u64,
}

impl RankedTrack {
    pub fn to_track(&self) -> Track {
        Track {
            id: self.track_id.clone(),
            album_id: None,
            artist_id: None,
            artist_list: Vec::new(),
            title: self.title.clone(),
            artists: self.artists.clone(),
            album_title: self.album.clone(),
            duration_ms: self.duration_ms,
            cover_uri: self.cover_uri.clone(),
            available: true,
            explicit: false,
            r128_i: None,
            r128_tp: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StatsSummary {
    pub total_plays: usize,
    pub total_ms: u64,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub active_days: usize,
    pub best_streak_days: usize,
    pub completion_pct: u32,
    pub skip_pct: u32,
    pub explicit_pct: u32,
    pub archetype_title: String,
    pub archetype_desc: String,
    pub archetype_color: (u8, u8, u8),
    pub peak_hour: u8,
    pub peak_weekday_name: &'static str,
    pub hourly_ms: [u64; 24],
    pub top_artists: Vec<RankedArtist>,
    pub top_tracks: Vec<RankedTrack>,
    pub source_counts: (usize, usize, usize), // (YM, SC, YT)
}

fn day_key_to_serial(day_key: u32) -> i64 {
    let y = (day_key / 10_000) as i64;
    let m = ((day_key / 100) % 100) as i64;
    let d = (day_key % 100) as i64;
    // Howard Hinnant civil-to-days algorithm
    let yr = y - if m <= 2 { 1 } else { 0 };
    let era = yr.div_euclid(400);
    let yoe = yr - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn compute_summary(events: &[PlayEvent], period_days: Option<u64>) -> StatsSummary {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cutoff = period_days.map(|d| now_unix.saturating_sub(d * 86_400)).unwrap_or(0);

    let filtered: Vec<&PlayEvent> = events
        .iter()
        .filter(|e| e.ts_unix >= cutoff)
        .collect();

    let total_plays = filtered.len();
    let mut total_ms = 0u64;
    let mut completed_n = 0usize;
    let mut skipped_n = 0usize;
    let mut explicit_n = 0usize;
    let mut hourly_ms = [0u64; 24];
    let mut weekday_ms = [0u64; 7];
    let mut day_set: HashSet<u32> = HashSet::new();
    let mut src_ym = 0usize;
    let mut src_sc = 0usize;
    let mut src_yt = 0usize;

    let mut artist_map: HashMap<String, (usize, u64)> = HashMap::new();
    let mut track_map: HashMap<String, RankedTrack> = HashMap::new();

    for ev in &filtered {
        total_ms = total_ms.saturating_add(ev.listened_ms);
        if ev.completed {
            completed_n += 1;
        }
        if ev.skipped {
            skipped_n += 1;
        }
        if ev.explicit {
            explicit_n += 1;
        }
        hourly_ms[(ev.local_hour as usize).min(23)] += ev.listened_ms;
        weekday_ms[(ev.weekday as usize).min(6)] += ev.listened_ms;
        day_set.insert(ev.day_key);
        match ev.source.as_str() {
            "SC" => src_sc += 1,
            "YT" => src_yt += 1,
            _ => src_ym += 1,
        }

        for raw_a in ev.artists.split(',') {
            let a = raw_a.trim();
            if a.is_empty() {
                continue;
            }
            let e = artist_map.entry(a.to_string()).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.saturating_add(ev.listened_ms);
        }

        let te = track_map
            .entry(ev.track_id.clone())
            .or_insert_with(|| RankedTrack {
                track_id: ev.track_id.clone(),
                title: ev.title.clone(),
                artists: ev.artists.clone(),
                album: ev.album.clone(),
                cover_uri: ev.cover_uri.clone(),
                duration_ms: ev.duration_ms,
                plays: 0,
                total_ms: 0,
            });
        te.plays += 1;
        te.total_ms = te.total_ms.saturating_add(ev.listened_ms);
        if te.cover_uri.is_none() && ev.cover_uri.is_some() {
            te.cover_uri = ev.cover_uri.clone();
        }
    }

    // Best consecutive days streak
    let mut serials: Vec<i64> = day_set.iter().map(|&k| day_key_to_serial(k)).collect();
    serials.sort_unstable();
    let mut best_streak = 0usize;
    let mut cur_streak = 0usize;
    let mut prev_s: Option<i64> = None;
    for s in serials {
        if prev_s.map(|p| s == p + 1).unwrap_or(false) {
            cur_streak += 1;
        } else {
            cur_streak = 1;
        }
        best_streak = best_streak.max(cur_streak);
        prev_s = Some(s);
    }

    let unique_tracks = track_map.len();
    let unique_artists = artist_map.len();

    let mut top_artists: Vec<RankedArtist> = artist_map
        .into_iter()
        .map(|(name, (plays, ms))| RankedArtist {
            name,
            plays,
            total_ms: ms,
            share_pct: if total_ms > 0 {
                (ms as f32 * 100.0) / total_ms as f32
            } else {
                0.0
            },
        })
        .collect();
    top_artists.sort_by(|a, b| b.total_ms.cmp(&a.total_ms).then(b.plays.cmp(&a.plays)));
    top_artists.truncate(10);

    let mut top_tracks: Vec<RankedTrack> = track_map.into_values().collect();
    top_tracks.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.total_ms.cmp(&a.total_ms)));
    top_tracks.truncate(10);

    let peak_hour = hourly_ms
        .iter()
        .enumerate()
        .max_by_key(|(_, &v)| v)
        .map(|(h, _)| h as u8)
        .unwrap_or(21);

    let wd_names = [
        "Воскресенье",
        "Понедельник",
        "Вторник",
        "Среда",
        "Четверг",
        "Пятница",
        "Суббота",
    ];
    let peak_wd = weekday_ms
        .iter()
        .enumerate()
        .max_by_key(|(_, &v)| v)
        .map(|(i, _)| wd_names[i])
        .unwrap_or("Пятница");

    let night_ms: u64 = hourly_ms[22] + hourly_ms[23] + hourly_ms[0] + hourly_ms[1] + hourly_ms[2] + hourly_ms[3] + hourly_ms[4];
    let morning_ms: u64 = hourly_ms[5] + hourly_ms[6] + hourly_ms[7] + hourly_ms[8] + hourly_ms[9] + hourly_ms[10];
    let top_art_share = top_artists.first().map(|a| a.share_pct).unwrap_or(0.0);
    let discovery_ratio = if total_plays > 0 {
        unique_tracks as f32 / total_plays as f32
    } else {
        0.0
    };

    let (archetype_title, archetype_desc, archetype_color) = if total_plays == 0 {
        (
            "Стартовая волна".to_string(),
            "Послушай несколько треков — здесь появятся твоя аура, пиковые часы и Топ-10".to_string(),
            (255, 212, 0),
        )
    } else if total_ms > 0 && night_ms * 100 / total_ms >= 38 {
        (
            "Ночной меломан".to_string(),
            format!("Твой пик в {peak_hour:02}:00 — лучшие треки у тебя включаются, когда город засыпает"),
            (156, 86, 255),
        )
    } else if (src_sc + src_yt) > 0 && src_ym > 0 {
        (
            "Мульти-платформенный диджей".to_string(),
            "Ты миксуешь Яндекс Музыку с SoundCloud и YouTube, не ограничиваясь одним каталогом".to_string(),
            (255, 118, 48),
        )
    } else if total_plays >= 6 && top_art_share >= 24.0 {
        let top_n = top_artists.first().map(|a| a.name.as_str()).unwrap_or("фаворита");
        (
            "Верный фанат".to_string(),
            format!("{top_n} держит {top_art_share:.0}% твоего эфира — ты знаешь, что качает"),
            (255, 68, 142),
        )
    } else if total_plays >= 6 && discovery_ratio >= 0.78 {
        (
            "Охотник за новинками".to_string(),
            "Почти каждый трек в твоём эфире — новый. Тебе важны свежие открытия".to_string(),
            (58, 224, 146),
        )
    } else if total_ms > 0 && morning_ms * 100 / total_ms >= 36 {
        (
            "Утренний заряд".to_string(),
            format!("Твой пик активности в {peak_hour:02}:00 — музыка разгоняет твой день с утра"),
            (255, 206, 26),
        )
    } else {
        (
            "На своей волне".to_string(),
            format!("Любимый день — {peak_wd}, пиковый час — {peak_hour:02}:00. Ровный и сочный ритм"),
            (255, 212, 0),
        )
    };

    StatsSummary {
        total_plays,
        total_ms,
        unique_tracks,
        unique_artists,
        active_days: day_set.len(),
        best_streak_days: best_streak,
        completion_pct: if total_plays > 0 {
            ((completed_n * 100) / total_plays) as u32
        } else {
            0
        },
        skip_pct: if total_plays > 0 {
            ((skipped_n * 100) / total_plays) as u32
        } else {
            0
        },
        explicit_pct: if total_plays > 0 {
            ((explicit_n * 100) / total_plays) as u32
        } else {
            0
        },
        archetype_title,
        archetype_desc,
        archetype_color,
        peak_hour,
        peak_weekday_name: peak_wd,
        hourly_ms,
        top_artists,
        top_tracks,
        source_counts: (src_ym, src_sc, src_yt),
    }
}

pub fn format_summary_share_text(s: &StatsSummary, period_label: &str) -> String {
    let mins = s.total_ms / 60_000;
    let hrs = mins / 60;
    let rem_m = mins % 60;
    let mut out = format!(
        "🎧 Мои итоги YM-RS ({period_label})\n✨ Портрет: {}\n⏱ Прослушано: {} ч {} мин ({} треков)\n🔥 Стрик: {} дн · Дослушивания: {}% · Пик: {:02}:00\n",
        s.archetype_title, hrs, rem_m, s.total_plays, s.best_streak_days, s.completion_pct, s.peak_hour
    );
    if !s.top_artists.is_empty() {
        out.push_str("\nТоп артистов:\n");
        for (i, a) in s.top_artists.iter().take(5).enumerate() {
            out.push_str(&format!("{}. {} ({} мин)\n", i + 1, a.name, a.total_ms / 60_000));
        }
    }
    if !s.top_tracks.is_empty() {
        out.push_str("\nТоп треков:\n");
        for (i, t) in s.top_tracks.iter().take(5).enumerate() {
            out.push_str(&format!("{}. {} — {} ({}x)\n", i + 1, t.artists, t.title, t.plays));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_streak_archetype_and_top_rankings() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mk = |tid: &str, art: &str, hr: u8, day: u32, ms: u64| PlayEvent {
            track_id: tid.into(),
            title: format!("Track {tid}"),
            artists: art.into(),
            album: String::new(),
            cover_uri: None,
            source: "YM".into(),
            listened_ms: ms,
            duration_ms: 180_000,
            completed: true,
            skipped: false,
            ts_unix: now,
            local_hour: hr,
            weekday: 5,
            day_key: day,
            explicit: false,
        };
        let events = vec![
            mk("1", "Платина", 23, 20261227, 180_000),
            mk("1", "Платина", 23, 20261228, 180_000),
            mk("2", "Baby Cute", 1, 20261229, 150_000),
        ];
        let s = compute_summary(&events, None);
        assert_eq!(s.total_plays, 3);
        assert_eq!(s.best_streak_days, 3);
        assert_eq!(s.archetype_title, "Ночной меломан");
        assert_eq!(s.top_artists[0].name, "Платина");
        assert_eq!(s.top_tracks[0].plays, 2);
    }
}
