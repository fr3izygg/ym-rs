use crate::http::HttpStreamReader;
use crate::mem::trim_working_set;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::f32::consts::PI;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub fn list_output_devices() -> Vec<String> {
    let host = rodio::cpal::default_host();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for d in devs {
        if let Ok(name) = d.name() {
            let trimmed = name.trim().to_string();
            if !trimmed.is_empty() && !out.iter().any(|x| x == &trimmed) {
                out.push(trimmed);
            }
        }
    }
    out
}

fn open_output_stream(device_name: Option<&str>) -> Result<(OutputStream, OutputStreamHandle), String> {
    if let Some(target) = device_name.filter(|s| !s.trim().is_empty()) {
        let host = rodio::cpal::default_host();
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    if name.trim() == target.trim() {
                        if let Ok(pair) = OutputStream::try_from_device(&d) {
                            return Ok(pair);
                        }
                    }
                }
            }
        }
    }
    OutputStream::try_default().map_err(|e| format!("{e}"))
}

pub const EQ_FREQS: [f32; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
pub const EQ_LABELS: [&str; 5] = ["60 Гц", "230 Гц", "910 Гц", "3.6 кГц", "14 кГц"];

pub const EQ_PRESETS: &[(&str, [f32; 5])] = &[
    ("Выкл", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Boost", [6.5, 4.0, 0.5, 0.0, 1.0]),
    ("Рок", [4.0, 1.5, -1.0, 3.0, 4.5]),
    ("Поп", [-1.0, 2.5, 4.0, 2.0, -1.0]),
    ("Электроника", [5.0, 2.5, -1.5, 3.5, 5.0]),
    ("Хип-Хоп", [5.5, 3.5, -0.5, 1.5, 3.0]),
    ("Джаз", [2.5, 1.0, -1.5, 2.0, 3.5]),
    ("Классика", [3.0, 1.5, -1.0, 2.0, 4.0]),
    ("Вокал", [-2.0, 1.0, 4.5, 3.5, 1.0]),
];

#[derive(Debug, Clone)]
pub struct PlaybackSnapshot {
    pub is_playing: bool,
    pub is_paused: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub track_finished_seq: u64,
    pub error: Option<String>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            is_playing: false,
            is_paused: false,
            position_ms: 0,
            duration_ms: 0,
            volume: 0.75,
            track_finished_seq: 0,
            error: None,
        }
    }
}

#[derive(Clone, Copy)]
struct DspParams {
    gains: [f32; 5],
    norm_gain: f32,
    reverb: bool,
}

/// Thread-safe shared 5-band EQ + R128 loudness gain + Stereo Reverb state.
pub struct SharedEq {
    params: Mutex<DspParams>,
    version: AtomicU64,
}

impl SharedEq {
    pub fn new(initial: [f32; 5], reverb: bool) -> Self {
        let mut clamped = [0.0f32; 5];
        for i in 0..5 {
            clamped[i] = initial[i].clamp(-12.0, 12.0);
        }
        Self {
            params: Mutex::new(DspParams {
                gains: clamped,
                norm_gain: 1.0,
                reverb,
            }),
            version: AtomicU64::new(1),
        }
    }

