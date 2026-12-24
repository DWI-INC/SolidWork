//! RTSP and RTSPS client (RFC 2326) for H.264 (RFC 6184) and H.265 (RFC 7798). The video comes
//! inside the RTSP connection ("interleaved"): one connection, encrypted with rtsps, no open UDP
//! ports, and the way every camera server has to support.

use super::decode::{self, Codec, Unit};
use super::http::{authorize, read_head, Login};
use super::net::{connect, io_fault, Cancel, Conn, Trust};
use super::{Fault, Url};
use base64::Engine;
use std::io::{BufRead, BufReader, Read, Write};
use std::time::{Duration, Instant};

pub struct Session {
    r: BufReader<Conn>,
    url: Url,
    /// request address without sign-in
    uri: String,
    login: Login,
    /// what the server asks for, once it did
    asks: Vec<String>,
    cseq: u32,
    id: String,
    alive_every: Duration,
    alive: Instant,
    pub codec: Codec,
    /// parameter sets from the description
    pub params: Unit,
    pack: Depacket,
    pub rtt: Duration,
    /// bytes received
    pub bytes: u64,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn get(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == k).map(|h| h.1.as_str())
    }
}

/// The video track of a session description.
#[derive(Debug, PartialEq)]
pub struct Track {
    pub codec: Codec,
    pub payload: u8,
    pub control: String,
    pub params: Unit,
}

pub fn parse_sdp(sdp: &str, who: &str) -> Result<Track, Fault> {
    let mut found: Vec<(u8, String, String, String)> = vec![];
    let mut cur: Option<(u8, String, String, String)> = None;
    for l in sdp.lines().map(str::trim) {
        if let Some(m) = l.strip_prefix("m=") {
            found.extend(cur.take());
            if m.starts_with("video ") {
                let pt = m.split_whitespace().nth(3).and_then(|p| p.parse().ok()).unwrap_or(0);
                cur = Some((pt, String::new(), String::new(), String::new()));
            }
        } else if let Some(c) = &mut cur {
            if let Some(v) = l.strip_prefix("a=rtpmap:") {
                if let Some((pt, name)) = v.split_once(' ') {
                    if pt.parse() == Ok(c.0) {
                        c.1 = name.split('/').next().unwrap_or("").to_ascii_uppercase();
                    }
                }
            } else if let Some(v) = l.strip_prefix("a=fmtp:") {
                c.2 = v.split_once(' ').map(|x| x.1.to_string()).unwrap_or_default();
            } else if let Some(v) = l.strip_prefix("a=control:") {
                c.3 = v.to_string();
            }
        }
    }
    found.extend(cur);
    if found.is_empty() {
        return Err(Fault::NoStream(format!("{who} bietet unter dieser Adresse kein Video an. Pfad der Stream-Adresse prüfen.")));
    }
    for (payload, name, fmtp, control) in &found {
        let codec = match name.as_str() {
            "H264" => Codec::H264,
            "H265" | "HEVC" => Codec::H265,
            _ => continue,
        };
        let mut params = vec![];
        for kv in fmtp.split(';').map(str::trim) {
            let Some((k, v)) = kv.split_once('=') else { continue };
            if matches!(k.to_ascii_lowercase().as_str(), "sprop-parameter-sets" | "sprop-vps" | "sprop-sps" | "sprop-pps") {
                params.extend(v.split(',').filter_map(|b| base64::engine::general_purpose::STANDARD.decode(b.trim()).ok()).filter(|n| !n.is_empty()));
            }
        }
        return Ok(Track { codec, payload: *payload, control: control.clone(), params });
    }
    let n = match (found[0].1.as_str(), found[0].0) {
        ("", 26) | ("JPEG", _) => "MJPEG über RTSP".to_string(),
        ("", p) => format!("Nummer {p}"),
        (n, _) => n.to_string(),
    };
    Err(Fault::Codec(format!("{who} sendet das Videoformat {n}, das SolidWork nicht abspielen kann. In der Kamera H.264 oder H.265 einstellen oder ihren HTTP-MJPEG-Stream verwenden.")))
}

