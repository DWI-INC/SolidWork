//! Machine cameras: live pictures of 3D printers and other machines.
//!
//! Three layers that know nothing of each other's insides:
//!
//! * `adapters` – one per maker or device kind. An adapter knows how a machine is reached and turns
//!   a saved `Camera` into `Source`s (addresses of streams) to try. It draws nothing and keeps no
//!   connection.
//! * `stream` – the `Hub`: one worker thread per running camera that opens a source, decodes,
//!   publishes the newest picture and reconnects with growing pauses. A fault in one adapter or
//!   stream ends in that camera's status and nowhere else.
//! * `app::machinecam` – the window. It reads the status and says which cameras should run.
//!
//! Pictures and passwords stay on this computer: the only connections made are those to the
//! address the user entered (or, after asking, to the camera host the machine names). Passwords live
//! in the system's keychain (`secret`), never in settings.json, a message or a log.

pub mod adapters;
pub mod decode;
pub mod http;
pub mod mjpeg;
pub mod net;
pub mod rtsp;
pub mod secret;
pub mod stream;
pub mod url;
pub mod usb;

#[cfg(target_os = "macos")]
mod usb_mac;
#[cfg(target_os = "macos")]
mod vt_mac;

use serde::{Deserialize, Serialize};
pub use secret::Secret;
pub use url::Url;

/// Which adapter a camera belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum AdapterId {
    ArtilleryM1Pro,
    Bambu,
    Moonraker,
    OctoPrint,
    Usb,
    #[default]
    Generic,
}

/// How the pictures get here.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Method {
    /// the machine's own interface says where the camera is
    #[default]
    Api,
    /// JPEG pictures in one endless HTTP answer
    Mjpeg,
    /// one picture per request
    Snapshot,
    Rtsp,
    /// Bambu Lab's picture stream (TLS, port 6000)
    BambuImage,
    /// Bambu Lab's RTSPS server (port 322)
    BambuRtsp,
    Usb,
    WebRtc,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::Api => "Automatisch über die Maschine",
            Method::Mjpeg => "HTTP/HTTPS-Livestream (MJPEG)",
            Method::Snapshot => "HTTP/HTTPS-Einzelbilder",
            Method::Rtsp => "RTSP/RTSPS (H.264, H.265)",
            Method::BambuImage => "Bildstrom über TLS (Port 6000)",
            Method::BambuRtsp => "RTSPS (Port 322)",
            Method::Usb => "USB-Kamera an diesem Rechner",
            Method::WebRtc => "WebRTC",
        }
    }
}

/// How far a device or a way of connecting can be relied on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Support {
    /// tried against an implementation that is not ours
    Verified,
    /// built after documentation, not tried on the device
    Experimental,
    Unavailable,
}

impl Support {
    pub fn name(self) -> &'static str {
        match self {
            Support::Verified => "verifiziert",
            Support::Experimental => "experimentell",
            Support::Unavailable => "derzeit nicht verfügbar",
        }
    }
}

/// Something the user has to agree to before a connection is made.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Risk {
    /// picture and sign-in travel readable through the network
    Plain,
    /// the sign-in is one every attacker tries first
    DefaultLogin,
}

impl Risk {
    pub fn text(self) -> &'static str {
        match self {
            Risk::Plain => "Die Verbindung ist unverschlüsselt: Bild, Benutzername und Passwort sind für andere im selben Netzwerk lesbar.",
            Risk::DefaultLogin => "Das ist ein Standardzugang oder ein sehr einfaches Passwort. Jeder im Netzwerk kann sich damit an der Kamera anmelden – besser am Gerät ändern.",
        }
    }
}

