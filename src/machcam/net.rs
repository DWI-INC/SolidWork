//! Connections to cameras: TCP with a way to stop them from outside, and TLS that trusts the
//! system's authorities or one certificate the user agreed to.

use super::{Fault, Url};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const CONNECT: Duration = Duration::from_secs(5);
/// A stream that is silent for this long is taken for dead.
pub const STALL: Duration = Duration::from_secs(12);

#[derive(Default)]
struct Stop {
    on: bool,
    sock: Option<TcpStream>,
}

/// Stops a worker: wakes its waits and closes its socket, so a blocked read returns at once.
#[derive(Clone, Default)]
pub struct Cancel(Arc<(Mutex<Stop>, Condvar)>);

impl Cancel {
    pub fn stop(&self) {
        let mut g = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        g.on = true;
        if let Some(s) = g.sock.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.0 .1.notify_all();
    }
    pub fn stopped(&self) -> bool {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner()).on
    }
    /// Waits; true when it was stopped meanwhile.
    pub fn wait(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        let mut g = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        while !g.on {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            g = self.0 .1.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }
    pub fn check(&self) -> Result<(), Fault> {
        if self.stopped() {
            Err(Fault::Cancelled)
        } else {
            Ok(())
        }
    }
    fn hold(&self, s: &TcpStream) -> Result<(), Fault> {
        let mut g = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        if g.on {
            return Err(Fault::Cancelled);
        }
        g.sock = s.try_clone().ok();
        Ok(())
    }
}

/// Which certificates are good: those of a known authority, and the pinned one.
#[derive(Clone, Default)]
pub struct Trust {
    /// SHA-256 in hex, "" = none agreed to
    pub pin: String,
}

#[derive(Debug)]
struct Verifier {
    roots: Option<Arc<rustls::client::WebPkiServerVerifier>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    pin: String,
    seen: Mutex<Option<String>>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, chain: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let print: String = ring::digest::digest(&ring::digest::SHA256, cert).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if !self.pin.is_empty() && print.eq_ignore_ascii_case(&self.pin) {
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(r) = &self.roots {
            if let Ok(v) = r.verify_server_cert(cert, chain, name, ocsp, now) {
                return Ok(v);
            }
        }
        if let Ok(mut s) = self.seen.lock() {
            *s = Some(print);
        }
        Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer))
    }
    // the handshake is signed with the certificate's key: a copied certificate alone is no use
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    static P: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    P.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())).clone()
}

fn roots() -> Option<Arc<rustls::client::WebPkiServerVerifier>> {
    static R: OnceLock<Option<Arc<rustls::client::WebPkiServerVerifier>>> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = rustls::RootCertStore::empty();
        for c in rustls_native_certs::load_native_certs().certs {
            let _ = r.add(c);
        }
        rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(r), provider()).build().ok()
    })
    .clone()
}

/// A plain or TLS connection.
pub enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(b),
            Conn::Tls(s) => match s.read(b) {
                // closed without close_notify, as small devices do
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(0),
                r => r,
            },
        }
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(b),
            Conn::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

/// An error of a running connection in words.
pub fn io_fault(e: &std::io::Error, who: &str) -> Fault {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Fault::Timeout(format!("{who} antwortet seit {} Sekunden nicht mehr.", STALL.as_secs())),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe | ErrorKind::NotConnected => Fault::Lost(format!("{who} hat die Verbindung beendet.")),
        _ => Fault::Lost(format!("Verbindung zu {who} gestört: {e}")),
    }
}

