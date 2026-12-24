//! A participant's connection to the host. It runs on a thread of its own, comes back by itself
//! after an interruption and hands everything to the program through a channel.

use super::auth::{self, Method};
use super::entity::*;
use super::journal::{blobs_in, Blobs};
use super::proto::*;
use super::server::{binding, lock, read_frame, receive, send_file};
use bytes::Bytes;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tmpsc;

#[derive(Clone, Debug, PartialEq)]
pub enum Login {
    Password(String),
    Invite { id: String, secret: String },
    Return { user: Uid, token: String },
    Open,
}

/// Where to connect and as whom.
#[derive(Clone, Debug)]
pub struct Target {
    pub addrs: Vec<SocketAddr>,
    /// expected fingerprint of the host's certificate (all of it or its first half)
    pub print: Option<Vec<u8>>,
    pub session: Option<Uid>,
    pub login: Login,
    pub name: String,
    pub color: Option<[u8; 3]>,
    pub team: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Connecting,
    /// waits to be let in
    Waiting,
    Online,
    /// interrupted; tried again at this time
    Lost { since: Instant, next: Instant, tries: u32, why: String },
    /// refused; there is no point in trying again
    Refused(String),
    /// over
    Ended(String),
}

/// What the program gets to know.
#[derive(Debug)]
pub enum Ev {
    State(State),
    /// the host asks which session (several run there)
    Choose(Vec<Info>),
    Joined { info: Info, user: Uid, token: Option<String>, print: Vec<u8>, addr: SocketAddr, caps: Vec<String> },
    Down(Box<Down>),
    /// a large object arrived (or could not be fetched)
    Blob(String, Result<(), String>),
    /// a change could not even be sent
    Failed(Uid, String),
}

enum Cmd {
    Send(Box<Up>),
    /// changes: in order, after the large objects they contain
    Work(Box<Up>),
    Fetch(String),
    Retry,
    Goto { addrs: Vec<SocketAddr>, print: Vec<u8> },
    Stop,
}

type Waker = Arc<dyn Fn() + Send + Sync>;
/// Takes speech packets without a detour through the window.
pub type VoiceIn = Arc<Mutex<Option<Sender<Vec<u8>>>>>;

