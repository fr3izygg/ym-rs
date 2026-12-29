/// Minimal zero-dependency SHA-256, HMAC-SHA256, Base64, and LRC lyrics parser.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, val) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&val.to_be_bytes());
    }
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let h = sha256(key);
        k_block[..32].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }

    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LyricLine {
    pub time_ms: Option<u64>,
    pub text: String,
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') {
            if let Some(close) = trimmed.find(']') {
                let tag = &trimmed[1..close];
                let text = trimmed[close + 1..].trim();
                if let Some(ms) = parse_lrc_timestamp(tag) {
                    if !text.is_empty() {
                        lines.push(LyricLine {
                            time_ms: Some(ms),
                            text: text.to_string(),
                        });
                    }
                    continue;
                }
                // Skip LRC metadata headers like [ar:...], [ti:...], [al:...], [by:...], [offset:...]
                if matches!(
                    tag.split(':').next().unwrap_or(""),
                    "ar" | "ti" | "al" | "au" | "by" | "re" | "ve" | "length" | "offset"
                ) {
                    continue;
                }
            }
        }
        lines.push(LyricLine {
            time_ms: None,
            text: trimmed.to_string(),
        });
    }
    lines.shrink_to_fit();
    lines
}

/// Estimates proportional karaoke timestamps for plain-text lyrics (Genius / Lyrics.ovh / Yandex TEXT)
/// so they still auto-scroll, highlight in sync, and support click-to-seek!
pub fn assign_estimated_timestamps(mut lines: Vec<LyricLine>, duration_ms: u64) -> Vec<LyricLine> {
    if lines.is_empty() || lines.iter().any(|l| l.time_ms.is_some()) {
        return lines;
    }
    let dur = if duration_ms >= 15_000 {
        duration_ms
    } else {
        (lines.len() as u64) * 3_500
    };
    let start_ms = (dur as f64 * 0.06) as u64;
    let end_ms = (dur as f64 * 0.92).max((start_ms + 5_000) as f64) as u64;
    let span = (end_ms - start_ms).max(1) as f64;

    let weights: Vec<f64> = lines
        .iter()
        .map(|l| {
            let t = l.text.trim();
            if t.starts_with('[') && t.ends_with(']') {
                4.0 // brief pause for section headers like [Припев]
            } else {
                (t.chars().count() as f64).clamp(10.0, 72.0) + 8.0
            }
        })
        .collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
    let mut acc = 0.0f64;
    for (line, w) in lines.iter_mut().zip(weights.iter()) {
        line.time_ms = Some(start_ms + ((acc / total_w) * span) as u64);
        acc += *w;
    }
    lines
}

/// Extracts clean lyric lines from a Genius song page HTML (`data-lyrics-container="true"`).
pub fn extract_genius_lyrics_from_html(html: &str) -> Vec<LyricLine> {
    let mut combined = String::new();
    let needle = "data-lyrics-container=\"true\"";
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        // Find matching closing </div> tracking nested <div ...>
        let mut depth = 1i32;
        let mut i = 0usize;
        let bytes = body.as_bytes();
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'<' {
                let tail = &body[i..];
                if tail.starts_with("<div") || tail.starts_with("<DIV") {
                    depth += 1;
                    i += 4;
                    continue;
                } else if tail.starts_with("</div") || tail.starts_with("</DIV") {
                    depth -= 1;
                    if depth == 0 {
                        combined.push_str(&body[..i]);
                        combined.push('\n');
                        rest = &body[i + 5..];
                        break;
                    }
                    i += 5;
                    continue;
                }
            }
            i += 1;
        }
        if depth > 0 {
            break;
        }
    }

    if combined.is_empty() {
        return Vec::new();
    }

    // Replace <br>, <br/>, <br /> with newlines, then strip all remaining HTML tags
    let with_br = combined
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<BR>", "\n")
        .replace("</p>", "\n");
    let mut plain = String::with_capacity(with_br.len());
    let mut in_tag = false;
    for ch in with_br.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }
    let decoded = plain
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");

    decoded
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| LyricLine {
            time_ms: None,
            text: l.to_string(),
        })
        .collect()
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (mins_s, rest) = tag.split_once(':')?;
    let mins: u64 = mins_s.parse().ok()?;
    let (secs_s, frac_s) = match rest.split_once('.') {
        Some((s, f)) => (s, f),
        None => (rest, "0"),
    };
    let secs: u64 = secs_s.parse().ok()?;
    let frac: u64 = frac_s.parse().ok()?;
    let frac_ms = match frac_s.len() {
        1 => frac * 100,
        2 => frac * 10,
        _ => frac,
    };
    Some(mins * 60_000 + secs * 1000 + frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_case2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn base64_encodes_standard_vectors() {
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
    }

    #[test]
    fn parses_synced_lrc() {
        let lrc = "[ar:Test]\n[00:12.34] Первая строка\n[01:05.5] Вторая строка\n";
        let parsed = parse_lrc(lrc);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].time_ms, Some(12_340));
        assert_eq!(parsed[0].text, "Первая строка");
        assert_eq!(parsed[1].time_ms, Some(65_500));
    }

    #[test]
    fn assigns_monotonic_auto_sync_timestamps() {
        let raw = vec![
            LyricLine { time_ms: None, text: "Line one".into() },
            LyricLine { time_ms: None, text: "A much longer second lyric line here".into() },
            LyricLine { time_ms: None, text: "Line three".into() },
        ];
        let synced = assign_estimated_timestamps(raw, 180_000);
        assert_eq!(synced.len(), 3);
        let t0 = synced[0].time_ms.unwrap();
        let t1 = synced[1].time_ms.unwrap();
        let t2 = synced[2].time_ms.unwrap();
        assert!(t0 > 0 && t0 < t1 && t1 < t2 && t2 < 180_000);
    }

    #[test]
    fn extracts_genius_lyrics_from_html_containers() {
        let html = r#"<html><div class="x" data-lyrics-container="true">[Куплет 1]<br/>Строка &amp; один<br><i>Строка &#x27;два&#x27;</i></div></html>"#;
        let lines = extract_genius_lyrics_from_html(html);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "[Куплет 1]");
        assert_eq!(lines[1].text, "Строка & один");
        assert_eq!(lines[2].text, "Строка 'два'");
    }
}
