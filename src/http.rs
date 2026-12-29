use crate::win_ffi::*;
use std::io::{self, Read, Seek, SeekFrom};
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread;

const STREAM_CHUNK_SIZE: usize = 256 * 1024; // 256 KB per chunk (2 chunks = 512 KB max)

struct WinHttpHandle(HINTERNET);

unsafe impl Send for WinHttpHandle {}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path_and_query: String,
    is_https: bool,
}

fn crack_url(url: &str) -> Result<ParsedUrl, String> {
    let wide = to_wide(url);
    let mut host_buf = vec![0u16; 256];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];

    let mut comps = URL_COMPONENTSW {
        dwStructSize: core::mem::size_of::<URL_COMPONENTSW>() as u32,
        lpszScheme: ptr::null_mut(),
        dwSchemeLength: 0,
        nScheme: 0,
        lpszHostName: host_buf.as_mut_ptr(),
        dwHostNameLength: host_buf.len() as u32,
        nPort: 0,
        lpszUserName: ptr::null_mut(),
        dwUserNameLength: 0,
        lpszPassword: ptr::null_mut(),
        dwPasswordLength: 0,
        lpszUrlPath: path_buf.as_mut_ptr(),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: extra_buf.as_mut_ptr(),
        dwExtraInfoLength: extra_buf.len() as u32,
    };

    let ok = unsafe { WinHttpCrackUrl(wide.as_ptr(), 0, 0, &mut comps) };
    if ok == 0 {
        return Err(format!("WinHttpCrackUrl failed (err {})", unsafe {
            GetLastError()
        }));
    }

    let host = from_wide(&host_buf[..comps.dwHostNameLength as usize]);
    let path = from_wide(&path_buf[..comps.dwUrlPathLength as usize]);
    let extra = from_wide(&extra_buf[..comps.dwExtraInfoLength as usize]);
    let path_and_query = if path.is_empty() {
        format!("/{extra}")
    } else {
        format!("{path}{extra}")
    };
    let is_https = comps.nScheme == 2 || url.starts_with("https://");
    let port = if comps.nPort != 0 {
        comps.nPort
    } else if is_https {
        443
    } else {
        80
    };

    Ok(ParsedUrl {
        host,
        port,
        path_and_query,
        is_https,
    })
}

pub struct HttpResponse {
    pub status: u32,
    pub body: Vec<u8>,
    pub content_range_total: Option<u64>,
    pub content_length: Option<u64>,
}

#[derive(Clone)]
pub struct WinHttpClient {
    auth_header: Option<String>,
}

impl WinHttpClient {
    pub fn new(token: Option<&str>) -> Self {
        let auth_header = token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| format!("Authorization: OAuth {t}\r\n"));
        Self { auth_header }
    }

    pub fn request(
        &self,
        method: &str,
        url: &str,
        extra_headers: &str,
        body: Option<&[u8]>,
        include_auth: bool,
    ) -> Result<HttpResponse, String> {
        let parsed = crack_url(url)?;
        let mut hdrs = String::from(
            "X-Yandex-Music-Client: YandexMusicAndroid/24023621\r\nAccept-Language: ru\r\n",
        );
        if include_auth {
            if let Some(ref auth) = self.auth_header {
                hdrs.push_str(auth);
            }
        }
        hdrs.push_str(extra_headers);

        // Retry transient DNS/proxy/connection failures (12007, 12002, 12029, 12030, 12031),
        // falling back to NO_PROXY on attempt 2 in case Windows WPAD/VPN proxy broke DNS.
        let attempts = [
            (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, 0u64),
            (WINHTTP_ACCESS_TYPE_NO_PROXY, 450),
            (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, 900),
        ];
        let mut last_err = String::new();
        for (access_type, delay_ms) in attempts {
            if delay_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            match self.request_once(&parsed, method, &hdrs, body, access_type) {
                Ok(resp) => return Ok(resp),
                Err((code, msg)) => {
                    last_err = msg;
                    if !is_retryable_winhttp(code) {
                        break;
                    }
                }
            }
        }
        Err(last_err)
    }

    fn request_once(
        &self,
        parsed: &ParsedUrl,
        method: &str,
        hdrs: &str,
        body: Option<&[u8]>,
        access_type: u32,
    ) -> Result<HttpResponse, (u32, String)> {
        let agent = to_wide("Yandex-Music-API");
        let session = unsafe {
            WinHttpOpen(agent.as_ptr(), access_type, ptr::null(), ptr::null(), 0)
        };
        if session.is_null() {
            let e = unsafe { GetLastError() };
            return Err((e, format_winhttp_error("WinHttpOpen", e)));
        }
        let session = WinHttpHandle(session);

        unsafe {
            WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 20_000);
            let decomp = WINHTTP_DECOMPRESSION_FLAG_ALL;
            WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_DECOMPRESSION,
                &decomp as *const u32 as *const core::ffi::c_void,
                4,
            );
        }

        let host_w = to_wide(&parsed.host);
        let connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) };
        if connect.is_null() {
            let e = unsafe { GetLastError() };
            return Err((e, format_winhttp_error("WinHttpConnect", e)));
        }
        let connect = WinHttpHandle(connect);

        do_request_on_connect(
            connect.0,
            method,
            &parsed.path_and_query,
            parsed.is_https,
            hdrs,
            body,
        )
    }

    pub fn get(&self, url: &str, include_auth: bool) -> Result<HttpResponse, String> {
        self.request("GET", url, "", None, include_auth)
    }

    pub fn post_form(&self, url: &str, form_body: &str) -> Result<HttpResponse, String> {
        self.request(
            "POST",
            url,
            "Content-Type: application/x-www-form-urlencoded\r\n",
            Some(form_body.as_bytes()),
            true,
        )
    }

    pub fn post_json(&self, url: &str, json_body: &str) -> Result<HttpResponse, String> {
        self.request(
            "POST",
            url,
            "Content-Type: application/json\r\n",
            Some(json_body.as_bytes()),
            true,
        )
    }
}