impl Session {
    pub fn open(url: &Url, login: &Login, trust: &Trust, cancel: &Cancel) -> Result<Session, Fault> {
        let (conn, rtt) = connect(url, trust, cancel)?;
        let uri = format!("{}://{}{}", url.scheme, url.authority(), url.path_with(&login.secret));
        let mut s = Session {
            r: BufReader::with_capacity(64 * 1024, conn),
            url: url.clone(),
            uri: uri.clone(),
            login: login.clone(),
            asks: vec![],
            cseq: 0,
            id: String::new(),
            alive_every: Duration::from_secs(25),
            alive: Instant::now(),
            codec: Codec::H264,
            params: vec![],
            pack: Depacket::new(Codec::H264, 96),
            rtt,
            bytes: 0,
        };
        let who = url.authority();
        let d = s.ask("DESCRIBE", &uri, "Accept: application/sdp\r\n")?;
        let t = parse_sdp(&String::from_utf8_lossy(&d.body), &who)?;
        let base = d.get("content-base").or(d.get("content-location")).filter(|b| b.contains("://")).unwrap_or(&uri).to_string();
        let track = match t.control.as_str() {
            "" | "*" => base.clone(),
            c if c.contains("://") => c.to_string(),
            c => format!("{}/{}", base.trim_end_matches('/'), c.trim_start_matches('/')),
        };
        // stay with the host the user entered, whatever the camera calls itself
        let r = s.ask("SETUP", &track, "Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n")?;
        let id = r.get("session").unwrap_or("").to_string();
        s.id = id.split(';').next().unwrap_or("").trim().to_string();
        if let Some(sec) = id.split(';').find_map(|p| p.trim().strip_prefix("timeout=")).and_then(|t| t.trim().parse::<u64>().ok()) {
            s.alive_every = Duration::from_secs((sec / 2).clamp(2, 60));
        }
        s.codec = t.codec;
        s.params = t.params;
        s.pack = Depacket::new(t.codec, t.payload);
        s.uri = base.clone();
        s.ask("PLAY", &base, "Range: npt=0.000-\r\n")?;
        s.alive = Instant::now();
        Ok(s)
    }

    fn send(&mut self, method: &str, uri: &str, more: &str) -> Result<(), Fault> {
        self.cseq += 1;
        let mut m = format!("{method} {uri} RTSP/1.0\r\nCSeq: {}\r\nUser-Agent: SolidWork\r\n{more}", self.cseq);
        if !self.id.is_empty() {
            m.push_str(&format!("Session: {}\r\n", self.id));
        }
        if !self.asks.is_empty() {
            match authorize(&self.asks, method, uri, &self.login.user, &self.login.secret.password) {
                Some(a) => m.push_str(&format!("Authorization: {a}\r\n")),
                None => return Err(Fault::Auth(format!("{} verlangt eine Anmeldung, die SolidWork nicht kennt.", self.url.authority()))),
            }
        }
        m.push_str("\r\n");
        let c = self.r.get_mut();
        c.write_all(m.as_bytes()).and_then(|_| c.flush()).map_err(|e| io_fault(&e, &self.url.authority()))
    }

