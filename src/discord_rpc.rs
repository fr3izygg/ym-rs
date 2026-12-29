/// Zero-dependency Discord Rich Presence over raw Win32 Named Pipe (`\\.\pipe\discord-ipc-0..9`).
use crate::win_ffi::{to_wide, BOOL};
use core::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

// Public "Yandex Music" Discord Application ID (verified live via Discord IPC -> name: "Yandex Music")
const DISCORD_CLIENT_ID: &str = "1124055337234858005";

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(
        lpFileName: *const u16,
        dwDesiredAccess: u32,
        dwShareMode: u32,
        lpSecurityAttributes: *const c_void,
        dwCreationDisposition: u32,
        dwFlagsAndAttributes: u32,
        hTemplateFile: *mut c_void,
    ) -> *mut c_void;
    fn WriteFile(
        hFile: *mut c_void,
        lpBuffer: *const u8,
        nNumberOfBytesToWrite: u32,
        lpNumberOfBytesWritten: *mut u32,
        lpOverlapped: *mut c_void,
    ) -> BOOL;
    fn ReadFile(
        hFile: *mut c_void,
        lpBuffer: *mut u8,
        nNumberOfBytesToRead: u32,
        lpNumberOfBytesRead: *mut u32,
        lpOverlapped: *mut c_void,
    ) -> BOOL;
    fn CloseHandle(hObject: *mut c_void) -> BOOL;
}

struct WinPipe(*mut c_void);

impl WinPipe {
    fn open(path: &str) -> Option<Self> {
        let w = to_wide(path);
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(h))
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        let mut off = 0;
        while off < data.len() {
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.0,
                    data.as_ptr().add(off),
                    (data.len() - off) as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || written == 0 {
                return Err(());
            }
            off += written as usize;
        }
        Ok(())
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        let mut off = 0;
        while off < buf.len() {
            let mut got = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.0,
                    buf.as_mut_ptr().add(off),
                    (buf.len() - off) as u32,
                    &mut got,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || got == 0 {
                return Err(());
            }
            off += got as usize;
        }
        Ok(())
    }
}

impl Drop for WinPipe {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[derive(Debug, Clone)]
pub struct PresenceTrack {
    pub title: String,
    pub artists: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
}

enum RpcMsg {
    SetEnabled(bool),
    Update(Option<PresenceTrack>),
    Shutdown,
}

pub struct DiscordRpc {
    tx: Sender<RpcMsg>,
    connected: Arc<AtomicBool>,
}

impl DiscordRpc {
    pub fn new(initial_enabled: bool) -> Self {
        let (tx, rx) = mpsc::channel::<RpcMsg>();
        let connected = Arc::new(AtomicBool::new(false));
        let conn_bg = Arc::clone(&connected);
        thread::Builder::new()
            .name("ym-discord-rpc".to_string())
            .spawn(move || rpc_loop(rx, initial_enabled, conn_bg))
            .ok();
        Self { tx, connected }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        let _ = self.tx.send(RpcMsg::SetEnabled(enabled));
    }

    pub fn update(&self, track: Option<PresenceTrack>) {
        let _ = self.tx.send(RpcMsg::Update(track));
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(RpcMsg::Shutdown);
    }
}

fn pad_discord_str(s: &str, fallback: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return fallback.to_string();
    }
    if t.chars().count() < 2 {
        format!("{t} ")
    } else if t.chars().count() > 120 {
        t.chars().take(118).collect::<String>() + "…"
    } else {
        t.to_string()
    }
}

