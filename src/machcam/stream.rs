//! Running cameras. The `Hub` keeps one worker thread per camera; the window only says which
//! should run and reads what they publish. A worker that fails or panics takes nothing with it.

use super::adapters::{self, Source};
use super::decode::{self, Video};
use super::http::{self, Login};
use super::mjpeg;
use super::net::{connect, io_fault, Cancel, Conn, Trust, STALL};
use super::secret::Store;
use super::{consent, rtsp, usb, Camera, Fault, Picture, Secret, State, Url};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Pauses before trying again. After the last one the camera waits for the user.
pub const PAUSES: [u64; 7] = [1, 2, 4, 8, 15, 30, 60];
/// Nobody asked for the camera for this long (window minimised or hidden): hang up until then.
const IDLE: Duration = Duration::from_secs(20);
/// Larger pictures are made smaller before they are shown; no window is that large.
const LARGEST: usize = 2560;
/// A stream that ran this long begins to count anew.
const STEADY: Duration = Duration::from_secs(20);

/// Called when there is something new to show.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

// ---------------------------------------------------------------- one open stream

/// What a stream gives.
enum Got {
    /// packed, to be decoded when it is due
    Still(Vec<u8>),
    Ready(Picture),
    /// nothing to show: skipped, or the decoder waits for more
    Nothing,
}

enum Open {
    Mjpeg(Box<mjpeg::Parts<http::Body>>),
    Snapshot { url: Url, login: Login, trust: Trust, every: Duration, last: Option<Instant>, first: Option<Vec<u8>> },
    Rtsp(Box<rtsp::Session>, Box<dyn Video>),
    Bambu(Conn, String),
    Usb(usb::Capture),
}

struct Stream {
    open: Open,
    cancel: Cancel,
    label: String,
    format: &'static str,
    rtt: Option<Duration>,
    bytes: u64,
}

impl Stream {
    fn open(src: &Source, cam: &Camera, login: &Login, cancel: &Cancel) -> Result<Stream, Fault> {
        let trust = adapters::trust(cam);
        let mut format = "MJPEG";
        let mut rtt = None;
        let open = match src {
            Source::Mjpeg(u) => {
                let mut a = http::get(u, login, &trust, cancel)?;
                rtt = Some(a.rtt);
                let kind = a.header("content-type").unwrap_or("").to_string();
                let who = u.authority();
                match mjpeg::boundary(&kind) {
                    Some(b) => Open::Mjpeg(Box::new(mjpeg::Parts::new(a.body, &b, &who))),
                    // a single picture where a stream was expected: then picture by picture
                    None if kind.starts_with("image/") => {
                        format = "Einzelbilder";
                        let first = a.read_all(mjpeg::MAX)?;
                        Open::Snapshot { url: u.clone(), login: login.clone(), trust, every: snapshot_every(cam), last: None, first: Some(first) }
                    }
                    None if kind.starts_with("text/html") => return Err(Fault::Codec(format!("{} ist eine Webseite, kein Kamerabild. Gebraucht wird die Adresse des Bildes selbst (im Browser: Rechtsklick auf das Bild ▸ Bildadresse kopieren).", u.shown()))),
                    None => return Err(Fault::Codec(format!("{} liefert „{}“ statt eines MJPEG-Streams.", u.shown(), if kind.is_empty() { "unbekannte Daten" } else { &kind }))),
                }
            }
            Source::Snapshot(u) => {
                format = "Einzelbilder";
                Open::Snapshot { url: u.clone(), login: login.clone(), trust, every: snapshot_every(cam), last: None, first: None }
            }
            Source::Rtsp(u) => {
                let mut s = rtsp::Session::open(u, login, &trust, cancel)?;
                rtt = Some(s.rtt);
                format = s.codec.name();
                let mut v = decode::video(s.codec)?;
                let p = std::mem::take(&mut s.params);
                if !p.is_empty() {
                    v.decode(&p, false)?;
                }
                Open::Rtsp(Box::new(s), v)
            }
            Source::BambuImage(u) => {
                let (mut c, t) = connect(u, &trust, cancel)?;
                rtt = Some(t);
                let who = u.authority();
                c.write_all(&adapters::bambu_hello(&login.secret.password)).and_then(|_| c.flush()).map_err(|e| io_fault(&e, &who))?;
                format = "JPEG";
                Open::Bambu(c, who)
            }
            Source::Usb(id) => {
                format = "USB";
                Open::Usb(usb::open(id, cam.width, cam.height, cam.rate, cancel)?)
            }
        };
        Ok(Stream { open, cancel: cancel.clone(), label: src.shown(), format, rtt, bytes: 0 })
    }

