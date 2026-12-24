//! Messages between a client and the host. One reliable stream carries ordered messages, further
//! streams carry large objects, datagrams carry what is out of date a moment later (cameras,
//! pointers, speech).

use super::auth::{Challenge, Method};
use super::authority::Reject;
use super::entity::*;
use super::journal::{deflate, inflate, pack, unpack, Head};
use super::locks::{Lock, LockKind};
use super::meta::ViewState;
use serde::{Deserialize, Serialize};

/// Version of these messages. Both sides name the range they speak and use the highest in common.
pub const PROTO: u16 = 1;
pub const PROTO_MIN: u16 = 1;
/// Raised whenever regeneration gives another result for the same model.
pub const KERNEL: u32 = 1;
/// Raised whenever documents get fields an older program would lose.
pub const DOCS: u32 = 1;
pub const ALPN: &[u8] = b"solidwork-collab";
pub const PORT: u16 = 47800;
pub const SERVICE: &str = "_solidwork._udp.local.";

/// What a program can do beyond the basics; only what both can is used.
pub const CAPS: [&str; 5] = ["voice-opus", "blobs", "handover", "branches", "presence"];

/// Largest message before and after somebody is admitted, packed and unpacked.
pub const SMALL: usize = 64 << 10;
pub const LARGE: usize = 32 << 20;
pub const UNPACKED: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub id: Uid,
    pub name: String,
    pub project: String,
    pub people: usize,
    pub max: usize,
    pub password: bool,
    pub approval: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Hello {
    Client { proto: (u16, u16), app: String, kernel: u32, docs: u32, caps: Vec<String>, session: Option<Uid> },
    /// asks only which sessions there are
    List { proto: (u16, u16) },
    Login { method: Method, id: String, nonce: Vec<u8> },
    Proof([u8; 32]),
    /// a new person introduces himself
    Join { name: String, color: Option<[u8; 3]>, team: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Welcome {
    Sessions(Vec<Info>),
    Session { proto: u16, info: Info, caps: Vec<String>, app: String },
    Challenge(Challenge),
    /// the host's own proof
    Proven([u8; 32]),
    /// admitted (or waiting to be); the token is for coming back
    In { user: Uid, token: Option<String>, waiting: bool },
    No(String),
}

/// What somebody has open and points at. Sent often, never stored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    /// document shown
    pub doc: Uid,
    /// the component a part was opened from: tells where in the assembly its coordinates are
    #[serde(default)]
    pub comp: Option<u64>,
    /// component or feature being edited
    pub editing: Option<Key>,
    pub tool: String,
    pub view: Option<ViewState>,
    /// pointer on the model, in the coordinates of the document
    pub cursor: Option<[f64; 3]>,
    /// selected things: entity, a point on it, kind (0 whole, 1 face, 2 edge, 3 corner)
    pub sel: Vec<(Key, [f64; 3], u8)>,
    pub idle: bool,
    /// follows this person's camera
    pub follows: Option<Uid>,
    /// everybody is invited to follow
    pub presents: bool,
}

/// A person's connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub user: Uid,
    /// number in datagrams
    pub num: u16,
    pub online: bool,
    pub rtt_ms: u32,
    pub voice: Option<String>,
    pub muted: bool,
    pub deaf: bool,
    /// silenced by somebody who manages the session
    pub gagged: bool,
}

