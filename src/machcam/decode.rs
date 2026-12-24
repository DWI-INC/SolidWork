//! Packed pictures → RGBA. JPEG and PNG with the `image` crate; H.264 and H.265 with the
//! system's decoder (VideoToolbox) on macOS and with an installed `ffmpeg` elsewhere, so
//! SolidWork ships no codec library.

use super::{mjpeg, Fault, Picture};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    H265,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::H265 => "H.265",
        }
    }
}

/// Unpacks a JPEG or PNG.
pub fn still(b: &[u8]) -> Result<Picture, Fault> {
    let mut r = image::ImageReader::new(Cursor::new(b)).with_guessed_format().map_err(|e| Fault::Codec(format!("Bild nicht lesbar: {e}")))?;
    match r.format() {
        Some(image::ImageFormat::Jpeg | image::ImageFormat::Png) => {}
        _ => return Err(Fault::Codec("Die Kamera sendet weder JPEG noch PNG.".into())),
    }
    let mut l = image::Limits::default();
    l.max_image_width = Some(8192);
    l.max_image_height = Some(8192);
    r.limits(l);
    let i = r.decode().map_err(|e| Fault::Protocol(format!("Beschädigtes Bild: {e}")))?.into_rgba8();
    Ok(Picture { w: i.width() as usize, h: i.height() as usize, rgba: i.into_raw() })
}

/// One video picture: its NAL units without start codes.
pub type Unit = Vec<Vec<u8>>;

pub trait Video: Send {
    /// Takes one picture; gives one back unless the decoder still waits for more. Without `want`
    /// it is only decoded (later ones need it) and not converted.
    fn decode(&mut self, unit: &Unit, want: bool) -> Result<Option<Picture>, Fault>;
    fn name(&self) -> &'static str;
}

pub fn video(codec: Codec) -> Result<Box<dyn Video>, Fault> {
    #[cfg(target_os = "macos")]
    return Ok(Box::new(super::vt_mac::Decoder::new(codec)));
    #[cfg(not(target_os = "macos"))]
    Ok(Box::new(Ffmpeg::start(codec)?))
}

/// NAL unit kinds that matter: parameter sets, and whether decoding can begin here.
pub fn is_param(codec: Codec, n: &[u8]) -> bool {
    match (codec, n.first()) {
        (Codec::H264, Some(b)) => matches!(b & 31, 7 | 8),
        (Codec::H265, Some(b)) => matches!((b >> 1) & 63, 32..=34),
        _ => false,
    }
}
pub fn is_key(codec: Codec, n: &[u8]) -> bool {
    match (codec, n.first()) {
        (Codec::H264, Some(b)) => b & 31 == 5,
        (Codec::H265, Some(b)) => matches!((b >> 1) & 63, 16..=21),
        _ => false,
    }
}
/// Part of a picture (not a parameter set, delimiter or note).
pub fn is_slice(codec: Codec, n: &[u8]) -> bool {
    match (codec, n.first()) {
        (Codec::H264, Some(b)) => matches!(b & 31, 1..=5),
        (Codec::H265, Some(b)) => (b >> 1) & 63 < 32,
        _ => false,
    }
}

// ---------------------------------------------------------------- ffmpeg

/// An installed ffmpeg.
pub fn ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    let more = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "C:\\ffmpeg\\bin"].map(PathBuf::from);
    path.into_iter().filter(|p| p.is_absolute()).chain(more).map(|d| d.join(exe)).find(|p| p.is_file())
}

/// ffmpeg without a console window on Windows.
pub fn ffmpeg_command(p: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(p);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.args(["-hide_banner", "-loglevel", "error"]);
    c
}

/// Pictures a running ffmpeg writes to its output as `mpjpeg`.
pub struct Pictures {
    child: Child,
    rx: mpsc::Receiver<Result<Vec<u8>, Fault>>,
}

impl Pictures {
    pub fn start(mut c: Command) -> Result<Pictures, Fault> {
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| Fault::Codec(format!("ffmpeg lässt sich nicht starten: {e}")))?;
        let Some(out) = child.stdout.take() else { return Err(Fault::Codec("ffmpeg gibt nichts aus.".into())) };
        // more than ffmpeg gives for one written picture, so it never waits while it is written to
        let (tx, rx) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let mut p = mjpeg::Parts::new(out, "--ffmpeg", "ffmpeg");
            loop {
                let r = p.next();
                let end = r.is_err();
                if tx.send(r).is_err() || end {
                    break;
                }
            }
        });
        Ok(Pictures { child, rx })
    }
    pub fn next(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fault> {
        match self.rx.recv_timeout(wait) {
            Ok(r) => r.map(Some),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err(Fault::Lost("ffmpeg hat sich beendet.".into())),
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Decodes through a pipe. The camera's address and password never reach ffmpeg: SolidWork
/// speaks to the camera itself and hands over only the video.
pub struct Ffmpeg {
    pics: Pictures,
    input: Option<std::process::ChildStdin>,
}

impl Ffmpeg {
    pub fn start(codec: Codec) -> Result<Ffmpeg, Fault> {
        let Some(p) = ffmpeg() else {
            return Err(Fault::Codec(format!(
                "Für {}-Video braucht SolidWork auf diesem System das Programm ffmpeg, es wurde aber nicht gefunden. ffmpeg installieren oder an der Kamera einen MJPEG-Stream wählen.",
                codec.name()
            )));
        };
        let mut c = ffmpeg_command(&p);
        // the format is known: by default ffmpeg collects seconds of video before the first picture
        c.args(["-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "32", "-analyzeduration", "0", "-threads", "1", "-f", if codec == Codec::H264 { "h264" } else { "hevc" }, "-i", "pipe:0"]);
        c.args(["-an", "-fps_mode", "passthrough", "-c:v", "mjpeg", "-q:v", "4", "-f", "mpjpeg", "-flush_packets", "1", "pipe:1"]);
        c.stdin(Stdio::piped());
        let mut pics = Pictures::start(c)?;
        let input = pics.child.stdin.take();
        Ok(Ffmpeg { pics, input })
    }
}

impl Video for Ffmpeg {
    fn decode(&mut self, unit: &Unit, want: bool) -> Result<Option<Picture>, Fault> {
        let mut b = Vec::with_capacity(unit.iter().map(|n| n.len() + 4).sum());
        for n in unit {
            b.extend_from_slice(&[0, 0, 0, 1]);
            b.extend_from_slice(n);
        }
        // room in the output first, so that neither side waits for the other
        let mut last = None;
        while let Some(p) = self.pics.next(Duration::ZERO)? {
            last = Some(p);
        }
        if let Some(i) = &mut self.input {
            i.write_all(&b).and_then(|_| i.flush()).map_err(|_| Fault::Lost("ffmpeg hat sich beendet.".into()))?;
        }
        if last.is_none() {
            last = self.pics.next(Duration::from_millis(15))?;
        }
        match last {
            Some(j) if want => still(&j).map(Some),
            _ => Ok(None),
        }
    }
    fn name(&self) -> &'static str {
        "ffmpeg"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stills_decode_and_rubbish_is_named() {
        let mut png = vec![];
        image::RgbImage::from_pixel(3, 2, image::Rgb([9, 8, 7])).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let p = still(&png).unwrap();
        assert_eq!((p.w, p.h, &p.rgba[..4]), (3, 2, &[9u8, 8, 7, 255][..]));
        assert!(matches!(still(b"<html>nein</html>"), Err(Fault::Codec(_))));
        assert!(matches!(still(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 1]), Err(Fault::Protocol(_))));
    }
}
