//! Machine cameras against servers on this computer. Foreign parts wherever possible: ffmpeg and
//! Python as servers when they are installed, and recordings of what ffmpeg sends over RTP
//! (`tests/data/camera`, 160×120: red at the top left, blue at the bottom right).

use freo::machcam::net::Cancel;
use freo::machcam::secret::{Memory, Store};
use freo::machcam::stream::{test_machine, test_stream, Hub, Status, Wake};
use freo::machcam::{decode, AdapterId, Camera, Config, Fault, Method, Picture, Risk, Secret, State};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const JPG: &[u8] = include_bytes!("data/camera/still.jpg");
const CERT: &[u8] = include_bytes!("data/camera/tls-cert.der");
const KEY: &[u8] = include_bytes!("data/camera/tls-key.der");
const PW: &str = "Gehe1mnis-42";

trait Io: Read + Write {}
impl<T: Read + Write> Io for T {}

/// A server; `f` gets every connection with its number. The counter counts them.
fn serve(f: impl Fn(TcpStream, usize) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let (f, c) = (Arc::new(f), count.clone());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (f, n) = (f.clone(), c.fetch_add(1, Ordering::SeqCst));
            std::thread::spawn(move || f(s, n));
        }
    });
    (port, count)
}

/// First line and headers of a request; empty when the other side hung up.
fn request(r: &mut impl BufRead) -> String {
    let mut all = String::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).unwrap_or(0) == 0 {
            return String::new();
        }
        if l == "\r\n" {
            return all;
        }
        all.push_str(&l);
    }
}

fn http(mut s: impl Write, status: &str, kind: &str, body: &[u8]) {
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).and_then(|_| s.write_all(body));
}

/// Pictures without end, or `n` of them; false when the viewer left.
fn mjpeg(mut s: impl Write, n: usize) -> bool {
    let mut go = || -> std::io::Result<()> {
        write!(s, "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace;boundary=bild\r\n\r\n")?;
        for _ in 0..n {
            write!(s, "--bild\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", JPG.len())?;
            s.write_all(JPG)?;
            s.write_all(b"\r\n")?;
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    };
    go().is_ok()
}

#[allow(deprecated)]
fn tls(s: TcpStream) -> impl Io {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let p = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(p)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERT)], PrivateKeyDer::try_from(KEY).unwrap())
        .unwrap();
    rustls::StreamOwned::new(rustls::ServerConnection::new(Arc::new(cfg)).unwrap(), s)
}

