//! HTTP/1.1 for cameras: one GET whose answer may never end. Basic and Digest sign-in, chunked
//! bodies, redirects only on the same host.

use super::net::{connect, io_fault, Cancel, Conn, Trust};
use super::{Fault, Secret, Url};
use base64::Engine;
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;

/// What signs a request in.
#[derive(Clone, Default)]
pub struct Login {
    pub user: String,
    pub secret: Secret,
    /// sent as is with every request (`X-Api-Key`)
    pub header: Option<(String, String)>,
}

pub struct Answer {
    pub status: u16,
    /// names in lower case
    pub headers: Vec<(String, String)>,
    pub body: Body,
    pub url: Url,
    pub rtt: Duration,
}

impl Answer {
    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == k).map(|h| h.1.as_str())
    }
    /// The whole body, at most `max` bytes.
    pub fn read_all(&mut self, max: usize) -> Result<Vec<u8>, Fault> {
        let who = self.url.authority();
        let mut v = vec![];
        (&mut self.body).take(max as u64 + 1).read_to_end(&mut v).map_err(|e| io_fault(&e, &who))?;
        if v.len() > max {
            return Err(Fault::Protocol(format!("Die Antwort von {who} ist zu groß.")));
        }
        Ok(v)
    }
}

enum Len {
    /// until the connection ends
    Open,
    Left(u64),
    /// bytes left in this chunk; None before the first
    Chunk(Option<u64>),
    End,
}

pub struct Body {
    r: BufReader<Conn>,
    len: Len,
}

impl Read for Body {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = {
            let a = self.fill_buf()?;
            let n = a.len().min(b.len());
            b[..n].copy_from_slice(&a[..n]);
            n
        };
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Body {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if let Len::Chunk(left) = self.len {
            if left.unwrap_or(0) == 0 {
                let mut l = String::new();
                if left.is_some() {
                    // the line end after the chunk before
                    (&mut self.r).take(8).read_line(&mut l)?;
                    l.clear();
                }
                (&mut self.r).take(256).read_line(&mut l)?;
                let n = u64::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16);
                self.len = match n {
                    Ok(n) if n > 0 => Len::Chunk(Some(n)),
                    Ok(_) => Len::End,
                    Err(_) if l.is_empty() => Len::End,
                    Err(_) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "chunk")),
                };
            }
        }
        let max = match self.len {
            Len::Open => u64::MAX,
            Len::Left(n) | Len::Chunk(Some(n)) => n,
            Len::End | Len::Chunk(None) => 0,
        };
        if max == 0 {
            return Ok(&[]);
        }
        let b = self.r.fill_buf()?;
        Ok(&b[..b.len().min(max.min(usize::MAX as u64) as usize)])
    }
    fn consume(&mut self, n: usize) {
        self.r.consume(n);
        match &mut self.len {
            Len::Left(l) | Len::Chunk(Some(l)) => *l -= n as u64,
            _ => {}
        }
    }
}

/// Status line and headers, limited so a device cannot fill the memory.
pub fn read_head(r: &mut impl BufRead, who: &str) -> Result<(String, Vec<(String, String)>), Fault> {
    let mut line = |first: bool| -> Result<String, Fault> {
        let mut v = vec![];
        r.by_ref().take(16 * 1024).read_until(b'\n', &mut v).map_err(|e| io_fault(&e, who))?;
        if v.is_empty() {
            return Err(Fault::Lost(if first { format!("{who} hat die Verbindung ohne Antwort beendet.") } else { format!("{who} hat die Verbindung mitten in der Antwort beendet.") }));
        }
        Ok(String::from_utf8_lossy(&v).trim_end().to_string())
    };
    let first = line(true)?;
    let mut h = vec![];
    loop {
        let l = line(false)?;
        if l.is_empty() {
            return Ok((first, h));
        }
        if h.len() > 200 {
            return Err(Fault::Protocol(format!("Unsinnige Antwort von {who}.")));
        }
        if let Some((k, v)) = l.split_once(':') {
            h.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
}

fn once(url: &Url, login: &Login, auth: Option<&str>, trust: &Trust, cancel: &Cancel) -> Result<Answer, Fault> {
    let (mut c, rtt) = connect(url, trust, cancel)?;
    let who = url.authority();
    let mut head = format!("GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: SolidWork\r\nAccept: */*\r\nConnection: close\r\n", url.path_with(&login.secret), who);
    if let Some((k, v)) = &login.header {
        head.push_str(&format!("{k}: {}\r\n", v.replace(['\r', '\n'], "")));
    }
    if let Some(a) = auth {
        head.push_str(&format!("Authorization: {a}\r\n"));
    }
    head.push_str("\r\n");
    c.write_all(head.as_bytes()).and_then(|_| c.flush()).map_err(|e| io_fault(&e, &who))?;
    let mut r = BufReader::with_capacity(64 * 1024, c);
    let (first, headers) = read_head(&mut r, &who)?;
    let status = first.strip_prefix("HTTP/").or(first.strip_prefix("ICY")).and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse::<u16>().ok());
    let Some(status) = status else { return Err(Fault::Protocol(format!("{who} spricht kein HTTP."))) };
    let get = |k: &str| headers.iter().find(|h| h.0 == k).map(|h| h.1.as_str());
    let len = if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        Len::Chunk(None)
    } else {
        get("content-length").and_then(|v| v.parse().ok()).map_or(Len::Open, Len::Left)
    };
    Ok(Answer { status, headers, body: Body { r, len }, url: url.clone(), rtt })
}