fn is_retryable_winhttp(code: u32) -> bool {
    matches!(code, 12002 | 12007 | 12017 | 12029 | 12030 | 12031)
}

fn format_winhttp_error(stage: &str, code: u32) -> String {
    match code {
        12007 => "Нет связи с сервером (DNS 12007 — проверь интернет или VPN)".to_string(),
        12002 => "Таймаут сети (12002 — сервер не ответил вовремя)".to_string(),
        12029 => "Не удалось подключиться к серверу (12029)".to_string(),
        12030 | 12031 => format!("Соединение разорвано ({code})"),
        12175 => "Ошибка TLS/сертификата (12175)".to_string(),
        _ => format!("{stage} failed ({code})"),
    }
}

fn do_request_on_connect(
    connect: HINTERNET,
    method: &str,
    path_and_query: &str,
    is_https: bool,
    headers: &str,
    body: Option<&[u8]>,
) -> Result<HttpResponse, (u32, String)> {
    let method_w = to_wide(method);
    let path_w = to_wide(path_and_query);
    let flags = if is_https { WINHTTP_FLAG_SECURE } else { 0 };
    let req = unsafe {
        WinHttpOpenRequest(
            connect,
            method_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            flags,
        )
    };
    if req.is_null() {
        let e = unsafe { GetLastError() };
        return Err((e, format_winhttp_error("WinHttpOpenRequest", e)));
    }
    let req = WinHttpHandle(req);

    if !headers.is_empty() {
        let hdrs_w = to_wide(headers);
        unsafe {
            WinHttpAddRequestHeaders(
                req.0,
                hdrs_w.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }
    }

    let (opt_ptr, opt_len) = match body {
        Some(b) => (b.as_ptr() as *const core::ffi::c_void, b.len() as u32),
        None => (ptr::null(), 0),
    };
    let ok = unsafe { WinHttpSendRequest(req.0, ptr::null(), 0, opt_ptr, opt_len, opt_len, 0) };
    if ok == 0 {
        let e = unsafe { GetLastError() };
        return Err((e, format_winhttp_error("WinHttpSendRequest", e)));
    }

    let ok = unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) };
    if ok == 0 {
        let e = unsafe { GetLastError() };
        return Err((e, format_winhttp_error("WinHttpReceiveResponse", e)));
    }

    let mut status: u32 = 0;
    let mut status_len: u32 = 4;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status as *mut u32 as *mut core::ffi::c_void,
            &mut status_len,
            ptr::null_mut(),
        );
    }

    let content_length = query_header_u64(req.0, WINHTTP_QUERY_CONTENT_LENGTH);
    let content_range_total = query_header_string(req.0, WINHTTP_QUERY_CONTENT_RANGE)
        .and_then(|s| parse_content_range_total(&s));

    let cap = content_length.unwrap_or(4096).min(16 * 1024 * 1024) as usize;
    let mut out = Vec::with_capacity(cap);
    let mut chunk = [0u8; 16384];
    loop {
        let mut read_n: u32 = 0;
        let ok = unsafe {
            WinHttpReadData(
                req.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                chunk.len() as u32,
                &mut read_n,
            )
        };
        if ok == 0 {
            let e = unsafe { GetLastError() };
            return Err((e, format_winhttp_error("WinHttpReadData", e)));
        }
        if read_n == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read_n as usize]);
    }

    Ok(HttpResponse {
        status,
        body: out,
        content_range_total,
        content_length,
    })
}