    pub fn set_gains(&self, gains: [f32; 5]) {
        if let Ok(mut p) = self.params.lock() {
            for i in 0..5 {
                p.gains[i] = gains[i].clamp(-12.0, 12.0);
            }
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn set_norm_gain(&self, linear: f32) {
        if let Ok(mut p) = self.params.lock() {
            p.norm_gain = linear.clamp(0.25, 2.2);
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn set_reverb(&self, enabled: bool) {
        if let Ok(mut p) = self.params.lock() {
            p.reverb = enabled;
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    fn load(&self) -> (u64, DspParams) {
        let v = self.version.load(Ordering::Acquire);
        let p = self
            .params
            .lock()
            .map(|x| *x)
            .unwrap_or(DspParams {
                gains: [0.0; 5],
                norm_gain: 1.0,
                reverb: false,
            });
        (v, p)
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

/// Lightweight Schroeder stereo reverb (4 damped comb + 2 allpass per channel, ~36 KB fixed RAM).
struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    lp: f32,
}

impl CombFilter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(8)],
            idx: 0,
            lp: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, fb: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.lp = out * (1.0 - damp) + self.lp * damp;
        self.buf[self.idx] = input + self.lp * fb;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.lp = 0.0;
        self.idx = 0;
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(4)],
            idx: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }
}

struct ChannelReverb {
    combs: [CombFilter; 4],
    allpasses: [AllpassFilter; 2],
}

impl ChannelReverb {
    fn new(sample_rate: f32, spread: usize) -> Self {
        let scale = (sample_rate / 44100.0).clamp(0.25, 2.2);
        let mk = |base: usize| ((base as f32 * scale) as usize + spread).max(16);
        Self {
            combs: [
                CombFilter::new(mk(1116)),
                CombFilter::new(mk(1356)),
                CombFilter::new(mk(1557)),
                CombFilter::new(mk(1617)),
            ],
            allpasses: [AllpassFilter::new(mk(225)), AllpassFilter::new(mk(556))],
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let mut acc = 0.0;
        for c in &mut self.combs {
            acc += c.process(x * 0.25, 0.80, 0.28);
        }
        let mut y = acc;
        for a in &mut self.allpasses {
            y = a.process(y);
        }
        // Rich atmospheric wet/dry mix tuned for Slowed + Reverb
        x * 0.72 + y * 0.34
    }

    fn clear(&mut self) {
        for c in &mut self.combs {
            c.clear();
        }
        for a in &mut self.allpasses {
            a.clear();
        }
    }
}

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoeffs {
    const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn low_shelf(fs: f32, f0: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || f0 >= fs * 0.45 {
            return Self::IDENTITY;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w = w0.cos();
        let sin_w = w0.sin();
        let alpha = sin_w / 2.0 * 2.0f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    fn high_shelf(fs: f32, f0: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || f0 >= fs * 0.45 {
            return Self::IDENTITY;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w = w0.cos();
        let sin_w = w0.sin();
        let alpha = sin_w / 2.0 * 2.0f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    fn peaking(fs: f32, f0: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || f0 >= fs * 0.45 {
            return Self::IDENTITY;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        // Direct Form II Transposed — numerically stable for audio DSP
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// Zero-allocation real-time 5-band biquad EQ + R128 loudness + Reverb + live bass/RMS meter.
pub struct EqSource<S> {
    inner: S,
    shared: Arc<SharedEq>,
    energy_bits: Arc<AtomicU32>,
    channels: usize,
    sample_rate: f32,
    chan_idx: usize,
    sample_counter: u32,
    cached_version: u64,
    bypass_eq: bool,
    norm_gain: f32,
    reverb_on: bool,
    coeffs: [BiquadCoeffs; 5],
    states: Vec<[BiquadState; 5]>,
    reverbs: Vec<ChannelReverb>,
    lp_state: f32,
    lp_alpha: f32,
    meter_sq_sum: f32,
    meter_bass_sum: f32,
    meter_count: u32,
}

impl<S: Source<Item = f32>> EqSource<S> {
    pub fn new(inner: S, shared: Arc<SharedEq>, energy_bits: Arc<AtomicU32>) -> Self {
        let channels = (inner.channels() as usize).clamp(1, 8);
        let sample_rate = (inner.sample_rate() as f32).max(8000.0);
        // 1-pole low-pass around ~160 Hz for bass/kick beat detection
        let lp_alpha = (2.0 * PI * 160.0 / (sample_rate + 2.0 * PI * 160.0)).clamp(0.005, 0.25);
        let mut s = Self {
            inner,
            shared,
            energy_bits,
            channels,
            sample_rate,
            chan_idx: 0,
            sample_counter: 0,
            cached_version: 0,
            bypass_eq: true,
            norm_gain: 1.0,
            reverb_on: false,
            coeffs: [BiquadCoeffs::IDENTITY; 5],
            states: vec![[BiquadState::default(); 5]; channels],
            reverbs: Vec::new(),
            lp_state: 0.0,
            lp_alpha,
            meter_sq_sum: 0.0,
            meter_bass_sum: 0.0,
            meter_count: 0,
        };
        s.refresh_coeffs();
        s
    }

    fn refresh_coeffs(&mut self) {
        let (ver, p) = self.shared.load();
        self.cached_version = ver;
        self.norm_gain = p.norm_gain;
        if p.reverb && self.reverbs.is_empty() {
            // Lazy-allocate reverb buffers ONLY when Reverb / Slowed+Reverb is actually enabled!
            self.reverbs = (0..self.channels)
                .map(|c| ChannelReverb::new(self.sample_rate, c * 23))
                .collect();
        } else if !p.reverb && self.reverb_on {
            for r in &mut self.reverbs {
                r.clear();
            }
        }
        self.reverb_on = p.reverb;
        self.bypass_eq = p.gains.iter().all(|g| g.abs() < 0.05);
        if self.bypass_eq {
            self.coeffs = [BiquadCoeffs::IDENTITY; 5];
            return;
        }
        let fs = self.sample_rate;
        self.coeffs[0] = BiquadCoeffs::low_shelf(fs, EQ_FREQS[0], p.gains[0]);
        self.coeffs[1] = BiquadCoeffs::peaking(fs, EQ_FREQS[1], 1.1, p.gains[1]);
        self.coeffs[2] = BiquadCoeffs::peaking(fs, EQ_FREQS[2], 1.1, p.gains[2]);
        self.coeffs[3] = BiquadCoeffs::peaking(fs, EQ_FREQS[3], 1.1, p.gains[3]);
        self.coeffs[4] = BiquadCoeffs::high_shelf(fs, EQ_FREQS[4], p.gains[4]);
    }
}

impl<S: Source<Item = f32>> Iterator for EqSource<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let mut sample = self.inner.next()?;
        self.sample_counter = self.sample_counter.wrapping_add(1);
        if (self.sample_counter & 0xFF) == 0 && self.shared.version() != self.cached_version {
            self.refresh_coeffs();
        }

        let ch = self.chan_idx;
        self.chan_idx += 1;
        if self.chan_idx >= self.channels {
            self.chan_idx = 0;
        }

        if (self.norm_gain - 1.0).abs() > 0.005 {
            sample *= self.norm_gain;
        }

        if !self.bypass_eq {
            let st = &mut self.states[ch];
            for b in 0..5 {
                sample = st[b].process(sample, &self.coeffs[b]);
            }
        }

        if self.reverb_on && ch < self.reverbs.len() {
            sample = self.reverbs[ch].process(sample);
        }

        // Gentle soft limiter above 0.96 so +12 dB bass boost / R128 / reverb never hard-clips harshly
        if sample > 0.96 {
            sample = 0.96 + 0.04 * ((sample - 0.96) * 2.5).tanh();
        } else if sample < -0.96 {
            sample = -0.96 + 0.04 * ((sample + 0.96) * 2.5).tanh();
        }

        // Track mono bass + overall RMS on channel 0 for the audio-reactive Wave orb (zero alloc)
        if ch == 0 {
            self.lp_state += self.lp_alpha * (sample - self.lp_state);
            self.meter_sq_sum += sample * sample;
            self.meter_bass_sum += self.lp_state * self.lp_state;
            self.meter_count += 1;
            if self.meter_count >= 512 {
                let n = self.meter_count as f32;
                let rms = (self.meter_sq_sum / n).sqrt();
                let bass = (self.meter_bass_sum / n).sqrt();
                let raw_e = (bass * 2.8 + rms * 1.1).clamp(0.0, 1.0);
                let prev = f32::from_bits(self.energy_bits.load(Ordering::Relaxed));
                // Fast attack, smooth organic release
                let smoothed = if raw_e > prev {
                    prev * 0.45 + raw_e * 0.55
                } else {
                    prev * 0.84 + raw_e * 0.16
                };
                self.energy_bits.store(smoothed.to_bits(), Ordering::Relaxed);
                self.meter_sq_sum = 0.0;
                self.meter_bass_sum = 0.0;
                self.meter_count = 0;
            }
        }
        Some(sample)
    }
}

impl<S: Source<Item = f32>> Source for EqSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        for ch in &mut self.states {
            *ch = [BiquadState::default(); 5];
        }
        for r in &mut self.reverbs {
            r.clear();
        }
        self.chan_idx = 0;
        self.inner.try_seek(pos)
    }
}

enum AudioCmd {
    PlayStream {
        reader: HttpStreamReader,
        duration_ms: u64,
        crossfade_ms: u64,
        seek_ms: u64,
    },
    PlayFile {
        path: PathBuf,
        duration_ms: u64,
        crossfade_ms: u64,
        seek_ms: u64,
    },
    TogglePause,
    SetVolume(f32),
    SetSpeed(f32),
    SetOutputDevice(Option<String>),
    Seek(Duration),
    Stop,
}

pub struct AudioEngine {
    tx: Sender<AudioCmd>,
    state: Arc<Mutex<PlaybackSnapshot>>,
    eq: Arc<SharedEq>,
    energy_bits: Arc<AtomicU32>,
}

impl AudioEngine {
    pub fn new(
        initial_volume: f32,
        initial_eq: [f32; 5],
        initial_speed: f32,
        initial_reverb: bool,
        initial_device: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let state = Arc::new(Mutex::new(PlaybackSnapshot {
            volume: initial_volume.clamp(0.0, 1.0),
            ..Default::default()
        }));
        let eq = Arc::new(SharedEq::new(initial_eq, initial_reverb));
        let energy_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let state_bg = Arc::clone(&state);
        let eq_bg = Arc::clone(&eq);
        let energy_bg = Arc::clone(&energy_bits);

        thread::Builder::new()
            .name("ym-audio".to_string())
            .spawn(move || {
                audio_loop(
                    rx,
                    state_bg,
                    eq_bg,
                    energy_bg,
                    initial_volume.clamp(0.0, 1.0),
                    initial_speed.clamp(0.5, 2.0),
                    initial_device,
                )
            })
            .expect("failed to spawn audio thread");

        Self {
            tx,
            state,
            eq,
            energy_bits,
        }
    }

    pub fn play_stream(&self, reader: HttpStreamReader, duration_ms: u64, crossfade_ms: u64, seek_ms: u64) {
        let _ = self.tx.send(AudioCmd::PlayStream {
            reader,
            duration_ms,
            crossfade_ms,
            seek_ms,
        });
    }

    pub fn play_file(&self, path: PathBuf, duration_ms: u64, crossfade_ms: u64, seek_ms: u64) {
        let _ = self.tx.send(AudioCmd::PlayFile {
            path,
            duration_ms,
            crossfade_ms,
            seek_ms,
        });
    }

    pub fn audio_energy(&self) -> f32 {
        f32::from_bits(self.energy_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    pub fn toggle_pause(&self) {
        let _ = self.tx.send(AudioCmd::TogglePause);
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.tx.send(AudioCmd::SetVolume(volume.clamp(0.0, 1.0)));
    }

    pub fn set_speed(&self, speed: f32) {
        let _ = self.tx.send(AudioCmd::SetSpeed(speed.clamp(0.5, 2.0)));
    }

    pub fn set_output_device(&self, device: Option<String>) {
        let _ = self.tx.send(AudioCmd::SetOutputDevice(device));
    }

    pub fn set_eq(&self, gains: [f32; 5]) {
        self.eq.set_gains(gains);
    }

    pub fn set_norm_gain(&self, linear: f32) {
        self.eq.set_norm_gain(linear);
    }

    pub fn set_reverb(&self, enabled: bool) {
        self.eq.set_reverb(enabled);
    }

    pub fn seek(&self, pos: Duration) {
        let _ = self.tx.send(AudioCmd::Seek(pos));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AudioCmd::Stop);
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

struct FadeTransition {
    old_sink: Option<Sink>,
    started: Instant,
    duration: Duration,
}

fn audio_loop(
    rx: Receiver<AudioCmd>,
    state: Arc<Mutex<PlaybackSnapshot>>,
    eq: Arc<SharedEq>,
    energy_bits: Arc<AtomicU32>,
    initial_volume: f32,
    initial_speed: f32,
    initial_device: Option<String>,
) {
    let (mut _stream, mut handle) = match open_output_stream(initial_device.as_deref()) {
        Ok(pair) => pair,
        Err(e) => {
            if let Ok(mut s) = state.lock() {
                s.error = Some(format!("Аудиоустройство недоступно: {e}"));
            }
            return;
        }
    };

    let mut sink: Option<Sink> = None;
    let mut fade: Option<FadeTransition> = None;
    let mut volume = initial_volume;
    let mut speed = initial_speed;
    let mut active_track = false;
    let mut current_duration_ms: u64 = 0;

    loop {
        let poll_ms = if fade.is_some() { 35 } else { 110 };
        match rx.recv_timeout(Duration::from_millis(poll_ms)) {
            Ok(cmd) => match cmd {
                AudioCmd::PlayStream {
                    reader,
                    duration_ms,
                    crossfade_ms,
                    seek_ms,
                } => {
                    let dec_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        Decoder::new(reader)
                    }))
                    .map_err(|_| "Неподдерживаемый формат аудиопотока".to_string())
                    .and_then(|r| r.map_err(|e| format!("Ошибка декодирования: {e}")));
                    match dec_res {
                        Ok(source) => match Sink::try_new(&handle) {
                            Ok(new_sink) => {
                                let prev = sink.take();
                                if let Some(mut old_fade) = fade.take() {
                                    if let Some(s) = old_fade.old_sink.take() {
                                        s.stop();
                                    }
                                }
                                let use_fade = crossfade_ms >= 300
                                    && prev.as_ref().map(|p| !p.empty() && !p.is_paused()).unwrap_or(false);
                                if use_fade {
                                    new_sink.set_volume(0.0);
                                    fade = Some(FadeTransition {
                                        old_sink: prev,
                                        started: Instant::now(),
                                        duration: Duration::from_millis(crossfade_ms),
                                    });
                                } else {
                                    if let Some(old) = prev {
                                        old.stop();
                                    }
                                    new_sink.set_volume(volume);
                                }
                                new_sink.set_speed(speed);
                                let eq_src = EqSource::new(
                                    source.convert_samples::<f32>(),
                                    Arc::clone(&eq),
                                    Arc::clone(&energy_bits),
                                );
                                new_sink.append(eq_src);
                                if seek_ms > 500 {
                                    let _ = new_sink.try_seek(Duration::from_millis(seek_ms));
                                }
                                new_sink.play();
                                sink = Some(new_sink);
                                active_track = true;
                                current_duration_ms = duration_ms;
                                if let Ok(mut s) = state.lock() {
                                    s.is_playing = true;
                                    s.is_paused = false;
                                    s.position_ms = seek_ms;
                                    s.duration_ms = duration_ms;
                                    s.error = None;
                                }
                                trim_working_set();
                            }
                            Err(e) => {
                                active_track = false;
                                if let Ok(mut s) = state.lock() {
                                    s.is_playing = false;
                                    s.is_paused = false;
                                    s.error = Some(format!("Sink error: {e}"));
                                }
                            }
                        },
                        Err(e) => {
                            active_track = false;
                            if let Ok(mut s) = state.lock() {
                                s.is_playing = false;
                                s.is_paused = false;
                                s.error = Some(format!("Ошибка декодирования: {e}"));
                            }
                        }
                    }
                }
                AudioCmd::PlayFile {
                    path,
                    duration_ms,
                    crossfade_ms,
                    seek_ms,
                } => {
                    let ext_low = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_lowercase())
                        .unwrap_or_default();
                    let res = File::open(&path)
                        .map_err(|e| format!("Файл аудио: {e}"))
                        .and_then(|f| {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                                let br = BufReader::new(f);
                                match ext_low.as_str() {
                                    "aac" => Decoder::new_aac(br),
                                    "mp3" => Decoder::new_mp3(br),
                                    "flac" => Decoder::new_flac(br),
                                    _ => Decoder::new(br),
                                }
                            }))
                            .map_err(|_| "Неподдерживаемый контейнер аудио".to_string())
                            .and_then(|r| r.map_err(|e| format!("Декодирование аудио: {e}")))
                        });
                    match res {
                        Ok(source) => match Sink::try_new(&handle) {
                            Ok(new_sink) => {
                                let prev = sink.take();
                                if let Some(mut old_fade) = fade.take() {
                                    if let Some(s) = old_fade.old_sink.take() {
                                        s.stop();
                                    }
                                }
                                let use_fade = crossfade_ms >= 300
                                    && prev.as_ref().map(|p| !p.empty() && !p.is_paused()).unwrap_or(false);
                                if use_fade {
                                    new_sink.set_volume(0.0);
                                    fade = Some(FadeTransition {
                                        old_sink: prev,
                                        started: Instant::now(),
                                        duration: Duration::from_millis(crossfade_ms),
                                    });
                                } else {
                                    if let Some(old) = prev {
                                        old.stop();
                                    }
                                    new_sink.set_volume(volume);
                                }
                                new_sink.set_speed(speed);
                                let eq_src = EqSource::new(
                                    source.convert_samples::<f32>(),
                                    Arc::clone(&eq),
                                    Arc::clone(&energy_bits),
                                );
                                new_sink.append(eq_src);
                                if seek_ms > 500 {
                                    let _ = new_sink.try_seek(Duration::from_millis(seek_ms));
                                }
                                new_sink.play();
                                sink = Some(new_sink);
                                active_track = true;
                                current_duration_ms = duration_ms;
                                if let Ok(mut s) = state.lock() {
                                    s.is_playing = true;
                                    s.is_paused = false;
                                    s.position_ms = seek_ms;
                                    s.duration_ms = duration_ms;
                                    s.error = None;
                                }
                                trim_working_set();
                            }
                            Err(e) => {
                                active_track = false;
                                if let Ok(mut s) = state.lock() {
                                    s.is_playing = false;
                                    s.error = Some(format!("Sink error: {e}"));
                                }
                            }
                        },
                        Err(e) => {
                            active_track = false;
                            if let Ok(mut s) = state.lock() {
                                s.is_playing = false;
                                s.error = Some(e);
                            }
                        }
                    }
                }
                AudioCmd::TogglePause => {
                    if let Some(mut old_fade) = fade.take() {
                        if let Some(s) = old_fade.old_sink.take() {
                            s.stop();
                        }
                    }
                    if let Some(ref sk) = sink {
                        sk.set_volume(volume);
                        if sk.is_paused() {
                            sk.play();
                        } else {
                            sk.pause();
                            energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                        }
                    }
                }
                AudioCmd::SetVolume(v) => {
                    volume = v.clamp(0.0, 1.0);
                    if fade.is_none() {
                        if let Some(ref sk) = sink {
                            sk.set_volume(volume);
                        }
                    }
                    if let Ok(mut s) = state.lock() {
                        s.volume = volume;
                    }
                }
                AudioCmd::SetSpeed(sp) => {
                    speed = sp.clamp(0.5, 2.0);
                    if let Some(ref sk) = sink {
                        sk.set_speed(speed);
                    }
                }
                AudioCmd::SetOutputDevice(dev_opt) => {
                    if let Some(mut old_fade) = fade.take() {
                        if let Some(s) = old_fade.old_sink.take() {
                            s.stop();
                        }
                    }
                    if let Some(old) = sink.take() {
                        old.stop();
                    }
                    active_track = false;
                    energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                    match open_output_stream(dev_opt.as_deref()) {
                        Ok((new_stream, new_handle)) => {
                            _stream = new_stream;
                            handle = new_handle;
                            if let Ok(mut s) = state.lock() {
                                s.error = None;
                                s.is_playing = false;
                            }
                        }
                        Err(e) => {
                            if let Ok(mut s) = state.lock() {
                                s.error = Some(format!("Устройство вывода недоступно: {e}"));
                            }
                        }
                    }
                }
                AudioCmd::Seek(pos) => {
                    if let Some(ref sk) = sink {
                        if let Err(e) = sk.try_seek(pos) {
                            if let Ok(mut s) = state.lock() {
                                s.error = Some(format!("Перемотка недоступна: {e}"));
                            }
                        }
                    }
                }
                AudioCmd::Stop => {
                    if let Some(mut old_fade) = fade.take() {
                        if let Some(s) = old_fade.old_sink.take() {
                            s.stop();
                        }
                    }
                    if let Some(old) = sink.take() {
                        old.stop();
                    }
                    active_track = false;
                    energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                    if let Ok(mut s) = state.lock() {
                        s.is_playing = false;
                        s.is_paused = false;
                        s.position_ms = 0;
                    }
                    trim_working_set();
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // Advance active crossfade ramp smoothly (equal-power curve)
        if let Some(ref mut tr) = fade {
            let t = (tr.started.elapsed().as_secs_f32() / tr.duration.as_secs_f32().max(0.05)).clamp(0.0, 1.0);
            let gain_in = (t * PI * 0.5).sin();
            let gain_out = (t * PI * 0.5).cos();
            if let Some(ref sk) = sink {
                sk.set_volume(volume * gain_in);
            }
            if let Some(ref old) = tr.old_sink {
                old.set_volume(volume * gain_out);
            }
            if t >= 1.0 {
                if let Some(old) = tr.old_sink.take() {
                    old.stop();
                }
                if let Some(ref sk) = sink {
                    sk.set_volume(volume);
                }
                fade = None;
            }
        }

        if let Some(ref sk) = sink {
            let empty = sk.empty();
            let paused = sk.is_paused();
            let pos_ms = sk.get_pos().as_millis() as u64;

            if let Ok(mut s) = state.lock() {
                if active_track && empty {
                    active_track = false;
                    energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                    s.is_playing = false;
                    s.is_paused = false;
                    s.position_ms = current_duration_ms;
                    s.track_finished_seq = s.track_finished_seq.wrapping_add(1);
                } else {
                    s.is_playing = !empty && !paused;
                    s.is_paused = !empty && paused;
                    s.position_ms = pos_ms.min(current_duration_ms.max(pos_ms));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SineTestSource {
        freq: f32,
        rate: u32,
        idx: usize,
        len: usize,
    }

    impl Iterator for SineTestSource {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            if self.idx >= self.len {
                return None;
            }
            let t = self.idx as f32 / self.rate as f32;
            self.idx += 1;
            Some(0.25 * (2.0 * PI * self.freq * t).sin())
        }
    }

    impl Source for SineTestSource {
        fn current_frame_len(&self) -> Option<usize> {
            None
        }
        fn channels(&self) -> u16 {
            1
        }
        fn sample_rate(&self) -> u32 {
            self.rate
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    fn rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        (sum / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn eq_flat_is_transparent_and_bass_boost_amplifies_lows() {
        let e1 = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let flat = Arc::new(SharedEq::new([0.0; 5], false));
        let src_flat = SineTestSource { freq: 30.0, rate: 44100, idx: 0, len: 13230 };
        let out_flat: Vec<f32> = EqSource::new(src_flat, flat, Arc::clone(&e1)).collect();
        let rms_flat = rms(&out_flat[4410..]);
        let bass_energy = f32::from_bits(e1.load(Ordering::Relaxed));
        assert!(bass_energy > 0.20, "expected bass energy meter > 0.20 on 30Hz sine, got {bass_energy}");

        let e2 = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let boost = Arc::new(SharedEq::new([6.0, 0.0, 0.0, 0.0, 0.0], false));
        let src_boost = SineTestSource { freq: 30.0, rate: 44100, idx: 0, len: 13230 };
        let out_boost: Vec<f32> = EqSource::new(src_boost, boost, e2).collect();
        let rms_boost = rms(&out_boost[4410..]);

        assert!(rms_boost > rms_flat * 1.65, "expected bass boost > 1.65x at 30Hz, got {rms_boost} vs {rms_flat}");

        let e3 = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let cut = Arc::new(SharedEq::new([-6.0, 0.0, 0.0, 0.0, 0.0], false));
        let src_cut = SineTestSource { freq: 30.0, rate: 44100, idx: 0, len: 13230 };
        let out_cut: Vec<f32> = EqSource::new(src_cut, cut, e3).collect();
        let rms_cut = rms(&out_cut[4410..]);
        assert!(rms_cut < rms_flat * 0.65, "expected bass cut < 0.65x at 30Hz, got {rms_cut} vs {rms_flat}");

        // Reverb wet tail produces non-zero energy and stays bounded
        let e4 = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let rev = Arc::new(SharedEq::new([0.0; 5], true));
        let src_rev = SineTestSource { freq: 220.0, rate: 44100, idx: 0, len: 8820 };
        let out_rev: Vec<f32> = EqSource::new(src_rev, rev, e4).collect();
        assert!(out_rev.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(rms(&out_rev[2000..]) > 0.05);
    }
}