    fn next(&mut self, want: bool) -> Result<Got, Fault> {
        match &mut self.open {
            Open::Mjpeg(p) => {
                let b = p.next()?;
                self.bytes += b.len() as u64;
                Ok(Got::Still(b))
            }
            Open::Snapshot { url, login, trust, every, last, first } => {
                if let Some(b) = first.take() {
                    *last = Some(Instant::now());
                    self.bytes += b.len() as u64;
                    return Ok(Got::Still(b));
                }
                if let Some(t) = last {
                    if self.cancel.wait(every.saturating_sub(t.elapsed())) {
                        return Err(Fault::Cancelled);
                    }
                }
                *last = Some(Instant::now());
                let mut a = http::get(url, login, trust, &self.cancel)?;
                self.rtt = Some(a.rtt);
                let b = a.read_all(mjpeg::MAX)?;
                self.bytes += b.len() as u64;
                Ok(Got::Still(b))
            }
            Open::Rtsp(s, v) => {
                let u = s.next()?;
                self.bytes = s.bytes;
                Ok(v.decode(&u, want)?.map_or(Got::Nothing, Got::Ready))
            }
            Open::Bambu(c, who) => {
                let mut h = [0u8; 16];
                c.read_exact(&mut h).map_err(|e| match e.kind() {
                    // the printer gives no reason; before the first picture it is the code
                    std::io::ErrorKind::UnexpectedEof if self.bytes == 0 => Fault::Auth(format!("{who} hat die Verbindung nach der Anmeldung beendet. Meist ist der Zugangscode falsch oder abgelaufen.")),
                    _ => io_fault(&e, who),
                })?;
                let n = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
                if n < 4 || n > mjpeg::MAX {
                    return Err(Fault::Protocol(format!("{who} sendet ein unbekanntes Format. Für dieses Modell vielleicht RTSPS (Port 322) wählen.")));
                }
                let mut b = vec![0; n];
                c.read_exact(&mut b).map_err(|e| io_fault(&e, who))?;
                self.bytes += n as u64 + 16;
                Ok(Got::Still(b))
            }
            Open::Usb(c) => Ok(c.next(want, &self.cancel)?.map_or(Got::Nothing, Got::Ready)),
        }
    }
}

fn snapshot_every(cam: &Camera) -> Duration {
    // two a second unless fewer are wanted: every one is a request to a small computer
    Duration::from_millis(1000 / cam.max_fps.clamp(1, 2) as u64).max(Duration::from_millis(if cam.max_fps == 1 { 1000 } else { 500 }))
}

/// First `a` (as the machine says), then `b` (as the user wants it) as one step.
fn both(a: (u8, bool, bool), b: (u8, bool, bool)) -> (u8, bool, bool) {
    // mirroring after a quarter turn is mirroring the other way before it
    let (h, v) = if a.0 % 2 == 1 { (b.2, b.1) } else { (b.1, b.2) };
    ((a.0 + b.0) % 4, a.1 ^ h, a.2 ^ v)
}