fn cert_print() -> String {
    ring::digest::digest(&ring::digest::SHA256, CERT).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// An RTSP server that plays a recording again and again. Asks for `kamera:PW` when `locked`.
fn rtsp(s: impl Io, rec: &'static [u8], locked: bool, seen: &Mutex<Vec<String>>) {
    let cut = rec.iter().position(|b| *b == 0).unwrap();
    let sdp = std::str::from_utf8(&rec[..cut]).unwrap();
    let mut r = BufReader::new(s);
    loop {
        let q = request(&mut r);
        if q.is_empty() {
            return;
        }
        let method = q.split(' ').next().unwrap().to_string();
        let cseq = q.lines().find_map(|l| l.strip_prefix("CSeq: ")).unwrap().to_string();
        seen.lock().unwrap().push(method.clone());
        let s = r.get_mut();
        // "kamera:Gehe1mnis-42"
        if locked && !q.contains("Authorization: Basic a2FtZXJhOkdlaGUxbW5pcy00Mg==") {
            let _ = write!(s, "RTSP/1.0 401 Unauthorized\r\nCSeq: {cseq}\r\nWWW-Authenticate: Basic realm=\"cam\"\r\n\r\n");
            continue;
        }
        let _ = match method.as_str() {
            "DESCRIBE" => write!(s, "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}", sdp.len()),
            "SETUP" => write!(s, "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\nSession: 77;timeout=60\r\n\r\n"),
            _ => write!(s, "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 77\r\n\r\n"),
        };
        if method != "PLAY" {
            continue;
        }
        let (mut seq, mut ts) = (0u16, 0u32);
        loop {
            let mut at = cut + 1;
            let mut last = None;
            while at < rec.len() {
                let n = u16::from_be_bytes([rec[at + 2], rec[at + 3]]) as usize;
                let mut p = rec[at..at + 4 + n].to_vec();
                at += 4 + n;
                // numbers go on over the repetitions, as with a running camera
                let own = p[8..12].to_vec();
                if last.as_ref() != Some(&own) {
                    ts = ts.wrapping_add(9000);
                    last = Some(own);
                    std::thread::sleep(Duration::from_millis(30));
                }
                p[6..8].copy_from_slice(&seq.to_be_bytes());
                p[8..12].copy_from_slice(&ts.to_be_bytes());
                seq = seq.wrapping_add(1);
                if s.write_all(&p).and_then(|_| s.flush()).is_err() {
                    return;
                }
            }
        }
    }
}

fn cam(adapter: AdapterId, method: Method, address: String) -> Camera {
    Camera { method, address, accepted: vec![Risk::Plain], machine: "Prüfling".into(), ..Camera::new(adapter) }
}
fn pw(s: &str) -> Secret {
    Secret { password: s.into(), ..Default::default() }
}

/// Red at the top left, blue at the bottom right.
fn right_way_up(p: &Picture) {
    assert_eq!((p.w, p.h, p.rgba.len()), (160, 120, 160 * 120 * 4));
    let at = |x: usize, y: usize| &p.rgba[(y * 160 + x) * 4..][..4];
    let (a, b) = (at(40, 30), at(120, 90));
    assert!(a[0] > 180 && a[1] < 70 && a[2] < 70 && a[3] == 255, "top left {a:?}");
    assert!(b[2] > 180 && b[0] < 70 && b[1] < 70, "bottom right {b:?}");
}

fn hub() -> (Hub, Arc<Memory>) {
    let m = Arc::new(Memory::default());
    let w: Wake = Arc::new(|| {});
    (Hub::new(m.clone(), w), m)
}

fn wait(h: &Hub, id: &str, what: &str, secs: u64, ok: impl Fn(&Status) -> bool) -> Status {
    let t = Instant::now();
    loop {
        let s = h.status(id).unwrap();
        if ok(&s) {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(secs), "{what}: live {}, fault {:?}, seq {}", s.live, s.fault, s.seq);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Kill(std::process::Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Tries while the foreign server is still starting.
fn patient(c: &Camera) -> freo::machcam::stream::Report {
    let t = Instant::now();
    loop {
        match test_stream(c, &Secret::default(), &Cancel::default()) {
            Err(Fault::Unreachable(_)) if t.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(100)),
            r => return r.unwrap(),
        }
    }
}

// ---------------------------------------------------------------- foreign servers

#[test]
fn mjpeg_of_a_real_ffmpeg_server() {
    let Some(f) = decode::ffmpeg() else { return eprintln!("ffmpeg fehlt, Test übersprungen") };
    let port = free_port();
    let url = format!("http://127.0.0.1:{port}/cam");
    let args = ["-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=15", "-c:v", "mjpeg", "-f", "mpjpeg", "-content_type", "multipart/x-mixed-replace;boundary=ffmpeg", "-listen", "1", &url];
    let _k = Kill(decode::ffmpeg_command(&f).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
    let r = patient(&cam(AdapterId::Generic, Method::Mjpeg, url));
    assert_eq!((r.picture.w, r.picture.h), (320, 240));
    assert!(r.text.starts_with("MJPEG, 320 × 240"), "{}", r.text);
}

#[test]
fn snapshots_of_a_real_web_server() {
    let port = free_port();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/camera");
    let py = std::process::Command::new("python3").args(["-m", "http.server", &port.to_string(), "--bind", "127.0.0.1", "--directory", dir]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    let Ok(py) = py else { return eprintln!("python3 fehlt, Test übersprungen") };
    let _k = Kill(py);
    let r = patient(&cam(AdapterId::Generic, Method::Snapshot, format!("http://127.0.0.1:{port}/still.jpg")));
    right_way_up(&r.picture);
}

// ---------------------------------------------------------------- video

fn plays(rec: &'static [u8], name: &str) {
    if !cfg!(target_os = "macos") && decode::ffmpeg().is_none() {
        return eprintln!("ffmpeg fehlt, Test übersprungen");
    }
    let seen = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let (port, _) = serve(move |s, _| rtsp(s, rec, true, &s2));
    let mut c = cam(AdapterId::Generic, Method::Rtsp, format!("rtsp://127.0.0.1:{port}/live"));
    // without a sign-in it says so
    assert!(matches!(test_stream(&c, &Secret::default(), &Cancel::default()), Err(Fault::Auth(t)) if t.contains("verlangt")));
    c.user = "kamera".into();
    match test_stream(&c, &pw("falsch-falsch"), &Cancel::default()) {
        Err(Fault::Auth(t)) => assert!(t.contains("falsch") && !t.contains("falsch-falsch"), "{t}"),
        r => panic!("{r:?}"),
    }
    c.has_secret = true;
    let (mut h, store) = hub();
    store.set(&c.id, &pw(PW)).unwrap();
    h.sync(&[(&c, 0)], 4);
    let st = wait(&h, &c.id, name, 20, |s| s.seq > 20);
    assert_eq!((st.format, st.state()), (name, State::Connected));
    right_way_up(st.picture.as_ref().unwrap());
    let st = wait(&h, &c.id, "rate", 10, |s| s.rate > 0.0);
    assert!(st.bits > 0.0 && st.rtt.is_some());
    let asked = seen.lock().unwrap().clone();
    assert!(asked.ends_with(&["DESCRIBE", "SETUP", "PLAY"].map(String::from)), "{asked:?}");
}

#[test]
fn h264_over_rtsp_plays() {
    plays(include_bytes!("data/camera/h264.rtp"), "H.264");
}
#[test]
fn h265_over_rtsp_plays() {
    plays(include_bytes!("data/camera/h265.rtp"), "H.265");
}

/// The decoder of Windows and Linux, here with the same recordings.
#[test]
fn an_installed_ffmpeg_decodes_too() {
    use freo::machcam::decode::{Codec, Ffmpeg, Video};
    use freo::machcam::rtsp::Depacket;
    if decode::ffmpeg().is_none() {
        return eprintln!("ffmpeg fehlt, Test übersprungen");
    }
    for (codec, rec) in [(Codec::H264, &include_bytes!("data/camera/h264.rtp")[..]), (Codec::H265, &include_bytes!("data/camera/h265.rtp")[..])] {
        let (mut v, mut d) = (Ffmpeg::start(codec).unwrap(), Depacket::new(codec, 96));
        let mut at = rec.iter().position(|b| *b == 0).unwrap() + 1;
        let mut got = None;
        while at < rec.len() {
            let n = u16::from_be_bytes([rec[at + 2], rec[at + 3]]) as usize;
            if let Some(u) = d.push(&rec[at + 4..at + 4 + n]) {
                got = v.decode(&u, true).unwrap().or(got);
                std::thread::sleep(Duration::from_millis(60));
            }
            at += 4 + n;
        }
        right_way_up(&got.unwrap_or_else(|| panic!("{codec:?}: no picture")));
    }
}

// ---------------------------------------------------------------- makers

/// A stand-in for a Bambu Lab printer of the P1/A1 series after OpenBambuAPI video.md.
#[test]
fn bambu_pictures_need_certificate_and_code() {
    let (port, _) = serve(|s, _| {
        let mut s = tls(s);
        let mut h = [0u8; 80];
        if s.read_exact(&mut h).is_err() || h[..8] != [0x40, 0, 0, 0, 0, 0x30, 0, 0] || &h[16..21] != b"bblp\0" || &h[48..57] != b"12345678\0" {
            return;
        }
        loop {
            let mut p = (JPG.len() as u32).to_le_bytes().to_vec();
            p.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
            p.extend(JPG);
            if s.write_all(&p).and_then(|_| s.flush()).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    // the adapter always takes port 6000; the generic way to another port is the source itself
    use freo::machcam::adapters::{of, Source};
    let mut c = Camera { model: "P1S".into(), ..cam(AdapterId::Bambu, Method::Api, "127.0.0.1".into()) };
    let f = of(AdapterId::Bambu).find(&c, &pw("12345678"), &Cancel::default()).unwrap();
    assert!(matches!(&f.sources[..], [Source::BambuImage(u)] if u.port == 6000 && u.tls()));
    let Source::BambuImage(u) = &f.sources[0] else { unreachable!() };
    let src = Source::BambuImage(u.at("https", port, "/"));
    let try_it = |c: &Camera, code: &str| freo::machcam::stream::try_source(&src, c, &pw(code), &Cancel::default());
    // nobody vouches for the certificate: the user is asked once
    match try_it(&c, "12345678") {
        Err(Fault::Cert { sha256, changed: false }) => assert_eq!(sha256, cert_print()),
        r => panic!("{r:?}"),
    }
    c.cert = "00".repeat(32);
    assert!(matches!(try_it(&c, "12345678"), Err(Fault::Cert { changed: true, .. })));
    c.cert = cert_print();
    right_way_up(&try_it(&c, "12345678").unwrap());
    match try_it(&c, "99999999") {
        Err(Fault::Auth(t)) => assert!(t.contains("Zugangscode") && !t.contains("99999999"), "{t}"),
        r => panic!("{r:?}"),
    }
}

/// X1/H2/P2S: RTSPS with the same recording, certificate and sign-in as `bblp`.
#[test]
fn encrypted_rtsp_plays() {
    if !cfg!(target_os = "macos") && decode::ffmpeg().is_none() {
        return eprintln!("ffmpeg fehlt, Test übersprungen");
    }
    let (port, _) = serve(|s, _| rtsp(tls(s), include_bytes!("data/camera/h264.rtp"), false, &Mutex::new(vec![])));
    let mut c = cam(AdapterId::Generic, Method::Rtsp, format!("rtsps://127.0.0.1:{port}/streaming/live/1"));
    c.accepted.clear();
    assert!(matches!(test_stream(&c, &Secret::default(), &Cancel::default()), Err(Fault::Cert { changed: false, .. })));
    c.cert = cert_print();
    right_way_up(&test_stream(&c, &Secret::default(), &Cancel::default()).unwrap().picture);
}

/// Moonraker with `list` as its cameras, and the web server with /webcam/ at the same port.
fn klipper(list: String, webcam: bool) -> u16 {
    serve(move |s, _| {
        let mut r = BufReader::new(s);
        let q = request(&mut r);
        let path = q.split(' ').nth(1).unwrap_or("").to_string();
        let s = r.get_mut();
        match path.as_str() {
            "/server/info" => http(s, "200 OK", "application/json", br#"{"result":{"klippy_state":"ready","moonraker_version":"v0.9"}}"#),
            "/server/webcams/list" => http(s, "200 OK", "application/json", format!(r#"{{"result":{{"webcams":{list}}}}}"#).as_bytes()),
            "/webcam/?action=stream" if webcam => {
                mjpeg(s, 1000);
            }
            _ => http(s, "404 Not Found", "text/plain", b"nix"),
        }
    })
    .0
}

/// As in the firmware of the M1 Pro: an address only the printer itself can use.
const M1: &str = r#"[{"name":"m1pro_webcam","enabled":true,"service":"mjpegstreamer-adaptive","stream_url":"http://localhost:8080/webcam/?action=stream","snapshot_url":"","rotation":180}]"#;

#[test]
fn a_klipper_machine_names_its_camera() {
    let port = klipper(M1.into(), true);
    for a in [AdapterId::Moonraker, AdapterId::ArtilleryM1Pro] {
        let c = cam(a, Method::Api, format!("127.0.0.1:{port}"));
        assert!(test_machine(&c, &Secret::default(), &Cancel::default()).unwrap().contains("Klipper bereit"));
        let r = test_stream(&c, &Secret::default(), &Cancel::default()).unwrap();
        assert_eq!(r.cameras, ["m1pro_webcam"]);
        // mounted upside down, says the machine
        right_way_up(&r.picture.oriented(2, false, false));
    }
}

#[test]
fn a_reachable_machine_is_not_a_working_camera() {
    let port = klipper(M1.into(), false);
    let c = cam(AdapterId::ArtilleryM1Pro, Method::Api, format!("127.0.0.1:{port}"));
    test_machine(&c, &Secret::default(), &Cancel::default()).unwrap();
    match test_stream(&c, &Secret::default(), &Cancel::default()) {
        Err(f @ Fault::NoStream(_)) => assert!(f.state() == State::Unsupported && f.text().contains("USB-Kamera"), "{}", f.text()),
        r => panic!("{r:?}"),
    }
    let c = cam(AdapterId::Moonraker, Method::Api, format!("127.0.0.1:{}", klipper("[]".into(), false)));
    assert!(matches!(test_stream(&c, &Secret::default(), &Cancel::default()), Err(Fault::NoStream(t)) if t.contains("keine eingeschaltete Kamera")));
}

#[test]
fn a_camera_elsewhere_needs_consent() {
    let list = r#"[{"name":"a","service":"mjpegstreamer","stream_url":"http://kamera.example/x"}]"#;
    let mut c = cam(AdapterId::Moonraker, Method::Api, format!("127.0.0.1:{}", klipper(list.into(), false)));
    match test_stream(&c, &Secret::default(), &Cancel::default()) {
        Err(Fault::OtherHost(h)) => assert_eq!(h, "kamera.example"),
        r => panic!("{r:?}"),
    }
    // agreed to: now it is a source like any other
    c.other_host = "kamera.example".into();
    let f = freo::machcam::adapters::of(c.adapter).find(&c, &Secret::default(), &Cancel::default()).unwrap();
    assert_eq!(f.sources[0].shown(), "http://kamera.example/x");
}

#[test]
fn octoprint_gives_its_key_to_nobody_else() {
    let leaked = Arc::new(Mutex::new(String::new()));
    let l2 = leaked.clone();
    let (port, _) = serve(move |s, _| {
        let mut r = BufReader::new(s);
        let q = request(&mut r);
        let ok = q.lines().any(|l| l == format!("X-Api-Key: {PW}"));
        let s = r.get_mut();
        match q.split(' ').nth(1).unwrap_or("") {
            "/webcam/?action=stream" => {
                *l2.lock().unwrap() = q.clone();
                mjpeg(s, 1000);
            }
            _ if !ok => http(s, "403 Forbidden", "application/json", b"{}"),
            "/api/version" => http(s, "200 OK", "application/json", br#"{"text":"OctoPrint 1.11"}"#),
            _ => http(s, "200 OK", "application/json", br#"{"webcam":{"streamUrl":"/webcam/?action=stream","webcamEnabled":true}}"#),
        }
    });
    let c = cam(AdapterId::OctoPrint, Method::Api, format!("127.0.0.1:{port}"));
    assert!(matches!(test_machine(&c, &pw("falscher-key"), &Cancel::default()), Err(Fault::Auth(_))));
    assert!(test_machine(&c, &pw(PW), &Cancel::default()).unwrap().contains("OctoPrint 1.11"));
    right_way_up(&test_stream(&c, &pw(PW), &Cancel::default()).unwrap().picture);
    let q = leaked.lock().unwrap().clone();
    assert!(q.starts_with("GET /webcam/") && !q.contains(PW), "{q}");
}

// ---------------------------------------------------------------- consent and secrets

#[test]
fn nothing_is_contacted_before_consent() {
    let (port, count) = serve(|s, _| {
        mjpeg(s, 10);
    });
    let mut c = cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{port}/"));
    c.accepted.clear();
    assert_eq!(test_machine(&c, &Secret::default(), &Cancel::default()), Err(Fault::Consent(vec![Risk::Plain])));
    assert!(matches!(test_stream(&c, &Secret::default(), &Cancel::default()), Err(Fault::Consent(_))));
    let (mut h, _) = hub();
    h.sync(&[(&c, 0)], 1);
    let s = wait(&h, &c.id, "consent", 5, |s| s.fault.is_some());
    assert!(s.given_up() && s.state() == State::Misconfigured);
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn passwords_stay_out_of_messages_and_settings() {
    // a server that repeats what it was sent
    let (port, _) = serve(|s, _| {
        let mut r = BufReader::new(s);
        let q = request(&mut r);
        let path = q.split(' ').nth(1).unwrap_or("").to_string();
        http(r.get_mut(), "200 OK", &format!("text/plain; you={path}"), b"x");
    });
    let mut c = cam(AdapterId::Generic, Method::Mjpeg, String::new());
    let t = freo::machcam::url::split_secrets(&format!("http://kamera:{PW}@127.0.0.1:{port}/v?token=T0ken-77"));
    c.address = t.address;
    c.user = t.user.unwrap();
    let s = Secret { password: t.password.unwrap(), query: t.query.into_iter().collect() };
    let f = test_stream(&c, &s, &Cancel::default()).unwrap_err();
    let json = serde_json::to_string(&Config { cameras: vec![c], ..Default::default() }).unwrap();
    for t in [f.text(), format!("{f:?}"), json, format!("{s:?}")] {
        assert!(!t.contains(PW) && !t.contains("T0ken-77"), "{t}");
    }
}

// ---------------------------------------------------------------- hub

#[test]
fn a_dropped_stream_comes_back_and_a_dead_camera_disturbs_nobody() {
    let (port, count) = serve(|s, n| {
        mjpeg(s, if n == 0 { 3 } else { 1000 });
    });
    let good = cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{port}/"));
    let dead = cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{}/", free_port()));
    let (mut h, _) = hub();
    h.sync(&[(&good, 0), (&dead, 5)], 4);
    let s = wait(&h, &good.id, "drop", 5, |s| s.fault.is_some());
    assert!(!s.live && s.retry.is_some() && s.state() == State::Broken, "{:?}", s.fault);
    let s = wait(&h, &good.id, "back", 5, |s| s.live && s.seq > 10);
    assert_eq!((s.fault, count.load(Ordering::SeqCst)), (None, 2));
    let d = wait(&h, &dead.id, "dead", 5, |s| s.tries >= 2);
    // the pauses grow: the third try waits longer than the second
    assert!(d.state() == State::Unreachable && d.retry.unwrap() > Instant::now() + Duration::from_millis(1300), "{:?}", d.retry);
    // leaving hangs up at once
    let t = Instant::now();
    h.sync(&[], 4);
    assert_eq!(h.running(), 0);
    drop(h);
    assert!(t.elapsed() < Duration::from_millis(600));
}

#[test]
fn a_wrong_password_is_tried_once() {
    let (port, count) = serve(|s, _| {
        let mut r = BufReader::new(s);
        while !request(&mut r).is_empty() {
            let _ = write!(r.get_mut(), "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"c\", nonce=\"n\", qop=\"auth\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    });
    let c = Camera { user: "kamera".into(), has_secret: true, ..cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{port}/")) };
    let (mut h, store) = hub();
    store.set(&c.id, &pw(PW)).unwrap();
    h.sync(&[(&c, 0)], 1);
    let s = wait(&h, &c.id, "auth", 5, |s| s.fault.is_some());
    assert!(s.given_up() && matches!(s.fault, Some(Fault::Auth(_))), "{:?}", s.fault);
    let n = count.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1500));
    // one request without and one with the sign-in, then silence: repeating locks accounts
    assert_eq!((n, count.load(Ordering::SeqCst)), (2, 2));
}

#[test]
fn no_more_streams_than_allowed_and_only_the_wanted_rate() {
    let (port, count) = serve(|s, _| {
        mjpeg(s, 1000);
    });
    let all: Vec<Camera> = (0..5).map(|_| cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{port}/"))).collect();
    let (mut h, _) = hub();
    h.sync(&all.iter().map(|c| (c, 4)).collect::<Vec<_>>(), 2);
    assert_eq!(h.running(), 2);
    wait(&h, &all[1].id, "second", 5, |s| s.live);
    let s = wait(&h, &all[0].id, "rate", 6, |s| s.rate > 0.0);
    // the camera sends about 25 a second, four are shown
    assert!(s.rate > 8.0 && s.shown_rate < 6.0, "{} {}", s.rate, s.shown_rate);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert!(h.status(&all[4].id).is_none());
}

#[test]
fn a_silent_camera_can_be_left_at_once() {
    let (port, _) = serve(|s, _| {
        std::thread::sleep(Duration::from_secs(30));
        drop(s);
    });
    let c = cam(AdapterId::Generic, Method::Mjpeg, format!("http://127.0.0.1:{port}/"));
    let k = Cancel::default();
    let k2 = k.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        k2.stop();
    });
    let t = Instant::now();
    assert!(test_stream(&c, &Secret::default(), &k).is_err());
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn unusable_answers_say_what_to_do() {
    let (port, _) = serve(|s, _| {
        let mut r = BufReader::new(s);
        let q = request(&mut r);
        let kind = if q.starts_with("GET /page") { "text/html" } else { "video/mp4" };
        http(r.get_mut(), "200 OK", kind, b"<html>");
    });
    let try_it = |m, p: &str| test_stream(&cam(AdapterId::Generic, m, format!("{p}127.0.0.1:{port}/page")), &Secret::default(), &Cancel::default()).unwrap_err();
    assert!(matches!(try_it(Method::Mjpeg, "http://"), Fault::Codec(t) if t.contains("Webseite")));
    assert!(matches!(try_it(Method::Rtsp, "http://"), Fault::Config(_)));
    assert!(matches!(try_it(Method::Rtsp, "rtsp://"), Fault::Protocol(t) if t.contains("kein RTSP")));
    assert!(matches!(try_it(Method::WebRtc, "http://"), Fault::NoStream(t) if t.contains("go2rtc")));
    assert!(matches!(try_it(Method::Mjpeg, "ftp://"), Fault::Config(_)));
}

/// Writes to the real keychain, so only on request:
/// `cargo test --test machine_cameras -- --ignored keychain`
#[test]
#[ignore]
fn the_keychain_keeps_a_secret() {
    use freo::machcam::secret::Keychain;
    let id = "test-machine-cameras";
    let s = Secret { password: PW.into(), query: [("pwd".to_string(), "x".to_string())].into() };
    Keychain::default().set(id, &s).unwrap();
    // a new one has nothing in memory
    assert_eq!(Keychain::default().get(id).unwrap(), s);
    Keychain::default().delete(id).unwrap();
    assert!(Keychain::default().get(id).is_err());
}
