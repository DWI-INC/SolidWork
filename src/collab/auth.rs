//! Who may join: SCRAM-SHA-256 (RFC 5802, RFC 7677) bound to the TLS connection (RFC 9266), for
//! the session's password, invitations and the tokens of people who were here before. The host
//! stores only what checks a secret, never the secret; client and host prove to each other that
//! they know it, so somebody in the middle with another certificate is noticed.

use super::entity::*;
use ring::{digest, hmac, pbkdf2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;

type H32 = [u8; 32];

/// Rounds for passwords people choose; random secrets need no slowing down.
pub const PASSWORD_ROUNDS: u32 = 210_000;
const SECRET_ROUNDS: u32 = 4096;

fn mac(key: &[u8], data: &[u8]) -> H32 {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data).as_ref().try_into().unwrap()
}
fn sha(data: &[u8]) -> H32 {
    digest::digest(&digest::SHA256, data).as_ref().try_into().unwrap()
}
fn salted(secret: &str, salt: &[u8], rounds: u32) -> H32 {
    let mut out = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds.max(1)).unwrap(), salt, secret.as_bytes(), &mut out);
    out
}
fn xor(a: &H32, b: &H32) -> H32 {
    std::array::from_fn(|i| a[i] ^ b[i])
}

/// What the host keeps of a secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct Verifier {
    salt: Vec<u8>,
    rounds: u32,
    stored: H32,
    server: H32,
}

impl Verifier {
    fn make(secret: &str, salt: &[u8], rounds: u32) -> Verifier {
        let s = salted(secret, salt, rounds);
        Verifier { salt: salt.to_vec(), rounds, stored: sha(&mac(&s, b"Client Key")), server: mac(&s, b"Server Key") }
    }
    pub fn password(p: &str) -> Verifier {
        Verifier::make(p, &random::<16>(), PASSWORD_ROUNDS)
    }
    pub fn secret(p: &str) -> Verifier {
        Verifier::make(p, &random::<16>(), SECRET_ROUNDS)
    }
}

/// First answer of the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Challenge {
    pub nonce: Vec<u8>,
    pub salt: Vec<u8>,
    pub rounds: u32,
}

/// Everything both sides said, in the order of the RFC, with the channel binding.
fn transcript(id: &str, client: &[u8], ch: &Challenge, bind: &[u8]) -> Vec<u8> {
    let (c, s) = (base32(client), base32(&ch.nonce));
    let mut v = format!("n={id},r={c},r={c}{s},s={},i={},c=p=tls-exporter,,", base32(&ch.salt), ch.rounds).into_bytes();
    v.extend(base32(bind).as_bytes());
    v.extend(format!(",r={c}{s}").as_bytes());
    v
}

/// The client's proof and the answer it expects from the real host.
pub fn prove(id: &str, secret: &str, client_nonce: &[u8], ch: &Challenge, bind: &[u8]) -> Result<(H32, H32), String> {
    if ch.rounds < 1000 || ch.rounds > 2_000_000 || ch.nonce.len() < 16 {
        return Err("Der Host verwendet eine unbekannte Anmeldung.".into());
    }
    Ok(prove_with(salted(secret, &ch.salt, ch.rounds), &transcript(id, client_nonce, ch, bind)))
}

fn prove_with(s: H32, msg: &[u8]) -> (H32, H32) {
    let key = mac(&s, b"Client Key");
    let sig = mac(&sha(&key), msg);
    (xor(&key, &sig), mac(&mac(&s, b"Server Key"), msg))
}

/// Checks a proof; the result is the host's own.
fn check(v: &Verifier, proof: &H32, msg: &[u8]) -> Option<H32> {
    let key = xor(proof, &mac(&v.stored, msg));
    // compared by ring in constant time: a tag over both sides under a one-time key
    let k = hmac::Key::new(hmac::HMAC_SHA256, &random::<32>());
    let tag = hmac::sign(&k, &sha(&key));
    hmac::verify(&k, &v.stored, tag.as_ref()).ok()?;
    Some(mac(&v.server, msg))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Invite {
    pub id: String,
    verifier: Verifier,
    pub role: String,
    pub until: u64,
    /// people it still lets in
    pub uses: u32,
    /// lets people in without waiting for approval
    pub direct: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Token {
    verifier: Verifier,
    until: u64,
}

/// The host's credentials; kept next to the journal, readable by the owner only.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Table {
    password: Option<Verifier>,
    pub invites: Vec<Invite>,
    /// people who joined before
    tokens: HashMap<Uid, Token>,
    /// certificate and key of this host
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
    /// answers for unknown names look like the others
    decoy: Vec<u8>,
    #[serde(skip)]
    fails: HashMap<IpAddr, (u32, u64)>,
}

/// Days a person can come back without a new invitation.
pub const TOKEN_MS: u64 = 60 * 24 * 3600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    Password,
    Invite,
    /// a person who was here before, with his token
    Return,
    /// no password is set
    Open,
}