/// A saved camera. It holds no password: `has_secret` only says that the keychain has one.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    /// random, names the entry in the keychain
    pub id: String,
    pub machine: String,
    pub name: String,
    pub adapter: AdapterId,
    pub method: Method,
    /// host or address as the adapter wants it; the device id for USB. Never with a password.
    pub address: String,
    pub user: String,
    /// Bambu Lab: the model, which decides between the two ways
    pub model: String,
    /// machines with several cameras: the name of the chosen one ("" = the first)
    pub pick: String,
    /// camera host other than the machine that the user agreed to
    pub other_host: String,
    /// SHA-256 of a certificate no authority vouches for, which the user agreed to
    pub cert: String,
    pub accepted: Vec<Risk>,
    pub has_secret: bool,
    /// size and rate asked of a USB camera (0 = its default)
    pub width: u32,
    pub height: u32,
    pub rate: u32,
    /// at most this many pictures a second are shown (0 = all)
    pub max_fps: u32,
    /// clockwise, in quarter turns
    pub turn: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    /// day of the last successful stream test ("" = never)
    pub tested: String,
}

impl Camera {
    pub fn new(adapter: AdapterId) -> Camera {
        let a = adapters::of(adapter);
        Camera { id: new_id(), adapter, method: a.methods().first().map(|m| m.0).unwrap_or_default(), ..Default::default() }
    }
    /// "Drucker – Kamera"
    pub fn title(&self) -> String {
        match (self.machine.trim(), self.name.trim()) {
            ("", n) => n.to_string(),
            (m, "") => m.to_string(),
            (m, n) => format!("{m} – {n}"),
        }
    }
}

fn new_id() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 12];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b.copy_from_slice(&t.to_le_bytes()[..12]);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Everything about cameras that is kept in settings.json.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cameras: Vec<Camera>,
    /// streams that may run at the same time
    pub max_streams: usize,
    /// pictures a second in the tiles (the main view shows all)
    pub tile_fps: u32,
}

impl Config {
    pub const MOST: usize = 9;
}

impl Default for Config {
    fn default() -> Self {
        Config { cameras: vec![], max_streams: 4, tile_fps: 5 }
    }
}

/// What the user sees about a connection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    Connecting,
    Connected,
    Unreachable,
    Unsupported,
    Misconfigured,
    /// it worked or could work, but the device misbehaves or went away
    Broken,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Off => "Nicht gestartet",
            State::Connecting => "Verbindet …",
            State::Connected => "Verbunden",
            State::Unreachable => "Nicht erreichbar",
            State::Unsupported => "Nicht unterstützt",
            State::Misconfigured => "Fehlerhaft konfiguriert",
            State::Broken => "Stream gestört",
        }
    }
}

/// Why there is no picture. Texts never contain a password (see `Fault::scrub`).
#[derive(Clone, PartialEq, Debug)]
pub enum Fault {
    /// an entry is missing or cannot be right
    Config(String),
    /// the user has not agreed to these yet
    Consent(Vec<Risk>),
    /// no authority vouches for the certificate; its SHA-256
    Cert { sha256: String, changed: bool },
    /// the machine names a camera on another computer
    OtherHost(String),
    Unreachable(String),
    Timeout(String),
    Auth(String),
    /// the device has no stream we can use; says what to do instead
    NoStream(String),
    Codec(String),
    /// the answer makes no sense
    Protocol(String),
    /// a running stream ended
    Lost(String),
    /// the system does not allow it (camera permission, keychain)
    Denied(String),
    Cancelled,
}

impl Fault {
    /// Trying again without a change by the user is pointless (or locks the account).
    pub fn permanent(&self) -> bool {
        !matches!(self, Fault::Unreachable(_) | Fault::Timeout(_) | Fault::Protocol(_) | Fault::Lost(_))
    }