/// Something that happens once and is not kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Signal {
    /// please follow my camera
    Follow,
    /// come into this voice channel
    Call(String),
    Decline(String),
    /// look here
    Show { key: Key, view: ViewState },
    Typing(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Admin {
    Invite { role: String, minutes: u32, uses: u32, direct: bool },
    Kick { user: Uid, ban: bool },
    Password(Option<String>),
    Backup,
    Stats,
    Log,
    Audit,
    /// silences a microphone for everybody
    Gag { user: Uid, on: bool },
    /// another participant's program becomes the host
    HandOver { user: Uid },
    End,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Up {
    /// where the client stands: last commit and checksum
    Sync { have: Option<(u64, Sum)> },
    Txn(Txn),
    Undo { id: Uid, redo: bool, target: Option<u64> },
    Restore { id: Uid, seq: u64, scope: String },
    Lock { key: Key, kind: LockKind },
    Unlock { key: Key },
    AskLock { key: Key },
    MoveLock { key: Key, to: Uid },
    Lease { doc: Uid, comps: bool, n: usize },
    /// questions carry a number that comes back with the answer
    History { req: u64, before: u64, count: usize },
    Commit { req: u64, seq: u64 },
    State { req: u64, seq: u64 },
    HasBlobs { req: u64, hashes: Vec<String> },
    Presence(Box<Presence>),
    Voice { chan: Option<String>, muted: bool, deaf: bool },
    Signal { to: Option<Uid>, sig: Signal },
    Admin { req: u64, cmd: Admin },
    /// the new host is ready at these addresses
    TookOver { addrs: Vec<String>, print: Vec<u8>, seq: u64, sum: Sum },
    /// this client's kernel gives another shape than the host's
    Differs { doc: Uid, seq: u64, volume: f64, faces: usize },
    Bye,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub uptime_s: u64,
    pub seq: u64,
    pub rev: u64,
    pub entities: usize,
    pub pending: usize,
    pub journal_bytes: u64,
    pub blob_bytes: u64,
    pub free_bytes: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub cpu_percent: f32,
    pub in_bytes_s: u64,
    pub out_bytes_s: u64,
    pub conflicts: u64,
    pub rejected: u64,
    /// person, address, round trip, bytes in and out
    pub links: Vec<(Uid, String, u32, u64, u64)>,
    pub last_backup: Option<u64>,
    pub recovered: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Ok(String),
    Error(String),
    Invite { short: String, long: String, until: u64 },
    History(Vec<Head>),
    Commit(Box<Commit>, Vec<Option<Ent>>),
    /// an earlier state, for looking at and comparing
    State(Vec<(Key, Ent)>),
    /// the hashes that are missing
    Missing(Vec<String>),
    Stats(Box<Stats>),
    Lines(Vec<String>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Down {
    /// admitted after waiting
    Admitted,
    /// part of the whole state; `last` closes it
    State { seq: u64, rev: u64, sum: Sum, first: bool, last: bool, ents: Vec<(Key, Ent)> },
    Commit(Commit),
    /// the client has everything now
    Synced { seq: u64 },
    Ack { id: Uid, seq: u64 },
    Reject(Reject),
    Locks(Vec<Lock>),
    LockNo { key: Key, text: String },
    Lease { doc: Uid, comps: bool, ids: Vec<u64> },
    Peers(Vec<Peer>),
    Presence(Vec<(u16, Presence)>),
    Signal { from: Uid, sig: Signal },
    Notice { text: String, key: Option<Key> },
    Reply { req: u64, r: Reply },
    /// take over as host: the archive has this hash
    TakeOver { archive: String },
    /// the session goes on there
    Moved { addrs: Vec<String>, print: Vec<u8>, host: Uid },
    /// the end, with the reason; `again`: coming back is possible
    Bye { text: String, again: bool },
}

/// Head of a stream for large objects.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Blob {
    /// the client sends; the host answers `At` with what it has already
    Put { hash: String, size: u64, packed: u64 },
    Get { hash: String, from: u64 },
    At(u64),
    /// size when unpacked and packed; the bytes follow
    Here { size: u64, packed: u64 },
    Done,
    No(String),
}

const DEFLATED: u32 = 1 << 31;

/// A message with its length in front, packed when that helps.
pub fn frame<T: Serialize>(t: &T) -> Result<Vec<u8>, String> {
    let b = pack(t)?;
    let (flag, b) = if b.len() > 512 {
        let z = deflate(&b);
        if z.len() < b.len() {
            (DEFLATED, z)
        } else {
            (0, b)
        }
    } else {
        (0, b)
    };
    if b.len() >= LARGE {
        return Err("Die Nachricht ist zu groß.".into());
    }
    let mut out = Vec::with_capacity(b.len() + 4);
    out.extend((b.len() as u32 | flag).to_be_bytes());
    out.extend(b);
    Ok(out)
}

pub fn frame_len(h: [u8; 4], max: usize) -> Result<(usize, bool), String> {
    let n = u32::from_be_bytes(h);
    let len = (n & !DEFLATED) as usize;
    if len > max {
        return Err("Die Nachricht ist zu groß.".into());
    }
    Ok((len, n & DEFLATED != 0))
}

pub fn unframe<T: serde::de::DeserializeOwned>(b: &[u8], packed: bool, max: usize) -> Result<T, String> {
    if packed {
        unpack(&inflate(b, max)?)
    } else {
        unpack(b)
    }
}

/// Speech packet: kind, channel or speaker, running number, flags, Opus data.
pub const DG_VOICE: u8 = 1;
pub const DG_PRESENCE: u8 = 2;

pub struct Speech<'a> {
    /// from the host: number of the speaker
    pub who: u16,
    pub n: u32,
    /// last packet before a pause
    pub end: bool,
    pub data: &'a [u8],
}

impl Speech<'_> {
    pub fn pack(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(8 + self.data.len());
        b.push(DG_VOICE);
        b.extend(self.who.to_be_bytes());
        b.extend(self.n.to_be_bytes());
        b.push(self.end as u8);
        b.extend(self.data);
        b
    }
    pub fn read(b: &[u8]) -> Option<Speech<'_>> {
        if b.len() < 8 || b.len() > 1400 || b[0] != DG_VOICE {
            return None;
        }
        Some(Speech { who: u16::from_be_bytes([b[1], b[2]]), n: u32::from_be_bytes([b[3], b[4], b[5], b[6]]), end: b[7] & 1 != 0, data: &b[8..] })
    }
}