    fn reply(&mut self) -> Result<Reply, Fault> {
        let who = self.url.authority();
        loop {
            // pictures may already come before the answer to PLAY
            if self.peek()? == b'$' {
                self.frame()?;
                continue;
            }
            let (first, headers) = read_head(&mut self.r, &who)?;
            let Some(status) = first.strip_prefix("RTSP/").and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()) else {
                return Err(Fault::Protocol(format!("{who} spricht kein RTSP. Stimmt der Port?")));
            };
            let n: usize = headers.iter().find(|h| h.0 == "content-length").and_then(|h| h.1.parse().ok()).unwrap_or(0);
            if n > 1024 * 1024 {
                return Err(Fault::Protocol(format!("Unsinnige Antwort von {who}.")));
            }
            let mut body = vec![0; n];
            self.r.read_exact(&mut body).map_err(|e| io_fault(&e, &who))?;
            return Ok(Reply { status, headers, body });
        }
    }

    fn ask(&mut self, method: &str, uri: &str, more: &str) -> Result<Reply, Fault> {
        self.send(method, uri, more)?;
        let mut r = self.reply()?;
        let who = self.url.authority();
        if r.status == 401 {
            if self.login.user.is_empty() && self.login.secret.password.is_empty() {
                return Err(Fault::Auth(format!("{who} verlangt Benutzername und Passwort.")));
            }
            // also a second time in a session: the server's one-time number ran out
            self.asks = r.headers.iter().filter(|h| h.0 == "www-authenticate").map(|h| h.1.clone()).collect();
            if self.asks.is_empty() {
                return Err(Fault::Auth(format!("{who} lehnt die Anmeldung ab.")));
            }
            self.send(method, uri, more)?;
            r = self.reply()?;
        }
        match r.status {
            200..=299 => Ok(r),
            401 | 403 => Err(Fault::Auth(format!("{who} lehnt die Anmeldung ab: Benutzername oder Passwort ist falsch."))),
            404 | 454 => Err(Fault::NoStream(format!("Unter {} gibt es keinen Stream (404). Pfad der Adresse prüfen.", self.url.shown()))),
            461 => Err(Fault::NoStream(format!("{who} kann das Video nicht über TCP senden, SolidWork braucht das."))),
            453 | 503 => Err(Fault::Lost(format!("{who} hat gerade keinen Platz für einen weiteren Zuschauer. Andere Programme mit diesem Kamerabild schließen."))),
            s => Err(Fault::Protocol(format!("{who} beantwortet {method} mit RTSP {s}."))),
        }
    }

    fn peek(&mut self) -> Result<u8, Fault> {
        let who = self.url.authority();
        match self.r.fill_buf() {
            Ok([]) => Err(Fault::Lost(format!("{who} hat den Livestream beendet."))),
            Ok(b) => Ok(b[0]),
            Err(e) => Err(io_fault(&e, &who)),
        }
    }

    /// Reads one interleaved packet; a finished picture comes back.
    fn frame(&mut self) -> Result<Option<Unit>, Fault> {
        let who = self.url.authority();
        let mut h = [0u8; 4];
        self.r.read_exact(&mut h).map_err(|e| io_fault(&e, &who))?;
        let mut b = vec![0; u16::from_be_bytes([h[2], h[3]]) as usize];
        self.r.read_exact(&mut b).map_err(|e| io_fault(&e, &who))?;
        self.bytes += b.len() as u64 + 4;
        Ok(if h[1] == 0 { self.pack.push(&b) } else { None })
    }

    /// Waits for the next picture.
    pub fn next(&mut self) -> Result<Unit, Fault> {
        if let Some(u) = self.pack.more.take() {
            return Ok(u);
        }
        loop {
            if self.alive.elapsed() > self.alive_every {
                self.alive = Instant::now();
                let uri = self.uri.clone();
                // the answer comes between the pictures and is read below
                self.send("OPTIONS", &uri, "")?;
            }
            match self.peek()? {
                b'$' => {
                    if let Some(u) = self.frame()? {
                        return Ok(u);
                    }
                }
                b'R' => {
                    // an expired one-time number only concerns the next request
                    let r = self.reply()?;
                    let asks: Vec<String> = r.headers.into_iter().filter(|h| h.0 == "www-authenticate").map(|h| h.1).collect();
                    if r.status == 401 && !asks.is_empty() {
                        self.asks = asks;
                        self.alive = Instant::now().checked_sub(self.alive_every).unwrap_or_else(Instant::now);
                    }
                }
                _ => return Err(Fault::Protocol(format!("Der Datenstrom von {} ist durcheinander.", self.url.authority()))),
            }
        }
    }
}

