//! Passwords, access codes and API keys of cameras: in the system's keychain (macOS Keychain,
//! Windows Credential Manager, Secret Service on Linux). When there is none, they are kept only
//! while SolidWork runs – never in a file.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// Name of the entries in the keychain.
const SERVICE: &str = "SolidWork Maschinenkameras";

#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Secret {
    /// password, access code or API key, whatever the adapter asks for
    pub password: String,
    /// values taken out of the address (`?pwd=…`)
    pub query: BTreeMap<String, String>,
}

/// Never prints what is inside, not even in a panic or a debug log.
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_empty() { "Secret(leer)" } else { "Secret(…)" })
    }
}

impl Secret {
    pub fn is_empty(&self) -> bool {
        self.password.is_empty() && self.query.is_empty()
    }
    /// `t` with every secret in it blacked out.
    pub fn scrub(&self, t: &str) -> String {
        let mut t = t.to_string();
        for s in std::iter::once(&self.password).chain(self.query.values()) {
            // very short ones would tear ordinary words apart; they cannot be told from them either
            if s.len() >= 3 {
                t = t.replace(s.as_str(), "•••");
            }
        }
        t
    }
}

pub trait Store: Send + Sync {
    fn get(&self, id: &str) -> Result<Secret, String>;
    fn set(&self, id: &str, s: &Secret) -> Result<(), String>;
    fn delete(&self, id: &str) -> Result<(), String>;
    /// For this run only, at once: the keychain may take its time or ask the user.
    fn keep(&self, id: &str, s: &Secret);
}

/// The system's keychain, with the secrets of this run in memory for systems without one.
#[derive(Default)]
pub struct Keychain {
    /// also spares the system's question for every reconnect
    run: Mutex<HashMap<String, Secret>>,
}

impl Keychain {
    fn entry(id: &str) -> Result<keyring::v1::Entry, String> {
        keyring::v1::Entry::new(SERVICE, id).map_err(|e| e.to_string())
    }
}

impl Store for Keychain {
    fn get(&self, id: &str) -> Result<Secret, String> {
        if let Some(s) = self.run.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            return Ok(s.clone());
        }
        let json = Self::entry(id)?.get_password().map_err(|e| e.to_string())?;
        let s: Secret = serde_json::from_str(&json).map_err(|_| "Der Eintrag im Schlüsselbund ist beschädigt.".to_string())?;
        self.run.lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), s.clone());
        Ok(s)
    }
    fn keep(&self, id: &str, s: &Secret) {
        self.run.lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), s.clone());
    }
    fn set(&self, id: &str, s: &Secret) -> Result<(), String> {
        self.keep(id, s);
        let json = serde_json::to_string(s).map_err(|e| e.to_string())?;
        Self::entry(id)?.set_password(&json).map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.run.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        Self::entry(id)?.delete_credential().map_err(|e| e.to_string())
    }
}

/// Only in memory: tests and screenshots.
#[derive(Default)]
pub struct Memory(Mutex<HashMap<String, Secret>>);

impl Store for Memory {
    fn keep(&self, id: &str, s: &Secret) {
        self.0.lock().unwrap().insert(id.into(), s.clone());
    }
    fn get(&self, id: &str) -> Result<Secret, String> {
        self.0.lock().unwrap().get(id).cloned().ok_or_else(|| "Kein Eintrag.".into())
    }
    fn set(&self, id: &str, s: &Secret) -> Result<(), String> {
        self.0.lock().unwrap().insert(id.into(), s.clone());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_show() {
        let s = Secret { password: "hunter22".into(), query: [("pwd".to_string(), "T0PS".to_string())].into() };
        assert_eq!(format!("{s:?}"), "Secret(…)");
        assert_eq!(s.scrub("401 for hunter22 at ?pwd=T0PS"), "401 for ••• at ?pwd=•••");
        let c = crate::machcam::Camera { has_secret: true, ..Default::default() };
        assert!(!serde_json::to_string(&c).unwrap().contains("hunter22"));
    }

    #[test]
    fn memory_store_round_trip() {
        let m = Memory::default();
        let s = Secret { password: "a".into(), ..Default::default() };
        m.set("1", &s).unwrap();
        assert_eq!(m.get("1").unwrap(), s);
        m.delete("1").unwrap();
        assert!(m.get("1").is_err());
    }
}
