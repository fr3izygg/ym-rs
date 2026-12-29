<div align="center">

# ✦ YM-RS

### Ultra-Lightweight Native Yandex Music Desktop Client in Rust + Win32

*2026 Yandex Music UI · **4–12 MB RAM** instead of 1.3 GB Electron · SoundCloud & YouTube · Uncensored Originals · Wrapped Stats*

**[🇬🇧 English](README.md) · [🇷🇺 Русский](README.ru.md)**

[![Release](https://img.shields.io/github/v/release/fr3izygg/ym-rs?style=flat-square&color=FFCC00&label=Release)](https://github.com/fr3izygg/ym-rs/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/fr3izygg/ym-rs/total?style=flat-square&color=22C55E&label=Downloads)](https://github.com/fr3izygg/ym-rs/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/fr3izygg/ym-rs/ci.yml?branch=main&style=flat-square&label=Build)](https://github.com/fr3izygg/ym-rs/actions/workflows/ci.yml)
![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?style=flat-square&logo=windows)
![RAM](https://img.shields.io/badge/RAM-4--12%20MB-22C55E?style=flat-square)
![Binary](https://img.shields.io/badge/Binary-~3.4%20MB-FFCC00?style=flat-square)
![License](https://img.shields.io/badge/License-MIT-A855F7?style=flat-square)

<br />

### ⬇️ [Download `ym-rs.exe` (Windows x64 — Latest Release)](https://github.com/fr3izygg/ym-rs/releases/latest)
<sub>Single portable <code>.exe</code> (~3.4 MB) · No installer · No WebView2 · No <code>ffmpeg</code> required</sub>

</div>

---

## Why YM-RS?

The official Yandex Music desktop app runs on **Electron (Chromium)** and routinely consumes **900–1,350 MB of RAM** in the background. **YM-RS** is written from scratch in pure **Rust** on top of native **Win32 GDI**, **WinHTTP**, **WASAPI (`rodio` / `symphonia`)**, and **WinRT SMTC** — zero browser engine, zero Electron bloat, and instant cold startup.

| Metric | Official App (Electron) | **YM-RS (Rust + Win32)** |
| :--- | :---: | :---: |
| Memory usage (Working Set) | ~900 – 1,350 MB | **~4 – 12 MB** |
| Executable size | ~350+ MB | **~3.4 MB** (single `.exe`) |
| Cold startup time | 4 – 8 s | **< 0.3 s** |
| SoundCloud & YouTube in one player | No | **Yes (search, links, migration)** |
| Uncensored / unavailable track fallback | No | **Yes (auto SC/YT + local file)** |
| Real-time DSP EQ, `Slowed + Reverb`, R128 | Partial | **Full real-time DSP** |
| Discord Rich Presence out of the box | Plugins only | **Built-in (Win32 Named Pipe)** |

---

## Screenshots

<details open>
<summary><b>My Wave (2026 UI) · Multi-Service Search · Wrapped Stats · Login Screen</b></summary>

| My Wave (2026 Native UI) | Multi-Service Search (YM + SC + YT) |
| :---: | :---: |
| ![My Wave](docs/wave.png) | ![Search](docs/search.png) |

| Listening Stats ("Wrapped" Style) | 2-Step Login Screen |
| :---: | :---: |
| ![Stats](docs/stats.png) | ![Login](docs/login.png) |

</details>

---

## Key Features

### ✦ 2026 Yandex Music Interface & "My Wave"
- Full-scale **My Wave** stage with an audio-reactive yellow/magenta orb (zero-alloc DIB, 25 FPS), embedded geometric **`Onest`** typography, and native Windows 11 dark titlebar.
- Inertial curved left wheel with hover `▶` quick-play buttons, pinned **My Wave** reset card, solo-first artist playback, and a floating vertical volume popover.
- Complete Wave customization (activity, character, mood, language), **Shake Wave**, **Stations ("Потоки")**, **For You & Trends**, **AI-Set**, **New Releases**, **Top-100 Chart**, and **Similar Tracks**.
- 3 built-in themes: **Yandex 2026**, **Graphite**, and **Light**.

### 🌐 Multi-Service: Yandex Music + SoundCloud + YouTube / YouTube Music
- Source switcher pills right inside Search: `Yandex Music` | `SoundCloud` | `YouTube` | `All Services`.
- **Universal URL resolver in Search**: paste any **track, playlist, album, artist, SoundCloud profile/likes (`.../likes`), short `on.soundcloud.com`, YouTube channel (`@handle` / `/channel/...`), or Yandex Music URL** to immediately open the matching card or start playback.
- **Pure-Rust `fMP4 → ADTS AAC` demuxer**: SoundCloud HLS and progressive MP3 streams play natively without `ffmpeg` (and automatically skip DRM-encrypted label uploads).
- **1-Click Playlist Migration (`To Yandex ↗`)**: convert any SoundCloud, YouTube, or imported `.m3u8`/`.json`/`.txt` playlist into a native Yandex Music playlist in your account (matched to FLAC/HQ tracks in batches).

### 🔓 Uncensored Mode (SC/YT Originals) & Auto-Fallback
- Dedicated **`Uncensored`** toggle in the sidebar and Settings: when enabled, automatically replaces censored `Explicit` Yandex streams with clean uncensored originals from **SoundCloud / YouTube** (with duration matching and anti-remix/slowed/cover filtering).
- **Unavailable track auto-fallback**: if a track is region-locked or removed from Yandex Music, YM-RS seamlessly streams it from SoundCloud / YouTube.
- Right-click any track to **Play uncensored original (SC/YT)** or **Bind a local audio file** (`.mp3`/`.flac`/`.wav`/`.ogg`/`.m4a`).

### 📊 Listening Stats (Spotify Wrapped / Yandex Year-in-Review Style)
- Period filters (`All Time`, `30 Days`, `7 Days`) stored strictly locally in `%APPDATA%\ym-rs\stats.json`.
- Personal listener archetype, daily listening streak, completion vs skip rate, explicit ratio, 24-hour activity bar chart with peak hour & favorite weekday, and source breakdown (`YM / SC / YT`).
- Clickable **Top-10 Artists** & **Top-10 Tracks**, 1-click **Generate Top Tracks Playlist**, and **Copy Stats Card**.

### 🎧 Audio Engine, DSP, Lyrics & System Integrations
- **FLAC Lossless / MP3 320**, **EBU R128 loudness normalization (`-14 LUFS`)**, output audio device picker, **gapless preloading**, and configurable **smooth crossfade** (`2s` / `3s` / `5s`).
- **5-band real-time biquad DSP EQ** (9 presets), playback speed (`0.75x – 2.0x`), and a built-in stereo Schroeder reverb (**`Slowed + Reverb`** / **`Nightcore`**).
- **5-source synced karaoke lyrics** (`Yandex` → `LRCLIB` → `NetEase` → `Genius` → `Lyrics.ovh`) with timing offset (`-0.5s` / `+0.5s`), right-click lyric quote copy, and disk cache.
- **Playlist Export / Import** (`.m3u8` / `.json` / `.txt`) and **1-click duplicate removal**.
- **Windows 11 SMTC** (WinRT COM media card with cover art & hardware keys), **Discord Rich Presence**, offline track/playlist downloads, sleep timer, mini-player, system tray, and live **RAM sparkline** with 1-click working-set trim.

---

## Quick Start

### Option 1: Download Prebuilt Binary (Recommended)
1. Download `ym-rs.exe` from the **[Latest Release](https://github.com/fr3izygg/ym-rs/releases/latest)**.
2. Run `ym-rs.exe` and click **Open Yandex ID in browser**.
3. Copy the redirected browser URL, click **Paste**, and hit **Sign in**.

### Option 2: Build from Source (Windows 10 / 11 x64)

Requirements: [Rustup](https://rustup.rs/) (`stable-x86_64-pc-windows-msvc` or `stable-x86_64-pc-windows-gnullvm`).

```powershell
git clone https://github.com/fr3izygg/ym-rs.git
cd ym-rs
cargo build --release
```

Output binary: `target\release\ym-rs.exe` (~3.4 MB). You can also use `build.bat` and `run.bat`.

---

## Privacy & Local Storage

All user data stays **100% local** inside `%APPDATA%\ym-rs\`:
- `config.json` — OAuth token, settings, and saved external/imported playlists.
- `stats.json` — local listening history for the Stats view.
- `uncensored_overrides.json` — manual local audio file overrides.
- `covers/`, `lyrics/`, `downloads/`, `ext_cache/` — size-capped disk caches.

YM-RS connects directly to the upstream music APIs and sends **zero telemetry**.

---

## Disclaimer

**YM-RS** is an independent, unofficial open-source desktop client and is not affiliated with Yandex LLC. All trademarks belong to their respective owners. Licensed under the [MIT License](LICENSE).