fn encode_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(8 + bytes.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

fn send_frame(pipe: &mut WinPipe, opcode: u32, payload: &str) -> Result<(), ()> {
    let frame = encode_frame(opcode, payload);
    pipe.write_all(&frame)
}

fn read_frame(pipe: &mut WinPipe) -> Result<String, ()> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len == 0 || len > 131_072 {
        return Ok(String::new());
    }
    let mut buf = vec![0u8; len];
    pipe.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn connect_pipe() -> Option<WinPipe> {
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        if let Some(mut p) = WinPipe::open(&path) {
            let hs = serde_json::json!({
                "v": 1,
                "client_id": DISCORD_CLIENT_ID
            });
            if send_frame(&mut p, 0, &hs.to_string()).is_ok() {
                if let Ok(resp) = read_frame(&mut p) {
                    if resp.contains("READY") {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn send_activity(pipe: &mut WinPipe, track: Option<&PresenceTrack>, nonce: u64) -> Result<(), ()> {
    let pid = std::process::id();
    let activity = match track {
        Some(tr) if tr.is_playing => {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let start_s = now_ms.saturating_sub(tr.position_ms) / 1000;
            let end_s = if tr.duration_ms > 0 {
                Some((now_ms.saturating_sub(tr.position_ms).saturating_add(tr.duration_ms)) / 1000)
            } else {
                None
            };
            let details = pad_discord_str(&tr.title, "Яндекс Музыка");
            let state = pad_discord_str(&tr.artists, "Моя волна");
            let mut act = serde_json::json!({
                "type": 2,
                "details": details,
                "state": state,
            });
            if let Some(ref cov) = tr.cover_url {
                if cov.starts_with("https://") {
                    let large_text = pad_discord_str(
                        if tr.album.is_empty() { "YM-RS · Яндекс Музыка" } else { &tr.album },
                        "YM-RS",
                    );
                    act["assets"] = serde_json::json!({
                        "large_image": cov,
                        "large_text": large_text
                    });
                }
            }
            if let Some(end) = end_s {
                act["timestamps"] = serde_json::json!({ "start": start_s, "end": end });
            }
            act
        }
        _ => serde_json::Value::Null,
    };

    let msg = serde_json::json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": activity
        },
        "nonce": format!("ym-{nonce}")
    });
    send_frame(pipe, 1, &msg.to_string())?;
    let _ = read_frame(pipe)?;
    Ok(())
}

fn rpc_loop(rx: mpsc::Receiver<RpcMsg>, initial_enabled: bool, connected: Arc<AtomicBool>) {
    let mut enabled = initial_enabled;
    let mut pipe: Option<WinPipe> = None;
    let mut last_track: Option<PresenceTrack> = None;
    let mut nonce = 1u64;

    if enabled {
        pipe = connect_pipe();
        connected.store(pipe.is_some(), Ordering::Relaxed);
    }

    while let Ok(msg) = rx.recv() {
        match msg {
            RpcMsg::Shutdown => {
                if let Some(ref mut p) = pipe {
                    let _ = send_activity(p, None, nonce);
                }
                connected.store(false, Ordering::Relaxed);
                break;
            }
            RpcMsg::SetEnabled(en) => {
                enabled = en;
                if !enabled {
                    if let Some(ref mut p) = pipe {
                        let _ = send_activity(p, None, nonce);
                        nonce = nonce.wrapping_add(1);
                    }
                    pipe = None;
                    connected.store(false, Ordering::Relaxed);
                } else {
                    if pipe.is_none() {
                        pipe = connect_pipe();
                    }
                    connected.store(pipe.is_some(), Ordering::Relaxed);
                    if let Some(ref mut p) = pipe {
                        if send_activity(p, last_track.as_ref(), nonce).is_err() {
                            pipe = None;
                            connected.store(false, Ordering::Relaxed);
                        }
                        nonce = nonce.wrapping_add(1);
                    }
                }
            }
            RpcMsg::Update(tr) => {
                last_track = tr;
                if !enabled {
                    continue;
                }
                if pipe.is_none() {
                    pipe = connect_pipe();
                }
                connected.store(pipe.is_some(), Ordering::Relaxed);
                if let Some(ref mut p) = pipe {
                    if send_activity(p, last_track.as_ref(), nonce).is_err() {
                        pipe = None;
                        connected.store(false, Ordering::Relaxed);
                    }
                    nonce = nonce.wrapping_add(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_ipc_frame_and_padding_are_valid() {
        assert_eq!(pad_discord_str("1", "fallback"), "1 ");
        assert_eq!(pad_discord_str("", "fallback"), "fallback");
        let f = encode_frame(1, "{}");
        assert_eq!(&f[0..4], &1u32.to_le_bytes());
        assert_eq!(&f[4..8], &2u32.to_le_bytes());
        assert_eq!(&f[8..], b"{}");
    }
}
