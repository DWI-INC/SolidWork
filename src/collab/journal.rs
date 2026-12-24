//! The session on disk: an append-only journal whose records are chained by their hashes,
//! snapshots to start from, large objects by their content, and the audit log. A change is
//! acknowledged only after its record is safely on the disk.

use super::entity::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub type Hash = [u8; 32];

pub fn sha(parts: &[&[u8]]) -> Hash {
    let mut c = ring::digest::Context::new(&ring::digest::SHA256);
    parts.iter().for_each(|p| c.update(p));
    c.finish().as_ref().try_into().unwrap()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn pack<T: Serialize>(t: &T) -> Result<Vec<u8>, String> {
    rmp_serde::to_vec_named(t).map_err(|e| e.to_string())
}

pub fn unpack<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T, String> {
    rmp_serde::from_slice(b).map_err(|e| e.to_string())
}

pub fn deflate(b: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(b, 3)
}

/// Unpacks at most `max` bytes: a small packet cannot fill the memory.
pub fn inflate(b: &[u8], max: usize) -> Result<Vec<u8>, String> {
    miniz_oxide::inflate::decompress_to_vec_with_limit(b, max).map_err(|e| format!("Beschädigte Daten: {e}"))
}

/// A commit with what it replaced, so it can be taken back after a restart too.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    commit: Commit,
    old: Vec<Option<Ent>>,
}

/// What the list of changes shows without reading the change itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub seq: u64,
    pub rev: u64,
    pub id: Uid,
    pub by: Uid,
    pub time: u64,
    pub label: String,
    pub origin: Origin,
    pub keys: Vec<Key>,
    #[serde(skip)]
    at: u64,
}

impl Head {
    pub fn of(c: &Commit, at: u64) -> Head {
        Head { seq: c.seq, rev: c.rev, id: c.id.clone(), by: c.by.clone(), time: c.time, label: c.label.clone(), origin: c.origin.clone(), keys: c.changes.iter().map(|x| x.key.clone()).collect(), at }
    }
    pub fn is_cad(&self) -> bool {
        self.keys.iter().any(|k| !is_meta(k))
    }
}

/// The whole state at one commit.
#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub seq: u64,
    pub rev: u64,
    /// hash of the last journal record it contains, and where the next one starts
    pub chain: Hash,
    pub at: u64,
    pub ents: Vec<(Key, Ent)>,
}

impl Snapshot {
    pub fn store(&self) -> Store {
        let mut s = Store::default();
        self.ents.iter().for_each(|(k, e)| s.insert(k, e.clone()));
        s
    }
    fn of(s: &Store, seq: u64, rev: u64, chain: Hash, at: u64) -> Snapshot {
        Snapshot { seq, rev, chain, at, ents: s.iter().map(|(k, e)| (k.clone(), e.clone())).collect() }
    }
}

/// Bytes a snapshot or record may unpack to.
const MAX_STATE: usize = 2 << 30;
const MAX_RECORD: usize = 256 << 20;
/// Commits kept in memory with what they replaced.
const KEEP: usize = 1000;
/// A new snapshot after so many commits.
const SNAP_EVERY: u64 = 200;

const MAGIC: &[u8; 8] = b"SWJRNL01";

pub struct Journal {
    /// None: the session lives in memory only (tests, previews)
    dir: Option<PathBuf>,
    file: Option<File>,
    len: u64,
    chain: Hash,
    pub heads: Vec<Head>,
    recent: std::collections::VecDeque<Arc<Commit>>,
    /// snapshots there are, by commit
    snaps: Vec<u64>,
    first: Option<Snapshot>,
    since_snap: u64,
    /// for tests: how many more bytes the disk takes
    pub room: Option<Arc<AtomicU64>>,
    /// what was found when the session was opened
    pub report: Vec<String>,
    /// held as long as the session is open: no second program writes into it
    _alone: Option<File>,
}

