//! Finding sessions in the local network: the host announces them by mDNS/DNS-SD, others listen.
//! Only the session's name, the project's name and the host's fingerprint are announced.

use super::entity::Uid;
use super::proto::{Info, SERVICE};
use super::server::{local_addr, lock};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

pub struct Announcer {
    d: ServiceDaemon,
    names: Mutex<BTreeMap<Uid, String>>,
}

/// A TXT entry holds 255 bytes with its name.
fn short(s: &str, n: usize) -> String {
    let mut e = s.len().min(n);
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    s[..e].to_string()
}

impl Announcer {
    pub fn new() -> Result<Announcer, String> {
        Ok(Announcer { d: ServiceDaemon::new().map_err(|e| e.to_string())?, names: Default::default() })
    }
    pub fn add(&self, i: &Info, port: u16, print: &str) {
        let props = [("id", i.id.clone()), ("name", short(&i.name, 180)), ("project", short(&i.project, 180)), ("pw", (i.password as u8).to_string()), ("fp", print.to_string()), ("app", env!("CARGO_PKG_VERSION").to_string())];
        let host = format!("solidwork-{}.local.", &i.id[..i.id.len().min(12)]);
        if let Ok(s) = ServiceInfo::new(SERVICE, &i.id, &host, "", port, &props[..]) {
            let s = s.enable_addr_auto();
            let name = s.get_fullname().to_string();
            if self.d.register(s).is_ok() {
                lock(&self.names).insert(i.id.clone(), name);
            }
        }
    }
    pub fn remove(&self, id: &str) {
        if let Some(n) = lock(&self.names).remove(id) {
            let _ = self.d.unregister(&n);
        }
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        let l: Vec<Uid> = lock(&self.names).keys().cloned().collect();
        l.iter().for_each(|i| self.remove(i));
        // the goodbye goes out before the daemon ends
        std::thread::sleep(std::time::Duration::from_millis(30));
        let _ = self.d.shutdown();
    }
}

/// A session somebody announces.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: Uid,
    pub name: String,
    pub project: String,
    pub password: bool,
    /// fingerprint of the host's certificate
    pub print: Vec<u8>,
    pub app: String,
    pub addrs: Vec<SocketAddr>,
}

pub struct Browser {
    d: ServiceDaemon,
    list: Arc<Mutex<BTreeMap<String, Found>>>,
}

impl Browser {
    /// Listens until it is dropped; `changed` is called when the list changes.
    pub fn new(changed: impl Fn() + Send + 'static) -> Result<Browser, String> {
        let d = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let rx = d.browse(SERVICE).map_err(|e| e.to_string())?;
        let list: Arc<Mutex<BTreeMap<String, Found>>> = Default::default();
        let l = list.clone();
        std::thread::Builder::new()
            .name("collab-browse".into())
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    match e {
                        ServiceEvent::ServiceResolved(s) => {
                            let get = |k: &str| s.txt_properties.get_property_val_str(k).unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect::<String>();
                            let hex = get("fp");
                            let print = (0..hex.len() / 2).filter_map(|i| hex.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
                            let mut addrs: Vec<SocketAddr> = s.get_addresses_v4().into_iter().map(IpAddr::V4).filter(|a| local_addr(*a)).map(|a| SocketAddr::new(a, s.port)).collect();
                            addrs.sort();
                            // from another computer the loopback address only costs waiting time
                            if addrs.iter().any(|a| !a.ip().is_loopback()) {
                                addrs.retain(|a| !a.ip().is_loopback());
                            }
                            let f = Found { id: get("id"), name: get("name"), project: get("project"), password: get("pw") == "1", print, app: get("app"), addrs };
                            if !f.id.is_empty() && !f.addrs.is_empty() {
                                let mut l = lock(&l);
                                // anybody may announce anything: the list stays short
                                if l.len() < 200 || l.contains_key(&s.fullname) {
                                    l.insert(s.fullname.clone(), f);
                                }
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, n) => {
                            lock(&l).remove(&n);
                        }
                        ServiceEvent::SearchStopped(_) => return,
                        _ => continue,
                    }
                    changed();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Browser { d, list })
    }
    pub fn list(&self) -> Vec<Found> {
        lock(&self.list).values().cloned().collect()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.d.stop_browse(SERVICE);
        let _ = self.d.shutdown();
    }
}