/// Connects; also gives the time the connection took to set up (one trip there and back).
pub fn connect(url: &Url, trust: &Trust, cancel: &Cancel) -> Result<(Conn, Duration), Fault> {
    cancel.check()?;
    let who = url.authority();
    let addrs: Vec<_> = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|_| Fault::Unreachable(format!("Der Rechnername „{}“ ist im Netzwerk nicht bekannt. Adresse prüfen oder die IP-Adresse eintragen.", url.host)))?
        .collect();
    let mut last = Fault::Unreachable(format!("„{}“ hat keine Netzwerkadresse.", url.host));
    let mut got = None;
    for a in addrs.iter().take(4) {
        cancel.check()?;
        let t = Instant::now();
        match TcpStream::connect_timeout(a, CONNECT) {
            Ok(s) => {
                got = Some((s, t.elapsed()));
                break;
            }
            Err(e) => {
                last = match e.kind() {
                    ErrorKind::ConnectionRefused => Fault::Unreachable(format!("{} ist erreichbar, aber auf Port {} antwortet kein Dienst.", url.host, url.port)),
                    ErrorKind::TimedOut | ErrorKind::WouldBlock => Fault::Timeout(format!("Keine Antwort von {who} innerhalb von {} Sekunden. Ist das Gerät eingeschaltet und im selben Netzwerk?", CONNECT.as_secs())),
                    ErrorKind::PermissionDenied => Fault::Denied(format!("Das System lässt keine Verbindung zu {who} zu. Unter macOS: Systemeinstellungen ▸ Datenschutz & Sicherheit ▸ Lokales Netzwerk ▸ SolidWork.")),
                    _ => Fault::Unreachable(format!("{who} ist nicht erreichbar ({e}).")),
                }
            }
        }
    }
    let Some((sock, rtt)) = got else { return Err(last) };
    sock.set_nodelay(true).ok();
    sock.set_read_timeout(Some(STALL)).ok();
    sock.set_write_timeout(Some(STALL)).ok();
    cancel.hold(&sock)?;
    if !url.tls() {
        return Ok((Conn::Plain(sock), rtt));
    }
    let ver = Arc::new(Verifier { roots: roots(), provider: provider(), pin: trust.pin.clone(), seen: Mutex::new(None) });
    let cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| Fault::Protocol(format!("TLS: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(ver.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(url.host.clone()).map_err(|_| Fault::Config(format!("„{}“ ist kein gültiger Rechnername.", url.host)))?;
    let conn = rustls::ClientConnection::new(Arc::new(cfg), name).map_err(|e| Fault::Protocol(format!("TLS: {e}")))?;
    let mut s = rustls::StreamOwned::new(conn, sock);
    while s.conn.is_handshaking() {
        if let Err(e) = s.conn.complete_io(&mut s.sock) {
            cancel.check()?;
            if let Some(sha256) = ver.seen.lock().ok().and_then(|mut g| g.take()) {
                return Err(Fault::Cert { sha256, changed: !trust.pin.is_empty() });
            }
            return Err(match e.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut => Fault::Timeout(format!("{who} beantwortet den Aufbau der verschlüsselten Verbindung nicht.")),
                ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => Fault::Unreachable(format!("{who} schließt die Verbindung sofort. Der Dienst ist am Gerät wahrscheinlich ausgeschaltet.")),
                _ => Fault::Protocol(format!("Verschlüsselte Verbindung zu {who} nicht möglich: {e}")),
            });
        }
    }
    Ok((Conn::Tls(Box::new(s)), rtt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_ends_waits_and_blocked_reads() {
        let c = Cancel::default();
        assert!(!c.wait(Duration::from_millis(5)));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let u = Url::parse(&format!("http://{}", l.local_addr().unwrap()), "http").unwrap();
        let (mut conn, _) = connect(&u, &Trust::default(), &c).unwrap();
        let c2 = c.clone();
        let t = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            c2.stop();
        });
        let _ = conn.read(&mut [0; 4]);
        assert!(t.elapsed() < Duration::from_secs(2), "the read did not wake up");
        assert!(c.wait(Duration::from_secs(60)) && c.stopped());
        assert!(matches!(connect(&u, &Trust::default(), &c), Err(Fault::Cancelled)));
    }

    #[test]
    fn a_closed_port_is_told_from_a_wrong_name() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let u = Url::parse(&format!("http://{free}"), "http").unwrap();
        match connect(&u, &Trust::default(), &Cancel::default()) {
            Err(Fault::Unreachable(t)) => assert!(t.contains("kein Dienst"), "{t}"),
            r => panic!("{:?}", r.err()),
        }
    }
}