/// Who came in and how.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Person(Uid),
    /// role and whether approval can be skipped
    New { role: Option<String>, direct: bool },
}

impl Table {
    pub fn new() -> Result<Table, String> {
        let k = rcgen::generate_simple_self_signed(vec!["solidwork.local".to_string()]).map_err(|e| e.to_string())?;
        Ok(Table { cert: k.cert.der().to_vec(), key: k.signing_key.serialize_der(), decoy: random::<32>().to_vec(), ..Default::default() })
    }
    /// Another host goes on with the session under its own certificate.
    pub fn renew(&mut self) -> Result<(), String> {
        let n = Table::new()?;
        (self.cert, self.key, self.decoy) = (n.cert, n.key, n.decoy);
        Ok(())
    }
    pub fn print(&self) -> H32 {
        sha(&self.cert)
    }
    pub fn load(p: &std::path::Path) -> Result<Table, String> {
        super::journal::unseal(&std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?)
    }
    pub fn save(&self, p: &std::path::Path) -> Result<(), String> {
        write_private(p, &super::journal::seal(self)?)
    }
    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }
    pub fn set_password(&mut self, p: Option<&str>) {
        self.password = p.filter(|p| !p.is_empty()).map(Verifier::password);
    }
    /// A new invitation; the secret is shown once and not kept.
    pub fn invite(&mut self, role: &str, until: u64, uses: u32, direct: bool) -> (String, String) {
        let id = base32(&random::<3>())[..4].to_string();
        let secret = base32(&random::<10>());
        self.invites.retain(|i| i.id != id);
        self.invites.push(Invite { id: id.clone(), verifier: Verifier::secret(&secret), role: role.into(), until, uses, direct });
        (id, secret)
    }
    pub fn token(&mut self, user: &str, now: u64) -> String {
        let t = base32(&random::<32>());
        self.tokens.insert(user.into(), Token { verifier: Verifier::secret(&t), until: now + TOKEN_MS });
        t
    }
    pub fn drop_token(&mut self, user: &str) {
        self.tokens.remove(user);
    }
    pub fn knows(&self, user: &str) -> bool {
        self.tokens.contains_key(user)
    }

    /// Milliseconds an address still has to wait after failing.
    pub fn blocked(&self, ip: IpAddr, now: u64) -> u64 {
        self.fails.get(&ip).map_or(0, |(n, t)| if *n < 5 { 0 } else { (t + (1000u64 << (n - 5).min(9))).saturating_sub(now) })
    }
    fn failed(&mut self, ip: IpAddr, now: u64) {
        if self.fails.len() > 10_000 {
            self.fails.retain(|_, (_, t)| *t + 600_000 > now);
        }
        let f = self.fails.entry(ip).or_insert((0, now));
        // forgotten after a quarter of an hour
        *f = (if f.1 + 900_000 < now { 1 } else { f.0 + 1 }, now);
    }

    fn verifier(&self, m: Method, id: &str, now: u64) -> Option<&Verifier> {
        match m {
            Method::Password => self.password.as_ref(),
            Method::Invite => self.invites.iter().find(|i| i.id == id && i.uses > 0 && i.until > now).map(|i| &i.verifier),
            Method::Return => self.tokens.get(id).filter(|t| t.until > now).map(|t| &t.verifier),
            Method::Open => None,
        }
    }

    pub fn challenge(&self, m: Method, id: &str, now: u64) -> Challenge {
        let nonce = random::<18>().to_vec();
        match self.verifier(m, id, now) {
            Some(v) => Challenge { nonce, salt: v.salt.clone(), rounds: v.rounds },
            // nobody finds out which names exist
            None => Challenge { nonce, salt: mac(&self.decoy, id.as_bytes())[..16].to_vec(), rounds: if m == Method::Password { PASSWORD_ROUNDS } else { SECRET_ROUNDS } },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn verify(&mut self, ip: IpAddr, m: Method, id: &str, client: &[u8], ch: &Challenge, bind: &[u8], proof: &H32, now: u64) -> Result<(Entry, H32), String> {
        let bad = match m {
            Method::Password => "Das Passwort stimmt nicht.",
            Method::Invite => "Die Einladung ist ungültig oder abgelaufen.",
            _ => "Die gespeicherte Anmeldung gilt nicht mehr.",
        };
        let sig = self.verifier(m, id, now).and_then(|v| check(v, proof, &transcript(id, client, ch, bind)));
        let Some(sig) = sig.filter(|_| client.len() >= 16) else {
            self.failed(ip, now);
            return Err(bad.into());
        };
        self.fails.remove(&ip);
        Ok((
            match m {
                Method::Return => {
                    self.tokens.get_mut(id).unwrap().until = now + TOKEN_MS;
                    Entry::Person(id.into())
                }
                Method::Invite => {
                    let i = self.invites.iter_mut().find(|i| i.id == id).unwrap();
                    i.uses -= 1;
                    let e = Entry::New { role: Some(i.role.clone()), direct: i.direct };
                    self.invites.retain(|i| i.uses > 0 && i.until > now);
                    e
                }
                _ => Entry::New { role: None, direct: false },
            },
            sig,
        ))
    }
}

/// Writes a file only its owner can read.
pub fn write_private(p: &std::path::Path, b: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !p.exists() {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    crate::model::fileio::write_atomic(p, b).map_err(|e| format!("{}: {e}", p.display()))
}

// ---------------------------------------------------------------- invitation codes

/// An invitation as text: the short form needs the host's address (or finding it in the network),
/// the long one carries addresses and the fingerprint of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub id: String,
    pub secret: String,
    pub port: u16,
    pub hosts: Vec<Ipv4Addr>,
    /// first half of the certificate's fingerprint
    pub print: Option<[u8; 16]>,
}

fn grouped(s: &str) -> String {
    s.to_uppercase().as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-")
}

impl Code {
    pub fn short(&self) -> String {
        grouped(&format!("{}{}", self.id, self.secret))
    }
    pub fn long(&self) -> String {
        let mut b = vec![1u8, self.hosts.len().min(4) as u8];
        b.extend(self.port.to_be_bytes());
        self.hosts.iter().take(4).for_each(|h| b.extend(h.octets()));
        b.extend(self.print.unwrap_or_default());
        // a slip of the pen is noticed before anything is sent
        let sum = sha(&[&b[..], self.id.as_bytes(), self.secret.as_bytes()].concat());
        b.extend(&sum[..2]);
        format!("SW-{}", grouped(&format!("{}{}{}", self.id, self.secret, base32(&b))))
    }
    pub fn parse(s: &str) -> Result<Code, String> {
        let bad = || "Das ist kein gültiger Einladungscode.".to_string();
        let t = s.trim().trim_start_matches("solidwork://").to_ascii_lowercase();
        let long = t.starts_with("sw-");
        let t: String = t.strip_prefix("sw-").unwrap_or(&t).chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| if c == 'o' { '0' } else if matches!(c, 'i' | 'l') { '1' } else { c }).collect();
        if t.len() < 20 || t.contains('u') || (!long && t.len() != 20) {
            return Err(bad());
        }
        let mut c = Code { id: t[..4].into(), secret: t[4..20].into(), port: 0, hosts: vec![], print: None };
        if long {
            let b = unbase32(&t[20..]).ok_or_else(bad)?;
            let n = *b.get(1).ok_or_else(bad)? as usize;
            if b[0] != 1 || n > 4 || b.len() < 4 + 4 * n + 18 {
                return Err(bad());
            }
            let body = &b[..4 + 4 * n + 16];
            if sha(&[body, c.id.as_bytes(), c.secret.as_bytes()].concat())[..2] != b[body.len()..body.len() + 2] {
                return Err("Der Einladungscode enthält einen Tippfehler.".into());
            }
            c.port = u16::from_be_bytes([b[2], b[3]]);
            c.hosts = (0..n).map(|i| Ipv4Addr::new(b[4 + 4 * i], b[5 + 4 * i], b[6 + 4 * i], b[7 + 4 * i])).collect();
            c.print = Some(b[4 + 4 * n..4 + 4 * n + 16].try_into().unwrap());
        }
        Ok(c)
    }
    pub fn addrs(&self) -> Vec<SocketAddr> {
        self.hosts.iter().map(|h| SocketAddr::new(IpAddr::V4(*h), self.port)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the example in RFC 7677.
    #[test]
    fn scram_matches_the_rfc() {
        let b64 = |s: &str| -> Vec<u8> {
            let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = vec![];
            let (mut a, mut n) = (0u32, 0);
            for c in s.bytes().filter(|c| *c != b'=') {
                a = a << 6 | t.iter().position(|x| *x == c).unwrap() as u32;
                n += 6;
                if n >= 8 {
                    n -= 8;
                    out.push((a >> n) as u8);
                }
            }
            out
        };
        let nonce = "rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let salt = "W22ZaJ0SNY7soEsUEjb6gQ==";
        let msg = format!("n=user,r=rOprNGfwEbeRWgbNEkqO,r={nonce},s={salt},i=4096,c=biws,r={nonce}");
        let (p, s) = prove_with(salted("pencil", &b64(salt), 4096), msg.as_bytes());
        assert_eq!(p.to_vec(), b64("dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="));
        assert_eq!(s.to_vec(), b64("6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="));
        let v = Verifier::make("pencil", &b64(salt), 4096);
        assert_eq!(check(&v, &p, msg.as_bytes()), Some(s));
        assert_eq!(check(&v, &s, msg.as_bytes()), None);
    }

    fn login(t: &mut Table, m: Method, id: &str, secret: &str, bind: (&[u8], &[u8]), now: u64) -> Result<Entry, String> {
        let n = random::<18>();
        let ch = t.challenge(m, id, now);
        let (p, want) = prove(id, secret, &n, &ch, bind.0)?;
        let (e, sig) = t.verify(IpAddr::V4(Ipv4Addr::LOCALHOST), m, id, &n, &ch, bind.1, &p, now)?;
        assert_eq!(sig, want);
        Ok(e)
    }

    #[test]
    fn passwords_invitations_and_tokens() {
        let mut t = Table::new().unwrap();
        t.password = Some(Verifier::make("geheim", b"0123456789abcdef", 1000));
        let b: (&[u8], &[u8]) = (b"kanal", b"kanal");
        assert_eq!(login(&mut t, Method::Password, "", "geheim", b, 1).unwrap(), Entry::New { role: None, direct: false });
        assert!(login(&mut t, Method::Password, "", "falsch", b, 1).is_err());
        // somebody in between has another connection to each side
        assert!(login(&mut t, Method::Password, "", "geheim", (b"kanal", b"anderer"), 1).is_err());
        let (id, sec) = t.invite("engineer", 100, 1, true);
        assert!(login(&mut t, Method::Invite, &id, &sec, b, 200).is_err());
        assert_eq!(login(&mut t, Method::Invite, &id, &sec, b, 50).unwrap(), Entry::New { role: Some("engineer".into()), direct: true });
        assert!(login(&mut t, Method::Invite, &id, &sec, b, 50).is_err(), "nur einmal");
        let tok = t.token("anna", 1);
        assert_eq!(login(&mut t, Method::Return, "anna", &tok, b, 5).unwrap(), Entry::Person("anna".into()));
        assert!(login(&mut t, Method::Return, "anna", &tok, b, 5 + 2 * TOKEN_MS).is_err());
        t.drop_token("anna");
        assert!(login(&mut t, Method::Return, "anna", &tok, b, 5).is_err());
        // guessing gets slower and slower
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        for _ in 0..8 {
            let _ = login(&mut t, Method::Password, "", "x", b, 5);
        }
        assert!(t.blocked(ip, 6) > 4000);
        assert_eq!(t.blocked(ip, 10_000_000), 0);
    }

    #[test]
    fn invitation_codes() {
        let c = Code { id: "ab12".into(), secret: "0123456789abcdef".into(), port: 47800, hosts: vec![Ipv4Addr::new(192, 168, 1, 20), Ipv4Addr::new(10, 0, 0, 3)], print: Some([7; 16]) };
        assert_eq!(Code::parse(&c.long()).unwrap(), c);
        assert_eq!(Code::parse(&format!(" {} ", c.long().to_lowercase().replace('0', "o"))).unwrap(), c);
        let s = Code::parse(&c.short()).unwrap();
        assert_eq!((s.id, s.secret, s.print), (c.id.clone(), c.secret.clone(), None));
        let typo = c.long().replacen('7', "8", 1);
        assert!(Code::parse(&typo).is_err() || typo == c.long());
        for s in ["", "SW-", "äöü", "ABCD", "SW-ABCD-EFGH-ABCD-EFGH-ABCD-0000"] {
            assert!(Code::parse(s).is_err(), "{s}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn credentials_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("auth.bin");
        let t = Table::new().unwrap();
        t.save(&p).unwrap();
        t.save(&p).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Table::load(&p).unwrap().print(), t.print());
    }
}