fn first_picture(st: &mut Stream, cancel: &Cancel) -> Result<Picture, Fault> {
    let t = Instant::now();
    loop {
        match st.next(true)? {
            Got::Still(b) => return decode::still(&b),
            Got::Ready(p) => return Ok(p),
            Got::Nothing => {}
        }
        cancel.check()?;
        if t.elapsed() > STALL + Duration::from_secs(8) {
            return Err(Fault::Codec("Das Video kommt an, ergibt aber kein Bild. In der Kamera einen kürzeren Abstand der Schlüsselbilder (höchstens 5 Sekunden) einstellen.".into()));
        }
    }
}

/// A stream that has given its first picture.
struct Running {
    stream: Stream,
    first: Picture,
    turn: u8,
    flip_h: bool,
    flip_v: bool,
    cameras: Vec<String>,
}

/// Tries the sources of a camera until one gives a picture.
fn begin(cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Running, Fault> {
    let a = adapters::of(cam.adapter);
    a.check(cam, secret)?;
    consent(cam, secret)?;
    let found = a.find(cam, secret, cancel)?;
    let login = a.login(cam, secret);
    let mut fault: Option<Fault> = None;
    let many = found.sources.len() > 1;
    for s in &found.sources {
        cancel.check()?;
        let r = Stream::open(s, cam, &login, cancel).and_then(|mut st| first_picture(&mut st, cancel).map(|p| (st, p)));
        match r {
            Ok((stream, first)) => {
                let (turn, flip_h, flip_v) = both((found.turn, found.flip_h, found.flip_v), (cam.turn, cam.flip_h, cam.flip_v));
                return Ok(Running { stream, first, turn, flip_h, flip_v, cameras: found.cameras });
            }
            Err(Fault::Cancelled) => return Err(Fault::Cancelled),
            // what the user can settle is worth more than "not reachable" at another port
            Err(f) if fault.as_ref().is_none_or(|o| !o.permanent() && f.permanent()) => fault = Some(f),
            Err(_) => {}
        }
    }
    let f = fault.unwrap_or_else(|| Fault::NoStream("Die Maschine nennt keine Kamera.".into()));
    Err(match (a.advice(cam), &f) {
        (Some(t), Fault::Unreachable(e) | Fault::Timeout(e) | Fault::Protocol(e) | Fault::Lost(e)) if many || cam.adapter != super::AdapterId::Generic => {
            // the machine was asked and answered: only its camera is closed
            if matches!(cam.adapter, super::AdapterId::Moonraker | super::AdapterId::ArtilleryM1Pro | super::AdapterId::OctoPrint) {
                Fault::NoStream(format!("Die Maschine antwortet, aber ihr Kamerabild nicht. {e} {t}"))
            } else {
                match f {
                    Fault::Timeout(_) => Fault::Timeout(format!("{e} {t}")),
                    _ => Fault::Unreachable(format!("{e} {t}")),
                }
            }
        }
        (Some(t), Fault::Auth(e)) => Fault::Auth(format!("{e} {t}")),
        _ => f,
    })
}

// ---------------------------------------------------------------- tests for the setup

/// Is the machine there? Independent of the picture.
pub fn test_machine(cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault> {
    let a = adapters::of(cam.adapter);
    a.check(cam, secret).and_then(|_| consent(cam, secret)).and_then(|_| a.test_machine(cam, secret, cancel)).map_err(|f| f.scrub(secret))
}

/// The first picture of one source, without asking the adapter where it is.
pub fn try_source(src: &Source, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Picture, Fault> {
    let login = adapters::of(cam.adapter).login(cam, secret);
    Stream::open(src, cam, &login, cancel).and_then(|mut s| first_picture(&mut s, cancel)).map_err(|f| f.scrub(secret))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub picture: Picture,
    /// "MJPEG, 640 × 480, 15 Bilder/s"
    pub text: String,
    /// names of the cameras of the machine, when it told them
    pub cameras: Vec<String>,
}

/// Does a picture arrive? Looks for two seconds to measure the rate.
pub fn test_stream(cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Report, Fault> {
    let go = || -> Result<Report, Fault> {
        let mut r = begin(cam, secret, cancel)?;
        let t = Instant::now();
        let mut n = 0;
        while t.elapsed() < Duration::from_secs(2) {
            match r.stream.next(false) {
                Ok(_) => n += 1,
                Err(Fault::Cancelled) => return Err(Fault::Cancelled),
                Err(_) => break,
            }
        }
        let rate = n as f32 / t.elapsed().as_secs_f32().max(0.1);
        let p = r.first.oriented(r.turn, r.flip_h, r.flip_v);
        Ok(Report { text: format!("{}, {} × {}, {} von {}", r.stream.format, p.w, p.h, rate_text(rate), r.stream.label), picture: p, cameras: r.cameras })
    };
    go().map_err(|f| f.scrub(secret))
}

/// "15 Bilder/s", "0,5 Bilder/s"
pub fn rate_text(r: f32) -> String {
    if r >= 5.0 {
        format!("{r:.0} Bilder/s")
    } else {
        format!("{r:.1} Bilder/s").replace('.', ",")
    }
}

// ---------------------------------------------------------------- worker

/// What a worker publishes.
#[derive(Clone, Default)]
pub struct Status {
    pub live: bool,
    pub fault: Option<Fault>,
    /// trying again then; None with a fault: waits for the user
    pub retry: Option<Instant>,
    pub tries: usize,
    pub picture: Option<Arc<Picture>>,
    /// counts pictures
    pub seq: u64,
    pub shown_at: Option<Instant>,
    pub format: &'static str,
    pub label: String,
    pub size: (usize, usize),
    /// pictures a second as sent by the camera, and as shown
    pub rate: f32,
    pub shown_rate: f32,
    /// bits a second
    pub bits: f32,
    /// one trip to the camera and back
    pub rtt: Option<Duration>,
    /// from the arrival of a picture until it is ready to show
    pub work: Duration,
    /// share of a processor core
    pub load: f32,
}

impl Status {
    pub fn state(&self) -> State {
        match (&self.fault, self.live) {
            (_, true) => State::Connected,
            (Some(_), _) if self.retry.is_none() && self.fault.as_ref() == Some(&Fault::Cancelled) => State::Off,
            (Some(f), _) => f.state(),
            (None, false) => State::Connecting,
        }
    }
    /// Gave up until the user does something.
    pub fn given_up(&self) -> bool {
        self.fault.is_some() && self.retry.is_none() && !self.live
    }
}

struct Worker {
    cam: Camera,
    cancel: Cancel,
    status: Arc<Mutex<Status>>,
    /// highest rate to show, set by the window (0 = all)
    limit: Arc<AtomicU32>,
    /// when `sync` last wanted it
    seen: Arc<Mutex<Instant>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn set(status: &Mutex<Status>, wake: &Wake, f: impl FnOnce(&mut Status)) {
    f(&mut status.lock().unwrap_or_else(|e| e.into_inner()));
    wake();
}

fn idle(seen: &Mutex<Instant>) -> bool {
    seen.lock().unwrap_or_else(|e| e.into_inner()).elapsed() > IDLE
}

fn work(cam: &Camera, store: &dyn Store, cancel: &Cancel, status: &Mutex<Status>, limit: &AtomicU32, seen: &Mutex<Instant>, wake: &Wake) {
    let secret = if cam.has_secret {
        match store.get(&cam.id) {
            Ok(s) => s,
            Err(e) => {
                let f = Fault::Denied(format!("Das Passwort dieser Kamera ist im Schlüsselbund nicht lesbar ({e}). Kamera bearbeiten und das Passwort neu eintragen."));
                return set(status, wake, |s| s.fault = Some(f));
            }
        }
    } else {
        Secret::default()
    };
    let mut tries = 0;
    while !cancel.stopped() {
        set(status, wake, |s| (s.retry, s.live) = (None, false));
        while idle(seen) {
            if cancel.wait(Duration::from_millis(250)) {
                return;
            }
        }
        let t = Instant::now();
        let mut steady = false;
        let fault = match begin(cam, &secret, cancel) {
            Ok(r) => {
                let Some(f) = play(r, cancel, status, limit, seen, wake) else { continue };
                steady = t.elapsed() > STEADY;
                f
            }
            Err(f) => f,
        }
        .scrub(&secret);
        if cancel.stopped() || fault == Fault::Cancelled {
            return;
        }
        if steady {
            tries = 0;
        }
        let pause = PAUSES.get(tries).filter(|_| !fault.permanent()).map(|s| Duration::from_secs(*s));
        tries += 1;
        set(status, wake, |s| {
            (s.live, s.fault, s.tries) = (false, Some(fault), tries);
            s.retry = pause.map(|p| Instant::now() + p);
        });
        match pause {
            Some(p) if !cancel.wait(p) => {}
            _ => return,
        }
    }
}

/// Shows a running stream until it ends; why it did, or None when nobody looks any more.
fn play(r: Running, cancel: &Cancel, status: &Mutex<Status>, limit: &AtomicU32, seen: &Mutex<Instant>, wake: &Wake) -> Option<Fault> {
    let Running { mut stream, first, turn, flip_h, flip_v, .. } = r;
    let publish = |p: Picture, st: &Stream, took: Duration| {
        let size = if turn % 2 == 1 { (p.h, p.w) } else { (p.w, p.h) };
        let p = p.shrunk(LARGEST).oriented(turn, flip_h, flip_v);
        set(status, wake, |s| {
            (s.live, s.fault, s.retry) = (true, None, None);
            s.size = size;
            s.picture = Some(Arc::new(p));
            s.seq += 1;
            s.shown_at = Some(Instant::now());
            (s.format, s.rtt) = (st.format, st.rtt);
            if s.label != st.label {
                s.label = st.label.clone();
            }
            s.work = took;
        });
    };
    publish(first, &stream, Duration::ZERO);
    let mut due = Instant::now();
    let (mut since, mut bytes, mut came, mut shown, mut busy) = (Instant::now(), stream.bytes, 0u32, 0u32, Duration::ZERO);
    loop {
        if cancel.stopped() {
            return Some(Fault::Cancelled);
        }
        if idle(seen) {
            return None;
        }
        let want = Instant::now() >= due;
        let got = match stream.next(want) {
            Ok(g) => g,
            Err(f) => return Some(f),
        };
        let t = Instant::now();
        came += 1;
        let p = match got {
            // packed pictures that are not due are never unpacked: that is most of the work
            Got::Still(b) if Instant::now() >= due => match decode::still(&b) {
                Ok(p) => Some(p),
                // one damaged picture is no reason to hang up
                Err(Fault::Protocol(_)) => None,
                Err(f) => return Some(f),
            },
            Got::Ready(p) => Some(p),
            _ => None,
        };
        if let Some(p) = p {
            let took = t.elapsed();
            publish(p, &stream, took);
            shown += 1;
            busy += took;
            let n = limit.load(Ordering::Relaxed);
            let every = if n > 0 { Duration::from_secs_f32(0.92 / n as f32) } else { Duration::ZERO };
            // leaves the processor a third of the time, and drops pictures instead of falling behind
            due = t + every.max(took + took / 2);
        }
        let e = since.elapsed();
        if e > Duration::from_secs(2) {
            let s = e.as_secs_f32();
            let b = (stream.bytes - bytes) as f32 * 8.0 / s;
            let (r, q, l) = (came as f32 / s, shown as f32 / s, busy.as_secs_f32() / s);
            set(status, wake, |s| (s.rate, s.shown_rate, s.bits, s.load) = (r, q, b, l));
            (since, bytes, came, shown, busy) = (Instant::now(), stream.bytes, 0, 0, Duration::ZERO);
        }
    }
}

// ---------------------------------------------------------------- hub

pub struct Hub {
    run: HashMap<String, Worker>,
    store: Arc<dyn Store>,
    wake: Wake,
}

impl Hub {
    pub fn new(store: Arc<dyn Store>, wake: Wake) -> Hub {
        Hub { run: HashMap::new(), store, wake }
    }
    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }
    pub fn set_wake(&mut self, w: Wake) {
        self.wake = w;
    }

    /// Starts and stops workers so that exactly the wanted ones run, at most `max`. Each comes
    /// with the rate to show. Those that gave up stay as they are until `again`.
    pub fn sync(&mut self, wanted: &[(&Camera, u32)], max: usize) {
        let wanted = &wanted[..wanted.len().min(max)];
        let gone: Vec<String> = self.run.iter().filter(|(id, w)| !wanted.iter().any(|(c, _)| c.id == **id && **c == w.cam)).map(|(id, _)| id.clone()).collect();
        for id in gone {
            self.stop(&id);
        }
        for (cam, fps) in wanted {
            let w = self.run.entry(cam.id.clone()).or_insert_with(|| start(cam, &self.store, &self.wake));
            let own = cam.max_fps;
            *w.seen.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            w.limit.store(if own > 0 && *fps > 0 { own.min(*fps) } else { own.max(*fps) }, Ordering::Relaxed);
        }
    }

    pub fn status(&self, id: &str) -> Option<Status> {
        self.run.get(id).map(|w| w.status.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
    pub fn running(&self) -> usize {
        self.run.len()
    }

    /// Hangs up; the thread ends by itself within moments.
    pub fn stop(&mut self, id: &str) {
        if let Some(w) = self.run.remove(id) {
            w.cancel.stop();
        }
    }

    /// A new attempt at once, with the pauses starting over.
    pub fn again(&mut self, id: &str) {
        self.stop(id);
    }
}

impl Drop for Hub {
    /// SolidWork ends: hang up everywhere and give the workers a moment to do it properly.
    fn drop(&mut self) {
        for w in self.run.values() {
            w.cancel.stop();
        }
        let end = Instant::now() + Duration::from_millis(400);
        for (_, mut w) in self.run.drain() {
            if let Some(t) = w.thread.take() {
                while !t.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
}

fn start(cam: &Camera, store: &Arc<dyn Store>, wake: &Wake) -> Worker {
    let (cancel, status, limit) = (Cancel::default(), Arc::new(Mutex::new(Status::default())), Arc::new(AtomicU32::new(0)));
    let seen = Arc::new(Mutex::new(Instant::now()));
    let (c, k, st, l, z, s, w) = (cam.clone(), cancel.clone(), status.clone(), limit.clone(), seen.clone(), store.clone(), wake.clone());
    let thread = std::thread::Builder::new()
        .name("kamera".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&c, &*s, &k, &st, &l, &z, &w)));
            if r.is_err() {
                set(&st, &w, |s| (s.live, s.retry, s.fault) = (false, None, Some(Fault::Protocol("Interner Fehler bei dieser Kamera. „Neu verbinden“ versucht es noch einmal.".into()))));
            }
        })
        .ok();
    if thread.is_none() {
        set(&status, wake, |s| s.fault = Some(Fault::Denied("Das System startet keinen weiteren Hintergrundvorgang.".into())));
    }
    Worker { cam: cam.clone(), cancel, status, limit, seen, thread }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_orientations_make_one() {
        let p = Picture { w: 3, h: 2, rgba: (0..24).collect() };
        for a in 0..16u8 {
            for b in 0..16u8 {
                let split = |k: u8| (k & 3, k & 4 != 0, k & 8 != 0);
                let (x, y, z) = (split(a), split(b), both(split(a), split(b)));
                let twice = p.clone().oriented(x.0, x.1, x.2).oriented(y.0, y.1, y.2);
                assert_eq!(twice, p.clone().oriented(z.0, z.1, z.2), "{x:?} {y:?}");
            }
        }
    }

    #[test]
    fn rates_read_well() {
        assert_eq!((rate_text(14.96).as_str(), rate_text(0.52).as_str()), ("15 Bilder/s", "0,5 Bilder/s"));
    }
}