impl Drop for Session {
    /// Tells the camera that nobody looks any more; many serve only a few.
    fn drop(&mut self) {
        if !self.id.is_empty() {
            let uri = self.uri.clone();
            let _ = self.send("TEARDOWN", &uri, "");
        }
    }
}

/// Puts the NAL units of RTP packets back together, one picture at a time.
pub struct Depacket {
    codec: Codec,
    payload: u8,
    seq: Option<u16>,
    ts: u32,
    unit: Unit,
    /// a split unit being put together
    part: Option<Vec<u8>>,
    /// something was lost: nothing until the next picture that stands on its own
    broken: bool,
    /// a second picture finished by the same packet
    more: Option<Unit>,
}

impl Depacket {
    pub fn new(codec: Codec, payload: u8) -> Self {
        Depacket { codec, payload, seq: None, ts: 0, unit: vec![], part: None, broken: false, more: None }
    }

    fn done(&mut self) -> Option<Unit> {
        self.part = None;
        let u = std::mem::take(&mut self.unit);
        if self.broken && u.iter().any(|n| decode::is_key(self.codec, n)) {
            self.broken = false;
        }
        (!self.broken && !u.is_empty()).then_some(u)
    }

    pub fn push(&mut self, p: &[u8]) -> Option<Unit> {
        if p.len() < 12 || p[0] >> 6 != 2 || p[1] & 0x7F != self.payload {
            return None;
        }
        let marker = p[1] & 0x80 != 0;
        let seq = u16::from_be_bytes([p[2], p[3]]);
        let ts = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
        let mut at = 12 + 4 * (p[0] & 15) as usize;
        if p[0] & 0x10 != 0 {
            at += 4 + 4 * u16::from_be_bytes([*p.get(at + 2)?, *p.get(at + 3)?]) as usize;
        }
        let pad = if p[0] & 0x20 != 0 { *p.last()? as usize } else { 0 };
        let d = p.get(at..p.len().checked_sub(pad)?)?;
        // the gap first: the picture before it may lack its end
        if self.seq.is_some_and(|s| s.wrapping_add(1) != seq) {
            self.broken = true;
            self.unit.clear();
            self.part = None;
        }
        // a picture without an end mark ends where the next one begins
        let before = if ts != self.ts && !self.unit.is_empty() { self.done() } else { None };
        self.seq = Some(seq);
        self.ts = ts;
        match self.codec {
            Codec::H264 => self.h264(d),
            Codec::H265 => self.h265(d),
        }
        if marker {
            // both at once only when a server forgets marks; none may get lost, later ones build on it
            let now = self.done();
            if before.is_some() {
                self.more = now;
                return before;
            }
            return now;
        }
        before
    }

    fn many(&mut self, mut d: &[u8]) {
        while d.len() > 2 {
            let n = u16::from_be_bytes([d[0], d[1]]) as usize;
            let Some(u) = d.get(2..2 + n).filter(|u| !u.is_empty()) else { return };
            self.unit.push(u.to_vec());
            d = &d[2 + n..];
        }
    }

    fn piece(&mut self, start: bool, end: bool, head: &[u8], d: &[u8]) {
        if start {
            self.part = Some(head.to_vec());
        }
        let Some(p) = &mut self.part else { return };
        p.extend_from_slice(d);
        if end {
            self.unit.extend(self.part.take());
        }
    }

    fn h264(&mut self, d: &[u8]) {
        match d.first().map(|b| b & 31) {
            Some(1..=23) => self.unit.push(d.to_vec()),
            Some(24) => self.many(&d[1..]),
            Some(28) if d.len() > 2 => self.piece(d[1] & 0x80 != 0, d[1] & 0x40 != 0, &[d[0] & 0xE0 | d[1] & 31], &d[2..]),
            _ => {}
        }
    }

