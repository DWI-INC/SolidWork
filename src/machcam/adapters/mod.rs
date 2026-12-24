//! One adapter per maker or kind of device. To add a machine: write a file here that implements
//! `Adapter`, give it an `AdapterId`, and list it in `ALL`. Streams, window, passwords and
//! reconnecting need no change.

mod artillery;
mod bambu;
mod generic;
mod moonraker;
mod octoprint;
mod usb;

use super::http::Login;
use super::net::{Cancel, Trust};
use super::{AdapterId, Camera, Fault, Method, Secret, Support, Url};

/// Something the stream worker can open.
#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Mjpeg(Url),
    Snapshot(Url),
    Rtsp(Url),
    /// Bambu Lab, TLS port 6000
    BambuImage(Url),
    /// device id of a USB camera
    Usb(String),
}

impl Source {
    /// For the status line; without passwords.
    pub fn shown(&self) -> String {
        match self {
            Source::Mjpeg(u) | Source::Snapshot(u) | Source::Rtsp(u) => u.shown(),
            Source::BambuImage(u) => format!("{} (TLS-Bildstrom)", u.authority()),
            Source::Usb(_) => "USB".into(),
        }
    }
    pub fn url(&self) -> Option<&Url> {
        match self {
            Source::Mjpeg(u) | Source::Snapshot(u) | Source::Rtsp(u) | Source::BambuImage(u) => Some(u),
            Source::Usb(_) => None,
        }
    }
}

/// What a machine says about its camera, found out while connecting.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Found {
    /// in the order to try
    pub sources: Vec<Source>,
    /// names of all its cameras, when it has several
    pub cameras: Vec<String>,
    /// how the machine says the camera is mounted
    pub turn: u8,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// Which fields the setup asks for, with their labels.
#[derive(Clone, Copy, Default)]
pub struct Fields {
    pub address: Option<(&'static str, &'static str)>,
    pub user: Option<&'static str>,
    pub secret: Option<&'static str>,
    /// it does not work without the secret
    pub secret_needed: bool,
    pub models: &'static [&'static str],
}

pub trait Adapter: Sync {
    fn name(&self) -> &'static str;
    /// Ways of connecting with how far they can be relied on, the usual one first.
    fn methods(&self) -> &'static [(Method, Support)];
    fn support(&self) -> Support {
        self.methods().first().map(|m| m.1).unwrap_or(Support::Unavailable)
    }
    /// What the support level rests on, for the user.
    fn basis(&self) -> &'static str;
    fn fields(&self, cam: &Camera) -> Fields;
    /// Reasons why it cannot work, before anything is connected.
    fn check(&self, cam: &Camera, secret: &Secret) -> Result<(), Fault>;
    /// Does the connection go through the network unencrypted?
    fn plain(&self, cam: &Camera) -> bool;
    /// Is the machine there and does it take the sign-in? Says nothing about the picture.
    fn test_machine(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault>;
    /// Where the stream is. May ask the machine.
    fn find(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Found, Fault>;
    /// What signs in at the stream itself (an API key is not passed on to it).
    fn login(&self, _cam: &Camera, _secret: &Secret) -> Login {
        Login::default()
    }
    /// What to do when no source of `find` gives a picture.
    fn advice(&self, _cam: &Camera) -> Option<&'static str> {
        None
    }
}

pub use bambu::hello as bambu_hello;

pub const ALL: [AdapterId; 6] = [AdapterId::ArtilleryM1Pro, AdapterId::Bambu, AdapterId::Moonraker, AdapterId::OctoPrint, AdapterId::Usb, AdapterId::Generic];

pub fn of(id: AdapterId) -> &'static dyn Adapter {
    match id {
        AdapterId::ArtilleryM1Pro => &artillery::ArtilleryM1Pro,
        AdapterId::Bambu => &bambu::Bambu,
        AdapterId::Moonraker => &moonraker::Moonraker,
        AdapterId::OctoPrint => &octoprint::OctoPrint,
        AdapterId::Usb => &usb::Usb,
        AdapterId::Generic => &generic::Generic,
    }
}

pub fn trust(cam: &Camera) -> Trust {
    Trust { pin: cam.cert.clone() }
}

pub const WEBRTC: &str = "WebRTC kann SolidWork noch nicht direkt empfangen. Die üblichen WebRTC-Dienste geben dasselbe Bild auch anders aus: go2rtc unter http://…:1984/api/stream.mjpeg?src=NAME, MediaMTX unter rtsp://…:8554/NAME, camera-streamer unter http://…/stream.";

/// Lets only the machine itself or a host the user agreed to through.
fn allowed(cam: &Camera, base: &Url, u: Url) -> Result<Url, Fault> {
    if u.same_host(base) || (!cam.other_host.is_empty() && u.host.eq_ignore_ascii_case(&cam.other_host)) {
        Ok(u)
    } else {
        Err(Fault::OtherHost(u.host))
    }
}