    pub fn state(&self) -> State {
        match self {
            Fault::Unreachable(_) | Fault::Timeout(_) => State::Unreachable,
            Fault::NoStream(_) | Fault::Codec(_) => State::Unsupported,
            Fault::Config(_) | Fault::Consent(_) | Fault::Cert { .. } | Fault::OtherHost(_) | Fault::Auth(_) | Fault::Denied(_) => State::Misconfigured,
            Fault::Protocol(_) | Fault::Lost(_) => State::Broken,
            Fault::Cancelled => State::Off,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Fault::Config(t) | Fault::Unreachable(t) | Fault::Timeout(t) | Fault::Auth(t) | Fault::NoStream(t) | Fault::Codec(t) | Fault::Protocol(t) | Fault::Lost(t) | Fault::Denied(t) => t.clone(),
            Fault::Consent(r) => format!("Zuerst bestätigen: {}", r.iter().map(|r| r.text()).collect::<Vec<_>>().join(" ")),
            Fault::Cert { sha256, changed: false } => format!("Das Zertifikat des Geräts ist von keiner bekannten Stelle bestätigt. Fingerabdruck (SHA-256): {}", short_print(sha256)),
            Fault::Cert { sha256, changed: true } => {
                format!("Das Gerät zeigt ein anderes Zertifikat als bei der Einrichtung. Das kann nach einem Firmware-Update so sein – oder jemand gibt sich als das Gerät aus. Neuer Fingerabdruck (SHA-256): {}", short_print(sha256))
            }
            Fault::OtherHost(h) => format!("Die Maschine nennt eine Kamera auf einem anderen Rechner: „{h}“. SolidWork greift darauf erst nach Zustimmung zu."),
            Fault::Cancelled => "Abgebrochen.".into(),
        }
    }

    /// Takes the passwords out of a text that came from a device or a library.
    pub fn scrub(self, s: &Secret) -> Fault {
        let c = |t: String| s.scrub(&t);
        match self {
            Fault::Config(t) => Fault::Config(c(t)),
            Fault::Unreachable(t) => Fault::Unreachable(c(t)),
            Fault::Timeout(t) => Fault::Timeout(c(t)),
            Fault::Auth(t) => Fault::Auth(c(t)),
            Fault::NoStream(t) => Fault::NoStream(c(t)),
            Fault::Codec(t) => Fault::Codec(c(t)),
            Fault::Protocol(t) => Fault::Protocol(c(t)),
            Fault::Lost(t) => Fault::Lost(c(t)),
            Fault::Denied(t) => Fault::Denied(c(t)),
            Fault::OtherHost(t) => Fault::OtherHost(c(t)),
            f => f,
        }
    }
}

/// "3f2a…" in groups, as devices show it.
pub fn short_print(hex: &str) -> String {
    hex.as_bytes().chunks(2).map(|c| String::from_utf8_lossy(c).to_uppercase()).collect::<Vec<_>>().join(":")
}

/// What has to be agreed to before this camera is used.
pub fn risks(cam: &Camera, secret: &Secret) -> Vec<Risk> {
    let mut v = vec![];
    if adapters::of(cam.adapter).plain(cam) {
        v.push(Risk::Plain);
    }
    if weak_login(&cam.user, &secret.password) && !matches!(cam.adapter, AdapterId::Usb | AdapterId::Bambu | AdapterId::Moonraker | AdapterId::OctoPrint | AdapterId::ArtilleryM1Pro) {
        v.push(Risk::DefaultLogin);
    }
    v
}

/// Sign-ins cameras are delivered with.
fn weak_login(user: &str, pw: &str) -> bool {
    const WEAK: [&str; 16] = ["", "admin", "root", "user", "guest", "pass", "password", "passwort", "1234", "12345", "123456", "12345678", "123456789", "888888", "666666", "default"];
    !user.is_empty() && (WEAK.contains(&pw.to_ascii_lowercase().as_str()) || pw.eq_ignore_ascii_case(user))
}

/// Agreed to everything that is needed?
pub fn consent(cam: &Camera, secret: &Secret) -> Result<(), Fault> {
    let open: Vec<Risk> = risks(cam, secret).into_iter().filter(|r| !cam.accepted.contains(r)).collect();
    if open.is_empty() {
        Ok(())
    } else {
        Err(Fault::Consent(open))
    }
}

/// One picture, ready to show.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    /// RGBA, rows without gaps
    pub rgba: Vec<u8>,
}