fn query_header_string(req: HINTERNET, query: u32) -> Option<String> {
    let mut buf = vec![0u16; 128];
    let mut byte_len = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            query,
            ptr::null(),
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            &mut byte_len,
            ptr::null_mut(),
        )
    };
    if ok != 0 {
        let chars = (byte_len as usize) / 2;
        Some(from_wide(&buf[..chars.min(buf.len())]))
    } else {
        None
    }
}

fn query_header_u64(req: HINTERNET, query: u32) -> Option<u64> {
    query_header_string(req, query)?.trim().parse::<u64>().ok()
}

pub fn parse_content_range_total(header: &str) -> Option<u64> {
    let slash = header.rfind('/')?;
    header[slash + 1..].trim().parse::<u64>().ok()
}

struct PrefetchChunk {
    start: u64,
    data: Vec<u8>,
}

/// Double-buffered streaming HTTP reader with persistent keep-alive WinHTTP connection
/// and background prefetching (max ~512 KB in RAM, zero audio stalls between chunks).
pub struct HttpStreamReader {
    total_len: u64,
    pos: u64,
    cur_start: u64,
    cur_buf: Vec<u8>,
    next_chunk: Option<PrefetchChunk>,
    req_tx: Mutex<Sender<u64>>,
    resp_rx: Mutex<Receiver<Result<PrefetchChunk, String>>>,
    inflight_offset: Option<u64>,
}