/// GET with sign-in when the device asks for it. Answers other than 2xx become faults.
pub fn get(url: &Url, login: &Login, trust: &Trust, cancel: &Cancel) -> Result<Answer, Fault> {
    let mut url = url.clone();
    for _ in 0..4 {
        let mut a = once(&url, login, None, trust, cancel)?;
        if a.status == 401 {
            let asks: Vec<String> = a.headers.iter().filter(|h| h.0 == "www-authenticate").map(|h| h.1.clone()).collect();
            if login.user.is_empty() && login.secret.password.is_empty() || login.header.is_some() {
                return Err(Fault::Auth(if login.header.is_some() { format!("{} nimmt den API-Schlüssel nicht an.", url.authority()) } else { format!("{} verlangt Benutzername und Passwort.", url.authority()) }));
            }
            let Some(auth) = authorize(&asks, "GET", &url.path_with(&login.secret), &login.user, &login.secret.password) else {
                return Err(Fault::Auth(format!("{} verlangt eine Anmeldung, die SolidWork nicht kennt.", url.authority())));
            };
            a = once(&url, login, Some(&auth), trust, cancel)?;
            if a.status == 401 {
                return Err(Fault::Auth(format!("{} lehnt die Anmeldung ab: Benutzername oder Passwort ist falsch.", url.authority())));
            }
        }
        return match a.status {
            200..=299 => Ok(a),
            301 | 302 | 303 | 307 | 308 => {
                let to = url.join(a.header("location").unwrap_or("/"))?;
                if !to.same_host(&url) {
                    return Err(Fault::OtherHost(to.host));
                }
                if url.tls() && !to.tls() {
                    return Err(Fault::Protocol(format!("{} leitet auf eine unverschlüsselte Adresse um.", url.authority())));
                }
                url = to;
                continue;
            }
            403 => Err(Fault::Auth(format!("{} verweigert den Zugriff (403).", url.authority()))),
            404 => Err(Fault::Protocol(format!("Unter {} gibt es nichts (404). Pfad der Adresse prüfen.", url.shown()))),
            502..=504 => Err(Fault::Lost(format!("Das Gerät ist erreichbar, aber sein Kameradienst läuft nicht (HTTP {} von {}).", a.status, url.authority()))),
            s => Err(Fault::Protocol(format!("{} antwortet mit HTTP {s}.", url.shown()))),
        };
    }
    Err(Fault::Protocol(format!("{} leitet im Kreis um.", url.authority())))
}

// ---------------------------------------------------------------- sign-in (HTTP and RTSP)

/// The Authorization header for one of the offered ways: Digest before Basic.
pub fn authorize(asks: &[String], method: &str, uri: &str, user: &str, pw: &str) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    for a in asks {
        let (kind, rest) = a.trim().split_once(' ').unwrap_or((a.trim(), ""));
        let (rank, v) = if kind.eq_ignore_ascii_case("basic") {
            (1, format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pw}"))))
        } else if kind.eq_ignore_ascii_case("digest") {
            let nonce: String = super::new_id();
            match digest(rest, method, uri, user, pw, &nonce) {
                Some((sha, v)) => (if sha { 3 } else { 2 }, v),
                None => continue,
            }
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|b| rank > b.0) {
            best = Some((rank, v));
        }
    }
    best.map(|b| b.1)
}

/// `key="a, b", key=c` → pairs.
fn params(s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let (mut key, mut val, mut in_val, mut quoted) = (String::new(), String::new(), false, false);
    for c in s.chars().chain(std::iter::once(',')) {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                if !key.trim().is_empty() {
                    out.push((key.trim().to_ascii_lowercase(), val.trim().to_string()));
                }
                (key, val, in_val) = (String::new(), String::new(), false);
            }
            '=' if !in_val => in_val = true,
            c if in_val => val.push(c),
            c => key.push(c),
        }
    }
    out
}