pub struct Client {
    tx: tmpsc::UnboundedSender<Cmd>,
    rx: Receiver<Ev>,
    pub blobs: Arc<Blobs>,
    conn: Arc<Mutex<Option<quinn::Connection>>>,
    pub voice_in: VoiceIn,
    /// presence the host has not got yet, sent at most fifteen times a second
    presence: Arc<Mutex<Option<Presence>>>,
    quit: Arc<Quit>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The program wants no more of this connection, whatever state it is in.
#[derive(Default)]
struct Quit {
    on: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Client {
    pub fn start(t: Target, blobs: Arc<Blobs>, wake: impl Fn() + Send + Sync + 'static) -> Result<Client, String> {
        let (tx, cmds) = tmpsc::unbounded_channel();
        let (out, rx) = std::sync::mpsc::channel();
        let conn: Arc<Mutex<Option<quinn::Connection>>> = Default::default();
        let voice_in: VoiceIn = Default::default();
        let presence: Arc<Mutex<Option<Presence>>> = Default::default();
        let quit: Arc<Quit> = Default::default();
        let net = Net { target: t, blobs: blobs.clone(), out, wake: Arc::new(wake), conn: conn.clone(), voice: voice_in.clone(), presence: presence.clone(), quit: quit.clone(), asked: Default::default() };
        let thread = std::thread::Builder::new()
            .name("collab-client".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt.block_on(net.run(cmds)),
                    Err(e) => net.tell(Ev::State(State::Refused(e.to_string()))),
                };
            })
            .map_err(|e| e.to_string())?;
        Ok(Client { tx, rx, blobs, conn, voice_in, presence, quit, thread: Some(thread) })
    }
    pub fn poll(&self) -> Option<Ev> {
        self.rx.try_recv().ok()
    }
    pub fn wait(&self, t: Duration) -> Option<Ev> {
        self.rx.recv_timeout(t).ok()
    }
    pub fn send(&self, m: Up) {
        let _ = self.tx.send(match m {
            Up::Txn(_) | Up::Undo { .. } | Up::Restore { .. } => Cmd::Work(Box::new(m)),
            m => Cmd::Send(Box::new(m)),
        });
    }
    pub fn presence(&self, p: Presence) {
        *lock(&self.presence) = Some(p);
    }
    pub fn fetch(&self, hash: &str) {
        let _ = self.tx.send(Cmd::Fetch(hash.into()));
    }
    /// Tries again now instead of waiting.
    pub fn retry(&self) {
        let _ = self.tx.send(Cmd::Retry);
    }
    pub fn goto(&self, addrs: Vec<SocketAddr>, print: Vec<u8>) {
        let _ = self.tx.send(Cmd::Goto { addrs, print });
    }
    /// One speech packet; dropped when there is no connection.
    pub fn speak(&self, b: Vec<u8>) {
        if let Some(c) = &*lock(&self.conn) {
            let _ = c.send_datagram(b.into());
        }
    }
    /// The connection itself, for the speech thread.
    pub fn line(&self) -> Arc<Mutex<Option<quinn::Connection>>> {
        self.conn.clone()
    }
    pub fn rtt(&self) -> Option<Duration> {
        lock(&self.conn).as_ref().map(|c| c.rtt())
    }
    /// For tests: the line breaks without a word.
    pub fn cut(&self) {
        if let Some(c) = &*lock(&self.conn) {
            c.close(99u32.into(), b"");
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        self.quit.on.store(true, Relaxed);
        self.quit.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Net {
    target: Target,
    blobs: Arc<Blobs>,
    out: Sender<Ev>,
    wake: Waker,
    conn: Arc<Mutex<Option<quinn::Connection>>>,
    voice: VoiceIn,
    presence: Arc<Mutex<Option<Presence>>>,
    quit: Arc<Quit>,
    asked: Arc<Mutex<HashSet<String>>>,
}

/// Accepts any certificate that signs the handshake, but remembers it: who the host is gets
/// decided by its fingerprint and by the login, which is bound to this connection.
#[derive(Debug)]
struct Remember {
    want: Option<Vec<u8>>,
    got: Arc<Mutex<Vec<u8>>>,
    p: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Remember {
    fn verify_server_cert(&self, cert: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let f = super::journal::sha(&[cert]).to_vec();
        if self.want.as_ref().is_some_and(|w| w.len() < 16 || !f.starts_with(w)) {
            return Err(rustls::Error::General(WRONG_HOST.into()));
        }
        *lock(&self.got) = f;
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("nur TLS 1.3".into()))
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.p.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.p.signature_verification_algorithms.supported_schemes()
    }
}

/// Reason of the short interruption while everybody goes to a new host.
pub const MOVED: &str = "Der Host hat gewechselt.";

const WRONG_HOST: &str = "Dieser Rechner ist nicht der erwartete Host: sein Zertifikat ist ein anderes.";

fn config(want: Option<Vec<u8>>, got: Arc<Mutex<Vec<u8>>>) -> Result<quinn::ClientConfig, String> {
    let p = super::proto::provider();
    let mut c = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Remember { want, got, p }))
        .with_no_client_auth();
    c.alpn_protocols = vec![ALPN.to_vec()];
    let mut c = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(c).map_err(|e| e.to_string())?));
    let mut t = quinn::TransportConfig::default();
    t.max_idle_timeout(Some(Duration::from_secs(12).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(3)));
    t.datagram_receive_buffer_size(Some(1 << 20));
    t.datagram_send_buffer_size(256 << 10);
    t.stream_receive_window((8u32 << 20).into());
    t.receive_window((32u32 << 20).into());
    c.transport_config(Arc::new(t));
    Ok(c)
}

/// Why a connection did not come about.
enum No {
    /// worth another try
    Later(String),
    Never(String),
    Choose(Vec<Info>),
}

fn later(e: impl std::fmt::Display) -> No {
    let t = e.to_string();
    if t.contains(WRONG_HOST) {
        No::Never(WRONG_HOST.into())
    } else {
        No::Later(t)
    }
}

/// How a connection ended.
enum End {
    Lost(String),
    Over(String),
    Moved(Vec<SocketAddr>, Vec<u8>),
    Stop,
}

async fn put(w: &mut quinn::SendStream, m: &impl serde::Serialize) -> Result<(), No> {
    w.write_all(&frame(m).map_err(No::Never)?).await.map_err(later)
}

async fn get(r: &mut quinn::RecvStream) -> Result<Welcome, No> {
    tokio::time::timeout(Duration::from_secs(30), read_frame(r, SMALL, UNPACKED)).await.map_err(|_| No::Later("Der Host antwortet nicht.".into()))?.map_err(later).map(|x| x.0)
}