fn alone(dir: &Path) -> Result<File, String> {
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("open.lock")).map_err(|e| format!("{}: {e}", dir.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err("Diese Sitzung läuft schon in einem anderen Fenster.".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn enough(room: &Option<Arc<AtomicU64>>, n: usize) -> std::io::Result<()> {
    if let Some(r) = room {
        if r.load(Ordering::Relaxed) < n as u64 {
            return Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "Kein Speicherplatz mehr auf dem Datenträger"));
        }
        r.fetch_sub(n as u64, Ordering::Relaxed);
    }
    Ok(())
}

impl Journal {
    /// Starts the record of a new session from its first state.
    pub fn create(dir: Option<PathBuf>, s: &Store) -> Result<Journal, String> {
        let mut j = Journal { dir, file: None, len: 8, chain: [0; 32], heads: vec![], recent: Default::default(), snaps: vec![], first: None, since_snap: 0, room: None, report: vec![], _alone: None };
        if let Some(d) = &j.dir {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            j._alone = Some(alone(d)?);
            let p = d.join("journal.log");
            if p.exists() {
                return Err("Diese Sitzung gibt es schon.".into());
            }
            let mut f = OpenOptions::new().create_new(true).read(true).write(true).open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            f.write_all(MAGIC).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
            j.file = Some(f);
        }
        j.snapshot(s, 0, 0)?;
        Ok(j)
    }

    /// Opens a session again: the newest snapshot that is intact plus the records behind it. An
    /// incomplete last record (crash while writing: it was never acknowledged) is cut off.
    pub fn open(dir: &Path) -> Result<(Journal, Store, u64, u64), String> {
        let l = alone(dir)?;
        let mut r = Journal::read(dir, true)?;
        r.0._alone = Some(l);
        Ok(r)
    }

    /// Only looks: nothing is repaired, and the session may be running elsewhere.
    pub fn peek(dir: &Path) -> Result<(Journal, Store, u64, u64), String> {
        Journal::read(dir, false)
    }

    fn read(dir: &Path, repair: bool) -> Result<(Journal, Store, u64, u64), String> {
        let p = dir.join("journal.log");
        let mut f = OpenOptions::new().read(true).write(repair).open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let mut report = vec![];
        let mut head = [0u8; 8];
        f.read_exact(&mut head).map_err(|e| e.to_string())?;
        if &head != MAGIC {
            return Err("Das Protokoll dieser Sitzung stammt aus einer anderen Version.".into());
        }
        let total = f.metadata().map_err(|e| e.to_string())?.len();
        let mut snaps: Vec<u64> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().filter_map(|e| e.file_name().to_str()?.strip_prefix("snap-")?.strip_suffix(".bin")?.parse().ok()).collect();
        snaps.sort_unstable();
        // the whole chain is read: it holds the list of changes and proves nothing was altered
        let mut rd = std::io::BufReader::new(&mut f);
        let (mut at, mut chain) = (8u64, [0u8; 32]);
        let mut heads: Vec<Head> = vec![];
        let mut recent: std::collections::VecDeque<Arc<Commit>> = Default::default();
        let mut chain_at: HashMap<u64, (u64, Hash)> = HashMap::from([(0, (8, chain))]);
        while at < total {
            match read_record(&mut rd, &chain, total - at) {
                Ok((rec, c, n)) => {
                    heads.push(Head::of(&rec.commit, at));
                    chain = c;
                    at += n;
                    chain_at.insert(rec.commit.seq, (at, chain));
                    recent.push_back(Arc::new(with_old(rec)));
                    if recent.len() > KEEP {
                        recent.pop_front();
                    }
                }
                Err(_) if !repair => break,
                Err(e) => {
                    // keep what cannot be read, then go on behind the last good record
                    let t = now_ms();
                    let bad = dir.join(format!("journal-{t}.damaged"));
                    std::fs::copy(&p, &bad).map_err(|e| e.to_string())?;
                    let rest = total - at;
                    report.push(format!("Das Protokoll endet nach Änderung {} unvollständig ({e}); {rest} Bytes dahinter wurden abgetrennt und als {} aufbewahrt.", heads.last().map_or(0, |h| h.seq), bad.file_name().unwrap_or_default().to_string_lossy()));
                    break;
                }
            }
        }
        drop(rd);
        if at < total && repair {
            f.set_len(at).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
        }
        let last = heads.last().map_or(0, |h| h.seq);
        let mut j = Journal { dir: Some(dir.into()), file: Some(f), len: at, chain, heads, recent, snaps, first: None, since_snap: 0, room: None, report, _alone: None };
        for q in j.snaps.clone().into_iter().rev() {
            let fits = |s: &Snapshot| chain_at.get(&s.seq).is_some_and(|c| *c == (s.at, s.chain)) && s.seq <= last;
            match j.read_snap(q) {
                Ok(s) if fits(&s) => {
                    let mut st = s.store();
                    if !st.verify() {
                        j.report.push(format!("Der Zwischenstand {q} ist beschädigt und wird übergangen."));
                        continue;
                    }
                    let mut rev = s.rev;
                    let todo: Vec<u64> = j.heads.iter().filter(|h| h.seq > s.seq).map(|h| h.seq).collect();
                    for n in &todo {
                        let c = j.commit(*n)?;
                        if !c.apply(&mut st) {
                            return Err(format!("Der Stand nach Änderung {n} passt nicht zu seiner Prüfsumme."));
                        }
                        rev = c.rev;
                    }
                    j.since_snap = todo.len() as u64;
                    return Ok((j, st, last, rev));
                }
                Ok(_) => j.report.push(format!("Der Zwischenstand {q} gehört nicht zu diesem Protokoll.")),
                Err(e) => j.report.push(format!("Der Zwischenstand {q} ist nicht lesbar ({e}).")),
            }
        }
        Err("Kein lesbarer Zwischenstand: die Sitzung lässt sich nur aus einer Sicherung wiederherstellen.".into())
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
    pub fn bytes(&self) -> u64 {
        self.len
    }

    /// Writes a commit; it counts only when this returns.
    pub fn append(&mut self, c: Commit) -> Result<Arc<Commit>, String> {
        let at = self.len;
        let old: Vec<Option<Ent>> = c.changes.iter().map(|x| x.old.clone()).collect();
        if let Some(f) = &mut self.file {
            let body = deflate(&pack(&Record { commit: c.clone(), old })?);
            let chain = sha(&[&self.chain, &body]);
            let mut buf = Vec::with_capacity(body.len() + 36);
            buf.extend((body.len() as u32).to_be_bytes());
            buf.extend(chain);
            buf.extend(&body);
            let r = enough(&self.room, buf.len()).and_then(|_| f.seek(SeekFrom::Start(at))).and_then(|_| f.write_all(&buf)).and_then(|_| f.sync_data());
            if let Err(e) = r {
                // take back what may have been written
                let _ = f.set_len(at);
                return Err(format!("Die Änderung ließ sich nicht speichern: {e}"));
            }
            self.chain = chain;
            self.len += buf.len() as u64;
        }
        self.heads.push(Head::of(&c, at));
        let c = Arc::new(c);
        self.recent.push_back(c.clone());
        if self.recent.len() > KEEP && self.dir.is_some() {
            self.recent.pop_front();
        }
        self.since_snap += 1;
        Ok(c)
    }

    pub fn wants_snapshot(&self) -> bool {
        self.dir.is_some() && self.since_snap >= SNAP_EVERY
    }

    pub fn snapshot(&mut self, s: &Store, seq: u64, rev: u64) -> Result<(), String> {
        let snap = Snapshot::of(s, seq, rev, self.chain, self.len);
        let Some(d) = &self.dir else {
            if self.first.is_none() {
                self.first = Some(snap);
            }
            return Ok(());
        };
        let b = seal(&snap)?;
        enough(&self.room, b.len()).and_then(|_| crate::model::fileio::write_atomic(d.join(format!("snap-{seq}.bin")), b)).map_err(|e| format!("Zwischenstand: {e}"))?;
        self.snaps.push(seq);
        self.snaps.dedup();
        self.since_snap = 0;
        // the first, the last three and one in a thousand commits stay: any state in between is
        // found by replaying from the one before it
        let n = self.snaps.len();
        let mut last = 0;
        let mut keep = vec![];
        for (i, q) in self.snaps.iter().enumerate() {
            if i == 0 || i + 3 >= n || q - last >= 1000 {
                keep.push(*q);
                last = *q;
            } else {
                let _ = std::fs::remove_file(d.join(format!("snap-{q}.bin")));
            }
        }
        self.snaps = keep;
        Ok(())
    }

    fn read_snap(&self, seq: u64) -> Result<Snapshot, String> {
        match &self.dir {
            None => self.first.clone().filter(|s| s.seq == seq).ok_or_else(|| "fehlt".into()),
            Some(d) => unseal(&std::fs::read(d.join(format!("snap-{seq}.bin"))).map_err(|e| e.to_string())?),
        }
    }

    pub fn head(&self, seq: u64) -> Option<&Head> {
        let i = self.heads.binary_search_by_key(&seq, |h| h.seq).ok()?;
        self.heads.get(i)
    }

    pub fn commit(&self, seq: u64) -> Result<Arc<Commit>, String> {
        if let Some(f) = self.recent.front() {
            if seq >= f.seq {
                if let Some(c) = self.recent.get((seq - f.seq) as usize) {
                    return Ok(c.clone());
                }
            }
        }
        let h = self.head(seq).ok_or("Diese Änderung gibt es nicht.")?;
        let f = self.file.as_ref().ok_or("Diese Änderung gibt es nicht.")?;
        let mut len = [0u8; 4];
        read_at(f, &mut len, h.at)?;
        let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
        read_at(f, &mut body, h.at + 36)?;
        Ok(Arc::new(with_old(unpack(&inflate(&body, MAX_RECORD)?)?)))
    }

    /// The state after commit `seq`, from the nearest snapshot before it.
    pub fn state_at(&self, seq: u64) -> Result<Store, String> {
        let from: Vec<u64> = if self.dir.is_some() { self.snaps.iter().copied().filter(|s| *s <= seq).collect() } else { vec![0] };
        for q in from.into_iter().rev() {
            let Ok(s) = self.read_snap(q) else { continue };
            let mut st = s.store();
            for h in self.heads.iter().filter(|h| h.seq > q && h.seq <= seq) {
                self.commit(h.seq)?.apply(&mut st);
            }
            return Ok(st);
        }
        Err("Der alte Stand lässt sich nicht mehr herstellen.".into())
    }

    /// The value an entity had at version `ver`.
    pub fn value_at(&self, key: &str, ver: u64) -> Option<Arc<Value>> {
        if ver == 0 {
            return self.state_at(0).ok()?.get(key).map(|e| e.val.clone());
        }
        self.commit(ver).ok()?.changes.iter().find(|c| c.key == key)?.new.clone()
    }
}

#[cfg(unix)]
fn read_at(f: &File, b: &mut [u8], at: u64) -> Result<(), String> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(b, at).map_err(|e| e.to_string())
}
#[cfg(windows)]
fn read_at(f: &File, b: &mut [u8], at: u64) -> Result<(), String> {
    use std::os::windows::fs::FileExt;
    let mut n = 0;
    while n < b.len() {
        match f.seek_read(&mut b[n..], at + n as u64) {
            Ok(0) => return Err("Ende der Datei".into()),
            Ok(k) => n += k,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn with_old(r: Record) -> Commit {
    let mut c = r.commit;
    c.changes.iter_mut().zip(r.old).for_each(|(x, o)| x.old = o);
    c
}

fn read_record(r: &mut impl Read, chain: &Hash, left: u64) -> Result<(Record, Hash, u64), String> {
    if left < 36 {
        return Err("abgebrochener Eintrag".into());
    }
    let mut len = [0u8; 4];
    r.read_exact(&mut len).map_err(|e| e.to_string())?;
    let n = u32::from_be_bytes(len) as u64;
    let mut want = [0u8; 32];
    r.read_exact(&mut want).map_err(|e| e.to_string())?;
    if n + 36 > left {
        return Err("abgebrochener Eintrag".into());
    }
    let mut body = vec![0u8; n as usize];
    r.read_exact(&mut body).map_err(|e| e.to_string())?;
    if sha(&[chain, &body]) != want {
        return Err("falsche Prüfsumme".into());
    }
    Ok((unpack(&inflate(&body, MAX_RECORD)?)?, want, n + 36))
}

/// Packed data with its checksum in front.
pub fn seal<T: Serialize>(t: &T) -> Result<Vec<u8>, String> {
    let body = deflate(&pack(t)?);
    let mut out = sha(&[&body]).to_vec();
    out.extend(body);
    Ok(out)
}

pub fn unseal<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T, String> {
    let (h, body) = b.split_at_checked(32).ok_or("zu kurz")?;
    if sha(&[body]) != h {
        return Err("falsche Prüfsumme".into());
    }
    unpack(&inflate(body, MAX_STATE)?)
}

// ---------------------------------------------------------------- large objects

/// Large values and attachments, stored once under the hash of their content.
pub struct Blobs {
    dir: PathBuf,
    /// unpacked values used last
    cache: Mutex<(HashMap<String, (Arc<Value>, u64)>, u64)>,
    pub room: Option<Arc<AtomicU64>>,
    _own: Option<tempfile::TempDir>,
}

/// JSON values from this size on travel as large objects.
pub const BLOB_FROM: usize = 64 << 10;
pub const MAX_BLOB: u64 = 512 << 20;

pub fn is_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Blobs {
    pub fn new(dir: &Path) -> Result<Blobs, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Blobs { dir: dir.into(), cache: Default::default(), room: None, _own: None })
    }
    /// In a folder that disappears with it.
    pub fn temporary() -> Result<Blobs, String> {
        let t = tempfile::tempdir().map_err(|e| e.to_string())?;
        Ok(Blobs { dir: t.path().into(), cache: Default::default(), room: None, _own: Some(t) })
    }
    /// Only hashes ever become file names.
    fn path(&self, h: &str) -> Option<PathBuf> {
        is_hash(h).then(|| self.dir.join(&h[..2]).join(h))
    }
    pub fn has(&self, h: &str) -> bool {
        self.path(h).is_some_and(|p| p.is_file())
    }
    /// The packed file of an object.
    pub fn file(&self, h: &str) -> Option<PathBuf> {
        self.path(h).filter(|p| p.is_file())
    }
    /// Where an unfinished transfer is kept.
    pub fn part(&self, h: &str, who: &str) -> PathBuf {
        let n = hex(&sha(&[h.as_bytes(), who.as_bytes()]));
        self.dir.join(format!("{n}.part"))
    }
    /// Takes a finished transfer over when its content is what it should be.
    pub fn adopt(&self, part: &Path, h: &str) -> Result<(), String> {
        let z = std::fs::read(part).map_err(|e| e.to_string())?;
        let ok = inflate(&z, MAX_BLOB as usize).is_ok_and(|d| hex(&sha(&[&d])) == h);
        let p = self.path(h).filter(|_| ok);
        let r = match p {
            None => Err("Die Daten kamen beschädigt an.".into()),
            Some(p) => std::fs::create_dir_all(p.parent().unwrap()).and_then(|_| enough(&self.room, z.len())).and_then(|_| crate::model::fileio::write_atomic(&p, &z)).map_err(|e| e.to_string()),
        };
        let _ = std::fs::remove_file(part);
        r
    }
    pub fn put(&self, data: &[u8]) -> Result<String, String> {
        let h = hex(&sha(&[data]));
        let p = self.path(&h).unwrap();
        if !p.is_file() {
            std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
            let z = deflate(data);
            enough(&self.room, z.len()).and_then(|_| crate::model::fileio::write_atomic(&p, z)).map_err(|e| format!("Anhang: {e}"))?;
        }
        Ok(h)
    }
    pub fn get(&self, h: &str) -> Result<Vec<u8>, String> {
        let p = self.path(h).ok_or("Ungültige Kennung.")?;
        let d = inflate(&std::fs::read(&p).map_err(|_| "Die Daten sind noch nicht da.".to_string())?, MAX_BLOB as usize)?;
        if hex(&sha(&[&d])) != h {
            // a damaged copy is fetched again
            let _ = std::fs::remove_file(&p);
            return Err("Die Daten sind beschädigt.".into());
        }
        Ok(d)
    }
    /// Stores a large value and returns what stands for it.
    pub fn shrink(&self, key: &str, v: Arc<Value>) -> Result<Arc<Value>, String> {
        let b = serde_json::to_vec(&*v).map_err(|e| e.to_string())?;
        if b.len() < BLOB_FROM || is_meta(key) {
            return Ok(v);
        }
        let h = self.put(&b)?;
        let mut o = serde_json::json!({ "$blob": h, "size": b.len() });
        let refs = super::project::refs(key, &v);
        if !refs.is_empty() {
            o["refs"] = serde_json::json!(refs);
        }
        if let Some(n) = v["name"].as_str() {
            o["name"] = serde_json::json!(n);
        }
        self.remember(&h, v);
        Ok(Arc::new(o))
    }
    fn remember(&self, h: &str, v: Arc<Value>) {
        let mut c = self.cache.lock().unwrap();
        c.1 += 1;
        let t = c.1;
        c.0.insert(h.into(), (v, t));
        if c.0.len() > 32 {
            if let Some(k) = c.0.iter().min_by_key(|x| x.1 .1).map(|x| x.0.clone()) {
                c.0.remove(&k);
            }
        }
    }
    /// The value itself, for `project::Resolve`; None: not here (yet).
    pub fn resolve(&self, v: &Arc<Value>) -> Option<Arc<Value>> {
        let Some(h) = v.get("$blob") else { return Some(v.clone()) };
        let h = h.as_str()?;
        if let Some(x) = self.cache.lock().unwrap().0.get(h) {
            return Some(x.0.clone());
        }
        let v: Arc<Value> = Arc::new(serde_json::from_slice(&self.get(h).ok()?).ok()?);
        self.remember(h, v.clone());
        Some(v)
    }
    pub fn bytes(&self) -> u64 {
        fn walk(d: &Path) -> u64 {
            std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { walk(&e.path()) } else { e.metadata().map(|m| m.len()).unwrap_or(0) }).sum()
        }
        walk(&self.dir)
    }
    pub fn list(&self) -> Vec<String> {
        std::fs::read_dir(&self.dir).into_iter().flatten().flatten().flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten()).filter_map(|e| e.file_name().into_string().ok()).filter(|h| is_hash(h)).collect()
    }
    /// Removes objects nothing refers to any more (copies of what others sent, in a client).
    pub fn sweep(&self, used: &std::collections::HashSet<String>) {
        for h in self.list().into_iter().filter(|h| !used.contains(h)) {
            let _ = std::fs::remove_file(self.path(&h).unwrap());
        }
    }
}