/// RFC 7616 / 2617; true with SHA-256.
fn digest(ask: &str, method: &str, uri: &str, user: &str, pw: &str, cnonce: &str) -> Option<(bool, String)> {
    let p = params(ask);
    let get = |k: &str| p.iter().find(|x| x.0 == k).map(|x| x.1.as_str());
    let (realm, nonce) = (get("realm").unwrap_or(""), get("nonce")?);
    let alg = get("algorithm").unwrap_or("MD5");
    let up = alg.to_ascii_uppercase();
    let sha = up.starts_with("SHA-256");
    if !sha && !up.starts_with("MD5") {
        return None;
    }
    let h = |s: String| if sha { ring::digest::digest(&ring::digest::SHA256, s.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>() } else { md5_hex(s.as_bytes()) };
    let mut a1 = h(format!("{user}:{realm}:{pw}"));
    if up.ends_with("-SESS") {
        a1 = h(format!("{a1}:{nonce}:{cnonce}"));
    }
    let a2 = h(format!("{method}:{uri}"));
    let qop = get("qop").map(|q| q.split(',').any(|x| x.trim() == "auth"));
    let mut v = format!("Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\"");
    match qop {
        Some(true) => {
            let r = h(format!("{a1}:{nonce}:00000001:{cnonce}:auth:{a2}"));
            v.push_str(&format!(", qop=auth, nc=00000001, cnonce=\"{cnonce}\", response=\"{r}\""));
        }
        Some(false) => return None,
        None => v.push_str(&format!(", response=\"{}\"", h(format!("{a1}:{nonce}:{a2}")))),
    }
    if get("algorithm").is_some() {
        v.push_str(&format!(", algorithm={alg}"));
    }
    if let Some(o) = get("opaque") {
        v.push_str(&format!(", opaque=\"{o}\""));
    }
    Some((sha, v))
}

/// MD5 (RFC 1321): only because Digest sign-in of cameras asks for it.
fn md5_hex(data: &[u8]) -> String {
    const S: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut st = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());
    for block in m.as_chunks::<64>().0 {
        let w: Vec<u32> = block.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        let [mut a, mut b, mut c, mut d] = st;
        for i in 0..64usize {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let k = (((i + 1) as f64).sin().abs() * 4294967296.0) as u32;
            let t = a.wrapping_add(f).wrapping_add(k).wrapping_add(w[g]);
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(t.rotate_left(S[i / 16][i % 4]));
        }
        for (s, v) in st.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    st.iter().flat_map(|s| s.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_the_rfc() {
        for (s, h) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            ("12345678901234567890123456789012345678901234567890123456789012345678901234567890", "57edf4a22be3c955ac49da2e2107b67a"),
        ] {
            assert_eq!(md5_hex(s.as_bytes()), h);
        }
    }

    /// The worked examples of RFC 7616 (3.9.1) and RFC 2617 (3.5).
    #[test]
    fn digest_matches_the_rfcs() {
        let ask = |alg: &str| format!("realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm={alg}, nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\"");
        let c = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        let (sha, v) = digest(&ask("SHA-256"), "GET", "/dir/index.html", "Mufasa", "Circle of Life", c).unwrap();
        assert!(sha && v.contains("response=\"753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1\""), "{v}");
        let (sha, v) = digest(&ask("MD5"), "GET", "/dir/index.html", "Mufasa", "Circle of Life", c).unwrap();
        assert!(!sha && v.contains("response=\"8ca523f5e9506fed4657c9700eebdbec\""), "{v}");
        let old = "realm=\"testrealm@host.com\", qop=\"auth,auth-int\", nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";
        let (_, v) = digest(old, "GET", "/dir/index.html", "Mufasa", "Circle Of Life", "0a4f113b").unwrap();
        assert!(v.contains("response=\"6629fae49393a05397450978507c4ef1\"") && !v.contains("algorithm"), "{v}");
    }

    #[test]
    fn the_strongest_way_is_taken() {
        let asks = vec!["Basic realm=\"cam\"".to_string(), "Digest realm=\"cam\", nonce=\"n\"".to_string()];
        assert!(authorize(&asks, "GET", "/", "u", "p").unwrap().starts_with("Digest"));
        assert_eq!(authorize(&asks[..1], "GET", "/", "u", "p").unwrap(), "Basic dTpw");
        assert!(authorize(&["Bearer".to_string()], "GET", "/", "u", "p").is_none());
    }
}