async fn connect(ep: &quinn::Endpoint, addrs: &[SocketAddr], want: Option<Vec<u8>>) -> Result<(quinn::Connection, Vec<u8>, SocketAddr), No> {
    let mut last = No::Later("Keine Adresse angegeben.".into());
    for a in addrs {
        let got: Arc<Mutex<Vec<u8>>> = Default::default();
        let c = match ep.connect_with(config(want.clone(), got.clone()).map_err(No::Never)?, *a, "solidwork.local") {
            Ok(c) => c,
            Err(e) => {
                last = later(e);
                continue;
            }
        };
        match tokio::time::timeout(Duration::from_secs(6), c).await {
            Ok(Ok(c)) => {
                let p = lock(&got).clone();
                return Ok((c, p, *a));
            }
            Ok(Err(e)) => last = later(e),
            Err(_) => last = No::Later(format!("{a} ist nicht erreichbar. Vielleicht läuft die Sitzung nicht mehr, oder die Firewall dort lässt SolidWork nicht zu.")),
        }
        if matches!(last, No::Never(_)) {
            break;
        }
    }
    Err(last)
}

fn local_endpoint(to: &[SocketAddr]) -> Result<quinn::Endpoint, String> {
    let v6 = to.first().is_some_and(|a| a.is_ipv6());
    let bind: SocketAddr = if v6 { "[::]:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() };
    quinn::Endpoint::client(bind).map_err(|e| format!("Kein Netzwerk: {e}"))
}

/// The sessions a host at `addr` runs. Takes up to six seconds; not for the window's thread.
pub fn list(addr: SocketAddr) -> Result<Vec<Info>, String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ep = local_endpoint(&[addr])?;
        let f = async {
            let (c, _, _) = connect(&ep, &[addr], None).await?;
            let (mut w, mut r) = c.open_bi().await.map_err(later)?;
            put(&mut w, &Hello::List { proto: (PROTO_MIN, PROTO) }).await?;
            let a = get(&mut r).await?;
            c.close(0u32.into(), b"");
            match a {
                Welcome::Sessions(l) => Ok(l),
                Welcome::No(e) => Err(No::Never(e)),
                _ => Err(No::Never("Unerwartete Antwort.".into())),
            }
        };
        f.await.map_err(|e| match e {
            No::Later(e) | No::Never(e) => e,
            No::Choose(_) => String::new(),
        })
    })
}

impl Net {
    fn tell(&self, e: Ev) {
        let _ = self.out.send(e);
        (self.wake)();
    }