    fn h265(&mut self, d: &[u8]) {
        if d.len() < 3 {
            return;
        }
        match (d[0] >> 1) & 63 {
            0..=47 => self.unit.push(d.to_vec()),
            48 => self.many(&d[2..]),
            49 if d.len() > 3 => self.piece(d[2] & 0x80 != 0, d[2] & 0x40 != 0, &[d[0] & 0x81 | (d[2] & 63) << 1, d[1]], &d[3..]),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rtp(seq: u16, ts: u32, marker: bool, d: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80, 96 | (marker as u8) << 7];
        p.extend(seq.to_be_bytes());
        p.extend(ts.to_be_bytes());
        p.extend([0, 0, 0, 1]);
        p.extend(d);
        p
    }

    #[test]
    fn h264_units_come_back_together() {
        let mut d = Depacket::new(Codec::H264, 96);
        // aggregated SPS + PPS, then a key picture in three pieces
        assert_eq!(d.push(&rtp(65534, 10, false, &[24, 0, 2, 0x67, 1, 0, 2, 0x68, 2])), None);
        assert_eq!(d.push(&rtp(65535, 10, false, &[0x7C, 0x85, 1, 2])), None);
        assert_eq!(d.push(&rtp(0, 10, false, &[0x7C, 0x05, 3])), None);
        assert_eq!(d.push(&rtp(1, 10, true, &[0x7C, 0x45, 4])), Some(vec![vec![0x67, 1], vec![0x68, 2], vec![0x65, 1, 2, 3, 4]]));
        // no end mark: the next time stamp ends it
        assert_eq!(d.push(&rtp(2, 20, false, &[0x41, 9])), None);
        assert_eq!(d.push(&rtp(3, 30, false, &[0x41, 8])), Some(vec![vec![0x41, 9]]));
        // a gap: nothing until the next key picture
        assert_eq!(d.push(&rtp(9, 40, true, &[0x41, 7])), None);
        assert_eq!(d.push(&rtp(10, 50, true, &[0x41, 6])), None);
        assert_eq!(d.push(&rtp(11, 60, true, &[0x65, 5])), Some(vec![vec![0x65, 5]]));
        // rubbish does not panic
        for n in 0..14 {
            d.push(&vec![0xFF; n]);
            d.push(&vec![0x90; n]);
        }
    }

    #[test]
    fn h265_units_come_back_together() {
        let mut d = Depacket::new(Codec::H265, 96);
        assert_eq!(d.push(&rtp(1, 1, false, &[96, 1, 0, 3, 64, 1, 7, 0, 3, 66, 1, 8])), None);
        assert_eq!(d.push(&rtp(2, 1, false, &[98, 1, 0x80 | 19, 5])), None);
        assert_eq!(d.push(&rtp(3, 1, true, &[98, 1, 0x40 | 19, 6])), Some(vec![vec![64, 1, 7], vec![66, 1, 8], vec![38, 1, 5, 6]]));
    }

    #[test]
    fn descriptions_name_the_track_or_the_problem() {
        let sdp = "v=0\r\nm=audio 0 RTP/AVP 97\r\na=control:track0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1;sprop-parameter-sets=Z0IAHg==,aM4=\r\na=control:track1\r\n";
        let t = parse_sdp(sdp, "K").unwrap();
        assert_eq!((t.codec, t.payload, t.control.as_str(), t.params), (Codec::H264, 96, "track1", vec![vec![0x67, 0x42, 0, 0x1E], vec![0x68, 0xCE]]));
        assert!(matches!(parse_sdp("m=video 0 RTP/AVP 26\r\n", "K"), Err(Fault::Codec(t)) if t.contains("MJPEG")));
        assert!(matches!(parse_sdp("m=video 0 RTP/AVP 98\r\na=rtpmap:98 VP9/90000", "K"), Err(Fault::Codec(t)) if t.contains("VP9")));
        assert!(matches!(parse_sdp("m=audio 0 RTP/AVP 0\r\n", "K"), Err(Fault::NoStream(_))));
    }
}