impl Picture {
    /// At most `most` wide and high, each pixel the mean of those it stands for.
    pub fn shrunk(self, most: usize) -> Picture {
        let k = self.w.max(self.h).div_ceil(most.max(1));
        if k < 2 {
            return self;
        }
        let (w, h) = (self.w / k, self.h / k);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 4];
                for r in 0..k {
                    let a = ((y * k + r) * self.w + x * k) * 4;
                    for px in self.rgba[a..a + k * 4].chunks_exact(4) {
                        sum.iter_mut().zip(px).for_each(|(s, c)| *s += *c as u32);
                    }
                }
                rgba.extend(sum.map(|s| (s / (k * k) as u32) as u8));
            }
        }
        Picture { w, h, rgba }
    }

    /// Turned and mirrored as the camera is mounted.
    pub fn oriented(self, turn: u8, flip_h: bool, flip_v: bool) -> Picture {
        let turn = turn % 4;
        if turn == 0 && !flip_h && !flip_v {
            return self;
        }
        let (w, h) = (self.w, self.h);
        let (nw, nh) = if turn % 2 == 1 { (h, w) } else { (w, h) };
        let mut out = vec![0u8; self.rgba.len()];
        for y in 0..h {
            for x in 0..w {
                // mirrored first, then turned clockwise
                let (mx, my) = (if flip_h { w - 1 - x } else { x }, if flip_v { h - 1 - y } else { y });
                let (nx, ny) = match turn {
                    0 => (mx, my),
                    1 => (h - 1 - my, mx),
                    2 => (w - 1 - mx, h - 1 - my),
                    _ => (my, w - 1 - mx),
                };
                let (a, b) = ((y * w + x) * 4, (ny * nw + nx) * 4);
                out[b..b + 4].copy_from_slice(&self.rgba[a..a + 4]);
            }
        }
        Picture { w: nw, h: nh, rgba: out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_turn_clockwise_and_mirror() {
        // 2×1: red, blue
        let p = Picture { w: 2, h: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 255] };
        let red = |p: &Picture| p.rgba.chunks(4).position(|c| c[0] == 255).unwrap();
        let r = p.clone().oriented(1, false, false);
        assert_eq!((r.w, r.h, red(&r)), (1, 2, 0));
        let r = p.clone().oriented(3, false, false);
        assert_eq!((r.w, r.h, red(&r)), (1, 2, 1));
        assert_eq!(red(&p.clone().oriented(2, false, false)), 1);
        assert_eq!(red(&p.clone().oriented(0, true, false)), 1);
        assert_eq!(red(&p.clone().oriented(2, true, false)), 0);
    }

    #[test]
    fn large_pictures_shrink_to_the_mean() {
        let p = Picture { w: 5, h: 2, rgba: [[10u8, 0, 0, 255], [30, 0, 0, 255], [0, 8, 0, 255], [0, 8, 0, 255], [9, 9, 9, 255]].concat().repeat(2) };
        let s = p.clone().shrunk(3);
        assert_eq!((s.w, s.h, s.rgba), (2, 1, vec![20, 0, 0, 255, 0, 8, 0, 255]));
        assert_eq!(p.clone().shrunk(5), p);
    }

    #[test]
    fn weak_logins_and_plain_connections_need_consent() {
        let mut c = Camera { address: "http://10.0.0.5/video".into(), method: Method::Mjpeg, user: "admin".into(), ..Camera::new(AdapterId::Generic) };
        let s = Secret { password: "admin".into(), ..Default::default() };
        assert_eq!(consent(&c, &s), Err(Fault::Consent(vec![Risk::Plain, Risk::DefaultLogin])));
        c.accepted = vec![Risk::Plain];
        assert_eq!(consent(&c, &s), Err(Fault::Consent(vec![Risk::DefaultLogin])));
        c.address = "https://10.0.0.5/video".into();
        let strong = Secret { password: "k7#Lq-2vX".into(), ..Default::default() };
        c.accepted.clear();
        assert_eq!(consent(&c, &strong), Ok(()));
    }

    #[test]
    fn old_and_new_settings_read() {
        let c: Config = serde_json::from_str(r#"{"cameras":[{"id":"a","adapter":"Bambu","unknown":1}]}"#).unwrap();
        assert_eq!((c.max_streams, c.cameras[0].adapter), (4, AdapterId::Bambu));
        assert_ne!(new_id(), new_id());
    }
}