    async fn run(mut self, mut cmds: tmpsc::UnboundedReceiver<Cmd>) {
        let ep = match local_endpoint(&self.target.addrs) {
            Ok(e) => e,
            Err(e) => return self.tell(Ev::State(State::Refused(e))),
        };
        let mut tries = 0u32;
        let mut since = None;
        self.tell(Ev::State(State::Connecting));
        loop {
            let quit = self.quit.clone();
            let joined = tokio::select! {
                r = self.join(&ep) => r,
                // leaving does not wait for a host that does not answer
                _ = quit.wake.notified() => return,
            };
            let why = match joined {
                Ok((c, w, r)) => {
                    tries = 0;
                    since = None;
                    *lock(&self.conn) = Some(c.clone());
                    lock(&self.asked).clear();
                    let end = self.talk(&c, w, r, &mut cmds).await;
                    *lock(&self.conn) = None;
                    c.close(0u32.into(), b"");
                    // the goodbye may also end in the host closing first
                    let end = if quit.on.load(Relaxed) { End::Stop } else { end };
                    match end {
                        End::Stop => {
                            let _ = tokio::time::timeout(Duration::from_millis(500), ep.wait_idle()).await;
                            return;
                        }
                        End::Over(t) => return self.tell(Ev::State(State::Ended(t))),
                        End::Moved(a, p) => {
                            self.target.addrs = a;
                            self.target.print = Some(p);
                            MOVED.into()
                        }
                        End::Lost(e) => e,
                    }
                }
                Err(No::Never(e)) => return self.tell(Ev::State(State::Refused(e))),
                Err(No::Choose(l)) => return self.tell(Ev::Choose(l)),
                Err(No::Later(e)) => e,
            };
            if self.target.session.is_none() || !matches!(self.target.login, Login::Return { .. }) {
                // never been in: the person decides whether to try again
                return self.tell(Ev::State(State::Refused(why)));
            }
            tries += 1;
            // half a second, then twice as long each time up to half a minute, a little uneven so
            // that not everybody comes back at once
            let ms = (500u64 << (tries - 1).min(6)).min(30_000);
            let ms = ms + u64::from(random::<1>()[0]) * ms / 1024;
            let next = Instant::now() + Duration::from_millis(ms);
            let s = *since.get_or_insert_with(Instant::now);
            self.tell(Ev::State(State::Lost { since: s, next, tries, why }));
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(next.into()) => break,
                    c = cmds.recv() => match c {
                        None | Some(Cmd::Stop) => return,
                        Some(Cmd::Retry) => break,
                        Some(Cmd::Goto { addrs, print }) => {
                            self.target.addrs = addrs;
                            self.target.print = Some(print);
                            break;
                        }
                        // changes made meanwhile stay with the program and are sent by it later
                        Some(_) => {}
                    }
                }
            }
        }
    }

    async fn join(&mut self, ep: &quinn::Endpoint) -> Result<(quinn::Connection, quinn::SendStream, quinn::RecvStream), No> {
        let t = self.target.clone();
        let (c, print, addr) = connect(ep, &t.addrs, t.print.clone()).await?;
        let (mut w, mut r) = c.open_bi().await.map_err(later)?;
        w.set_priority(10).ok();
        put(&mut w, &Hello::Client { proto: (PROTO_MIN, PROTO), app: env!("CARGO_PKG_VERSION").into(), kernel: KERNEL, docs: DOCS, caps: CAPS.map(str::to_string).to_vec(), session: t.session.clone() }).await?;
        let (info, caps) = match get(&mut r).await? {
            Welcome::Session { info, caps, .. } => (info, caps),
            Welcome::Sessions(l) if l.is_empty() => return Err(No::Never("Dort läuft gerade keine Sitzung.".into())),
            Welcome::Sessions(l) => return Err(No::Choose(l)),
            // the session is gone for the moment (host restarting) or for good: the person sees it
            Welcome::No(e) if matches!(t.login, Login::Return { .. }) => return Err(No::Later(e)),
            Welcome::No(e) => return Err(No::Never(e)),
            _ => return Err(No::Never("Unerwartete Antwort.".into())),
        };
        let nonce = random::<18>().to_vec();
        let (method, id, secret) = match &t.login {
            Login::Password(p) => (Method::Password, String::new(), p.clone()),
            Login::Invite { id, secret } => (Method::Invite, id.clone(), secret.clone()),
            Login::Return { user, token } => (Method::Return, user.clone(), token.clone()),
            Login::Open => (Method::Open, String::new(), String::new()),
        };
        put(&mut w, &Hello::Login { method, id: id.clone(), nonce: nonce.clone() }).await?;
        if method != Method::Open {
            let ch = match get(&mut r).await? {
                Welcome::Challenge(c) => c,
                Welcome::No(e) => return Err(No::Never(e)),
                _ => return Err(No::Never("Unerwartete Antwort.".into())),
            };
            let bind = binding(&c).map_err(No::Never)?;
            let (p, want) = tokio::task::spawn_blocking(move || auth::prove(&id, &secret, &nonce, &ch, &bind)).await.map_err(later)?.map_err(No::Never)?;
            put(&mut w, &Hello::Proof(p)).await?;
            match get(&mut r).await? {
                Welcome::Proven(s) if s == want => {}
                Welcome::Proven(_) => return Err(No::Never(WRONG_HOST.into())),
                Welcome::No(e) => return Err(No::Never(e)),
                _ => return Err(No::Never("Unerwartete Antwort.".into())),
            }
        }
        if method != Method::Return {
            put(&mut w, &Hello::Join { name: t.name.clone(), color: t.color, team: t.team.clone() }).await?;
        }
        let (user, token, waiting) = match get(&mut r).await? {
            Welcome::In { user, token, waiting } => (user, token, waiting),
            Welcome::No(e) if method == Method::Return => return Err(No::Later(e)),
            Welcome::No(e) => return Err(No::Never(e)),
            _ => return Err(No::Never("Unerwartete Antwort.".into())),
        };
        if let Some(k) = &token {
            self.target.login = Login::Return { user: user.clone(), token: k.clone() };
        }
        self.target.session = Some(info.id.clone());
        self.target.print = Some(print.clone());
        // the address that worked first next time
        self.target.addrs.retain(|a| *a != addr);
        self.target.addrs.insert(0, addr);
        self.tell(Ev::Joined { info, user, token, print, addr, caps });
        self.tell(Ev::State(if waiting { State::Waiting } else { State::Online }));
        Ok((c, w, r))
    }

    async fn talk(&self, c: &quinn::Connection, mut w: quinn::SendStream, mut r: quinn::RecvStream, cmds: &mut tmpsc::UnboundedReceiver<Cmd>) -> End {
        let (out, mut frames) = tmpsc::unbounded_channel::<Bytes>();
        let (work, mut works) = tmpsc::unbounded_channel::<Box<Up>>();
        let writer = async move {
            while let Some(b) = frames.recv().await {
                if w.write_chunk(b).await.is_err() {
                    return;
                }
            }
        };
        let worker = {
            let out = out.clone();
            async move {
                while let Some(m) = works.recv().await {
                    let id = match &*m {
                        Up::Txn(t) => t.id.clone(),
                        Up::Undo { id, .. } | Up::Restore { id, .. } => id.clone(),
                        _ => String::new(),
                    };
                    let mut bad = None;
                    if let Up::Txn(t) = &*m {
                        let need: HashSet<String> = t.ops.iter().filter_map(|o| if let Op::Put { val, .. } = o { Some(blobs_in(val)) } else { None }).flatten().collect();
                        for h in need {
                            if let Err(e) = give(c, &self.blobs, &h).await {
                                bad = Some(e);
                            }
                        }
                    }
                    if c.close_reason().is_some() {
                        // stays with the program as pending and is sent again
                        return;
                    }
                    match (bad, frame(&*m)) {
                        (None, Ok(b)) => drop(out.send(b.into())),
                        (Some(e), _) | (_, Err(e)) => self.tell(Ev::Failed(id, e)),
                    }
                }
            }
        };
        let busy = Arc::new(tokio::sync::Semaphore::new(4));
        let want = |h: String| {
            if self.blobs.has(&h) || !lock(&self.asked).insert(h.clone()) {
                return;
            }
            let (c, blobs, ev, wake, busy, asked) = (c.clone(), self.blobs.clone(), self.out.clone(), self.wake.clone(), busy.clone(), self.asked.clone());
            tokio::spawn(async move {
                let Ok(_p) = busy.acquire_owned().await else { return };
                let r = take(&c, &blobs, &h).await;
                if r.is_err() {
                    lock(&asked).remove(&h);
                }
                if c.close_reason().is_none() {
                    let _ = ev.send(Ev::Blob(h, r));
                    wake();
                }
            });
        };
        let reader = async {
            loop {
                let m = match read_frame::<Down>(&mut r, LARGE, UNPACKED).await {
                    Ok((m, _)) => m,
                    Err(e) => {
                        let why = match c.close_reason() {
                            Some(quinn::ConnectionError::ApplicationClosed(a)) if !a.reason.is_empty() => String::from_utf8_lossy(&a.reason).into_owned(),
                            Some(quinn::ConnectionError::TimedOut) => "Der Host antwortet nicht mehr.".into(),
                            Some(e) => e.to_string(),
                            None => e,
                        };
                        return End::Lost(why);
                    }
                };
                match &m {
                    Down::State { ents, .. } => ents.iter().filter_map(|(_, e)| stub(&e.val)).for_each(&want),
                    Down::Commit(k) => k.changes.iter().filter_map(|x| x.new.as_ref().and_then(|v| stub(v))).for_each(&want),
                    Down::TakeOver { archive } => want(archive.clone()),
                    Down::Admitted => self.tell(Ev::State(State::Online)),
                    Down::Bye { text, again } => {
                        let (t, again) = (text.clone(), *again);
                        return if again { End::Lost(t) } else { End::Over(t) };
                    }
                    Down::Moved { addrs, print, .. } => {
                        let a: Vec<SocketAddr> = addrs.iter().filter_map(|a| a.parse().ok()).collect();
                        let p = print.clone();
                        self.tell(Ev::Down(Box::new(m)));
                        return End::Moved(a, p);
                    }
                    _ => {}
                }
                self.tell(Ev::Down(Box::new(m)));
            }
        };
        let datagrams = async {
            while let Ok(d) = c.read_datagram().await {
                match d.first() {
                    Some(&DG_VOICE) => {
                        if let Some(v) = &*lock(&self.voice) {
                            let _ = v.send(d.to_vec());
                        }
                    }
                    Some(&DG_PRESENCE) => {
                        if let Ok(p) = super::journal::unpack::<(u16, Presence)>(&d[1..]) {
                            self.tell(Ev::Down(Box::new(Down::Presence(vec![p]))));
                        }
                    }
                    _ => {}
                }
            }
            End::Lost("Verbindung unterbrochen.".into())
        };
        let pointers = async {
            let mut t = tokio::time::interval(Duration::from_millis(66));
            t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                t.tick().await;
                let Some(p) = lock(&self.presence).take() else { continue };
                let Ok(b) = super::journal::pack(&p) else { continue };
                if c.max_datagram_size().is_some_and(|m| b.len() < m) {
                    let _ = c.send_datagram([&[DG_PRESENCE][..], &b].concat().into());
                } else if let Ok(f) = frame(&Up::Presence(Box::new(p))) {
                    let _ = out.send(f.into());
                }
            }
        };
        let commands = async {
            while let Some(m) = cmds.recv().await {
                match m {
                    Cmd::Send(u) => match frame(&*u) {
                        Ok(b) => drop(out.send(b.into())),
                        Err(e) => self.tell(Ev::Failed(String::new(), e)),
                    },
                    Cmd::Work(u) => drop(work.send(u)),
                    Cmd::Fetch(h) => want(h),
                    Cmd::Retry => {}
                    Cmd::Goto { addrs, print } => return End::Moved(addrs, print),
                    Cmd::Stop => {
                        if let Ok(b) = frame(&Up::Bye) {
                            let _ = out.send(b.into());
                        }
                        // what was sent before still arrives
                        let _ = tokio::time::timeout(Duration::from_secs(1), c.closed()).await;
                        return End::Stop;
                    }
                }
            }
            End::Stop
        };
        tokio::select! {
            _ = writer => End::Lost("Verbindung unterbrochen.".into()),
            _ = worker => End::Lost("Verbindung unterbrochen.".into()),
            e = reader => e,
            e = datagrams => e,
            _ = pointers => End::Lost(String::new()),
            e = commands => e,
        }
    }
}

