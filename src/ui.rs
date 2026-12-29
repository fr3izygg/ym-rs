use crate::api::{
    extract_token, LyricsResult, WaveSessionFeedback, WaveSessionResponse, WaveSettings,
    YandexMusicClient, OAUTH_URL,
};
use crate::audio::{list_output_devices, AudioEngine, EQ_LABELS, EQ_PRESETS};
use crate::config::{AppConfig, LocalPlaylist, SavedTrack};
use crate::crypto::LyricLine;
use crate::discord_rpc::{DiscordRpc, PresenceTrack};
use crate::external::{
    clean_track_query, export_playlist_file, find_duplicate_indices, find_external_fallback_audio,
    parse_imported_playlist, parse_yandex_url, sc_playlist_tracks, sc_prepare_audio,
    sc_resolve_url, sc_search, yt_prepare_audio, yt_resolve_url, yt_search,
    ExternalAudioStream, ExternalPlaylistCard, ExternalResolveOutcome, ImportedPlaylistData,
    YandexUrlTarget,
};
use crate::smtc::{
    SmtcController, SMTC_BTN_NEXT, SMTC_BTN_PAUSE, SMTC_BTN_PLAY, SMTC_BTN_PREVIOUS, SMTC_BTN_STOP,
};
use crate::stats::{compute_summary, format_summary_share_text, StatsStore};
use crate::gfx::{
    alpha_blit, build_ai_orb_bmp, build_aiset_banner_bmp, build_aurora_banner,
    build_gradient_tile, build_header_glow, build_likes_tile_3d, build_mood_folder_art,
    build_plus_avatar_ring_bmp, build_plus_pill_bmp, build_vertical_fade_bmp,
    build_ym_logo_bmp, create_dib_from_bgra, create_ym_app_icon,
    draw_aa_circle, draw_glass_pill, rgba_to_rounded_bgra, IconCache, IconKind, WaveBlobCanvas,
};

const ONEST_FONT_BYTES: &[u8] = include_bytes!("../assets/Onest.ttf");
use crate::http::HttpStreamReader;
use crate::mem::{current_ram_mb, trim_working_set};
use crate::models::{
    format_ms, format_total_duration, AlbumDetail, AlbumSummary, ArtistBriefInfo, ArtistSummary,
    ChartTrackEntry, HomeFeed, PlaylistSummary, RecentContextTarget, SearchAllResult,
    StationSummary, Track, WaveModel,
};
use crate::win_ffi::*;
use rand::Rng;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const WM_APP_EVENT: u32 = WM_APP + 1;
const WM_TRAYICON: u32 = WM_APP + 2;
const WM_APP_SMTC: u32 = WM_APP + 3;
const TRAY_ICON_ID: u32 = 1;
const TRAY_CMD_OPEN: usize = 4001;
const TRAY_CMD_PLAY_PAUSE: usize = 4002;
const TRAY_CMD_NEXT: usize = 4003;
const TRAY_CMD_PREV: usize = 4004;
const TRAY_CMD_EXIT: usize = 4005;

const TIMER_TICK_ID: usize = 1;
const HOTKEY_PLAY_PAUSE: i32 = 101;
const HOTKEY_NEXT: i32 = 102;
const HOTKEY_PREV: i32 = 103;

const ID_EDIT_TOKEN: usize = 1001;
const ID_EDIT_SEARCH: usize = 1002;
const ID_EDIT_FILTER: usize = 1003;
const ID_EDIT_MODAL: usize = 1004;

// Dynamic 3-Theme Official 2026 Palette (Yandex 2026 Black, Dark Graphite, Light)
#[derive(Clone, Copy)]
struct ThemePalette {
    outer_bg: COLORREF,
    bg: COLORREF,
    bg_rgb: (u8, u8, u8),
    sidebar: COLORREF,
    bar: COLORREF,
    bar_played: COLORREF,
    card: COLORREF,
    card_hov: COLORREF,
    hover: COLORREF,
    active_row: COLORREF,
    border: COLORREF,
    text: COLORREF,
    muted: COLORREF,
    dim: COLORREF,
    accent: COLORREF,
    accent_hov: COLORREF,
    black: COLORREF,
    plus: COLORREF,
    red: COLORREF,
    green: COLORREF,
    input_bg: COLORREF,
    is_light: bool,
}

fn palette_for(mode: u8) -> ThemePalette {
    match mode {
        1 => ThemePalette {
            // Deep Dark Graphite
            outer_bg: rgb(10, 10, 13),
            bg: rgb(20, 20, 25),
            bg_rgb: (20, 20, 25),
            sidebar: rgb(10, 10, 13),
            bar: rgb(32, 32, 38),
            bar_played: rgb(52, 52, 62),
            card: rgb(28, 28, 35),
            card_hov: rgb(38, 38, 48),
            hover: rgb(32, 32, 42),
            active_row: rgb(42, 40, 26),
            border: rgb(42, 42, 52),
            text: rgb(246, 246, 250),
            muted: rgb(152, 152, 168),
            dim: rgb(102, 102, 118),
            accent: rgb(255, 221, 0),
            accent_hov: rgb(255, 230, 56),
            black: rgb(12, 12, 14),
            plus: rgb(148, 96, 255),
            red: rgb(242, 85, 96),
            green: rgb(82, 228, 122),
            input_bg: rgb(24, 24, 30),
            is_light: false,
        },
        2 => ThemePalette {
            // Official Light
            outer_bg: rgb(240, 240, 244),
            bg: rgb(255, 255, 255),
            bg_rgb: (255, 255, 255),
            sidebar: rgb(240, 240, 244),
            bar: rgb(238, 238, 244),
            bar_played: rgb(220, 220, 230),
            card: rgb(246, 246, 250),
            card_hov: rgb(234, 234, 242),
            hover: rgb(238, 238, 245),
            active_row: rgb(255, 246, 204),
            border: rgb(224, 224, 234),
            text: rgb(18, 18, 22),
            muted: rgb(104, 104, 118),
            dim: rgb(148, 148, 164),
            accent: rgb(255, 212, 0),
            accent_hov: rgb(245, 198, 0),
            black: rgb(16, 16, 18),
            plus: rgb(126, 72, 242),
            red: rgb(220, 56, 72),
            green: rgb(32, 174, 86),
            input_bg: rgb(244, 244, 248),
            is_light: true,
        },
        _ => ThemePalette {
            // Official Yandex Music 2026 (v5.133) Pure Black + #121212 Floating Card
            outer_bg: rgb(0, 0, 0),
            bg: rgb(18, 18, 18),
            bg_rgb: (18, 18, 18),
            sidebar: rgb(0, 0, 0),
            bar: rgb(34, 34, 34),
            bar_played: rgb(56, 56, 56),
            card: rgb(28, 28, 30),
            card_hov: rgb(40, 40, 44),
            hover: rgb(32, 32, 36),
            active_row: rgb(42, 40, 24),
            border: rgb(38, 38, 42),
            text: rgb(246, 246, 248),
            muted: rgb(146, 146, 154),
            dim: rgb(96, 96, 106),
            accent: rgb(255, 221, 0),
            accent_hov: rgb(255, 232, 64),
            black: rgb(12, 12, 14),
            plus: rgb(148, 92, 255),
            red: rgb(242, 85, 96),
            green: rgb(96, 224, 96),
            input_bg: rgb(26, 26, 28),
            is_light: false,
        },
    }
}

// Dark constants for aurora/immersive cinema overlays
#[allow(dead_code)]
const C_BG: COLORREF = rgb(13, 13, 16);
const C_CARD: COLORREF = rgb(27, 27, 34);
const C_HOVER: COLORREF = rgb(31, 31, 40);
const C_BORDER: COLORREF = rgb(38, 38, 48);
const C_TEXT: COLORREF = rgb(245, 245, 248);
const C_MUTED: COLORREF = rgb(150, 150, 166);
const C_ACCENT: COLORREF = rgb(255, 204, 0);
const C_ACCENT_HOV: COLORREF = rgb(255, 216, 48);
const C_BLACK: COLORREF = rgb(14, 14, 16);
const C_RED: COLORREF = rgb(242, 85, 96);
const C_INPUT_BG: COLORREF = rgb(26, 26, 34);

const SIDEBAR_W: i32 = 232;
const BAR_H: i32 = 84;
const ROW_H: i32 = 54;
const MAX_IMG_CACHE: usize = 42;
const MAX_RAM_HISTORY: usize = 60;

const WAVE_STATIONS: &[(&str, &str)] = &[
    ("user:onyourwave", "Моя волна"),
    ("activity:wake-up", "Просыпаюсь"),
    ("activity:road-trip", "В дороге"),
    ("activity:work-background", "Работаю"),
    ("activity:workout", "Тренируюсь"),
    ("activity:fall-asleep", "Засыпаю"),
    ("genre:rusrap", "Русский рэп"),
    ("genre:pop", "Поп"),
    ("genre:rock", "Рок"),
    ("genre:electronics", "Электроника"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightDrawer {
    None,
    Lyrics,
    Queue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionTab {
    Playlists,
    Albums,
    Artists,
    Downloaded,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrackSort {
    Default,
    Title,
    Artist,
    Duration,
}

impl TrackSort {
    fn label(self) -> &'static str {
        match self {
            TrackSort::Default => "По умолчанию",
            TrackSort::Title => "По названию",
            TrackSort::Artist => "По исполнителю",
            TrackSort::Duration => "По длительности",
        }
    }

    fn next(self) -> Self {
        match self {
            TrackSort::Default => TrackSort::Title,
            TrackSort::Title => TrackSort::Artist,
            TrackSort::Artist => TrackSort::Duration,
            TrackSort::Duration => TrackSort::Default,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SleepTimerMode {
    Off,
    EndOfTrack,
    Until(Instant),
}

#[derive(Clone, PartialEq, Eq)]
enum ActiveView {
    Home,
    Trends,
    Stations,
    Collection,
    Stats,
    Likes,
    Search,
    Chart,
    Playlist { uid: u64, kind: u64, title: String },
    LocalPlaylist { id: String },
    ExternalProfile,
    Artist { id: String, name: String },
    Album { id: String, title: String },
    SimilarTracks { track_id: String, title: String },
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ImgKey {
    url: String,
    size: i32,
    circle: bool,
}

#[derive(Clone)]
enum ActiveModal {
    None,
    WaveSettings,
    Equalizer,
    SleepTimer,
    AppSettings,
    CreatePlaylist,
    RenamePlaylist { uid: u64, kind: u64 },
    DeletePlaylistConfirm { uid: u64, kind: u64, title: String },
}

#[derive(Clone)]
enum ContextMenu {
    Track {
        x: i32,
        y: i32,
        track: Track,
        playlist_ctx: Option<(u64, u64, usize)>,
    },
    ArtistPicker {
        x: i32,
        y: i32,
        artists: Vec<(String, String)>,
    },
    AudioDevicePicker {
        x: i32,
        y: i32,
        devices: Vec<String>,
    },
}

#[derive(Clone)]
enum Action {
    // Login
    OpenOAuth,
    LoginPasteClipboard,
    LoginSubmit,
    // Sidebar
    NavHome,
    NavTrends,
    NavStations,
    NavCollection,
    NavStats,
    NavLikes,
    NavSearch,
    SetSearchSource(u8), // 0=YM, 1=SC, 2=YT, 3=All
    OpenExternalPlaylist { source: &'static str, id: String, title: String },
    OpenLocalPlaylist(String),
    DeleteLocalPlaylist(String),
    MigratePlaylistToYandex,
    SaveExternalProfileToCollection,
    ImportPlaylistFile,
    ExportCurrentView,
    DedupeCurrentView,
    SetStatsPeriod(u8), // 0=All, 1=30d, 2=7d
    CreateTopTracksPlaylist,
    CopyStatsCard,
    SetAiSetTab(u8),
    OpenCreatePlaylistModal,
    OpenPlaylist(u64, u64, String),
    OpenAppSettings,
    ToggleCensor,
    TrimRam,
    Logout,
    // Home / Wave / Stations
    PlayOrToggleWave,
    OpenWaveSettings,
    ShakeWave,
    OpenChart,
    OpenAlbum(String, String),
    OpenArtist(String, String),
    PlayAlbumImmediate(String, String),
    PlayPlaylistImmediate(u64, u64, String),
    WavePlayAlbum(String, String),
    WavePlayPlaylist(u64, u64, String),
    WavePlayArtist(String, String),
    ResetToMyWave,
    ToggleWaveVolPopover,
    StartStationWave(String, String),
    // Collection
    SetCollectionTab(CollectionTab),
    PlayLikesAll,
    // Detail header
    NavBack,
    NavForward,
    PlayCurrentView(bool),
    CycleSort,
    DownloadCurrentView,
    ToggleLikeAlbum(String),
    ToggleLikeArtist(String),
    OpenRenamePlaylistModal(u64, u64, String),
    OpenDeletePlaylistModal(u64, u64, String),
    FocusFilter,
    ClearFilter,
    // Search
    FocusSearch,
    ClearSearch,
    RunSearch,
    RunSearchQuery(String),
    // Track rows
    PlayTrackAt(usize),
    PlayTrackDirect(Track, Vec<Track>, usize),
    ToggleLikeTrack(Track),
    OpenTrackMenu(Track, Option<(u64, u64, usize)>, i32, i32),
    OpenTrackArtists(Track, i32, i32),
    OpenTrackAlbum(Track),
    ShiftLyricsOffset(i64),
    // Context menu
    CtxPlayNext(Track),
    CtxAddToQueue(Track),
    CtxAddToPlaylist(u64, u64, String, Track),
    CtxRemoveFromPlaylist(u64, u64, usize),
    CtxTrackRadio(Track),
    CtxSimilarTracks(Track),
    CtxToggleDownload(Track),
    CtxPlayExternalFallback(Track),
    CtxPickUncensoredFile(Track),
    CtxRemoveUncensoredOverride(Track),
    CtxGoArtist(String, String),
    CtxGoAlbum(String, String),
    CtxDislike(Track),
    CtxCopyTitle(Track),
    CtxCopyLink(Track),
    CtxCreatePlaylistWithTrack,
    // Player bar
    ToggleImmersive,
    ToggleMiniPlayer,
    PlayerTogglePlay,
    PlayerPrev,
    PlayerNext,
    PlayerToggleShuffle,
    PlayerCycleRepeat,
    PlayerToggleLike,
    PlayerDislikeCurrent,
    PlayerToggleFlac,
    PlayerToggleMute,
    PlayerToggleLyrics,
    PlayerToggleQueue,
    OpenEqModal,
    OpenSleepTimerModal,
    SeekToMs(u64),
    QueueJump(usize),
    // EQ & Speed/Effects modal
    SelectEqPreset(usize),
    SetPlaybackSpeed(u16), // speed * 100 (e.g. 75, 84, 100, 124, 125, 150, 200)
    ToggleReverb,
    ApplySlowedReverb,
    ApplyNightcore,
    ResetEq,
    // Sleep timer modal
    SetSleepTimer(u32), // 0 = off, 1 = end of track, else minutes
    // App settings modal
    SetThemeMode(u8),
    ToggleNormalizeLoudness,
    ToggleAutoExternalFallback,
    OpenAudioDevicePicker(i32, i32),
    SelectAudioDevice(Option<String>),
    ToggleCrossfade,
    CycleCrossfadeSecs,
    ToggleDiscordRpc,
    ToggleMinimizeToTray,
    ClearDownloadsCache,
    OpenConfigFolder,
    // Wave settings modal
    SelectStation(&'static str),
    SetWaveLang(&'static str),
    SetWaveDiv(&'static str),
    SetWaveMood(&'static str),
    ResetWaveSettings,
    ApplyWaveSettings,
    // Generic modal
    ModalCancel,
    ModalConfirm,
    CloseContextMenu,
    DismissError,
    NoOp,
}

struct HitZone {
    rect: RECT,
    action: Action,
    hand: bool,
}

enum WorkerEvent {
    AuthOk {
        account: crate::models::AccountInfo,
        client: YandexMusicClient,
    },
    AuthErr(String),
    HomeFeedLoaded(HomeFeed),
    LikesLoaded {
        tracks: Vec<Track>,
        liked_ids: HashSet<String>,
    },
    LikedAlbumsLoaded(Vec<AlbumSummary>),
    LikedArtistsLoaded(Vec<ArtistSummary>),
    PlaylistsLoaded(Vec<PlaylistSummary>),
    PlaylistTracksLoaded {
        uid: u64,
        kind: u64,
        tracks: Vec<Track>,
        cover_uri: Option<String>,
        auto_play: bool,
    },
    ChartLoaded(Vec<ChartTrackEntry>),
    ArtistBriefLoaded {
        info: ArtistBriefInfo,
        auto_play: bool,
    },
    AlbumDetailLoaded {
        detail: AlbumDetail,
        auto_play: bool,
    },
    SimilarTracksLoaded {
        track_id: String,
        tracks: Vec<Track>,
    },
    StationsLoaded(Vec<StationSummary>),
    TrackDownloaded {
        track: Track,
        badge: String,
    },
    TrackDownloadFailed {
        track_id: String,
        msg: String,
    },
    SearchSuggestLoaded {
        query: String,
        suggestions: Vec<String>,
    },
    SearchLoaded(SearchAllResult),
    ExternalSearchLoaded {
        query: String,
        sc_tracks: Vec<Track>,
        sc_playlists: Vec<ExternalPlaylistCard>,
        yt_tracks: Vec<Track>,
    },
    ExternalUrlResolved(ExternalResolveOutcome),
    YandexUrlTrackLoaded(Track),
    YandexUrlPlaylistLoaded {
        uid: u64,
        kind: u64,
        title: String,
        tracks: Vec<Track>,
        cover_uri: Option<String>,
    },
    PlaylistMigratedToYandex {
        summary: PlaylistSummary,
        tracks: Vec<Track>,
        matched: usize,
        total: usize,
    },
    ImportedPlaylistReady {
        title: String,
        source: String,
        tracks: Vec<Track>,
    },
    WaveLastSynced(WaveModel),
    WaveLoaded {
        request_id: u64,
        station: String,
        response: WaveSessionResponse,
        append: bool,
        auto_play: bool,
    },
    PlaylistCreated(PlaylistSummary),
    PlaylistRenamed {
        uid: u64,
        kind: u64,
        title: String,
    },
    PlaylistDeleted {
        uid: u64,
        kind: u64,
    },
    StreamReady {
        request_id: u64,
        reader: HttpStreamReader,
        badge: String,
        track: Track,
    },
    PreloadedStreamReady {
        track_id: String,
        reader: HttpStreamReader,
        badge: String,
    },
    LocalFileReady {
        request_id: u64,
        path: std::path::PathBuf,
        badge: String,
        track: Track,
    },
    StreamErr {
        request_id: u64,
        msg: String,
    },
    PlayerCoverLoaded {
        request_id: u64,
        w: i32,
        h: i32,
        bgra: Vec<u8>,
        accent: (u8, u8, u8),
    },
    ImgLoaded {
        key: ImgKey,
        bgra: Vec<u8>,
        accent: (u8, u8, u8),
    },
    LyricsLoaded {
        track_id: String,
        res: Result<LyricsResult, String>,
    },
    LikeReverted {
        track_id: String,
        liked: bool,
    },
    Toast(String),
    Error(String),
}

struct GdiRes {
    font_mem_handle: *mut core::ffi::c_void,
    font_mega: HFONT,
    font_mega_xl: HFONT,
    font_pill_lg: HFONT,
    font_nav: HFONT,
    font_nav_bold: HFONT,
    font_brand_top: HFONT,
    font_brand_bot: HFONT,
    font_hero: HFONT,
    font_h1: HFONT,
    font_h2: HFONT,
    font_bold: HFONT,
    font_regular: HFONT,
    font_small: HFONT,
    font_tiny: HFONT,
    font_lyric_active: HFONT,
    font_lyric_big: HFONT,
    brush_input: HBRUSH,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    app_icon: HICON,
    logo_bmp: HBITMAP,
    plus_pill_bmp: HBITMAP,
    plus_ring_bmp: HBITMAP,
    likes_tile_bmp: HBITMAP,
    chart_tile_bmp: HBITMAP,
    fade_top_bmp: HBITMAP,
    fade_bot_bmp: HBITMAP,
    aiset_bmps: [HBITMAP; 4],
    folder_bmps: [HBITMAP; 5],
    ai_orb_bmp: HBITMAP,
}

impl GdiRes {
    fn new() -> Self {
        let mut num_fonts: u32 = 0;
        let font_mem_handle = unsafe {
            AddFontMemResourceEx(
                ONEST_FONT_BYTES.as_ptr() as *const core::ffi::c_void,
                ONEST_FONT_BYTES.len() as u32,
                ptr::null_mut(),
                &mut num_fonts,
            )
        };
        let face_main = if !font_mem_handle.is_null() {
            "Onest"
        } else {
            "Segoe UI Variable Display"
        };
        let make_font = |face_name: &str, h: i32, weight: i32| -> HFONT {
            let face = to_wide(face_name);
            unsafe {
                CreateFontW(
                    -h,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    DEFAULT_PITCH,
                    face.as_ptr(),
                )
            }
        };
        Self {
            font_mem_handle,
            font_mega: make_font(face_main, 92, FW_EXTRABOLD),
            font_mega_xl: make_font(face_main, 122, FW_EXTRABOLD),
            font_pill_lg: make_font(face_main, 19, FW_BOLD),
            font_nav: make_font(face_main, 16, FW_NORMAL),
            font_nav_bold: make_font(face_main, 16, FW_BOLD),
            font_brand_top: make_font(face_main, 14, FW_BOLD),
            font_brand_bot: make_font(face_main, 26, FW_EXTRABOLD),
            font_hero: make_font(face_main, 32, FW_EXTRABOLD),
            font_h1: make_font(face_main, 23, FW_BOLD),
            font_h2: make_font(face_main, 18, FW_BOLD),
            font_bold: make_font(face_main, 14, FW_SEMIBOLD),
            font_regular: make_font(face_main, 14, FW_NORMAL),
            font_small: make_font(face_main, 12, FW_NORMAL),
            font_tiny: make_font(face_main, 11, FW_MEDIUM),
            font_lyric_active: make_font(face_main, 17, FW_BOLD),
            font_lyric_big: make_font(face_main, 24, FW_BOLD),
            brush_input: unsafe { CreateSolidBrush(C_INPUT_BG) },
            cursor_arrow: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
            cursor_hand: unsafe { LoadCursorW(ptr::null_mut(), IDC_HAND) },
            app_icon: create_ym_app_icon(),
            logo_bmp: build_ym_logo_bmp(40),
            plus_pill_bmp: build_plus_pill_bmp(62, 20),
            plus_ring_bmp: build_plus_avatar_ring_bmp(40),
            likes_tile_bmp: build_likes_tile_3d(128),
            chart_tile_bmp: build_gradient_tile(
                128,
                128,
                14.0,
                (255, 188, 14),
                (238, 92, 42),
                (136, 28, 168),
            ),
            fade_top_bmp: build_vertical_fade_bmp(120, (0, 0, 0), true),
            fade_bot_bmp: build_vertical_fade_bmp(120, (0, 0, 0), false),
            aiset_bmps: [
                build_aiset_banner_bmp(320, 74, 14.0, 0),
                build_aiset_banner_bmp(320, 74, 14.0, 1),
                build_aiset_banner_bmp(320, 74, 14.0, 2),
                build_aiset_banner_bmp(320, 74, 14.0, 3),
            ],
            folder_bmps: [
                build_mood_folder_art(128, 0),
                build_mood_folder_art(128, 1),
                build_mood_folder_art(128, 2),
                build_mood_folder_art(128, 3),
                build_mood_folder_art(128, 4),
            ],
            ai_orb_bmp: build_ai_orb_bmp(42),
        }
    }
}

impl Drop for GdiRes {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.font_mega,
                self.font_mega_xl,
                self.font_pill_lg,
                self.font_nav,
                self.font_nav_bold,
                self.font_brand_top,
                self.font_brand_bot,
                self.font_hero,
                self.font_h1,
                self.font_h2,
                self.font_bold,
                self.font_regular,
                self.font_small,
                self.font_tiny,
                self.font_lyric_active,
                self.font_lyric_big,
            ] {
                DeleteObject(f);
            }
            if !self.font_mem_handle.is_null() {
                RemoveFontMemResourceEx(self.font_mem_handle);
            }
            DeleteObject(self.brush_input);
            if !self.app_icon.is_null() {
                DestroyIcon(self.app_icon);
            }
            for b in [
                self.logo_bmp,
                self.plus_pill_bmp,
                self.plus_ring_bmp,
                self.likes_tile_bmp,
                self.chart_tile_bmp,
                self.fade_top_bmp,
                self.fade_bot_bmp,
                self.ai_orb_bmp,
            ] {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
            for b in self.aiset_bmps {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
            for b in self.folder_bmps {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
        }
    }
}

struct AppState {
    hwnd: HWND,
    gdi: GdiRes,
    icons: IconCache,
    edit_token: HWND,
    edit_search: HWND,
    edit_filter: HWND,
    edit_modal: HWND,

    // Reusable GDI backbuffer + cached ambient gradients
    bb_dc: HDC,
    bb_bmp: HBITMAP,
    bb_w: i32,
    bb_h: i32,
    aurora_bmp: HBITMAP,
    aurora_w: i32,
    aurora_h: i32,
    aurora_accent: (u8, u8, u8),
    aurora_phase: f32,
    wave_blob: WaveBlobCanvas,
    wave_blob_phase: f32,
    active_wheel_key: Option<String>,
    ai_set_tab: u8,
    header_glow_bmp: HBITMAP,
    header_glow_accent: (u8, u8, u8),
    header_glow_theme: u8,

    config: AppConfig,
    audio: AudioEngine,
    discord_rpc: DiscordRpc,
    smtc: Option<SmtcController>,
    last_smtc_playing: bool,
    last_smtc_paused: bool,
    last_smtc_track_id: Option<String>,
    client: Option<YandexMusicClient>,
    account: Option<crate::models::AccountInfo>,

    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,

    active_view: ActiveView,
    nav_stack: Vec<ActiveView>,
    nav_forward: Vec<ActiveView>,
    collection_tab: CollectionTab,
    track_sort: TrackSort,
    right_drawer: RightDrawer,
    immersive_open: bool,
    mini_mode: bool,
    normal_window_rect: Option<RECT>,
    modal: ActiveModal,
    pending_playlist_track: Option<Track>,
    ctx_menu: Option<ContextMenu>,

    // Wave & Stations state (1:1 with official desktop VibeContext)
    active_station: String,
    active_station_name: String,
    wave_display_title: String,
    wave_settings: WaveSettings,
    wave_draft: WaveSettings,
    wave_reshuffle: bool,
    wave_request_id: u64,
    wave_is_active_context: bool,
    wave_session_id: Option<String>,
    wave_batch_id: Option<String>,
    wave_track_batches: HashMap<String, String>,
    wave_pending_feedbacks: Vec<WaveSessionFeedback>,
    wave_terminated: bool,
    wave_tracks: Vec<Track>,
    wave_recent_ids: VecDeque<String>,
    wave_recent_full_ids: VecDeque<String>,
    wave_loading_more: bool,
    stations: Vec<StationSummary>,
    stations_loading: bool,

    // Data caches
    home_feed: HomeFeed,
    liked_tracks: Vec<Track>,
    liked_ids: HashSet<String>,
    liked_albums: Vec<AlbumSummary>,
    liked_album_ids: HashSet<String>,
    liked_artists: Vec<ArtistSummary>,
    liked_artist_ids: HashSet<String>,
    playlists: Vec<PlaylistSummary>,
    playlist_tracks: HashMap<(u64, u64), Vec<Track>>,
    playlist_covers: HashMap<(u64, u64), String>,
    chart_entries: Vec<ChartTrackEntry>,
    artist_briefs: HashMap<String, ArtistBriefInfo>,
    album_details: HashMap<String, AlbumDetail>,
    similar_tracks_map: HashMap<String, Vec<Track>>,
    downloaded_ids: HashSet<String>,
    downloading_ids: HashSet<String>,
    search_res: SearchAllResult,
    search_source: u8, // 0=YM, 1=SC, 2=YT, 3=All
    ext_sc_tracks: Vec<Track>,
    ext_sc_playlists: Vec<ExternalPlaylistCard>,
    ext_yt_tracks: Vec<Track>,
    ext_profile: Option<(String, String, &'static str, Option<String>, Vec<Track>)>,
    migrating_playlist: bool,
    ext_search_loading: bool,
    search_query_submitted: String,
    search_suggestions: Vec<String>,
    last_suggest_text: String,
    last_suggest_at: Instant,
    filter_text: String,
    stats_store: StatsStore,
    stats_period: u8,
    active_play_track: Option<(Track, Instant)>,
    wheel_scroll_pos: f32,
    wheel_scroll_vel: f32,

    // Playback state
    queue: Vec<Track>,
    queue_index: usize,
    current_track: Option<Track>,
    current_badge: String,
    current_accent: (u8, u8, u8),
    play_request_id: u64,
    loading_stream: bool,
    preloaded_stream: Option<(String, HttpStreamReader, String)>,
    preloading_track_id: Option<String>,
    crossfade_triggered_id: Option<String>,
    pending_resume_ms: u64,
    last_rpc_sync: Instant,
    last_rpc_playing: bool,
    last_rpc_track_id: Option<String>,
    shuffle: bool,
    repeat_mode: RepeatMode,
    muted: bool,
    pre_mute_volume: f32,
    sleep_timer: SleepTimerMode,
    last_finished_seq: u64,
    eq_tick: u32,
    eq_slider_rects: [RECT; 5],
    dragging_eq_band: Option<usize>,
    queue_row_rects: Vec<(usize, RECT)>,
    dragging_queue_idx: Option<usize>,
    drag_queue_start_y: i32,
    drag_queue_active: bool,
    drag_queue_target: Option<usize>,
    lyric_row_hits: Vec<(RECT, String)>,

    // Covers & image cache
    player_cover_bmp: HBITMAP,
    player_cover_w: i32,
    player_cover_h: i32,
    img_cache: HashMap<ImgKey, (HBITMAP, (u8, u8, u8))>,
    img_order: VecDeque<ImgKey>,
    img_inflight: HashSet<ImgKey>,
    img_job_tx: Option<Sender<(YandexMusicClient, ImgKey)>>,

    // Lyrics
    lyrics_track_id: Option<String>,
    lyrics_lines: Vec<LyricLine>,
    lyrics_source: Option<String>,
    lyrics_status: Option<String>,
    lyrics_scroll: i32,
    lyrics_manual_until: Option<Instant>,

    // Layout & interaction
    loading_view: bool,
    status_msg: Option<String>,
    toast_until: Option<Instant>,
    error_msg: Option<String>,
    error_until: Option<Instant>,
    scroll_y: i32,
    max_scroll_y: i32,
    queue_scroll_y: i32,
    seek_bar_rect: RECT,
    vol_bar_rect: RECT,
    wave_vol_open: bool,
    wave_vol_btn_rect: RECT,
    wave_vol_popover_rect: RECT,
    wave_vol_track_rect: RECT,
    dragging_wave_vol: bool,
    dragging_seek: bool,
    dragging_vol: bool,
    hover_seek_ratio: Option<f32>,
    mouse_x: i32,
    mouse_y: i32,
    last_hover_idx: Option<usize>,
    last_seek_hover: bool,
    hits: Vec<HitZone>,

    // RAM profiler
    ram_mb: Option<f64>,
    ram_peak_mb: f32,
    ram_min_mb: f32,
    ram_history: VecDeque<f32>,
    last_ram_check: Instant,
    last_auto_trim: Instant,
}

impl Drop for AppState {
    fn drop(&mut self) {
        unsafe {
            if !self.player_cover_bmp.is_null() {
                DeleteObject(self.player_cover_bmp);
            }
            for (_, (bmp, _)) in self.img_cache.drain() {
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
            }
            for b in [self.aurora_bmp, self.header_glow_bmp, self.bb_bmp] {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
            if !self.bb_dc.is_null() {
                DeleteDC(self.bb_dc);
            }
        }
    }
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        let config = AppConfig::load();
        let audio = AudioEngine::new(
            config.volume,
            config.eq_bands,
            config.playback_speed,
            config.reverb_enabled,
            config.audio_device.clone(),
        );
        let discord_rpc = DiscordRpc::new(config.discord_rpc);
        let smtc = SmtcController::try_new(hwnd, WM_APP_SMTC);
        thread::spawn(|| AppConfig::prune_cover_cache());
        let (tx, rx) = mpsc::channel();
        let ram = current_ram_mb();
        let ram_f = ram.unwrap_or(0.0) as f32;
        let mut ram_history = VecDeque::with_capacity(MAX_RAM_HISTORY);
        if ram_f > 0.0 {
            ram_history.push_back(ram_f);
        }
        let default_accent = (255, 198, 24);
        let pal = palette_for(config.theme_mode);
        let aurora_bmp = build_aurora_banner(720, 196, 20.0, default_accent, 0.2);
        let wave_blob = WaveBlobCanvas::new(240);
        let header_glow_bmp = build_header_glow(220, 64, default_accent, pal.bg_rgb);
        let mut gdi = GdiRes::new();
        unsafe {
            DeleteObject(gdi.brush_input);
            gdi.brush_input = CreateSolidBrush(pal.input_bg);
        }
        let downloaded_ids = AppConfig::list_downloaded_track_ids();
        let stats_store = StatsStore::load();

        Self {
            hwnd,
            gdi,
            icons: IconCache::new(),
            edit_token: ptr::null_mut(),
            edit_search: ptr::null_mut(),
            edit_filter: ptr::null_mut(),
            edit_modal: ptr::null_mut(),
            bb_dc: ptr::null_mut(),
            bb_bmp: ptr::null_mut(),
            bb_w: 0,
            bb_h: 0,
            aurora_bmp,
            aurora_w: 720,
            aurora_h: 196,
            aurora_accent: default_accent,
            aurora_phase: 0.2,
            wave_blob,
            wave_blob_phase: 0.4,
            active_wheel_key: None,
            ai_set_tab: 0,
            header_glow_bmp,
            header_glow_accent: default_accent,
            header_glow_theme: config.theme_mode,
            pre_mute_volume: config.volume.max(0.2),
            config,
            audio,
            discord_rpc,
            smtc,
            last_smtc_playing: false,
            last_smtc_paused: false,
            last_smtc_track_id: None,
            client: None,
            account: None,
            tx,
            rx,
            active_view: ActiveView::Home,
            nav_stack: Vec::new(),
            nav_forward: Vec::new(),
            collection_tab: CollectionTab::Playlists,
            track_sort: TrackSort::Default,
            right_drawer: RightDrawer::None,
            immersive_open: false,
            mini_mode: false,
            normal_window_rect: None,
            modal: ActiveModal::None,
            pending_playlist_track: None,
            ctx_menu: None,
            active_station: "user:onyourwave".to_string(),
            active_station_name: "Моя волна".to_string(),
            wave_display_title: "Моя волна".to_string(),
            wave_settings: WaveSettings::default(),
            wave_draft: WaveSettings::default(),
            wave_reshuffle: false,
            wave_request_id: 0,
            wave_is_active_context: false,
            wave_session_id: None,
            wave_batch_id: None,
            wave_track_batches: HashMap::new(),
            wave_pending_feedbacks: Vec::new(),
            wave_terminated: false,
            wave_tracks: Vec::new(),
            wave_recent_ids: VecDeque::with_capacity(48),
            wave_recent_full_ids: VecDeque::with_capacity(48),
            wave_loading_more: false,
            stations: Vec::new(),
            stations_loading: false,
            home_feed: HomeFeed::default(),
            liked_tracks: Vec::new(),
            liked_ids: HashSet::new(),
            liked_albums: Vec::new(),
            liked_album_ids: HashSet::new(),
            liked_artists: Vec::new(),
            liked_artist_ids: HashSet::new(),
            playlists: Vec::new(),
            playlist_tracks: HashMap::new(),
            playlist_covers: HashMap::new(),
            chart_entries: Vec::new(),
            artist_briefs: HashMap::new(),
            album_details: HashMap::new(),
            similar_tracks_map: HashMap::new(),
            downloaded_ids,
            downloading_ids: HashSet::new(),
            search_res: SearchAllResult::default(),
            search_source: 0,
            ext_sc_tracks: Vec::new(),
            ext_sc_playlists: Vec::new(),
            ext_yt_tracks: Vec::new(),
            ext_profile: None,
            migrating_playlist: false,
            ext_search_loading: false,
            search_query_submitted: String::new(),
            search_suggestions: Vec::new(),
            last_suggest_text: String::new(),
            last_suggest_at: Instant::now(),
            filter_text: String::new(),
            stats_store,
            stats_period: 0,
            active_play_track: None,
            wheel_scroll_pos: 0.0,
            wheel_scroll_vel: 0.0,
            queue: Vec::new(),
            queue_index: 0,
            current_track: None,
            current_badge: String::new(),
            current_accent: default_accent,
            play_request_id: 0,
            loading_stream: false,
            preloaded_stream: None,
            preloading_track_id: None,
            crossfade_triggered_id: None,
            pending_resume_ms: 0,
            last_rpc_sync: Instant::now(),
            last_rpc_playing: false,
            last_rpc_track_id: None,
            shuffle: false,
            repeat_mode: RepeatMode::Off,
            muted: false,
            sleep_timer: SleepTimerMode::Off,
            last_finished_seq: 0,
            eq_tick: 0,
            eq_slider_rects: [RECT::default(); 5],
            dragging_eq_band: None,
            queue_row_rects: Vec::new(),
            dragging_queue_idx: None,
            drag_queue_start_y: 0,
            drag_queue_active: false,
            drag_queue_target: None,
            lyric_row_hits: Vec::new(),
            player_cover_bmp: ptr::null_mut(),
            player_cover_w: 0,
            player_cover_h: 0,
            img_cache: HashMap::new(),
            img_order: VecDeque::new(),
            img_inflight: HashSet::new(),
            img_job_tx: None,
            lyrics_track_id: None,
            lyrics_lines: Vec::new(),
            lyrics_source: None,
            lyrics_status: None,
            lyrics_scroll: 0,
            lyrics_manual_until: None,
            loading_view: false,
            status_msg: None,
            toast_until: None,
            error_msg: None,
            error_until: None,
            scroll_y: 0,
            max_scroll_y: 0,
            queue_scroll_y: 0,
            seek_bar_rect: RECT::default(),
            vol_bar_rect: RECT::default(),
            wave_vol_open: false,
            wave_vol_btn_rect: RECT::default(),
            wave_vol_popover_rect: RECT::default(),
            wave_vol_track_rect: RECT::default(),
            dragging_wave_vol: false,
            dragging_seek: false,
            dragging_vol: false,
            hover_seek_ratio: None,
            mouse_x: 0,
            mouse_y: 0,
            last_hover_idx: None,
            last_seek_hover: false,
            hits: Vec::with_capacity(128),
            ram_mb: ram,
            ram_peak_mb: ram_f,
            ram_min_mb: if ram_f > 0.0 { ram_f } else { 999.0 },
            ram_history,
            last_ram_check: Instant::now(),
            last_auto_trim: Instant::now(),
        }
    }

    fn init_controls(&mut self) {
        let edit_cls = to_wide("EDIT");
        let empty = to_wide("");
        let style_single = WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL;
        let inst = unsafe { GetModuleHandleW(ptr::null()) };

        unsafe {
            self.edit_token = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                empty.as_ptr(),
                style_single | ES_PASSWORD,
                0,
                0,
                100,
                26,
                self.hwnd,
                ID_EDIT_TOKEN as HMENU,
                inst,
                ptr::null_mut(),
            );
            SendMessageW(self.edit_token, WM_SETFONT, self.gdi.font_regular as WPARAM, 1);

            self.edit_search = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                empty.as_ptr(),
                style_single,
                0,
                0,
                100,
                26,
                self.hwnd,
                ID_EDIT_SEARCH as HMENU,
                inst,
                ptr::null_mut(),
            );
            SendMessageW(self.edit_search, WM_SETFONT, self.gdi.font_regular as WPARAM, 1);
            let cue_s = to_wide("Что вы чувствуете или ищете?");
            SendMessageW(self.edit_search, EM_SETCUEBANNER, 1, cue_s.as_ptr() as LPARAM);

            self.edit_filter = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                empty.as_ptr(),
                style_single,
                0,
                0,
                100,
                24,
                self.hwnd,
                ID_EDIT_FILTER as HMENU,
                inst,
                ptr::null_mut(),
            );
            SendMessageW(self.edit_filter, WM_SETFONT, self.gdi.font_small as WPARAM, 1);
            let cue_f = to_wide("Фильтр...");
            SendMessageW(self.edit_filter, EM_SETCUEBANNER, 1, cue_f.as_ptr() as LPARAM);

            self.edit_modal = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                empty.as_ptr(),
                style_single,
                0,
                0,
                100,
                26,
                self.hwnd,
                ID_EDIT_MODAL as HMENU,
                inst,
                ptr::null_mut(),
            );
            SendMessageW(self.edit_modal, WM_SETFONT, self.gdi.font_regular as WPARAM, 1);
        }

        if !self.config.token.is_empty() {
            let tok = self.config.token.clone();
            self.start_auth(tok);
        }
        self.sync_child_controls();
    }

    fn client_size(&self) -> (i32, i32) {
        let mut rc = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut rc) };
        (rc.width().max(1), rc.height().max(1))
    }

    fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, ptr::null(), 0) };
    }

    fn show_toast(&mut self, msg: String) {
        self.status_msg = Some(msg);
        self.toast_until = Some(Instant::now() + Duration::from_secs(3));
        self.invalidate();
    }

    fn show_error(&mut self, msg: String) {
        self.error_msg = Some(msg);
        self.error_until = Some(Instant::now() + Duration::from_secs(6));
        self.invalidate();
    }

    fn record_ram_sample(&mut self) {
        if let Some(mb) = current_ram_mb() {
            self.ram_mb = Some(mb);
            let f = mb as f32;
            if f > self.ram_peak_mb {
                self.ram_peak_mb = f;
            }
            if f > 0.1 && f < self.ram_min_mb {
                self.ram_min_mb = f;
            }
            if self.ram_history.len() >= MAX_RAM_HISTORY {
                self.ram_history.pop_front();
            }
            self.ram_history.push_back(f);
        }
    }

    fn pal(&self) -> ThemePalette {
        palette_for(self.config.theme_mode)
    }

    fn apply_dwm_chrome(&self) {
        let pal = self.pal();
        unsafe {
            let dark: i32 = if pal.is_light { 0 } else { 1 };
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const core::ffi::c_void,
                4,
            );
            let cap_col: u32 = pal.outer_bg;
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_CAPTION_COLOR,
                &cap_col as *const u32 as *const core::ffi::c_void,
                4,
            );
            let txt_col: u32 = pal.outer_bg; // hide redundant OS title text so the chrome melts seamlessly like official YM!
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_TEXT_COLOR,
                &txt_col as *const u32 as *const core::ffi::c_void,
                4,
            );
            let brd_col: u32 = pal.outer_bg;
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                &brd_col as *const u32 as *const core::ffi::c_void,
                4,
            );
        }
    }

    fn apply_theme_mode(&mut self, mode: u8) {
        let mode = mode.min(2);
        self.config.theme_mode = mode;
        let _ = self.config.save();
        let pal = self.pal();
        unsafe {
            DeleteObject(self.gdi.brush_input);
            self.gdi.brush_input = CreateSolidBrush(pal.input_bg);
        }
        self.apply_dwm_chrome();
        self.ensure_header_glow(self.header_glow_accent);
        self.invalidate();
    }

    fn ensure_wave_blob(&mut self, accent: (u8, u8, u8), phase: f32) {
        let energy = if self.audio.snapshot().is_playing { 1.0 } else { 0.72 };
        self.wave_blob.render(accent, phase, energy);
        self.wave_blob_phase = phase;
    }

    fn ensure_aurora(&mut self, target_w: i32, target_h: i32, accent: (u8, u8, u8), phase: f32) {
        let w = target_w.clamp(360, 1140);
        let h = target_h.clamp(160, 240);
        let phase_diff = (phase - self.aurora_phase).abs();
        let size_diff = (w - self.aurora_w).abs() > 24 || (h - self.aurora_h).abs() > 8;
        if self.aurora_bmp.is_null() || size_diff || self.aurora_accent != accent || phase_diff > 0.18 {
            if !self.aurora_bmp.is_null() {
                unsafe { DeleteObject(self.aurora_bmp) };
            }
            self.aurora_bmp = build_aurora_banner(w, h, 20.0, accent, phase);
            self.aurora_w = w;
            self.aurora_h = h;
            self.aurora_accent = accent;
            self.aurora_phase = phase;
        }
    }

    fn ensure_header_glow(&mut self, accent: (u8, u8, u8)) {
        if self.header_glow_bmp.is_null()
            || self.header_glow_accent != accent
            || self.header_glow_theme != self.config.theme_mode
        {
            if !self.header_glow_bmp.is_null() {
                unsafe { DeleteObject(self.header_glow_bmp) };
            }
            let base = self.pal().bg_rgb;
            self.header_glow_bmp = build_header_glow(220, 64, accent, base);
            self.header_glow_accent = accent;
            self.header_glow_theme = self.config.theme_mode;
        }
    }

    fn view_has_filter(&self) -> bool {
        matches!(
            self.active_view,
            ActiveView::Likes
                | ActiveView::Playlist { .. }
                | ActiveView::Chart
                | ActiveView::SimilarTracks { .. }
        )
    }

    fn eq_is_active(&self) -> bool {
        self.config.eq_bands.iter().any(|b| b.abs() >= 0.1)
    }

    fn toggle_mini_player(&mut self) {
        self.mini_mode = !self.mini_mode;
        self.ctx_menu = None;
        self.modal = ActiveModal::None;
        self.immersive_open = false;
        unsafe {
            if self.mini_mode {
                let mut rc = RECT::default();
                if GetWindowRect(self.hwnd, &mut rc) != 0 {
                    self.normal_window_rect = Some(rc);
                }
                let x = self.normal_window_rect.map(|r| r.right - 392).unwrap_or(100).max(20);
                let y = self.normal_window_rect.map(|r| r.bottom - 148).unwrap_or(100).max(20);
                SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, 386, 132, SWP_SHOWWINDOW);
            } else {
                let rc = self.normal_window_rect.unwrap_or(RECT::new(100, 100, 1320, 880));
                SetWindowPos(
                    self.hwnd,
                    HWND_NOTOPMOST,
                    rc.left,
                    rc.top,
                    rc.width().max(860),
                    rc.height().max(580),
                    SWP_SHOWWINDOW,
                );
            }
        }
        self.sync_child_controls();
        self.invalidate();
    }

    fn content_right(&self, w: i32) -> i32 {
        let drawer_w = if self.right_drawer != RightDrawer::None && w >= 920 {
            360
        } else {
            0
        };
        (w - drawer_w).max(SIDEBAR_W + 300)
    }

    fn sync_child_controls(&self) {
        let (w, h) = self.client_size();
        let logged_in = self.account.is_some();
        let modal_input_open = matches!(
            self.modal,
            ActiveModal::CreatePlaylist | ActiveModal::RenamePlaylist { .. }
        );
        let focus = unsafe { GetFocus() };

        unsafe {
            // Login token edit (aligned inside right column of the 2026 split welcome card)
            if !logged_in {
                let cw = 760.min(w - 40).max(460);
                let ch = 420.min(h - 40).max(340);
                let cx = (w - cw) / 2;
                let cy = (h - ch) / 2;
                let (rx0, rw) = if cw >= 640 {
                    let split = cx + 332;
                    (split + 28, cx + cw - split - 56)
                } else {
                    (cx + 28, cw - 56)
                };
                let paste_w = 88;
                MoveWindow(
                    self.edit_token,
                    rx0 + 12,
                    cy + 209,
                    (rw - paste_w - 28).max(120),
                    24,
                    1,
                );
                ShowWindow(self.edit_token, SW_SHOW);
            } else {
                ShowWindow(self.edit_token, SW_HIDE);
            }

            // Search bar edit (visible on Search view when no modal/immersive)
            if logged_in
                && !self.mini_mode
                && !self.immersive_open
                && matches!(self.modal, ActiveModal::None)
                && self.active_view == ActiveView::Search
            {
                let x0 = SIDEBAR_W + 34;
                let x1 = self.content_right(w) - 34;
                let box_w = (x1 - x0).max(200);
                let has_txt = !get_edit_text(self.edit_search).is_empty();
                let show_ed = focus == self.edit_search || has_txt;
                MoveWindow(self.edit_search, x0 + 44, 34, box_w - 84, 24, 1);
                ShowWindow(self.edit_search, if show_ed { SW_SHOW } else { SW_HIDE });
            } else {
                ShowWindow(self.edit_search, SW_HIDE);
            }

            // Library filter edit (on Likes/Playlist/Chart detail header)
            if logged_in
                && !self.mini_mode
                && !self.immersive_open
                && matches!(self.modal, ActiveModal::None)
                && self.view_has_filter()
            {
                let x1 = self.content_right(w) - 28;
                let fw = 196;
                let fx = (x1 - fw).max(SIDEBAR_W + 300);
                let fy = 128;
                let show_ed = focus == self.edit_filter || !self.filter_text.is_empty();
                MoveWindow(self.edit_filter, fx + 28, fy + 6, fw - 52, 20, 1);
                ShowWindow(self.edit_filter, if show_ed { SW_SHOW } else { SW_HIDE });
            } else {
                ShowWindow(self.edit_filter, SW_HIDE);
            }

            // Modal text input (Create / Rename Playlist)
            if logged_in && !self.mini_mode && modal_input_open {
                let mw = 400;
                let mh = 188;
                let mx = (w - mw) / 2;
                let my = (h - mh) / 2;
                MoveWindow(self.edit_modal, mx + 30, my + 78, mw - 60, 24, 1);
                ShowWindow(self.edit_modal, SW_SHOW);
            } else {
                ShowWindow(self.edit_modal, SW_HIDE);
            }
        }
    }

    fn navigate_to(&mut self, view: ActiveView, push_history: bool) {
        if self.active_view != view {
            if push_history {
                self.nav_stack.push(self.active_view.clone());
                if self.nav_stack.len() > 24 {
                    self.nav_stack.remove(0);
                }
                self.nav_forward.clear();
            }
            self.active_view = view;
            self.scroll_y = 0;
            self.ctx_menu = None;
            self.wave_vol_open = false;
            self.error_msg = None;
            self.error_until = None;
            self.filter_text.clear();
            self.track_sort = TrackSort::Default;
            set_edit_text(self.edit_filter, "");
        }
        self.immersive_open = false;
        self.sync_child_controls();
        self.invalidate();
    }

    fn navigate_back(&mut self) {
        if let Some(prev) = self.nav_stack.pop() {
            self.nav_forward.push(self.active_view.clone());
            self.navigate_to(prev, false);
        }
    }

    fn navigate_forward(&mut self) {
        if let Some(next) = self.nav_forward.pop() {
            self.nav_stack.push(self.active_view.clone());
            self.navigate_to(next, false);
        }
    }

    // =========================================================================
    // API & Background Workers
    // =========================================================================

    fn start_auth(&mut self, raw: String) {
        let token = extract_token(&raw);
        if token.is_empty() {
            self.error_msg = Some("Вставь OAuth-токен или ссылку после входа".into());
            self.invalidate();
            return;
        }
        self.error_msg = None;
        self.status_msg = Some("Входим в Яндекс Музыку...".into());
        self.loading_view = true;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let res = YandexMusicClient::new(token)
                .and_then(|c| c.account_status().map(|acc| (acc, c)));
            let ev = match res {
                Ok((account, client)) => WorkerEvent::AuthOk { account, client },
                Err(e) => WorkerEvent::AuthErr(e),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
        self.invalidate();
    }

    fn fetch_initial_data(&mut self) {
        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        self.loading_view = true;

        // 1. Unified Home Feed (Personal playlists + Recent contexts + New Releases + Chart top 10)
        {
            let c = client.clone();
            let tx = self.tx.clone();
            let hwnd = self.hwnd as usize;
            thread::spawn(move || {
                if let Ok(feed) = c.home_feed() {
                    let _ = tx.send(WorkerEvent::HomeFeedLoaded(feed));
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
            });
        }
        // 2. Likes
        {
            let c = client.clone();
            let tx = self.tx.clone();
            let hwnd = self.hwnd as usize;
            let uid = acc.uid;
            thread::spawn(move || {
                if let Ok((tracks, ids)) = c.liked_tracks(uid, 300) {
                    let liked_ids = ids.into_iter().collect();
                    let _ = tx.send(WorkerEvent::LikesLoaded { tracks, liked_ids });
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
            });
        }
        // 3. Playlists
        {
            let c = client.clone();
            let tx = self.tx.clone();
            let hwnd = self.hwnd as usize;
            let uid = acc.uid;
            thread::spawn(move || {
                if let Ok(list) = c.user_playlists(uid) {
                    let _ = tx.send(WorkerEvent::PlaylistsLoaded(list));
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
            });
        }
        // 4. Liked albums & artists (for Collection hub)
        {
            let c = client.clone();
            let tx = self.tx.clone();
            let hwnd = self.hwnd as usize;
            let uid = acc.uid;
            thread::spawn(move || {
                if let Ok(albs) = c.liked_albums(uid) {
                    let _ = tx.send(WorkerEvent::LikedAlbumsLoaded(albs));
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
                if let Ok(arts) = c.liked_artists(uid) {
                    let _ = tx.send(WorkerEvent::LikedArtistsLoaded(arts));
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
            });
        }
        // 5. Sync Active Wave with Yandex Cloud (`GET /rotor/wave/last`) -> then open fresh session
        if let Some(c) = self.client.clone() {
            let tx = self.tx.clone();
            let hwnd = self.hwnd as usize;
            thread::spawn(move || {
                let model = c.wave_last().unwrap_or_default();
                let _ = tx.send(WorkerEvent::WaveLastSynced(model));
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            });
        } else {
            self.fetch_wave(false, false, None);
        }
    }

    fn record_recent_wave_track(&mut self, track: &Track) {
        if !self.wave_recent_ids.contains(&track.id) {
            if self.wave_recent_ids.len() >= 40 {
                self.wave_recent_ids.pop_front();
            }
            self.wave_recent_ids.push_back(track.id.clone());
        }
        let full = track.full_id();
        if !self.wave_recent_full_ids.contains(&full) {
            if self.wave_recent_full_ids.len() >= 40 {
                self.wave_recent_full_ids.pop_front();
            }
            self.wave_recent_full_ids.push_back(full);
        }
    }

    fn wave_recent_queue_ids(&self, exclude_track_id: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(25);
        for fid in &self.wave_recent_full_ids {
            if let Some(ex) = exclude_track_id {
                if fid == ex || fid.starts_with(&format!("{ex}:")) {
                    continue;
                }
            }
            if !out.contains(fid) {
                out.push(fid.clone());
            }
        }
        if let Some(ref cur) = self.current_track {
            let cf = cur.full_id();
            let skip = exclude_track_id.map(|ex| ex == cur.id).unwrap_or(false);
            if !skip && !cur.id.starts_with("sc:") && !cur.id.starts_with("yt:") && !out.contains(&cf) {
                out.push(cf);
            }
        }
        if out.len() > 25 {
            out.drain(0..out.len() - 25);
        }
        out
    }

    fn wave_is_customized(&self) -> bool {
        self.active_station != "user:onyourwave"
            || self.wave_reshuffle
            || self.wave_settings.is_custom()
    }

    fn send_wave_feedback_now(
        &mut self,
        kind: &str,
        track: &Track,
        total_played_secs: Option<f64>,
        track_length_secs: Option<f64>,
    ) {
        if !self.wave_is_active_context
            || track.id.starts_with("sc:")
            || track.id.starts_with("yt:")
        {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let batch_id = self
            .wave_track_batches
            .get(&track.id)
            .cloned()
            .or_else(|| self.wave_batch_id.clone());
        let fb = WaveSessionFeedback::track_event(
            kind,
            batch_id.clone(),
            track.full_id(),
            total_played_secs,
            track_length_secs,
        );
        self.wave_pending_feedbacks.push(fb.clone());
        if self.wave_pending_feedbacks.len() > 30 {
            let drop_n = self.wave_pending_feedbacks.len() - 30;
            self.wave_pending_feedbacks.drain(0..drop_n);
        }
        let sid = self.wave_session_id.clone();
        let st = self.active_station.clone();
        let kind_owned = kind.to_string();
        let full_id = track.full_id();
        thread::spawn(move || {
            if let Some(ref s) = sid {
                client.send_wave_session_feedback(s, &fb);
            } else {
                client.send_station_feedback(
                    &st,
                    batch_id.as_deref(),
                    &kind_owned,
                    Some(&full_id),
                    total_played_secs,
                );
            }
        });
    }

    fn fetch_wave(&mut self, append: bool, auto_play: bool, track_to_start_from: Option<String>) {
        let Some(client) = self.client.clone() else { return };
        if append && self.wave_loading_more {
            return;
        }
        if append {
            self.wave_loading_more = true;
        } else {
            self.wave_request_id = self.wave_request_id.wrapping_add(1);
            self.wave_loading_more = false;
            self.wave_terminated = false;
            self.wave_pending_feedbacks.clear();
            self.loading_view = true;
        }
        let req_id = self.wave_request_id;
        let station = self.active_station.clone();
        let seeds = self
            .wave_settings
            .build_seeds_with_reshuffle(&station, self.wave_reshuffle);
        let existing_sid = if append && !self.wave_terminated {
            self.wave_session_id.clone()
        } else {
            None
        };
        let queue_ids: Vec<String> = if append {
            let src = if self.wave_is_active_context && !self.queue.is_empty() {
                &self.queue
            } else {
                &self.wave_tracks
            };
            src.iter()
                .filter(|t| !t.id.starts_with("sc:") && !t.id.starts_with("yt:"))
                .map(|t| t.full_id())
                .collect()
        } else {
            self.wave_recent_queue_ids(track_to_start_from.as_deref())
        };
        let pending_fbs: Vec<WaveSessionFeedback> = if append {
            std::mem::take(&mut self.wave_pending_feedbacks)
        } else {
            Vec::new()
        };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = if append {
                if let Some(sid) = existing_sid {
                    match client.wave_session_next_tracks(&sid, &queue_ids, &pending_fbs) {
                        Ok(response) => WorkerEvent::WaveLoaded {
                            request_id: req_id,
                            station,
                            response,
                            append: true,
                            auto_play,
                        },
                        Err(_) => {
                            // Session expired/terminated on server -> transparently open fresh session!
                            match client.wave_session_new(&seeds, &queue_ids, None, true) {
                                Ok(response) => WorkerEvent::WaveLoaded {
                                    request_id: req_id,
                                    station,
                                    response,
                                    append: true,
                                    auto_play,
                                },
                                Err(e) => WorkerEvent::Error(format!("Моя волна: {e}")),
                            }
                        }
                    }
                } else {
                    match client.wave_session_new(&seeds, &queue_ids, None, true) {
                        Ok(response) => WorkerEvent::WaveLoaded {
                            request_id: req_id,
                            station,
                            response,
                            append: true,
                            auto_play,
                        },
                        Err(e) => WorkerEvent::Error(format!("Моя волна: {e}")),
                    }
                }
            } else {
                match client.wave_session_new(
                    &seeds,
                    &queue_ids,
                    track_to_start_from.as_deref(),
                    true,
                ) {
                    Ok(response) => WorkerEvent::WaveLoaded {
                        request_id: req_id,
                        station,
                        response,
                        append: false,
                        auto_play,
                    },
                    Err(e) => WorkerEvent::Error(format!("Моя волна: {e}")),
                }
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn pick_primary_artist_track_id(info: &ArtistBriefInfo) -> Option<String> {
        let lower = info.name.to_lowercase();
        info.popular_tracks
            .iter()
            .find(|tr| tr.artist_id.as_deref() == Some(info.id.as_str()))
            .or_else(|| {
                info.popular_tracks.iter().find(|tr| {
                    tr.artist_list.iter().any(|(aid, _)| aid == &info.id)
                        || tr.artists.to_lowercase().contains(&lower)
                })
            })
            .or_else(|| info.popular_tracks.first())
            .map(|tr| tr.id.clone())
    }

    fn start_artist_wave(&mut self, artist_id: String, name: String) {
        let clean_name = name
            .strip_prefix("Волна: ")
            .or_else(|| name.strip_prefix("В стиле: "))
            .unwrap_or(&name)
            .to_string();
        let station = format!("artist:{artist_id}");
        self.active_wheel_key = Some(station.clone());
        self.active_station = station.clone();
        self.active_station_name = format!("В стиле: {clean_name}");
        self.wave_display_title = format!("В стиле: {clean_name}");
        self.wave_reshuffle = false;
        self.wave_settings = WaveSettings::default();
        self.show_toast(format!("Запускаем волну «В стиле: {clean_name}»..."));
        self.navigate_to(ActiveView::Home, true);

        if let Some(info) = self.artist_briefs.get(&artist_id).cloned() {
            let top_tid = Self::pick_primary_artist_track_id(&info);
            self.fetch_wave(false, true, top_tid);
            return;
        }

        let Some(client) = self.client.clone() else { return };
        self.wave_request_id = self.wave_request_id.wrapping_add(1);
        self.wave_loading_more = false;
        self.wave_terminated = false;
        self.wave_pending_feedbacks.clear();
        self.loading_view = true;
        let req_id = self.wave_request_id;
        let recent_q = self.wave_recent_queue_ids(None);
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let top_tid = match client.artist_brief(&artist_id) {
                Ok(info) => {
                    let tid = Self::pick_primary_artist_track_id(&info);
                    let _ = tx.send(WorkerEvent::ArtistBriefLoaded {
                        info,
                        auto_play: false,
                    });
                    tid
                }
                Err(_) => None,
            };
            let mut q = recent_q;
            if let Some(ref tid) = top_tid {
                q.retain(|fid| fid != tid && !fid.starts_with(&format!("{tid}:")));
            }
            let seeds = vec![station.clone()];
            let ev = match client.wave_session_new(&seeds, &q, top_tid.as_deref(), true) {
                Ok(response) => WorkerEvent::WaveLoaded {
                    request_id: req_id,
                    station,
                    response,
                    append: false,
                    auto_play: true,
                },
                Err(e) => WorkerEvent::Error(format!("Волна по артисту: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn fetch_stations(&mut self) {
        if !self.stations.is_empty() || self.stations_loading {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.stations_loading = true;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.stations_list() {
                Ok(list) => WorkerEvent::StationsLoaded(list),
                Err(e) => WorkerEvent::Error(format!("Потоки: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn start_custom_station_wave(&mut self, station_id: String, name: String) {
        if let Some(artist_id) = station_id.strip_prefix("artist:") {
            self.start_artist_wave(artist_id.to_string(), name);
            return;
        }
        self.active_wheel_key = Some(station_id.clone());
        self.active_station = station_id;
        self.active_station_name = name.clone();
        self.wave_display_title = name.clone();
        self.wave_reshuffle = false;
        self.show_toast(format!("Запускаем поток «{name}»..."));
        self.navigate_to(ActiveView::Home, true);
        self.fetch_wave(false, true, None);
    }

    fn open_similar_tracks(&mut self, track: Track) {
        let tid = track.id.clone();
        let title = format!("Похожие на «{}»", track.title);
        self.navigate_to(
            ActiveView::SimilarTracks {
                track_id: tid.clone(),
                title,
            },
            true,
        );
        if self.similar_tracks_map.contains_key(&tid) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.loading_view = true;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.similar_tracks(&tid) {
                Ok(tracks) => WorkerEvent::SimilarTracksLoaded { track_id: tid, tracks },
                Err(e) => WorkerEvent::Error(format!("Похожие треки: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn download_single_track(&mut self, track: Track) {
        if self.downloaded_ids.contains(&track.id) {
            // Remove from offline cache
            if let Some(p) = AppConfig::find_downloaded_track(&track.id) {
                let _ = std::fs::remove_file(p);
            }
            self.downloaded_ids.remove(&track.id);
            self.config.downloaded_meta.retain(|t| t.id != track.id);
            let _ = self.config.save();
            self.show_toast(format!("Удалено из офлайн-кэша: {}", track.title));
            return;
        }
        if self.downloading_ids.contains(&track.id) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.downloading_ids.insert(track.id.clone());
        self.show_toast(format!("Скачиваем «{}»...", track.title));
        let prefer_flac = self.config.prefer_flac;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let dir = AppConfig::downloads_dir();
            let ev = match client.download_track_to_file(&track.id, prefer_flac, &dir) {
                Ok((_path, badge)) => WorkerEvent::TrackDownloaded { track, badge },
                Err(msg) => WorkerEvent::TrackDownloadFailed {
                    track_id: track.id,
                    msg,
                },
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn download_tracks_batch(&mut self, tracks: Vec<Track>) {
        let pending: Vec<Track> = tracks
            .into_iter()
            .filter(|t| !self.downloaded_ids.contains(&t.id) && !self.downloading_ids.contains(&t.id))
            .take(25)
            .collect();
        if pending.is_empty() {
            self.show_toast("Все треки этого списка уже скачаны офлайн".into());
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let count = pending.len();
        for t in &pending {
            self.downloading_ids.insert(t.id.clone());
        }
        self.show_toast(format!("Скачиваем {count} треков в офлайн-кэш..."));
        let prefer_flac = self.config.prefer_flac;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let dir = AppConfig::downloads_dir();
            let mut ok_n = 0usize;
            for tr in pending {
                match client.download_track_to_file(&tr.id, prefer_flac, &dir) {
                    Ok((_, badge)) => {
                        ok_n += 1;
                        let _ = tx.send(WorkerEvent::TrackDownloaded { track: tr, badge });
                    }
                    Err(msg) => {
                        let _ = tx.send(WorkerEvent::TrackDownloadFailed {
                            track_id: tr.id,
                            msg,
                        });
                    }
                }
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            }
            let _ = tx.send(WorkerEvent::Toast(format!("Офлайн-скачивание завершено ({ok_n}/{count})")));
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn apply_wave_settings_and_reload(&mut self) {
        let Some(client) = self.client.clone() else { return };
        self.wave_settings = self.wave_draft.clone();
        self.wave_reshuffle = false;
        self.wave_request_id = self.wave_request_id.wrapping_add(1);
        self.wave_loading_more = false;
        self.wave_terminated = false;
        self.wave_pending_feedbacks.clear();
        self.loading_view = true;
        self.status_msg = Some("Перенастраиваем Мою волну...".into());
        let req_id = self.wave_request_id;
        let st = self.active_station.clone();
        let settings = self.wave_settings.clone();
        let seeds = settings.build_seeds(&st);
        let recent_q = self.wave_recent_queue_ids(None);
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            if st == "user:onyourwave" {
                let _ = client.apply_wave_settings(&settings);
            }
            let ev = match client.wave_session_new(&seeds, &recent_q, None, true) {
                Ok(response) => WorkerEvent::WaveLoaded {
                    request_id: req_id,
                    station: st,
                    response,
                    append: false,
                    auto_play: true,
                },
                Err(e) => WorkerEvent::Error(format!("Моя волна: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
        self.invalidate();
    }

    fn shake_wave(&mut self) {
        if let Some(cur) = self.current_track.clone() {
            let played_secs = self.audio.snapshot().position_ms as f64 / 1000.0;
            self.record_recent_wave_track(&cur);
            self.send_wave_feedback_now("skip", &cur, Some(played_secs), None);
        }
        self.wave_reshuffle = true;
        self.show_toast("Встряхиваем Мою волну (diversity:reshuffle)...".into());
        self.fetch_wave(false, true, None);
    }

    fn reset_to_my_wave(&mut self) {
        if let Some(cur) = self.current_track.clone() {
            self.record_recent_wave_track(&cur);
        }
        self.active_wheel_key = Some("user:onyourwave".into());
        self.active_station = "user:onyourwave".into();
        self.active_station_name = "Моя волна".into();
        self.wave_display_title = "Моя волна".into();
        self.wave_reshuffle = false;
        self.wave_settings = WaveSettings::default();
        self.show_toast("Возвращаем Мою волну...".into());

        let Some(client) = self.client.clone() else { return };
        self.wave_request_id = self.wave_request_id.wrapping_add(1);
        self.wave_loading_more = false;
        self.wave_terminated = false;
        self.wave_pending_feedbacks.clear();
        self.loading_view = true;
        let req_id = self.wave_request_id;
        let recent_q = self.wave_recent_queue_ids(None);
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let _ = client.wave_last_reset();
            let seeds = vec!["user:onyourwave".to_string()];
            let ev = match client.wave_session_new(&seeds, &recent_q, None, true) {
                Ok(response) => WorkerEvent::WaveLoaded {
                    request_id: req_id,
                    station: "user:onyourwave".to_string(),
                    response,
                    append: false,
                    auto_play: true,
                },
                Err(e) => WorkerEvent::Error(format!("Моя волна: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn fetch_playlist_tracks(&mut self, uid: u64, kind: u64, force: bool, auto_play: bool) {
        if !force && !auto_play && self.playlist_tracks.contains_key(&(uid, kind)) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.loading_view = !auto_play;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.playlist_tracks(uid, kind) {
                Ok((tracks, _rev, cover_uri)) => WorkerEvent::PlaylistTracksLoaded {
                    uid,
                    kind,
                    tracks,
                    cover_uri,
                    auto_play,
                },
                Err(e) => WorkerEvent::Error(format!("Плейлист: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn fetch_chart(&mut self) {
        if !self.chart_entries.is_empty() {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.loading_view = true;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.chart_entries() {
                Ok(entries) => WorkerEvent::ChartLoaded(entries),
                Err(e) => WorkerEvent::Error(format!("Чарт: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn fetch_artist_brief(&mut self, id: String, auto_play: bool) {
        if !auto_play && self.artist_briefs.contains_key(&id) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.loading_view = !auto_play;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.artist_brief(&id) {
                Ok(info) => WorkerEvent::ArtistBriefLoaded { info, auto_play },
                Err(e) => WorkerEvent::Error(format!("Исполнитель: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn fetch_album_detail(&mut self, id: String, auto_play: bool) {
        if !auto_play && self.album_details.contains_key(&id) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.loading_view = !auto_play;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.album_detail(&id) {
                Ok(detail) => WorkerEvent::AlbumDetailLoaded { detail, auto_play },
                Err(e) => WorkerEvent::Error(format!("Альбом: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn start_track_radio(&mut self, track: Track) {
        if track.id.starts_with("sc:") || track.id.starts_with("yt:") {
            self.show_toast("Волна по треку доступна только для треков Яндекс Музыки".into());
            return;
        }
        let station = format!("track:{}", track.id);
        self.active_wheel_key = Some(station.clone());
        self.active_station = station;
        self.active_station_name = track.title.clone();
        self.wave_display_title = format!("По треку: {}", track.title);
        self.wave_reshuffle = false;
        self.wave_settings = WaveSettings::default();
        self.show_toast(format!("Запускаем волну по треку «{}»...", track.title));
        self.navigate_to(ActiveView::Home, true);
        self.fetch_wave(false, true, Some(track.id));
    }

    fn run_search_query(&mut self, query: String) {
        let q = query.trim().to_string();
        if q.is_empty() {
            return;
        }
        set_edit_text(self.edit_search, &q);
        self.search_query_submitted = q.clone();
        self.search_suggestions.clear();
        self.scroll_y = 0;

        // Direct URL paste: Yandex Music, SoundCloud (track / playlist / artist / likes / on.soundcloud),
        // and YouTube / YouTube Music (video / shorts / playlist / @channel / artist)!
        let ql = q.to_lowercase();
        if ql.starts_with("http://") || ql.starts_with("https://") {
            if let Some(ym_target) = parse_yandex_url(&q) {
                match ym_target {
                    YandexUrlTarget::Album(aid) => {
                        self.execute_action(Action::OpenAlbum(aid, "Альбом".into()));
                        return;
                    }
                    YandexUrlTarget::Artist(aid) => {
                        self.execute_action(Action::OpenArtist(aid, "Исполнитель".into()));
                        return;
                    }
                    YandexUrlTarget::Track(tid) => {
                        if let Some(client) = self.client.clone() {
                            self.show_toast("Загружаем трек Яндекс Музыки...".into());
                            let tx = self.tx.clone();
                            let hwnd = self.hwnd as usize;
                            thread::spawn(move || {
                                let ev = match client.track_by_id(&tid) {
                                    Ok(tr) => WorkerEvent::YandexUrlTrackLoaded(tr),
                                    Err(e) => WorkerEvent::Error(e),
                                };
                                let _ = tx.send(ev);
                                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            });
                            self.invalidate();
                            return;
                        }
                    }
                    YandexUrlTarget::Playlist { owner, kind } => {
                        if let Ok(uid) = owner.parse::<u64>() {
                            self.execute_action(Action::OpenPlaylist(uid, kind, "Плейлист".into()));
                            return;
                        }
                        if let Some(client) = self.client.clone() {
                            self.show_toast("Загружаем плейлист Яндекс Музыки...".into());
                            let tx = self.tx.clone();
                            let hwnd = self.hwnd as usize;
                            thread::spawn(move || {
                                let ev = match client.playlist_tracks_by_owner(&owner, kind) {
                                    Ok((uid, title, tracks, cover_uri)) => {
                                        WorkerEvent::YandexUrlPlaylistLoaded {
                                            uid,
                                            kind,
                                            title,
                                            tracks,
                                            cover_uri,
                                        }
                                    }
                                    Err(e) => WorkerEvent::Error(e),
                                };
                                let _ = tx.send(ev);
                                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            });
                            self.invalidate();
                            return;
                        }
                    }
                }
            }

            let is_sc = ql.contains("soundcloud.com/") || ql.contains("on.soundcloud.com/");
            let is_yt = ql.contains("youtube.com/") || ql.contains("youtu.be/");
            if is_sc || is_yt {
                self.show_toast(if is_sc {
                    "Распознаём ссылку SoundCloud...".into()
                } else {
                    "Распознаём ссылку YouTube...".into()
                });
                let tx = self.tx.clone();
                let hwnd = self.hwnd as usize;
                let url_s = q.clone();
                thread::spawn(move || {
                    let res = if is_sc {
                        sc_resolve_url(&url_s)
                    } else {
                        yt_resolve_url(&url_s)
                    };
                    let ev = match res {
                        Ok(out) => WorkerEvent::ExternalUrlResolved(out),
                        Err(e) => WorkerEvent::Error(e),
                    };
                    let _ = tx.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                });
                self.invalidate();
                return;
            }
        }

        self.config.push_search(&q);
        let _ = self.config.save();

        let src = self.search_source;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;

        if src == 0 || src == 3 {
            if let Some(client) = self.client.clone() {
                self.loading_view = true;
                let tx_ym = tx.clone();
                let q_ym = q.clone();
                thread::spawn(move || {
                    let ev = match client.search_all(&q_ym) {
                        Ok(res) => WorkerEvent::SearchLoaded(res),
                        Err(e) => WorkerEvent::Error(format!("Поиск: {e}")),
                    };
                    let _ = tx_ym.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                });
            }
        } else {
            self.search_res = SearchAllResult::default();
        }

        if src == 1 || src == 2 || src == 3 {
            self.ext_search_loading = true;
            self.ext_sc_tracks.clear();
            self.ext_sc_playlists.clear();
            self.ext_yt_tracks.clear();
            let q_ext = q.clone();
            thread::spawn(move || {
                let mut sc_tracks = Vec::new();
                let mut sc_playlists = Vec::new();
                let mut yt_tracks = Vec::new();
                if src == 1 || src == 3 {
                    if let Ok((t, p)) = sc_search(&q_ext) {
                        sc_tracks = t;
                        sc_playlists = p;
                    }
                }
                if src == 2 || src == 3 {
                    if let Ok(t) = yt_search(&q_ext) {
                        yt_tracks = t;
                    }
                }
                let _ = tx.send(WorkerEvent::ExternalSearchLoaded {
                    query: q_ext,
                    sc_tracks,
                    sc_playlists,
                    yt_tracks,
                });
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            });
        } else {
            self.ext_search_loading = false;
            self.ext_sc_tracks.clear();
            self.ext_sc_playlists.clear();
            self.ext_yt_tracks.clear();
        }
        self.invalidate();
    }

    fn request_search_suggest(&mut self, q: String) {
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            if let Ok(suggestions) = client.search_suggest(&q) {
                let _ = tx.send(WorkerEvent::SearchSuggestLoaded {
                    query: q,
                    suggestions,
                });
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            }
        });
    }

    fn ensure_img_worker(&mut self) {
        if self.img_job_tx.is_some() {
            return;
        }
        let (jtx, jrx) = mpsc::channel::<(YandexMusicClient, ImgKey)>();
        let ev_tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            while let Ok((client, key)) = jrx.recv() {
                let bytes = match AppConfig::read_cached_cover(&key.url) {
                    Some(cached) => Ok(cached),
                    None => client.download_cover(&key.url).map(|b| {
                        AppConfig::write_cached_cover(&key.url, &b);
                        b
                    }),
                };
                if let Ok(bytes) = bytes {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let radius = if key.circle {
                            key.size as f32 * 0.5
                        } else if key.size >= 100 {
                            12.0
                        } else if key.size >= 36 {
                            7.0
                        } else {
                            5.0
                        };
                        let (bgra, accent) = rgba_to_rounded_bgra(&img, key.size, key.size, radius);
                        drop(img);
                        drop(bytes);
                        let _ = ev_tx.send(WorkerEvent::ImgLoaded { key, bgra, accent });
                        unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                    }
                }
            }
        });
        self.img_job_tx = Some(jtx);
    }

    fn request_img(&mut self, url: String, size: i32, circle: bool) {
        let key = ImgKey { url, size, circle };
        if self.img_cache.contains_key(&key) || self.img_inflight.contains(&key) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        self.ensure_img_worker();
        self.img_inflight.insert(key.clone());
        if let Some(ref jtx) = self.img_job_tx {
            let _ = jtx.send((client, key));
        }
    }

    fn add_track_to_playlist(&mut self, uid: u64, kind: u64, pl_title: String, track: Track) {
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        let tid = track.id.clone();
        let aid = track.album_id.clone();
        let tr_title = track.title.clone();
        if let Some(list) = self.playlist_tracks.get_mut(&(uid, kind)) {
            list.insert(0, track);
        }
        if let Some(p) = self.playlists.iter_mut().find(|p| p.uid == uid && p.kind == kind) {
            p.track_count += 1;
        }
        thread::spawn(move || {
            let ev = match client.add_track_to_playlist(uid, kind, &tid, aid.as_deref()) {
                Ok(_) => WorkerEvent::Toast(format!("«{tr_title}» → «{pl_title}»")),
                Err(e) => WorkerEvent::Error(format!("Плейлист: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
        self.invalidate();
    }

    fn remove_track_from_playlist(&mut self, uid: u64, kind: u64, index: usize) {
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        if let Some(list) = self.playlist_tracks.get_mut(&(uid, kind)) {
            if index < list.len() {
                list.remove(index);
            }
        }
        if let Some(p) = self.playlists.iter_mut().find(|p| p.uid == uid && p.kind == kind) {
            p.track_count = p.track_count.saturating_sub(1);
        }
        thread::spawn(move || {
            let ev = match client.remove_track_from_playlist(uid, kind, index) {
                Ok(_) => WorkerEvent::Toast("Трек удалён из плейлиста".into()),
                Err(e) => WorkerEvent::Error(format!("Удаление: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
        self.invalidate();
    }

    fn submit_create_playlist(&mut self, title: String) {
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.create_playlist(acc.uid, &title) {
                Ok(pl) => WorkerEvent::PlaylistCreated(pl),
                Err(e) => WorkerEvent::Error(format!("Создать плейлист: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn submit_rename_playlist(&mut self, uid: u64, kind: u64, new_title: String) {
        let new_title = new_title.trim().to_string();
        if new_title.is_empty() {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.rename_playlist(uid, kind, &new_title) {
                Ok(()) => WorkerEvent::PlaylistRenamed {
                    uid,
                    kind,
                    title: new_title,
                },
                Err(e) => WorkerEvent::Error(format!("Переименование: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn submit_delete_playlist(&mut self, uid: u64, kind: u64) {
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let ev = match client.delete_playlist(uid, kind) {
                Ok(()) => WorkerEvent::PlaylistDeleted { uid, kind },
                Err(e) => WorkerEvent::Error(format!("Удаление плейлиста: {e}")),
            };
            let _ = tx.send(ev);
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn toggle_like(&mut self, track: Track) {
        let was_liked = self.liked_ids.contains(&track.id);
        let new_like = !was_liked;
        let tid = track.id.clone();

        // External SoundCloud / YouTube tracks cannot be liked via Yandex API -> persist in local "Избранное (SC / YT)" playlist!
        if tid.starts_with("sc:") || tid.starts_with("yt:") {
            let fav_id = "ext_likes".to_string();
            if new_like {
                self.liked_ids.insert(tid.clone());
                if let Some(pl) = self.config.custom_playlists.iter_mut().find(|p| p.id == fav_id) {
                    if !pl.tracks.iter().any(|t| t.id == tid) {
                        pl.tracks.insert(0, SavedTrack::from(&track));
                    }
                } else {
                    self.config.custom_playlists.insert(
                        0,
                        LocalPlaylist {
                            id: fav_id,
                            title: "Избранное (SC / YT)".into(),
                            source: "IMPORT".into(),
                            tracks: vec![SavedTrack::from(&track)],
                        },
                    );
                }
                let _ = self.config.save();
                self.show_toast("Сохранено в «Избранное (SC / YT)» в Коллекции".into());
            } else {
                self.liked_ids.remove(&tid);
                if let Some(pl) = self.config.custom_playlists.iter_mut().find(|p| p.id == fav_id) {
                    pl.tracks.retain(|t| t.id != tid);
                }
                let _ = self.config.save();
                self.show_toast("Убрано из «Избранное (SC / YT)»".into());
            }
            self.invalidate();
            return;
        }

        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        let full_id = track.full_id();

        if new_like {
            self.liked_ids.insert(tid.clone());
            if !self.liked_tracks.iter().any(|t| t.id == tid) {
                self.liked_tracks.insert(0, track.clone());
            }
            self.show_toast("Добавлено в «Мне нравится»".into());
        } else {
            self.liked_ids.remove(&tid);
            self.liked_tracks.retain(|t| t.id != tid);
            self.show_toast("Убрано из «Мне нравится»".into());
        }

        if self.wave_is_active_context {
            let fb_kind = if new_like { "like" } else { "unlike" };
            self.send_wave_feedback_now(fb_kind, &track, None, None);
        }

        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let res = client.set_like(acc.uid, &full_id, new_like);
            if let Err(e) = res {
                let _ = tx.send(WorkerEvent::LikeReverted {
                    track_id: tid,
                    liked: was_liked,
                });
                let _ = tx.send(WorkerEvent::Error(format!("Лайк: {e}")));
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            }
        });
        self.invalidate();
    }

    fn toggle_like_album(&mut self, album_id: String) {
        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        let new_like = !self.liked_album_ids.contains(&album_id);
        if new_like {
            self.liked_album_ids.insert(album_id.clone());
            if let Some(det) = self.album_details.get(&album_id) {
                if !self.liked_albums.iter().any(|a| a.id == album_id) {
                    self.liked_albums.insert(
                        0,
                        AlbumSummary {
                            id: det.id.clone(),
                            title: det.title.clone(),
                            artist: det.artist.clone(),
                            year: det.year,
                            cover_uri: det.cover_uri.clone(),
                            track_count: Some(det.tracks.len()),
                        },
                    );
                }
            }
            self.show_toast("Альбом добавлен в коллекцию".into());
        } else {
            self.liked_album_ids.remove(&album_id);
            self.liked_albums.retain(|a| a.id != album_id);
            self.show_toast("Альбом убран из коллекции".into());
        }
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            if let Err(e) = client.set_album_like(acc.uid, &album_id, new_like) {
                let _ = tx.send(WorkerEvent::Error(format!("Альбом: {e}")));
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            }
        });
    }

    fn toggle_like_artist(&mut self, artist_id: String) {
        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        let new_like = !self.liked_artist_ids.contains(&artist_id);
        if new_like {
            self.liked_artist_ids.insert(artist_id.clone());
            if let Some(info) = self.artist_briefs.get(&artist_id) {
                if !self.liked_artists.iter().any(|a| a.id == artist_id) {
                    self.liked_artists.insert(
                        0,
                        ArtistSummary {
                            id: info.id.clone(),
                            name: info.name.clone(),
                            cover_uri: info.cover_uri.clone(),
                            likes_count: info.likes_count,
                        },
                    );
                }
            }
            self.show_toast("Исполнитель добавлен в коллекцию".into());
        } else {
            self.liked_artist_ids.remove(&artist_id);
            self.liked_artists.retain(|a| a.id != artist_id);
            self.show_toast("Исполнитель убран из коллекции".into());
        }
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            if let Err(e) = client.set_artist_like(acc.uid, &artist_id, new_like) {
                let _ = tx.send(WorkerEvent::Error(format!("Исполнитель: {e}")));
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            }
        });
    }

    fn dislike_track(&mut self, track: Track) {
        let Some(client) = self.client.clone() else { return };
        let Some(acc) = self.account.clone() else { return };
        let tid = track.id.clone();
        let full_id = track.full_id();
        let is_cur = self.current_track.as_ref().map(|t| t.id == tid).unwrap_or(false);
        let played_secs = if is_cur {
            Some(self.audio.snapshot().position_ms as f64 / 1000.0)
        } else {
            None
        };
        if self.wave_is_active_context {
            self.record_recent_wave_track(&track);
            self.send_wave_feedback_now("dislike", &track, played_secs, None);
        }
        self.wave_tracks.retain(|t| t.id != tid);
        self.liked_ids.remove(&tid);
        self.liked_tracks.retain(|t| t.id != tid);
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let _ = client.dislike_track(acc.uid, &full_id);
            let _ = tx.send(WorkerEvent::Toast("Трек скрыт из рекомендаций".into()));
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
        if is_cur {
            self.play_next(false);
        } else {
            self.invalidate();
        }
    }

    // =========================================================================
    // Playback
    // =========================================================================

    fn filtered_view_tracks(&self) -> Vec<Track> {
        let raw: Vec<Track> = match &self.active_view {
            ActiveView::Home | ActiveView::Trends => self.wave_tracks.clone(),
            ActiveView::Stations => Vec::new(),
            ActiveView::Collection => match self.collection_tab {
                CollectionTab::History => self
                    .config
                    .history
                    .iter()
                    .cloned()
                    .map(Track::from)
                    .collect(),
                CollectionTab::Downloaded => self
                    .config
                    .downloaded_meta
                    .iter()
                    .filter(|t| self.downloaded_ids.contains(&t.id))
                    .cloned()
                    .map(Track::from)
                    .collect(),
                _ => Vec::new(),
            },
            ActiveView::Likes => self.liked_tracks.clone(),
            ActiveView::Search => self.search_res.tracks.clone(),
            ActiveView::Chart => self.chart_entries.iter().map(|e| e.track.clone()).collect(),
            ActiveView::Playlist { uid, kind, .. } => self
                .playlist_tracks
                .get(&(*uid, *kind))
                .cloned()
                .unwrap_or_default(),
            ActiveView::LocalPlaylist { id } => self
                .config
                .custom_playlists
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.tracks.iter().cloned().map(Track::from).collect())
                .unwrap_or_default(),
            ActiveView::ExternalProfile => self
                .ext_profile
                .as_ref()
                .map(|p| p.4.clone())
                .unwrap_or_default(),
            ActiveView::Stats => Vec::new(),
            ActiveView::Artist { id, .. } => self
                .artist_briefs
                .get(id)
                .map(|b| b.popular_tracks.clone())
                .unwrap_or_default(),
            ActiveView::Album { id, .. } => self
                .album_details
                .get(id)
                .map(|d| d.tracks.clone())
                .unwrap_or_default(),
            ActiveView::SimilarTracks { track_id, .. } => self
                .similar_tracks_map
                .get(track_id)
                .cloned()
                .unwrap_or_default(),
        };
        let q = self.filter_text.trim().to_lowercase();
        let mut list: Vec<Track> = if q.is_empty() || !self.view_has_filter() {
            raw
        } else {
            raw.into_iter()
                .filter(|t| {
                    t.title.to_lowercase().contains(&q)
                        || t.artists.to_lowercase().contains(&q)
                        || t.album_title.to_lowercase().contains(&q)
                })
                .collect()
        };
        if self.view_has_filter() {
            match self.track_sort {
                TrackSort::Default => {}
                TrackSort::Title => list.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
                TrackSort::Artist => list.sort_by(|a, b| a.artists.to_lowercase().cmp(&b.artists.to_lowercase())),
                TrackSort::Duration => list.sort_by_key(|t| t.duration_ms),
            }
        }
        list
    }

    fn play_from_current_view(&mut self, index: usize) {
        let tracks = self.filtered_view_tracks();
        if tracks.is_empty() || index >= tracks.len() {
            return;
        }
        self.wave_is_active_context = matches!(self.active_view, ActiveView::Home);
        self.queue = tracks;
        self.queue_index = index;
        self.start_current_queue_track();
    }

    fn play_direct(&mut self, queue: Vec<Track>, index: usize) {
        if queue.is_empty() || index >= queue.len() {
            return;
        }
        self.wave_is_active_context = false;
        self.queue = queue;
        self.queue_index = index;
        self.start_current_queue_track();
    }

    fn play_wave_tracks(&mut self, queue: Vec<Track>, index: usize) {
        if queue.is_empty() || index >= queue.len() {
            return;
        }
        self.wave_is_active_context = true;
        self.queue = queue;
        self.queue_index = index;
        self.start_current_queue_track();
    }

    fn set_player_cover(&mut self, bmp: HBITMAP, w: i32, h: i32, accent: (u8, u8, u8)) {
        if !self.player_cover_bmp.is_null() {
            unsafe { DeleteObject(self.player_cover_bmp) };
        }
        self.player_cover_bmp = bmp;
        self.player_cover_w = w;
        self.player_cover_h = h;
        self.current_accent = accent;
        self.ensure_aurora(self.aurora_w, self.aurora_h, accent, self.aurora_phase);
        self.ensure_wave_blob(accent, self.wave_blob_phase);
    }

    fn fetch_lyrics_for_current(&mut self) {
        let Some(ref tr) = self.current_track else { return };
        if self.lyrics_track_id.as_deref() == Some(tr.id.as_str()) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let tid = tr.id.clone();
        let artists = tr.artists.clone();
        let title = tr.title.clone();
        let dur_ms = tr.duration_ms;
        self.lyrics_track_id = Some(tid.clone());
        self.lyrics_lines.clear();
        self.lyrics_source = None;
        self.lyrics_scroll = 0;

        // Instant 0ms offline disk lyrics cache hit!
        if let Some(cached) = AppConfig::read_cached_lyrics(&tid) {
            self.lyrics_lines = cached.lines;
            self.lyrics_source = Some(cached.source);
            self.lyrics_status = None;
            return;
        }

        self.lyrics_status = Some("Ищем текст (Яндекс / LRCLIB / NetEase / Genius)...".into());
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let res = client.fetch_lyrics(&tid, &artists, &title, dur_ms);
            if let Ok(ref lr) = res {
                AppConfig::write_cached_lyrics(&tid, &lr.source, lr.is_synced, &lr.lines);
            }
            let _ = tx.send(WorkerEvent::LyricsLoaded { track_id: tid, res });
            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
        });
    }

    fn flush_active_play_stat(&mut self) {
        if let Some((tr, started)) = self.active_play_track.take() {
            let snap = self.audio.snapshot();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let pos_ms = if snap.position_ms > 0 && snap.position_ms <= tr.duration_ms.max(elapsed_ms) + 2000 {
                snap.position_ms
            } else {
                elapsed_ms
            };
            let listened = pos_ms.min(elapsed_ms.max(pos_ms));
            self.stats_store.record(&tr, listened);
        }
    }

    fn save_local_playlist(&mut self, title: String, source: String, tracks: Vec<Track>) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let id = format!("loc_{now}");
        let pl = LocalPlaylist {
            id: id.clone(),
            title,
            source,
            tracks: tracks.iter().map(SavedTrack::from).collect(),
        };
        self.config.custom_playlists.insert(0, pl);
        self.config.custom_playlists.truncate(40);
        let _ = self.config.save();
        id
    }

    fn start_current_queue_track(&mut self) {
        let Some(track) = self.queue.get(self.queue_index).cloned() else { return };
        let Some(client) = self.client.clone() else { return };

        self.flush_active_play_stat();
        self.active_play_track = Some((track.clone(), Instant::now()));

        self.play_request_id = self.play_request_id.wrapping_add(1);
        let req_id = self.play_request_id;
        self.current_track = Some(track.clone());
        self.crossfade_triggered_id = None;
        self.loading_stream = true;
        self.error_msg = None;
        self.status_msg = Some(format!("Загружаем: {} — {}", track.artists, track.title));
        self.toast_until = None;
        self.lyrics_track_id = None;
        self.lyrics_lines.clear();
        self.lyrics_status = None;
        self.lyrics_manual_until = None;

        // Save to listening history + session restore state
        self.config.push_history(&track);
        self.config.last_track = Some(SavedTrack::from(&track));
        self.config.last_position_ms = self.pending_resume_ms;
        self.config.last_queue = self.queue.iter().take(30).map(SavedTrack::from).collect();
        let _ = self.config.save();

        // Update window title & Windows 11 SMTC metadata + apply R128 track loudness normalization!
        let wtitle = to_wide(&format!("{} — {} · YM-RS", track.title, track.artists));
        unsafe { SetWindowTextW(self.hwnd, wtitle.as_ptr()) };
        let norm_gain = if self.config.normalize_loudness {
            track.r128_gain_linear()
        } else {
            1.0
        };
        self.audio.set_norm_gain(norm_gain);
        self.sync_smtc(true);

        if self.right_drawer == RightDrawer::Lyrics || self.immersive_open {
            self.fetch_lyrics_for_current();
        }

        let prefer_flac = self.config.prefer_flac;
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        let cover_url = track.cover_url("200x200");
        let cover_client = client.clone();

        if self.wave_is_active_context {
            self.record_recent_wave_track(&track);
            self.send_wave_feedback_now("trackStarted", &track, None, None);
            if self.queue_index + 2 >= self.queue.len() {
                self.fetch_wave(true, false, None);
            }
        }

        // Instant 0ms gapless handoff if we already preloaded this exact track!
        let mut used_preloaded = false;
        if let Some((pid, reader, badge)) = self.preloaded_stream.take() {
            if pid == track.id {
                used_preloaded = true;
                self.loading_stream = false;
                self.status_msg = None;
                self.current_badge = badge;
                let cf_ms = self.current_crossfade_ms();
                let seek_ms = std::mem::take(&mut self.pending_resume_ms);
                self.audio.play_stream(reader, track.duration_ms, cf_ms, seek_ms);
            }
        }
        self.preloading_track_id = None;

        let uncensored_mode = self.config.uncensored_mode;
        let auto_ext_fallback = self.config.auto_external_fallback;
        let track_clone = track.clone();

        if !used_preloaded {
            thread::spawn(move || {
                // External SoundCloud / YouTube track playback!
                if let Some(sc_id) = track_clone.id.strip_prefix("sc:") {
                    let ev = match sc_prepare_audio(sc_id) {
                        Ok(ExternalAudioStream::DirectUrl { url, badge }) => match HttpStreamReader::open(url) {
                            Ok(reader) => WorkerEvent::StreamReady {
                                request_id: req_id,
                                reader,
                                badge,
                                track: track_clone,
                            },
                            Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                        },
                        Ok(ExternalAudioStream::LocalFile { path, badge }) => WorkerEvent::LocalFileReady {
                            request_id: req_id,
                            path,
                            badge,
                            track: track_clone,
                        },
                        Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                    };
                    let _ = tx.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                    return;
                }
                if let Some(yt_id) = track_clone.id.strip_prefix("yt:") {
                    let ev = match yt_prepare_audio(yt_id) {
                        Ok(ExternalAudioStream::DirectUrl { url, badge }) => match HttpStreamReader::open(url) {
                            Ok(reader) => WorkerEvent::StreamReady {
                                request_id: req_id,
                                reader,
                                badge,
                                track: track_clone,
                            },
                            Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                        },
                        Ok(ExternalAudioStream::LocalFile { path, badge }) => WorkerEvent::LocalFileReady {
                            request_id: req_id,
                            path,
                            badge,
                            track: track_clone,
                        },
                        Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                    };
                    let _ = tx.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                    return;
                }

                // 1. User-bound local uncensored override (always active when uncensored_mode is ON, or manually attached)
                if let Some(src) = AppConfig::lookup_uncensored_override(&track_clone.id) {
                    if src.starts_with("http://") || src.starts_with("https://") {
                        if let Ok(reader) = HttpStreamReader::open(src) {
                            let _ = tx.send(WorkerEvent::StreamReady {
                                request_id: req_id,
                                reader,
                                badge: "ORIG".into(),
                                track: track_clone,
                            });
                            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            return;
                        }
                    } else {
                        let p = std::path::PathBuf::from(&src);
                        if p.exists() {
                            let _ = tx.send(WorkerEvent::LocalFileReady {
                                request_id: req_id,
                                path: p,
                                badge: "ORIG".into(),
                                track: track_clone,
                            });
                            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            return;
                        }
                    }
                }

                // 2. Uncensored mode ON + explicit Yandex track -> automatically swap to uncensored original from SoundCloud / YouTube!
                if uncensored_mode && track_clone.explicit {
                    if let Ok((stream, badge)) = find_external_fallback_audio(
                        &track_clone.artists,
                        &track_clone.title,
                        track_clone.duration_ms,
                        true,
                    ) {
                        let ev = match stream {
                            ExternalAudioStream::DirectUrl { url, .. } => match HttpStreamReader::open(url) {
                                Ok(reader) => Some(WorkerEvent::StreamReady {
                                    request_id: req_id,
                                    reader,
                                    badge,
                                    track: track_clone.clone(),
                                }),
                                Err(_) => None,
                            },
                            ExternalAudioStream::LocalFile { path, .. } => Some(WorkerEvent::LocalFileReady {
                                request_id: req_id,
                                path,
                                badge,
                                track: track_clone.clone(),
                            }),
                        };
                        if let Some(ready_ev) = ev {
                            let _ = tx.send(ready_ev);
                            unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            return;
                        }
                    }
                }

                // 3. Instant 0ms offline cache playback if track was downloaded!
                if let Some(local_path) = AppConfig::find_downloaded_track(&track_clone.id) {
                    let badge = local_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| format!("OFFLINE {}", e.to_uppercase()))
                        .unwrap_or_else(|| "OFFLINE".into());
                    let _ = tx.send(WorkerEvent::LocalFileReady {
                        request_id: req_id,
                        path: local_path,
                        badge,
                        track: track_clone,
                    });
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                    return;
                }

                // 4. Native Yandex Music stream (with automatic SC/YT fallback if removed/unavailable in Yandex!)
                let ev = match client.resolve_stream_url(&track_clone.id, prefer_flac) {
                    Ok((url, badge)) => match HttpStreamReader::open(url) {
                        Ok(reader) => WorkerEvent::StreamReady {
                            request_id: req_id,
                            reader,
                            badge,
                            track: track_clone,
                        },
                        Err(e) => WorkerEvent::StreamErr {
                            request_id: req_id,
                            msg: e,
                        },
                    },
                    Err(ym_err) => {
                        if auto_ext_fallback || uncensored_mode {
                            match find_external_fallback_audio(
                                &track_clone.artists,
                                &track_clone.title,
                                track_clone.duration_ms,
                                false,
                            ) {
                                Ok((ExternalAudioStream::DirectUrl { url, .. }, badge)) => {
                                    match HttpStreamReader::open(url) {
                                        Ok(reader) => WorkerEvent::StreamReady {
                                            request_id: req_id,
                                            reader,
                                            badge,
                                            track: track_clone,
                                        },
                                        Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                                    }
                                }
                                Ok((ExternalAudioStream::LocalFile { path, .. }, badge)) => {
                                    WorkerEvent::LocalFileReady {
                                        request_id: req_id,
                                        path,
                                        badge,
                                        track: track_clone,
                                    }
                                }
                                Err(_) => WorkerEvent::StreamErr {
                                    request_id: req_id,
                                    msg: ym_err,
                                },
                            }
                        } else {
                            WorkerEvent::StreamErr {
                                request_id: req_id,
                                msg: ym_err,
                            }
                        }
                    }
                };
                let _ = tx.send(ev);
                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
            });
        }

        if let Some(url) = cover_url {
            let tx2 = self.tx.clone();
            thread::spawn(move || {
                let bytes = match AppConfig::read_cached_cover(&url) {
                    Some(c) => Ok(c),
                    None => cover_client.download_cover(&url).map(|b| {
                        AppConfig::write_cached_cover(&url, &b);
                        b
                    }),
                };
                if let Ok(bytes) = bytes {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let (bgra, accent) = rgba_to_rounded_bgra(&img, 160, 160, 14.0);
                        let _ = tx2.send(WorkerEvent::PlayerCoverLoaded {
                            request_id: req_id,
                            w: 160,
                            h: 160,
                            bgra,
                            accent,
                        });
                        unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                    }
                }
            });
        }
        self.invalidate();
    }

    fn current_crossfade_ms(&self) -> u64 {
        if self.config.crossfade_enabled {
            (self.config.crossfade_secs.clamp(1, 8) as u64) * 1000
        } else {
            0
        }
    }

    fn maybe_preload_next_track(&mut self) {
        if self.shuffle || self.repeat_mode == RepeatMode::One {
            return;
        }
        let next_idx = if self.queue_index + 1 < self.queue.len() {
            self.queue_index + 1
        } else if self.repeat_mode == RepeatMode::All && !self.queue.is_empty() {
            0
        } else {
            return;
        };
        let Some(next_tr) = self.queue.get(next_idx).cloned() else { return };
        if next_tr.id.starts_with("sc:") || next_tr.id.starts_with("yt:") {
            return;
        }
        if self.preloading_track_id.as_deref() == Some(next_tr.id.as_str())
            || self.preloaded_stream.as_ref().map(|p| p.0.as_str()) == Some(next_tr.id.as_str())
        {
            return;
        }
        // Offline / local overrides / uncensored SC swaps shouldn't preload Yandex censored stream
        if AppConfig::find_downloaded_track(&next_tr.id).is_some()
            || AppConfig::lookup_uncensored_override(&next_tr.id).is_some()
            || (self.config.uncensored_mode && next_tr.explicit)
        {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let prefer_flac = self.config.prefer_flac;
        let tid = next_tr.id.clone();
        self.preloading_track_id = Some(tid.clone());
        let tx = self.tx.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            if let Ok((url, badge)) = client.resolve_stream_url(&tid, prefer_flac) {
                if let Ok(reader) = HttpStreamReader::open(url) {
                    let _ = tx.send(WorkerEvent::PreloadedStreamReady {
                        track_id: tid,
                        reader,
                        badge,
                    });
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                }
            }
        });
    }

    fn sync_smtc(&mut self, force_meta: bool) {
        let Some(ref smtc) = self.smtc else { return };
        let snap = self.audio.snapshot();
        let cur_id = self.current_track.as_ref().map(|t| t.id.clone());
        if force_meta || cur_id != self.last_smtc_track_id {
            self.last_smtc_track_id = cur_id;
            if let Some(ref tr) = self.current_track {
                let cov = tr.cover_url("400x400");
                smtc.set_metadata(&tr.title, &tr.artists, &tr.album_title, cov.as_deref());
            }
        }
        if force_meta || snap.is_playing != self.last_smtc_playing || snap.is_paused != self.last_smtc_paused {
            self.last_smtc_playing = snap.is_playing;
            self.last_smtc_paused = snap.is_paused;
            smtc.set_status(snap.is_playing, snap.is_paused);
        }
    }

    fn sync_discord_presence(&mut self, force: bool) {
        if !self.config.discord_rpc {
            return;
        }
        let snap = self.audio.snapshot();
        let cur_id = self.current_track.as_ref().map(|t| t.id.clone());
        let state_changed = snap.is_playing != self.last_rpc_playing || cur_id != self.last_rpc_track_id;
        if !force && !state_changed && self.last_rpc_sync.elapsed() < Duration::from_secs(12) {
            return;
        }
        self.last_rpc_sync = Instant::now();
        self.last_rpc_playing = snap.is_playing;
        self.last_rpc_track_id = cur_id;

        let payload = self.current_track.as_ref().map(|tr| PresenceTrack {
            title: tr.title.clone(),
            artists: tr.artists.clone(),
            album: tr.album_title.clone(),
            cover_url: tr.cover_url("400x400"),
            position_ms: snap.position_ms,
            duration_ms: snap.duration_ms.max(tr.duration_ms),
            is_playing: snap.is_playing,
        });
        self.discord_rpc.update(payload);
    }

    fn play_next(&mut self, auto_finished: bool) {
        // Report real `trackFinished` / `skip` feedback with exact per-track `batchId` and `trackLengthSeconds`!
        if self.wave_is_active_context {
            if let Some(cur) = self.current_track.clone() {
                let snap = self.audio.snapshot();
                let played_secs = snap.position_ms as f64 / 1000.0;
                let track_len_secs = (snap.duration_ms.max(cur.duration_ms) as f64) / 1000.0;
                if auto_finished {
                    self.send_wave_feedback_now(
                        "trackFinished",
                        &cur,
                        Some(played_secs),
                        Some(track_len_secs),
                    );
                } else {
                    self.send_wave_feedback_now("skip", &cur, Some(played_secs), None);
                }
            }
        }
        if auto_finished && self.sleep_timer == SleepTimerMode::EndOfTrack {
            self.sleep_timer = SleepTimerMode::Off;
            self.audio.stop();
            self.show_toast("Таймер сна: воспроизведение остановлено".into());
            return;
        }
        if self.queue.is_empty() {
            return;
        }
        if auto_finished && self.repeat_mode == RepeatMode::One {
            self.start_current_queue_track();
            return;
        }
        if self.shuffle && self.queue.len() > 1 {
            let mut rng = rand::thread_rng();
            let mut next = rng.gen_range(0..self.queue.len());
            if next == self.queue_index {
                next = (next + 1) % self.queue.len();
            }
            self.queue_index = next;
        } else if self.queue_index + 1 < self.queue.len() {
            self.queue_index += 1;
        } else if self.repeat_mode == RepeatMode::All {
            self.queue_index = 0;
        } else if self.wave_is_active_context {
            // Reached end of current batch -> pull next adaptive batch immediately and auto-advance!
            self.fetch_wave(true, true, None);
            return;
        } else if self.active_view == ActiveView::Home {
            // Seamlessly continue into a live Wave after a single/album played from the Wave wheel
            if let Some(cur) = self.current_track.clone() {
                self.start_track_radio(cur);
            }
            return;
        } else {
            return;
        }
        self.start_current_queue_track();
    }

    fn play_prev(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let snap = self.audio.snapshot();
        if snap.position_ms > 3000 {
            self.audio.seek(Duration::from_millis(0));
            return;
        }
        if self.queue_index > 0 {
            self.queue_index -= 1;
        } else if self.repeat_mode == RepeatMode::All {
            self.queue_index = self.queue.len() - 1;
        }
        self.start_current_queue_track();
    }

    fn toggle_mute(&mut self) {
        if self.muted {
            self.muted = false;
            self.config.volume = self.pre_mute_volume.clamp(0.05, 1.0);
        } else {
            self.muted = true;
            if self.config.volume > 0.01 {
                self.pre_mute_volume = self.config.volume;
            }
            self.config.volume = 0.0;
        }
        self.audio.set_volume(self.config.volume);
        let _ = self.config.save();
        self.invalidate();
    }

    // =========================================================================
    // Event Drain & Timer
    // =========================================================================

    fn drain_events(&mut self) {
        let mut changed = false;
        while let Ok(ev) = self.rx.try_recv() {
            changed = true;
            match ev {
                WorkerEvent::AuthOk { account, client } => {
                    self.config.token = client.token().to_string();
                    let _ = self.config.save();
                    self.account = Some(account);
                    self.client = Some(client);
                    self.status_msg = None;
                    self.error_msg = None;
                    // Restore last session track & queue (paused, ready to resume from saved position!)
                    if self.current_track.is_none() {
                        if let Some(saved) = self.config.last_track.clone() {
                            let tr = Track::from(saved);
                            if !self.config.last_queue.is_empty() {
                                self.queue = self.config.last_queue.iter().cloned().map(Track::from).collect();
                                self.queue_index = self.queue.iter().position(|q| q.id == tr.id).unwrap_or(0);
                            } else {
                                self.queue = vec![tr.clone()];
                                self.queue_index = 0;
                            }
                            self.current_track = Some(tr.clone());
                            self.pending_resume_ms = self.config.last_position_ms;
                            if let Some(url) = tr.cover_url("200x200") {
                                if let Some(bytes) = AppConfig::read_cached_cover(&url) {
                                    if let Ok(img) = image::load_from_memory(&bytes) {
                                        let (bgra, accent) = rgba_to_rounded_bgra(&img, 160, 160, 14.0);
                                        let bmp = create_dib_from_bgra(160, 160, &bgra);
                                        self.set_player_cover(bmp, 160, 160, accent);
                                    }
                                }
                            }
                        }
                    }
                    self.sync_child_controls();
                    self.fetch_initial_data();
                }
                WorkerEvent::AuthErr(e) => {
                    self.loading_view = false;
                    self.status_msg = None;
                    self.error_msg = Some(format!("Ошибка входа: {e}"));
                }
                WorkerEvent::HomeFeedLoaded(feed) => {
                    self.home_feed = feed;
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::LikesLoaded { tracks, mut liked_ids } => {
                    if let Some(pl) = self.config.custom_playlists.iter().find(|p| p.id == "ext_likes") {
                        for t in &pl.tracks {
                            liked_ids.insert(t.id.clone());
                        }
                    }
                    self.liked_tracks = tracks;
                    self.liked_ids = liked_ids;
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::LikedAlbumsLoaded(albs) => {
                    self.liked_album_ids = albs.iter().map(|a| a.id.clone()).collect();
                    self.liked_albums = albs;
                }
                WorkerEvent::LikedArtistsLoaded(arts) => {
                    self.liked_artist_ids = arts.iter().map(|a| a.id.clone()).collect();
                    self.liked_artists = arts;
                }
                WorkerEvent::PlaylistsLoaded(list) => {
                    for p in &list {
                        if let Some(ref c) = p.cover_uri {
                            self.playlist_covers.insert((p.uid, p.kind), c.clone());
                        }
                    }
                    self.playlists = list;
                }
                WorkerEvent::PlaylistTracksLoaded {
                    uid,
                    kind,
                    tracks,
                    cover_uri,
                    auto_play,
                } => {
                    if let Some(c) = cover_uri {
                        self.playlist_covers.insert((uid, kind), c);
                    }
                    if auto_play && !tracks.is_empty() {
                        self.play_direct(tracks.clone(), 0);
                    }
                    self.playlist_tracks.insert((uid, kind), tracks);
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::ChartLoaded(entries) => {
                    self.chart_entries = entries;
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::ArtistBriefLoaded { info, auto_play } => {
                    let id = info.id.clone();
                    let name = info.name.clone();
                    if auto_play && !info.popular_tracks.is_empty() {
                        // Put tracks where this artist is the PRIMARY artist first, then features, then others!
                        let mut primary: Vec<Track> = Vec::new();
                        let mut feat: Vec<Track> = Vec::new();
                        let mut other: Vec<Track> = Vec::new();
                        for tr in &info.popular_tracks {
                            if tr.artist_id.as_deref() == Some(id.as_str()) {
                                primary.push(tr.clone());
                            } else if tr.artist_list.iter().any(|(aid, _)| aid == &id)
                                || tr.artists.to_lowercase().contains(&name.to_lowercase())
                            {
                                feat.push(tr.clone());
                            } else {
                                other.push(tr.clone());
                            }
                        }
                        primary.extend(feat);
                        primary.extend(other);
                        if !primary.is_empty() {
                            self.play_direct(primary, 0);
                        }
                    }
                    self.artist_briefs.insert(id.clone(), info);
                    if let ActiveView::Artist {
                        id: ref cid,
                        name: ref mut cname,
                    } = self.active_view
                    {
                        if *cid == id {
                            *cname = name;
                        }
                    }
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::AlbumDetailLoaded { detail, auto_play } => {
                    let id = detail.id.clone();
                    let title = detail.title.clone();
                    if auto_play && !detail.tracks.is_empty() {
                        self.play_direct(detail.tracks.clone(), 0);
                    }
                    self.album_details.insert(id.clone(), detail);
                    if let ActiveView::Album {
                        id: ref cid,
                        title: ref mut ctitle,
                    } = self.active_view
                    {
                        if *cid == id {
                            *ctitle = title;
                        }
                    }
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::SimilarTracksLoaded { track_id, tracks } => {
                    self.similar_tracks_map.insert(track_id, tracks);
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::StationsLoaded(list) => {
                    self.stations = list;
                    self.stations_loading = false;
                    trim_working_set();
                }
                WorkerEvent::TrackDownloaded { track, badge } => {
                    self.downloading_ids.remove(&track.id);
                    self.downloaded_ids.insert(track.id.clone());
                    let title = track.title.clone();
                    self.config.record_downloaded_track(&track);
                    let _ = self.config.save();
                    self.show_toast(format!("Скачано офлайн: «{title}» ({badge})"));
                }
                WorkerEvent::TrackDownloadFailed { track_id, msg } => {
                    self.downloading_ids.remove(&track_id);
                    self.error_msg = Some(format!("Скачивание: {msg}"));
                }
                WorkerEvent::SearchSuggestLoaded { query, suggestions } => {
                    if get_edit_text(self.edit_search).trim() == query {
                        self.search_suggestions = suggestions;
                    }
                }
                WorkerEvent::SearchLoaded(res) => {
                    self.search_res = res;
                    self.loading_view = false;
                    trim_working_set();
                }
                WorkerEvent::ExternalSearchLoaded {
                    query,
                    sc_tracks,
                    sc_playlists,
                    yt_tracks,
                } => {
                    if query == self.search_query_submitted {
                        self.ext_sc_tracks = sc_tracks;
                        self.ext_sc_playlists = sc_playlists;
                        self.ext_yt_tracks = yt_tracks;
                        self.ext_search_loading = false;
                        trim_working_set();
                    }
                }
                WorkerEvent::ExternalUrlResolved(out) => match out {
                    ExternalResolveOutcome::SingleTrack(tr) => {
                        let name = format!("{} — {}", tr.artists, tr.title);
                        // Also show the resolved track card in Search results so user can see/manage it
                        if tr.id.starts_with("sc:") {
                            self.search_source = 1;
                            self.ext_sc_tracks = vec![tr.clone()];
                            self.ext_sc_playlists.clear();
                        } else if tr.id.starts_with("yt:") {
                            self.search_source = 2;
                            self.ext_yt_tracks = vec![tr.clone()];
                        }
                        self.show_toast(format!("Найдено по ссылке: {name}"));
                        self.play_direct(vec![tr], 0);
                    }
                    ExternalResolveOutcome::Playlist { title, source, tracks } => {
                        if tracks.is_empty() {
                            self.error_msg = Some("Плейлист пустой".into());
                        } else {
                            let cnt = tracks.len();
                            let id = self.save_local_playlist(title.clone(), source.to_string(), tracks);
                            self.show_toast(format!("Плейлист «{title}» ({cnt} треков) добавлен в Коллекцию"));
                            self.navigate_to(ActiveView::LocalPlaylist { id }, true);
                        }
                    }
                    ExternalResolveOutcome::ArtistProfile {
                        name,
                        subtitle,
                        source,
                        avatar_url,
                        tracks,
                    } => {
                        let cnt = tracks.len();
                        self.ext_profile = Some((name.clone(), subtitle, source, avatar_url, tracks));
                        self.show_toast(format!("Открыт профиль «{name}» ({cnt} треков)"));
                        self.navigate_to(ActiveView::ExternalProfile, true);
                    }
                },
                WorkerEvent::YandexUrlTrackLoaded(tr) => {
                    let name = format!("{} — {}", tr.artists, tr.title);
                    self.search_source = 0;
                    self.search_res = SearchAllResult {
                        tracks: vec![tr.clone()],
                        ..SearchAllResult::default()
                    };
                    self.show_toast(format!("Яндекс Музыка: {name}"));
                    self.play_direct(vec![tr], 0);
                }
                WorkerEvent::YandexUrlPlaylistLoaded {
                    uid,
                    kind,
                    title,
                    tracks,
                    cover_uri,
                } => {
                    if let Some(c) = cover_uri {
                        self.playlist_covers.insert((uid, kind), c);
                    }
                    self.playlist_tracks.insert((uid, kind), tracks);
                    self.navigate_to(
                        ActiveView::Playlist {
                            uid,
                            kind,
                            title,
                        },
                        true,
                    );
                }
                WorkerEvent::PlaylistMigratedToYandex {
                    summary,
                    tracks,
                    matched,
                    total,
                } => {
                    self.migrating_playlist = false;
                    let uid = summary.uid;
                    let kind = summary.kind;
                    let title = summary.title.clone();
                    self.playlists.insert(0, summary);
                    self.playlist_tracks.insert((uid, kind), tracks);
                    self.show_toast(format!(
                        "Перенесено в Яндекс Музыку: {matched} из {total} треков («{title}»)"
                    ));
                    self.navigate_to(ActiveView::Playlist { uid, kind, title }, true);
                }
                WorkerEvent::ImportedPlaylistReady { title, source, tracks } => {
                    if tracks.is_empty() {
                        self.error_msg = Some("Не удалось найти треки из файла".into());
                    } else {
                        let cnt = tracks.len();
                        let id = self.save_local_playlist(title.clone(), source, tracks);
                        self.show_toast(format!("Импортировано: «{title}» ({cnt} треков)"));
                        self.navigate_to(ActiveView::LocalPlaylist { id }, true);
                    }
                }
                WorkerEvent::WaveLastSynced(model) => {
                    if let Some(seeds) = model.seeds.filter(|s| !s.is_empty()) {
                        let (base, settings, reshuffle) = WaveSettings::from_seeds(&seeds);
                        self.active_station = base.clone();
                        self.wave_settings = settings;
                        self.wave_reshuffle = reshuffle;
                        self.active_wheel_key = Some(base.clone());
                        if let Some(wname) = model.name.filter(|s| !s.trim().is_empty()) {
                            self.wave_display_title = wname.clone();
                            self.active_station_name = if base == "user:onyourwave" {
                                "Моя волна".to_string()
                            } else {
                                wname
                            };
                        } else if base == "user:onyourwave" {
                            self.active_station_name = "Моя волна".to_string();
                            self.wave_display_title = "Моя волна".to_string();
                        }
                    }
                    self.fetch_wave(false, false, None);
                }
                WorkerEvent::WaveLoaded {
                    request_id,
                    station,
                    response,
                    append,
                    auto_play,
                } => {
                    if request_id == self.wave_request_id && station == self.active_station {
                        self.wave_loading_more = false;
                        self.loading_view = false;
                        self.status_msg = None;
                        if !append {
                            self.wave_session_id = response.session_id;
                            self.wave_track_batches.clear();
                            if let Some(wname) = response.wave_name.filter(|s| !s.trim().is_empty()) {
                                self.wave_display_title = wname.clone();
                                if station != "user:onyourwave" {
                                    self.active_station_name = wname;
                                }
                            }
                        } else if response.session_id.is_some() {
                            self.wave_session_id = response.session_id;
                        }
                        self.wave_batch_id = response.batch_id.clone();
                        self.wave_terminated = response.terminated;
                        if let Some(ref bid) = response.batch_id {
                            for t in &response.tracks {
                                self.wave_track_batches.insert(t.id.clone(), bid.clone());
                            }
                        }
                        if append {
                            let prev_q_len = self.queue.len();
                            for t in response.tracks {
                                if !self.wave_tracks.iter().any(|x| x.id == t.id) {
                                    self.wave_tracks.push(t.clone());
                                }
                                if self.wave_is_active_context
                                    && !self.queue.iter().any(|x| x.id == t.id)
                                {
                                    self.queue.push(t);
                                }
                            }
                            if auto_play
                                && self.wave_is_active_context
                                && self.queue.len() > prev_q_len
                            {
                                self.queue_index = prev_q_len;
                                self.start_current_queue_track();
                            }
                        } else {
                            self.wave_tracks = response.tracks;
                            if auto_play && !self.wave_tracks.is_empty() {
                                let q = self.wave_tracks.clone();
                                self.play_wave_tracks(q, 0);
                            }
                        }
                        trim_working_set();
                    }
                }
                WorkerEvent::PlaylistCreated(pl) => {
                    let uid = pl.uid;
                    let kind = pl.kind;
                    let title = pl.title.clone();
                    self.playlists.insert(0, pl);
                    if let Some(tr) = self.pending_playlist_track.take() {
                        self.add_track_to_playlist(uid, kind, title, tr);
                    } else {
                        self.show_toast(format!("Плейлист «{title}» создан"));
                    }
                }
                WorkerEvent::PlaylistRenamed { uid, kind, title } => {
                    if let Some(p) = self.playlists.iter_mut().find(|p| p.uid == uid && p.kind == kind) {
                        p.title = title.clone();
                    }
                    if let ActiveView::Playlist {
                        uid: u,
                        kind: k,
                        title: ref mut t,
                    } = self.active_view
                    {
                        if u == uid && k == kind {
                            *t = title.clone();
                        }
                    }
                    self.show_toast(format!("Переименовано в «{title}»"));
                }
                WorkerEvent::PlaylistDeleted { uid, kind } => {
                    self.playlists.retain(|p| !(p.uid == uid && p.kind == kind));
                    self.playlist_tracks.remove(&(uid, kind));
                    if matches!(self.active_view, ActiveView::Playlist { uid: u, kind: k, .. } if u == uid && k == kind)
                    {
                        self.navigate_to(ActiveView::Collection, false);
                    }
                    self.show_toast("Плейлист удалён".into());
                }
                WorkerEvent::StreamReady {
                    request_id,
                    reader,
                    badge,
                    track,
                } => {
                    if request_id == self.play_request_id {
                        self.loading_stream = false;
                        self.status_msg = None;
                        self.current_badge = badge;
                        let cf_ms = self.current_crossfade_ms();
                        let seek_ms = std::mem::take(&mut self.pending_resume_ms);
                        self.audio.play_stream(reader, track.duration_ms, cf_ms, seek_ms);
                        self.sync_discord_presence(true);
                    }
                }
                WorkerEvent::PreloadedStreamReady {
                    track_id,
                    reader,
                    badge,
                } => {
                    self.preloaded_stream = Some((track_id, reader, badge));
                }
                WorkerEvent::LocalFileReady {
                    request_id,
                    path,
                    badge,
                    track,
                } => {
                    if request_id == self.play_request_id {
                        self.loading_stream = false;
                        self.status_msg = None;
                        self.current_badge = badge;
                        let cf_ms = self.current_crossfade_ms();
                        let seek_ms = std::mem::take(&mut self.pending_resume_ms);
                        self.audio.play_file(path, track.duration_ms, cf_ms, seek_ms);
                        self.sync_discord_presence(true);
                    }
                }
                WorkerEvent::StreamErr { request_id, msg } => {
                    if request_id == self.play_request_id {
                        self.loading_stream = false;
                        self.status_msg = None;
                        self.error_msg = Some(format!("Ошибка потока: {msg}"));
                    }
                }
                WorkerEvent::PlayerCoverLoaded {
                    request_id,
                    w,
                    h,
                    bgra,
                    accent,
                } => {
                    if request_id == self.play_request_id {
                        let bmp = create_dib_from_bgra(w, h, &bgra);
                        self.set_player_cover(bmp, w, h, accent);
                        trim_working_set();
                    }
                }
                WorkerEvent::ImgLoaded { key, bgra, accent } => {
                    self.img_inflight.remove(&key);
                    if self.img_cache.len() >= MAX_IMG_CACHE {
                        if let Some(old_k) = self.img_order.pop_front() {
                            if let Some((old_b, _)) = self.img_cache.remove(&old_k) {
                                unsafe { DeleteObject(old_b) };
                            }
                        }
                    }
                    let bmp = create_dib_from_bgra(key.size, key.size, &bgra);
                    if !bmp.is_null() {
                        self.img_cache.insert(key.clone(), (bmp, accent));
                        self.img_order.push_back(key);
                    }
                }
                WorkerEvent::LyricsLoaded { track_id, res } => {
                    if self.lyrics_track_id.as_deref() == Some(track_id.as_str()) {
                        match res {
                            Ok(lr) => {
                                self.lyrics_lines = lr.lines;
                                self.lyrics_source = Some(lr.source);
                                self.lyrics_status = None;
                            }
                            Err(msg) => {
                                self.lyrics_lines.clear();
                                self.lyrics_source = None;
                                self.lyrics_status = Some(msg);
                            }
                        }
                    }
                }
                WorkerEvent::LikeReverted { track_id, liked } => {
                    if liked {
                        self.liked_ids.insert(track_id);
                    } else {
                        self.liked_ids.remove(&track_id);
                    }
                }
                WorkerEvent::Toast(msg) => self.show_toast(msg),
                WorkerEvent::Error(e) => {
                    self.loading_view = false;
                    self.migrating_playlist = false;
                    self.show_error(e);
                }
            }
        }
        if changed {
            self.record_ram_sample();
            self.invalidate();
        }
    }

    fn on_timer(&mut self) {
        let snap = self.audio.snapshot();
        let mut need_repaint = false;
        self.eq_tick = self.eq_tick.wrapping_add(1);

        // Smooth inertia scrolling on "Моя волна" left wheel (25 FPS velocity decay)
        if self.active_view == ActiveView::Home && self.wheel_scroll_vel.abs() > 0.35 {
            self.wheel_scroll_pos =
                (self.wheel_scroll_pos + self.wheel_scroll_vel).clamp(0.0, self.max_scroll_y as f32);
            self.scroll_y = self.wheel_scroll_pos.round() as i32;
            self.wheel_scroll_vel *= 0.80;
            if self.wheel_scroll_pos <= 0.0 || self.wheel_scroll_pos >= self.max_scroll_y as f32 {
                self.wheel_scroll_vel = 0.0;
            }
            need_repaint = true;
        }

        // Smooth 25-FPS audio-reactive swirling Wave orb on "Моя волна" AND Immersive Fullscreen!
        if self.account.is_some()
            && !self.mini_mode
            && (self.active_view == ActiveView::Home || self.immersive_open)
            && matches!(self.modal, ActiveModal::None)
        {
            let beat = if snap.is_playing { self.audio.audio_energy() } else { 0.0 };
            let step = if snap.is_playing {
                0.115 + 0.145 * beat
            } else {
                0.045
            };
            let energy = if snap.is_playing {
                (0.82 + 0.42 * beat).clamp(0.75, 1.24)
            } else {
                0.74
            };
            let next_phase = (self.wave_blob_phase + step) % (std::f32::consts::TAU * 4.0);
            self.wave_blob.render(self.current_accent, next_phase, energy);
            self.wave_blob_phase = next_phase;
            need_repaint = true;
        } else if snap.is_playing || self.loading_stream {
            // Repaint progress bar & equalizer bars at ~8 FPS on other tabs (keeps CPU near 0%)
            if self.eq_tick % 3 == 0 {
                need_repaint = true;
            }
        }

        // Gapless next-track preload (12s before end) + optional Crossfade early overlap!
        if snap.is_playing && !self.loading_stream {
            let dur = snap
                .duration_ms
                .max(self.current_track.as_ref().map(|t| t.duration_ms).unwrap_or(0));
            if dur > 15_000 && snap.position_ms < dur {
                let rem = dur - snap.position_ms;
                if rem <= 12_000 {
                    self.maybe_preload_next_track();
                }
                let cf_ms = self.current_crossfade_ms();
                if cf_ms >= 1000 && rem <= cf_ms && self.repeat_mode != RepeatMode::One {
                    if let Some(ref cur) = self.current_track {
                        if self.crossfade_triggered_id.as_deref() != Some(cur.id.as_str()) {
                            self.crossfade_triggered_id = Some(cur.id.clone());
                            self.play_next(true);
                            need_repaint = true;
                        }
                    }
                }
            }
        }

        if self.eq_tick % 6 == 0 {
            self.sync_smtc(false);
            self.sync_discord_presence(false);
        }

        // Sleep timer countdown expiration
        if let SleepTimerMode::Until(deadline) = self.sleep_timer {
            if Instant::now() >= deadline {
                self.sleep_timer = SleepTimerMode::Off;
                if snap.is_playing {
                    self.audio.toggle_pause();
                }
                self.show_toast("Таймер сна сработал — пауза".into());
                need_repaint = true;
            } else if self.eq_tick % 7 == 0 {
                need_repaint = true;
            }
        }

        // Debounced live search suggestions
        if self.active_view == ActiveView::Search && matches!(self.modal, ActiveModal::None) {
            let txt = get_edit_text(self.edit_search).trim().to_string();
            if txt != self.last_suggest_text && self.last_suggest_at.elapsed() >= Duration::from_millis(260) {
                self.last_suggest_text = txt.clone();
                self.last_suggest_at = Instant::now();
                if txt.len() >= 2 && txt != self.search_query_submitted {
                    self.request_search_suggest(txt);
                } else if txt.is_empty() {
                    self.search_suggestions.clear();
                    need_repaint = true;
                }
            }
        }

        if let Some(until) = self.toast_until {
            if Instant::now() >= until {
                self.toast_until = None;
                if !self.loading_stream {
                    self.status_msg = None;
                }
                need_repaint = true;
            }
        }
        if let Some(until) = self.error_until {
            if Instant::now() >= until {
                self.error_until = None;
                self.error_msg = None;
                need_repaint = true;
            }
        }
        if snap.track_finished_seq != self.last_finished_seq {
            self.last_finished_seq = snap.track_finished_seq;
            self.play_next(true);
            need_repaint = true;
        }
        if let Some(ref err) = snap.error {
            if self.error_msg.as_deref() != Some(err.as_str()) {
                self.error_msg = Some(err.clone());
                self.error_until = Some(Instant::now() + Duration::from_secs(6));
                need_repaint = true;
            }
        }
        if self.last_auto_trim.elapsed() >= Duration::from_secs(20) {
            self.last_auto_trim = Instant::now();
            trim_working_set();
        }
        if self.last_ram_check.elapsed() >= Duration::from_secs(2) {
            self.last_ram_check = Instant::now();
            self.record_ram_sample();
            need_repaint = true;
        }
        if need_repaint {
            self.invalidate();
        }
    }

    // =========================================================================
    // Painting Root (Double-Buffered Reusable Backbuffer)
    // =========================================================================

    fn paint(&mut self, hdc: HDC) {
        let (w, h) = self.client_size();
        self.hits.clear();
        self.lyric_row_hits.clear();
        self.queue_row_rects.clear();
        self.seek_bar_rect = RECT::default();
        self.vol_bar_rect = RECT::default();
        self.wave_vol_btn_rect = RECT::default();
        self.wave_vol_popover_rect = RECT::default();
        self.wave_vol_track_rect = RECT::default();

        unsafe {
            if self.bb_dc.is_null() {
                self.bb_dc = CreateCompatibleDC(hdc);
            }
            if self.bb_bmp.is_null() || self.bb_w != w || self.bb_h != h {
                if !self.bb_bmp.is_null() {
                    DeleteObject(self.bb_bmp);
                }
                self.bb_bmp = CreateCompatibleBitmap(hdc, w, h);
                self.bb_w = w;
                self.bb_h = h;
            }
            let old_bmp = SelectObject(self.bb_dc, self.bb_bmp);
            SetBkMode(self.bb_dc, TRANSPARENT);
            let mem_dc = self.bb_dc;

            let pal = self.pal();
            fill_rect_color(mem_dc, RECT::new(0, 0, w, h), pal.outer_bg);

            if self.account.is_none() {
                self.paint_login(mem_dc, w, h);
            } else if self.mini_mode {
                self.paint_mini_player(mem_dc, w, h);
            } else {
                let mut imgs_to_fetch: Vec<(String, i32, bool)> = Vec::new();
                let show_bottom_bar = self.active_view != ActiveView::Home || self.immersive_open;
                self.paint_sidebar(mem_dc, h, &mut imgs_to_fetch);
                self.paint_main(mem_dc, w, h, show_bottom_bar, &mut imgs_to_fetch);
                if self.right_drawer != RightDrawer::None && w >= 920 {
                    self.paint_right_drawer(mem_dc, w, h, &mut imgs_to_fetch);
                }
                if self.immersive_open {
                    self.paint_immersive_overlay(mem_dc, w, h);
                }
                if show_bottom_bar {
                    self.paint_player_bar(mem_dc, w, h);
                }
                if !matches!(self.modal, ActiveModal::None) {
                    self.paint_modal(mem_dc, w, h);
                }
                if let Some(menu) = self.ctx_menu.clone() {
                    self.paint_context_menu(mem_dc, w, h, &menu);
                }
                for (url, sz, circ) in imgs_to_fetch {
                    self.request_img(url, sz, circ);
                }
            }

            BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(self.bb_dc, old_bmp);
        }
    }

    fn paint_login(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        // Rich dark 2026 ambient backdrop with centered glowing Wave orb behind the card
        fill_rect_color(hdc, RECT::new(0, 0, w, h), rgb(5, 5, 7));
        self.wave_blob.render((255, 198, 24), self.wave_blob_phase, 0.72);
        let orb_sz = (h.min(w) * 82 / 100).clamp(440, 760);
        alpha_blit(
            hdc,
            (w - orb_sz) / 2 - 120,
            (h - orb_sz) / 2,
            orb_sz,
            orb_sz,
            self.wave_blob.bmp,
            self.wave_blob.w,
            self.wave_blob.h,
            135,
        );

        let cw = 760.min(w - 40).max(460);
        let ch = 420.min(h - 40).max(340);
        let cx = (w - cw) / 2;
        let cy = (h - ch) / 2;
        let card = RECT::new(cx, cy, cx + cw, cy + ch);
        draw_round_rect(hdc, card, 22, rgb(14, 14, 18), Some(rgb(42, 42, 50)));

        let wide_layout = cw >= 640;
        let (rx0, rx1) = if wide_layout {
            let split = cx + 332;
            // Subtle left hero surface
            draw_round_rect(
                hdc,
                RECT::new(cx + 1, cy + 1, split, cy + ch - 1),
                21,
                rgb(18, 18, 24),
                None,
            );
            fill_rect_color(hdc, RECT::new(split - 1, cy + 24, split, cy + ch - 24), rgb(34, 34, 42));

            // Brand header (40x40 7-ray sunburst + stacked Yandex Music)
            alpha_blit(hdc, cx + 28, cy + 30, 44, 44, self.gdi.logo_bmp, 40, 40, 255);
            draw_text(
                hdc,
                "Яндекс",
                RECT::new(cx + 84, cy + 28, split - 20, cy + 48),
                self.gdi.font_brand_top,
                rgb(255, 214, 52),
                DT_LEFT | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                "Музыка",
                RECT::new(cx + 84, cy + 44, split - 20, cy + 80),
                self.gdi.font_brand_bot,
                C_TEXT,
                DT_LEFT | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                "YM-RS · Нативный Win32 клиент на Rust",
                RECT::new(cx + 28, cy + 92, split - 24, cy + 114),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE,
            );

            // 3 sleek feature highlights
            let feats: [(&str, &str, COLORREF); 3] = [
                ("4–12 МБ ОЗУ", "В 100× легче официального Electron", pal.green),
                ("FLAC Lossless + DSP", "R128, EQ, кроссфейд, Slowed + Reverb", pal.accent),
                ("YM + SoundCloud + YouTube", "Поиск, ссылки, перенос и без цензуры", pal.plus),
            ];
            let mut fy = cy + 132;
            for (ftitle, fsub, dot_col) in feats {
                let fr = RECT::new(cx + 24, fy, split - 24, fy + 64);
                draw_round_rect(hdc, fr, 12, rgb(24, 24, 31), Some(rgb(38, 38, 48)));
                draw_aa_circle(hdc, fr.left + 18, fr.top + 22, 5, dot_col);
                draw_text(
                    hdc,
                    ftitle,
                    RECT::new(fr.left + 32, fr.top + 10, fr.right - 12, fr.top + 30),
                    self.gdi.font_bold,
                    C_TEXT,
                    DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                draw_text(
                    hdc,
                    fsub,
                    RECT::new(fr.left + 32, fr.top + 32, fr.right - 12, fr.bottom - 8),
                    self.gdi.font_tiny,
                    pal.muted,
                    DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                fy += 74;
            }

            draw_text(
                hdc,
                "100% локально · Без телеметрии",
                RECT::new(cx + 28, cy + ch - 36, split - 20, cy + ch - 14),
                self.gdi.font_tiny,
                pal.dim,
                DT_LEFT | DT_SINGLELINE,
            );
            (split + 28, cx + cw - 28)
        } else {
            alpha_blit(hdc, cx + 28, cy + 24, 34, 34, self.gdi.logo_bmp, 40, 40, 255);
            draw_text(
                hdc,
                "Яндекс Музыка · YM-RS",
                RECT::new(cx + 72, cy + 26, cx + cw - 28, cy + 56),
                self.gdi.font_h1,
                C_TEXT,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            (cx + 28, cx + cw - 28)
        };

        // Right Column: Clean 2-step Login Flow
        draw_text(
            hdc,
            "Вход в аккаунт",
            RECT::new(rx0, cy + 32, rx1, cy + 62),
            self.gdi.font_h1,
            C_TEXT,
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            hdc,
            "Войди через Яндекс ID и вставь адрес открывшейся страницы",
            RECT::new(rx0, cy + 64, rx1, cy + 96),
            self.gdi.font_small,
            pal.muted,
            DT_LEFT | DT_WORDBREAK,
        );

        // Step 1: OAuth Button
        draw_text(
            hdc,
            "ШАГ 1 · АВТОРИЗАЦИЯ В БРАУЗЕРЕ",
            RECT::new(rx0, cy + 104, rx1, cy + 120),
            self.gdi.font_tiny,
            pal.dim,
            DT_LEFT | DT_SINGLELINE,
        );
        let oauth_btn = RECT::new(rx0, cy + 124, rx1, cy + 168);
        let hov_o = oauth_btn.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(
            hdc,
            oauth_btn,
            12,
            if hov_o { rgb(38, 38, 48) } else { rgb(26, 26, 34) },
            Some(if hov_o { pal.accent } else { rgb(54, 54, 66) }),
        );
        draw_text(
            hdc,
            "Открыть Яндекс ID в браузере  ↗",
            oauth_btn,
            self.gdi.font_bold,
            pal.accent,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        self.hits.push(HitZone { rect: oauth_btn, action: Action::OpenOAuth, hand: true });

        // Step 2: Token / Redirect URL Input + 1-click Paste button
        draw_text(
            hdc,
            "ШАГ 2 · СКОПИРУЙ ССЫЛКУ ИЛИ ТОКЕН",
            RECT::new(rx0, cy + 180, rx1, cy + 196),
            self.gdi.font_tiny,
            pal.dim,
            DT_LEFT | DT_SINGLELINE,
        );
        let paste_w = 88;
        let inp_box = RECT::new(rx0, cy + 200, rx1 - paste_w - 8, cy + 242);
        draw_round_rect(hdc, inp_box, 11, C_INPUT_BG, Some(rgb(54, 54, 66)));

        let paste_btn = RECT::new(rx1 - paste_w, cy + 200, rx1, cy + 242);
        let hov_p = paste_btn.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(
            hdc,
            paste_btn,
            11,
            if hov_p { rgb(44, 44, 56) } else { rgb(28, 28, 36) },
            Some(rgb(54, 54, 66)),
        );
        draw_text(
            hdc,
            "Вставить",
            paste_btn,
            self.gdi.font_small,
            C_TEXT,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        self.hits.push(HitZone { rect: paste_btn, action: Action::LoginPasteClipboard, hand: true });

        // Submit Button
        let login_btn = RECT::new(rx0, cy + 260, rx1, cy + 306);
        let hov_l = login_btn.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(hdc, login_btn, 23, if hov_l { C_ACCENT_HOV } else { C_ACCENT }, None);
        draw_text(
            hdc,
            "Войти в Яндекс Музыку",
            login_btn,
            self.gdi.font_bold,
            C_BLACK,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        self.hits.push(HitZone { rect: login_btn, action: Action::LoginSubmit, hand: true });

        // Status / Error / Local privacy note
        if let Some(ref e) = self.error_msg {
            draw_text(
                hdc,
                e,
                RECT::new(rx0, cy + 318, rx1, cy + ch - 18),
                self.gdi.font_small,
                C_RED,
                DT_LEFT | DT_WORDBREAK,
            );
        } else if let Some(ref s) = self.status_msg {
            draw_text(
                hdc,
                s,
                RECT::new(rx0, cy + 318, rx1, cy + ch - 18),
                self.gdi.font_small,
                C_ACCENT,
                DT_LEFT | DT_SINGLELINE,
            );
        } else {
            draw_text(
                hdc,
                "Токен сохраняется только в %APPDATA%\\ym-rs\\config.json и отправляется напрямую в api.music.yandex.net",
                RECT::new(rx0, cy + 320, rx1, cy + ch - 16),
                self.gdi.font_tiny,
                pal.dim,
                DT_LEFT | DT_WORDBREAK,
            );
        }
    }

    fn paint_sidebar(&mut self, hdc: HDC, h: i32, _imgs_to_fetch: &mut Vec<(String, i32, bool)>) {
        let pal = self.pal();
        fill_rect_color(hdc, RECT::new(0, 0, SIDEBAR_W, h), pal.sidebar);

        // --- Official 2026 Brand Header: Bold Yellow 7-Ray Starburst + Stacked "Яндекс / Музыка" ---
        alpha_blit(hdc, 18, 12, 40, 40, self.gdi.logo_bmp, 40, 40, 255);
        draw_text(
            hdc,
            "Яндекс",
            RECT::new(62, 11, SIDEBAR_W - 14, 26),
            self.gdi.font_brand_top,
            if pal.is_light { pal.text } else { pal.accent },
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            hdc,
            "Музыка",
            RECT::new(62, 22, SIDEBAR_W - 14, 56),
            self.gdi.font_brand_bot,
            if pal.is_light { pal.text } else { pal.accent },
            DT_LEFT | DT_SINGLELINE,
        );

        // --- Official 2026 Clean Airy Navigation (large icons & crisp 16px Onest, 1:1 with v5.133.2!) ---
        let mut y = 82;
        let nav_items: [(IconKind, &str, bool, Action); 6] = [
            (
                IconKind::Search,
                "Поиск",
                self.active_view == ActiveView::Search,
                Action::NavSearch,
            ),
            (
                IconKind::Starburst,
                "Моя волна",
                self.active_view == ActiveView::Home,
                Action::NavHome,
            ),
            (
                IconKind::Collection,
                "Для вас и Тренды",
                self.active_view == ActiveView::Trends,
                Action::NavTrends,
            ),
            (
                IconKind::Radio,
                "Потоки",
                self.active_view == ActiveView::Stations,
                Action::NavStations,
            ),
            (
                IconKind::HeartOutline,
                "Коллекция",
                matches!(
                    self.active_view,
                    ActiveView::Collection | ActiveView::Likes | ActiveView::Playlist { .. } | ActiveView::LocalPlaylist { .. }
                ),
                Action::NavCollection,
            ),
            (
                IconKind::Sparkles,
                "Итоги",
                self.active_view == ActiveView::Stats,
                Action::NavStats,
            ),
        ];

        for (icon, label, active, act) in nav_items {
            let r = RECT::new(12, y, SIDEBAR_W - 12, y + 48);
            let hov = r.contains(self.mouse_x, self.mouse_y);
            // Official v5.133 behavior: no pill behind "Моя волна" when on the full-black Wave stage!
            let show_pill = active && (self.active_view != ActiveView::Home);
            if show_pill {
                draw_round_rect(
                    hdc,
                    r,
                    24,
                    if pal.is_light { pal.card } else { rgb(22, 22, 24) },
                    if pal.is_light { Some(pal.border) } else { None },
                );
            } else if hov {
                draw_round_rect(hdc, r, 24, if pal.is_light { pal.hover } else { rgb(18, 18, 20) }, None);
            }
            let ic_col = if active { pal.text } else { pal.muted };
            let ic_sz = if icon == IconKind::Starburst { 24 } else { 22 };
            self.icons.draw(hdc, icon, r.left + 26, r.top + 24, ic_sz, ic_col);
            draw_text(
                hdc,
                label,
                RECT::new(r.left + 52, r.top, r.right - 10, r.bottom),
                if active { self.gdi.font_nav_bold } else { self.gdi.font_nav },
                if active { pal.text } else { pal.muted },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.hits.push(HitZone { rect: r, action: act, hand: true });
            y += 54;
        }

        // --- Ultra-minimal sleek RAM Sparkline + 18+ micro-toggle tucked softly above Profile ---
        let g_rect = RECT::new(14, h - 134, SIDEBAR_W - 14, h - 76);
        let hov_ram = g_rect.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(
            hdc,
            g_rect,
            12,
            if hov_ram {
                pal.card_hov
            } else if pal.is_light {
                pal.card
            } else {
                rgb(12, 12, 14)
            },
            Some(if pal.is_light { pal.border } else { rgb(24, 24, 28) }),
        );
        let cur = self.ram_mb.unwrap_or(0.0) as f32;
        let peak = self.ram_peak_mb.max(cur);
        let min_v = if self.ram_min_mb > 900.0 { cur } else { self.ram_min_mb };
        draw_text(
            hdc,
            &format!("RAM {cur:.1} MB"),
            RECT::new(g_rect.left + 10, g_rect.top + 5, g_rect.left + 114, g_rect.top + 19),
            self.gdi.font_tiny,
            pal.green,
            DT_LEFT | DT_SINGLELINE,
        );
        // Micro "Без ценз." toggle right inside top-right of RAM card (replaces censored 18+ streams with SC/YT originals!)
        let uncens_on = self.config.uncensored_mode;
        let cen_r = RECT::new(g_rect.right - 66, g_rect.top + 4, g_rect.right - 8, g_rect.top + 19);
        draw_round_rect(
            hdc,
            cen_r,
            4,
            if uncens_on { pal.accent } else if pal.is_light { pal.border } else { rgb(26, 26, 30) },
            None,
        );
        draw_text(
            hdc,
            "Без ценз.",
            cen_r,
            self.gdi.font_tiny,
            if uncens_on { pal.black } else { pal.dim },
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        self.hits.push(HitZone { rect: g_rect, action: Action::TrimRam, hand: true });
        self.hits.push(HitZone { rect: cen_r, action: Action::ToggleCensor, hand: true });

        let pl = g_rect.left + 10;
        let pr = g_rect.right - 10;
        let pt = g_rect.top + 22;
        let pb = g_rect.bottom - 16;
        let pw = (pr - pl).max(1);
        let ph = (pb - pt).max(1);
        if self.ram_history.len() >= 2 {
            let scale = (peak * 1.15).max(12.0);
            unsafe {
                let pen = CreatePen(PS_SOLID, 2, pal.green);
                let old = SelectObject(hdc, pen);
                let n = self.ram_history.len();
                for (i, &val) in self.ram_history.iter().enumerate() {
                    let px = pl + (i as i32 * pw) / ((n - 1).max(1) as i32);
                    let py = pb - ((val / scale).clamp(0.0, 1.0) * ph as f32) as i32;
                    if i == 0 {
                        MoveToEx(hdc, px, py, ptr::null_mut());
                    } else {
                        LineTo(hdc, px, py);
                    }
                }
                SelectObject(hdc, old);
                DeleteObject(pen);
            }
        }
        draw_text(
            hdc,
            &format!("Пик {peak:.1} · Мин {min_v:.1} MB"),
            RECT::new(g_rect.left + 10, g_rect.bottom - 15, g_rect.right - 8, g_rect.bottom - 3),
            self.gdi.font_tiny,
            pal.dim,
            DT_LEFT | DT_SINGLELINE,
        );

        // --- Official 2026 Bottom-Left Profile Block (Gradient Plus Ring Avatar + Name + "+ Плюс" Pill + Gear) ---
        let prof_y = h - 62;
        let av_cx = 36;
        let av_cy = prof_y + 24;
        draw_aa_circle(hdc, av_cx, av_cy, 16, rgb(22, 22, 26));
        self.icons.draw(hdc, IconKind::Artist, av_cx, av_cy, 16, C_TEXT);
        alpha_blit(hdc, av_cx - 20, av_cy - 20, 40, 40, self.gdi.plus_ring_bmp, 40, 40, 255);

        if let Some(ref acc) = self.account {
            draw_text(
                hdc,
                &acc.display_name,
                RECT::new(62, prof_y + 2, SIDEBAR_W - 40, prof_y + 24),
                self.gdi.font_bold,
                pal.text,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if acc.has_plus {
                alpha_blit(hdc, 62, prof_y + 26, 62, 20, self.gdi.plus_pill_bmp, 62, 20, 255);
                draw_text(
                    hdc,
                    "+ Плюс",
                    RECT::new(62, prof_y + 26, 124, prof_y + 46),
                    self.gdi.font_tiny,
                    C_TEXT,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }
        let cfg_btn = RECT::new(SIDEBAR_W - 38, prof_y + 10, SIDEBAR_W - 10, prof_y + 38);
        let hov_cfg = cfg_btn.contains(self.mouse_x, self.mouse_y);
        if hov_cfg {
            draw_round_rect(hdc, cfg_btn, 14, pal.hover, None);
        }
        self.icons.draw(
            hdc,
            IconKind::Cog,
            cfg_btn.left + 14,
            cfg_btn.top + 14,
            16,
            if hov_cfg { pal.accent } else { pal.muted },
        );
        self.hits.push(HitZone {
            rect: cfg_btn,
            action: Action::OpenAppSettings,
            hand: true,
        });
    }

    // =========================================================================
    // Main Content Dispatcher (2026 Floating #121212 Rounded Card vs Full-Black Моя волна)
    // =========================================================================

    fn paint_main(
        &mut self,
        hdc: HDC,
        w: i32,
        h: i32,
        show_bottom_bar: bool,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let is_wave_stage = self.active_view == ActiveView::Home;
        let x0 = if is_wave_stage { SIDEBAR_W } else { SIDEBAR_W + 6 };
        let x1 = if is_wave_stage {
            self.content_right(w)
        } else {
            self.content_right(w) - 8
        };
        let y_top = if is_wave_stage { 0 } else { 8 };
        let y_end = if show_bottom_bar {
            (h - BAR_H - 4).max(y_top + 60)
        } else {
            h
        };

        // Official 2026 floating rounded #121212 container card on all views except Моя волна!
        if !is_wave_stage {
            let panel_r = RECT::new(x0, y_top, x1, y_end);
            draw_round_rect(hdc, panel_r, 16, pal.bg, Some(pal.border));
        }

        let saved = unsafe { SaveDC(hdc) };
        unsafe { IntersectClipRect(hdc, x0, y_top, x1, y_end) };

        match self.active_view.clone() {
            ActiveView::Home => self.paint_home_view(hdc, x0, x1, y_end, imgs_to_fetch),
            ActiveView::Trends => self.paint_trends_view(hdc, x0, x1, y_end, imgs_to_fetch),
            ActiveView::Stations => self.paint_stations_view(hdc, x0, x1, y_end),
            ActiveView::Collection => self.paint_collection_view(hdc, x0, x1, y_end, imgs_to_fetch),
            ActiveView::Stats => self.paint_stats_view(hdc, x0, x1, y_end, imgs_to_fetch),
            ActiveView::Search => self.paint_search_view(hdc, x0, x1, y_end, imgs_to_fetch),
            _ => self.paint_detail_view(hdc, x0, x1, y_end, imgs_to_fetch),
        }

        // Floating toast / error banner at bottom of main area (click error to dismiss immediately)
        if let Some(ref err) = self.error_msg {
            let b = RECT::new(x0 + 28, y_end - 44, x1 - 28, y_end - 12);
            draw_round_rect(
                hdc,
                b,
                10,
                if pal.is_light { rgb(255, 232, 236) } else { rgb(64, 20, 26) },
                Some(pal.red),
            );
            draw_text(
                hdc,
                err,
                RECT::new(b.left + 14, b.top, b.right - 32, b.bottom),
                self.gdi.font_small,
                if pal.is_light { rgb(176, 26, 46) } else { rgb(255, 192, 198) },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.icons.draw(hdc, IconKind::Close, b.right - 18, (b.top + b.bottom) / 2, 10, pal.red);
            self.hits.push(HitZone { rect: b, action: Action::DismissError, hand: true });
        } else if let Some(ref msg) = self.status_msg {
            let b = RECT::new(x0 + 28, y_end - 42, x1 - 28, y_end - 12);
            draw_round_rect(
                hdc,
                b,
                10,
                if pal.is_light { pal.card } else { rgb(28, 28, 34) },
                Some(pal.border),
            );
            draw_text(
                hdc,
                msg,
                RECT::new(b.left + 14, b.top, b.right - 14, b.bottom),
                self.gdi.font_small,
                if pal.is_light { rgb(170, 118, 0) } else { pal.accent },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }

        unsafe { RestoreDC(hdc, saved) };
    }

    fn paint_nav_arrows(&mut self, hdc: HDC, x: i32, y: i32) {
        let pal = self.pal();
        let can_back = !self.nav_stack.is_empty();
        let can_fwd = !self.nav_forward.is_empty();
        let br = RECT::new(x, y, x + 30, y + 30);
        let fr = RECT::new(x + 36, y, x + 66, y + 30);
        let hov_b = can_back && br.contains(self.mouse_x, self.mouse_y);
        let hov_f = can_fwd && fr.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(hdc, br, 15, if hov_b { pal.card_hov } else { pal.card }, Some(pal.border));
        self.icons.draw(
            hdc,
            IconKind::Back,
            br.left + 15,
            br.top + 15,
            13,
            if can_back { pal.text } else { pal.dim },
        );
        if can_back {
            self.hits.push(HitZone { rect: br, action: Action::NavBack, hand: true });
        }
        draw_round_rect(hdc, fr, 15, if hov_f { pal.card_hov } else { pal.card }, Some(pal.border));
        self.icons.draw(
            hdc,
            IconKind::Forward,
            fr.left + 15,
            fr.top + 15,
            13,
            if can_fwd { pal.text } else { pal.dim },
        );
        if can_fwd {
            self.hits.push(HitZone { rect: fr, action: Action::NavForward, hand: true });
        }
    }

    // =========================================================================
    // View 1: Official 2026 "Моя волна" Cinema Stage (1:1 with v5.133.2!)
    // =========================================================================

    fn paint_home_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let total_w = (x1 - x0).max(520);

        // --- LEFT VERTICAL QUICK-LAUNCH WHEEL (adapts cleanly when right Lyrics/Queue drawer is open!) ---
        let compact_wheel = self.right_drawer != RightDrawer::None && total_w < 960;
        let wheel_w = if compact_wheel {
            222
        } else {
            (total_w * 28 / 100).clamp(300, 420)
        };
        let wl = x0 + if compact_wheel { 14 } else { 30 };
        let wr = x0 + wheel_w;

        struct WheelItem {
            key: String,
            kind: String,
            title: String,
            cover_url: Option<String>,
            is_circle: bool,
            is_my_wave: bool,
            accent: (u8, u8, u8),
            action: Action,
        }
        let mut wheel: Vec<WheelItem> = Vec::new();
        // Always pin "Моя волна" at the top of the wheel so user can return to personal Wave in 1 click!
        wheel.push(WheelItem {
            key: "user:onyourwave".into(),
            kind: "Персональный поток".into(),
            title: "Моя волна".into(),
            cover_url: None,
            is_circle: true,
            is_my_wave: true,
            accent: (255, 212, 0),
            action: Action::ResetToMyWave,
        });
        if let Some(pp) = self.home_feed.personal_playlists.first() {
            wheel.push(WheelItem {
                key: format!("pl:{}:{}", pp.uid, pp.kind),
                kind: "Подборка".into(),
                title: pp.title.clone(),
                cover_url: pp.cover_url("200x200"),
                is_circle: false,
                is_my_wave: false,
                accent: (218, 62, 168),
                action: Action::WavePlayPlaylist(pp.uid, pp.kind, pp.title.clone()),
            });
        }
        if let Some(pp) = self.home_feed.personal_playlists.get(1) {
            wheel.push(WheelItem {
                key: format!("pl:{}:{}", pp.uid, pp.kind),
                kind: "Подборка".into(),
                title: pp.title.clone(),
                cover_url: pp.cover_url("200x200"),
                is_circle: false,
                is_my_wave: false,
                accent: (168, 52, 224),
                action: Action::WavePlayPlaylist(pp.uid, pp.kind, pp.title.clone()),
            });
        }
        for art in self.liked_artists.iter().take(3) {
            wheel.push(WheelItem {
                key: format!("artist:{}", art.id),
                kind: "Артист".into(),
                title: art.name.clone(),
                cover_url: art.cover_url("200x200"),
                is_circle: true,
                is_my_wave: false,
                accent: (116, 98, 228),
                action: Action::WavePlayArtist(art.id.clone(), art.name.clone()),
            });
        }
        for nr in self.home_feed.new_releases.iter().take(3) {
            let label = if nr.artist.is_empty() {
                nr.title.clone()
            } else {
                format!("{} — {}", nr.artist, nr.title)
            };
            wheel.push(WheelItem {
                key: format!("album:{}", nr.id),
                kind: "Новый релиз".into(),
                title: label.clone(),
                cover_url: nr.cover_url("200x200"),
                is_circle: false,
                is_my_wave: false,
                accent: (255, 146, 48),
                action: Action::WavePlayAlbum(nr.id.clone(), label),
            });
        }
        for rc in self.home_feed.recent_contexts.iter().take(4) {
            let (key, act) = match &rc.target {
                RecentContextTarget::Likes => ("likes".to_string(), Action::PlayLikesAll),
                RecentContextTarget::Playlist { uid, kind, title } => (
                    format!("pl:{uid}:{kind}"),
                    Action::WavePlayPlaylist(*uid, *kind, title.clone()),
                ),
                RecentContextTarget::Album { id, title } => (
                    format!("album:{id}"),
                    Action::WavePlayAlbum(id.clone(), title.clone()),
                ),
                RecentContextTarget::Artist { id, name } => (
                    format!("artist:{id}"),
                    Action::WavePlayArtist(id.clone(), name.clone()),
                ),
            };
            wheel.push(WheelItem {
                key,
                kind: if rc.is_circle { "Артист".into() } else { rc.subtitle.clone() },
                title: rc.title.clone(),
                cover_url: rc.cover_url("200x200"),
                is_circle: rc.is_circle,
                is_my_wave: false,
                accent: (120, 102, 238),
                action: act,
            });
        }

        // Deduplicate wheel entries by key so the same release/playlist/artist never appears twice
        let mut seen_keys: HashSet<String> = HashSet::new();
        wheel.retain(|it| seen_keys.insert(it.key.clone()));

        let item_h = if compact_wheel { 96 } else { 122 };
        let wheel_total_h = (wheel.len() as i32) * item_h + 72;
        self.max_scroll_y = (wheel_total_h - y_end).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);

        let cur_active_key = self
            .active_wheel_key
            .as_deref()
            .unwrap_or(self.active_station.as_str());
        let mut wy = 24 - self.scroll_y;
        let mid_y_f = (y_end as f32) * 0.5;
        let wheel_sel_bg = if pal.is_light { pal.card } else { rgb(22, 22, 26) };
        let wheel_hov_bg = if pal.is_light { pal.hover } else { rgb(14, 14, 18) };
        let wheel_sel_txt = if pal.is_light { rgb(172, 118, 0) } else { pal.accent };
        for item in &wheel {
            if wy + item_h >= -24 && wy <= y_end + 24 {
                // Gentle official 2026 wheel arc curve (center items sit slightly left, edges gently curve right)
                let item_cy = (wy + item_h / 2) as f32;
                let dy_norm = ((item_cy - mid_y_f) / mid_y_f.max(200.0)).clamp(-1.0, 1.0);
                let arc_dx = (dy_norm * dy_norm * if compact_wheel { 14.0 } else { 34.0 }) as i32;

                let row_r = RECT::new(wl + arc_dx, wy, wr + arc_dx / 2, wy + item_h - 10);
                let hov = row_r.contains(self.mouse_x, self.mouse_y);
                let is_sel = cur_active_key == item.key.as_str();
                if is_sel {
                    draw_round_rect(hdc, row_r, 18, wheel_sel_bg, Some(pal.accent));
                } else if hov {
                    draw_round_rect(hdc, row_r, 18, wheel_hov_bg, None);
                }
                let art_sz = if compact_wheel { 68 } else { 92 };
                let cov_r = RECT::new(
                    row_r.left + 10,
                    row_r.top + 10,
                    row_r.left + 10 + art_sz,
                    row_r.top + 10 + art_sz,
                );
                if item.is_my_wave {
                    alpha_blit(
                        hdc,
                        cov_r.left - 8,
                        cov_r.top - 8,
                        art_sz + 16,
                        art_sz + 16,
                        self.wave_blob.bmp,
                        self.wave_blob.w,
                        self.wave_blob.h,
                        255,
                    );
                    self.icons.draw(
                        hdc,
                        IconKind::Starburst,
                        cov_r.left + art_sz / 2,
                        cov_r.top + art_sz / 2,
                        34,
                        C_BLACK,
                    );
                } else if let Some(ref url) = item.cover_url {
                    let key = ImgKey { url: url.clone(), size: 92, circle: item.is_circle };
                    if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                        alpha_blit(hdc, cov_r.left, cov_r.top, art_sz, art_sz, bmp, 92, 92, 255);
                    } else {
                        draw_round_rect(
                            hdc,
                            cov_r,
                            if item.is_circle { art_sz / 2 } else { 16 },
                            rgb(item.accent.0 / 3, item.accent.1 / 3, item.accent.2 / 3),
                            None,
                        );
                        self.icons.draw(
                            hdc,
                            if item.is_circle { IconKind::Artist } else { IconKind::Album },
                            cov_r.left + art_sz / 2,
                            cov_r.top + art_sz / 2,
                            28,
                            pal.muted,
                        );
                        if !self.img_inflight.contains(&key) {
                            imgs_to_fetch.push((url.clone(), 92, item.is_circle));
                        }
                    }
                } else {
                    draw_round_rect(
                        hdc,
                        cov_r,
                        16,
                        rgb(item.accent.0, item.accent.1, item.accent.2),
                        None,
                    );
                    self.icons.draw(hdc, IconKind::Sparkles, cov_r.left + art_sz / 2, cov_r.top + art_sz / 2, 30, C_TEXT);
                }

                // Hover Play/Pause overlay right on the wheel cover art!
                if hov {
                    let is_playing_now = is_sel && self.audio.snapshot().is_playing;
                    self.icons.draw_black_veil(hdc, cov_r, 115);
                    let pcx = cov_r.left + art_sz / 2;
                    let pcy = cov_r.top + art_sz / 2;
                    draw_aa_circle(hdc, pcx, pcy, 19, pal.accent);
                    self.icons.draw(
                        hdc,
                        if is_playing_now { IconKind::Pause } else { IconKind::Play },
                        if is_playing_now { pcx } else { pcx + 2 },
                        pcy,
                        15,
                        pal.black,
                    );
                }

                draw_text(
                    hdc,
                    &item.kind,
                    RECT::new(cov_r.right + 12, row_r.top + if compact_wheel { 14 } else { 20 }, row_r.right - 8, row_r.top + if compact_wheel { 32 } else { 40 }),
                    if compact_wheel { self.gdi.font_small } else { self.gdi.font_regular },
                    if is_sel || hov { wheel_sel_txt } else { pal.muted },
                    DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                draw_text(
                    hdc,
                    &item.title,
                    RECT::new(cov_r.right + 12, row_r.top + if compact_wheel { 34 } else { 42 }, row_r.right - 8, row_r.bottom - 8),
                    if compact_wheel { self.gdi.font_bold } else { self.gdi.font_h2 },
                    if is_sel || hov { wheel_sel_txt } else { pal.text },
                    DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
                );
                self.hits.push(HitZone {
                    rect: row_r,
                    action: item.action.clone(),
                    hand: true,
                });
            }
            wy += item_h;
        }

        // Smooth 3D top & bottom fade masks dissolving wheel edges cleanly into pure black!
        if !pal.is_light {
            alpha_blit(hdc, wl - 10, 0, wr - wl + 48, 120, self.gdi.fade_top_bmp, 1, 120, 255);
            alpha_blit(hdc, wl - 10, (y_end - 120).max(0), wr - wl + 48, 120, self.gdi.fade_bot_bmp, 1, 120, 255);
        }

        // --- RIGHT HERO STAGE: 1:1 OFFICIAL v5.133 SCALE "Моя волна" + VOLUME POPOVER ---
        let stage_l = wr + 16;
        let stage_r = x1 - 14;
        let stage_w = (stage_r - stage_l).max(400);
        let stage_cx = (stage_l + stage_r) / 2;
        let stage_cy = (y_end * 41 / 100).max(220);

        let scale = ((stage_w.min(y_end) as f32) / 600.0).clamp(0.95, 1.48);
        let wide_stage = stage_w >= 760 && y_end >= 720;

        // 1. Giant vibrant yellow + magenta Wave Orb (fills ~82% of stage height like official v5.133!)
        let blob_sz = ((y_end as f32 * 0.88) as i32)
            .min((stage_w as f32 * 0.90) as i32)
            .clamp(460, 880);
        alpha_blit(
            hdc,
            stage_cx - blob_sz / 2,
            stage_cy - blob_sz / 2 - (10.0 * scale) as i32,
            blob_sz,
            blob_sz,
            self.wave_blob.bmp,
            self.wave_blob.w,
            self.wave_blob.h,
            255,
        );

        // 2. Massive Official-Scale "Моя волна" Typography (auto-scaled for longer Artist/Track wave names)
        let station_label = if self.active_station == "user:onyourwave" {
            "Моя волна"
        } else if !self.wave_display_title.is_empty() {
            self.wave_display_title.as_str()
        } else if !self.active_station_name.is_empty() {
            self.active_station_name.as_str()
        } else {
            "Моя волна"
        };
        let label_chars = station_label.chars().count();
        let hero_font = if label_chars > 18 {
            self.gdi.font_h1
        } else if label_chars > 12 {
            self.gdi.font_hero
        } else if wide_stage {
            self.gdi.font_mega_xl
        } else if stage_w >= 560 {
            self.gdi.font_mega
        } else {
            self.gdi.font_hero
        };
        let title_h = if label_chars > 18 {
            54
        } else if label_chars > 12 {
            68
        } else if wide_stage {
            138
        } else if stage_w >= 560 {
            104
        } else {
            64
        };
        let title_y = stage_cy - (132.0 * scale.min(1.32)) as i32 + if label_chars > 12 { 28 } else { 0 };
        draw_text(
            hdc,
            station_label,
            RECT::new(stage_l + 8, title_y, stage_r - 8, title_y + title_h),
            hero_font,
            if pal.is_light { pal.text } else { C_TEXT },
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        // 3. Large Floating Track Cover (108–142 px) + Clean Timestamp Pill
        let snap = self.audio.snapshot();
        let non_wave_wheel_playing = !self.wave_is_active_context
            && (snap.is_playing || snap.is_paused)
            && self
                .active_wheel_key
                .as_deref()
                .map(|k| k.starts_with("album:") || k.starts_with("pl:") || k == "likes")
                .unwrap_or(false);
        let stage_shows_current = self.wave_is_active_context || non_wave_wheel_playing;
        let display_track = if stage_shows_current {
            self.current_track
                .clone()
                .or_else(|| self.wave_tracks.first().cloned())
        } else {
            self.wave_tracks
                .first()
                .cloned()
                .or_else(|| self.current_track.clone())
        };
        let dur = if stage_shows_current {
            snap.duration_ms
                .max(display_track.as_ref().map(|t| t.duration_ms).unwrap_or(0))
        } else {
            display_track.as_ref().map(|t| t.duration_ms).unwrap_or(0)
        };
        let pos_ms_disp = if stage_shows_current { snap.position_ms } else { 0 };
        let prog = if dur > 0 && stage_shows_current && self.current_track.is_some() {
            (pos_ms_disp as f32 / dur as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let cov_sz = (108.0 * scale.min(1.34)).round() as i32;
        let cov_y = stage_cy + (12.0 * scale.min(1.25)) as i32;
        let cov_r = RECT::new(stage_cx - cov_sz / 2, cov_y, stage_cx + cov_sz / 2, cov_y + cov_sz);
        if stage_shows_current && !self.player_cover_bmp.is_null() && self.current_track.is_some() {
            alpha_blit(
                hdc,
                cov_r.left,
                cov_r.top,
                cov_sz,
                cov_sz,
                self.player_cover_bmp,
                self.player_cover_w,
                self.player_cover_h,
                255,
            );
        } else if let Some(url) = display_track.as_ref().and_then(|t| t.cover_url("200x200")) {
            let key = ImgKey { url: url.clone(), size: 140, circle: false };
            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                alpha_blit(hdc, cov_r.left, cov_r.top, cov_sz, cov_sz, bmp, 140, 140, 255);
            } else {
                draw_round_rect(hdc, cov_r, 18, rgb(20, 20, 24), Some(pal.border));
                self.icons.draw(hdc, IconKind::Starburst, stage_cx, cov_y + cov_sz / 2, 46, pal.accent);
                if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 140, false));
                }
            }
        } else {
            draw_round_rect(hdc, cov_r, 18, rgb(20, 20, 24), Some(pal.border));
            self.icons.draw(hdc, IconKind::Starburst, stage_cx, cov_y + cov_sz / 2, 46, pal.accent);
        }
        if self.current_track.is_some() {
            if cov_r.contains(self.mouse_x, self.mouse_y) {
                self.icons.draw_black_veil(hdc, cov_r, 120);
                self.icons.draw(hdc, IconKind::Expand, stage_cx, cov_y + cov_sz / 2, 30, C_TEXT);
            }
            self.hits.push(HitZone {
                rect: cov_r,
                action: Action::ToggleImmersive,
                hand: true,
            });
        }

        let tp_hw = (48.0 * scale.min(1.22)) as i32;
        let time_pill = RECT::new(stage_cx - tp_hw, cov_r.bottom - 14, stage_cx + tp_hw, cov_r.bottom + 8);
        draw_round_rect(hdc, time_pill, 11, rgb(14, 14, 16), None);
        draw_text(
            hdc,
            &format!("{} / {}", format_ms(pos_ms_disp), format_ms(dur)),
            time_pill,
            self.gdi.font_small,
            C_TEXT,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // 4. Official-Scale Inline Pill Row: [🔊] [💔] [ Giant Progress-Filled Capsule ] [♡] [•••]
        let btn_rad = if wide_stage { 30 } else if stage_w < 540 { 20 } else { 25 };
        let btn_pad = if stage_w < 540 { 7 } else { 12 };
        let btn_gap = btn_rad * 2 + btn_pad;
        let row_y = cov_r.bottom + (26.0 * scale.min(1.25)) as i32;
        let max_pill_fit = (stage_w - btn_gap * 4 - 24).max(160);
        let pill_w = (stage_w * 50 / 100).min(max_pill_fit).clamp(160, 540);
        let pill_h = if wide_stage { 62 } else if stage_w < 540 { 44 } else { 52 };
        let pill_r = RECT::new(stage_cx - pill_w / 2, row_y, stage_cx + pill_w / 2, row_y + pill_h);
        self.seek_bar_rect = pill_r;

        let wave_pill_bg = if pal.is_light { pal.card } else { rgb(28, 28, 30) };
        let wave_pill_played = if pal.is_light { rgb(228, 228, 236) } else { rgb(58, 58, 62) };
        let wave_pill_border = if pal.is_light { Some(pal.border) } else { None };
        let wave_fg = if pal.is_light { pal.text } else { C_TEXT };

        draw_round_rect(hdc, pill_r, pill_h / 2, wave_pill_bg, wave_pill_border);
        let played_w = (pill_r.width() as f32 * prog) as i32;
        if played_w > 6 {
            let saved_p = unsafe { SaveDC(hdc) };
            unsafe { IntersectClipRect(hdc, pill_r.left, pill_r.top, pill_r.left + played_w, pill_r.bottom) };
            draw_round_rect(hdc, pill_r, pill_h / 2, wave_pill_played, None);
            unsafe { RestoreDC(hdc, saved_p) };
        }

        let pill_label = match &display_track {
            Some(tr) => format!("{} — {}", tr.artists, tr.title),
            None => "Нажми ▶ чтобы запустить Мою волну".to_string(),
        };
        draw_text(
            hdc,
            &pill_label,
            RECT::new(pill_r.left + 16, pill_r.top, pill_r.right - 16, pill_r.bottom),
            if wide_stage { self.gdi.font_pill_lg } else if stage_w < 540 { self.gdi.font_bold } else { self.gdi.font_nav_bold },
            wave_fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        let btn_cy = row_y + pill_h / 2;
        let ic_sz = if wide_stage { 24 } else if stage_w < 540 { 17 } else { 20 };
        let draw_circle_btn = |hdc: HDC, cx: i32, cy: i32, active: bool, hov: bool| {
            let col = if pal.is_light {
                if active { pal.active_row } else if hov { pal.card_hov } else { pal.card }
            } else if active {
                rgb(52, 52, 58)
            } else if hov {
                rgb(48, 48, 52)
            } else {
                rgb(28, 28, 30)
            };
            draw_aa_circle(hdc, cx, cy, btn_rad, col);
        };

        // Left of pill: Dislike + Volume (click opens top Volume Slider Popover, RMB opens Audio Device Picker!)
        let dis_cx = pill_r.left - btn_rad - btn_pad;
        let dis_r = RECT::new(dis_cx - btn_rad, btn_cy - btn_rad, dis_cx + btn_rad, btn_cy + btn_rad);
        draw_circle_btn(hdc, dis_cx, btn_cy, false, dis_r.contains(self.mouse_x, self.mouse_y));
        self.icons.draw(
            hdc,
            IconKind::Dislike,
            dis_cx,
            btn_cy,
            ic_sz,
            if dis_r.contains(self.mouse_x, self.mouse_y) { pal.red } else { pal.muted },
        );
        self.hits.push(HitZone { rect: dis_r, action: Action::PlayerDislikeCurrent, hand: true });

        let vol_cx = dis_cx - btn_gap;
        let vol_r_btn = RECT::new(vol_cx - btn_rad, btn_cy - btn_rad, vol_cx + btn_rad, btn_cy + btn_rad);
        self.wave_vol_btn_rect = vol_r_btn;
        draw_circle_btn(
            hdc,
            vol_cx,
            btn_cy,
            self.wave_vol_open,
            vol_r_btn.contains(self.mouse_x, self.mouse_y),
        );
        self.icons.draw(
            hdc,
            if self.muted || self.config.volume <= 0.01 { IconKind::VolumeMute } else { IconKind::VolumeHigh },
            vol_cx,
            btn_cy,
            ic_sz,
            if self.wave_vol_open { if pal.is_light { rgb(172, 118, 0) } else { pal.accent } } else { wave_fg },
        );
        self.hits.push(HitZone { rect: vol_r_btn, action: Action::ToggleWaveVolPopover, hand: true });

        // Right of pill: Like + More (...)
        let lk_cx = pill_r.right + btn_rad + btn_pad;
        let lk_r = RECT::new(lk_cx - btn_rad, btn_cy - btn_rad, lk_cx + btn_rad, btn_cy + btn_rad);
        let liked = display_track
            .as_ref()
            .map(|t| self.liked_ids.contains(&t.id))
            .unwrap_or(false);
        draw_circle_btn(hdc, lk_cx, btn_cy, false, lk_r.contains(self.mouse_x, self.mouse_y));
        self.icons.draw(
            hdc,
            if liked { IconKind::HeartFilled } else { IconKind::HeartOutline },
            lk_cx,
            btn_cy,
            ic_sz,
            if liked { pal.accent } else { wave_fg },
        );
        self.hits.push(HitZone { rect: lk_r, action: Action::PlayerToggleLike, hand: true });

        let more_cx = lk_cx + btn_gap;
        let more_r = RECT::new(more_cx - btn_rad, btn_cy - btn_rad, more_cx + btn_rad, btn_cy + btn_rad);
        draw_circle_btn(hdc, more_cx, btn_cy, false, more_r.contains(self.mouse_x, self.mouse_y));
        self.icons.draw(hdc, IconKind::MoreDots, more_cx, btn_cy, ic_sz, wave_fg);
        if let Some(tr) = display_track.clone() {
            self.hits.push(HitZone {
                rect: more_r,
                action: Action::OpenTrackMenu(tr, None, more_cx - 180, btn_cy - 260),
                hand: true,
            });
        }

        // 5. Big Center Transport Row: [⏮]   [ ● GIANT YELLOW PLAY/PAUSE (74px) ]   [⏭]
        let play_rad = if wide_stage { 38 } else { 33 };
        let tr_cy = pill_r.bottom + play_rad + (24.0 * scale.min(1.2)) as i32;
        let play_r = RECT::new(stage_cx - play_rad, tr_cy - play_rad, stage_cx + play_rad, tr_cy + play_rad);
        let side_off = play_rad + 54;
        let prev_r = RECT::new(stage_cx - side_off - 24, tr_cy - 24, stage_cx - side_off + 24, tr_cy + 24);
        let next_r = RECT::new(stage_cx + side_off - 24, tr_cy - 24, stage_cx + side_off + 24, tr_cy + 24);

        self.icons.draw(
            hdc,
            IconKind::Prev,
            stage_cx - side_off,
            tr_cy,
            if wide_stage { 26 } else { 22 },
            if prev_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.text },
        );
        draw_aa_circle(
            hdc,
            stage_cx,
            tr_cy,
            play_rad,
            if play_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent },
        );
        let wave_playing_now = snap.is_playing && stage_shows_current;
        self.icons.draw(
            hdc,
            if wave_playing_now { IconKind::Pause } else { IconKind::Play },
            if wave_playing_now { stage_cx } else { stage_cx + 3 },
            tr_cy,
            if wide_stage { 31 } else { 26 },
            pal.black,
        );
        self.icons.draw(
            hdc,
            IconKind::Next,
            stage_cx + side_off,
            tr_cy,
            if wide_stage { 26 } else { 22 },
            if next_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.text },
        );
        self.hits.push(HitZone { rect: prev_r, action: Action::PlayerPrev, hand: true });
        self.hits.push(HitZone { rect: play_r, action: Action::PlayOrToggleWave, hand: true });
        self.hits.push(HitZone { rect: next_r, action: Action::PlayerNext, hand: true });

        // 6. Contextual Wave Caption + Official Reset Chip (`× Сбросить`) + Action Pills
        let cap_y = tr_cy + play_rad + (20.0 * scale.min(1.2)) as i32;
        let is_customized = self.wave_is_customized();
        let caption = if self.active_station == "user:onyourwave" {
            if self.wave_reshuffle {
                if !self.wave_display_title.is_empty() && self.wave_display_title != "Моя волна" {
                    self.wave_display_title.clone()
                } else {
                    "Встряхнуть Мою волну".to_string()
                }
            } else {
                self.wave_settings.summary_text()
            }
        } else if self.wave_reshuffle {
            "Волна встряхнута · свежий поток".to_string()
        } else if self.active_station.starts_with("artist:") {
            "Волна по артисту · адаптивный поток".to_string()
        } else if self.active_station.starts_with("track:") {
            "Волна по треку · адаптивный поток".to_string()
        } else {
            "Адаптивный поток · бесконечная волна".to_string()
        };
        if is_customized {
            let reset_w = 104;
            let cap_font = if wide_stage { self.gdi.font_h2 } else { self.gdi.font_nav_bold };
            let cap_text_w = ((caption.chars().count() as i32) * if wide_stage { 10 } else { 8 })
                .clamp(140, (stage_w - reset_w - 42).max(140));
            let total_cap_w = cap_text_w + 10 + reset_w;
            let cap_l = stage_cx - total_cap_w / 2;
            draw_text(
                hdc,
                &caption,
                RECT::new(cap_l, cap_y, cap_l + cap_text_w, cap_y + 28),
                cap_font,
                pal.text,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let reset_r = RECT::new(cap_l + cap_text_w + 10, cap_y + 1, cap_l + cap_text_w + 10 + reset_w, cap_y + 27);
            let hov_res = reset_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                reset_r,
                13,
                if pal.is_light {
                    if hov_res { pal.card_hov } else { pal.card }
                } else if hov_res {
                    rgb(54, 54, 62)
                } else {
                    rgb(32, 32, 38)
                },
                Some(if hov_res { pal.accent } else { pal.border }),
            );
            draw_text(
                hdc,
                "× Сбросить",
                reset_r,
                self.gdi.font_small,
                if hov_res { pal.accent } else { pal.muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone {
                rect: reset_r,
                action: Action::ResetToMyWave,
                hand: true,
            });
        } else {
            draw_text(
                hdc,
                &caption,
                RECT::new(stage_l + 16, cap_y, stage_r - 16, cap_y + 28),
                if wide_stage { self.gdi.font_h2 } else { self.gdi.font_nav_bold },
                pal.text,
                DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }

        let pills_y = cap_y + if wide_stage { 40 } else { 34 };
        let eq_lbl = if self.config.reverb_enabled {
            "EQ · REV"
        } else if (self.config.playback_speed - 1.0).abs() > 0.02 {
            "EQ · SPD"
        } else {
            "EQ"
        };
        let eq_on = self.eq_is_active()
            || self.config.reverb_enabled
            || (self.config.playback_speed - 1.0).abs() > 0.02;
        let pill_defs: [(IconKind, &str, bool, Action); 5] = [
            (IconKind::Settings, "Настроить", self.wave_settings.is_custom(), Action::OpenWaveSettings),
            (IconKind::Sparkles, "Встряхнуть", self.wave_reshuffle, Action::ShakeWave),
            (IconKind::Queue, "Очередь", self.right_drawer == RightDrawer::Queue, Action::PlayerToggleQueue),
            (IconKind::Lyrics, "Текст", self.right_drawer == RightDrawer::Lyrics, Action::PlayerToggleLyrics),
            (IconKind::Eq, eq_lbl, eq_on, Action::OpenEqModal),
        ];
        let compact_pills = stage_w < 540;
        let pill_h_act = if wide_stage { 42 } else if compact_pills { 34 } else { 36 };
        let eq_pw = if eq_lbl.len() > 2 {
            if compact_pills { 86 } else { 108 }
        } else if wide_stage {
            82
        } else if compact_pills {
            58
        } else {
            68
        };
        let pill_gap = if compact_pills { 6 } else { 10 };
        let pill_widths = if wide_stage {
            [134, 138, 122, 108, eq_pw]
        } else if compact_pills {
            [98, 104, 88, 76, eq_pw]
        } else {
            [114, 118, 104, 90, eq_pw]
        };
        let total_pills_w: i32 = pill_widths.iter().sum::<i32>() + pill_gap * 4;
        let mut px = stage_cx - total_pills_w / 2;
        for (i, (ik, lbl, active, act)) in pill_defs.into_iter().enumerate() {
            let pw = pill_widths[i];
            let r = RECT::new(px, pills_y, px + pw, pills_y + pill_h_act);
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                pill_h_act / 2,
                if active {
                    pal.accent
                } else if pal.is_light {
                    if hov { pal.card_hov } else { pal.card }
                } else if hov {
                    rgb(44, 44, 48)
                } else {
                    rgb(24, 24, 26)
                },
                Some(if active { pal.accent } else if pal.is_light { pal.border } else { rgb(42, 42, 46) }),
            );
            self.icons.draw(
                hdc,
                ik,
                r.left + if compact_pills { 15 } else { 19 },
                r.top + pill_h_act / 2,
                if wide_stage { 17 } else if compact_pills { 13 } else { 15 },
                if active { pal.black } else if ik == IconKind::Sparkles { if pal.is_light { rgb(172, 118, 0) } else { pal.accent } } else { wave_fg },
            );
            draw_text(
                hdc,
                lbl,
                RECT::new(r.left + if compact_pills { 27 } else { 34 }, r.top, r.right - 6, r.bottom),
                if wide_stage { self.gdi.font_nav } else if compact_pills { self.gdi.font_small } else { self.gdi.font_regular },
                if active { pal.black } else { wave_fg },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: r, action: act, hand: true });
            px += pw + pill_gap;
        }

        // 7. Official-Style Floating Top Volume Slider Popover above [🔊] button on "Моя волна"!
        if self.wave_vol_open {
            let pop_w = 56;
            let pop_h = 216;
            let pop_l = vol_cx - pop_w / 2;
            let pop_b = vol_r_btn.top - 10;
            let pop_t = (pop_b - pop_h).max(12);
            let pop_r = RECT::new(pop_l, pop_t, pop_l + pop_w, pop_b);
            self.wave_vol_popover_rect = pop_r;

            draw_round_rect(hdc, pop_r, 20, rgb(24, 24, 28), Some(rgb(56, 56, 64)));
            self.hits.push(HitZone { rect: pop_r, action: Action::NoOp, hand: false });

            let pct = (self.config.volume.clamp(0.0, 1.0) * 100.0).round() as i32;
            draw_text(
                hdc,
                &format!("{pct}%"),
                RECT::new(pop_r.left, pop_r.top + 8, pop_r.right, pop_r.top + 24),
                self.gdi.font_tiny,
                pal.accent,
                DT_CENTER | DT_SINGLELINE,
            );

            let tr_top = pop_r.top + 32;
            let tr_bot = pop_r.bottom - 56;
            let tr_h = (tr_bot - tr_top).max(40);
            self.wave_vol_track_rect = RECT::new(pop_r.left + 6, tr_top - 8, pop_r.right - 6, tr_bot + 8);

            draw_round_rect(hdc, RECT::new(vol_cx - 3, tr_top, vol_cx + 3, tr_bot), 3, rgb(54, 54, 62), None);
            let vol = self.config.volume.clamp(0.0, 1.0);
            let knob_y = tr_bot - (vol * tr_h as f32) as i32;
            if knob_y < tr_bot {
                draw_round_rect(hdc, RECT::new(vol_cx - 3, knob_y, vol_cx + 3, tr_bot), 3, pal.accent, None);
            }
            draw_aa_circle(hdc, vol_cx, knob_y, 8, pal.accent);
            draw_aa_circle(hdc, vol_cx, knob_y, 3, pal.black);

            // Mute button inside popover bottom + Audio Device Picker button
            let mute_r = RECT::new(pop_r.left + 8, pop_r.bottom - 48, pop_r.right - 8, pop_r.bottom - 26);
            draw_round_rect(
                hdc,
                mute_r,
                8,
                if mute_r.contains(self.mouse_x, self.mouse_y) { rgb(48, 48, 56) } else { rgb(34, 34, 40) },
                None,
            );
            draw_text(
                hdc,
                if self.muted || vol <= 0.01 { "Вкл" } else { "Mute" },
                mute_r,
                self.gdi.font_tiny,
                C_TEXT,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: mute_r, action: Action::PlayerToggleMute, hand: true });

            let dev_r = RECT::new(pop_r.left + 8, pop_r.bottom - 23, pop_r.right - 8, pop_r.bottom - 5);
            draw_round_rect(
                hdc,
                dev_r,
                7,
                if dev_r.contains(self.mouse_x, self.mouse_y) { rgb(48, 48, 56) } else { rgb(30, 30, 36) },
                None,
            );
            draw_text(hdc, "Вывод", dev_r, self.gdi.font_tiny, pal.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone {
                rect: dev_r,
                action: Action::OpenAudioDevicePicker(pop_r.right + 8, pop_r.top),
                hand: true,
            });
        } else {
            self.wave_vol_popover_rect = RECT::default();
            self.wave_vol_track_rect = RECT::default();
        }
    }

    // =========================================================================
    // View 1B: Official 2026 "Для вас и Тренды" (1:1 with official_ym_trends.png!)
    // =========================================================================

    fn paint_trends_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(320);

        let mut cy = 28 - self.scroll_y;
        let start_y = cy;

        // Heading
        if cy + 44 >= 8 && cy <= y_end {
            draw_text(
                hdc,
                "Для вас и Тренды",
                RECT::new(lx, cy, rx, cy + 44),
                self.gdi.font_hero,
                pal.text,
                DT_LEFT | DT_SINGLELINE,
            );
        }
        cy += 52;

        // Top Chips with Real Overlapped Double Circular Mini-Covers ("Для вас" & "Тренды")!
        if cy + 48 >= 8 && cy <= y_end {
            let c1 = RECT::new(lx, cy, lx + 236, cy + 48);
            draw_round_rect(hdc, c1, 24, pal.card_hov, None);
            // Draw 2 overlapped circular mini-covers from liked tracks
            for (idx, tr) in self.liked_tracks.iter().take(2).enumerate() {
                let cx0 = c1.left + 10 + idx as i32 * 18;
                if let Some(url) = tr.cover_url("100x100") {
                    let key = ImgKey { url: url.clone(), size: 32, circle: true };
                    if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                        alpha_blit(hdc, cx0, c1.top + 8, 32, 32, bmp, 32, 32, 255);
                    } else {
                        draw_aa_circle(hdc, cx0 + 16, c1.top + 24, 15, pal.accent);
                        if !self.img_inflight.contains(&key) {
                            imgs_to_fetch.push((url, 32, true));
                        }
                    }
                }
            }
            if self.liked_tracks.is_empty() {
                draw_aa_circle(hdc, c1.left + 26, c1.top + 24, 15, pal.accent);
                self.icons.draw(hdc, IconKind::Starburst, c1.left + 26, c1.top + 24, 15, pal.black);
            }
            draw_text(hdc, "Для вас", RECT::new(c1.left + 68, c1.top + 6, c1.right - 12, c1.top + 24), self.gdi.font_bold, pal.text, DT_LEFT | DT_SINGLELINE);
            let sub1 = self.liked_tracks.iter().take(2).map(|t| t.artists.as_str()).collect::<Vec<_>>().join(", ");
            draw_text(
                hdc,
                if sub1.is_empty() { "Персональные подборки" } else { &sub1 },
                RECT::new(c1.left + 68, c1.top + 24, c1.right - 12, c1.bottom - 6),
                self.gdi.font_tiny,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            let c2 = RECT::new(c1.right + 12, cy, c1.right + 248, cy + 48);
            let hov2 = c2.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, c2, 24, if hov2 { pal.card_hov } else { pal.card }, None);
            for (idx, ce) in self.home_feed.chart_preview.iter().take(2).enumerate() {
                let cx0 = c2.left + 10 + idx as i32 * 18;
                if let Some(url) = ce.track.cover_url("100x100") {
                    let key = ImgKey { url: url.clone(), size: 32, circle: true };
                    if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                        alpha_blit(hdc, cx0, c2.top + 8, 32, 32, bmp, 32, 32, 255);
                    } else {
                        draw_aa_circle(hdc, cx0 + 16, c2.top + 24, 15, rgb(238, 92, 42));
                        if !self.img_inflight.contains(&key) {
                            imgs_to_fetch.push((url, 32, true));
                        }
                    }
                }
            }
            if self.home_feed.chart_preview.is_empty() {
                draw_aa_circle(hdc, c2.left + 26, c2.top + 24, 15, rgb(238, 92, 42));
                self.icons.draw(hdc, IconKind::Chart, c2.left + 26, c2.top + 24, 14, C_TEXT);
            }
            draw_text(hdc, "Тренды", RECT::new(c2.left + 68, c2.top + 6, c2.right - 12, c2.top + 24), self.gdi.font_bold, pal.text, DT_LEFT | DT_SINGLELINE);
            let sub2 = self.home_feed.chart_preview.iter().take(2).map(|e| e.track.artists.as_str()).collect::<Vec<_>>().join(", ");
            draw_text(
                hdc,
                if sub2.is_empty() { "Топ-100 прямо сейчас" } else { &sub2 },
                RECT::new(c2.left + 68, c2.top + 24, c2.right - 12, c2.bottom - 6),
                self.gdi.font_tiny,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.hits.push(HitZone { rect: c2, action: Action::OpenChart, hand: true });
        }
        cy += 66;

        // --- Two Signature Side-by-Side Wide Horizontal Cards: "Мне нравится >" & "История >" ---
        let half_gap = 14;
        let card_half_w = (content_w - half_gap) / 2;
        let wide_h = 84;
        if cy + wide_h >= 8 && cy <= y_end {
            // Left: Мне нравится > (with sculpted 3D heart tile + stacked double-cover preview!)
            let lk = RECT::new(lx, cy, lx + card_half_w, cy + wide_h);
            let hov_l = lk.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, lk, 16, if hov_l { pal.card_hov } else { pal.card }, if pal.is_light { Some(pal.border) } else { None });
            alpha_blit(hdc, lk.left + 12, lk.top + 12, 60, 60, self.gdi.likes_tile_bmp, 128, 128, 255);
            draw_text(hdc, "Мне нравится  ›", RECT::new(lk.left + 86, lk.top + 16, lk.right - 78, lk.top + 44), self.gdi.font_h1, pal.text, DT_LEFT | DT_SINGLELINE);
            draw_text(hdc, &format!("{} треков", self.liked_ids.len()), RECT::new(lk.left + 86, lk.top + 46, lk.right - 78, lk.top + 66), self.gdi.font_small, pal.muted, DT_LEFT | DT_SINGLELINE);
            if let Some(url2) = self.liked_tracks.get(1).and_then(|t| t.cover_url("100x100")) {
                let key2 = ImgKey { url: url2.clone(), size: 44, circle: false };
                if let Some(&(bmp2, _)) = self.img_cache.get(&key2) {
                    alpha_blit(hdc, lk.right - 58, lk.top + 12, 44, 44, bmp2, 44, 44, 150);
                } else if !self.img_inflight.contains(&key2) {
                    imgs_to_fetch.push((url2, 44, false));
                }
            }
            if let Some(url) = self.liked_tracks.first().and_then(|t| t.cover_url("100x100")) {
                let key = ImgKey { url: url.clone(), size: 48, circle: false };
                if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                    alpha_blit(hdc, lk.right - 66, lk.top + 22, 48, 48, bmp, 48, 48, 255);
                } else if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 48, false));
                }
            }
            self.hits.push(HitZone { rect: lk, action: Action::NavLikes, hand: true });

            // Right: История > (with stacked double-cover preview!)
            let hi = RECT::new(lk.right + half_gap, cy, rx, cy + wide_h);
            let hov_h = hi.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, hi, 16, if hov_h { pal.card_hov } else { pal.card }, if pal.is_light { Some(pal.border) } else { None });
            draw_round_rect(hdc, RECT::new(hi.left + 12, hi.top + 12, hi.left + 72, hi.top + 72), 12, pal.hover, None);
            self.icons.draw(hdc, IconKind::History, hi.left + 42, hi.top + 42, 26, pal.text);
            draw_text(hdc, "История  ›", RECT::new(hi.left + 86, hi.top + 16, hi.right - 78, hi.top + 44), self.gdi.font_h1, pal.text, DT_LEFT | DT_SINGLELINE);
            let h_sub = self.config.history.iter().take(3).map(|t| t.artists.as_str()).collect::<Vec<_>>().join(", ");
            draw_text(
                hdc,
                if h_sub.is_empty() { "Недавно прослушанные треки" } else { &h_sub },
                RECT::new(hi.left + 86, hi.top + 46, hi.right - 78, hi.top + 66),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if let Some(url2) = self.config.history.get(1).and_then(|t| crate::models::format_cover_url(t.cover_uri.as_deref(), "100x100")) {
                let key2 = ImgKey { url: url2.clone(), size: 44, circle: false };
                if let Some(&(bmp2, _)) = self.img_cache.get(&key2) {
                    alpha_blit(hdc, hi.right - 58, hi.top + 12, 44, 44, bmp2, 44, 44, 150);
                } else if !self.img_inflight.contains(&key2) {
                    imgs_to_fetch.push((url2, 44, false));
                }
            }
            if let Some(url) = self.config.history.first().and_then(|t| crate::models::format_cover_url(t.cover_uri.as_deref(), "100x100")) {
                let key = ImgKey { url: url.clone(), size: 48, circle: false };
                if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                    alpha_blit(hdc, hi.right - 66, hi.top + 22, 48, 48, bmp, 48, 48, 255);
                } else if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 48, false));
                }
            }
            self.hits.push(HitZone {
                rect: hi,
                action: Action::SetCollectionTab(CollectionTab::History),
                hand: true,
            });
        }
        cy += wide_h + 28;

        // --- "Свели в AI-сет" (Silky Organic Wave Gradient Banners — 1:1 with official_ym_trends.png!) ---
        if cy + 26 >= 8 && cy <= y_end {
            draw_text(hdc, "Свели в AI-сет", RECT::new(lx, cy, rx, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
        }
        cy += 34;

        if cy + 32 >= 8 && cy <= y_end {
            let mut tx = lx;
            for (idx, lbl) in ["топ", "по жанру", "под настроение", "под занятие"].into_iter().enumerate() {
                let tw = (lbl.chars().count() as i32) * 8 + 26;
                let r = RECT::new(tx, cy, tx + tw, cy + 30);
                let act = self.ai_set_tab == idx as u8;
                let hov = r.contains(self.mouse_x, self.mouse_y);
                if act {
                    draw_round_rect(hdc, r, 15, pal.card_hov, None);
                } else if hov {
                    draw_round_rect(hdc, r, 15, pal.hover, None);
                }
                draw_text(hdc, lbl, r, self.gdi.font_bold, if act { pal.text } else { pal.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: r, action: Action::SetAiSetTab(idx as u8), hand: true });
                tx += tw + 6;
            }
        }
        cy += 42;

        // 3 Wide Silky Wave Gradient Set Banners
        let sets: &[(&str, &str, &str, usize)] = match self.ai_set_tab {
            1 => &[
                ("genre:rusrap", "сет по жанру", "Русский рэп", 1),
                ("genre:electronics", "сет по жанру", "Электроника", 0),
                ("genre:rock", "сет по жанру", "Рок", 3),
            ],
            2 => &[
                ("mood:energetic", "сет под настроение", "Энергичное", 1),
                ("mood:calm", "сет под настроение", "Спокойное", 0),
                ("mood:sad", "сет под настроение", "Грустное", 3),
            ],
            3 => &[
                ("activity:run", "сет под занятие", "Бег", 0),
                ("activity:road-trip", "сет под занятие", "В дороге", 2),
                ("activity:work", "сет под занятие", "Работаю", 3),
            ],
            _ => &[
                ("activity:run", "сет под занятие", "Бег", 0),
                ("mood:energetic", "сет под настроение", "Энергичное", 1),
                ("activity:road-trip", "сет под занятие", "В дороге", 2),
            ],
        };
        let b_gap = 12;
        let b_w = (content_w - b_gap * 2) / 3;
        let b_h = 74;
        if cy + b_h >= 8 && cy <= y_end {
            for (i, &(sid, kind_s, title_s, bmp_idx)) in sets.iter().enumerate() {
                let bx = lx + (i as i32) * (b_w + b_gap);
                let r = RECT::new(bx, cy, bx + b_w, cy + b_h);
                let hov = r.contains(self.mouse_x, self.mouse_y);
                alpha_blit(hdc, r.left, r.top, b_w, b_h, self.gdi.aiset_bmps[bmp_idx], 320, 74, if hov { 255 } else { 236 });
                draw_text(hdc, kind_s, RECT::new(r.left + 10, r.top + 13, r.right - 10, r.top + 29), self.gdi.font_tiny, rgb(242, 242, 250), DT_CENTER | DT_SINGLELINE);
                draw_text(hdc, &format!("▶  {title_s}"), RECT::new(r.left + 10, r.top + 31, r.right - 10, r.bottom - 10), self.gdi.font_h2, C_TEXT, DT_CENTER | DT_SINGLELINE);
                self.hits.push(HitZone {
                    rect: r,
                    action: Action::StartStationWave(sid.to_string(), title_s.to_string()),
                    hand: true,
                });
            }
        }
        cy += b_h + 28;

        // --- "Собираем для вас" ---
        let pps = self.home_feed.personal_playlists.clone();
        if !pps.is_empty() {
            if cy + 24 >= 8 && cy <= y_end {
                draw_text(hdc, "Собираем для вас", RECT::new(lx, cy, rx, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
            }
            cy += 34;
            let card_w = 148;
            let card_h = 204;
            let gap = 14;
            let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
            if cy + card_h >= 8 && cy <= y_end {
                for (i, card) in pps.iter().take(max_cols).enumerate() {
                    let cx = lx + (i as i32) * (card_w + gap);
                    self.paint_artwork_card(
                        hdc,
                        RECT::new(cx, cy, cx + card_w, cy + card_h),
                        card.cover_url("200x200"),
                        false,
                        &card.title,
                        &card.subtitle,
                        Action::OpenPlaylist(card.uid, card.kind, card.title.clone()),
                        Some(Action::PlayPlaylistImmediate(card.uid, card.kind, card.title.clone())),
                        imgs_to_fetch,
                    );
                }
            }
            cy += card_h + 28;
        }

        // --- "Новые релизы >" ---
        let releases = self.home_feed.new_releases.clone();
        if !releases.is_empty() {
            if cy + 24 >= 8 && cy <= y_end {
                draw_text(hdc, "Новые релизы  ›", RECT::new(lx, cy, rx, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
            }
            cy += 34;
            let card_w = 148;
            let card_h = 204;
            let gap = 14;
            let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
            if cy + card_h >= 8 && cy <= y_end {
                for (i, alb) in releases.iter().take(max_cols).enumerate() {
                    let cx = lx + (i as i32) * (card_w + gap);
                    self.paint_artwork_card(
                        hdc,
                        RECT::new(cx, cy, cx + card_w, cy + card_h),
                        alb.cover_url("200x200"),
                        false,
                        &alb.title,
                        &alb.artist,
                        Action::OpenAlbum(alb.id.clone(), alb.title.clone()),
                        Some(Action::PlayAlbumImmediate(alb.id.clone(), alb.title.clone())),
                        imgs_to_fetch,
                    );
                }
            }
            cy += card_h + 28;
        }

        // --- "Чарт Яндекс Музыки >" ---
        let chart_prev = self.home_feed.chart_preview.clone();
        if !chart_prev.is_empty() {
            if cy + 26 >= 8 && cy <= y_end {
                draw_text(hdc, "Чарт Яндекс Музыки  ›", RECT::new(lx, cy, rx - 140, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
                let all_r = RECT::new(rx - 126, cy, rx, cy + 26);
                draw_text(hdc, "Смотреть всё →", all_r, self.gdi.font_small, if all_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.muted }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: all_r, action: Action::OpenChart, hand: true });
            }
            cy += 34;
            let chart_queue: Vec<Track> = chart_prev.iter().map(|e| e.track.clone()).collect();
            for (idx, entry) in chart_prev.iter().take(8).enumerate() {
                if cy + ROW_H >= 8 && cy <= y_end {
                    self.paint_track_row(
                        hdc,
                        RECT::new(lx, cy, rx, cy + ROW_H - 4),
                        &entry.track,
                        Some((entry.position, entry.progress.as_str())),
                        None,
                        Action::PlayTrackDirect(entry.track.clone(), chart_queue.clone(), idx),
                        imgs_to_fetch,
                    );
                }
                cy += ROW_H;
            }
        }

        let total_h = (cy - start_y) + 40;
        self.max_scroll_y = (total_h - y_end).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, 16, y_end - 12, total_h, y_end);
    }

    // =========================================================================
    // View 1B: Official Yandex Music "Потоки" (Stations Showcase)
    // =========================================================================

    fn paint_stations_view(&mut self, hdc: HDC, x0: i32, x1: i32, y_end: i32) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(320);

        let mut cy = 20 - self.scroll_y;
        let start_y = cy;

        if cy + 36 >= 0 && cy <= y_end {
            if !self.nav_stack.is_empty() || !self.nav_forward.is_empty() {
                self.paint_nav_arrows(hdc, lx, cy + 2);
                draw_text(
                    hdc,
                    "Потоки и настроение",
                    RECT::new(lx + 78, cy, rx, cy + 44),
                    self.gdi.font_hero,
                    pal.text,
                    DT_LEFT | DT_SINGLELINE,
                );
            } else {
                draw_text(
                    hdc,
                    "Потоки и настроение",
                    RECT::new(lx, cy, rx, cy + 44),
                    self.gdi.font_hero,
                    pal.text,
                    DT_LEFT | DT_SINGLELINE,
                );
            }
        }
        cy += 48;
        if cy + 22 >= 0 && cy <= y_end {
            draw_text(
                hdc,
                "Официальные радиостанции Яндекс Музыки — бесконечные потоки под любое занятие и жанр",
                RECT::new(lx, cy, rx, cy + 22),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
        cy += 34;

        let stations = self.stations.clone();
        if stations.is_empty() {
            draw_text(
                hdc,
                if self.stations_loading {
                    "Загружаем каталог потоков..."
                } else {
                    "Потоки пока не загружены"
                },
                RECT::new(lx, cy + 30, rx, cy + 60),
                self.gdi.font_regular,
                pal.muted,
                DT_CENTER | DT_SINGLELINE,
            );
            cy += 80;
        } else {
            let groups = ["Настроения", "Занятия", "Жанры", "Эпохи"];
            let gap = 12;
            let cols = (content_w / 172).clamp(2, 5);
            let card_w = (content_w - gap * (cols - 1)) / cols;
            let card_h = 80;

            for grp in groups {
                let items: Vec<&StationSummary> =
                    stations.iter().filter(|s| s.group == grp).collect();
                if items.is_empty() {
                    continue;
                }
                if cy + 26 >= 0 && cy <= y_end {
                    draw_text(
                        hdc,
                        grp,
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        pal.text,
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;

                for (i, st) in items.iter().enumerate() {
                    let col = (i as i32) % cols;
                    let row = (i as i32) / cols;
                    let cx = lx + col * (card_w + gap);
                    let ry = cy + row * (card_h + gap);
                    if ry + card_h >= 0 && ry <= y_end {
                        let r = RECT::new(cx, ry, cx + card_w, ry + card_h);
                        let hov = r.contains(self.mouse_x, self.mouse_y);
                        let active = self.active_station == st.id;
                        let (sr, sg, sb) = st.bg_color;
                        // Slightly soften very bright colors on dark, keep vivid!
                        let fill = if hov {
                            rgb(sr.saturating_add(16), sg.saturating_add(16), sb.saturating_add(16))
                        } else {
                            rgb(
                                ((sr as u16 * 82) / 100) as u8,
                                ((sg as u16 * 82) / 100) as u8,
                                ((sb as u16 * 82) / 100) as u8,
                            )
                        };
                        draw_round_rect(
                            hdc,
                            r,
                            14,
                            fill,
                            if active { Some(pal.accent) } else { None },
                        );
                        // Soft decorative orb right side
                        draw_aa_circle(
                            hdc,
                            r.right - 22,
                            r.bottom - 20,
                            15,
                            if hov || active { pal.accent } else { rgb(sr.saturating_add(34), sg.saturating_add(34), sb.saturating_add(34)) },
                        );
                        self.icons.draw(
                            hdc,
                            if hov || active { IconKind::Play } else { IconKind::Radio },
                            r.right - 21,
                            r.bottom - 20,
                            12,
                            if hov || active { pal.black } else { C_TEXT },
                        );
                        let lum = (sr as u32 * 299 + sg as u32 * 587 + sb as u32 * 114) / 1000;
                        let txt_col = if lum > 195 { C_BLACK } else { C_TEXT };
                        draw_text(
                            hdc,
                            &st.name,
                            RECT::new(r.left + 14, r.top + 12, r.right - 44, r.bottom - 12),
                            self.gdi.font_bold,
                            txt_col,
                            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
                        );
                        self.hits.push(HitZone {
                            rect: r,
                            action: Action::StartStationWave(st.id.clone(), st.name.clone()),
                            hand: true,
                        });
                    }
                }
                let rows = ((items.len() as i32) + cols - 1) / cols;
                cy += rows * (card_h + gap) + 18;
            }
        }

        let total_h = (cy - start_y) + 40;
        self.max_scroll_y = (total_h - y_end).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, 8, y_end - 8, total_h, y_end);
    }

    // =========================================================================
    // View 2: Official Collection Hub ("Коллекция")
    // =========================================================================

    fn paint_collection_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(320);

        let mut cy = 28 - self.scroll_y;
        let start_y = cy;

        if cy + 44 >= 8 && cy <= y_end {
            draw_text(
                hdc,
                "Коллекция",
                RECT::new(lx, cy, rx, cy + 44),
                self.gdi.font_hero,
                pal.text,
                DT_LEFT | DT_SINGLELINE,
            );
        }
        cy += 42;
        if cy + 20 >= 8 && cy <= y_end {
            draw_text(
                hdc,
                "У вашей музыки есть",
                RECT::new(lx, cy, lx + 148, cy + 20),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                "цвет",
                RECT::new(lx + 142, cy, lx + 196, cy + 20),
                self.gdi.font_bold,
                pal.green,
                DT_LEFT | DT_SINGLELINE,
            );
        }
        cy += 32;

        // --- Official 2026 "Мне нравится ›" Header + 2-Column 8-Track Grid! ---
        let lk_hdr = RECT::new(lx, cy, rx, cy + 54);
        if lk_hdr.bottom >= 8 && lk_hdr.top <= y_end {
            alpha_blit(hdc, lx, cy, 52, 52, self.gdi.likes_tile_bmp, 128, 128, 255);
            let hov_h = lk_hdr.contains(self.mouse_x, self.mouse_y);
            draw_text(
                hdc,
                "Мне нравится  ›",
                RECT::new(lx + 66, cy + 4, rx - 80, cy + 32),
                self.gdi.font_h1,
                if hov_h { pal.accent } else { pal.text },
                DT_LEFT | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                &format!("{} треков · {}", self.liked_ids.len(), format_total_duration(&self.liked_tracks)),
                RECT::new(lx + 66, cy + 32, rx - 80, cy + 50),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE,
            );
            let fab_cx = rx - 22;
            let fab_cy = cy + 26;
            let fab_r = RECT::new(fab_cx - 20, fab_cy - 20, fab_cx + 20, fab_cy + 20);
            draw_aa_circle(hdc, fab_cx, fab_cy, 20, if fab_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent });
            self.icons.draw(hdc, IconKind::Play, fab_cx + 2, fab_cy, 15, pal.black);
            self.hits.push(HitZone { rect: lk_hdr, action: Action::NavLikes, hand: true });
            self.hits.push(HitZone { rect: fab_r, action: Action::PlayLikesAll, hand: true });
        }
        cy += 64;

        // 2-Column Compact Track Grid (4 left + 4 right — 1:1 with official_ym_collection.png!)
        let likes_preview: Vec<Track> = self.liked_tracks.iter().take(8).cloned().collect();
        if !likes_preview.is_empty() {
            let col_gap = 20;
            let col_w = (content_w - col_gap) / 2;
            let row_h = 52;
            let rows_per_col = 4usize;
            for (i, tr) in likes_preview.iter().enumerate() {
                let col = (i / rows_per_col) as i32;
                let row = (i % rows_per_col) as i32;
                let rx0 = lx + col * (col_w + col_gap);
                let ry0 = cy + row * row_h;
                let r = RECT::new(rx0, ry0, rx0 + col_w, ry0 + row_h - 4);
                if r.bottom >= 8 && r.top <= y_end {
                    let is_cur = self.current_track.as_ref().map(|c| c.id == tr.id).unwrap_or(false);
                    let hov = r.contains(self.mouse_x, self.mouse_y);
                    if is_cur {
                        draw_round_rect(hdc, r, 10, pal.active_row, None);
                    } else if hov {
                        draw_round_rect(hdc, r, 10, pal.hover, None);
                    }
                    let cov = RECT::new(r.left + 4, r.top + 4, r.left + 44, r.top + 44);
                    if let Some(url) = tr.cover_url("100x100") {
                        let key = ImgKey { url: url.clone(), size: 40, circle: false };
                        if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                            alpha_blit(hdc, cov.left, cov.top, 40, 40, bmp, 40, 40, 255);
                        } else {
                            draw_round_rect(hdc, cov, 7, pal.card, None);
                            if !self.img_inflight.contains(&key) {
                                imgs_to_fetch.push((url, 40, false));
                            }
                        }
                    } else {
                        draw_round_rect(hdc, cov, 7, pal.card, None);
                    }
                    if hov {
                        self.icons.draw_black_veil(hdc, cov, 120);
                        self.icons.draw(hdc, IconKind::Play, cov.left + 20, cov.top + 20, 14, C_TEXT);
                    }
                    let dur_r = RECT::new(r.right - 46, r.top, r.right - 6, r.bottom);
                    let lk_r = RECT::new(dur_r.left - 28, r.top + 10, dur_r.left - 2, r.bottom - 10);
                    draw_text(
                        hdc,
                        &tr.title,
                        RECT::new(cov.right + 10, r.top + 5, lk_r.left - 6, r.top + 24),
                        self.gdi.font_bold,
                        if is_cur { pal.accent } else { pal.text },
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    draw_text(
                        hdc,
                        &tr.artists,
                        RECT::new(cov.right + 10, r.top + 25, lk_r.left - 6, r.bottom - 4),
                        self.gdi.font_small,
                        pal.muted,
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    self.icons.draw(
                        hdc,
                        IconKind::HeartFilled,
                        lk_r.left + 13,
                        r.top + 24,
                        14,
                        if lk_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.muted },
                    );
                    draw_text(
                        hdc,
                        &tr.format_duration(),
                        dur_r,
                        self.gdi.font_small,
                        pal.muted,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                    );
                    self.hits.push(HitZone {
                        rect: r,
                        action: Action::PlayTrackDirect(tr.clone(), self.liked_tracks.clone(), i),
                        hand: true,
                    });
                    self.hits.push(HitZone {
                        rect: lk_r,
                        action: Action::ToggleLikeTrack(tr.clone()),
                        hand: true,
                    });
                }
            }
            let used_rows = likes_preview.len().min(rows_per_col) as i32;
            cy += used_rows * row_h + 24;
        }

        // Collection Sub-Tabs (Плейлисты, Альбомы, Исполнители, Скачанные, История)
        let tabs: [(CollectionTab, String); 5] = [
            (
                CollectionTab::Playlists,
                format!(
                    "Плейлисты ({})",
                    self.playlists.len() + self.config.custom_playlists.len()
                ),
            ),
            (CollectionTab::Albums, format!("Альбомы ({})", self.liked_albums.len())),
            (CollectionTab::Artists, format!("Исполнители ({})", self.liked_artists.len())),
            (CollectionTab::Downloaded, format!("Скачанные ({})", self.downloaded_ids.len())),
            (CollectionTab::History, format!("История ({})", self.config.history.len())),
        ];
        if cy + 36 >= 0 && cy <= y_end {
            let mut tx = lx;
            for (tab, label) in &tabs {
                let active = self.collection_tab == *tab;
                let tw = (label.chars().count() as i32) * 8 + 24;
                if tx + tw > rx {
                    tx = lx;
                    cy += 40;
                }
                let r = RECT::new(tx, cy, tx + tw, cy + 34);
                let hov = r.contains(self.mouse_x, self.mouse_y);
                draw_round_rect(
                    hdc,
                    r,
                    17,
                    if active { pal.accent } else if hov { pal.card_hov } else { pal.card },
                    if !active && pal.is_light { Some(pal.border) } else { None },
                );
                draw_text(
                    hdc,
                    label,
                    r,
                    self.gdi.font_bold,
                    if active { pal.black } else { pal.text },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                self.hits.push(HitZone { rect: r, action: Action::SetCollectionTab(*tab), hand: true });
                tx += tw + 8;
            }
        }
        cy += 50;

        // Tab Body
        match self.collection_tab {
            CollectionTab::Playlists => {
                let card_w = 148;
                let card_h = 204;
                let gap = 14;
                let cols = ((content_w + gap) / (card_w + gap)).max(2);

                // Slot 0: "+ Новый плейлист" card
                let mut items_idx = 0i32;
                {
                    let r = RECT::new(lx, cy, lx + card_w, cy + card_h);
                    if r.bottom >= 0 && r.top <= y_end {
                        let hov = r.contains(self.mouse_x, self.mouse_y);
                        let acc_txt = if pal.is_light { rgb(172, 118, 0) } else { pal.accent };
                        draw_round_rect(hdc, r, 12, if hov { pal.card_hov } else { pal.card }, Some(pal.border));
                        let cov = RECT::new(r.left + 8, r.top + 8, r.right - 8, r.top + 8 + (card_w - 16));
                        draw_round_rect(hdc, cov, 10, if pal.is_light { pal.hover } else { rgb(22, 22, 28) }, Some(pal.border));
                        self.icons.draw(hdc, IconKind::Plus, cov.left + cov.width() / 2, cov.top + cov.height() / 2, 34, acc_txt);
                        draw_text(
                            hdc,
                            "Новый плейлист",
                            RECT::new(r.left + 10, cov.bottom + 8, r.right - 10, cov.bottom + 28),
                            self.gdi.font_bold,
                            acc_txt,
                            DT_LEFT | DT_SINGLELINE,
                        );
                        draw_text(
                            hdc,
                            "Создать подборку",
                            RECT::new(r.left + 10, cov.bottom + 28, r.right - 10, r.bottom - 6),
                            self.gdi.font_small,
                            pal.muted,
                            DT_LEFT | DT_SINGLELINE,
                        );
                        self.hits.push(HitZone { rect: r, action: Action::OpenCreatePlaylistModal, hand: true });
                    }
                    items_idx += 1;
                }

                // Slot 1: "Импорт плейлиста (.m3u8 / .json / .txt)" card
                {
                    let col = items_idx % cols;
                    let row = items_idx / cols;
                    let cx = lx + col * (card_w + gap);
                    let ry = cy + row * (card_h + gap);
                    let r = RECT::new(cx, ry, cx + card_w, ry + card_h);
                    if r.bottom >= 0 && r.top <= y_end {
                        let hov = r.contains(self.mouse_x, self.mouse_y);
                        draw_round_rect(hdc, r, 12, if hov { pal.card_hov } else { pal.card }, Some(pal.border));
                        let cov = RECT::new(r.left + 8, r.top + 8, r.right - 8, r.top + 8 + (card_w - 16));
                        draw_round_rect(hdc, cov, 10, if pal.is_light { pal.hover } else { rgb(22, 26, 30) }, Some(pal.border));
                        self.icons.draw(hdc, IconKind::Folder, cov.left + cov.width() / 2, cov.top + cov.height() / 2, 34, pal.green);
                        draw_text(
                            hdc,
                            "Импорт файла",
                            RECT::new(r.left + 10, cov.bottom + 8, r.right - 10, cov.bottom + 28),
                            self.gdi.font_bold,
                            pal.green,
                            DT_LEFT | DT_SINGLELINE,
                        );
                        draw_text(
                            hdc,
                            ".m3u8 / .json / .txt",
                            RECT::new(r.left + 10, cov.bottom + 28, r.right - 10, r.bottom - 6),
                            self.gdi.font_small,
                            pal.muted,
                            DT_LEFT | DT_SINGLELINE,
                        );
                        self.hits.push(HitZone { rect: r, action: Action::ImportPlaylistFile, hand: true });
                    }
                    items_idx += 1;
                }

                // Local / SoundCloud / YouTube / Top-Tracks playlists
                let locals = self.config.custom_playlists.clone();
                for lpl in locals {
                    let col = items_idx % cols;
                    let row = items_idx / cols;
                    let cx = lx + col * (card_w + gap);
                    let ry = cy + row * (card_h + gap);
                    if ry + card_h >= 0 && ry <= y_end {
                        let cov_url = lpl
                            .tracks
                            .first()
                            .and_then(|t| crate::models::format_cover_url(t.cover_uri.as_deref(), "200x200"));
                        let sub = format!("{} · {} треков", lpl.source, lpl.tracks.len());
                        let tracks_q: Vec<Track> = lpl.tracks.iter().cloned().map(Track::from).collect();
                        let play_act = tracks_q
                            .first()
                            .cloned()
                            .map(|first| Action::PlayTrackDirect(first, tracks_q, 0));
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, ry, cx + card_w, ry + card_h),
                            cov_url,
                            false,
                            &lpl.title,
                            &sub,
                            Action::OpenLocalPlaylist(lpl.id.clone()),
                            play_act,
                            imgs_to_fetch,
                        );
                    }
                    items_idx += 1;
                }

                let pls = self.playlists.clone();
                for pl in pls {
                    let col = items_idx % cols;
                    let row = items_idx / cols;
                    let cx = lx + col * (card_w + gap);
                    let ry = cy + row * (card_h + gap);
                    if ry + card_h >= 0 && ry <= y_end {
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, ry, cx + card_w, ry + card_h),
                            pl.cover_url("200x200"),
                            false,
                            &pl.title,
                            &format!("{} треков", pl.track_count),
                            Action::OpenPlaylist(pl.uid, pl.kind, pl.title.clone()),
                            Some(Action::PlayPlaylistImmediate(pl.uid, pl.kind, pl.title.clone())),
                            imgs_to_fetch,
                        );
                    }
                    items_idx += 1;
                }
                let rows = (items_idx + cols - 1) / cols;
                cy += rows * (card_h + gap);
            }
            CollectionTab::Albums => {
                let albs = self.liked_albums.clone();
                if albs.is_empty() {
                    draw_text(
                        hdc,
                        "Пока нет любимых альбомов — ставь ♥ на странице любого альбома",
                        RECT::new(lx, cy + 20, rx, cy + 50),
                        self.gdi.font_regular,
                        C_MUTED,
                        DT_CENTER | DT_SINGLELINE,
                    );
                    cy += 70;
                } else {
                    let card_w = 148;
                    let card_h = 204;
                    let gap = 14;
                    let cols = ((content_w + gap) / (card_w + gap)).max(2);
                    for (i, alb) in albs.iter().enumerate() {
                        let col = (i as i32) % cols;
                        let row = (i as i32) / cols;
                        let cx = lx + col * (card_w + gap);
                        let ry = cy + row * (card_h + gap);
                        if ry + card_h >= 0 && ry <= y_end {
                            let sub = match alb.year {
                                Some(yr) if !alb.artist.is_empty() => format!("{} · {yr}", alb.artist),
                                _ => alb.artist.clone(),
                            };
                            self.paint_artwork_card(
                                hdc,
                                RECT::new(cx, ry, cx + card_w, ry + card_h),
                                alb.cover_url("200x200"),
                                false,
                                &alb.title,
                                &sub,
                                Action::OpenAlbum(alb.id.clone(), alb.title.clone()),
                                Some(Action::PlayAlbumImmediate(alb.id.clone(), alb.title.clone())),
                                imgs_to_fetch,
                            );
                        }
                    }
                    let rows = ((albs.len() as i32) + cols - 1) / cols;
                    cy += rows * (card_h + gap);
                }
            }
            CollectionTab::Artists => {
                let arts = self.liked_artists.clone();
                if arts.is_empty() {
                    draw_text(
                        hdc,
                        "Пока нет любимых исполнителей",
                        RECT::new(lx, cy + 20, rx, cy + 50),
                        self.gdi.font_regular,
                        C_MUTED,
                        DT_CENTER | DT_SINGLELINE,
                    );
                    cy += 70;
                } else {
                    let card_w = 136;
                    let card_h = 180;
                    let gap = 14;
                    let cols = ((content_w + gap) / (card_w + gap)).max(2);
                    for (i, art) in arts.iter().enumerate() {
                        let col = (i as i32) % cols;
                        let row = (i as i32) / cols;
                        let cx = lx + col * (card_w + gap);
                        let ry = cy + row * (card_h + gap);
                        if ry + card_h >= 0 && ry <= y_end {
                            self.paint_artwork_card(
                                hdc,
                                RECT::new(cx, ry, cx + card_w, ry + card_h),
                                art.cover_url("200x200"),
                                true,
                                &art.name,
                                "Исполнитель",
                                Action::OpenArtist(art.id.clone(), art.name.clone()),
                                None,
                                imgs_to_fetch,
                            );
                        }
                    }
                    let rows = ((arts.len() as i32) + cols - 1) / cols;
                    cy += rows * (card_h + gap);
                }
            }
            CollectionTab::Downloaded => {
                let dls: Vec<Track> = self
                    .config
                    .downloaded_meta
                    .iter()
                    .filter(|t| self.downloaded_ids.contains(&t.id))
                    .cloned()
                    .map(Track::from)
                    .collect();
                if dls.is_empty() {
                    draw_text(
                        hdc,
                        "Скачанных треков пока нет — нажми ПКМ по треку → «Скачать офлайн» или кнопку «↓» в плейлисте",
                        RECT::new(lx, cy + 20, rx, cy + 56),
                        self.gdi.font_regular,
                        pal.muted,
                        DT_CENTER | DT_WORDBREAK,
                    );
                    cy += 76;
                } else {
                    for (idx, tr) in dls.iter().enumerate() {
                        if cy + ROW_H >= 0 && cy <= y_end {
                            self.paint_track_row(
                                hdc,
                                RECT::new(lx, cy, rx, cy + ROW_H - 4),
                                tr,
                                Some((idx + 1, "")),
                                None,
                                Action::PlayTrackDirect(tr.clone(), dls.clone(), idx),
                                imgs_to_fetch,
                            );
                        }
                        cy += ROW_H;
                    }
                }
            }
            CollectionTab::History => {
                let hist: Vec<Track> = self.config.history.iter().cloned().map(Track::from).collect();
                if hist.is_empty() {
                    draw_text(
                        hdc,
                        "История прослушивания пуста — включи любой трек",
                        RECT::new(lx, cy + 20, rx, cy + 50),
                        self.gdi.font_regular,
                        C_MUTED,
                        DT_CENTER | DT_SINGLELINE,
                    );
                    cy += 70;
                } else {
                    for (idx, tr) in hist.iter().enumerate() {
                        if cy + ROW_H >= 0 && cy <= y_end {
                            self.paint_track_row(
                                hdc,
                                RECT::new(lx, cy, rx, cy + ROW_H - 4),
                                tr,
                                Some((idx + 1, "")),
                                None,
                                Action::PlayTrackDirect(tr.clone(), hist.clone(), idx),
                                imgs_to_fetch,
                            );
                        }
                        cy += ROW_H;
                    }
                }
            }
        }

        let total_h = (cy - start_y) + 40;
        self.max_scroll_y = (total_h - y_end).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, 8, y_end - 8, total_h, y_end);
    }

    // =========================================================================
    // View 3: Search ("Поиск") with Autocomplete & Recent Searches
    // =========================================================================

    fn paint_search_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(320);

        // Official 2026 Full-Width Pill Search Bar (radius = 23px, crisp white/light border!)
        let box_r = RECT::new(lx, 24, rx, 70);
        let cur_txt = get_edit_text(self.edit_search);
        let focused = unsafe { GetFocus() == self.edit_search };
        draw_round_rect(
            hdc,
            box_r,
            23,
            pal.input_bg,
            Some(if focused { pal.text } else { pal.muted }),
        );
        self.icons.draw(hdc, IconKind::Search, box_r.left + 22, box_r.top + 23, 17, pal.text);
        if !focused && cur_txt.is_empty() {
            draw_text(
                hdc,
                "Что вы чувствуете или ищете?",
                RECT::new(box_r.left + 44, box_r.top, box_r.right - 40, box_r.bottom),
                self.gdi.font_regular,
                pal.muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }
        self.hits.push(HitZone { rect: box_r, action: Action::FocusSearch, hand: false });
        if !cur_txt.is_empty() {
            let clr = RECT::new(box_r.right - 36, box_r.top + 11, box_r.right - 10, box_r.bottom - 11);
            self.icons.draw(hdc, IconKind::Close, clr.left + 13, clr.top + 12, 12, pal.muted);
            self.hits.push(HitZone { rect: clr, action: Action::ClearSearch, hand: true });
        }

        // Body below search bar + Source Switcher Pills (Яндекс / SoundCloud / YouTube / Все)
        let pills_y = 78;
        let src_defs: [(u8, &str, COLORREF); 4] = [
            (0, "Яндекс Музыка", pal.accent),
            (1, "SoundCloud", rgb(255, 110, 32)),
            (2, "YouTube", rgb(242, 68, 78)),
            (3, "Все сервисы", pal.plus),
        ];
        let mut spx = lx;
        for (sid, lbl, accent_col) in src_defs {
            let pw = (lbl.chars().count() as i32) * 8 + 26;
            let r = RECT::new(spx, pills_y, spx + pw, pills_y + 30);
            let act = self.search_source == sid;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                15,
                if act { accent_col } else if hov { pal.card_hov } else { pal.card },
                Some(if act { accent_col } else { pal.border }),
            );
            draw_text(
                hdc,
                lbl,
                r,
                if act { self.gdi.font_bold } else { self.gdi.font_small },
                if act && sid == 0 { pal.black } else if act { C_TEXT } else { pal.text },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone {
                rect: r,
                action: Action::SetSearchSource(sid),
                hand: true,
            });
            spx += pw + 8;
        }
        if spx + 210 <= rx {
            draw_text(
                hdc,
                "Вставь ссылку SC / YouTube / Яндекс (трек, плейлист, артист)",
                RECT::new(spx + 8, pills_y, rx, pills_y + 30),
                self.gdi.font_tiny,
                pal.dim,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }

        let body_top = 120;
        let saved = unsafe { SaveDC(hdc) };
        unsafe { IntersectClipRect(hdc, x0, body_top, x1, y_end) };

        let mut cy = body_top - self.scroll_y;
        let start_y = cy;

        // Live Autocomplete Suggestions Chips
        let sugs = self.search_suggestions.clone();
        if !sugs.is_empty() && focused {
            let mut sx = lx;
            for sug in &sugs {
                let sw = ((sug.chars().count() as i32) * 7 + 30).min(240);
                if sx + sw > rx {
                    sx = lx;
                    cy += 34;
                }
                let r = RECT::new(sx, cy, sx + sw, cy + 28);
                let hov = r.contains(self.mouse_x, self.mouse_y);
                draw_round_rect(hdc, r, 14, if hov { pal.card_hov } else { pal.card }, Some(pal.border));
                draw_text(
                    hdc,
                    sug,
                    RECT::new(r.left + 12, r.top, r.right - 12, r.bottom),
                    self.gdi.font_small,
                    pal.text,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                self.hits.push(HitZone {
                    rect: r,
                    action: Action::RunSearchQuery(sug.clone()),
                    hand: true,
                });
                sx += sw + 8;
            }
            cy += 42;
        }

        let has_results = !self.search_res.tracks.is_empty()
            || !self.search_res.artists.is_empty()
            || !self.search_res.albums.is_empty()
            || !self.ext_sc_tracks.is_empty()
            || !self.ext_sc_playlists.is_empty()
            || !self.ext_yt_tracks.is_empty();

        if !has_results {
            if self.loading_view || self.ext_search_loading {
                draw_text(
                    hdc,
                    "Ищем по выбранным сервисам...",
                    RECT::new(lx, cy + 30, rx, cy + 60),
                    self.gdi.font_regular,
                    pal.muted,
                    DT_CENTER | DT_SINGLELINE,
                );
            } else {
                // Recent Searches
                let recents = self.config.recent_searches.clone();
                if !recents.is_empty() {
                    draw_text(
                        hdc,
                        "Недавние запросы",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        pal.text,
                        DT_LEFT | DT_SINGLELINE,
                    );
                    cy += 34;
                    let mut sx = lx;
                    for q in &recents {
                        let sw = ((q.chars().count() as i32) * 8 + 34).min(240);
                        if sx + sw > rx {
                            sx = lx;
                            cy += 38;
                        }
                        let r = RECT::new(sx, cy, sx + sw, cy + 32);
                        let hov = r.contains(self.mouse_x, self.mouse_y);
                        draw_round_rect(hdc, r, 16, if hov { pal.card_hov } else { pal.card }, Some(pal.border));
                        self.icons.draw(hdc, IconKind::History, r.left + 16, r.top + 16, 13, pal.muted);
                        draw_text(
                            hdc,
                            q,
                            RECT::new(r.left + 30, r.top, r.right - 12, r.bottom),
                            self.gdi.font_small,
                            pal.text,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        self.hits.push(HitZone {
                            rect: r,
                            action: Action::RunSearchQuery(q.clone()),
                            hand: true,
                        });
                        sx += sw + 8;
                    }
                    cy += 52;
                }

                // Official 2026 AI Mood Prompts Strip (with glowing cyan-violet AI orb — 1:1 with official_ym_search.png!)
                alpha_blit(hdc, lx, cy, 40, 40, self.gdi.ai_orb_bmp, 42, 42, 255);
                let prompts: [(&str, &str, &str, &str); 3] = [
                    ("Что послушать,", "чтобы всем советовать?", "genre:pop", "Популярные хиты"),
                    ("Бодрое,", "но не шумное", "mood:energetic", "Энергичное"),
                    ("Быстро собраться,", "когда опаздываю", "activity:morning", "Утренний заряд"),
                ];
                let p_area_w = (content_w - 56).max(240);
                let pw = (p_area_w - 24) / 3;
                for (i, (hi_txt, rest_txt, st_id, st_name)) in prompts.into_iter().enumerate() {
                    let px = lx + 54 + (i as i32) * (pw + 12);
                    let pr = RECT::new(px, cy, px + pw, cy + 40);
                    let hov = pr.contains(self.mouse_x, self.mouse_y);
                    if hov {
                        draw_round_rect(hdc, pr, 10, pal.hover, None);
                    }
                    draw_text(
                        hdc,
                        hi_txt,
                        RECT::new(pr.left + 6, pr.top + 2, pr.right - 6, pr.top + 20),
                        self.gdi.font_bold,
                        rgb(176, 134, 255),
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    draw_text(
                        hdc,
                        rest_txt,
                        RECT::new(pr.left + 6, pr.top + 20, pr.right - 6, pr.bottom - 2),
                        self.gdi.font_small,
                        pal.text,
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    self.hits.push(HitZone {
                        rect: pr,
                        action: Action::StartStationWave(st_id.to_string(), st_name.to_string()),
                        hand: true,
                    });
                }
                cy += 58;

                // Official 2026 "Подборки музыки ›" Stacked Luminous Abstract Art Cards!
                draw_text(
                    hdc,
                    "Подборки музыки  ›",
                    RECT::new(lx, cy, rx, cy + 28),
                    self.gdi.font_h1,
                    pal.text,
                    DT_LEFT | DT_SINGLELINE,
                );
                cy += 42;
                let folders: [(&str, Action, (u8, u8, u8)); 5] = [
                    ("Чарт Топ-100", Action::OpenChart, (36, 98, 128)),
                    ("Настроения", Action::NavStations, (148, 108, 32)),
                    ("Занятия", Action::NavStations, (124, 52, 48)),
                    ("Жанры", Action::NavStations, (142, 82, 108)),
                    ("Эпохи", Action::NavStations, (108, 86, 48)),
                ];
                let cols = 5;
                let gap = 16;
                let fw = ((content_w - gap * (cols - 1)) / cols).clamp(112, 168);
                let fh = fw;
                for (i, (lbl, act, tab_col)) in folders.into_iter().enumerate() {
                    let fx = lx + (i as i32) * (fw + gap);
                    // Signature stacked top tab behind the folder tile!
                    draw_round_rect(
                        hdc,
                        RECT::new(fx + 10, cy - 7, fx + fw - 10, cy + 12),
                        6,
                        rgb(tab_col.0, tab_col.1, tab_col.2),
                        None,
                    );
                    let r = RECT::new(fx, cy, fx + fw, cy + fh);
                    let hov = r.contains(self.mouse_x, self.mouse_y);
                    alpha_blit(
                        hdc,
                        r.left,
                        r.top,
                        fw,
                        fh,
                        self.gdi.folder_bmps[i],
                        128,
                        128,
                        if hov { 255 } else { 238 },
                    );
                    self.icons.draw(hdc, IconKind::Starburst, r.right - 16, r.top + 16, 13, C_TEXT);
                    draw_text(
                        hdc,
                        lbl,
                        RECT::new(fx - 4, r.bottom + 10, fx + fw + 4, r.bottom + 32),
                        self.gdi.font_h2,
                        pal.text,
                        DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    self.hits.push(HitZone {
                        rect: RECT::new(fx, cy, fx + fw, r.bottom + 32),
                        action: act,
                        hand: true,
                    });
                }
                cy += fh + 52;
            }
        } else {
            // Artists row
            let arts = self.search_res.artists.clone();
            if !arts.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "Исполнители",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        C_TEXT,
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                let card_w = 122;
                let card_h = 166;
                let gap = 12;
                let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                if cy + card_h >= body_top && cy <= y_end {
                    for (i, art) in arts.iter().take(max_cols).enumerate() {
                        let cx = lx + (i as i32) * (card_w + gap);
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, cy, cx + card_w, cy + card_h),
                            art.cover_url("200x200"),
                            true,
                            &art.name,
                            "Исполнитель",
                            Action::OpenArtist(art.id.clone(), art.name.clone()),
                            None,
                            imgs_to_fetch,
                        );
                    }
                }
                cy += card_h + 24;
            }

            // Albums row
            let albs = self.search_res.albums.clone();
            if !albs.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "Альбомы",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        C_TEXT,
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                let card_w = 132;
                let card_h = 186;
                let gap = 12;
                let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                if cy + card_h >= body_top && cy <= y_end {
                    for (i, alb) in albs.iter().take(max_cols).enumerate() {
                        let cx = lx + (i as i32) * (card_w + gap);
                        let sub = match alb.year {
                            Some(yr) if !alb.artist.is_empty() => format!("{} · {yr}", alb.artist),
                            _ => alb.artist.clone(),
                        };
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, cy, cx + card_w, cy + card_h),
                            alb.cover_url("200x200"),
                            false,
                            &alb.title,
                            &sub,
                            Action::OpenAlbum(alb.id.clone(), alb.title.clone()),
                            Some(Action::PlayAlbumImmediate(alb.id.clone(), alb.title.clone())),
                            imgs_to_fetch,
                        );
                    }
                }
                cy += card_h + 24;
            }

            // Playlists row (in Search results)
            let pls = self.search_res.playlists.clone();
            if !pls.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "Плейлисты",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        self.pal().text,
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                let card_w = 132;
                let card_h = 186;
                let gap = 12;
                let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                if cy + card_h >= body_top && cy <= y_end {
                    for (i, pl) in pls.iter().take(max_cols).enumerate() {
                        let cx = lx + (i as i32) * (card_w + gap);
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, cy, cx + card_w, cy + card_h),
                            pl.cover_url("200x200"),
                            false,
                            &pl.title,
                            &format!("{} треков", pl.track_count),
                            Action::OpenPlaylist(pl.uid, pl.kind, pl.title.clone()),
                            Some(Action::PlayPlaylistImmediate(pl.uid, pl.kind, pl.title.clone())),
                            imgs_to_fetch,
                        );
                    }
                }
                cy += card_h + 24;
            }

            // Tracks list (Yandex Music)
            let tracks = self.search_res.tracks.clone();
            if !tracks.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "Яндекс Музыка · Треки",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        pal.accent,
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                for (idx, tr) in tracks.iter().enumerate() {
                    if cy + ROW_H >= body_top && cy <= y_end {
                        self.paint_track_row(
                            hdc,
                            RECT::new(lx, cy, rx, cy + ROW_H - 4),
                            tr,
                            Some((idx + 1, "")),
                            None,
                            Action::PlayTrackDirect(tr.clone(), tracks.clone(), idx),
                            imgs_to_fetch,
                        );
                    }
                    cy += ROW_H;
                }
                cy += 18;
            }

            // SoundCloud Playlists
            let sc_pls = self.ext_sc_playlists.clone();
            if !sc_pls.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "SoundCloud · Плейлисты (клик открывает и сохраняет в Коллекцию)",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        rgb(255, 134, 58),
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
                cy += 34;
                let card_w = 136;
                let card_h = 188;
                let gap = 12;
                let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                if cy + card_h >= body_top && cy <= y_end {
                    for (i, pl) in sc_pls.iter().take(max_cols).enumerate() {
                        let cx = lx + (i as i32) * (card_w + gap);
                        let sub = format!("{} · {} треков", pl.author, pl.track_count);
                        self.paint_artwork_card(
                            hdc,
                            RECT::new(cx, cy, cx + card_w, cy + card_h),
                            pl.cover_url.clone(),
                            false,
                            &pl.title,
                            &sub,
                            Action::OpenExternalPlaylist {
                                source: pl.source,
                                id: pl.id.clone(),
                                title: pl.title.clone(),
                            },
                            None,
                            imgs_to_fetch,
                        );
                    }
                }
                cy += card_h + 22;
            }

            // SoundCloud Tracks
            let sc_tracks = self.ext_sc_tracks.clone();
            if !sc_tracks.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "SoundCloud · Треки",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        rgb(255, 134, 58),
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                for (idx, tr) in sc_tracks.iter().enumerate() {
                    if cy + ROW_H >= body_top && cy <= y_end {
                        self.paint_track_row(
                            hdc,
                            RECT::new(lx, cy, rx, cy + ROW_H - 4),
                            tr,
                            Some((idx + 1, "")),
                            None,
                            Action::PlayTrackDirect(tr.clone(), sc_tracks.clone(), idx),
                            imgs_to_fetch,
                        );
                    }
                    cy += ROW_H;
                }
                cy += 18;
            }

            // YouTube / YouTube Music Tracks
            let yt_tracks = self.ext_yt_tracks.clone();
            if !yt_tracks.is_empty() {
                if cy + 26 >= body_top && cy <= y_end {
                    draw_text(
                        hdc,
                        "YouTube / YouTube Music · Треки и видео",
                        RECT::new(lx, cy, rx, cy + 26),
                        self.gdi.font_h2,
                        rgb(246, 92, 102),
                        DT_LEFT | DT_SINGLELINE,
                    );
                }
                cy += 34;
                for (idx, tr) in yt_tracks.iter().enumerate() {
                    if cy + ROW_H >= body_top && cy <= y_end {
                        self.paint_track_row(
                            hdc,
                            RECT::new(lx, cy, rx, cy + ROW_H - 4),
                            tr,
                            Some((idx + 1, "")),
                            None,
                            Action::PlayTrackDirect(tr.clone(), yt_tracks.clone(), idx),
                            imgs_to_fetch,
                        );
                    }
                    cy += ROW_H;
                }
            }
        }

        let view_h = (y_end - body_top).max(1);
        let total_h = (cy - start_y) + 40;
        self.max_scroll_y = (total_h - view_h).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, body_top + 4, y_end - 8, total_h, view_h);
        unsafe { RestoreDC(hdc, saved) };
    }

    // =========================================================================
    // View 3B: Wrapped-Style Listening Statistics ("Итоги")
    // =========================================================================

    fn paint_stats_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(360);

        let period_days = match self.stats_period {
            1 => Some(30),
            2 => Some(7),
            _ => None,
        };
        let summary = compute_summary(&self.stats_store.events, period_days);

        let mut cy = 26 - self.scroll_y;
        let start_y = cy;

        // Top Title + Period Switcher + Share/Playlist Actions
        if cy + 44 >= 8 && cy <= y_end {
            draw_text(
                hdc,
                "Твои Итоги",
                RECT::new(lx, cy, lx + 260, cy + 44),
                self.gdi.font_hero,
                pal.text,
                DT_LEFT | DT_SINGLELINE,
            );
            let copy_r = RECT::new(rx - 152, cy + 4, rx, cy + 36);
            draw_round_rect(
                hdc,
                copy_r,
                16,
                if copy_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
                Some(pal.border),
            );
            draw_text(hdc, "Копировать итоги", copy_r, self.gdi.font_small, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: copy_r, action: Action::CopyStatsCard, hand: true });

            if !summary.top_tracks.is_empty() {
                let pl_r = RECT::new(copy_r.left - 180, cy + 4, copy_r.left - 10, cy + 36);
                draw_round_rect(
                    hdc,
                    pl_r,
                    16,
                    if pl_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent },
                    None,
                );
                draw_text(hdc, "Плейлист Топ-треков", pl_r, self.gdi.font_bold, pal.black, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: pl_r, action: Action::CreateTopTracksPlaylist, hand: true });
            }
        }
        cy += 50;

        // Period Filter Pills
        if cy + 32 >= 8 && cy <= y_end {
            let mut px = lx;
            for (idx, lbl) in [(0u8, "За всё время"), (1, "30 дней"), (2, "7 дней")] {
                let pw = (lbl.chars().count() as i32) * 8 + 26;
                let r = RECT::new(px, cy, px + pw, cy + 30);
                let act = self.stats_period == idx;
                let hov = r.contains(self.mouse_x, self.mouse_y);
                draw_round_rect(
                    hdc,
                    r,
                    15,
                    if act { pal.accent } else if hov { pal.card_hov } else { pal.card },
                    Some(if act { pal.accent } else { pal.border }),
                );
                draw_text(hdc, lbl, r, if act { self.gdi.font_bold } else { self.gdi.font_small }, if act { pal.black } else { pal.text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: r, action: Action::SetStatsPeriod(idx), hand: true });
                px += pw + 8;
            }
        }
        cy += 44;

        // Hero Archetype Card (Spotify Wrapped / Yandex Year-in-Review style)
        let hero_h = 154;
        if cy + hero_h >= 8 && cy <= y_end {
            let (ar, ag, ab) = summary.archetype_color;
            let hero_bg = rgb(ar / 5 + 14, ag / 5 + 14, ab / 5 + 18);
            let hero_border = rgb(ar, ag, ab);
            let hr = RECT::new(lx, cy, rx, cy + hero_h);
            draw_round_rect(hdc, hr, 18, hero_bg, Some(hero_border));
            draw_text(
                hdc,
                "ТВОЙ МУЗЫКАЛЬНЫЙ ПОРТРЕТ",
                RECT::new(hr.left + 22, hr.top + 16, hr.right - 22, hr.top + 32),
                self.gdi.font_tiny,
                hero_border,
                DT_LEFT | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                &summary.archetype_title,
                RECT::new(hr.left + 22, hr.top + 34, hr.right - 22, hr.top + 74),
                self.gdi.font_hero,
                C_TEXT,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                &summary.archetype_desc,
                RECT::new(hr.left + 22, hr.top + 76, hr.right - 22, hr.top + 100),
                self.gdi.font_regular,
                rgb(212, 212, 226),
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            // 4 Quick Badges inside Hero Footer
            let mins = summary.total_ms / 60_000;
            let time_str = if mins >= 60 {
                format!("{} ч {} мин", mins / 60, mins % 60)
            } else {
                format!("{mins} мин")
            };
            let stats_strip = format!(
                "⏱ {time_str}   ·   🎵 {} прослушиваний   ·   🔥 Стрик {} дн   ·   ✅ {}% дослушиваний   ·   📅 Пик: {}, {:02}:00",
                summary.total_plays,
                summary.best_streak_days,
                summary.completion_pct,
                summary.peak_weekday_name,
                summary.peak_hour
            );
            draw_text(
                hdc,
                &stats_strip,
                RECT::new(hr.left + 22, hr.bottom - 34, hr.right - 22, hr.bottom - 12),
                self.gdi.font_bold,
                hero_border,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
        cy += hero_h + 18;

        // 4 KPI Metric Cards Row
        let kpi_h = 84;
        if cy + kpi_h >= 8 && cy <= y_end {
            let gap = 12;
            let kw = (content_w - gap * 3) / 4;
            let (ym_n, sc_n, yt_n) = summary.source_counts;
            let kpis: [(&str, String, String, COLORREF); 4] = [
                (
                    "УНИКАЛЬНЫХ ТРЕКОВ",
                    format!("{}", summary.unique_tracks),
                    format!("из {} артистов", summary.unique_artists),
                    pal.accent,
                ),
                (
                    "АКТИВНЫХ ДНЕЙ",
                    format!("{}", summary.active_days),
                    format!("лучший стрик: {} дн", summary.best_streak_days),
                    pal.green,
                ),
                (
                    "ДОСЛУШИВАНИЕ / СКИПЫ",
                    format!("{}% / {}%", summary.completion_pct, summary.skip_pct),
                    format!("18+ треков: {}%", summary.explicit_pct),
                    pal.plus,
                ),
                (
                    "ИСТОЧНИКИ",
                    format!("YM {ym_n} · SC {sc_n} · YT {yt_n}"),
                    "Яндекс / SoundCloud / YouTube".into(),
                    rgb(255, 134, 58),
                ),
            ];
            for (i, (lbl, val, sub, col)) in kpis.into_iter().enumerate() {
                let kx = lx + i as i32 * (kw + gap);
                let kr = RECT::new(kx, cy, kx + kw, cy + kpi_h);
                draw_round_rect(hdc, kr, 14, pal.card, Some(pal.border));
                draw_text(hdc, lbl, RECT::new(kr.left + 14, kr.top + 10, kr.right - 14, kr.top + 24), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
                draw_text(hdc, &val, RECT::new(kr.left + 14, kr.top + 28, kr.right - 14, kr.top + 56), self.gdi.font_h1, col, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
                draw_text(hdc, &sub, RECT::new(kr.left + 14, kr.bottom - 22, kr.right - 14, kr.bottom - 6), self.gdi.font_tiny, pal.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
        }
        cy += kpi_h + 18;

        // 24-Hour Activity Bar Chart Card
        let ch_h = 158;
        if cy + ch_h >= 8 && cy <= y_end {
            let cr = RECT::new(lx, cy, rx, cy + ch_h);
            draw_round_rect(hdc, cr, 14, pal.card, Some(pal.border));
            draw_text(
                hdc,
                &format!("АКТИВНОСТЬ ПО ЧАСАМ СУТОК (ПИК В {:02}:00)", summary.peak_hour),
                RECT::new(cr.left + 16, cr.top + 12, cr.right - 16, cr.top + 28),
                self.gdi.font_tiny,
                pal.muted,
                DT_LEFT | DT_SINGLELINE,
            );
            let max_h = summary.hourly_ms.iter().copied().max().unwrap_or(1).max(1);
            let plot_l = cr.left + 16;
            let plot_r = cr.right - 16;
            let plot_t = cr.top + 38;
            let plot_b = cr.bottom - 28;
            let bar_step = ((plot_r - plot_l) / 24).max(10);
            let bar_w = (bar_step - 5).max(5);
            for hr in 0..24usize {
                let bx = plot_l + (hr as i32) * bar_step;
                let frac = (summary.hourly_ms[hr] as f32 / max_h as f32).clamp(0.0, 1.0);
                let bh = ((plot_b - plot_t) as f32 * frac).round() as i32;
                let is_peak = hr as u8 == summary.peak_hour && summary.total_plays > 0;
                draw_round_rect(
                    hdc,
                    RECT::new(bx, plot_b - bh.max(4), bx + bar_w, plot_b),
                    3,
                    if is_peak {
                        pal.accent
                    } else if bh > 0 {
                        pal.plus
                    } else {
                        pal.border
                    },
                    None,
                );
                if hr % 3 == 0 {
                    draw_text(
                        hdc,
                        &format!("{hr:02}"),
                        RECT::new(bx - 4, plot_b + 6, bx + bar_w + 10, cr.bottom - 6),
                        self.gdi.font_tiny,
                        if is_peak { pal.accent } else { pal.dim },
                        DT_CENTER | DT_SINGLELINE,
                    );
                }
            }
        }
        cy += ch_h + 22;

        // 2-Column Leaderboard: Left = Top 10 Artists, Right = Top 10 Tracks (clickable!)
        let col_gap = 20;
        let col_w = (content_w - col_gap) / 2;
        let left_x = lx;
        let right_x = lx + col_w + col_gap;

        if cy + 28 >= 8 && cy <= y_end {
            draw_text(hdc, "Топ-10 исполнителей", RECT::new(left_x, cy, left_x + col_w, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
            draw_text(hdc, "Топ-10 треков на репите", RECT::new(right_x, cy, right_x + col_w, cy + 26), self.gdi.font_h2, pal.text, DT_LEFT | DT_SINGLELINE);
        }
        cy += 34;

        let max_rows = summary.top_artists.len().max(summary.top_tracks.len()).max(1);
        let row_h = 52;
        let top_queue: Vec<Track> = summary.top_tracks.iter().map(|t| t.to_track()).collect();

        if summary.top_artists.is_empty() && summary.top_tracks.is_empty() {
            draw_text(
                hdc,
                "Здесь появятся твои любимые артисты и треки после первых прослушиваний",
                RECT::new(lx, cy + 14, rx, cy + 44),
                self.gdi.font_regular,
                pal.muted,
                DT_CENTER | DT_SINGLELINE,
            );
            cy += 64;
        } else {
            let max_art_ms = summary.top_artists.first().map(|a| a.total_ms).unwrap_or(1).max(1);
            for i in 0..max_rows {
                let ry = cy + (i as i32) * row_h;
                if ry + row_h >= 8 && ry <= y_end {
                    // Left: Ranked Artist with progress bar
                    if let Some(art) = summary.top_artists.get(i) {
                        let ar = RECT::new(left_x, ry, left_x + col_w, ry + row_h - 6);
                        let hov = ar.contains(self.mouse_x, self.mouse_y);
                        draw_round_rect(hdc, ar, 10, if hov { pal.card_hov } else { pal.card }, None);
                        draw_text(
                            hdc,
                            &format!("#{}", i + 1),
                            RECT::new(ar.left + 10, ar.top + 6, ar.left + 38, ar.top + 26),
                            self.gdi.font_bold,
                            if i == 0 { pal.accent } else { pal.muted },
                            DT_LEFT | DT_SINGLELINE,
                        );
                        draw_text(
                            hdc,
                            &art.name,
                            RECT::new(ar.left + 40, ar.top + 6, ar.right - 96, ar.top + 26),
                            self.gdi.font_bold,
                            pal.text,
                            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        let m = art.total_ms / 60_000;
                        draw_text(
                            hdc,
                            &format!("{m} мин · {:.0}%", art.share_pct),
                            RECT::new(ar.right - 96, ar.top + 6, ar.right - 10, ar.top + 26),
                            self.gdi.font_tiny,
                            pal.muted,
                            DT_RIGHT | DT_SINGLELINE,
                        );
                        let bar_bg = RECT::new(ar.left + 40, ar.bottom - 11, ar.right - 12, ar.bottom - 6);
                        draw_round_rect(hdc, bar_bg, 2, pal.border, None);
                        let fw = ((bar_bg.width() as f32) * (art.total_ms as f32 / max_art_ms as f32).clamp(0.05, 1.0)) as i32;
                        draw_round_rect(
                            hdc,
                            RECT::new(bar_bg.left, bar_bg.top, bar_bg.left + fw.max(6), bar_bg.bottom),
                            2,
                            if i == 0 { pal.accent } else { pal.plus },
                            None,
                        );
                        self.hits.push(HitZone {
                            rect: ar,
                            action: Action::RunSearchQuery(art.name.clone()),
                            hand: true,
                        });
                    }

                    // Right: Ranked Track with cover & play count (click -> plays immediately!)
                    if let Some(tr) = summary.top_tracks.get(i) {
                        let tr_r = RECT::new(right_x, ry, right_x + col_w, ry + row_h - 6);
                        let hov = tr_r.contains(self.mouse_x, self.mouse_y);
                        draw_round_rect(hdc, tr_r, 10, if hov { pal.card_hov } else { pal.card }, None);
                        let cov = RECT::new(tr_r.left + 6, tr_r.top + 5, tr_r.left + 42, tr_r.top + 41);
                        if let Some(url) = crate::models::format_cover_url(tr.cover_uri.as_deref(), "100x100") {
                            let key = ImgKey { url: url.clone(), size: 36, circle: false };
                            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                                alpha_blit(hdc, cov.left, cov.top, 36, 36, bmp, 36, 36, 255);
                            } else {
                                draw_round_rect(hdc, cov, 6, pal.sidebar, None);
                                if !self.img_inflight.contains(&key) {
                                    imgs_to_fetch.push((url, 36, false));
                                }
                            }
                        } else {
                            draw_round_rect(hdc, cov, 6, pal.sidebar, None);
                        }
                        if hov {
                            self.icons.draw_black_veil(hdc, cov, 120);
                            self.icons.draw(hdc, IconKind::Play, cov.left + 18, cov.top + 18, 13, pal.accent);
                        }
                        draw_text(
                            hdc,
                            &format!("{}. {}", i + 1, tr.title),
                            RECT::new(cov.right + 10, tr_r.top + 5, tr_r.right - 74, tr_r.top + 24),
                            self.gdi.font_bold,
                            if i == 0 { pal.accent } else { pal.text },
                            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        draw_text(
                            hdc,
                            &tr.artists,
                            RECT::new(cov.right + 10, tr_r.top + 24, tr_r.right - 74, tr_r.bottom - 4),
                            self.gdi.font_small,
                            pal.muted,
                            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        draw_text(
                            hdc,
                            &format!("{}x · {}м", tr.plays, tr.total_ms / 60_000),
                            RECT::new(tr_r.right - 72, tr_r.top + 14, tr_r.right - 10, tr_r.bottom - 10),
                            self.gdi.font_tiny,
                            pal.accent,
                            DT_RIGHT | DT_SINGLELINE,
                        );
                        self.hits.push(HitZone {
                            rect: tr_r,
                            action: Action::PlayTrackDirect(tr.to_track(), top_queue.clone(), i),
                            hand: true,
                        });
                    }
                }
            }
            cy += (max_rows as i32) * row_h + 24;
        }

        let total_h = (cy - start_y) + 40;
        self.max_scroll_y = (total_h - y_end).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, 8, y_end - 8, total_h, y_end);
    }

    // =========================================================================
    // View 4: Rich Detail Views (Likes / Playlist / Chart / Artist / Album / Radio)
    // =========================================================================

    fn paint_detail_view(
        &mut self,
        hdc: HDC,
        x0: i32,
        x1: i32,
        y_end: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let lx = x0 + 28;
        let rx = x1 - 28;
        let content_w = (rx - lx).max(320);

        let tracks = self.filtered_view_tracks();
        let dur_str = format_total_duration(&tracks);

        // Determine header metadata + cover + ambient tint + wave target
        let (kind_lbl, title, meta, cover_url, is_circle, special_tile, header_accent, own_pl, like_target, wave_target, can_download) =
            match &self.active_view {
                ActiveView::Likes => (
                    "ПЛЕЙЛИСТ",
                    "Мне нравится".to_string(),
                    format!("{} треков · {dur_str}", self.liked_tracks.len()),
                    None,
                    false,
                    Some(0u8),
                    (172, 48, 168),
                    None,
                    None,
                    self.account
                        .as_ref()
                        .map(|a| (format!("playlist:{}_3", a.uid), "Волна: Мне нравится".to_string())),
                    true,
                ),
                ActiveView::Chart => (
                    "ЧАРТ ЯНДЕКС МУЗЫКИ",
                    "Чарт Топ-100".to_string(),
                    format!("{} треков · {dur_str}", self.chart_entries.len()),
                    None,
                    false,
                    Some(1u8),
                    (238, 128, 36),
                    None,
                    None,
                    None,
                    false,
                ),
                ActiveView::Playlist { uid, kind, title } => {
                    let is_own = self.account.as_ref().map(|a| a.uid == *uid).unwrap_or(false)
                        && self.playlists.iter().any(|p| p.uid == *uid && p.kind == *kind);
                    let cov = self
                        .playlist_covers
                        .get(&(*uid, *kind))
                        .cloned()
                        .or_else(|| tracks.first().and_then(|t| t.cover_uri.clone()));
                    let url = crate::models::format_cover_url(cov.as_deref(), "200x200");
                    (
                        "ПЛЕЙЛИСТ",
                        title.clone(),
                        format!("{} треков · {dur_str}", tracks.len()),
                        url,
                        false,
                        None,
                        (255, 198, 24),
                        if is_own { Some((*uid, *kind, title.clone())) } else { None },
                        None,
                        Some((format!("playlist:{uid}_{kind}"), format!("Волна: {title}"))),
                        true,
                    )
                }
                ActiveView::Artist { id, name } => {
                    let brief = self.artist_briefs.get(id);
                    let url = brief.and_then(|b| b.cover_url("200x200"));
                    let aname = brief.map(|b| b.name.clone()).unwrap_or_else(|| name.clone());
                    let meta = match brief.and_then(|b| b.likes_count) {
                        Some(l) => format!("{l} лайков · {} популярных треков", tracks.len()),
                        None => format!("{} треков", tracks.len()),
                    };
                    (
                        "ИСПОЛНИТЕЛЬ",
                        aname.clone(),
                        meta,
                        url,
                        true,
                        None,
                        (96, 148, 255),
                        None,
                        Some((true, id.clone())),
                        Some((format!("artist:{id}"), format!("Волна: {aname}"))),
                        false,
                    )
                }
                ActiveView::Album { id, title } => {
                    let det = self.album_details.get(id);
                    let url = det
                        .and_then(|d| d.cover_url("200x200"))
                        .or_else(|| tracks.first().and_then(|t| t.cover_url("200x200")));
                    let atitle = det.map(|d| d.title.clone()).unwrap_or_else(|| title.clone());
                    let meta = if let Some(d) = det {
                        let yr = d.year.map(|y| format!(" · {y}")).unwrap_or_default();
                        format!("{}{yr} · {} треков · {dur_str}", d.artist, d.tracks.len())
                    } else {
                        format!("{} треков", tracks.len())
                    };
                    (
                        "АЛЬБОМ",
                        atitle.clone(),
                        meta,
                        url,
                        false,
                        None,
                        (228, 166, 48),
                        None,
                        Some((false, id.clone())),
                        Some((format!("album:{id}"), format!("Волна: {atitle}"))),
                        true,
                    )
                }
                ActiveView::LocalPlaylist { id } => {
                    let lpl = self.config.custom_playlists.iter().find(|p| &p.id == id);
                    let title = lpl.map(|p| p.title.clone()).unwrap_or_else(|| "Локальный плейлист".into());
                    let src = lpl.map(|p| p.source.as_str()).unwrap_or("LOCAL");
                    let url = tracks.first().and_then(|t| t.cover_url("200x200"));
                    let kind_s = match src {
                        "SC" => "ПЛЕЙЛИСТ SOUNDCLOUD",
                        "YT" => "ПЛЕЙЛИСТ YOUTUBE",
                        "STATS" => "ТОП-ТРЕКИ ИТОГОВ",
                        _ => "ИМПОРТИРОВАННЫЙ ПЛЕЙЛИСТ",
                    };
                    (
                        kind_s,
                        title,
                        format!("{} треков · {dur_str}", tracks.len()),
                        url,
                        false,
                        None,
                        if src == "SC" { (255, 118, 42) } else if src == "YT" { (242, 68, 78) } else { (68, 206, 138) },
                        None,
                        None,
                        None,
                        false,
                    )
                }
                ActiveView::ExternalProfile => {
                    if let Some((ref name, ref sub, src, ref av, _)) = self.ext_profile {
                        let kind_s = if src == "SC" {
                            "ПРОФИЛЬ SOUNDCLOUD"
                        } else {
                            "КАНАЛ YOUTUBE"
                        };
                        let url = av
                            .clone()
                            .or_else(|| tracks.first().and_then(|t| t.cover_url("200x200")));
                        (
                            kind_s,
                            name.clone(),
                            format!("{sub} · {} треков · {dur_str}", tracks.len()),
                            url,
                            true,
                            None,
                            if src == "SC" { (255, 118, 42) } else { (242, 68, 78) },
                            None,
                            None,
                            None,
                            false,
                        )
                    } else {
                        ("ПРОФИЛЬ", "Пусто".into(), String::new(), None, true, None, (255, 198, 24), None, None, None, false)
                    }
                }
                ActiveView::SimilarTracks { title, .. } => (
                    "ПОХОЖИЕ ТРЕКИ",
                    title.clone(),
                    format!("{} треков · {dur_str}", tracks.len()),
                    tracks.first().and_then(|t| t.cover_url("200x200")),
                    false,
                    None,
                    (118, 86, 240),
                    None,
                    None,
                    None,
                    false,
                ),
                _ => ("", String::new(), String::new(), None, false, None, (255, 198, 24), None, None, None, false),
            };

        // Pick dynamic cover accent if cached
        let mut glow_accent = header_accent;
        if let Some(ref u) = cover_url {
            let key = ImgKey { url: u.clone(), size: 120, circle: is_circle };
            if let Some(&(_, acc)) = self.img_cache.get(&key) {
                glow_accent = acc;
            }
        }
        self.ensure_header_glow(glow_accent);

        // Fixed Top Ambient Hero Header (`header_h = 180`), cleanly inset inside the rounded card
        let header_h = 184;
        alpha_blit(hdc, x0 + 2, 16, (x1 - x0 - 4).max(1), header_h + 10, self.header_glow_bmp, 220, 64, 210);

        // Cover Art 126x126
        let cov_r = RECT::new(lx, 26, lx + 126, 152);
        if let Some(tile_id) = special_tile {
            let bmp = if tile_id == 0 { self.gdi.likes_tile_bmp } else { self.gdi.chart_tile_bmp };
            alpha_blit(hdc, cov_r.left, cov_r.top, 126, 126, bmp, 128, 128, 255);
            if tile_id != 0 {
                self.icons.draw(
                    hdc,
                    IconKind::Chart,
                    cov_r.left + 63,
                    cov_r.top + 63,
                    44,
                    C_TEXT,
                );
            }
        } else if let Some(url) = cover_url {
            let key = ImgKey { url: url.clone(), size: 120, circle: is_circle };
            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                alpha_blit(hdc, cov_r.left, cov_r.top, 126, 126, bmp, 120, 120, 255);
            } else {
                draw_round_rect(hdc, cov_r, if is_circle { 63 } else { 14 }, pal.card, Some(pal.border));
                self.icons.draw(
                    hdc,
                    if is_circle { IconKind::Artist } else { IconKind::Album },
                    cov_r.left + 63,
                    cov_r.top + 63,
                    40,
                    pal.muted,
                );
                if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 120, is_circle));
                }
            }
        } else {
            draw_round_rect(hdc, cov_r, 14, pal.card, Some(pal.border));
            self.icons.draw(hdc, IconKind::Playlist, cov_r.left + 63, cov_r.top + 63, 40, pal.muted);
        }

        // Back / Forward arrows + Type label
        let mut info_x = cov_r.right + 22;
        if !self.nav_stack.is_empty() || !self.nav_forward.is_empty() {
            self.paint_nav_arrows(hdc, info_x, 22);
            draw_text(
                hdc,
                kind_lbl,
                RECT::new(info_x + 78, 24, rx, 48),
                self.gdi.font_tiny,
                pal.muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        } else {
            draw_text(
                hdc,
                kind_lbl,
                RECT::new(info_x, 26, rx, 44),
                self.gdi.font_tiny,
                pal.muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }

        draw_text(
            hdc,
            &title,
            RECT::new(info_x, 46, rx, 90),
            self.gdi.font_hero,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        let meta_r = RECT::new(info_x, 92, rx, 114);
        let album_artist_link = if let ActiveView::Album { ref id, .. } = self.active_view {
            self.album_details
                .get(id)
                .and_then(|d| d.artist_id.clone().map(|aid| (aid, d.artist.clone())))
        } else {
            None
        };
        let hov_meta = album_artist_link.is_some() && meta_r.contains(self.mouse_x, self.mouse_y);
        draw_text(
            hdc,
            &meta,
            meta_r,
            self.gdi.font_small,
            if hov_meta { pal.accent } else { pal.muted },
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if let Some((aid, aname)) = album_artist_link {
            self.hits.push(HitZone {
                rect: meta_r,
                action: Action::OpenArtist(aid, aname),
                hand: true,
            });
        }

        // Action Buttons Row (y = 122..160)
        let play_r = RECT::new(info_x, 122, info_x + 124, 160);
        let hov_p = play_r.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(hdc, play_r, 19, if hov_p { pal.accent_hov } else { pal.accent }, None);
        self.icons.draw(hdc, IconKind::Play, play_r.left + 22, play_r.top + 19, 14, pal.black);
        draw_text(
            hdc,
            "Слушать",
            RECT::new(play_r.left + 36, play_r.top, play_r.right - 10, play_r.bottom),
            self.gdi.font_bold,
            pal.black,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        self.hits.push(HitZone { rect: play_r, action: Action::PlayCurrentView(false), hand: true });
        info_x = play_r.right + 8;

        let shuf_r = RECT::new(info_x, 122, info_x + 38, 160);
        let hov_sh = shuf_r.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(hdc, shuf_r, 19, if hov_sh { pal.card_hov } else { pal.card }, Some(pal.border));
        self.icons.draw(hdc, IconKind::Shuffle, shuf_r.left + 19, shuf_r.top + 19, 15, pal.text);
        self.hits.push(HitZone { rect: shuf_r, action: Action::PlayCurrentView(true), hand: true });
        info_x = shuf_r.right + 8;

        // "✦ Волна" by Artist / Album / Playlist!
        if let Some((st_id, st_name)) = wave_target {
            let wr = RECT::new(info_x, 122, info_x + 92, 160);
            let hov_w = wr.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, wr, 19, if hov_w { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(hdc, IconKind::Sparkles, wr.left + 18, wr.top + 19, 14, pal.accent);
            draw_text(
                hdc,
                "Волна",
                RECT::new(wr.left + 32, wr.top, wr.right - 8, wr.bottom),
                self.gdi.font_bold,
                pal.text,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone {
                rect: wr,
                action: Action::StartStationWave(st_id, st_name),
                hand: true,
            });
            info_x = wr.right + 8;
        }

        // Offline Download Batch Button (Likes / Playlist / Album)
        if can_download && !tracks.is_empty() {
            let dl_r = RECT::new(info_x, 122, info_x + 38, 160);
            let hov_dl = dl_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, dl_r, 19, if hov_dl { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(hdc, IconKind::Download, dl_r.left + 19, dl_r.top + 19, 15, pal.green);
            self.hits.push(HitZone {
                rect: dl_r,
                action: Action::DownloadCurrentView,
                hand: true,
            });
            info_x = dl_r.right + 8;
        }

        // Like Artist / Album button
        if let Some((is_artist, target_id)) = like_target {
            let liked = if is_artist {
                self.liked_artist_ids.contains(&target_id)
            } else {
                self.liked_album_ids.contains(&target_id)
            };
            let lk_r = RECT::new(info_x, 122, info_x + 38, 160);
            let hov_l = lk_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, lk_r, 19, if hov_l { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(
                hdc,
                if liked { IconKind::HeartFilled } else { IconKind::HeartOutline },
                lk_r.left + 19,
                lk_r.top + 19,
                15,
                if liked { pal.accent } else { pal.text },
            );
            self.hits.push(HitZone {
                rect: lk_r,
                action: if is_artist {
                    Action::ToggleLikeArtist(target_id)
                } else {
                    Action::ToggleLikeAlbum(target_id)
                },
                hand: true,
            });
            info_x = lk_r.right + 8;
        }

        // Own Playlist Rename & Delete buttons
        if let Some((uid, kind, pl_title)) = own_pl.clone() {
            let ren_r = RECT::new(info_x, 122, info_x + 38, 160);
            let hov_r = ren_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, ren_r, 19, if hov_r { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(hdc, IconKind::Edit, ren_r.left + 19, ren_r.top + 19, 14, pal.text);
            self.hits.push(HitZone {
                rect: ren_r,
                action: Action::OpenRenamePlaylistModal(uid, kind, pl_title.clone()),
                hand: true,
            });
            info_x = ren_r.right + 6;

            let del_r = RECT::new(info_x, 122, info_x + 38, 160);
            let hov_d = del_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, del_r, 19, if hov_d { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(hdc, IconKind::Trash, del_r.left + 19, del_r.top + 19, 14, pal.red);
            self.hits.push(HitZone {
                rect: del_r,
                action: Action::OpenDeletePlaylistModal(uid, kind, pl_title),
                hand: true,
            });
            info_x = del_r.right + 8;
        }

        // Local Playlist Delete & "В Яндекс" Migration buttons
        if let ActiveView::LocalPlaylist { ref id } = self.active_view {
            let del_r = RECT::new(info_x, 122, info_x + 38, 160);
            let hov_d = del_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, del_r, 19, if hov_d { pal.card_hov } else { pal.card }, Some(pal.border));
            self.icons.draw(hdc, IconKind::Trash, del_r.left + 19, del_r.top + 19, 14, pal.red);
            self.hits.push(HitZone {
                rect: del_r,
                action: Action::DeleteLocalPlaylist(id.clone()),
                hand: true,
            });
            info_x = del_r.right + 8;
        }

        // Save External Profile (SC / YT artist/channel/likes) to Collection
        if self.active_view == ActiveView::ExternalProfile && !tracks.is_empty() {
            let sav_r = RECT::new(info_x, 124, info_x + 112, 158);
            let hov_s = sav_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, sav_r, 17, if hov_s { pal.card_hov } else { pal.card }, Some(pal.border));
            draw_text(hdc, "+ В коллекцию", sav_r, self.gdi.font_small, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone {
                rect: sav_r,
                action: Action::SaveExternalProfileToCollection,
                hand: true,
            });
            info_x = sav_r.right + 6;
        }

        // Smart Migration "В Яндекс" (matches SC/YT/Imported tracks to native Yandex Music FLAC/HQ playlist!)
        if !tracks.is_empty()
            && matches!(
                self.active_view,
                ActiveView::LocalPlaylist { .. } | ActiveView::ExternalProfile
            )
        {
            let mig_r = RECT::new(info_x, 124, info_x + 104, 158);
            let hov_m = mig_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                mig_r,
                17,
                if self.migrating_playlist {
                    pal.card
                } else if hov_m {
                    pal.card_hov
                } else {
                    pal.card
                },
                Some(pal.accent),
            );
            draw_text(
                hdc,
                if self.migrating_playlist { "Перенос..." } else { "В Яндекс ↗" },
                mig_r,
                self.gdi.font_bold,
                pal.accent,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            if !self.migrating_playlist {
                self.hits.push(HitZone {
                    rect: mig_r,
                    action: Action::MigratePlaylistToYandex,
                    hand: true,
                });
            }
            info_x = mig_r.right + 6;
        }

        // Export (.m3u8/.json/.txt) & Dedupe buttons for Playlists / Likes / Albums / ExternalProfile
        if !tracks.is_empty()
            && matches!(
                self.active_view,
                ActiveView::Likes
                    | ActiveView::Playlist { .. }
                    | ActiveView::LocalPlaylist { .. }
                    | ActiveView::ExternalProfile
                    | ActiveView::Album { .. }
            )
        {
            let exp_r = RECT::new(info_x, 124, info_x + 74, 158);
            let hov_e = exp_r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, exp_r, 17, if hov_e { pal.card_hov } else { pal.card }, Some(pal.border));
            draw_text(hdc, "Экспорт", exp_r, self.gdi.font_small, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: exp_r, action: Action::ExportCurrentView, hand: true });
            info_x = exp_r.right + 6;

            if matches!(
                self.active_view,
                ActiveView::Likes | ActiveView::Playlist { .. } | ActiveView::LocalPlaylist { .. }
            ) {
                let dup_r = RECT::new(info_x, 124, info_x + 64, 158);
                let hov_du = dup_r.contains(self.mouse_x, self.mouse_y);
                draw_round_rect(hdc, dup_r, 17, if hov_du { pal.card_hov } else { pal.card }, Some(pal.border));
                draw_text(hdc, "Дубли", dup_r, self.gdi.font_small, pal.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: dup_r, action: Action::DedupeCurrentView, hand: true });
                info_x = dup_r.right + 8;
            }
        }

        // Sort Pill + Inline Filter Box on right of Action bar
        if self.view_has_filter() {
            let fw = 196;
            let fx = (rx - fw).max(SIDEBAR_W + 300);
            let fr = RECT::new(fx, 126, fx + fw, 158);
            draw_round_rect(hdc, fr, 10, pal.input_bg, Some(pal.border));
            self.icons.draw(hdc, IconKind::Search, fr.left + 15, fr.top + 16, 13, pal.dim);
            let focused = unsafe { GetFocus() == self.edit_filter };
            if !focused && self.filter_text.is_empty() {
                draw_text(
                    hdc,
                    "Фильтр...",
                    RECT::new(fr.left + 28, fr.top, fr.right - 24, fr.bottom),
                    self.gdi.font_small,
                    pal.dim,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }
            self.hits.push(HitZone { rect: fr, action: Action::FocusFilter, hand: false });
            if !self.filter_text.is_empty() {
                let clr = RECT::new(fr.right - 24, fr.top + 6, fr.right - 4, fr.bottom - 6);
                self.icons.draw(hdc, IconKind::Close, clr.left + 10, clr.top + 10, 10, pal.muted);
                self.hits.push(HitZone { rect: clr, action: Action::ClearFilter, hand: true });
            }

            // Sort Cycle Pill right left of filter box if room
            let sort_w = 138;
            let sx = fx - sort_w - 8;
            if sx > info_x + 44 {
                let sr = RECT::new(sx, 126, sx + sort_w, 158);
                let hov_s = sr.contains(self.mouse_x, self.mouse_y);
                let active_s = self.track_sort != TrackSort::Default;
                draw_round_rect(
                    hdc,
                    sr,
                    10,
                    if hov_s { pal.card_hov } else { pal.card },
                    Some(if active_s { pal.accent } else { pal.border }),
                );
                self.icons.draw(
                    hdc,
                    IconKind::Sort,
                    sr.left + 14,
                    sr.top + 16,
                    13,
                    if active_s { pal.accent } else { pal.muted },
                );
                draw_text(
                    hdc,
                    self.track_sort.label(),
                    RECT::new(sr.left + 26, sr.top, sr.right - 6, sr.bottom),
                    self.gdi.font_tiny,
                    if active_s { pal.text } else { pal.muted },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                self.hits.push(HitZone { rect: sr, action: Action::CycleSort, hand: true });
            }
        }

        // Table Column Header
        let col_hdr_y = header_h + 2;
        draw_text(
            hdc,
            "#",
            RECT::new(lx + 10, col_hdr_y, lx + 36, col_hdr_y + 22),
            self.gdi.font_tiny,
            pal.dim,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            hdc,
            "НАЗВАНИЕ",
            RECT::new(lx + 92, col_hdr_y, lx + 320, col_hdr_y + 22),
            self.gdi.font_tiny,
            pal.dim,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        if content_w >= 620 {
            let alb_x = lx + (content_w * 54) / 100;
            draw_text(
                hdc,
                "АЛЬБОМ",
                RECT::new(alb_x, col_hdr_y, rx - 150, col_hdr_y + 22),
                self.gdi.font_tiny,
                pal.dim,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }
        draw_text(
            hdc,
            "ВРЕМЯ",
            RECT::new(rx - 58, col_hdr_y, rx - 10, col_hdr_y + 22),
            self.gdi.font_tiny,
            pal.dim,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );
        fill_rect_color(hdc, RECT::new(lx, col_hdr_y + 24, rx, col_hdr_y + 25), pal.border);

        // Scrollable Track List (+ Artist Discography below)
        let list_top = col_hdr_y + 30;
        let saved = unsafe { SaveDC(hdc) };
        unsafe { IntersectClipRect(hdc, x0, list_top, x1, y_end) };

        let mut cy = list_top - self.scroll_y;
        let start_y = cy;

        if self.loading_view && tracks.is_empty() {
            draw_text(
                hdc,
                "Загружаем треки...",
                RECT::new(lx, list_top + 40, rx, list_top + 70),
                self.gdi.font_regular,
                C_MUTED,
                DT_CENTER | DT_SINGLELINE,
            );
        } else if tracks.is_empty() {
            draw_text(
                hdc,
                "Треков пока нет",
                RECT::new(lx, list_top + 40, rx, list_top + 70),
                self.gdi.font_regular,
                C_MUTED,
                DT_CENTER | DT_SINGLELINE,
            );
        } else {
            let is_chart = self.active_view == ActiveView::Chart;
            let pl_owner = own_pl.map(|(u, k, _)| (u, k));
            for (idx, tr) in tracks.iter().enumerate() {
                if cy + ROW_H >= list_top && cy <= y_end {
                    let (pos, prog) = if is_chart {
                        self.chart_entries
                            .get(idx)
                            .map(|e| (e.position, e.progress.clone()))
                            .unwrap_or((idx + 1, String::new()))
                    } else {
                        (idx + 1, String::new())
                    };
                    let pl_ctx = pl_owner.map(|(u, k)| (u, k, idx));
                    self.paint_track_row(
                        hdc,
                        RECT::new(lx, cy, rx, cy + ROW_H - 4),
                        tr,
                        Some((pos, prog.as_str())),
                        pl_ctx,
                        Action::PlayTrackAt(idx),
                        imgs_to_fetch,
                    );
                }
                cy += ROW_H;
            }
        }

        // Artist Discography + Singles + Similar Artists below popular tracks!
        if let ActiveView::Artist { ref id, .. } = self.active_view {
            if let Some(brief) = self.artist_briefs.get(id).cloned() {
                if !brief.albums.is_empty() {
                    cy += 22;
                    if cy + 28 >= list_top && cy <= y_end {
                        draw_text(
                            hdc,
                            "Альбомы и релизы",
                            RECT::new(lx, cy, rx, cy + 28),
                            self.gdi.font_h2,
                            pal.text,
                            DT_LEFT | DT_SINGLELINE,
                        );
                    }
                    cy += 36;
                    let card_w = 138;
                    let card_h = 192;
                    let gap = 14;
                    let cols = ((content_w + gap) / (card_w + gap)).max(2);
                    for (i, alb) in brief.albums.iter().enumerate() {
                        let col = (i as i32) % cols;
                        let row = (i as i32) / cols;
                        let cx = lx + col * (card_w + gap);
                        let ry = cy + row * (card_h + gap);
                        if ry + card_h >= list_top && ry <= y_end {
                            let sub = alb.year.map(|y| y.to_string()).unwrap_or_else(|| "Альбом".into());
                            self.paint_artwork_card(
                                hdc,
                                RECT::new(cx, ry, cx + card_w, ry + card_h),
                                alb.cover_url("200x200"),
                                false,
                                &alb.title,
                                &sub,
                                Action::OpenAlbum(alb.id.clone(), alb.title.clone()),
                                Some(Action::PlayAlbumImmediate(alb.id.clone(), alb.title.clone())),
                                imgs_to_fetch,
                            );
                        }
                    }
                    let rows = ((brief.albums.len() as i32) + cols - 1) / cols;
                    cy += rows * (card_h + gap);
                }

                if !brief.singles.is_empty() {
                    cy += 20;
                    if cy + 28 >= list_top && cy <= y_end {
                        draw_text(
                            hdc,
                            "Синглы и сборники",
                            RECT::new(lx, cy, rx, cy + 28),
                            self.gdi.font_h2,
                            pal.text,
                            DT_LEFT | DT_SINGLELINE,
                        );
                    }
                    cy += 36;
                    let card_w = 132;
                    let card_h = 186;
                    let gap = 14;
                    let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                    if cy + card_h >= list_top && cy <= y_end {
                        for (i, alb) in brief.singles.iter().take(max_cols).enumerate() {
                            let cx = lx + (i as i32) * (card_w + gap);
                            let sub = alb.year.map(|y| y.to_string()).unwrap_or_else(|| "Сингл".into());
                            self.paint_artwork_card(
                                hdc,
                                RECT::new(cx, cy, cx + card_w, cy + card_h),
                                alb.cover_url("200x200"),
                                false,
                                &alb.title,
                                &sub,
                                Action::OpenAlbum(alb.id.clone(), alb.title.clone()),
                                Some(Action::PlayAlbumImmediate(alb.id.clone(), alb.title.clone())),
                                imgs_to_fetch,
                            );
                        }
                    }
                    cy += card_h + 14;
                }

                if !brief.similar_artists.is_empty() {
                    cy += 18;
                    if cy + 28 >= list_top && cy <= y_end {
                        draw_text(
                            hdc,
                            "Похожие исполнители",
                            RECT::new(lx, cy, rx, cy + 28),
                            self.gdi.font_h2,
                            pal.text,
                            DT_LEFT | DT_SINGLELINE,
                        );
                    }
                    cy += 36;
                    let card_w = 128;
                    let card_h = 172;
                    let gap = 14;
                    let max_cols = ((content_w + gap) / (card_w + gap)).max(2) as usize;
                    if cy + card_h >= list_top && cy <= y_end {
                        for (i, art) in brief.similar_artists.iter().take(max_cols).enumerate() {
                            let cx = lx + (i as i32) * (card_w + gap);
                            self.paint_artwork_card(
                                hdc,
                                RECT::new(cx, cy, cx + card_w, cy + card_h),
                                art.cover_url("200x200"),
                                true,
                                &art.name,
                                "Исполнитель",
                                Action::OpenArtist(art.id.clone(), art.name.clone()),
                                None,
                                imgs_to_fetch,
                            );
                        }
                    }
                    cy += card_h + 14;
                }
            }
        }

        let view_h = (y_end - list_top).max(1);
        let total_h = (cy - start_y) + 32;
        self.max_scroll_y = (total_h - view_h).max(0);
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        self.paint_scrollbar(hdc, x1 - 7, list_top + 4, y_end - 8, total_h, view_h);
        unsafe { RestoreDC(hdc, saved) };
    }

    // =========================================================================
    // Reusable Official Components: Artwork Card & Rich Track Row
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    fn paint_artwork_card(
        &mut self,
        hdc: HDC,
        r: RECT,
        cover_url: Option<String>,
        is_circle: bool,
        title: &str,
        subtitle: &str,
        open_act: Action,
        play_act: Option<Action>,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let hov = r.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(
            hdc,
            r,
            12,
            if hov { pal.card_hov } else { pal.card },
            if pal.is_light { Some(pal.border) } else { None },
        );

        let art_sz = (r.width() - 16).max(40);
        let cov = RECT::new(r.left + 8, r.top + 8, r.left + 8 + art_sz, r.top + 8 + art_sz);
        if let Some(url) = cover_url {
            let key = ImgKey { url: url.clone(), size: 120, circle: is_circle };
            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                alpha_blit(hdc, cov.left, cov.top, art_sz, art_sz, bmp, 120, 120, 255);
            } else {
                draw_round_rect(hdc, cov, if is_circle { art_sz / 2 } else { 10 }, pal.hover, Some(pal.border));
                self.icons.draw(
                    hdc,
                    if is_circle { IconKind::Artist } else { IconKind::Album },
                    cov.left + art_sz / 2,
                    cov.top + art_sz / 2,
                    32,
                    pal.dim,
                );
                if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 120, is_circle));
                }
            }
        } else {
            draw_round_rect(hdc, cov, if is_circle { art_sz / 2 } else { 10 }, pal.hover, Some(pal.border));
            self.icons.draw(
                hdc,
                if is_circle { IconKind::Artist } else { IconKind::Playlist },
                cov.left + art_sz / 2,
                cov.top + art_sz / 2,
                32,
                pal.dim,
            );
        }

        // Hover yellow Play FAB on cover (signature Yandex Music interaction!)
        let mut fab_hit = None;
        if hov {
            if let Some(pa) = play_act {
                if !is_circle {
                    self.icons.draw_black_veil(hdc, cov, 56);
                }
                let fx = cov.right - 22;
                let fy = cov.bottom - 22;
                let fr = RECT::new(fx - 17, fy - 17, fx + 17, fy + 17);
                draw_aa_circle(hdc, fx, fy, 17, if fr.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent });
                self.icons.draw(hdc, IconKind::Play, fx + 1, fy, 13, pal.black);
                fab_hit = Some((fr, pa));
            }
        }

        let align = if is_circle { DT_CENTER } else { DT_LEFT };
        draw_text(
            hdc,
            title,
            RECT::new(r.left + 10, cov.bottom + 8, r.right - 10, cov.bottom + 27),
            self.gdi.font_bold,
            pal.text,
            align | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        draw_text(
            hdc,
            subtitle,
            RECT::new(r.left + 10, cov.bottom + 28, r.right - 10, r.bottom - 6),
            self.gdi.font_small,
            pal.muted,
            align | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        self.hits.push(HitZone { rect: r, action: open_act, hand: true });
        if let Some((fr, pa)) = fab_hit {
            self.hits.push(HitZone { rect: fr, action: pa, hand: true });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_track_row(
        &mut self,
        hdc: HDC,
        row: RECT,
        track: &Track,
        rank: Option<(usize, &str)>,
        pl_ctx: Option<(u64, u64, usize)>,
        play_action: Action,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let is_cur = self.current_track.as_ref().map(|t| t.id == track.id).unwrap_or(false);
        let is_playing = is_cur && self.audio.snapshot().is_playing;
        let hov = row.contains(self.mouse_x, self.mouse_y);

        if is_cur {
            draw_round_rect(hdc, row, 10, pal.active_row, None);
        } else if hov {
            draw_round_rect(hdc, row, 10, pal.hover, None);
        }

        // Left Rank # or Animated 3-Bar Equalizer
        let num_r = RECT::new(row.left + 4, row.top, row.left + 38, row.bottom);
        if is_playing {
            let t = self.eq_tick as f32 * 0.35;
            let h1 = 5 + ((t.sin() * 0.5 + 0.5) * 11.0) as i32;
            let h2 = 5 + (((t + 2.1).sin() * 0.5 + 0.5) * 13.0) as i32;
            let h3 = 5 + (((t + 4.2).sin() * 0.5 + 0.5) * 10.0) as i32;
            let base = row.top + 33;
            let bx = row.left + 14;
            let eq_col = if pal.is_light { rgb(206, 154, 0) } else { pal.accent };
            draw_round_rect(hdc, RECT::new(bx, base - h1, bx + 3, base), 1, eq_col, None);
            draw_round_rect(hdc, RECT::new(bx + 5, base - h2, bx + 8, base), 1, eq_col, None);
            draw_round_rect(hdc, RECT::new(bx + 10, base - h3, bx + 13, base), 1, eq_col, None);
        } else if let Some((num, prog)) = rank {
            draw_text(
                hdc,
                &num.to_string(),
                RECT::new(num_r.left, row.top + 4, num_r.right, row.bottom - if prog.is_empty() { 4 } else { 14 }),
                self.gdi.font_small,
                if is_cur { pal.accent } else { pal.dim },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            if !prog.is_empty() {
                let (sym, col) = match prog {
                    "up" => ("▲", pal.green),
                    "down" => ("▼", pal.red),
                    "new" => ("★", pal.accent),
                    _ => ("•", pal.dim),
                };
                draw_text(
                    hdc,
                    sym,
                    RECT::new(num_r.left, row.bottom - 18, num_r.right, row.bottom - 3),
                    self.gdi.font_tiny,
                    col,
                    DT_CENTER | DT_SINGLELINE,
                );
            }
        }

        // 40x40 Rounded Album Cover + Hover Scrim & Play Icon
        let cov_r = RECT::new(row.left + 42, row.top + 5, row.left + 82, row.top + 45);
        if let Some(url) = track.cover_url("100x100") {
            let key = ImgKey { url: url.clone(), size: 40, circle: false };
            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                alpha_blit(hdc, cov_r.left, cov_r.top, 40, 40, bmp, 40, 40, 255);
            } else {
                draw_round_rect(hdc, cov_r, 7, pal.card, Some(pal.border));
                self.icons.draw(hdc, IconKind::Album, cov_r.left + 20, cov_r.top + 20, 16, pal.dim);
                if !self.img_inflight.contains(&key) {
                    imgs_to_fetch.push((url, 40, false));
                }
            }
        } else {
            draw_round_rect(hdc, cov_r, 7, pal.card, Some(pal.border));
            self.icons.draw(hdc, IconKind::Album, cov_r.left + 20, cov_r.top + 20, 16, pal.dim);
        }
        if hov {
            self.icons.draw_black_veil(hdc, cov_r, 130);
            self.icons.draw(
                hdc,
                if is_playing { IconKind::Pause } else { IconKind::Play },
                cov_r.left + 20,
                cov_r.top + 20,
                14,
                C_TEXT,
            );
        }

        // Right-side controls: Offline badge, Like, Add (+), More (⋯), Duration
        let dur_r = RECT::new(row.right - 56, row.top, row.right - 10, row.bottom);
        let more_r = RECT::new(dur_r.left - 30, row.top + 9, dur_r.left - 2, row.bottom - 9);
        let add_r = RECT::new(more_r.left - 30, row.top + 9, more_r.left - 2, row.bottom - 9);
        let like_r = RECT::new(add_r.left - 32, row.top + 9, add_r.left - 4, row.bottom - 9);
        let is_offline = self.downloaded_ids.contains(&track.id);
        let dl_badge_x = like_r.left - 22;

        let show_album_col = row.width() >= 620 && !track.album_title.is_empty();
        let title_right = if show_album_col {
            row.left + (row.width() * 54) / 100 - 12
        } else if is_offline {
            dl_badge_x - 8
        } else {
            like_r.left - 10
        };

        // Title (+ Official E badge; tinted accent when Uncensored Originals mode will auto-swap it)
        let title_col = if is_cur {
            if pal.is_light { rgb(188, 136, 0) } else { pal.accent }
        } else {
            pal.text
        };
        let title_r_end = if track.explicit { title_right - 26 } else { title_right };
        draw_text(
            hdc,
            &track.title,
            RECT::new(cov_r.right + 12, row.top + 6, title_r_end, row.top + 26),
            self.gdi.font_bold,
            title_col,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if track.explicit {
            let er = RECT::new(title_right - 22, row.top + 8, title_right - 2, row.top + 23);
            let uncens_hi = self.config.uncensored_mode && !track.id.starts_with("sc:") && !track.id.starts_with("yt:");
            draw_round_rect(
                hdc,
                er,
                4,
                if uncens_hi { rgb(56, 46, 18) } else { pal.border },
                if uncens_hi { Some(pal.accent) } else { None },
            );
            draw_text(
                hdc,
                "E",
                er,
                self.gdi.font_tiny,
                if uncens_hi { pal.accent } else { pal.muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        let artist_r = RECT::new(cov_r.right + 12, row.top + 26, title_right, row.bottom - 5);
        let hov_art = track.artist_id.is_some() && artist_r.contains(self.mouse_x, self.mouse_y);
        draw_text(
            hdc,
            &track.artists,
            artist_r,
            self.gdi.font_small,
            if hov_art { pal.text } else { pal.muted },
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        // Middle Album Column (clickable!)
        let mut alb_hit = None;
        if show_album_col {
            let alb_end = if is_offline { dl_badge_x - 8 } else { like_r.left - 10 };
            let alb_r = RECT::new(title_right + 12, row.top + 8, alb_end, row.bottom - 8);
            let hov_alb = track.album_id.is_some() && alb_r.contains(self.mouse_x, self.mouse_y);
            draw_text(
                hdc,
                &track.album_title,
                alb_r,
                self.gdi.font_small,
                if hov_alb { pal.text } else { pal.muted },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if let Some(ref aid) = track.album_id {
                alb_hit = Some((alb_r, Action::OpenAlbum(aid.clone(), track.album_title.clone())));
            }
        }

        // Offline downloaded icon badge
        if is_offline {
            self.icons.draw(hdc, IconKind::Download, dl_badge_x + 8, row.top + 25, 13, pal.green);
        }

        // Action icons
        let liked = self.liked_ids.contains(&track.id);
        if liked || hov {
            let hov_lk = like_r.contains(self.mouse_x, self.mouse_y);
            self.icons.draw(
                hdc,
                if liked { IconKind::HeartFilled } else { IconKind::HeartOutline },
                like_r.left + 14,
                like_r.top + 16,
                15,
                if liked { if pal.is_light { rgb(224, 166, 0) } else { pal.accent } } else if hov_lk { pal.text } else { pal.muted },
            );
        }
        if hov {
            self.icons.draw(
                hdc,
                IconKind::Plus,
                add_r.left + 14,
                add_r.top + 16,
                14,
                if add_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.muted },
            );
            self.icons.draw(
                hdc,
                IconKind::MoreDots,
                more_r.left + 14,
                more_r.top + 16,
                14,
                if more_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted },
            );
        }

        draw_text(
            hdc,
            &track.format_duration(),
            dur_r,
            self.gdi.font_small,
            pal.dim,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );

        // Hit order: row click first, then specific sub-buttons on top (reverse scanned!)
        self.hits.push(HitZone { rect: row, action: play_action, hand: true });
        if let Some(ref aid) = track.artist_id {
            self.hits.push(HitZone {
                rect: artist_r,
                action: Action::OpenArtist(aid.clone(), track.artists.clone()),
                hand: true,
            });
        }
        if let Some((ar, aa)) = alb_hit {
            self.hits.push(HitZone { rect: ar, action: aa, hand: true });
        }
        self.hits.push(HitZone {
            rect: like_r,
            action: Action::ToggleLikeTrack(track.clone()),
            hand: true,
        });
        self.hits.push(HitZone {
            rect: add_r,
            action: Action::OpenTrackMenu(track.clone(), pl_ctx, add_r.left - 180, add_r.bottom + 4),
            hand: true,
        });
        self.hits.push(HitZone {
            rect: more_r,
            action: Action::OpenTrackMenu(track.clone(), pl_ctx, more_r.left - 180, more_r.bottom + 4),
            hand: true,
        });
    }

    fn paint_scrollbar(&self, hdc: HDC, x: i32, top: i32, bottom: i32, total_h: i32, view_h: i32) {
        if self.max_scroll_y <= 0 || total_h <= view_h {
            return;
        }
        let track_h = (bottom - top).max(20);
        let thumb_h = ((view_h as f32 / total_h as f32) * track_h as f32).max(32.0) as i32;
        let thumb_y = top
            + ((self.scroll_y as f32 / self.max_scroll_y as f32) * (track_h - thumb_h) as f32)
                as i32;
        draw_round_rect(hdc, RECT::new(x, thumb_y, x + 5, thumb_y + thumb_h), 3, rgb(66, 66, 82), None);
    }

    // =========================================================================
    // Right Drawers: Synced Karaoke Lyrics (click-to-seek!) & Queue
    // =========================================================================

    fn paint_right_drawer(
        &mut self,
        hdc: HDC,
        w: i32,
        h: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        let panel_w = 360;
        let x0 = w - panel_w;
        let show_bottom_bar = self.active_view != ActiveView::Home || self.immersive_open;
        let y_end = if show_bottom_bar { (h - BAR_H).max(0) } else { h };
        fill_rect_color(hdc, RECT::new(x0, 0, w, y_end), pal.sidebar);
        fill_rect_color(hdc, RECT::new(x0, 0, x0 + 1, y_end), pal.border);

        // Subtle ambient top tint matching playing track
        if !pal.is_light {
            alpha_blit(hdc, x0 + 1, 0, panel_w - 1, 120, self.header_glow_bmp, 220, 64, 140);
        }

        let title = match self.right_drawer {
            RightDrawer::Lyrics => "Текст песни",
            RightDrawer::Queue => "Очередь",
            RightDrawer::None => return,
        };
        draw_text(
            hdc,
            title,
            RECT::new(x0 + 18, 12, w - 46, 36),
            self.gdi.font_h2,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        if self.right_drawer == RightDrawer::Lyrics {
            if let Some(ref src) = self.lyrics_source {
                draw_text(
                    hdc,
                    src,
                    RECT::new(x0 + 18, 35, w - 134, 50),
                    self.gdi.font_tiny,
                    pal.accent,
                    DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            if self.current_track.is_some() && !self.lyrics_lines.is_empty() {
                let off_ms = self.current_lyrics_offset_ms();
                let minus_r = RECT::new(w - 130, 32, w - 98, 49);
                let plus_r = RECT::new(w - 94, 32, w - 62, 49);
                let lbl_r = RECT::new(w - 60, 32, w - 16, 49);
                draw_round_rect(hdc, minus_r, 5, if minus_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card }, Some(pal.border));
                draw_text(hdc, "-0.5", minus_r, self.gdi.font_tiny, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                draw_round_rect(hdc, plus_r, 5, if plus_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card }, Some(pal.border));
                draw_text(hdc, "+0.5", plus_r, self.gdi.font_tiny, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                if off_ms != 0 {
                    let s = format!("{:+.1}с", off_ms as f32 / 1000.0);
                    draw_round_rect(hdc, lbl_r, 5, pal.active_row, Some(pal.accent));
                    draw_text(hdc, &s, lbl_r, self.gdi.font_tiny, pal.accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    self.hits.push(HitZone { rect: lbl_r, action: Action::ShiftLyricsOffset(0), hand: true });
                }
                self.hits.push(HitZone { rect: minus_r, action: Action::ShiftLyricsOffset(-500), hand: true });
                self.hits.push(HitZone { rect: plus_r, action: Action::ShiftLyricsOffset(500), hand: true });
            }
        }
        let cls_r = RECT::new(w - 40, 18, w - 14, 44);
        self.icons.draw(
            hdc,
            IconKind::Close,
            cls_r.left + 13,
            cls_r.top + 13,
            12,
            if cls_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted },
        );
        self.hits.push(HitZone {
            rect: cls_r,
            action: if self.right_drawer == RightDrawer::Lyrics {
                Action::PlayerToggleLyrics
            } else {
                Action::PlayerToggleQueue
            },
            hand: true,
        });
        fill_rect_color(hdc, RECT::new(x0 + 16, 52, w - 16, 53), pal.border);

        match self.right_drawer {
            RightDrawer::Lyrics => self.paint_lyrics_body(hdc, x0 + 16, w - 16, 60, y_end - 12, false),
            RightDrawer::Queue => self.paint_queue_body(hdc, x0 + 14, w - 14, 60, y_end - 12, imgs_to_fetch),
            RightDrawer::None => {}
        }
    }

    fn paint_lyrics_body(&mut self, hdc: HDC, lx: i32, rx: i32, top: i32, bottom: i32, big: bool) {
        let pal = self.pal();
        let text_col = if big { C_TEXT } else { pal.text };
        let muted_col = if big { C_MUTED } else { pal.muted };
        let hov_bg = if big { C_HOVER } else { pal.hover };
        if let Some(ref st) = self.lyrics_status {
            draw_text(
                hdc,
                st,
                RECT::new(lx, top + 40, rx, top + 84),
                self.gdi.font_regular,
                muted_col,
                DT_CENTER | DT_WORDBREAK,
            );
            return;
        }
        if self.lyrics_lines.is_empty() {
            draw_text(
                hdc,
                "Включи трек, чтобы увидеть текст",
                RECT::new(lx, top + 40, rx, top + 84),
                self.gdi.font_regular,
                muted_col,
                DT_CENTER | DT_WORDBREAK,
            );
            return;
        }

        let raw_pos = self.audio.snapshot().position_ms as i64;
        let off_ms = self.current_lyrics_offset_ms();
        let pos_ms = (raw_pos + off_ms).max(0) as u64;
        let active_idx = self
            .lyrics_lines
            .iter()
            .enumerate()
            .rev()
            .find(|(_, l)| l.time_ms.map(|t| t <= pos_ms + 250).unwrap_or(false))
            .map(|(i, _)| i);

        let lines = self.lyrics_lines.clone();
        let pad_x = 8;
        let pad_y = if big { 9 } else { 6 };
        let min_h = if big { 38 } else { 28 };
        let text_w = (rx - lx - pad_x * 2).max(80);

        // Measure exact multi-line wrapped height for every lyric line so long lines NEVER clip!
        let mut row_ys: Vec<i32> = Vec::with_capacity(lines.len());
        let mut row_hs: Vec<i32> = Vec::with_capacity(lines.len());
        let mut total_h = 0i32;
        for (i, line) in lines.iter().enumerate() {
            let is_act = active_idx == Some(i);
            let font = if is_act {
                if big { self.gdi.font_lyric_big } else { self.gdi.font_lyric_active }
            } else if big {
                self.gdi.font_h2
            } else {
                self.gdi.font_regular
            };
            let measured = if line.text.trim().is_empty() {
                min_h / 2
            } else {
                let mut calc = RECT::new(0, 0, text_w, 0);
                let wide = to_wide(&line.text);
                unsafe {
                    let old_f = SelectObject(hdc, font);
                    DrawTextW(
                        hdc,
                        wide.as_ptr(),
                        (wide.len() as i32) - 1,
                        &mut calc,
                        DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT,
                    );
                    SelectObject(hdc, old_f);
                }
                (calc.bottom - calc.top + pad_y * 2).max(min_h)
            };
            row_ys.push(total_h);
            row_hs.push(measured);
            total_h += measured + if big { 6 } else { 4 };
        }

        let view_h = (bottom - top).max(1);
        let max_sc = (total_h - view_h).max(0);
        let manual_active = self
            .lyrics_manual_until
            .map(|u| Instant::now() < u)
            .unwrap_or(false);
        if let Some(ai) = active_idx {
            if !manual_active {
                let target = row_ys[ai] + row_hs[ai] / 2 - view_h / 3;
                self.lyrics_scroll = target.clamp(0, max_sc);
            } else {
                self.lyrics_scroll = self.lyrics_scroll.clamp(0, max_sc);
            }
        } else {
            self.lyrics_scroll = self.lyrics_scroll.clamp(0, max_sc);
        }

        let saved = unsafe { SaveDC(hdc) };
        unsafe { IntersectClipRect(hdc, lx, top, rx, bottom) };

        for (i, line) in lines.iter().enumerate() {
            let rh = row_hs[i];
            let ly = top + row_ys[i] - self.lyrics_scroll;
            if ly + rh < top || ly > bottom {
                continue;
            }
            let r = RECT::new(lx, ly, rx, ly + rh);
            let is_act = active_idx == Some(i);
            let is_past = active_idx.map(|a| i < a).unwrap_or(false);
            let hov = line.time_ms.is_some() && r.contains(self.mouse_x, self.mouse_y);
            if hov {
                draw_round_rect(hdc, r, 8, hov_bg, None);
            }
            let col = if is_act {
                if !big && pal.is_light { rgb(188, 134, 0) } else { C_ACCENT }
            } else if hov {
                text_col
            } else if is_past {
                if big { rgb(122, 122, 138) } else { pal.dim }
            } else if big {
                rgb(184, 184, 200)
            } else {
                pal.muted
            };
            let font = if is_act {
                if big { self.gdi.font_lyric_big } else { self.gdi.font_lyric_active }
            } else if big {
                self.gdi.font_h2
            } else {
                self.gdi.font_regular
            };
            draw_text(
                hdc,
                &line.text,
                RECT::new(r.left + pad_x, r.top + pad_y, r.right - pad_x, r.bottom - pad_y),
                font,
                col,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
            );
            self.lyric_row_hits.push((r, line.text.clone()));
            if let Some(ms) = line.time_ms {
                self.hits.push(HitZone { rect: r, action: Action::SeekToMs(ms), hand: true });
            }
        }
        unsafe { RestoreDC(hdc, saved) };
    }

    fn paint_queue_body(
        &mut self,
        hdc: HDC,
        lx: i32,
        rx: i32,
        top: i32,
        bottom: i32,
        imgs_to_fetch: &mut Vec<(String, i32, bool)>,
    ) {
        let pal = self.pal();
        if self.queue.is_empty() {
            draw_text(
                hdc,
                "Очередь пуста",
                RECT::new(lx, top + 40, rx, top + 70),
                self.gdi.font_regular,
                pal.muted,
                DT_CENTER | DT_SINGLELINE,
            );
            return;
        }
        let saved = unsafe { SaveDC(hdc) };
        unsafe { IntersectClipRect(hdc, lx, top, rx, bottom) };

        let q = self.queue.clone();
        let row_h = 48;
        let max_sc = ((q.len() as i32) * row_h - (bottom - top)).max(0);
        self.queue_scroll_y = self.queue_scroll_y.clamp(0, max_sc);

        for (i, tr) in q.iter().enumerate() {
            let ry = top + (i as i32) * row_h - self.queue_scroll_y;
            if ry + row_h < top || ry > bottom {
                continue;
            }
            let r = RECT::new(lx, ry, rx, ry + row_h - 4);
            let is_cur = i == self.queue_index;
            let is_dragged = self.drag_queue_active && self.dragging_queue_idx == Some(i);
            let hov = !self.drag_queue_active && r.contains(self.mouse_x, self.mouse_y);
            if is_dragged {
                draw_round_rect(hdc, r, 8, pal.card_hov, Some(pal.accent));
            } else if is_cur {
                draw_round_rect(hdc, r, 8, pal.active_row, None);
            } else if hov {
                draw_round_rect(hdc, r, 8, pal.hover, None);
            }
            let cov_r = RECT::new(r.left + 6, r.top + 4, r.left + 42, r.top + 40);
            if let Some(url) = tr.cover_url("100x100") {
                let key = ImgKey { url: url.clone(), size: 36, circle: false };
                if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                    alpha_blit(hdc, cov_r.left, cov_r.top, 36, 36, bmp, 36, 36, 255);
                } else {
                    draw_round_rect(hdc, cov_r, 6, pal.card, Some(pal.border));
                    if !self.img_inflight.contains(&key) {
                        imgs_to_fetch.push((url, 36, false));
                    }
                }
            } else {
                draw_round_rect(hdc, cov_r, 6, pal.card, Some(pal.border));
            }
            draw_text(
                hdc,
                &tr.title,
                RECT::new(cov_r.right + 10, r.top + 4, r.right - 8, r.top + 22),
                self.gdi.font_bold,
                if is_cur { if pal.is_light { rgb(188, 134, 0) } else { pal.accent } } else { pal.text },
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                &tr.artists,
                RECT::new(cov_r.right + 10, r.top + 22, r.right - 8, r.bottom - 4),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.queue_row_rects.push((i, r));
            if self.drag_queue_active && self.drag_queue_target == Some(i) {
                fill_rect_color(hdc, RECT::new(lx + 4, ry - 2, rx - 4, ry + 1), pal.accent);
            }
            self.hits.push(HitZone { rect: r, action: Action::QueueJump(i), hand: true });
        }
        unsafe { RestoreDC(hdc, saved) };
    }

    // =========================================================================
    // Immersive Full-Window Now-Playing & Karaoke Overlay (click player cover!)
    // =========================================================================

    fn current_lyrics_offset_ms(&self) -> i64 {
        self.current_track
            .as_ref()
            .and_then(|t| self.config.lyrics_offsets_ms.get(&t.id).copied())
            .unwrap_or(0)
    }

    fn paint_immersive_overlay(&mut self, hdc: HDC, w: i32, h: i32) {
        let y_end = (h - BAR_H).max(0);
        // Fullscreen hit blocker FIRST so clicks NEVER leak through to underlying tracks/wheel!
        self.hits.push(HitZone {
            rect: RECT::new(0, 0, w, y_end),
            action: Action::NoOp,
            hand: false,
        });

        // Clear full height to pure black so sidebar never peeks through the 6px gap above the player capsule
        fill_rect_color(hdc, RECT::new(0, 0, w, h), rgb(0, 0, 0));
        fill_rect_color(hdc, RECT::new(0, 0, w, y_end), rgb(6, 6, 8));
        // Full ambient aurora backdrop tinted with current track cover!
        alpha_blit(hdc, 0, 0, w, y_end, self.aurora_bmp, self.aurora_w, self.aurora_h, 130);
        self.icons.draw_black_veil(hdc, RECT::new(0, 0, w, y_end), 125);

        // Close button top-right
        let cls_r = RECT::new(w - 56, 20, w - 20, 56);
        draw_glass_pill(
            hdc,
            cls_r,
            18.0,
            (255, 255, 255),
            if cls_r.contains(self.mouse_x, self.mouse_y) { 48 } else { 26 },
            50,
        );
        self.icons.draw(hdc, IconKind::Close, cls_r.left + 18, cls_r.top + 18, 14, C_TEXT);
        self.hits.push(HitZone { rect: cls_r, action: Action::ToggleImmersive, hand: true });

        let left_w = (w * 42) / 100;
        let cov_sz = 240.min((y_end - 220).max(140)).min(left_w - 60);
        let cov_x = (left_w - cov_sz) / 2;
        let cov_y = (y_end - cov_sz - 104) / 2;
        let cov_r = RECT::new(cov_x, cov_y, cov_x + cov_sz, cov_y + cov_sz);

        // Live audio-reactive swirling Wave orb softly glowing behind the album cover!
        let orb_sz = (cov_sz + 180).min(left_w + 60);
        alpha_blit(
            hdc,
            cov_x + cov_sz / 2 - orb_sz / 2,
            cov_y + cov_sz / 2 - orb_sz / 2,
            orb_sz,
            orb_sz,
            self.wave_blob.bmp,
            self.wave_blob.w,
            self.wave_blob.h,
            190,
        );

        if !self.player_cover_bmp.is_null() {
            alpha_blit(
                hdc,
                cov_r.left,
                cov_r.top,
                cov_sz,
                cov_sz,
                self.player_cover_bmp,
                self.player_cover_w,
                self.player_cover_h,
                255,
            );
        } else {
            draw_round_rect(hdc, cov_r, 18, C_CARD, Some(C_BORDER));
            self.icons.draw(hdc, IconKind::Album, cov_x + cov_sz / 2, cov_y + cov_sz / 2, 64, C_MUTED);
        }

        if let Some(tr) = self.current_track.clone() {
            // Clickable Track Title -> opens Album / EP!
            let title_r = RECT::new(28, cov_r.bottom + 20, left_w - 28, cov_r.bottom + 56);
            let can_album = tr.album_id.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
            let hov_title = can_album && title_r.contains(self.mouse_x, self.mouse_y);
            draw_text(
                hdc,
                &tr.title,
                title_r,
                self.gdi.font_h1,
                if hov_title { C_ACCENT } else { C_TEXT },
                DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if can_album {
                self.hits.push(HitZone {
                    rect: title_r,
                    action: Action::OpenTrackAlbum(tr.clone()),
                    hand: true,
                });
            }

            // Clickable Artist(s) -> opens Artist directly or Multi-Artist Picker if 2+!
            let art_r = RECT::new(28, cov_r.bottom + 58, left_w - 28, cov_r.bottom + 84);
            let has_artists = !tr.artist_list.is_empty() || tr.artist_id.is_some();
            let hov_art = has_artists && art_r.contains(self.mouse_x, self.mouse_y);
            draw_text(
                hdc,
                &tr.artists,
                art_r,
                self.gdi.font_h2,
                if hov_art { C_ACCENT } else { rgb(206, 206, 222) },
                DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if has_artists {
                let px = (art_r.left + art_r.right) / 2 - 110;
                let py = art_r.bottom + 6;
                self.hits.push(HitZone {
                    rect: art_r,
                    action: Action::OpenTrackArtists(tr.clone(), px, py),
                    hand: true,
                });
            }

            if !tr.album_title.is_empty() && can_album {
                let alb_r = RECT::new(28, cov_r.bottom + 86, left_w - 28, cov_r.bottom + 106);
                let hov_alb = alb_r.contains(self.mouse_x, self.mouse_y);
                draw_text(
                    hdc,
                    &format!("Альбом: {}", tr.album_title),
                    alb_r,
                    self.gdi.font_small,
                    if hov_alb { C_TEXT } else { C_MUTED },
                    DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                self.hits.push(HitZone {
                    rect: alb_r,
                    action: Action::OpenTrackAlbum(tr),
                    hand: true,
                });
            }
        }

        // Right Side: Large Interactive Synced Karaoke Lyrics + Sync Offset Controls
        let lyr_hdr = match &self.lyrics_source {
            Some(src) => format!("ТЕКСТ ПЕСНИ · {src}"),
            None => "ТЕКСТ ПЕСНИ · КЛИК ПО СТРОКЕ = ПЕРЕМОТКА".to_string(),
        };
        draw_text(
            hdc,
            &lyr_hdr,
            RECT::new(left_w + 16, 26, w - 220, 48),
            self.gdi.font_tiny,
            C_MUTED,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if self.current_track.is_some() && !self.lyrics_lines.is_empty() {
            let off_ms = self.current_lyrics_offset_ms();
            let minus_r = RECT::new(w - 210, 26, w - 166, 48);
            let plus_r = RECT::new(w - 160, 26, w - 116, 48);
            draw_round_rect(hdc, minus_r, 8, if minus_r.contains(self.mouse_x, self.mouse_y) { rgb(52, 52, 58) } else { rgb(28, 28, 34) }, Some(C_BORDER));
            draw_text(hdc, "-0.5с", minus_r, self.gdi.font_tiny, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            draw_round_rect(hdc, plus_r, 8, if plus_r.contains(self.mouse_x, self.mouse_y) { rgb(52, 52, 58) } else { rgb(28, 28, 34) }, Some(C_BORDER));
            draw_text(hdc, "+0.5с", plus_r, self.gdi.font_tiny, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: minus_r, action: Action::ShiftLyricsOffset(-500), hand: true });
            self.hits.push(HitZone { rect: plus_r, action: Action::ShiftLyricsOffset(500), hand: true });
            if off_ms != 0 {
                let rst_r = RECT::new(w - 110, 26, w - 66, 48);
                let s = format!("{:+.1}с", off_ms as f32 / 1000.0);
                draw_round_rect(hdc, rst_r, 8, rgb(42, 38, 18), Some(C_ACCENT));
                draw_text(hdc, &s, rst_r, self.gdi.font_tiny, C_ACCENT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: rst_r, action: Action::ShiftLyricsOffset(0), hand: true });
            }
        }
        self.paint_lyrics_body(hdc, left_w + 16, w - 32, 62, y_end - 24, true);
    }

    // =========================================================================
    // Bottom Player Bar (Official Yandex Music Top-Edge Seek Bar + Vector Icons)
    // =========================================================================

    fn paint_mini_player(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        fill_rect_color(hdc, RECT::new(0, 0, w, h), pal.bar);

        let snap = self.audio.snapshot();
        let dur = snap
            .duration_ms
            .max(self.current_track.as_ref().map(|t| t.duration_ms).unwrap_or(0));
        let prog = if dur > 0 {
            (snap.position_ms as f32 / dur as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Top seek bar
        let seek_hit = RECT::new(0, 0, w, 10);
        self.seek_bar_rect = seek_hit;
        fill_rect_color(hdc, RECT::new(0, 0, w, 4), pal.border);
        let fill_w = (w as f32 * prog) as i32;
        if fill_w > 0 {
            fill_rect_color(hdc, RECT::new(0, 0, fill_w, 4), pal.accent);
        }

        // Cover 62x62
        let cov_r = RECT::new(12, 16, 74, 78);
        if !self.player_cover_bmp.is_null() {
            alpha_blit(
                hdc,
                cov_r.left,
                cov_r.top,
                62,
                62,
                self.player_cover_bmp,
                self.player_cover_w,
                self.player_cover_h,
                255,
            );
        } else {
            draw_round_rect(hdc, cov_r, 10, pal.card, Some(pal.border));
            self.icons.draw(hdc, IconKind::Album, cov_r.left + 31, cov_r.top + 31, 24, pal.dim);
        }

        // Restore full window button top-right
        let exp_r = RECT::new(w - 36, 12, w - 10, 38);
        if exp_r.contains(self.mouse_x, self.mouse_y) {
            draw_round_rect(hdc, exp_r, 7, pal.hover, None);
        }
        self.icons.draw(hdc, IconKind::Expand, exp_r.left + 13, exp_r.top + 13, 14, pal.text);
        self.hits.push(HitZone {
            rect: exp_r,
            action: Action::ToggleMiniPlayer,
            hand: true,
        });

        // Track title & artist
        if let Some(ref tr) = self.current_track {
            draw_text(
                hdc,
                &tr.title,
                RECT::new(84, 14, w - 42, 34),
                self.gdi.font_bold,
                pal.text,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                &tr.artists,
                RECT::new(84, 34, w - 42, 50),
                self.gdi.font_small,
                pal.muted,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        } else {
            draw_text(
                hdc,
                "Яндекс Музыка · Мини-плеер",
                RECT::new(84, 22, w - 42, 42),
                self.gdi.font_bold,
                pal.muted,
                DT_LEFT | DT_SINGLELINE,
            );
        }

        // Transport controls row
        let cy = 68;
        let prev_r = RECT::new(84, cy - 15, 114, cy + 15);
        let play_r = RECT::new(120, cy - 17, 154, cy + 17);
        let next_r = RECT::new(160, cy - 15, 190, cy + 15);
        let like_r = RECT::new(198, cy - 15, 228, cy + 15);

        self.icons.draw(hdc, IconKind::Prev, prev_r.left + 15, cy, 15, pal.text);
        draw_aa_circle(hdc, play_r.left + 17, cy, 17, pal.accent);
        self.icons.draw(
            hdc,
            if snap.is_playing { IconKind::Pause } else { IconKind::Play },
            play_r.left + if snap.is_playing { 17 } else { 18 },
            cy,
            14,
            pal.black,
        );
        self.icons.draw(hdc, IconKind::Next, next_r.left + 15, cy, 15, pal.text);
        let liked = self
            .current_track
            .as_ref()
            .map(|t| self.liked_ids.contains(&t.id))
            .unwrap_or(false);
        self.icons.draw(
            hdc,
            if liked { IconKind::HeartFilled } else { IconKind::HeartOutline },
            like_r.left + 15,
            cy,
            15,
            if liked { pal.accent } else { pal.muted },
        );

        let time_txt = format!("{} / {}", format_ms(snap.position_ms), format_ms(dur));
        draw_text(
            hdc,
            &time_txt,
            RECT::new(234, cy - 10, w - 12, cy + 10),
            self.gdi.font_tiny,
            pal.muted,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );

        self.hits.push(HitZone { rect: prev_r, action: Action::PlayerPrev, hand: true });
        self.hits.push(HitZone { rect: play_r, action: Action::PlayerTogglePlay, hand: true });
        self.hits.push(HitZone { rect: next_r, action: Action::PlayerNext, hand: true });
        self.hits.push(HitZone { rect: like_r, action: Action::PlayerToggleLike, hand: true });
    }

    fn paint_player_bar(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        // Official 2026 Floating Rounded Progress-Filled Capsule (1:1 with v5.133.2!)
        let bar_l = if self.immersive_open { 12 } else { SIDEBAR_W + 6 };
        let bar_r = w - 8;
        let y0 = (h - BAR_H + 4).max(0);
        let y1 = h - 8;
        let cap_r = RECT::new(bar_l, y0, bar_r, y1);
        let cap_w = cap_r.width().max(1);

        let snap = self.audio.snapshot();
        let dur = snap
            .duration_ms
            .max(self.current_track.as_ref().map(|t| t.duration_ms).unwrap_or(0));
        let prog = if dur > 0 {
            (snap.position_ms as f32 / dur as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Base dark capsule + filled played left half clipped smoothly inside the rounded rect!
        draw_round_rect(hdc, cap_r, 14, pal.bar, if pal.is_light { Some(pal.border) } else { None });
        let played_w = (cap_w as f32 * prog) as i32;
        if played_w > 6 {
            let saved = unsafe { SaveDC(hdc) };
            unsafe { IntersectClipRect(hdc, cap_r.left, cap_r.top, cap_r.left + played_w, cap_r.bottom) };
            draw_round_rect(hdc, cap_r, 14, pal.bar_played, None);
            unsafe { RestoreDC(hdc, saved) };
        }

        // Top interactive scrub strip along the capsule (plus hover timestamp tooltip!)
        let seek_hit = RECT::new(cap_r.left, cap_r.top - 2, cap_r.right, cap_r.top + 14);
        self.seek_bar_rect = seek_hit;
        let hov_seek = self.dragging_seek || seek_hit.contains(self.mouse_x, self.mouse_y);
        if hov_seek && dur > 0 {
            fill_rect_color(hdc, RECT::new(cap_r.left + 8, cap_r.top, cap_r.left + played_w.max(8), cap_r.top + 3), pal.accent);
            let ratio = ((self.mouse_x - cap_r.left) as f32 / cap_w as f32).clamp(0.0, 1.0);
            let hover_ms = (dur as f64 * ratio as f64) as u64;
            let tx = self.mouse_x.clamp(cap_r.left + 28, cap_r.right - 28);
            let tip_r = RECT::new(tx - 24, cap_r.top - 26, tx + 24, cap_r.top - 4);
            draw_round_rect(hdc, tip_r, 6, pal.card, Some(pal.border));
            draw_text(
                hdc,
                &format_ms(hover_ms),
                tip_r,
                self.gdi.font_tiny,
                pal.text,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let cy = (y0 + y1) / 2;

        // --- Left Block: 52x52 Cover + Title + (E) + ••• + Artist ---
        let cov_r = RECT::new(cap_r.left + 10, cy - 26, cap_r.left + 62, cy + 26);
        let cur_track = self
            .current_track
            .clone()
            .or_else(|| self.config.history.first().cloned().map(Track::from))
            .or_else(|| self.wave_tracks.first().cloned());
        if !self.player_cover_bmp.is_null() {
            alpha_blit(
                hdc,
                cov_r.left,
                cov_r.top,
                52,
                52,
                self.player_cover_bmp,
                self.player_cover_w,
                self.player_cover_h,
                255,
            );
        } else if let Some(url) = cur_track.as_ref().and_then(|t| t.cover_url("100x100")) {
            let key = ImgKey { url: url.clone(), size: 52, circle: false };
            if let Some(&(bmp, _)) = self.img_cache.get(&key) {
                alpha_blit(hdc, cov_r.left, cov_r.top, 52, 52, bmp, 52, 52, 255);
            } else {
                draw_round_rect(hdc, cov_r, 9, pal.card, Some(pal.border));
                self.icons.draw(hdc, IconKind::Starburst, cov_r.left + 26, cov_r.top + 26, 20, pal.accent);
                self.request_img(url, 52, false);
            }
        } else {
            draw_round_rect(hdc, cov_r, 9, pal.card, Some(pal.border));
            self.icons.draw(hdc, IconKind::Starburst, cov_r.left + 26, cov_r.top + 26, 20, pal.accent);
        }
        if cov_r.contains(self.mouse_x, self.mouse_y) && self.current_track.is_some() {
            self.icons.draw_black_veil(hdc, cov_r, 128);
            self.icons.draw(hdc, IconKind::Expand, cov_r.left + 26, cov_r.top + 26, 16, C_TEXT);
        }
        if self.current_track.is_some() {
            self.hits.push(HitZone { rect: cov_r, action: Action::ToggleImmersive, hand: true });
        }

        let cx = (cap_r.left + cap_r.right) / 2;
        let left_end = (cx - 146).max(cov_r.right + 120);
        if let Some(tr) = cur_track {
            let more_r = RECT::new(left_end - 28, cy - 22, left_end, cy + 2);
            let title_r = RECT::new(cov_r.right + 12, cy - 20, more_r.left - 4, cy + 1);
            let can_album = tr.album_id.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
            let hov_title = can_album && title_r.contains(self.mouse_x, self.mouse_y);
            draw_text(
                hdc,
                &tr.title,
                title_r,
                self.gdi.font_bold,
                if hov_title { pal.accent } else { pal.text },
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if can_album {
                self.hits.push(HitZone {
                    rect: title_r,
                    action: Action::OpenTrackAlbum(tr.clone()),
                    hand: true,
                });
            }
            self.icons.draw(
                hdc,
                IconKind::MoreDots,
                more_r.left + 14,
                cy - 10,
                14,
                if more_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted },
            );
            self.hits.push(HitZone {
                rect: more_r,
                action: Action::OpenTrackMenu(tr.clone(), None, more_r.left, y0 - 320),
                hand: true,
            });
            let art_r = RECT::new(cov_r.right + 12, cy + 2, left_end - 4, cy + 20);
            let has_artists = !tr.artist_list.is_empty() || tr.artist_id.is_some();
            draw_text(
                hdc,
                &tr.artists,
                art_r,
                self.gdi.font_small,
                if has_artists && art_r.contains(self.mouse_x, self.mouse_y) {
                    pal.accent
                } else {
                    pal.muted
                },
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            if has_artists {
                self.hits.push(HitZone {
                    rect: art_r,
                    action: Action::OpenTrackArtists(tr, art_r.left, y0 - 120),
                    hand: true,
                });
            }
        } else {
            draw_text(
                hdc,
                "Трек не выбран",
                RECT::new(cov_r.right + 14, cy - 12, left_end, cy + 12),
                self.gdi.font_regular,
                pal.dim,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // --- Center Block (Official 2026 Order): [💔] [🔀] [⏮] [● PLAY] [⏭] [🔁] [♡] ---
        let play_r = RECT::new(cx - 21, cy - 21, cx + 21, cy + 21);
        let prev_r = RECT::new(cx - 58, cy - 16, cx - 26, cy + 16);
        let next_r = RECT::new(cx + 26, cy - 16, cx + 58, cy + 16);
        let shuf_r = RECT::new(cx - 94, cy - 16, cx - 62, cy + 16);
        let rep_r = RECT::new(cx + 62, cy - 16, cx + 94, cy + 16);
        let dis_r = RECT::new(cx - 130, cy - 16, cx - 98, cy + 16);
        let lk_r = RECT::new(cx + 98, cy - 16, cx + 130, cy + 16);

        let liked = self.current_track.as_ref().map(|t| self.liked_ids.contains(&t.id)).unwrap_or(false);
        self.icons.draw(hdc, IconKind::Dislike, dis_r.left + 16, cy, 15, if dis_r.contains(self.mouse_x, self.mouse_y) { pal.red } else { pal.muted });
        self.icons.draw(hdc, IconKind::Shuffle, shuf_r.left + 16, cy, 15, if self.shuffle { pal.accent } else if shuf_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.icons.draw(hdc, IconKind::Prev, prev_r.left + 16, cy, 16, if prev_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.text });

        draw_aa_circle(hdc, cx, cy, 21, if play_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent });
        self.icons.draw(
            hdc,
            if snap.is_playing { IconKind::Pause } else { IconKind::Play },
            if snap.is_playing { cx } else { cx + 2 },
            cy,
            17,
            pal.black,
        );

        self.icons.draw(hdc, IconKind::Next, next_r.left + 16, cy, 16, if next_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.text });
        let rep_icon = if self.repeat_mode == RepeatMode::One { IconKind::RepeatOne } else { IconKind::Repeat };
        self.icons.draw(hdc, rep_icon, rep_r.left + 16, cy, 15, if self.repeat_mode != RepeatMode::Off { pal.accent } else if rep_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.icons.draw(hdc, if liked { IconKind::HeartFilled } else { IconKind::HeartOutline }, lk_r.left + 16, cy, 16, if liked { pal.accent } else if lk_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });

        self.hits.push(HitZone { rect: dis_r, action: Action::PlayerDislikeCurrent, hand: true });
        self.hits.push(HitZone { rect: shuf_r, action: Action::PlayerToggleShuffle, hand: true });
        self.hits.push(HitZone { rect: prev_r, action: Action::PlayerPrev, hand: true });
        self.hits.push(HitZone { rect: play_r, action: Action::PlayerTogglePlay, hand: true });
        self.hits.push(HitZone { rect: next_r, action: Action::PlayerNext, hand: true });
        self.hits.push(HitZone { rect: rep_r, action: Action::PlayerCycleRepeat, hand: true });
        self.hits.push(HitZone { rect: lk_r, action: Action::PlayerToggleLike, hand: true });

        // --- Right Block: Volume, Mini, EQ, SleepTimer, Queue, Lyrics, HQ Badge ---
        let vol_r = RECT::new(cap_r.right - 78, cy - 8, cap_r.right - 14, cy + 8);
        self.vol_bar_rect = vol_r;
        fill_rect_color(hdc, RECT::new(vol_r.left, cy - 2, vol_r.right, cy + 2), pal.border);
        let vw = ((vol_r.width() as f32) * self.config.volume.clamp(0.0, 1.0)) as i32;
        if vw > 0 {
            fill_rect_color(hdc, RECT::new(vol_r.left, cy - 2, vol_r.left + vw, cy + 2), pal.accent);
        }
        draw_aa_circle(hdc, vol_r.left + vw, cy, 5, pal.text);

        let mute_r = RECT::new(vol_r.left - 28, cy - 16, vol_r.left - 2, cy + 16);
        self.icons.draw(hdc, if self.muted || self.config.volume <= 0.01 { IconKind::VolumeMute } else { IconKind::VolumeHigh }, mute_r.left + 13, cy, 15, if mute_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.hits.push(HitZone { rect: mute_r, action: Action::PlayerToggleMute, hand: true });

        let mini_r = RECT::new(mute_r.left - 28, cy - 16, mute_r.left - 2, cy + 16);
        self.icons.draw(hdc, IconKind::MiniPlayer, mini_r.left + 13, cy, 15, if mini_r.contains(self.mouse_x, self.mouse_y) { pal.accent } else { pal.muted });
        self.hits.push(HitZone { rect: mini_r, action: Action::ToggleMiniPlayer, hand: true });

        let eq_r = RECT::new(mini_r.left - 28, cy - 16, mini_r.left - 2, cy + 16);
        self.icons.draw(hdc, IconKind::Eq, eq_r.left + 13, cy, 15, if self.eq_is_active() { pal.accent } else if eq_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.hits.push(HitZone { rect: eq_r, action: Action::OpenEqModal, hand: true });

        let tm_r = RECT::new(eq_r.left - 28, cy - 16, eq_r.left - 2, cy + 16);
        self.icons.draw(hdc, IconKind::Timer, tm_r.left + 13, cy, 15, if self.sleep_timer != SleepTimerMode::Off { pal.accent } else if tm_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.hits.push(HitZone { rect: tm_r, action: Action::OpenSleepTimerModal, hand: true });

        let q_r = RECT::new(tm_r.left - 28, cy - 16, tm_r.left - 2, cy + 16);
        self.icons.draw(hdc, IconKind::Queue, q_r.left + 13, cy, 15, if self.right_drawer == RightDrawer::Queue { pal.accent } else if q_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.hits.push(HitZone { rect: q_r, action: Action::PlayerToggleQueue, hand: true });

        let lyr_r = RECT::new(q_r.left - 28, cy - 16, q_r.left - 2, cy + 16);
        self.icons.draw(hdc, IconKind::Lyrics, lyr_r.left + 13, cy, 15, if self.right_drawer == RightDrawer::Lyrics { pal.accent } else if lyr_r.contains(self.mouse_x, self.mouse_y) { pal.text } else { pal.muted });
        self.hits.push(HitZone { rect: lyr_r, action: Action::PlayerToggleLyrics, hand: true });

        // Compact HQ/FLAC/OFFLINE badge when width allows
        if lyr_r.left - lk_r.right >= 66 {
            let hq_label = if !self.current_badge.is_empty() {
                self.current_badge.as_str()
            } else if self.config.prefer_flac {
                "FLAC"
            } else {
                "MP3"
            };
            let hq_r = RECT::new(lyr_r.left - 58, cy - 11, lyr_r.left - 4, cy + 11);
            let hq_sp = self.config.prefer_flac || self.current_badge.starts_with("OFFLINE") || self.current_badge == "ORIG";
            draw_round_rect(hdc, hq_r, 6, if hq_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card }, Some(if hq_sp { pal.accent } else { pal.border }));
            draw_text(hdc, hq_label, hq_r, self.gdi.font_tiny, if self.current_badge.starts_with("OFFLINE") { pal.green } else if hq_sp { pal.accent } else { pal.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: hq_r, action: Action::PlayerToggleFlac, hand: true });
        }
    }

    // =========================================================================
    // Modals & Context Menu (Official Rounded Chrome)
    // =========================================================================

    fn paint_modal(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        self.icons.draw_black_veil(hdc, RECT::new(0, 0, w, h), 175);
        self.hits.push(HitZone {
            rect: RECT::new(0, 0, w, h),
            action: Action::ModalCancel,
            hand: false,
        });

        match self.modal.clone() {
            ActiveModal::WaveSettings => self.paint_wave_settings_modal(hdc, w, h),
            ActiveModal::Equalizer => self.paint_eq_modal(hdc, w, h),
            ActiveModal::SleepTimer => self.paint_sleep_timer_modal(hdc, w, h),
            ActiveModal::AppSettings => self.paint_app_settings_modal(hdc, w, h),
            ActiveModal::CreatePlaylist => self.paint_text_modal(
                hdc,
                w,
                h,
                "Новый плейлист",
                "Придумай название для плейлиста",
                "Создать",
            ),
            ActiveModal::RenamePlaylist { .. } => self.paint_text_modal(
                hdc,
                w,
                h,
                "Переименовать плейлист",
                "Новое название плейлиста",
                "Сохранить",
            ),
            ActiveModal::DeletePlaylistConfirm { title, .. } => {
                let mw = 390;
                let mh = 166;
                let mx = (w - mw) / 2;
                let my = (h - mh) / 2;
                let card = RECT::new(mx, my, mx + mw, my + mh);
                draw_round_rect(hdc, card, 16, pal.sidebar, Some(pal.border));
                self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });

                draw_text(
                    hdc,
                    "Удалить плейлист?",
                    RECT::new(mx + 24, my + 22, mx + mw - 24, my + 50),
                    self.gdi.font_h2,
                    pal.text,
                    DT_LEFT | DT_SINGLELINE,
                );
                draw_text(
                    hdc,
                    &format!("Плейлист «{title}» будет удалён без возможности восстановления."),
                    RECT::new(mx + 24, my + 56, mx + mw - 24, my + 98),
                    self.gdi.font_small,
                    pal.muted,
                    DT_LEFT | DT_WORDBREAK,
                );
                let cancel_r = RECT::new(mx + mw - 210, my + mh - 50, mx + mw - 118, my + mh - 16);
                let del_r = RECT::new(mx + mw - 110, my + mh - 50, mx + mw - 22, my + mh - 16);
                draw_round_rect(
                    hdc,
                    cancel_r,
                    10,
                    if cancel_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
                    Some(pal.border),
                );
                draw_text(hdc, "Отмена", cancel_r, self.gdi.font_bold, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                draw_round_rect(hdc, del_r, 10, pal.red, None);
                draw_text(hdc, "Удалить", del_r, self.gdi.font_bold, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.push(HitZone { rect: cancel_r, action: Action::ModalCancel, hand: true });
                self.hits.push(HitZone { rect: del_r, action: Action::ModalConfirm, hand: true });
            }
            ActiveModal::None => {}
        }
    }

    fn paint_eq_modal(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        let mw = 560.min(w - 40);
        let mh = 534.min(h - 28);
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        let card = RECT::new(mx, my, mx + mw, my + mh);
        draw_round_rect(hdc, card, 18, pal.sidebar, Some(pal.border));
        self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });

        draw_text(
            hdc,
            "Эквалайзер и Эффекты (DSP)",
            RECT::new(mx + 26, my + 18, mx + mw - 60, my + 48),
            self.gdi.font_h1,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let cls_r = RECT::new(mx + mw - 46, my + 20, mx + mw - 18, my + 48);
        self.icons.draw(hdc, IconKind::Close, cls_r.left + 14, cls_r.top + 14, 13, pal.muted);
        self.hits.push(HitZone { rect: cls_r, action: Action::ModalCancel, hand: true });

        // Preset Pills
        let lx = mx + 26;
        let rx = mx + mw - 26;
        let mut px = lx;
        let mut py = my + 60;
        for (idx, (name, _)) in EQ_PRESETS.iter().enumerate() {
            let pw = (name.chars().count() as i32) * 8 + 22;
            if px + pw > rx {
                px = lx;
                py += 34;
            }
            let r = RECT::new(px, py, px + pw, py + 28);
            let act = self.config.eq_preset as usize == idx;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                14,
                if act { pal.accent } else if hov { pal.card_hov } else { pal.card },
                if !act && pal.is_light { Some(pal.border) } else { None },
            );
            draw_text(
                hdc,
                name,
                r,
                self.gdi.font_small,
                if act { pal.black } else { pal.text },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: r, action: Action::SelectEqPreset(idx), hand: true });
            px += pw + 8;
        }

        // 5 Vertical Interactive Sliders (-12..+12 dB)
        let sl_top = py + 52;
        let sl_bot = my + mh - 178;
        let sl_h = (sl_bot - sl_top).max(76);
        let mid_y = sl_top + sl_h / 2;

        // Zero dB reference line
        fill_rect_color(hdc, RECT::new(lx + 10, mid_y, rx - 10, mid_y + 1), pal.border);
        draw_text(hdc, "+12", RECT::new(lx - 6, sl_top - 8, lx + 24, sl_top + 8), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        draw_text(hdc, "0 дБ", RECT::new(lx - 6, mid_y - 8, lx + 26, mid_y + 8), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        draw_text(hdc, "-12", RECT::new(lx - 6, sl_bot - 8, lx + 24, sl_bot + 8), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);

        let area_l = lx + 34;
        let col_w = (rx - area_l) / 5;
        for i in 0..5 {
            let cx = area_l + i as i32 * col_w + col_w / 2;
            let hit_r = RECT::new(cx - 24, sl_top - 10, cx + 24, sl_bot + 10);
            self.eq_slider_rects[i] = hit_r;

            let db = self.config.eq_bands[i].clamp(-12.0, 12.0);
            let norm = (12.0 - db) / 24.0;
            let knob_y = sl_top + (norm * sl_h as f32) as i32;

            // Track rail
            draw_round_rect(hdc, RECT::new(cx - 3, sl_top, cx + 3, sl_bot), 3, pal.border, None);
            // Active fill from 0 dB center to knob
            let fy1 = knob_y.min(mid_y);
            let fy2 = knob_y.max(mid_y);
            if fy2 > fy1 {
                draw_round_rect(hdc, RECT::new(cx - 3, fy1, cx + 3, fy2), 3, pal.accent, None);
            }
            // Knob
            let hov_k = hit_r.contains(self.mouse_x, self.mouse_y) || self.dragging_eq_band == Some(i);
            draw_aa_circle(hdc, cx, knob_y, if hov_k { 9 } else { 7 }, pal.accent);
            draw_aa_circle(hdc, cx, knob_y, 3, pal.black);

            // dB value top + frequency bottom
            draw_text(
                hdc,
                &format!("{db:+.1}"),
                RECT::new(cx - 28, sl_top - 24, cx + 28, sl_top - 8),
                self.gdi.font_tiny,
                if db.abs() >= 0.1 { if pal.is_light { pal.text } else { pal.accent } } else { pal.muted },
                DT_CENTER | DT_SINGLELINE,
            );
            draw_text(
                hdc,
                EQ_LABELS[i],
                RECT::new(cx - 32, sl_bot + 10, cx + 32, sl_bot + 26),
                self.gdi.font_tiny,
                pal.muted,
                DT_CENTER | DT_SINGLELINE,
            );
        }

        // Speed & Atmospheric DSP Effects (0.75x..2.0x + Slowed+Reverb + Nightcore)
        let eff_y = sl_bot + 36;
        draw_text(
            hdc,
            &format!("СКОРОСТЬ ({:.2}x) И ЭФФЕКТЫ", self.config.playback_speed),
            RECT::new(lx, eff_y, rx, eff_y + 16),
            self.gdi.font_tiny,
            pal.dim,
            DT_LEFT | DT_SINGLELINE,
        );
        let sp_y = eff_y + 22;
        let mut spx = lx;
        for &(val, lbl) in &[
            (75u16, "0.75x"),
            (100, "1.0x"),
            (125, "1.25x"),
            (150, "1.5x"),
            (200, "2.0x"),
        ] {
            let pw = 56;
            let r = RECT::new(spx, sp_y, spx + pw, sp_y + 28);
            let act = ((self.config.playback_speed * 100.0).round() as u16) == val;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                14,
                if act { pal.accent } else if hov { pal.card_hov } else { pal.card },
                Some(if act { pal.accent } else { pal.border }),
            );
            draw_text(
                hdc,
                lbl,
                r,
                self.gdi.font_small,
                if act { pal.black } else { pal.text },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: r, action: Action::SetPlaybackSpeed(val), hand: true });
            spx += pw + 8;
        }

        let fx_y = sp_y + 36;
        let is_slowed = self.config.reverb_enabled && (self.config.playback_speed - 0.84).abs() < 0.03;
        let is_nightcore = !self.config.reverb_enabled && (self.config.playback_speed - 1.24).abs() < 0.03;
        let fx_defs: [(&str, bool, Action, i32); 3] = [
            ("Slowed + Reverb", is_slowed, Action::ApplySlowedReverb, 146),
            ("Nightcore", is_nightcore, Action::ApplyNightcore, 102),
            ("Reverb", self.config.reverb_enabled, Action::ToggleReverb, 86),
        ];
        let mut fxx = lx;
        for (lbl, act, action, fw) in fx_defs {
            let r = RECT::new(fxx, fx_y, fxx + fw, fx_y + 30);
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                15,
                if act { pal.plus } else if hov { pal.card_hov } else { pal.card },
                Some(if act { pal.plus } else { pal.border }),
            );
            draw_text(
                hdc,
                lbl,
                r,
                self.gdi.font_small,
                if act { C_TEXT } else { pal.text },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: r, action, hand: true });
            fxx += fw + 10;
        }

        // Footer
        let reset_r = RECT::new(lx, my + mh - 46, lx + 124, my + mh - 14);
        let done_r = RECT::new(rx - 120, my + mh - 46, rx, my + mh - 14);
        draw_round_rect(
            hdc,
            reset_r,
            10,
            if reset_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
            Some(pal.border),
        );
        draw_text(hdc, "Сбросить", reset_r, self.gdi.font_bold, pal.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        draw_round_rect(
            hdc,
            done_r,
            10,
            if done_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent },
            None,
        );
        draw_text(hdc, "Готово", done_r, self.gdi.font_bold, pal.black, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone { rect: reset_r, action: Action::ResetEq, hand: true });
        self.hits.push(HitZone { rect: done_r, action: Action::ModalCancel, hand: true });
    }

    fn paint_sleep_timer_modal(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        let mw = 360;
        let mh = 326;
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        let card = RECT::new(mx, my, mx + mw, my + mh);
        draw_round_rect(hdc, card, 18, pal.sidebar, Some(pal.border));
        self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });

        draw_text(
            hdc,
            "Таймер сна",
            RECT::new(mx + 24, my + 20, mx + mw - 54, my + 48),
            self.gdi.font_h1,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let cls_r = RECT::new(mx + mw - 44, my + 20, mx + mw - 18, my + 46);
        self.icons.draw(hdc, IconKind::Close, cls_r.left + 13, cls_r.top + 13, 13, pal.muted);
        self.hits.push(HitZone { rect: cls_r, action: Action::ModalCancel, hand: true });

        let sub = match self.sleep_timer {
            SleepTimerMode::Off => "Музыка играет без ограничения".to_string(),
            SleepTimerMode::EndOfTrack => "Пауза после завершения текущего трека".to_string(),
            SleepTimerMode::Until(dl) => {
                let rem = dl.saturating_duration_since(Instant::now()).as_secs();
                format!("Осталось {}:{:02}", rem / 60, rem % 60)
            }
        };
        draw_text(
            hdc,
            &sub,
            RECT::new(mx + 24, my + 52, mx + mw - 24, my + 70),
            self.gdi.font_small,
            pal.muted,
            DT_LEFT | DT_SINGLELINE,
        );

        let opts: [(u32, &str); 6] = [
            (0, "Выключить таймер"),
            (1, "До конца текущего трека"),
            (15, "Через 15 минут"),
            (30, "Через 30 минут"),
            (45, "Через 45 минут"),
            (60, "Через 60 минут"),
        ];
        let mut oy = my + 82;
        for (val, lbl) in opts {
            let r = RECT::new(mx + 22, oy, mx + mw - 22, oy + 34);
            let active = (val == 0 && self.sleep_timer == SleepTimerMode::Off)
                || (val == 1 && self.sleep_timer == SleepTimerMode::EndOfTrack);
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                10,
                if active { pal.accent } else if hov { pal.card_hov } else { pal.card },
                if !active { Some(pal.border) } else { None },
            );
            draw_text(
                hdc,
                lbl,
                RECT::new(r.left + 14, r.top, r.right - 14, r.bottom),
                self.gdi.font_bold,
                if active { pal.black } else { pal.text },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            self.hits.push(HitZone { rect: r, action: Action::SetSleepTimer(val), hand: true });
            oy += 39;
        }
    }

    fn paint_app_settings_modal(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        let mw = 560.min(w - 36);
        let mh = 708.min(h - 14);
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        let card = RECT::new(mx, my, mx + mw, my + mh);
        draw_round_rect(hdc, card, 18, pal.sidebar, Some(pal.border));
        self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });

        draw_text(
            hdc,
            "Настройки Яндекс Музыки",
            RECT::new(mx + 26, my + 16, mx + mw - 60, my + 44),
            self.gdi.font_h1,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let cls_r = RECT::new(mx + mw - 46, my + 16, mx + mw - 18, my + 44);
        self.icons.draw(hdc, IconKind::Close, cls_r.left + 14, cls_r.top + 14, 13, pal.muted);
        self.hits.push(HitZone { rect: cls_r, action: Action::ModalCancel, hand: true });

        let lx = mx + 26;
        let rx = mx + mw - 26;
        let mut cy = my + 52;

        // 1. Theme selector
        draw_text(hdc, "ТЕМА ОФОРМЛЕНИЯ", RECT::new(lx, cy, rx, cy + 16), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        cy += 20;
        let tw = (rx - lx - 16) / 3;
        for (idx, (name, preview_bg)) in [
            ("Яндекс 2026", rgb(0, 0, 0)),
            ("Графит", rgb(20, 20, 26)),
            ("Светлая", rgb(245, 245, 248)),
        ]
        .into_iter()
        .enumerate()
        {
            let tx = lx + idx as i32 * (tw + 8);
            let r = RECT::new(tx, cy, tx + tw, cy + 38);
            let active = self.config.theme_mode == idx as u8;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(
                hdc,
                r,
                10,
                if hov { pal.card_hov } else { pal.card },
                Some(if active { pal.accent } else { pal.border }),
            );
            draw_aa_circle(hdc, r.left + 18, r.top + 19, 8, preview_bg);
            draw_text(
                hdc,
                name,
                RECT::new(r.left + 32, r.top, r.right - 8, r.bottom),
                if active { self.gdi.font_bold } else { self.gdi.font_small },
                pal.text,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            self.hits.push(HitZone { rect: r, action: Action::SetThemeMode(idx as u8), hand: true });
        }
        cy += 46;

        // 2. Audio Output Device Picker Card
        let dev_r = RECT::new(lx, cy, rx, cy + 46);
        let dev_hov = dev_r.contains(self.mouse_x, self.mouse_y);
        draw_round_rect(hdc, dev_r, 12, if dev_hov { pal.card_hov } else { pal.card }, Some(pal.border));
        let dev_name = self
            .config
            .audio_device
            .as_deref()
            .unwrap_or("Системное устройство по умолчанию");
        let acc_readable = if pal.is_light { rgb(170, 118, 0) } else { pal.accent };
        draw_text(hdc, "Устройство вывода аудио", RECT::new(dev_r.left + 14, dev_r.top + 3, dev_r.right - 104, dev_r.top + 23), self.gdi.font_bold, pal.text, DT_LEFT | DT_SINGLELINE);
        draw_text(hdc, dev_name, RECT::new(dev_r.left + 14, dev_r.top + 23, dev_r.right - 104, dev_r.bottom - 3), self.gdi.font_small, acc_readable, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let ch_r = RECT::new(dev_r.right - 96, dev_r.top + 11, dev_r.right - 12, dev_r.bottom - 11);
        draw_round_rect(hdc, ch_r, 8, pal.hover, Some(pal.border));
        draw_text(hdc, "Выбрать ▾", ch_r, self.gdi.font_tiny, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone {
            rect: dev_r,
            action: Action::OpenAudioDevicePicker(dev_r.left + 16, dev_r.bottom + 4),
            hand: true,
        });
        cy += 52;

        // 3. Toggle rows (FLAC, R128 Loudness, Crossfade + duration, Discord RPC, 18+ Censor, Tray)
        let cf_sub = if self.config.crossfade_enabled {
            format!("Плавное сведение треков ({} сек) — клик по чипу меняет время", self.config.crossfade_secs)
        } else {
            "Плавное наложение конца и начала треков (выключено)".to_string()
        };
        let rpc_sub = if !self.config.discord_rpc {
            "Показывать трек и обложку в профиле Discord (подключается само)".to_string()
        } else if self.discord_rpc.is_connected() {
            "Подключено к Discord · статус «Слушает Yandex Music» активен".to_string()
        } else {
            "Включено · ожидаем запущенный Discord (подключится само)".to_string()
        };
        let rows: [(&str, String, bool, Action, bool); 7] = [
            (
                "Высокое качество FLAC (Lossless)",
                "Приоритет FLAC вместо MP3 320 kbps".into(),
                self.config.prefer_flac,
                Action::PlayerToggleFlac,
                false,
            ),
            (
                "Нормализация громкости (R128)",
                "Авто-выравнивание треков по -14 LUFS без скачков громкости".into(),
                self.config.normalize_loudness,
                Action::ToggleNormalizeLoudness,
                false,
            ),
            (
                "Плавный кроссфейд треков",
                cf_sub,
                self.config.crossfade_enabled,
                Action::ToggleCrossfade,
                true,
            ),
            (
                "Без цензуры (Оригиналы SC/YT)",
                "Подменять зацензуренные 18+ треки Яндекса на оригинальный поток без запиков".into(),
                self.config.uncensored_mode,
                Action::ToggleCensor,
                false,
            ),
            (
                "Авто-фоллбек удалённых треков",
                "Если трек недоступен в Яндексе — автоматически подтянуть с SoundCloud / YouTube".into(),
                self.config.auto_external_fallback,
                Action::ToggleAutoExternalFallback,
                false,
            ),
            (
                "Discord Rich Presence",
                rpc_sub,
                self.config.discord_rpc,
                Action::ToggleDiscordRpc,
                false,
            ),
            (
                "Сворачивать в трей при закрытии",
                "Кнопка «×» прячет окно в системный трей Windows".into(),
                self.config.minimize_to_tray,
                Action::ToggleMinimizeToTray,
                false,
            ),
        ];
        for (title, sub, on, act, is_cf) in rows {
            let r = RECT::new(lx, cy, rx, cy + 43);
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, r, 11, if hov { pal.card_hov } else { pal.card }, Some(pal.border));
            let text_right = if is_cf { r.right - 122 } else { r.right - 74 };
            draw_text(hdc, title, RECT::new(r.left + 14, r.top + 2, text_right, r.top + 22), self.gdi.font_bold, pal.text, DT_LEFT | DT_SINGLELINE);
            draw_text(hdc, &sub, RECT::new(r.left + 14, r.top + 22, text_right, r.bottom - 2), self.gdi.font_small, pal.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let sw = RECT::new(r.right - 56, r.top + 10, r.right - 14, r.top + 33);
            draw_round_rect(hdc, sw, 11, if on { pal.accent } else { pal.border }, None);
            draw_aa_circle(hdc, if on { sw.right - 12 } else { sw.left + 12 }, sw.top + 11, 8, if on { pal.black } else { pal.text });
            self.hits.push(HitZone { rect: r, action: act, hand: true });
            if is_cf {
                let dur_r = RECT::new(sw.left - 52, r.top + 10, sw.left - 10, r.top + 33);
                let dhov = dur_r.contains(self.mouse_x, self.mouse_y);
                draw_round_rect(
                    hdc,
                    dur_r,
                    8,
                    if dhov { pal.hover } else { pal.sidebar },
                    Some(if on { pal.accent } else { pal.border }),
                );
                draw_text(
                    hdc,
                    &format!("{}с", self.config.crossfade_secs),
                    dur_r,
                    self.gdi.font_tiny,
                    if on { acc_readable } else { pal.muted },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                self.hits.push(HitZone { rect: dur_r, action: Action::CycleCrossfadeSecs, hand: true });
            }
            cy += 48;
        }

        // Offline Cache + Uncensored Overrides info card
        let dl_mb = AppConfig::downloads_cache_bytes() as f64 / (1024.0 * 1024.0);
        let ov_cnt = AppConfig::count_uncensored_overrides();
        let info_r = RECT::new(lx, cy + 4, rx, cy + 60);
        draw_round_rect(hdc, info_r, 12, pal.card, Some(pal.border));
        draw_text(
            hdc,
            &format!("Офлайн-кэш: {} треков ({dl_mb:.1} MB) · Подмен оригиналов: {ov_cnt}", self.downloaded_ids.len()),
            RECT::new(info_r.left + 14, info_r.top + 8, info_r.right - 14, info_r.top + 26),
            self.gdi.font_small,
            pal.text,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        let clr_r = RECT::new(info_r.left + 14, info_r.top + 30, info_r.left + 168, info_r.bottom - 8);
        let dir_r = RECT::new(clr_r.right + 10, info_r.top + 30, clr_r.right + 186, info_r.bottom - 8);
        draw_round_rect(hdc, clr_r, 7, if clr_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.hover }, Some(pal.border));
        draw_text(hdc, "Очистить кэш", clr_r, self.gdi.font_tiny, pal.red, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        draw_round_rect(hdc, dir_r, 7, if dir_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.hover }, Some(pal.border));
        draw_text(hdc, "Открыть папку данных", dir_r, self.gdi.font_tiny, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone { rect: clr_r, action: Action::ClearDownloadsCache, hand: true });
        self.hits.push(HitZone { rect: dir_r, action: Action::OpenConfigFolder, hand: true });

        // Close + Logout buttons in Settings Modal
        let out_r = RECT::new(lx, my + mh - 46, lx + 150, my + mh - 14);
        draw_round_rect(
            hdc,
            out_r,
            10,
            if out_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
            Some(pal.border),
        );
        draw_text(hdc, "Выйти из аккаунта", out_r, self.gdi.font_small, pal.red, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone { rect: out_r, action: Action::Logout, hand: true });

        let done_r = RECT::new(rx - 120, my + mh - 46, rx, my + mh - 14);
        draw_round_rect(hdc, done_r, 10, if done_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent }, None);
        draw_text(hdc, "Готово", done_r, self.gdi.font_bold, pal.black, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone { rect: done_r, action: Action::ModalCancel, hand: true });
    }

    fn paint_text_modal(&mut self, hdc: HDC, w: i32, h: i32, title: &str, sub: &str, ok_lbl: &str) {
        let pal = self.pal();
        let mw = 400;
        let mh = 188;
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        let card = RECT::new(mx, my, mx + mw, my + mh);
        draw_round_rect(hdc, card, 16, pal.sidebar, Some(pal.border));

        draw_text(
            hdc,
            title,
            RECT::new(mx + 24, my + 20, mx + mw - 50, my + 48),
            self.gdi.font_h2,
            pal.text,
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            hdc,
            sub,
            RECT::new(mx + 24, my + 48, mx + mw - 24, my + 66),
            self.gdi.font_small,
            pal.muted,
            DT_LEFT | DT_SINGLELINE,
        );
        let inp_r = RECT::new(mx + 24, my + 72, mx + mw - 24, my + 108);
        draw_round_rect(hdc, inp_r, 10, pal.input_bg, Some(pal.accent));

        let cancel_r = RECT::new(mx + mw - 220, my + mh - 52, mx + mw - 126, my + mh - 18);
        let ok_r = RECT::new(mx + mw - 118, my + mh - 52, mx + mw - 24, my + mh - 18);
        draw_round_rect(
            hdc,
            cancel_r,
            10,
            if cancel_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
            Some(pal.border),
        );
        draw_text(hdc, "Отмена", cancel_r, self.gdi.font_bold, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        draw_round_rect(
            hdc,
            ok_r,
            10,
            if ok_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent },
            None,
        );
        draw_text(hdc, ok_lbl, ok_r, self.gdi.font_bold, pal.black, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });
        self.hits.push(HitZone { rect: cancel_r, action: Action::ModalCancel, hand: true });
        self.hits.push(HitZone { rect: ok_r, action: Action::ModalConfirm, hand: true });
    }

    fn paint_wave_settings_modal(&mut self, hdc: HDC, w: i32, h: i32) {
        let pal = self.pal();
        let mw = 580.min(w - 36);
        let mh = 472.min(h - 32);
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        let card = RECT::new(mx, my, mx + mw, my + mh);
        draw_round_rect(hdc, card, 18, pal.sidebar, Some(pal.border));

        // Swallow clicks on card body
        self.hits.push(HitZone { rect: card, action: Action::NoOp, hand: false });

        draw_text(
            hdc,
            "Настроить Мою волну",
            RECT::new(mx + 26, my + 20, mx + mw - 60, my + 50),
            self.gdi.font_h1,
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let cls_r = RECT::new(mx + mw - 46, my + 20, mx + mw - 18, my + 48);
        self.icons.draw(hdc, IconKind::Close, cls_r.left + 14, cls_r.top + 14, 13, pal.muted);
        self.hits.push(HitZone { rect: cls_r, action: Action::ModalCancel, hand: true });

        let mut cy = my + 62;
        let lx = mx + 26;
        let rx = mx + mw - 26;

        // 1. Stations / Genres / Activity
        draw_text(hdc, "ПО ЗАНЯТИЮ И ЖАНРУ", RECT::new(lx, cy, rx, cy + 18), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        cy += 24;
        let mut px = lx;
        for &(sid, label) in WAVE_STATIONS {
            let pw = (label.chars().count() as i32) * 8 + 26;
            if px + pw > rx {
                px = lx;
                cy += 36;
            }
            let r = RECT::new(px, cy, px + pw, cy + 30);
            let act = self.active_station == sid;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, r, 15, if act { pal.accent } else if hov { pal.card_hov } else { pal.card }, if !act && pal.is_light { Some(pal.border) } else { None });
            draw_text(hdc, label, r, self.gdi.font_small, if act { pal.black } else { pal.text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: r, action: Action::SelectStation(sid), hand: true });
            px += pw + 8;
        }
        cy += 46;

        // 2. Character (Diversity)
        draw_text(hdc, "ПО ХАРАКТЕРУ", RECT::new(lx, cy, rx, cy + 18), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        cy += 24;
        px = lx;
        for (val, label) in [
            ("default", "Любое"),
            ("favorite", "Любимое"),
            ("discover", "Незнакомое"),
            ("popular", "Популярное"),
        ] {
            let pw = (label.chars().count() as i32) * 8 + 26;
            let r = RECT::new(px, cy, px + pw, cy + 30);
            let act = self.wave_draft.diversity == val;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, r, 15, if act { pal.accent } else if hov { pal.card_hov } else { pal.card }, if !act && pal.is_light { Some(pal.border) } else { None });
            draw_text(hdc, label, r, self.gdi.font_small, if act { pal.black } else { pal.text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: r, action: Action::SetWaveDiv(val), hand: true });
            px += pw + 8;
        }
        cy += 46;

        // 3. Mood
        draw_text(hdc, "ПОД НАСТРОЕНИЕ", RECT::new(lx, cy, rx, cy + 18), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        cy += 24;
        px = lx;
        for (val, label) in [
            ("all", "Любое"),
            ("active", "Бодрое"),
            ("fun", "Весёлое"),
            ("calm", "Спокойное"),
            ("sad", "Грустное"),
        ] {
            let pw = (label.chars().count() as i32) * 8 + 24;
            let r = RECT::new(px, cy, px + pw, cy + 30);
            let act = self.wave_draft.mood_energy == val;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, r, 15, if act { pal.accent } else if hov { pal.card_hov } else { pal.card }, if !act && pal.is_light { Some(pal.border) } else { None });
            draw_text(hdc, label, r, self.gdi.font_small, if act { pal.black } else { pal.text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: r, action: Action::SetWaveMood(val), hand: true });
            px += pw + 8;
        }
        cy += 46;

        // 4. Language
        draw_text(hdc, "ПО ЯЗЫКУ", RECT::new(lx, cy, rx, cy + 18), self.gdi.font_tiny, pal.dim, DT_LEFT | DT_SINGLELINE);
        cy += 24;
        px = lx;
        for (val, label) in [
            ("any", "Любой"),
            ("russian", "Русский"),
            ("not-russian", "Иностранный"),
            ("without-words", "Без слов"),
        ] {
            let pw = (label.chars().count() as i32) * 8 + 26;
            let r = RECT::new(px, cy, px + pw, cy + 30);
            let act = self.wave_draft.language == val;
            let hov = r.contains(self.mouse_x, self.mouse_y);
            draw_round_rect(hdc, r, 15, if act { pal.accent } else if hov { pal.card_hov } else { pal.card }, if !act && pal.is_light { Some(pal.border) } else { None });
            draw_text(hdc, label, r, self.gdi.font_small, if act { pal.black } else { pal.text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.push(HitZone { rect: r, action: Action::SetWaveLang(val), hand: true });
            px += pw + 8;
        }

        // Bottom Footer Buttons
        let reset_r = RECT::new(lx, my + mh - 52, lx + 124, my + mh - 16);
        let apply_r = RECT::new(rx - 148, my + mh - 52, rx, my + mh - 16);
        draw_round_rect(
            hdc,
            reset_r,
            10,
            if reset_r.contains(self.mouse_x, self.mouse_y) { pal.card_hov } else { pal.card },
            Some(pal.border),
        );
        draw_text(hdc, "Сбросить", reset_r, self.gdi.font_bold, pal.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        draw_round_rect(
            hdc,
            apply_r,
            10,
            if apply_r.contains(self.mouse_x, self.mouse_y) { pal.accent_hov } else { pal.accent },
            None,
        );
        draw_text(hdc, "Применить", apply_r, self.gdi.font_bold, pal.black, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.push(HitZone { rect: reset_r, action: Action::ResetWaveSettings, hand: true });
        self.hits.push(HitZone { rect: apply_r, action: Action::ApplyWaveSettings, hand: true });
    }

    fn paint_context_menu(&mut self, hdc: HDC, w: i32, h: i32, menu: &ContextMenu) {
        let pal = self.pal();
        let mut items: Vec<(Option<(IconKind, COLORREF)>, String, Option<Action>)> = Vec::new();
        let (menu_x, menu_y, mw) = match menu {
            ContextMenu::ArtistPicker { x, y, artists } => {
                items.push((None, "ВЫБЕРИ ИСПОЛНИТЕЛЯ".to_string(), None));
                for (aid, name) in artists {
                    items.push((
                        Some((IconKind::Artist, pal.accent)),
                        name.clone(),
                        Some(Action::CtxGoArtist(aid.clone(), name.clone())),
                    ));
                }
                (*x, *y, 240)
            }
            ContextMenu::AudioDevicePicker { x, y, devices } => {
                items.push((None, "УСТРОЙСТВО ВЫВОДА АУДИО".to_string(), None));
                let cur = self.config.audio_device.as_deref();
                items.push((
                    Some((
                        IconKind::VolumeHigh,
                        if cur.is_none() { pal.accent } else { pal.muted },
                    )),
                    if cur.is_none() {
                        "✓ Системное по умолчанию".to_string()
                    } else {
                        "Системное по умолчанию".to_string()
                    },
                    Some(Action::SelectAudioDevice(None)),
                ));
                for dev in devices {
                    let is_act = cur == Some(dev.as_str());
                    items.push((
                        Some((
                            IconKind::VolumeHigh,
                            if is_act { pal.accent } else { pal.text },
                        )),
                        if is_act {
                            format!("✓ {dev}")
                        } else {
                            dev.clone()
                        },
                        Some(Action::SelectAudioDevice(Some(dev.clone()))),
                    ));
                }
                (*x, *y, 356)
            }
            ContextMenu::Track {
                x,
                y,
                track,
                playlist_ctx,
            } => {
                let is_ext = track.id.starts_with("sc:") || track.id.starts_with("yt:");
                items.push((None, "ОЧЕРЕДЬ И ВОСПРОИЗВЕДЕНИЕ".to_string(), None));
                items.push((
                    Some((IconKind::PlayNext, pal.accent)),
                    "Играть следующим".to_string(),
                    Some(Action::CtxPlayNext(track.clone())),
                ));
                items.push((
                    Some((IconKind::Queue, pal.text)),
                    "Добавить в конец очереди".to_string(),
                    Some(Action::CtxAddToQueue(track.clone())),
                ));
                if !is_ext {
                    items.push((
                        Some((IconKind::Radio, pal.accent)),
                        "Моя волна по треку".to_string(),
                        Some(Action::CtxTrackRadio(track.clone())),
                    ));
                    items.push((
                        Some((IconKind::Sparkles, pal.plus)),
                        "Похожие треки".to_string(),
                        Some(Action::CtxSimilarTracks(track.clone())),
                    ));

                    items.push((None, "ОФЛАЙН И ОРИГИНАЛ".to_string(), None));
                    let is_dl = self.downloaded_ids.contains(&track.id);
                    items.push((
                        Some((IconKind::Download, if is_dl { pal.red } else { pal.green })),
                        if is_dl {
                            "Удалить из офлайн-кэша".to_string()
                        } else {
                            "Скачать офлайн".to_string()
                        },
                        Some(Action::CtxToggleDownload(track.clone())),
                    ));
                    let has_override = AppConfig::lookup_uncensored_override(&track.id).is_some();
                    items.push((
                        Some((IconKind::Sparkles, pal.accent)),
                        "Играть оригинал без цензуры (SC/YT)".to_string(),
                        Some(Action::CtxPlayExternalFallback(track.clone())),
                    ));
                    items.push((
                        Some((IconKind::Folder, pal.accent)),
                        if has_override {
                            "Заменить файл оригинала...".to_string()
                        } else {
                            "Подменить на локальный файл (без цензуры)...".to_string()
                        },
                        Some(Action::CtxPickUncensoredFile(track.clone())),
                    ));
                    if has_override {
                        items.push((
                            Some((IconKind::Trash, pal.red)),
                            "Убрать подмену оригинала".to_string(),
                            Some(Action::CtxRemoveUncensoredOverride(track.clone())),
                        ));
                    }

                    items.push((None, "ПЛЕЙЛИСТЫ".to_string(), None));
                    for pl in self.playlists.iter().take(4) {
                        items.push((
                            Some((IconKind::Playlist, pal.accent)),
                            pl.title.clone(),
                            Some(Action::CtxAddToPlaylist(
                                pl.uid,
                                pl.kind,
                                pl.title.clone(),
                                track.clone(),
                            )),
                        ));
                    }
                    items.push((
                        Some((IconKind::Plus, pal.green)),
                        "Создать новый плейлист...".to_string(),
                        Some(Action::CtxCreatePlaylistWithTrack),
                    ));
                    if let Some((uid, kind, idx)) = *playlist_ctx {
                        items.push((
                            Some((IconKind::Trash, pal.red)),
                            "Удалить из плейлиста".to_string(),
                            Some(Action::CtxRemoveFromPlaylist(uid, kind, idx)),
                        ));
                    }
                }

                items.push((None, "ПЕРЕХОД И ССЫЛКИ".to_string(), None));
                if !is_ext {
                    if track.artist_list.len() > 1 {
                        for (aid, name) in &track.artist_list {
                            items.push((
                                Some((IconKind::Artist, pal.text)),
                                format!("Артист: {name}"),
                                Some(Action::CtxGoArtist(aid.clone(), name.clone())),
                            ));
                        }
                    } else if let Some(ref aid) = track.artist_id {
                        items.push((
                            Some((IconKind::Artist, pal.text)),
                            "Перейти к исполнителю".to_string(),
                            Some(Action::CtxGoArtist(aid.clone(), track.artists.clone())),
                        ));
                    }
                    if let Some(ref alid) = track.album_id {
                        let alb_lbl = if track.album_title.is_empty() {
                            "Перейти к альбому".to_string()
                        } else {
                            format!("Альбом: {}", track.album_title)
                        };
                        items.push((
                            Some((IconKind::Album, pal.text)),
                            alb_lbl,
                            Some(Action::CtxGoAlbum(alid.clone(), track.album_title.clone())),
                        ));
                    }
                }
                items.push((
                    Some((IconKind::Copy, pal.muted)),
                    "Копировать ссылку на трек".to_string(),
                    Some(Action::CtxCopyLink(track.clone())),
                ));
                items.push((
                    Some((IconKind::Copy, pal.muted)),
                    "Копировать название".to_string(),
                    Some(Action::CtxCopyTitle(track.clone())),
                ));
                if !is_ext {
                    items.push((
                        Some((IconKind::Dislike, pal.red)),
                        "Не нравится".to_string(),
                        Some(Action::CtxDislike(track.clone())),
                    ));
                }
                (*x, *y, 278)
            }
        };

        let row_h = 24;
        let hdr_h = 17;
        let mh: i32 = items
            .iter()
            .map(|(_, _, a)| if a.is_some() { row_h } else { hdr_h })
            .sum::<i32>()
            + 12;
        let mx = menu_x.clamp(8, (w - mw - 8).max(8));
        let my = menu_y.clamp(8, (h - mh - 8).max(8));

        // Full-screen blocker so clicking OUTSIDE closes menu without triggering background tracks/buttons!
        self.hits.push(HitZone {
            rect: RECT::new(0, 0, w, h),
            action: Action::CloseContextMenu,
            hand: false,
        });
        // Menu body blocker so clicking headers/padding doesn't close menu or click through!
        self.hits.push(HitZone {
            rect: RECT::new(mx, my, mx + mw, my + mh),
            action: Action::NoOp,
            hand: false,
        });

        draw_round_rect(
            hdc,
            RECT::new(mx + 2, my + 4, mx + mw + 2, my + mh + 4),
            12,
            if pal.is_light { rgb(200, 200, 212) } else { rgb(6, 6, 8) },
            None,
        );
        draw_round_rect(hdc, RECT::new(mx, my, mx + mw, my + mh), 12, pal.sidebar, Some(pal.border));

        let mut iy = my + 6;
        for (icon, label, act) in items {
            if let Some(action) = act {
                let r = RECT::new(mx + 6, iy, mx + mw - 6, iy + row_h - 1);
                let hov = r.contains(self.mouse_x, self.mouse_y);
                if hov {
                    draw_round_rect(hdc, r, 7, pal.card_hov, None);
                }
                if let Some((ik, col)) = icon {
                    self.icons.draw(hdc, ik, r.left + 15, r.top + (row_h - 1) / 2, 13, col);
                }
                draw_text(
                    hdc,
                    &label,
                    RECT::new(r.left + 30, r.top, r.right - 8, r.bottom),
                    self.gdi.font_small,
                    pal.text,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                self.hits.push(HitZone { rect: r, action, hand: true });
                iy += row_h;
            } else {
                draw_text(
                    hdc,
                    &label,
                    RECT::new(mx + 14, iy + 3, mx + mw - 14, iy + hdr_h),
                    self.gdi.font_tiny,
                    pal.dim,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                iy += hdr_h;
            }
        }
    }

    // =========================================================================
    // Input Handling
    // =========================================================================

    fn execute_action(&mut self, action: Action) {
        self.ctx_menu = None;
        match action {
            Action::OpenOAuth => {
                let op = to_wide("open");
                let url = to_wide(OAUTH_URL);
                unsafe { ShellExecuteW(self.hwnd, op.as_ptr(), url.as_ptr(), ptr::null(), ptr::null(), SW_SHOW) };
            }
            Action::LoginPasteClipboard => {
                if let Some(txt) = read_text_from_clipboard(self.hwnd) {
                    let trimmed = txt.trim().to_string();
                    set_edit_text(self.edit_token, &trimmed);
                    let tok = extract_token(&trimmed);
                    if !tok.is_empty() && trimmed.contains("access_token=") {
                        self.start_auth(trimmed);
                    } else {
                        self.status_msg = Some("Вставлено из буфера — нажми «Войти в Яндекс Музыку»".into());
                        self.invalidate();
                    }
                } else {
                    self.error_msg = Some("Буфер обмена пуст — скопируй ссылку из браузера после входа".into());
                    self.invalidate();
                }
            }
            Action::LoginSubmit => {
                let raw = get_edit_text(self.edit_token);
                self.start_auth(raw);
            }
            Action::NavHome => {
                if self.active_view == ActiveView::Home && self.active_station != "user:onyourwave" {
                    self.execute_action(Action::ResetToMyWave);
                } else {
                    self.navigate_to(ActiveView::Home, true);
                }
            }
            Action::NavTrends => {
                self.navigate_to(ActiveView::Trends, true);
            }
            Action::SetAiSetTab(t) => {
                self.ai_set_tab = t;
                self.invalidate();
            }
            Action::NavStations => {
                self.navigate_to(ActiveView::Stations, true);
                self.fetch_stations();
            }
            Action::NavCollection => {
                self.navigate_to(ActiveView::Collection, true);
            }
            Action::NavStats => {
                self.flush_active_play_stat();
                if let Some(tr) = self.current_track.clone() {
                    if self.audio.snapshot().is_playing {
                        self.active_play_track = Some((tr, Instant::now()));
                    }
                }
                self.navigate_to(ActiveView::Stats, true);
            }
            Action::SetSearchSource(src) => {
                self.search_source = src;
                let cur = get_edit_text(self.edit_search).trim().to_string();
                if !cur.is_empty() {
                    self.run_search_query(cur);
                } else {
                    self.invalidate();
                }
            }
            Action::OpenExternalPlaylist { source, id, title } => {
                self.show_toast(format!("Загружаем плейлист «{title}» ({source})..."));
                let tx = self.tx.clone();
                let hwnd = self.hwnd as usize;
                thread::spawn(move || {
                    let res = if source == "SC" {
                        sc_playlist_tracks(&id)
                    } else {
                        Err("Неизвестный источник".into())
                    };
                    let ev = match res {
                        Ok((pl_title, tracks)) => WorkerEvent::ExternalUrlResolved(
                            ExternalResolveOutcome::Playlist {
                                title: if pl_title.is_empty() { title } else { pl_title },
                                source,
                                tracks,
                            },
                        ),
                        Err(e) => WorkerEvent::Error(e),
                    };
                    let _ = tx.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                });
            }
            Action::OpenLocalPlaylist(id) => {
                self.navigate_to(ActiveView::LocalPlaylist { id }, true);
            }
            Action::DeleteLocalPlaylist(id) => {
                self.config.custom_playlists.retain(|p| p.id != id);
                let _ = self.config.save();
                self.show_toast("Локальный плейлист удалён".into());
                self.navigate_to(ActiveView::Collection, false);
            }
            Action::SaveExternalProfileToCollection => {
                if let Some((name, _, source, _, tracks)) = self.ext_profile.clone() {
                    if !tracks.is_empty() {
                        let cnt = tracks.len();
                        let id = self.save_local_playlist(name.clone(), source.to_string(), tracks);
                        self.show_toast(format!("«{name}» ({cnt} треков) сохранён в Коллекцию"));
                        self.navigate_to(ActiveView::LocalPlaylist { id }, true);
                    }
                }
            }
            Action::MigratePlaylistToYandex => {
                if self.migrating_playlist {
                    return;
                }
                let Some(client) = self.client.clone() else { return };
                let Some(acc) = self.account.clone() else { return };
                let (pl_title, src_tracks) = match &self.active_view {
                    ActiveView::LocalPlaylist { id } => {
                        let Some(lpl) = self.config.custom_playlists.iter().find(|p| &p.id == id) else {
                            return;
                        };
                        (
                            lpl.title.clone(),
                            lpl.tracks.iter().cloned().map(Track::from).collect::<Vec<_>>(),
                        )
                    }
                    ActiveView::ExternalProfile => {
                        let Some((name, _, _, _, tracks)) = self.ext_profile.clone() else {
                            return;
                        };
                        (name, tracks)
                    }
                    _ => return,
                };
                if src_tracks.is_empty() {
                    return;
                }
                let total = src_tracks.len().min(60);
                self.migrating_playlist = true;
                self.show_toast(format!("Переносим «{pl_title}» ({total} треков) в Яндекс Музыку..."));
                let tx = self.tx.clone();
                let hwnd = self.hwnd as usize;
                let uid = acc.uid;
                thread::spawn(move || {
                    let mut matched_tracks: Vec<Track> = Vec::new();
                    let mut seen_ym: HashSet<String> = HashSet::new();
                    for tr in src_tracks.into_iter().take(60) {
                        if !tr.id.starts_with("sc:") && !tr.id.starts_with("yt:") {
                            if seen_ym.insert(tr.id.clone()) {
                                matched_tracks.push(tr);
                            }
                            continue;
                        }
                        let q = clean_track_query(&tr.artists, &tr.title);
                        if q.is_empty() {
                            continue;
                        }
                        if let Ok(res) = client.search_all(&q) {
                            if let Some(best) = res.tracks.into_iter().next() {
                                if seen_ym.insert(best.id.clone()) {
                                    matched_tracks.push(best);
                                }
                            }
                        }
                    }
                    if matched_tracks.is_empty() {
                        let _ = tx.send(WorkerEvent::Error(
                            "Не удалось найти совпадения треков в каталоге Яндекс Музыки".into(),
                        ));
                        unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                        return;
                    }
                    match client.create_playlist(uid, &pl_title) {
                        Ok(mut summary) => {
                            let pairs: Vec<(String, Option<String>)> = matched_tracks
                                .iter()
                                .map(|t| (t.id.clone(), t.album_id.clone()))
                                .collect();
                            match client.add_tracks_batch_to_playlist(uid, summary.kind, &pairs) {
                                Ok(added) => {
                                    summary.track_count = added;
                                    let _ = tx.send(WorkerEvent::PlaylistMigratedToYandex {
                                        summary,
                                        tracks: matched_tracks,
                                        matched: added,
                                        total,
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(WorkerEvent::Error(format!(
                                        "Ошибка добавления треков в Яндекс: {e}"
                                    )));
                                }
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(WorkerEvent::Error(format!(
                                "Не удалось создать плейлист в Яндексе: {e}"
                            )));
                        }
                    }
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                });
            }
            Action::ImportPlaylistFile => {
                if let Some(path_str) = pick_import_playlist_dialog(self.hwnd) {
                    let p = std::path::PathBuf::from(&path_str);
                    match parse_imported_playlist(&p) {
                        Ok(ImportedPlaylistData::ReadyTracks { title, tracks }) => {
                            let cnt = tracks.len();
                            let id = self.save_local_playlist(title.clone(), "IMPORT".into(), tracks);
                            self.show_toast(format!("Импортирован «{title}» ({cnt} треков)"));
                            self.navigate_to(ActiveView::LocalPlaylist { id }, true);
                        }
                        Ok(ImportedPlaylistData::SearchQueries { title, queries }) => {
                            let Some(client) = self.client.clone() else { return };
                            let total = queries.len().min(50);
                            self.show_toast(format!("Ищем {total} треков из «{title}»..."));
                            let tx = self.tx.clone();
                            let hwnd = self.hwnd as usize;
                            thread::spawn(move || {
                                let mut found: Vec<Track> = Vec::new();
                                for q in queries.into_iter().take(50) {
                                    if let Ok(res) = client.search_all(&q) {
                                        if let Some(first) = res.tracks.into_iter().next() {
                                            found.push(first);
                                            continue;
                                        }
                                    }
                                    if let Ok((sc_t, _)) = sc_search(&q) {
                                        if let Some(first) = sc_t.into_iter().next() {
                                            found.push(first);
                                        }
                                    }
                                }
                                let _ = tx.send(WorkerEvent::ImportedPlaylistReady {
                                    title,
                                    source: "IMPORT".into(),
                                    tracks: found,
                                });
                                unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                            });
                        }
                        Err(e) => self.error_msg = Some(e),
                    }
                }
            }
            Action::ExportCurrentView => {
                let tracks = self.filtered_view_tracks();
                if tracks.is_empty() {
                    self.show_toast("Нечего экспортировать".into());
                } else {
                    let def_name = match &self.active_view {
                        ActiveView::Likes => "Мне нравится".to_string(),
                        ActiveView::Playlist { title, .. } => title.clone(),
                        ActiveView::Album { title, .. } => title.clone(),
                        ActiveView::LocalPlaylist { id } => self
                            .config
                            .custom_playlists
                            .iter()
                            .find(|p| &p.id == id)
                            .map(|p| p.title.clone())
                            .unwrap_or_else(|| "Плейлист".into()),
                        ActiveView::ExternalProfile => self
                            .ext_profile
                            .as_ref()
                            .map(|p| p.0.clone())
                            .unwrap_or_else(|| "Профиль".into()),
                        _ => "Плейлист".to_string(),
                    };
                    if let Some(out_path) = pick_save_playlist_dialog(self.hwnd, &def_name) {
                        match export_playlist_file(std::path::Path::new(&out_path), &def_name, &tracks) {
                            Ok(n) => self.show_toast(format!("Экспортировано {n} треков → {out_path}")),
                            Err(e) => self.error_msg = Some(e),
                        }
                    }
                }
            }
            Action::DedupeCurrentView => {
                match self.active_view.clone() {
                    ActiveView::LocalPlaylist { id } => {
                        if let Some(lpl) = self.config.custom_playlists.iter_mut().find(|p| p.id == id) {
                            let tracks: Vec<Track> = lpl.tracks.iter().cloned().map(Track::from).collect();
                            let dupes = find_duplicate_indices(&tracks);
                            if dupes.is_empty() {
                                self.show_toast("Дублей не найдено ✓".into());
                            } else {
                                let cnt = dupes.len();
                                for &idx in dupes.iter().rev() {
                                    if idx < lpl.tracks.len() {
                                        lpl.tracks.remove(idx);
                                    }
                                }
                                let _ = self.config.save();
                                self.show_toast(format!("Удалено {cnt} дублей ✓"));
                            }
                        }
                    }
                    ActiveView::Likes => {
                        let dupes = find_duplicate_indices(&self.liked_tracks);
                        if dupes.is_empty() {
                            self.show_toast("В «Мне нравится» дублей не найдено ✓".into());
                        } else {
                            let cnt = dupes.len();
                            for &idx in dupes.iter().rev() {
                                if idx < self.liked_tracks.len() {
                                    let tr = self.liked_tracks.remove(idx);
                                    if let (Some(client), Some(acc)) = (self.client.clone(), self.account.as_ref()) {
                                        let uid = acc.uid;
                                        let tid = tr.id.clone();
                                        thread::spawn(move || {
                                            let _ = client.set_like(uid, &tid, false);
                                        });
                                    }
                                }
                            }
                            self.liked_ids = self.liked_tracks.iter().map(|t| t.id.clone()).collect();
                            self.show_toast(format!("Убрано {cnt} дублей из «Мне нравится» ✓"));
                        }
                    }
                    ActiveView::Playlist { uid, kind, .. } => {
                        let is_own = self.account.as_ref().map(|a| a.uid == uid).unwrap_or(false)
                            && self.playlists.iter().any(|p| p.uid == uid && p.kind == kind);
                        let tracks = self.playlist_tracks.get(&(uid, kind)).cloned().unwrap_or_default();
                        let dupes = find_duplicate_indices(&tracks);
                        if dupes.is_empty() {
                            self.show_toast("Дублей в плейлисте не найдено ✓".into());
                        } else if !is_own {
                            self.show_toast(format!("Найдено {} дублей (чужой плейлист нельзя менять)", dupes.len()));
                        } else {
                            let cnt = dupes.len();
                            // Remove from highest index downwards so indices stay valid on server
                            for &idx in dupes.iter().rev() {
                                self.remove_track_from_playlist(uid, kind, idx);
                            }
                            self.show_toast(format!("Удалено {cnt} дублей из плейлиста ✓"));
                        }
                    }
                    _ => {}
                }
            }
            Action::SetStatsPeriod(p) => {
                self.stats_period = p;
                self.invalidate();
            }
            Action::CreateTopTracksPlaylist => {
                let period_days = match self.stats_period {
                    1 => Some(30),
                    2 => Some(7),
                    _ => None,
                };
                let summary = compute_summary(&self.stats_store.events, period_days);
                let tracks: Vec<Track> = summary.top_tracks.iter().map(|t| t.to_track()).collect();
                if tracks.is_empty() {
                    self.show_toast("Пока нет треков для сборки Топ-плейлиста".into());
                } else {
                    let lbl = match self.stats_period {
                        1 => "Мои Топ-треки (30 дней)",
                        2 => "Мои Топ-треки (7 дней)",
                        _ => "Мои Топ-треки",
                    };
                    let id = self.save_local_playlist(lbl.into(), "STATS".into(), tracks);
                    self.show_toast(format!("Плейлист «{lbl}» создан в Коллекции"));
                    self.navigate_to(ActiveView::LocalPlaylist { id }, true);
                }
            }
            Action::CopyStatsCard => {
                let (period_days, lbl) = match self.stats_period {
                    1 => (Some(30), "30 дней"),
                    2 => (Some(7), "7 дней"),
                    _ => (None, "Всё время"),
                };
                let summary = compute_summary(&self.stats_store.events, period_days);
                let text = format_summary_share_text(&summary, lbl);
                copy_text_to_clipboard(self.hwnd, &text);
                self.show_toast("Карточка итогов скопирована в буфер ✓".into());
            }
            Action::NavLikes => {
                self.navigate_to(ActiveView::Likes, true);
            }
            Action::NavSearch => {
                self.navigate_to(ActiveView::Search, true);
            }
            Action::NavBack => self.navigate_back(),
            Action::NavForward => self.navigate_forward(),
            Action::OpenAppSettings => {
                self.modal = ActiveModal::AppSettings;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::StartStationWave(st_id, st_name) => {
                self.active_wheel_key = Some(st_id.clone());
                self.start_custom_station_wave(st_id, st_name);
            }
            Action::WavePlayAlbum(id, label) => {
                self.active_wheel_key = Some(format!("album:{id}"));
                self.active_station = format!("album:{id}");
                self.active_station_name = label.clone();
                if let Some(det) = self.album_details.get(&id).cloned() {
                    if !det.tracks.is_empty() {
                        self.play_direct(det.tracks, 0);
                        return;
                    }
                }
                self.show_toast(format!("Включаем «{label}» в Моей волне..."));
                self.fetch_album_detail(id, true);
            }
            Action::WavePlayPlaylist(uid, kind, title) => {
                self.active_wheel_key = Some(format!("pl:{uid}:{kind}"));
                self.active_station = format!("playlist:{uid}_{kind}");
                self.active_station_name = title.clone();
                if let Some(tracks) = self.playlist_tracks.get(&(uid, kind)).cloned() {
                    if !tracks.is_empty() {
                        self.play_direct(tracks, 0);
                        return;
                    }
                }
                self.show_toast(format!("Включаем «{title}» в Моей волне..."));
                self.fetch_playlist_tracks(uid, kind, true, true);
            }
            Action::WavePlayArtist(id, name) => {
                self.start_artist_wave(id, name);
            }
            Action::ResetToMyWave => {
                self.reset_to_my_wave();
            }
            Action::ToggleWaveVolPopover => {
                self.wave_vol_open = !self.wave_vol_open;
                self.invalidate();
            }
            Action::CycleSort => {
                self.track_sort = self.track_sort.next();
                self.scroll_y = 0;
                self.show_toast(format!("Сортировка: {}", self.track_sort.label()));
            }
            Action::DownloadCurrentView => {
                let tracks = self.filtered_view_tracks();
                self.download_tracks_batch(tracks);
            }
            Action::CloseContextMenu => {
                self.ctx_menu = None;
                self.invalidate();
            }
            Action::DismissError => {
                self.error_msg = None;
                self.error_until = None;
                self.invalidate();
            }
            Action::NoOp => {}
            Action::OpenCreatePlaylistModal => {
                self.pending_playlist_track = None;
                self.modal = ActiveModal::CreatePlaylist;
                set_edit_text(self.edit_modal, "");
                self.sync_child_controls();
                unsafe { SetFocus(self.edit_modal) };
                self.invalidate();
            }
            Action::OpenRenamePlaylistModal(uid, kind, cur) => {
                self.modal = ActiveModal::RenamePlaylist { uid, kind };
                set_edit_text(self.edit_modal, &cur);
                self.sync_child_controls();
                unsafe { SetFocus(self.edit_modal) };
                self.invalidate();
            }
            Action::OpenDeletePlaylistModal(uid, kind, title) => {
                self.modal = ActiveModal::DeletePlaylistConfirm { uid, kind, title };
                self.sync_child_controls();
                self.invalidate();
            }
            Action::OpenPlaylist(uid, kind, title) => {
                self.navigate_to(ActiveView::Playlist { uid, kind, title }, true);
                self.fetch_playlist_tracks(uid, kind, false, false);
            }
            Action::PlayPlaylistImmediate(uid, kind, _title) => {
                if let Some(tracks) = self.playlist_tracks.get(&(uid, kind)).cloned() {
                    if !tracks.is_empty() {
                        self.play_direct(tracks, 0);
                        return;
                    }
                }
                self.show_toast("Запускаем плейлист...".into());
                self.fetch_playlist_tracks(uid, kind, true, true);
            }
            Action::PlayAlbumImmediate(id, _title) => {
                if let Some(det) = self.album_details.get(&id).cloned() {
                    if !det.tracks.is_empty() {
                        self.play_direct(det.tracks, 0);
                        return;
                    }
                }
                self.show_toast("Запускаем альбом...".into());
                self.fetch_album_detail(id, true);
            }
            Action::OpenChart => {
                self.navigate_to(ActiveView::Chart, true);
                self.fetch_chart();
            }
            Action::OpenAlbum(id, title) => {
                self.navigate_to(ActiveView::Album { id: id.clone(), title }, true);
                self.fetch_album_detail(id, false);
            }
            Action::OpenArtist(id, name) => {
                self.navigate_to(ActiveView::Artist { id: id.clone(), name }, true);
                self.fetch_artist_brief(id, false);
            }
            Action::SetCollectionTab(tab) => {
                self.collection_tab = tab;
                if self.active_view != ActiveView::Collection {
                    self.navigate_to(ActiveView::Collection, true);
                } else {
                    self.scroll_y = 0;
                    self.invalidate();
                }
            }
            Action::PlayLikesAll => {
                let q = self.liked_tracks.clone();
                self.play_direct(q, 0);
            }
            Action::PlayOrToggleWave => {
                let snap = self.audio.snapshot();
                let non_wave_wheel = !self.wave_is_active_context
                    && (snap.is_playing || snap.is_paused)
                    && self
                        .active_wheel_key
                        .as_deref()
                        .map(|k| k.starts_with("album:") || k.starts_with("pl:") || k == "likes")
                        .unwrap_or(false);
                if self.wave_is_active_context || non_wave_wheel {
                    if snap.is_playing || snap.is_paused {
                        self.audio.toggle_pause();
                        self.sync_discord_presence(true);
                    } else if !self.queue.is_empty() {
                        self.start_current_queue_track();
                    } else {
                        self.fetch_wave(false, true, None);
                    }
                } else if !self.wave_tracks.is_empty() {
                    let q = self.wave_tracks.clone();
                    self.play_wave_tracks(q, 0);
                } else {
                    self.fetch_wave(false, true, None);
                }
            }
            Action::OpenWaveSettings => {
                self.wave_draft = self.wave_settings.clone();
                self.modal = ActiveModal::WaveSettings;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::ShakeWave => self.shake_wave(),
            Action::SelectStation(st) => {
                self.active_station = st.to_string();
                self.active_wheel_key = Some(st.to_string());
                self.wave_reshuffle = false;
                let st_label = WAVE_STATIONS
                    .iter()
                    .find(|(id, _)| *id == st)
                    .map(|(_, l)| (*l).to_string())
                    .unwrap_or_else(|| "Моя волна".to_string());
                self.active_station_name = st_label.clone();
                self.wave_display_title = st_label;
                if self.active_view != ActiveView::Home && matches!(self.modal, ActiveModal::None) {
                    self.navigate_to(ActiveView::Home, true);
                    self.fetch_wave(false, true, None);
                } else {
                    self.invalidate();
                }
            }
            Action::SetWaveLang(v) => {
                self.wave_draft.language = v;
                self.invalidate();
            }
            Action::SetWaveDiv(v) => {
                self.wave_draft.diversity = v;
                self.invalidate();
            }
            Action::SetWaveMood(v) => {
                self.wave_draft.mood_energy = v;
                self.invalidate();
            }
            Action::ResetWaveSettings => {
                self.active_station = "user:onyourwave".to_string();
                self.active_station_name = "Моя волна".to_string();
                self.wave_display_title = "Моя волна".to_string();
                self.wave_reshuffle = false;
                self.wave_draft = WaveSettings::default();
                self.invalidate();
            }
            Action::ApplyWaveSettings => {
                self.modal = ActiveModal::None;
                self.sync_child_controls();
                self.apply_wave_settings_and_reload();
            }
            Action::ModalCancel => {
                self.modal = ActiveModal::None;
                self.pending_playlist_track = None;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::ModalConfirm => {
                let m = self.modal.clone();
                self.modal = ActiveModal::None;
                self.sync_child_controls();
                match m {
                    ActiveModal::CreatePlaylist => {
                        let name = get_edit_text(self.edit_modal);
                        self.submit_create_playlist(name);
                    }
                    ActiveModal::RenamePlaylist { uid, kind, .. } => {
                        let name = get_edit_text(self.edit_modal);
                        self.submit_rename_playlist(uid, kind, name);
                    }
                    ActiveModal::DeletePlaylistConfirm { uid, kind, .. } => {
                        self.submit_delete_playlist(uid, kind);
                    }
                    _ => {}
                }
                self.invalidate();
            }
            Action::PlayCurrentView(shuf) => {
                let tracks = self.filtered_view_tracks();
                if !tracks.is_empty() {
                    self.shuffle = shuf;
                    let idx = if shuf {
                        rand::thread_rng().gen_range(0..tracks.len())
                    } else {
                        0
                    };
                    self.play_direct(tracks, idx);
                }
            }
            Action::ToggleLikeAlbum(id) => self.toggle_like_album(id),
            Action::ToggleLikeArtist(id) => self.toggle_like_artist(id),
            Action::FocusFilter => {
                if matches!(self.modal, ActiveModal::None) && self.view_has_filter() {
                    unsafe {
                        ShowWindow(self.edit_filter, SW_SHOW);
                        SetFocus(self.edit_filter);
                    }
                    self.invalidate();
                }
            }
            Action::ClearFilter => {
                self.filter_text.clear();
                set_edit_text(self.edit_filter, "");
                self.scroll_y = 0;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::FocusSearch => {
                unsafe {
                    ShowWindow(self.edit_search, SW_SHOW);
                    SetFocus(self.edit_search);
                }
                self.invalidate();
            }
            Action::ClearSearch => {
                set_edit_text(self.edit_search, "");
                self.search_query_submitted.clear();
                self.search_suggestions.clear();
                self.search_res = SearchAllResult::default();
                self.sync_child_controls();
                self.invalidate();
            }
            Action::RunSearch => {
                let q = get_edit_text(self.edit_search);
                self.run_search_query(q);
            }
            Action::RunSearchQuery(q) => {
                if self.active_view != ActiveView::Search {
                    self.navigate_to(ActiveView::Search, true);
                }
                self.run_search_query(q);
            }
            Action::PlayTrackAt(i) => self.play_from_current_view(i),
            Action::PlayTrackDirect(_tr, q, i) => self.play_direct(q, i),
            Action::ToggleLikeTrack(tr) => self.toggle_like(tr),
            Action::OpenTrackMenu(tr, pl_ctx, x, y) => {
                self.ctx_menu = Some(ContextMenu::Track {
                    x,
                    y,
                    track: tr,
                    playlist_ctx: pl_ctx,
                });
                self.invalidate();
            }
            Action::OpenTrackArtists(tr, x, y) => {
                let mut list = tr.artist_list.clone();
                if list.is_empty() {
                    if let Some(ref aid) = tr.artist_id {
                        if !aid.is_empty() {
                            list.push((aid.clone(), tr.artists.clone()));
                        }
                    }
                }
                if list.len() == 1 {
                    let (aid, name) = list.remove(0);
                    self.immersive_open = false;
                    self.navigate_to(ActiveView::Artist { id: aid.clone(), name }, true);
                    self.fetch_artist_brief(aid, false);
                } else if list.len() >= 2 {
                    self.ctx_menu = Some(ContextMenu::ArtistPicker {
                        x,
                        y,
                        artists: list,
                    });
                    self.invalidate();
                }
            }
            Action::OpenTrackAlbum(tr) => {
                if let Some(alid) = tr.album_id.filter(|s| !s.is_empty()) {
                    let title = if tr.album_title.is_empty() {
                        tr.title.clone()
                    } else {
                        tr.album_title.clone()
                    };
                    self.immersive_open = false;
                    self.navigate_to(ActiveView::Album { id: alid.clone(), title }, true);
                    self.fetch_album_detail(alid, false);
                }
            }
            Action::ShiftLyricsOffset(delta_ms) => {
                if let Some(tid) = self.current_track.as_ref().map(|t| t.id.clone()) {
                    if delta_ms == 0 {
                        self.config.lyrics_offsets_ms.remove(&tid);
                        self.show_toast("Сдвиг текста сброшен (0.0с)".into());
                    } else {
                        let cur = self.config.lyrics_offsets_ms.get(&tid).copied().unwrap_or(0);
                        let next = (cur + delta_ms).clamp(-15_000, 15_000);
                        if next == 0 {
                            self.config.lyrics_offsets_ms.remove(&tid);
                        } else {
                            self.config.lyrics_offsets_ms.insert(tid, next);
                        }
                        self.show_toast(format!("Сдвиг текста: {:+.1}с", next as f32 / 1000.0));
                    }
                    let _ = self.config.save();
                    self.invalidate();
                }
            }
            Action::CtxPlayNext(tr) => {
                if self.queue.is_empty() {
                    self.play_direct(vec![tr], 0);
                } else {
                    let pos = (self.queue_index + 1).min(self.queue.len());
                    let title = tr.title.clone();
                    self.queue.insert(pos, tr);
                    self.show_toast(format!("Следующим сыграет «{title}»"));
                }
            }
            Action::CtxAddToQueue(tr) => {
                let title = tr.title.clone();
                if self.queue.is_empty() {
                    self.play_direct(vec![tr], 0);
                } else {
                    self.queue.push(tr);
                    self.show_toast(format!("«{title}» добавлен в конец очереди"));
                }
            }
            Action::CtxAddToPlaylist(uid, kind, pl_title, tr) => {
                self.add_track_to_playlist(uid, kind, pl_title, tr);
            }
            Action::CtxRemoveFromPlaylist(uid, kind, idx) => {
                self.remove_track_from_playlist(uid, kind, idx);
            }
            Action::CtxTrackRadio(tr) => self.start_track_radio(tr),
            Action::CtxSimilarTracks(tr) => self.open_similar_tracks(tr),
            Action::CtxToggleDownload(tr) => self.download_single_track(tr),
            Action::CtxPlayExternalFallback(tr) => {
                self.play_request_id = self.play_request_id.wrapping_add(1);
                let req_id = self.play_request_id;
                self.current_track = Some(tr.clone());
                self.loading_stream = true;
                self.error_msg = None;
                self.status_msg = Some(format!(
                    "Ищем оригинал без цензуры (SC/YT): {} — {}",
                    tr.artists, tr.title
                ));
                let tx = self.tx.clone();
                let hwnd = self.hwnd as usize;
                thread::spawn(move || {
                    let ev = match find_external_fallback_audio(
                        &tr.artists,
                        &tr.title,
                        tr.duration_ms,
                        false,
                    ) {
                        Ok((ExternalAudioStream::DirectUrl { url, .. }, badge)) => {
                            match HttpStreamReader::open(url) {
                                Ok(reader) => WorkerEvent::StreamReady {
                                    request_id: req_id,
                                    reader,
                                    badge,
                                    track: tr,
                                },
                                Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                            }
                        }
                        Ok((ExternalAudioStream::LocalFile { path, .. }, badge)) => {
                            WorkerEvent::LocalFileReady {
                                request_id: req_id,
                                path,
                                badge,
                                track: tr,
                            }
                        }
                        Err(e) => WorkerEvent::StreamErr { request_id: req_id, msg: e },
                    };
                    let _ = tx.send(ev);
                    unsafe { PostMessageW(hwnd as HWND, WM_APP_EVENT, 0, 0) };
                });
                self.invalidate();
            }
            Action::CtxPickUncensoredFile(tr) => {
                if let Some(path) = pick_audio_file_dialog(
                    self.hwnd,
                    &format!("Выбери оригинал без цензуры для «{}»", tr.title),
                ) {
                    match AppConfig::save_uncensored_override(&tr.id, &path) {
                        Ok(()) => {
                            self.show_toast(format!("Оригинал привязан для «{}»", tr.title));
                            if self.current_track.as_ref().map(|c| c.id == tr.id).unwrap_or(false) {
                                self.start_current_queue_track();
                            }
                        }
                        Err(e) => self.error_msg = Some(format!("Ошибка сохранения: {e}")),
                    }
                }
            }
            Action::CtxRemoveUncensoredOverride(tr) => {
                let _ = AppConfig::remove_uncensored_override(&tr.id);
                self.show_toast(format!("Подмена оригинала убрана для «{}»", tr.title));
            }
            Action::CtxGoArtist(id, name) => {
                self.immersive_open = false;
                self.navigate_to(ActiveView::Artist { id: id.clone(), name }, true);
                self.fetch_artist_brief(id, false);
            }
            Action::CtxGoAlbum(id, title) => {
                self.immersive_open = false;
                self.navigate_to(ActiveView::Album { id: id.clone(), title }, true);
                self.fetch_album_detail(id, false);
            }
            Action::CtxDislike(tr) => self.dislike_track(tr),
            Action::CtxCopyTitle(tr) => {
                let s = format!("{} — {}", tr.artists, tr.title);
                copy_text_to_clipboard(self.hwnd, &s);
                self.show_toast(format!("Скопировано: {s}"));
            }
            Action::CtxCopyLink(tr) => {
                let link = if let Some(sc_id) = tr.id.strip_prefix("sc:") {
                    format!("https://soundcloud.com/tracks/{sc_id}")
                } else if let Some(yt_id) = tr.id.strip_prefix("yt:") {
                    format!("https://www.youtube.com/watch?v={yt_id}")
                } else {
                    match &tr.album_id {
                        Some(aid) if !aid.is_empty() => format!("https://music.yandex.ru/album/{aid}/track/{}", tr.id),
                        _ => format!("https://music.yandex.ru/track/{}", tr.id),
                    }
                };
                copy_text_to_clipboard(self.hwnd, &link);
                self.show_toast(format!("Ссылка скопирована: {link}"));
            }
            Action::CtxCreatePlaylistWithTrack => {
                self.modal = ActiveModal::CreatePlaylist;
                set_edit_text(self.edit_modal, "");
                self.sync_child_controls();
                unsafe { SetFocus(self.edit_modal) };
                self.invalidate();
            }
            Action::ToggleImmersive => {
                self.immersive_open = !self.immersive_open;
                if self.immersive_open {
                    self.fetch_lyrics_for_current();
                }
                self.sync_child_controls();
                self.invalidate();
            }
            Action::ToggleMiniPlayer => self.toggle_mini_player(),
            Action::OpenEqModal => {
                self.modal = ActiveModal::Equalizer;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::OpenSleepTimerModal => {
                self.modal = ActiveModal::SleepTimer;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::SelectEqPreset(idx) => {
                if let Some((name, bands)) = EQ_PRESETS.get(idx) {
                    self.config.eq_preset = idx as u8;
                    self.config.eq_bands = *bands;
                    self.audio.set_eq(*bands);
                    let _ = self.config.save();
                    self.show_toast(format!("Эквалайзер: {name}"));
                }
            }
            Action::SetPlaybackSpeed(pct) => {
                let sp = (pct as f32 / 100.0).clamp(0.5, 2.0);
                self.config.playback_speed = sp;
                self.audio.set_speed(sp);
                let _ = self.config.save();
                self.show_toast(format!("Скорость: {sp:.2}x"));
            }
            Action::ToggleReverb => {
                self.config.reverb_enabled = !self.config.reverb_enabled;
                self.audio.set_reverb(self.config.reverb_enabled);
                let _ = self.config.save();
                self.show_toast(if self.config.reverb_enabled {
                    "Reverb включён".into()
                } else {
                    "Reverb выключен".into()
                });
            }
            Action::ApplySlowedReverb => {
                let on = !(self.config.reverb_enabled && (self.config.playback_speed - 0.84).abs() < 0.03);
                self.config.playback_speed = if on { 0.84 } else { 1.0 };
                self.config.reverb_enabled = on;
                self.audio.set_speed(self.config.playback_speed);
                self.audio.set_reverb(on);
                let _ = self.config.save();
                self.show_toast(if on {
                    "Режим Slowed + Reverb включён (0.84x)".into()
                } else {
                    "Slowed + Reverb выключен (1.0x)".into()
                });
            }
            Action::ApplyNightcore => {
                let on = !(!self.config.reverb_enabled && (self.config.playback_speed - 1.24).abs() < 0.03);
                self.config.playback_speed = if on { 1.24 } else { 1.0 };
                self.config.reverb_enabled = false;
                self.audio.set_speed(self.config.playback_speed);
                self.audio.set_reverb(false);
                let _ = self.config.save();
                self.show_toast(if on {
                    "Режим Nightcore включён (1.24x)".into()
                } else {
                    "Nightcore выключен (1.0x)".into()
                });
            }
            Action::ResetEq => {
                self.config.eq_preset = 0;
                self.config.eq_bands = [0.0; 5];
                self.config.playback_speed = 1.0;
                self.config.reverb_enabled = false;
                self.audio.set_eq([0.0; 5]);
                self.audio.set_speed(1.0);
                self.audio.set_reverb(false);
                let _ = self.config.save();
                self.show_toast("Эквалайзер, скорость и эффекты сброшены".into());
            }
            Action::SetSleepTimer(val) => {
                self.sleep_timer = match val {
                    0 => {
                        self.show_toast("Таймер сна выключен".into());
                        SleepTimerMode::Off
                    }
                    1 => {
                        self.show_toast("Пауза после текущего трека".into());
                        SleepTimerMode::EndOfTrack
                    }
                    mins => {
                        self.show_toast(format!("Таймер сна: {mins} мин"));
                        SleepTimerMode::Until(Instant::now() + Duration::from_secs(mins as u64 * 60))
                    }
                };
                self.modal = ActiveModal::None;
                self.sync_child_controls();
                self.invalidate();
            }
            Action::SetThemeMode(mode) => {
                self.apply_theme_mode(mode);
            }
            Action::ToggleNormalizeLoudness => {
                self.config.normalize_loudness = !self.config.normalize_loudness;
                let gain = if self.config.normalize_loudness {
                    self.current_track.as_ref().map(|t| t.r128_gain_linear()).unwrap_or(1.0)
                } else {
                    1.0
                };
                self.audio.set_norm_gain(gain);
                let _ = self.config.save();
                self.show_toast(if self.config.normalize_loudness {
                    "Нормализация громкости R128 включена (-14 LUFS)".into()
                } else {
                    "Нормализация громкости R128 выключена".into()
                });
            }
            Action::ToggleAutoExternalFallback => {
                self.config.auto_external_fallback = !self.config.auto_external_fallback;
                let _ = self.config.save();
                self.show_toast(if self.config.auto_external_fallback {
                    "Авто-фоллбек удалённых треков (SC/YT) включён".into()
                } else {
                    "Авто-фоллбек удалённых треков выключен".into()
                });
            }
            Action::OpenAudioDevicePicker(x, y) => {
                let devices = list_output_devices();
                self.ctx_menu = Some(ContextMenu::AudioDevicePicker { x, y, devices });
                self.invalidate();
            }
            Action::SelectAudioDevice(dev) => {
                let was_playing = self.audio.snapshot().is_playing;
                let resume_pos = self.audio.snapshot().position_ms;
                self.config.audio_device = dev.clone();
                let _ = self.config.save();
                self.audio.set_output_device(dev.clone());
                let label = dev.unwrap_or_else(|| "Системное по умолчанию".into());
                self.show_toast(format!("Вывод аудио: {label}"));
                if was_playing && self.current_track.is_some() {
                    self.pending_resume_ms = resume_pos;
                    self.start_current_queue_track();
                }
            }
            Action::ToggleCrossfade => {
                self.config.crossfade_enabled = !self.config.crossfade_enabled;
                let _ = self.config.save();
                self.show_toast(if self.config.crossfade_enabled {
                    format!("Плавный кроссфейд включён ({} сек)", self.config.crossfade_secs)
                } else {
                    "Плавный кроссфейд выключен".into()
                });
            }
            Action::CycleCrossfadeSecs => {
                self.config.crossfade_secs = match self.config.crossfade_secs {
                    2 => 3,
                    3 => 5,
                    _ => 2,
                };
                self.config.crossfade_enabled = true;
                let _ = self.config.save();
                self.show_toast(format!("Кроссфейд: {} сек", self.config.crossfade_secs));
            }
            Action::ToggleDiscordRpc => {
                self.config.discord_rpc = !self.config.discord_rpc;
                let _ = self.config.save();
                self.discord_rpc.set_enabled(self.config.discord_rpc);
                if self.config.discord_rpc {
                    self.sync_discord_presence(true);
                    self.show_toast("Discord Rich Presence включён".into());
                } else {
                    self.show_toast("Discord Rich Presence выключен".into());
                }
            }
            Action::ToggleMinimizeToTray => {
                self.config.minimize_to_tray = !self.config.minimize_to_tray;
                let _ = self.config.save();
                self.invalidate();
            }
            Action::ClearDownloadsCache => {
                match AppConfig::clear_downloads_cache() {
                    Ok(n) => {
                        self.downloaded_ids.clear();
                        self.config.downloaded_meta.clear();
                        let _ = self.config.save();
                        self.show_toast(format!("Очищено {n} файлов из офлайн-кэша"));
                    }
                    Err(e) => self.error_msg = Some(e),
                }
            }
            Action::OpenConfigFolder => {
                let dir = AppConfig::app_dir();
                let _ = std::fs::create_dir_all(&dir);
                let op = to_wide("open");
                let path_w = to_wide(&dir.to_string_lossy());
                unsafe { ShellExecuteW(self.hwnd, op.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), SW_SHOW) };
            }
            Action::PlayerTogglePlay => {
                let snap = self.audio.snapshot();
                if snap.is_playing || snap.is_paused {
                    self.audio.toggle_pause();
                    self.sync_discord_presence(true);
                } else if self.current_track.is_some() && !self.queue.is_empty() {
                    self.start_current_queue_track();
                } else if !self.wave_tracks.is_empty() {
                    let q = self.wave_tracks.clone();
                    self.play_wave_tracks(q, 0);
                }
                self.invalidate();
            }
            Action::PlayerPrev => self.play_prev(),
            Action::PlayerNext => self.play_next(false),
            Action::PlayerToggleShuffle => {
                self.shuffle = !self.shuffle;
                self.invalidate();
            }
            Action::PlayerCycleRepeat => {
                self.repeat_mode = match self.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                self.invalidate();
            }
            Action::PlayerToggleLike => {
                if let Some(tr) = self.current_track.clone() {
                    self.toggle_like(tr);
                }
            }
            Action::PlayerDislikeCurrent => {
                if let Some(tr) = self.current_track.clone() {
                    self.dislike_track(tr);
                }
            }
            Action::PlayerToggleFlac => {
                self.config.prefer_flac = !self.config.prefer_flac;
                let _ = self.config.save();
                self.show_toast(if self.config.prefer_flac {
                    "Приоритет качества: FLAC HQ".into()
                } else {
                    "Приоритет качества: MP3 320".into()
                });
            }
            Action::PlayerToggleMute => self.toggle_mute(),
            Action::PlayerToggleLyrics => {
                self.right_drawer = if self.right_drawer == RightDrawer::Lyrics {
                    RightDrawer::None
                } else {
                    self.fetch_lyrics_for_current();
                    RightDrawer::Lyrics
                };
                self.sync_child_controls();
                self.invalidate();
            }
            Action::PlayerToggleQueue => {
                self.right_drawer = if self.right_drawer == RightDrawer::Queue {
                    RightDrawer::None
                } else {
                    RightDrawer::Queue
                };
                self.sync_child_controls();
                self.invalidate();
            }
            Action::SeekToMs(ms) => {
                self.lyrics_manual_until = None;
                self.audio.seek(Duration::from_millis(ms));
                self.invalidate();
            }
            Action::QueueJump(i) => {
                if i < self.queue.len() {
                    self.queue_index = i;
                    self.start_current_queue_track();
                }
            }
            Action::ToggleCensor => {
                let next = !self.config.uncensored_mode;
                self.config.uncensored_mode = next;
                self.preloaded_stream = None;
                self.preloading_track_id = None;
                let _ = self.config.save();
                if next {
                    self.show_toast("Без цензуры ВКЛ: 18+ треки подменяются на оригиналы (SC/YT)".into());
                } else {
                    self.show_toast("Без цензуры ВЫКЛ: стандартный аудиопоток Яндекс Музыки".into());
                }
                // If an explicit Yandex track is currently loaded, immediately switch its audio stream!
                if let Some(cur) = self.current_track.clone() {
                    if cur.explicit && !cur.id.starts_with("sc:") && !cur.id.starts_with("yt:") {
                        let snap = self.audio.snapshot();
                        if snap.is_playing {
                            self.pending_resume_ms = snap.position_ms;
                            self.start_current_queue_track();
                        }
                    }
                }
            }
            Action::TrimRam => {
                trim_working_set();
                self.record_ram_sample();
                self.show_toast("Рабочий набор RAM очищен".into());
            }
            Action::Logout => {
                self.audio.stop();
                self.account = None;
                self.client = None;
                self.config.token.clear();
                let _ = self.config.save();
                self.current_track = None;
                self.queue.clear();
                self.wave_tracks.clear();
                self.wave_is_active_context = false;
                self.wave_session_id = None;
                self.wave_batch_id = None;
                self.wave_track_batches.clear();
                self.wave_pending_feedbacks.clear();
                self.wave_terminated = false;
                self.wave_reshuffle = false;
                self.wave_display_title = "Моя волна".to_string();
                self.liked_tracks.clear();
                self.liked_ids.clear();
                self.playlists.clear();
                self.playlist_tracks.clear();
                self.immersive_open = false;
                self.modal = ActiveModal::None;
                set_edit_text(self.edit_token, "");
                let wtitle = to_wide("YM-RS — Яндекс Музыка");
                unsafe { SetWindowTextW(self.hwnd, wtitle.as_ptr()) };
                self.sync_child_controls();
                self.invalidate();
            }
        }
    }

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        self.mouse_x = x;
        self.mouse_y = y;

        // Close context menu if clicking outside it; keep open if clicking non-interactive header/padding
        if self.ctx_menu.is_some() {
            for h in self.hits.iter().rev() {
                if h.rect.contains(x, y) {
                    let act = h.action.clone();
                    if matches!(act, Action::NoOp) {
                        return;
                    }
                    if matches!(act, Action::CtxCreatePlaylistWithTrack) {
                        self.pending_playlist_track = match self.ctx_menu.as_ref() {
                            Some(ContextMenu::Track { track, .. }) => Some(track.clone()),
                            _ => None,
                        };
                    }
                    self.execute_action(act);
                    return;
                }
            }
            self.ctx_menu = None;
            self.invalidate();
            return;
        }

        // EQ interactive vertical sliders drag
        if matches!(self.modal, ActiveModal::Equalizer) {
            for i in 0..5 {
                if self.eq_slider_rects[i].contains(x, y) {
                    self.dragging_eq_band = Some(i);
                    unsafe { SetCapture(self.hwnd) };
                    self.apply_eq_at(i, y);
                    return;
                }
            }
        }

        // Interactive vertical volume slider popover on "Моя волна"
        if self.wave_vol_open && self.active_view == ActiveView::Home && matches!(self.modal, ActiveModal::None) {
            if self.wave_vol_track_rect.contains(x, y) {
                self.dragging_wave_vol = true;
                unsafe { SetCapture(self.hwnd) };
                self.apply_wave_vol_at(y);
                return;
            }
            if !self.wave_vol_popover_rect.contains(x, y) && !self.wave_vol_btn_rect.contains(x, y) {
                self.wave_vol_open = false;
                self.invalidate();
            }
        }

        // Seek & Volume bars (only when no modal open)
        if matches!(self.modal, ActiveModal::None) && self.account.is_some() {
            if self.seek_bar_rect.contains(x, y) && self.current_track.is_some() {
                self.dragging_seek = true;
                unsafe { SetCapture(self.hwnd) };
                self.apply_seek_at(x);
                return;
            }
            if !self.mini_mode && self.vol_bar_rect.contains(x, y) {
                self.dragging_vol = true;
                unsafe { SetCapture(self.hwnd) };
                self.apply_vol_at(x);
                return;
            }
        }

        // Start potential drag-and-drop reorder inside Queue drawer
        if matches!(self.modal, ActiveModal::None)
            && !self.immersive_open
            && self.right_drawer == RightDrawer::Queue
        {
            for &(idx, r) in &self.queue_row_rects {
                if r.contains(x, y) {
                    self.dragging_queue_idx = Some(idx);
                    self.drag_queue_start_y = y;
                    self.drag_queue_active = false;
                    self.drag_queue_target = Some(idx);
                    unsafe { SetCapture(self.hwnd) };
                    return;
                }
            }
        }

        for h in self.hits.iter().rev() {
            if h.rect.contains(x, y) {
                let act = h.action.clone();
                self.execute_action(act);
                return;
            }
        }
    }

    fn on_rbutton_down(&mut self, x: i32, y: i32) {
        self.mouse_x = x;
        self.mouse_y = y;
        if !matches!(self.modal, ActiveModal::None) || self.account.is_none() {
            return;
        }
        // RMB on any lyric line (Lyrics drawer OR Immersive fullscreen) -> copy quote!
        for (r, line_txt) in &self.lyric_row_hits {
            if r.contains(x, y) && !line_txt.trim().is_empty() {
                let quote = if let Some(ref tr) = self.current_track {
                    format!("«{}» — {} — {}", line_txt.trim(), tr.artists, tr.title)
                } else {
                    format!("«{}»", line_txt.trim())
                };
                copy_text_to_clipboard(self.hwnd, &quote);
                self.show_toast("Цитата скопирована в буфер".into());
                return;
            }
        }
        if self.immersive_open {
            return;
        }
        for h in self.hits.iter().rev() {
            if h.rect.contains(x, y) {
                match h.action.clone() {
                    Action::PlayerToggleMute | Action::ToggleWaveVolPopover => {
                        self.execute_action(Action::OpenAudioDevicePicker(x - 160, y - 180));
                        return;
                    }
                    Action::OpenTrackMenu(tr, pl_ctx, _, _) => {
                        self.ctx_menu = Some(ContextMenu::Track {
                            x,
                            y,
                            track: tr,
                            playlist_ctx: pl_ctx,
                        });
                        self.invalidate();
                        return;
                    }
                    Action::WavePlayAlbum(id, title) => {
                        self.execute_action(Action::OpenAlbum(id, title));
                        return;
                    }
                    Action::WavePlayPlaylist(uid, kind, title) => {
                        self.execute_action(Action::OpenPlaylist(uid, kind, title));
                        return;
                    }
                    Action::WavePlayArtist(id, name) => {
                        self.execute_action(Action::OpenArtist(id, name));
                        return;
                    }
                    Action::StartStationWave(st_id, st_name) => {
                        if let Some(aid) = st_id.strip_prefix("artist:") {
                            self.execute_action(Action::OpenArtist(aid.to_string(), st_name));
                            return;
                        }
                    }
                    Action::PlayTrackAt(idx) => {
                        if let Some(tr) = self.filtered_view_tracks().get(idx).cloned() {
                            let pl_ctx = match self.active_view {
                                ActiveView::Playlist { uid, kind, .. } => {
                                    if self.account.as_ref().map(|a| a.uid == uid).unwrap_or(false)
                                        && self.playlists.iter().any(|p| p.uid == uid && p.kind == kind)
                                    {
                                        Some((uid, kind, idx))
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            };
                            self.ctx_menu = Some(ContextMenu::Track {
                                x,
                                y,
                                track: tr,
                                playlist_ctx: pl_ctx,
                            });
                            self.invalidate();
                            return;
                        }
                    }
                    Action::PlayTrackDirect(tr, _, _) => {
                        self.ctx_menu = Some(ContextMenu::Track {
                            x,
                            y,
                            track: tr,
                            playlist_ctx: None,
                        });
                        self.invalidate();
                        return;
                    }
                    _ => {}
                }
            }
        }
        self.ctx_menu = None;
        self.invalidate();
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        self.mouse_x = x;
        self.mouse_y = y;
        if let Some(band) = self.dragging_eq_band {
            self.apply_eq_at(band, y);
            return;
        }
        if self.dragging_wave_vol {
            self.apply_wave_vol_at(y);
            return;
        }
        if let Some(src_idx) = self.dragging_queue_idx {
            if !self.drag_queue_active && (y - self.drag_queue_start_y).abs() >= 7 {
                self.drag_queue_active = true;
            }
            if self.drag_queue_active {
                let mut tgt = src_idx;
                for &(idx, r) in &self.queue_row_rects {
                    if y >= r.top && y <= r.bottom + 4 {
                        tgt = idx;
                        break;
                    }
                }
                self.drag_queue_target = Some(tgt);
                unsafe { SetCursor(self.gdi.cursor_hand) };
                self.invalidate();
            }
            return;
        }
        if self.dragging_seek {
            self.apply_seek_at(x);
            return;
        }
        if self.dragging_vol {
            self.apply_vol_at(x);
            return;
        }

        // Check seek bar hover for smooth floating timestamp tooltip
        let seek_hov = matches!(self.modal, ActiveModal::None)
            && self.account.is_some()
            && self.seek_bar_rect.contains(x, y);
        if seek_hov {
            let (w, _) = self.client_size();
            self.hover_seek_ratio = Some((x as f32 / w.max(1) as f32).clamp(0.0, 1.0));
            unsafe { SetCursor(self.gdi.cursor_hand) };
            self.last_seek_hover = true;
            self.invalidate();
            return;
        } else if self.last_seek_hover {
            self.last_seek_hover = false;
            self.hover_seek_ratio = None;
            self.invalidate();
        }

        let mut hover_idx = None;
        let mut hand = false;
        for (i, h) in self.hits.iter().enumerate().rev() {
            if h.rect.contains(x, y) {
                hover_idx = Some(i);
                hand = h.hand;
                break;
            }
        }
        unsafe { SetCursor(if hand { self.gdi.cursor_hand } else { self.gdi.cursor_arrow }) };
        if hover_idx != self.last_hover_idx {
            self.last_hover_idx = hover_idx;
            self.invalidate();
        }
    }

    fn on_lbutton_up(&mut self) {
        if let Some(src) = self.dragging_queue_idx.take() {
            let was_drag = self.drag_queue_active;
            let tgt = self.drag_queue_target.take();
            self.drag_queue_active = false;
            unsafe { ReleaseCapture() };
            if was_drag {
                if let Some(dst) = tgt {
                    if src < self.queue.len() && dst < self.queue.len() && src != dst {
                        let cur_id = self.queue.get(self.queue_index).map(|t| t.id.clone());
                        let moved = self.queue.remove(src);
                        self.queue.insert(dst, moved);
                        if let Some(cid) = cur_id {
                            if let Some(new_cur) = self.queue.iter().position(|t| t.id == cid) {
                                self.queue_index = new_cur;
                            }
                        }
                        self.show_toast("Порядок очереди обновлён".into());
                    }
                }
            } else {
                self.execute_action(Action::QueueJump(src));
            }
            self.invalidate();
            return;
        }
        if self.dragging_seek || self.dragging_vol || self.dragging_wave_vol || self.dragging_eq_band.is_some() {
            self.dragging_seek = false;
            self.dragging_vol = false;
            self.dragging_wave_vol = false;
            self.dragging_eq_band = None;
            unsafe { ReleaseCapture() };
            let _ = self.config.save();
            self.invalidate();
        }
    }

    fn apply_eq_at(&mut self, band: usize, y: i32) {
        let r = self.eq_slider_rects[band];
        let top = r.top + 10;
        let bot = r.bottom - 10;
        let h = (bot - top).max(1);
        let norm = ((y - top) as f32 / h as f32).clamp(0.0, 1.0);
        let db = ((1.0 - norm * 2.0) * 12.0 * 2.0).round() / 2.0; // 0.5 dB steps
        self.config.eq_bands[band] = db.clamp(-12.0, 12.0);
        self.config.eq_preset = 255; // Custom
        self.audio.set_eq(self.config.eq_bands);
        self.invalidate();
    }

    fn save_window_geometry(&mut self) {
        self.flush_active_play_stat();
        if let Some(ref tr) = self.current_track {
            self.config.last_track = Some(SavedTrack::from(tr));
            let snap = self.audio.snapshot();
            self.config.last_position_ms = if snap.position_ms > 0 {
                snap.position_ms
            } else {
                self.pending_resume_ms
            };
            self.config.last_queue = self.queue.iter().take(30).map(SavedTrack::from).collect();
        }
        if !self.mini_mode && unsafe { IsIconic(self.hwnd) == 0 } {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(self.hwnd, &mut rc) != 0 } {
                if rc.width() >= 800 && rc.height() >= 520 {
                    self.config.win_x = Some(rc.left);
                    self.config.win_y = Some(rc.top);
                    self.config.win_w = Some(rc.width());
                    self.config.win_h = Some(rc.height());
                }
            }
        }
        let _ = self.config.save();
    }

    fn apply_seek_at(&mut self, x: i32) {
        let r = self.seek_bar_rect;
        if r.width() <= 0 {
            return;
        }
        let ratio = ((x - r.left) as f32 / r.width() as f32).clamp(0.0, 1.0);
        self.hover_seek_ratio = Some(ratio);
        let snap = self.audio.snapshot();
        let dur = snap
            .duration_ms
            .max(self.current_track.as_ref().map(|t| t.duration_ms).unwrap_or(0));
        if dur > 0 {
            self.audio
                .seek(Duration::from_millis((dur as f64 * ratio as f64) as u64));
        }
        self.invalidate();
    }

    fn apply_vol_at(&mut self, x: i32) {
        let r = self.vol_bar_rect;
        if r.width() <= 0 {
            return;
        }
        let v = ((x - r.left) as f32 / r.width() as f32).clamp(0.0, 1.0);
        self.muted = v <= 0.01;
        if v > 0.01 {
            self.pre_mute_volume = v;
        }
        self.config.volume = v;
        self.audio.set_volume(v);
        self.invalidate();
    }

    fn apply_wave_vol_at(&mut self, y: i32) {
        let r = self.wave_vol_track_rect;
        let top = r.top + 8;
        let bot = r.bottom - 8;
        let h = (bot - top).max(1);
        let v = (1.0 - ((y - top) as f32 / h as f32)).clamp(0.0, 1.0);
        self.muted = v <= 0.01;
        if v > 0.01 {
            self.pre_mute_volume = v;
        }
        self.config.volume = v;
        self.audio.set_volume(v);
        self.invalidate();
    }

    fn on_wheel(&mut self, delta: i16) {
        if !matches!(self.modal, ActiveModal::None) || self.ctx_menu.is_some() {
            return;
        }
        // Mouse wheel over volume button or open volume popover smoothly adjusts volume by 5%!
        if self.active_view == ActiveView::Home
            && !self.immersive_open
            && (self.wave_vol_btn_rect.contains(self.mouse_x, self.mouse_y)
                || (self.wave_vol_open && self.wave_vol_popover_rect.contains(self.mouse_x, self.mouse_y)))
        {
            let dv = if delta > 0 { 0.05 } else { -0.05 };
            let v = (self.config.volume + dv).clamp(0.0, 1.0);
            self.muted = v <= 0.01;
            if v > 0.01 {
                self.pre_mute_volume = v;
            }
            self.config.volume = v;
            self.audio.set_volume(v);
            let _ = self.config.save();
            self.invalidate();
            return;
        }
        let step = if delta > 0 { -78 } else { 78 };
        let (w, _) = self.client_size();
        if self.immersive_open {
            self.lyrics_scroll = (self.lyrics_scroll + step).max(0);
            self.lyrics_manual_until = Some(Instant::now() + Duration::from_secs(5));
        } else if self.right_drawer == RightDrawer::Queue && self.mouse_x > self.content_right(w) {
            self.queue_scroll_y = (self.queue_scroll_y + step).max(0);
        } else if self.right_drawer == RightDrawer::Lyrics && self.mouse_x > self.content_right(w) {
            self.lyrics_scroll = (self.lyrics_scroll + step).max(0);
            self.lyrics_manual_until = Some(Instant::now() + Duration::from_secs(5));
        } else if self.active_view == ActiveView::Home {
            // Smooth inertial physics on the left Wave wheel!
            self.wheel_scroll_pos = self.scroll_y as f32;
            let impulse = if delta > 0 { -28.0 } else { 28.0 };
            self.wheel_scroll_vel = (self.wheel_scroll_vel + impulse).clamp(-96.0, 96.0);
        } else {
            self.scroll_y = (self.scroll_y + step).clamp(0, self.max_scroll_y);
        }
        self.invalidate();
    }

    fn on_keydown(&mut self, vk: usize) {
        let focus = unsafe { GetFocus() };
        let in_edit = focus == self.edit_token
            || focus == self.edit_search
            || focus == self.edit_filter
            || focus == self.edit_modal;

        if vk == VK_ESCAPE {
            if self.ctx_menu.is_some() {
                self.ctx_menu = None;
                self.invalidate();
                return;
            }
            if self.wave_vol_open {
                self.wave_vol_open = false;
                self.invalidate();
                return;
            }
            if !matches!(self.modal, ActiveModal::None) {
                self.execute_action(Action::ModalCancel);
                return;
            }
            if self.immersive_open {
                self.execute_action(Action::ToggleImmersive);
                return;
            }
            if in_edit {
                unsafe { SetFocus(self.hwnd) };
                self.sync_child_controls();
                self.invalidate();
                return;
            }
            if self.right_drawer != RightDrawer::None {
                self.right_drawer = RightDrawer::None;
                self.sync_child_controls();
                self.invalidate();
                return;
            }
        }

        if vk == VK_RETURN {
            if focus == self.edit_token {
                self.execute_action(Action::LoginSubmit);
                return;
            }
            if focus == self.edit_search {
                self.execute_action(Action::RunSearch);
                return;
            }
            if focus == self.edit_modal {
                self.execute_action(Action::ModalConfirm);
                return;
            }
        }

        if in_edit || self.account.is_none() {
            return;
        }

        let ctrl = unsafe { (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0 };
        match vk {
            VK_SPACE => self.execute_action(Action::PlayerTogglePlay),
            VK_RIGHT if ctrl => self.play_next(false),
            VK_LEFT if ctrl => self.play_prev(),
            VK_RIGHT => {
                let s = self.audio.snapshot();
                self.audio
                    .seek(Duration::from_millis(s.position_ms.saturating_add(5000)));
            }
            VK_LEFT => {
                let s = self.audio.snapshot();
                self.audio
                    .seek(Duration::from_millis(s.position_ms.saturating_sub(5000)));
            }
            VK_M => self.toggle_mute(),
            VK_F if ctrl => self.execute_action(Action::NavSearch),
            VK_L if ctrl => self.execute_action(Action::PlayerToggleLyrics),
            _ => {}
        }
    }
}

// ============================================================================
// GDI Helpers & Win32 Window Loop
// ============================================================================

fn fill_rect_color(hdc: HDC, rect: RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FillRect(hdc, &rect, br);
        DeleteObject(br);
    }
}

fn draw_round_rect(hdc: HDC, r: RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
    unsafe {
        let br = CreateSolidBrush(fill);
        let pen = match border {
            Some(bc) => CreatePen(PS_SOLID, 1, bc),
            None => CreatePen(PS_NULL, 0, 0),
        };
        let ob = SelectObject(hdc, br);
        let op = SelectObject(hdc, pen);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(br);
        DeleteObject(pen);
    }
}

fn draw_text(hdc: HDC, text: &str, mut rect: RECT, font: HFONT, color: COLORREF, flags: u32) {
    let w = to_wide(text);
    unsafe {
        let of = SelectObject(hdc, font);
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut rect, flags | DT_NOPREFIX);
        SelectObject(hdc, of);
    }
}

fn get_edit_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        from_wide(&buf)
    }
}

fn set_edit_text(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    let w = to_wide(text);
    unsafe { SetWindowTextW(hwnd, w.as_ptr()) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;

    match msg {
        WM_CREATE => {
            let mut state = Box::new(AppState::new(hwnd));
            state.apply_dwm_chrome();
            if !state.gdi.app_icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG, state.gdi.app_icon as LPARAM);
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL, state.gdi.app_icon as LPARAM);
                let nid = make_tray_data(hwnd, TRAY_ICON_ID, WM_TRAYICON, state.gdi.app_icon, "YM-RS — Яндекс Музыка");
                Shell_NotifyIconW(NIM_ADD, &nid);
            }
            state.init_controls();
            SetTimer(hwnd, TIMER_TICK_ID, 40, ptr::null());
            RegisterHotKey(hwnd, HOTKEY_PLAY_PAUSE, 0, VK_MEDIA_PLAY_PAUSE);
            RegisterHotKey(hwnd, HOTKEY_NEXT, 0, VK_MEDIA_NEXT_TRACK);
            RegisterHotKey(hwnd, HOTKEY_PREV, 0, VK_MEDIA_PREV_TRACK);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            0
        }
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam as *mut MINMAXINFO);
            let mini = if !ptr.is_null() { (*ptr).mini_mode } else { false };
            if mini {
                mmi.ptMinTrackSize.x = 340;
                mmi.ptMinTrackSize.y = 110;
            } else {
                mmi.ptMinTrackSize.x = 840;
                mmi.ptMinTrackSize.y = 560;
            }
            0
        }
        WM_CLOSE => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.save_window_geometry();
                if st.config.minimize_to_tray {
                    ShowWindow(hwnd, SW_HIDE);
                    return 0;
                }
            }
            DestroyWindow(hwnd);
            0
        }
        WM_TRAYICON => {
            if !ptr.is_null() {
                let ev = (lparam & 0xFFFF) as u32;
                if ev == WM_LBUTTONDBLCLK || ev == WM_LBUTTONUP {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                } else if ev == WM_RBUTTONUP {
                    let st = &mut *ptr;
                    let hmenu = CreatePopupMenu();
                    if !hmenu.is_null() {
                        let s_open = to_wide("Открыть YM-RS");
                        let s_play = to_wide(if st.audio.snapshot().is_playing { "Пауза" } else { "Играть" });
                        let s_next = to_wide("Следующий трек");
                        let s_prev = to_wide("Предыдущий трек");
                        let s_exit = to_wide("Выход");
                        AppendMenuW(hmenu, MF_STRING, TRAY_CMD_OPEN, s_open.as_ptr());
                        AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                        AppendMenuW(hmenu, MF_STRING, TRAY_CMD_PLAY_PAUSE, s_play.as_ptr());
                        AppendMenuW(hmenu, MF_STRING, TRAY_CMD_NEXT, s_next.as_ptr());
                        AppendMenuW(hmenu, MF_STRING, TRAY_CMD_PREV, s_prev.as_ptr());
                        AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                        AppendMenuW(hmenu, MF_STRING, TRAY_CMD_EXIT, s_exit.as_ptr());
                        let mut pt = POINT::default();
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            hmenu,
                            TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            ptr::null(),
                        ) as usize;
                        DestroyMenu(hmenu);
                        match cmd {
                            TRAY_CMD_OPEN => {
                                ShowWindow(hwnd, SW_RESTORE);
                                SetForegroundWindow(hwnd);
                            }
                            TRAY_CMD_PLAY_PAUSE => st.execute_action(Action::PlayerTogglePlay),
                            TRAY_CMD_NEXT => st.play_next(false),
                            TRAY_CMD_PREV => st.play_prev(),
                            TRAY_CMD_EXIT => {
                                st.save_window_geometry();
                                DestroyWindow(hwnd);
                            }
                            _ => {}
                        }
                    }
                }
            }
            0
        }
        WM_SIZE => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.sync_child_controls();
                st.invalidate();
            }
            0
        }
        WM_CTLCOLOREDIT => {
            if !ptr.is_null() {
                let st = &*ptr;
                let pal = st.pal();
                let hdc = wparam as HDC;
                SetTextColor(hdc, pal.text);
                SetBkColor(hdc, pal.input_bg);
                return st.gdi.brush_input as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                let id = wparam & 0xFFFF;
                let code = ((wparam >> 16) & 0xFFFF) as u16;
                if code == EN_CHANGE {
                    if id == ID_EDIT_FILTER {
                        st.filter_text = get_edit_text(st.edit_filter);
                        st.scroll_y = 0;
                        st.invalidate();
                    } else if id == ID_EDIT_SEARCH {
                        st.last_suggest_at = Instant::now();
                        st.invalidate();
                    }
                } else if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                    st.sync_child_controls();
                    st.invalidate();
                }
            }
            0
        }
        WM_HOTKEY => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                match wparam as i32 {
                    HOTKEY_PLAY_PAUSE => st.execute_action(Action::PlayerTogglePlay),
                    HOTKEY_NEXT => st.play_next(false),
                    HOTKEY_PREV => st.play_prev(),
                    _ => {}
                }
            }
            0
        }
        WM_APPCOMMAND => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                let cmd = (((lparam as usize) >> 16) & 0x0FFF) as u16;
                match cmd {
                    APPCOMMAND_MEDIA_PLAY_PAUSE => {
                        st.execute_action(Action::PlayerTogglePlay);
                        return 1;
                    }
                    APPCOMMAND_MEDIA_PLAY => {
                        if !st.audio.snapshot().is_playing {
                            st.execute_action(Action::PlayerTogglePlay);
                        }
                        return 1;
                    }
                    APPCOMMAND_MEDIA_PAUSE => {
                        if st.audio.snapshot().is_playing {
                            st.execute_action(Action::PlayerTogglePlay);
                        }
                        return 1;
                    }
                    APPCOMMAND_MEDIA_STOP => {
                        st.audio.stop();
                        st.sync_discord_presence(true);
                        st.invalidate();
                        return 1;
                    }
                    APPCOMMAND_MEDIA_NEXTTRACK => {
                        st.play_next(false);
                        return 1;
                    }
                    APPCOMMAND_MEDIA_PREVIOUSTRACK => {
                        st.play_prev();
                        return 1;
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_APP_EVENT => {
            if !ptr.is_null() {
                (*ptr).drain_events();
            }
            0
        }
        WM_APP_SMTC => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                match wparam as i32 {
                    SMTC_BTN_PLAY => {
                        if !st.audio.snapshot().is_playing {
                            st.execute_action(Action::PlayerTogglePlay);
                        }
                    }
                    SMTC_BTN_PAUSE => {
                        if st.audio.snapshot().is_playing {
                            st.execute_action(Action::PlayerTogglePlay);
                        }
                    }
                    SMTC_BTN_STOP => {
                        st.audio.stop();
                        st.sync_smtc(true);
                        st.sync_discord_presence(true);
                        st.invalidate();
                    }
                    SMTC_BTN_NEXT => st.play_next(false),
                    SMTC_BTN_PREVIOUS => st.play_prev(),
                    _ => {}
                }
            }
            0
        }
        WM_TIMER => {
            if !ptr.is_null() && wparam == TIMER_TICK_ID {
                (*ptr).on_timer();
            }
            0
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT {
                hdc: ptr::null_mut(),
                fErase: 0,
                rcPaint: RECT::default(),
                fRestore: 0,
                fIncUpdate: 0,
                rgbReserved: [0; 32],
            };
            let hdc = BeginPaint(hwnd, &mut ps);
            if !ptr.is_null() {
                (*ptr).paint(hdc);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_LBUTTONDOWN => {
            if !ptr.is_null() {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                (*ptr).on_lbutton_down(x, y);
            }
            0
        }
        WM_RBUTTONDOWN => {
            if !ptr.is_null() {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                (*ptr).on_rbutton_down(x, y);
            }
            0
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                (*ptr).on_mouse_move(x, y);
            }
            0
        }
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                (*ptr).on_lbutton_up();
            }
            0
        }
        WM_MOUSEWHEEL => {
            if !ptr.is_null() {
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                (*ptr).on_wheel(delta);
            }
            0
        }
        WM_KEYDOWN => {
            if !ptr.is_null() {
                (*ptr).on_keydown(wparam);
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_TICK_ID);
            UnregisterHotKey(hwnd, HOTKEY_PLAY_PAUSE);
            UnregisterHotKey(hwnd, HOTKEY_NEXT);
            UnregisterHotKey(hwnd, HOTKEY_PREV);
            let nid = make_tray_data(hwnd, TRAY_ICON_ID, WM_TRAYICON, ptr::null_mut(), "");
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if !ptr.is_null() {
                (*ptr).save_window_geometry();
                (*ptr).discord_rpc.shutdown();
                drop(Box::from_raw(ptr));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_window() {
    unsafe {
        let inst = GetModuleHandleW(ptr::null());
        let cls_name = to_wide("YmRsNativeWinV2");
        let wnd_title = to_wide("YM-RS — Яндекс Музыка");
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: cls_name.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        RegisterClassExW(&wc);

        let saved_cfg = AppConfig::load();
        let init_x = saved_cfg.win_x.unwrap_or(CW_USEDEFAULT);
        let init_y = saved_cfg.win_y.unwrap_or(CW_USEDEFAULT);
        let init_w = saved_cfg.win_w.unwrap_or(1220).clamp(860, 2560);
        let init_h = saved_cfg.win_h.unwrap_or(780).clamp(580, 1440);

        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            wnd_title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            init_x,
            init_y,
            init_w,
            init_h,
            ptr::null_mut(),
            ptr::null_mut(),
            inst,
            ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut msg = MSG {
            hwnd: ptr::null_mut(),
            message: 0,
            wParam: 0,
            lParam: 0,
            time: 0,
            pt: POINT::default(),
        };
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            if (msg.message == WM_KEYDOWN || msg.message == WM_CHAR)
                && (msg.wParam == VK_RETURN || msg.wParam == VK_ESCAPE)
            {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if msg.hwnd == st.edit_token
                        || msg.hwnd == st.edit_search
                        || msg.hwnd == st.edit_filter
                        || msg.hwnd == st.edit_modal
                    {
                        if msg.message == WM_KEYDOWN {
                            st.on_keydown(msg.wParam);
                        }
                        continue;
                    }
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