impl HttpStreamReader {
    pub fn open(url: String) -> Result<Self, String> {
        let parsed = crack_url(&url)?;
        let agent = to_wide("Yandex-Music-API");
        let mut open_result = None;
        for access_type in [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY] {
            let session = unsafe {
                WinHttpOpen(agent.as_ptr(), access_type, ptr::null(), ptr::null(), 0)
            };
            if session.is_null() {
                continue;
            }
            let session = WinHttpHandle(session);
            unsafe {
                WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 20_000);
            }
            let host_w = to_wide(&parsed.host);
            let connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) };
            if connect.is_null() {
                continue;
            }
            let connect = WinHttpHandle(connect);
            let end = (STREAM_CHUNK_SIZE as u64) - 1;
            let range_hdr = format!("Range: bytes=0-{end}\r\n");
            match do_request_on_connect(
                connect.0,
                "GET",
                &parsed.path_and_query,
                parsed.is_https,
                &range_hdr,
                None,
            ) {
                Ok(resp) => {
                    open_result = Some(Ok((session, connect, resp)));
                    break;
                }
                Err((code, msg)) => {
                    open_result = Some(Err(msg));
                    if !is_retryable_winhttp(code) {
                        break;
                    }
                }
            }
        }
        let (session, connect, resp) = match open_result {
            Some(Ok(triple)) => triple,
            Some(Err(e)) => return Err(e),
            None => return Err("WinHttpOpen/Connect failed".to_string()),
        };
        if resp.status != 206 && resp.status != 200 {
            return Err(format!("stream HTTP {}", resp.status));
        }

        let total_len = resp
            .content_range_total
            .or(resp.content_length)
            .unwrap_or(resp.body.len() as u64);
        let first_len = resp.body.len() as u64;

        let (req_tx, req_rx) = mpsc::channel::<u64>();
        let (resp_tx, resp_rx) = mpsc::channel::<Result<PrefetchChunk, String>>();

        // Spawn dedicated keep-alive prefetcher thread (exits automatically when HttpStreamReader drops)
        let path_q = parsed.path_and_query;
        let is_https = parsed.is_https;
        thread::Builder::new()
            .name("ym-prefetch".to_string())
            .spawn(move || {
                let _keep_session = session;
                let conn = connect;
                while let Ok(offset) = req_rx.recv() {
                    // Drain stale requests if reader seeked rapidly, keeping only the latest
                    let mut target = offset;
                    while let Ok(newer) = req_rx.try_recv() {
                        target = newer;
                    }
                    if target >= total_len {
                        let _ = resp_tx.send(Ok(PrefetchChunk {
                            start: target,
                            data: Vec::new(),
                        }));
                        continue;
                    }
                    let end = (target + STREAM_CHUNK_SIZE as u64 - 1)
                        .min(total_len.saturating_sub(1));
                    let hdr = format!("Range: bytes={target}-{end}\r\n");
                    let res = do_request_on_connect(conn.0, "GET", &path_q, is_https, &hdr, None)
                        .map_err(|(_, m)| m)
                        .and_then(|r| {
                            if r.status == 206 || r.status == 200 {
                                Ok(PrefetchChunk {
                                    start: if r.status == 200 { 0 } else { target },
                                    data: r.body,
                                })
                            } else {
                                Err(format!("stream HTTP {}", r.status))
                            }
                        });
                    if resp_tx.send(res).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("prefetch thread error: {e}"))?;

        let mut reader = Self {
            total_len,
            pos: 0,
            cur_start: 0,
            cur_buf: resp.body,
            next_chunk: None,
            req_tx: Mutex::new(req_tx),
            resp_rx: Mutex::new(resp_rx),
            inflight_offset: None,
        };

        // Immediately start prefetching chunk #2 in the background!
        if first_len < total_len {
            reader.trigger_prefetch(first_len);
        }

        Ok(reader)
    }

    fn trigger_prefetch(&mut self, offset: u64) {
        if offset >= self.total_len {
            return;
        }
        if self.inflight_offset == Some(offset) {
            return;
        }
        if let Some(ref nc) = self.next_chunk {
            if nc.start == offset {
                return;
            }
        }
        self.inflight_offset = Some(offset);
        if let Ok(tx) = self.req_tx.lock() {
            let _ = tx.send(offset);
        }
    }

    fn poll_prefetch(&mut self) {
        if let Ok(rx) = self.resp_rx.lock() {
            while let Ok(res) = rx.try_recv() {
                if let Ok(chunk) = res {
                    if self.inflight_offset == Some(chunk.start) {
                        self.inflight_offset = None;
                    }
                    self.next_chunk = Some(chunk);
                } else {
                    self.inflight_offset = None;
                }
            }
        }
    }

    fn ensure_chunk_for(&mut self, offset: u64) -> io::Result<()> {
        self.poll_prefetch();

        // Check if prefetched chunk already covers `offset`
        if let Some(nc) = self.next_chunk.take() {
            let nc_end = nc.start + nc.data.len() as u64;
            if offset >= nc.start && offset < nc_end {
                self.cur_start = nc.start;
                self.cur_buf = nc.data;
                let next_off = self.cur_start + self.cur_buf.len() as u64;
                if next_off < self.total_len {
                    self.trigger_prefetch(next_off);
                }
                return Ok(());
            }
        }

        // If the desired offset is not already in flight, request it
        if self.inflight_offset != Some(offset) {
            self.inflight_offset = Some(offset);
            if let Ok(tx) = self.req_tx.lock() {
                let _ = tx.send(offset);
            }
        }

        // Wait for the matching chunk
        loop {
            let recv_res = self
                .resp_rx
                .lock()
                .map_err(|_| io::Error::new(io::ErrorKind::Other, "lock poisoned"))?
                .recv();
            match recv_res {
                Ok(Ok(chunk)) => {
                    let c_end = chunk.start + chunk.data.len() as u64;
                    if offset >= chunk.start && (offset < c_end || chunk.data.is_empty()) {
                        self.inflight_offset = None;
                        self.cur_start = chunk.start;
                        self.cur_buf = chunk.data;
                        let next_off = self.cur_start + self.cur_buf.len() as u64;
                        if next_off < self.total_len {
                            self.trigger_prefetch(next_off);
                        }
                        return Ok(());
                    }
                    // Stale chunk from an earlier prefetch before seek — ignore and keep waiting
                }
                Ok(Err(e)) => {
                    self.inflight_offset = None;
                    return Err(io::Error::new(io::ErrorKind::Other, e));
                }
                Err(_) => {
                    self.inflight_offset = None;
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "prefetch worker closed",
                    ));
                }
            }
        }
    }
}

impl Read for HttpStreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.total_len {
            return Ok(0);
        }
        let cur_end = self.cur_start + self.cur_buf.len() as u64;
        if self.pos < self.cur_start || self.pos >= cur_end {
            self.ensure_chunk_for(self.pos)?;
        }
        let cur_end = self.cur_start + self.cur_buf.len() as u64;
        if self.pos >= cur_end {
            return Ok(0);
        }
        let local = (self.pos - self.cur_start) as usize;
        let avail = self.cur_buf.len() - local;
        let n = avail.min(out.len());
        out[..n].copy_from_slice(&self.cur_buf[local..local + n]);
        self.pos += n as u64;

        // Proactively collect finished prefetch without blocking
        self.poll_prefetch();
        Ok(n)
    }
}

impl Seek for HttpStreamReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let new_pos: i64 = match style {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::End(off) => self.total_len as i64 + off,
            SeekFrom::Current(off) => self.pos as i64 + off,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = (new_pos as u64).min(self.total_len);
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_content_range_total;

    #[test]
    fn parses_content_range_total() {
        assert_eq!(
            parse_content_range_total("bytes 0-262143/8421390"),
            Some(8421390)
        );
        assert_eq!(parse_content_range_total("bytes 0-10/*"), None);
    }
}
