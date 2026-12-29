# Changelog

## [0.2.0] - 2026-12-29

### Added
- Native Win32 GDI + WinHTTP + WASAPI (`rodio`/`symphonia`) Yandex Music 2026 desktop client (~4–12 MB Working Set RAM).
- Full-scale **My Wave** scene with audio-reactive 25 FPS orb, inertial curved wheel, hover Play overlay, floating vertical volume popover, and **1:1 official 2026 Rotor Session protocol** (`POST /rotor/session/new` with `queue`/`trackToStartFrom`/`allowExplicit`, official `diversity:reshuffle` shake, `GET /rotor/wave/last` cloud sync, `POST /rotor/wave/last/reset`, exact per-track `batchId` + bundled `feedbacks` in `session/tracks`, and live adaptive waves by Artist, Track, Album, Playlist, and Likes).
- **Multi-service integration**: SoundCloud (pure-Rust `fMP4 → ADTS AAC` demuxer with DRM filter, zero `ffmpeg`) and YouTube / YouTube Music (`youtubei` search + Piped/`yt-dlp` fallback).
- **Universal URL resolver** in Search for Yandex Music, SoundCloud (tracks, playlists, `on.soundcloud.com`, artist profiles, `/likes`), and YouTube (videos, shorts, playlists, `@handle`/channel profiles).
- **1-click Playlist Migration (`To Yandex ↗`)** to match and transfer SoundCloud/YouTube/imported playlists into native Yandex Music playlists.
- **Uncensored Mode (`SC/YT Originals`)** with duration & anti-remix matching, automatic unavailable track fallback, and local audio file override binding.
- **Listening Stats ("Wrapped" style)**: archetype, streak, 24-hour activity chart, completion vs skip ratio, source breakdown, clickable Top-10 artists/tracks, and 1-click Top Tracks playlist generation.
- **Audio & DSP**: FLAC Lossless / MP3 320, EBU R128 loudness normalization (`-14 LUFS`), output device picker, gapless preload, crossfade, 5-band biquad EQ (9 presets), playback speed, and stereo Schroeder reverb (`Slowed + Reverb` / `Nightcore`).
- **5-source synced karaoke lyrics**, playlist export/import (`.m3u8`/`.json`/`.txt`), duplicate removal, offline downloads, Windows 11 SMTC, Discord Rich Presence, sleep timer, mini-player, tray integration, and redesigned 2-step login screen.
