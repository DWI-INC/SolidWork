//! `multipart/x-mixed-replace`: the endless answer of MJPEG cameras (ustreamer, mjpg-streamer,
//! camera-streamer, go2rtc, ffmpeg, most IP cameras).

use super::net::io_fault;
use super::Fault;
use std::io::Read;

/// Largest picture taken: more is no camera picture.
pub const MAX: usize = 24 * 1024 * 1024;

pub struct Parts<R> {
    r: R,
    /// read ahead; `pos` is the first byte not used yet
    buf: Vec<u8>,
    pos: usize,
    /// "--boundary"
    mark: Vec<u8>,
    who: String,
}

/// The boundary named in a Content-Type, with its two dashes.
pub fn boundary(content_type: &str) -> Option<String> {
    if !content_type.trim_start().to_ascii_lowercase().starts_with("multipart/") {
        return None;
    }
    let i = content_type.to_ascii_lowercase().find("boundary=")?;
    let b = content_type[i + 9..].trim();
    let b = match b.strip_prefix('"') {
        Some(q) => q.split('"').next().unwrap_or(""),
        None => b.split(';').next().unwrap_or("").trim(),
    };
    // some cameras name it with the dashes already
    (!b.is_empty()).then(|| format!("--{}", b.strip_prefix("--").unwrap_or(b)))
}

impl<R: Read> Parts<R> {
    pub fn new(r: R, mark: &str, who: &str) -> Self {
        Parts { r, buf: vec![], pos: 0, mark: mark.as_bytes().to_vec(), who: who.into() }
    }

    /// Reads more into the buffer.
    fn fill(&mut self) -> Result<(), Fault> {
        self.buf.drain(..self.pos);
        self.pos = 0;
        let old = self.buf.len();
        self.buf.resize(old + 64 * 1024, 0);
        let n = self.r.read(&mut self.buf[old..]);
        self.buf.truncate(old + *n.as_ref().unwrap_or(&0));
        match n {
            Ok(0) => Err(Fault::Lost(format!("{} hat den Livestream beendet.", self.who))),
            Ok(_) => Ok(()),
            Err(e) => Err(io_fault(&e, &self.who)),
        }
    }

    /// Up to `what`, which is not part of the result; `eat` says whether it is used up.
    fn until(&mut self, what: &[u8], eat: bool) -> Result<Vec<u8>, Fault> {
        let mut seen = 0;
        loop {
            let b = &self.buf[self.pos..];
            if let Some(i) = find(&b[seen..], what).map(|i| i + seen) {
                let v = b[..i].to_vec();
                self.pos += i + if eat { what.len() } else { 0 };
                return Ok(v);
            }
            if b.len() > MAX {
                return Err(Fault::Protocol(format!("{} sendet keine erkennbaren Bilder.", self.who)));
            }
            seen = b.len().saturating_sub(what.len() - 1);
            self.fill()?;
        }
    }

    /// The next picture, still packed.
    pub fn next(&mut self) -> Result<Vec<u8>, Fault> {
        let mark = self.mark.clone();
        self.until(&mark, true)?;
        // "--" after it: the last one
        if self.until(b"\n", true)?.starts_with(b"--") {
            return Err(Fault::Lost(format!("{} hat den Livestream beendet.", self.who)));
        }
        let mut len = None;
        loop {
            let l = self.until(b"\n", true)?;
            let l = String::from_utf8_lossy(&l).trim().to_ascii_lowercase();
            if l.is_empty() {
                break;
            }
            if let Some(v) = l.strip_prefix("content-length:") {
                len = v.trim().parse::<usize>().ok();
            }
        }
        match len {
            Some(n) if n > MAX => Err(Fault::Protocol(format!("{} kündigt ein Bild von {} MB an.", self.who, n / 1024 / 1024))),
            Some(n) => {
                while self.buf.len() - self.pos < n {
                    self.fill()?;
                }
                let v = self.buf[self.pos..self.pos + n].to_vec();
                self.pos += n;
                Ok(v)
            }
            None => {
                let mut v = self.until(&mark, false)?;
                while v.last().is_some_and(|c| matches!(c, b'\r' | b'\n')) {
                    v.pop();
                }
                Ok(v)
            }
        }
    }
}

pub fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands out its bytes a few at a time, so every split of a boundary occurs.
    struct Drip(Vec<u8>, usize);
    impl Read for Drip {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = self.1.min(self.0.len()).min(b.len());
            b[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn boundaries_of_real_servers() {
        let b = |s: &str| boundary(s);
        assert_eq!(b("multipart/x-mixed-replace;boundary=boundarydonotcross").as_deref(), Some("--boundarydonotcross"));
        assert_eq!(b("multipart/x-mixed-replace; boundary=\"--myboundary\"; x=1").as_deref(), Some("--myboundary"));
        assert_eq!(b("Multipart/x-mixed-replace; Boundary=ffmpeg").as_deref(), Some("--ffmpeg"));
        assert_eq!(b("image/jpeg"), None);
        assert_eq!(b("multipart/x-mixed-replace"), None);
    }

    #[test]
    fn pictures_come_out_whole_however_they_arrive() {
        let (one, two) = (vec![1u8; 300], b"zwei\r\n-\r\n--bild\nEnde".to_vec());
        for with_len in [true, false] {
            let mut s = b"\r\n".to_vec();
            for p in [&one, &two, &one] {
                s.extend_from_slice(b"--bound\r\nContent-Type: image/jpeg\r\n");
                if with_len {
                    s.extend_from_slice(format!("Content-Length: {}\r\n", p.len()).as_bytes());
                }
                s.extend_from_slice(b"X-Timestamp: 0.1\r\n\r\n");
                s.extend_from_slice(p);
                s.extend_from_slice(b"\r\n");
            }
            s.extend_from_slice(b"--bound--\r\n");
            for step in [1, 2, 3, 7, 64, 100_000] {
                let mut p = Parts::new(Drip(s.clone(), step), "--bound", "Kamera");
                assert_eq!(p.next().unwrap(), one, "{with_len} {step}");
                assert_eq!(p.next().unwrap(), two, "{with_len} {step}");
                assert_eq!(p.next().unwrap(), one, "{with_len} {step}");
                assert!(matches!(p.next(), Err(Fault::Lost(_))), "{with_len} {step}");
            }
        }
    }

    #[test]
    fn absurd_lengths_are_refused() {
        let s = b"--b\r\nContent-Length: 99999999999\r\n\r\n".to_vec();
        assert!(matches!(Parts::new(&s[..], "--b", "K").next(), Err(Fault::Protocol(_))));
    }
}