/// The cryptography of the connections. `ring` offers no post-quantum key exchange, which rustls
/// notes as deprecated since 0.23.48; for sessions in the local network X25519 is what we want,
/// and the alternative needs a C compiler and CMake on every platform.
#[allow(deprecated)]
pub fn provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    std::sync::Arc::new(rustls::crypto::ring::default_provider())
}

/// The highest version both sides speak.
pub fn common(theirs: (u16, u16)) -> Option<u16> {
    let v = PROTO.min(theirs.1);
    (v >= PROTO_MIN && v >= theirs.0).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_stay_within_limits() {
        for text in ["kurz".to_string(), "x".repeat(100_000)] {
            let f = frame(&Up::Undo { id: text.clone(), redo: true, target: None }).unwrap();
            let (n, z) = frame_len(f[..4].try_into().unwrap(), LARGE).unwrap();
            assert_eq!(n, f.len() - 4);
            match unframe::<Up>(&f[4..], z, UNPACKED).unwrap() {
                Up::Undo { id, redo: true, .. } => assert_eq!(id, text),
                _ => panic!(),
            }
            if z {
                assert!(unframe::<Up>(&f[4..], z, 1000).is_err());
            }
        }
        assert!(frame_len([0x7f, 0xff, 0xff, 0xff], LARGE).is_err());
        assert_eq!((common((1, 9)), common((2, 3))), (Some(1), None));
    }

    #[test]
    fn numbers_survive_exactly() {
        let v = std::sync::Arc::new(serde_json::json!({"a": 0.1f64 + 0.2, "b": 1e-300, "c": u64::MAX, "d": [1.0, -0.0]}));
        let e = Ent { val: v, pos: 1.0 / 3.0, ver: 1, by: "a".into(), txn: "t".into(), sum: [1, 2, 3, u64::MAX] };
        let back: Ent = unpack(&pack(&e).unwrap()).unwrap();
        assert_eq!(back, e);
        assert_eq!(serde_json::to_string(&back.val).unwrap(), serde_json::to_string(&e.val).unwrap());
    }

    #[test]
    fn garbage_is_refused_without_a_crash() {
        let mut x = 12345u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let n = (next() % 200) as usize;
            let b: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            let _ = unframe::<Up>(&b, next() % 2 == 0, 100_000);
            let _ = unframe::<Hello>(&b, false, 100_000);
            let _ = unframe::<Blob>(&b, false, 100_000);
            let _ = Speech::read(&b);
        }
    }
}
