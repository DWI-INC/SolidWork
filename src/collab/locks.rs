//! Editing locks: short claims on a feature, component, sheet or document while somebody works
//! on it. They run out unless renewed, so a client that vanished never blocks the others for long.

use super::entity::*;
use super::project;
use serde::{Deserialize, Serialize};

/// Locks taken by opening something for editing are renewed by the client every few seconds.
pub const AUTO_MS: u64 = 30_000;
/// A lock set by hand ("Reservieren").
pub const MANUAL_MS: u64 = 4 * 3600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LockKind {
    Auto,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    /// entity, or `D/<doc>` for a whole document
    pub key: Key,
    pub by: Uid,
    pub kind: LockKind,
    pub until: u64,
    /// who would like to have it
    pub asked: Vec<Uid>,
}

#[derive(Default)]
pub struct Locks {
    list: Vec<Lock>,
}

/// Whether a lock on `held` keeps others from changing `key`: the same entity, one inside the
/// locked document, or something the locked entity is built on.
pub fn blocks(s: &Store, held: &str, key: &str) -> bool {
    if held == key {
        return true;
    }
    if let Some(d) = held.strip_prefix("D/") {
        return doc_of(key) == Some(d);
    }
    if key.starts_with("D/") {
        // the document something locked is in
        return doc_of(held) == doc_of(key);
    }
    if group(held) != group(key) {
        return false;
    }
    project::upstream(s, held).contains(key)
}

impl Locks {
    /// Drops what ran out; true when something did.
    pub fn expire(&mut self, now: u64) -> bool {
        let n = self.list.len();
        self.list.retain(|l| l.until > now);
        n != self.list.len()
    }
    pub fn list(&self) -> &[Lock] {
        &self.list
    }
    /// The lock of somebody else that stands in the way of changing `key`.
    pub fn against(&self, s: &Store, user: &str, key: &str, now: u64) -> Option<&Lock> {
        self.list.iter().find(|l| l.by != user && l.until > now && blocks(s, &l.key, key))
    }
    /// Takes or renews a lock. Fails when somebody holds one on the same thing, on something it
    /// is built on or on something built on it.
    pub fn take(&mut self, s: &Store, user: &str, key: &str, kind: LockKind, now: u64) -> Result<(), Lock> {
        if let Some(l) = self.against(s, user, key, now) {
            return Err(l.clone());
        }
        if let Some(l) = self.list.iter().find(|l| l.by != user && l.until > now && (blocks(s, key, &l.key))) {
            return Err(l.clone());
        }
        let until = now + if kind == LockKind::Auto { AUTO_MS } else { MANUAL_MS };
        match self.list.iter_mut().find(|l| l.key == key && l.by == user) {
            Some(l) => {
                l.until = l.until.max(until);
                if kind == LockKind::Manual {
                    l.kind = kind;
                }
            }
            None => self.list.push(Lock { key: key.into(), by: user.into(), kind, until, asked: vec![] }),
        }
        Ok(())
    }
    pub fn release(&mut self, user: &str, key: &str) -> bool {
        let n = self.list.len();
        self.list.retain(|l| !(l.key == key && l.by == user));
        n != self.list.len()
    }
    /// Asks the holder for it; returns who that is.
    pub fn ask(&mut self, user: &str, key: &str) -> Option<Uid> {
        let l = self.list.iter_mut().find(|l| l.key == key && l.by != user)?;
        if !l.asked.iter().any(|a| a == user) {
            l.asked.push(user.into());
        }
        Some(l.by.clone())
    }
    /// The holder (or whoever may manage locks) hands it on.
    pub fn transfer(&mut self, key: &str, from: Option<&str>, to: &str, now: u64) -> bool {
        let Some(l) = self.list.iter_mut().find(|l| l.key == key && from.is_none_or(|f| l.by == f)) else { return false };
        l.by = to.into();
        l.asked.retain(|a| a != to);
        l.until = now + if l.kind == LockKind::Auto { AUTO_MS } else { MANUAL_MS };
        true
    }
    pub fn revoke(&mut self, key: &str) -> Option<Uid> {
        let i = self.list.iter().position(|l| l.key == key)?;
        Some(self.list.remove(i).by)
    }
    /// Somebody left: locks of an open editor end, reservations stay until they run out.
    pub fn drop_auto(&mut self, user: &str) -> bool {
        let n = self.list.len();
        self.list.retain(|l| l.by != user || l.kind == LockKind::Manual);
        n != self.list.len()
    }
}