/// Hashes of the large objects a value refers to: its own, attachments, branch data.
pub fn blobs_in(v: &Value) -> Vec<String> {
    let mut out = vec![];
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                for (k, x) in o {
                    match x.as_str() {
                        Some(h) if matches!(k.as_str(), "$blob" | "hash" | "data") && is_hash(h) => out.push(h.to_string()),
                        _ => walk(x, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    walk(v, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(s: &mut Store, seq: u64, key: &str, v: Option<Value>) -> Commit {
        let mut c = Commit { seq, rev: seq, id: new_uid(), by: "a".into(), time: 1, label: format!("Nr. {seq}"), origin: Origin::Edit, changes: vec![Change { key: key.into(), new: v.map(Arc::new), pos: seq as f64, sum: Default::default(), derived: false, old: None }], sum: Default::default(), geo: vec![] };
        c.apply_keep(s);
        c
    }

    #[test]
    fn survives_restart_torn_record_and_bad_snapshot() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("s");
        let mut s = Store::default();
        s.put("d/a/f/1", Arc::new(json!(1)), 1.0, 0, "", "");
        let mut j = Journal::create(Some(d.clone()), &s).unwrap();
        for i in 1..=450u64 {
            let c = change(&mut s, i, &format!("d/a/f/{}", i % 7), if i % 5 == 0 { None } else { Some(json!({"x": i as f64 * 0.1})) });
            j.append(c).unwrap();
            if j.wants_snapshot() {
                j.snapshot(&s, i, i).unwrap();
            }
        }
        let sum = s.sum();
        let mid = j.state_at(123).unwrap().sum();
        drop(j);
        let (j, s2, seq, rev) = Journal::open(&d).unwrap();
        assert_eq!((s2.sum(), seq, rev), (sum, 450, 450));
        assert!(j.report.is_empty(), "{:?}", j.report);
        assert_eq!(j.state_at(123).unwrap().sum(), mid);
        assert_eq!(j.commit(3).unwrap().label, "Nr. 3");
        assert!(j.commit(10).unwrap().changes[0].old.is_none() || j.commit(10).unwrap().changes[0].new.is_none());
        let good = j.bytes();
        drop(j);
        // half a record at the end: a crash while writing
        let p = d.join("journal.log");
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(&[0, 0, 1, 0, 9, 9, 9]).unwrap();
        // and the newest snapshot is damaged
        let q = d.join("snap-400.bin");
        let mut b = std::fs::read(&q).unwrap();
        let n = b.len();
        b[n / 2] ^= 1;
        std::fs::write(&q, b).unwrap();
        let (j, s2, seq, _) = Journal::open(&d).unwrap();
        assert_eq!((s2.sum(), seq, j.bytes()), (sum, 450, good));
        assert_eq!(j.report.len(), 2, "{:?}", j.report);
    }

    #[test]
    fn altered_record_is_found() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("s");
        let mut s = Store::default();
        let mut j = Journal::create(Some(d.clone()), &s).unwrap();
        let mut at3 = Sum::default();
        for i in 1..=6u64 {
            j.append(change(&mut s, i, "d/a/f/1", Some(json!(i)))).unwrap();
            if i == 3 {
                at3 = s.sum();
            }
        }
        let at = j.head(4).unwrap().at;
        drop(j);
        let p = d.join("journal.log");
        let mut b = std::fs::read(&p).unwrap();
        b[at as usize + 40] ^= 4;
        std::fs::write(&p, b).unwrap();
        let (j, s2, seq, _) = Journal::open(&d).unwrap();
        assert_eq!((seq, s2.sum()), (3, at3));
        assert!(j.report[0].contains("falsche Prüfsumme"));
    }

    #[test]
    fn full_disk_refuses_and_stays_consistent() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("s");
        let mut s = Store::default();
        let mut j = Journal::create(Some(d.clone()), &s).unwrap();
        j.append(change(&mut s, 1, "d/a/f/1", Some(json!(1)))).unwrap();
        let sum = s.sum();
        j.room = Some(Arc::new(AtomicU64::new(20)));
        let c = change(&mut s, 2, "d/a/f/1", Some(json!(2)));
        assert!(j.append(c).unwrap_err().contains("Speicherplatz"));
        assert_eq!(j.heads.len(), 1);
        drop(j);
        let (_, s2, seq, _) = Journal::open(&d).unwrap();
        assert_eq!((seq, s2.sum()), (1, sum));
    }

    #[test]
    fn blobs_are_checked_and_never_leave_their_folder() {
        let b = Blobs::temporary().unwrap();
        let big = Arc::new(json!({"name": "N", "id": 5, "x": vec![1.25; 20_000]}));
        let r = b.shrink("d/a/f/5", big.clone()).unwrap();
        assert_eq!(r["name"], "N");
        assert_eq!(b.resolve(&r).unwrap(), big);
        assert!(b.get("../../../etc/passwd").is_err());
        assert!(!b.has("../x"));
        let h = r["$blob"].as_str().unwrap();
        assert_eq!(blobs_in(&r), [h]);
        std::fs::write(b.path(h).unwrap(), b"kaputt").unwrap();
        assert!(b.get(h).is_err());
        assert!(inflate(&deflate(&vec![0; 5_000_000]), 1000).is_err());
    }
}