/// The large object a value stands for.
fn stub(v: &serde_json::Value) -> Option<String> {
    v.get("$blob").and_then(|h| h.as_str()).map(str::to_string)
}

/// Sends a large object unless the host has it.
async fn give(c: &quinn::Connection, blobs: &Blobs, hash: &str) -> Result<(), String> {
    let p = blobs.file(hash).ok_or("Eine Anlage fehlt auf diesem Rechner.")?;
    let packed = std::fs::metadata(&p).map_err(|e| e.to_string())?.len();
    let (mut w, mut r) = c.open_bi().await.map_err(|e| e.to_string())?;
    w.set_priority(-10).ok();
    let size = packed;
    w.write_all(&frame(&Blob::Put { hash: hash.into(), size, packed })?).await.map_err(|e| e.to_string())?;
    match read_frame::<Blob>(&mut r, SMALL, SMALL).await?.0 {
        Blob::Done => return Ok(()),
        Blob::At(n) => send_file(&mut w, &p, n).await?,
        Blob::No(e) => return Err(e),
        _ => return Err("Unerwartete Antwort.".into()),
    }
    let _ = w.finish();
    match read_frame::<Blob>(&mut r, SMALL, SMALL).await?.0 {
        Blob::Done => Ok(()),
        Blob::No(e) => Err(e),
        _ => Err("Unerwartete Antwort.".into()),
    }
}

/// Fetches a large object; what an interrupted transfer brought is kept and completed.
async fn take(c: &quinn::Connection, blobs: &Blobs, hash: &str) -> Result<(), String> {
    let p = blobs.part(hash, "");
    let have = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    let (mut w, mut r) = c.open_bi().await.map_err(|e| e.to_string())?;
    w.set_priority(-10).ok();
    w.write_all(&frame(&Blob::Get { hash: hash.into(), from: have })?).await.map_err(|e| e.to_string())?;
    let _ = w.finish();
    let packed = match read_frame::<Blob>(&mut r, SMALL, SMALL).await?.0 {
        Blob::Here { packed, size } if packed <= super::journal::MAX_BLOB && size <= super::journal::MAX_BLOB => packed,
        Blob::Here { .. } => return Err("Die Datei ist zu groß.".into()),
        Blob::No(e) => return Err(e),
        _ => return Err("Unerwartete Antwort.".into()),
    };
    if have > packed {
        let _ = std::fs::remove_file(&p);
        return Err("Die Daten werden neu geholt.".into());
    }
    receive(&mut r, &p, have, packed).await?;
    blobs.adopt(&p, hash)
}
