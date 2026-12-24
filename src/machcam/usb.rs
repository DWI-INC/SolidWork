//! USB cameras (UVC) at this computer: AVFoundation on macOS; on Windows and Linux an installed
//! ffmpeg reads them (DirectShow, V4L2).

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// sizes and highest rates it offers; empty when the system does not say
    pub modes: Vec<Mode>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub fps: u32,
}

#[cfg(target_os = "macos")]
pub use super::usb_mac::{list, open, Capture};

#[cfg(not(target_os = "macos"))]
pub use other::{list, open, Capture};

/// Names in the list `ffmpeg -list_devices true -f dshow -i dummy` prints.
#[allow(dead_code)]
fn dshow_names(text: &str) -> Vec<String> {
    text.lines().filter(|l| l.contains("(video)")).filter_map(|l| l.split('"').nth(1)).map(str::to_string).collect()
}

/// Options for ffmpeg to read a camera, `system` as in `std::env::consts::OS`.
#[allow(dead_code)]
fn ffmpeg_args(system: &str, id: &str, w: u32, h: u32, fps: u32) -> Vec<String> {
    let mut a: Vec<String> = vec!["-f".into(), if system == "windows" { "dshow" } else { "v4l2" }.into()];
    if w > 0 && h > 0 {
        a.extend(["-video_size".into(), format!("{w}x{h}")]);
    }
    if fps > 0 {
        a.extend(["-framerate".into(), fps.to_string()]);
    }
    a.extend(["-i".into(), if system == "windows" { format!("video={id}") } else { id.to_string() }]);
    a.extend(["-an", "-c:v", "mjpeg", "-q:v", "4", "-f", "mpjpeg", "-flush_packets", "1", "pipe:1"].map(String::from));
    a
}

#[cfg(not(target_os = "macos"))]
mod other {
    use super::*;
    use crate::machcam::decode::{ffmpeg, ffmpeg_command, still, Pictures};
    use crate::machcam::net::Cancel;
    use crate::machcam::{Fault, Picture};
    use std::time::{Duration, Instant};

    const NEED: &str = "USB-Kameras liest SolidWork auf diesem System über das Programm ffmpeg, es wurde aber nicht gefunden. ffmpeg installieren oder die Kamera über einen Dienst wie go2rtc als Netzwerkkamera bereitstellen.";

    #[cfg(target_os = "linux")]
    pub fn list() -> Result<Vec<Device>, Fault> {
        let mut v: Vec<Device> = std::fs::read_dir("/sys/class/video4linux")
            .map(|d| {
                d.flatten()
                    // the further nodes of a camera carry only notes about the pictures
                    .filter(|e| std::fs::read_to_string(e.path().join("index")).is_ok_and(|i| i.trim() == "0"))
                    .map(|e| Device { id: format!("/dev/{}", e.file_name().to_string_lossy()), name: std::fs::read_to_string(e.path().join("name")).unwrap_or_default().trim().to_string(), modes: vec![] })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(v)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn list() -> Result<Vec<Device>, Fault> {
        let p = ffmpeg().ok_or_else(|| Fault::Codec(NEED.into()))?;
        let mut c = std::process::Command::new(&p);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let o = c.args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).output().map_err(|e| Fault::Codec(format!("ffmpeg lässt sich nicht starten: {e}")))?;
        Ok(dshow_names(&String::from_utf8_lossy(&o.stderr)).into_iter().map(|n| Device { id: n.clone(), name: n, modes: vec![] }).collect())
    }

    pub struct Capture(Pictures);

    pub fn open(id: &str, w: u32, h: u32, fps: u32, _: &Cancel) -> Result<Capture, Fault> {
        let p = ffmpeg().ok_or_else(|| Fault::Codec(NEED.into()))?;
        let mut c = ffmpeg_command(&p);
        c.args(ffmpeg_args(std::env::consts::OS, id, w, h, fps)).stdin(std::process::Stdio::null());
        Ok(Capture(Pictures::start(c)?))
    }

    impl Capture {
        pub fn next(&mut self, want: bool, cancel: &Cancel) -> Result<Option<Picture>, Fault> {
            let t = Instant::now();
            loop {
                cancel.check()?;
                if let Some(j) = self.0.next(Duration::from_millis(200)).map_err(|_| Fault::Lost("Die USB-Kamera liefert kein Bild. Ist sie angeschlossen und nicht von einem anderen Programm belegt?".into()))? {
                    return if want { still(&j).map(Some) } else { Ok(None) };
                }
                if t.elapsed() > Duration::from_secs(12) {
                    return Err(Fault::Timeout("Die USB-Kamera liefert seit 12 Sekunden kein Bild.".into()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_reads_the_chosen_camera() {
        let log = "[dshow @ 0] \"Logitech C270\" (video)\n[dshow @ 0]   Alternative name \"@device_pnp\"\n[dshow @ 0] \"Mikrofon\" (audio)\n";
        assert_eq!(dshow_names(log), ["Logitech C270"]);
        assert_eq!(ffmpeg_args("linux", "/dev/video0", 640, 480, 15)[..8], ["-f", "v4l2", "-video_size", "640x480", "-framerate", "15", "-i", "/dev/video0"]);
        assert_eq!(ffmpeg_args("windows", "Logitech C270", 0, 0, 0)[..4], ["-f", "dshow", "-i", "video=Logitech C270"]);
    }

    /// Lists only; opening one would ask for the camera permission.
    #[test]
    #[cfg(target_os = "macos")]
    fn the_list_can_be_read() {
        let l = list().unwrap();
        assert!(l.iter().all(|d| !d.id.is_empty() && !d.name.is_empty()));
    }
}