/// The addresses at which a stream may be that the machine describes as `given`. Machines often
/// write addresses as they see them themselves (`localhost:8080`); then the same path is
/// tried from outside: at that port and behind the web servers of the machine.
fn outside(base: &Url, given: &str, web: &[u16]) -> Result<Vec<Url>, Fault> {
    let at_web = |path: &str| web.iter().map(|p| base.at("http", *p, path)).collect::<Vec<_>>();
    if !given.contains("://") {
        // a path of the web server, not of the interface the address belongs to
        let path = if given.starts_with('/') { given.to_string() } else { format!("/{given}") };
        return Ok(at_web(&path));
    }
    let u = base.join(given)?;
    if !u.loopback() {
        return Ok(vec![u]);
    }
    let mut v = vec![];
    if u.scheme.starts_with("http") {
        // crowsnest and mjpg-streamer listen on the machine only; its web server passes /webcam/ on
        let path = if u.path.starts_with("/webcam") { u.path.clone() } else { format!("/webcam{}", u.path) };
        v = at_web(&path);
    }
    v.push(base.at(&u.scheme, u.port, &u.path));
    v.dedup();
    Ok(v)
}

/// The same picture in a form SolidWork can receive, for the names Mainsail and Fluidd give to
/// camera services. `None`: there is none.
fn receivable(service: &str, u: &Url) -> Option<Source> {
    let path = u.path.split('?').next().unwrap_or("").trim_end_matches('/');
    let query = |k: &str| u.path.split_once('?').and_then(|(_, q)| q.split('&').find_map(|kv| kv.strip_prefix(k)?.strip_prefix('=')).map(str::to_string));
    Some(match service {
        _ if u.scheme.starts_with("rtsp") => Source::Rtsp(u.clone()),
        // camera-streamer: /webrtc and /stream side by side
        "webrtc-camerastreamer" => Source::Mjpeg(Url { path: format!("{}/stream", path.strip_suffix("/webrtc").unwrap_or(path)), ..u.clone() }),
        "webrtc-go2rtc" => Source::Mjpeg(Url { path: format!("{}/api/stream.mjpeg?src={}", path.rsplit_once('/').map(|x| x.0).unwrap_or("").trim_end_matches("/api"), query("src")?), ..u.clone() }),
        // MediaMTX: the same name on its RTSP port
        "webrtc-mediamtx" => Source::Rtsp(u.at("rtsp", 8554, path.trim_end_matches("/whep"))),
        "iframe" | "hlsstream" | "jmuxer-stream" | "webrtc-janus" => return None,
        _ => Source::Mjpeg(u.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s, "http").unwrap()
    }
    fn shown(v: Vec<Url>) -> Vec<String> {
        v.iter().map(Url::shown).collect()
    }

    #[test]
    fn local_addresses_are_tried_from_outside() {
        let m = u("http://10.0.0.7:7125");
        assert_eq!(shown(outside(&m, "/webcam/?action=stream", &[80]).unwrap()), ["http://10.0.0.7/webcam/?action=stream"]);
        assert_eq!(
            shown(outside(&m, "http://localhost:8080/webcam/?action=stream", &[80, 8078]).unwrap()),
            ["http://10.0.0.7/webcam/?action=stream", "http://10.0.0.7:8078/webcam/?action=stream", "http://10.0.0.7:8080/webcam/?action=stream"]
        );
        assert_eq!(shown(outside(&m, "http://127.0.0.1:8080/?action=stream", &[80]).unwrap())[0], "http://10.0.0.7/webcam/?action=stream");
        assert_eq!(shown(outside(&m, "http://cam.lan/x", &[80]).unwrap()), ["http://cam.lan/x"]);
        assert_eq!(shown(outside(&m, "rtsp://localhost:8554/cam", &[80]).unwrap()), ["rtsp://10.0.0.7:8554/cam"]);
    }

    #[test]
    fn webrtc_services_have_another_way() {
        let r = |s: &str, a: &str| receivable(s, &u(a)).map(|s| s.shown());
        assert_eq!(r("webrtc-camerastreamer", "http://h/webcam/webrtc").as_deref(), Some("http://h/webcam/stream"));
        assert_eq!(r("webrtc-go2rtc", "http://h:1984/stream.html?src=p1s&mode=webrtc").as_deref(), Some("http://h:1984/api/stream.mjpeg?src=p1s"));
        assert_eq!(r("webrtc-mediamtx", "http://h:8889/cam/").as_deref(), Some("rtsp://h:8554/cam"));
        assert_eq!(r("iframe", "http://h/x"), None);
        assert_eq!(r("mjpegstreamer-adaptive", "http://h/webcam/?action=stream").as_deref(), Some("http://h/webcam/?action=stream"));
    }

    #[test]
    fn other_computers_need_consent() {
        let m = u("http://10.0.0.7");
        let mut c = Camera::default();
        assert_eq!(allowed(&c, &m, u("http://evil.example/x")), Err(Fault::OtherHost("evil.example".into())));
        c.other_host = "cam.lan".into();
        assert!(allowed(&c, &m, u("http://cam.lan/x")).is_ok() && allowed(&c, &m, u("http://10.0.0.7:8080/")).is_ok());
        assert!(allowed(&c, &m, u("http://evil.example/x")).is_err());
    }

    #[test]
    fn every_adapter_is_complete() {
        for id in ALL {
            let a = of(id);
            assert!(!a.name().is_empty() && !a.methods().is_empty() && a.basis().len() > 20, "{id:?}");
            // nothing typed yet: said in words, nothing connected
            let c = Camera::new(id);
            assert!(matches!(a.check(&c, &Secret::default()), Err(Fault::Config(_))), "{id:?}");
        }
    }
}
