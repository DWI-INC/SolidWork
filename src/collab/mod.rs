//! Working on one project at the same time over the local network: see docs/COLLABORATION.md.

pub mod auth;
pub mod authority;
pub mod client;
pub mod compare;
pub mod discovery;
pub mod entity;
pub mod headless;
pub mod journal;
pub mod locks;
pub mod meta;
pub mod policy;
pub mod project;
pub mod proto;
pub mod replica;
pub mod roles;
pub mod server;
pub mod validate;
pub mod voice;

/// Folder for sessions, drafts and what this computer remembers of others.
pub fn home() -> Option<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("SOLIDWORK_COLLAB_DIR") {
        return Some(d.into());
    }
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Application Support/SolidWork"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(|h| std::path::PathBuf::from(h).join("SolidWork"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))).map(|h| h.join("solidwork"));
    base.map(|b| b.join("collab"))
}
