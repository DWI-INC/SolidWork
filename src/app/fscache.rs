//! Folder listings for the file dialogs, the navigator and the Startseite. They are drawn
//! every frame; reading the folder (and checking every entry for being a folder) each time
//! cost disk access per frame, so a listing is reused for a moment.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A listing is read again after this long (so files made by other programs appear).
const FRESH: Duration = Duration::from_millis(700);

/// (name, is folder, path)
pub type Entry = (String, bool, PathBuf);

type Listings = HashMap<PathBuf, (Instant, Arc<Vec<Entry>>)>;

static CACHE: Mutex<Option<Listings>> = Mutex::new(None);
static VOLUMES: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);

/// The entries of `dir`, hidden ones included, unsorted.
pub fn entries(dir: &Path) -> Arc<Vec<Entry>> {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some((t, list)) = cache.get(dir) {
        if t.elapsed() < FRESH {
            return list.clone();
        }
    }
    let list: Arc<Vec<Entry>> = Arc::new(
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| {
                        let p = e.path();
                        (e.file_name().to_string_lossy().to_string(), p.is_dir(), p)
                    })
                    .collect()
            })
            .unwrap_or_default(),
    );
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(dir.to_path_buf(), (Instant::now(), list.clone()));
    list
}

/// `super::creo::volumes()`, read at most every couple of seconds.
pub fn volumes(read: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
    let mut guard = VOLUMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = guard.as_ref() {
        if t.elapsed() < Duration::from_secs(2) {
            return v.clone();
        }
    }
    let v = read();
    *guard = Some((Instant::now(), v.clone()));
    v
}

/// Forget all listings: after SolidWork itself created, renamed, saved or deleted a file.
pub fn invalidate() {
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.clear();
    }
    *VOLUMES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
