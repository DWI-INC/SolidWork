//! The settings kept between sessions: `settings.json` in the settings folder.
//!
//! Several SolidWork windows run at the same time, each a program of its own. So a window never
//! writes the whole file from what it read at its start: it writes only the entries it changed
//! itself, into the file as it is now, under a lock. What another window saved meanwhile stays.

use super::*;
use std::collections::BTreeMap;
use std::path::Path;

pub type Map = BTreeMap<String, String>;

const RECENT: &str = "recent_files";
const MAX_RECENT: usize = 10;

fn file() -> Option<PathBuf> {
    eframe::storage_dir("SolidWork").map(|d| d.join("settings.json"))
}

fn read(path: &Path) -> Option<Map> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Newest first: this window's list, then what other windows added.
fn merge_recent(mine: &str, theirs: &str) -> String {
    let list = |s: &str| serde_json::from_str::<Vec<String>>(s).unwrap_or_default();
    let mut out = list(mine);
    for p in list(theirs) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out.truncate(MAX_RECENT);
    serde_json::to_string(&out).unwrap_or_default()
}

/// Writes the entries of `now` that differ from `before` (or are missing in the file).
fn write_changes(path: &Path, before: &Map, now: &Map) -> std::io::Result<()> {
    if path.exists() && now.iter().all(|(k, v)| before.get(k) == Some(v)) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let lock = std::fs::File::create(path.with_extension("lock"))?;
    lock.lock()?;
    let mut disk = read(path).unwrap_or_default();
    for (k, v) in now {
        let old = disk.get(k);
        if before.get(k) == Some(v) && old.is_some() {
            continue;
        }
        let v = match old {
            Some(o) if k == RECENT => merge_recent(v, o),
            _ => v.clone(),
        };
        disk.insert(k.clone(), v);
    }
    let json = serde_json::to_string_pretty(&disk).map_err(std::io::Error::other)?;
    crate::model::fileio::write_atomic(path, json).map_err(|e| std::io::Error::other(e.to_string()))
    // the lock goes with `lock`
}

impl App {
    fn prefs_map(&self) -> Map {
        let mut m = Map::new();
        let mut set = |k: &str, v: String| {
            m.insert(k.to_string(), v);
        };
        let list: Vec<String> = self.recent.iter().map(|p| p.display().to_string()).collect();
        set(RECENT, serde_json::to_string(&list).unwrap_or_default());
        set("background", self.creo.bg.key().to_string());
        set("app_theme", self.creo.theme_std.key().to_string());
        set("home", self.creo.hm.settings_json());
        if let Ok(s) = serde_json::to_string(&self.display_opts()) {
            set("model_display", s);
        }
        if let Ok(s) = serde_json::to_string(&self.input.prefs) {
            set("input", s);
        }
        if let Some(s) = self.collab.prefs_json() {
            set("collab", s);
        }
        set("print3d", self.print.to_json());
        set("cnc", self.cnc.to_json());
        // without passwords: those are in the keychain
        set("cameras", self.cams.to_json());
        // the board kept between sessions is the first window's; others ask to save theirs
        if !self.extra_window {
            set("pcb", self.pcb.to_json());
        }
        set("work_dir", if self.creo.keep_work_dir { self.work_dir.display().to_string() } else { String::new() });
        m
    }

    /// Reads the settings; `old` gives those of versions that kept them in eframe's storage.
    pub fn load_prefs(&mut self, old: impl Fn(&str) -> Option<String>) {
        let saved = file().and_then(|f| read(&f));
        let get = |k: &str| match &saved {
            Some(m) => m.get(k).cloned(),
            None => old(k),
        };
        if let Some(d) = get("work_dir").filter(|s| !s.is_empty()).map(PathBuf::from).filter(|p| p.is_dir()) {
            self.work_dir = d;
            self.creo.keep_work_dir = true;
        }
        if let Some(bg) = get("background").and_then(|k| creo::Background::from_key(&k)) {
            self.creo.bg = bg;
        }
        self.start_theme(get("app_theme"));
        if let Some(s) = get("home") {
            self.creo.hm.load_settings(&s);
        }
        if let Some(o) = get("model_display").and_then(|s| serde_json::from_str::<home::DisplayOpts>(&s).ok()) {
            self.apply_display_opts(o);
        }
        if let Some(p) = get("input").and_then(|s| navinput::InputPrefs::from_json(&s)) {
            self.input.prefs = p;
        }
        if let Some(s) = get("collab") {
            self.collab.load_json(&s);
        }
        if let Some(s) = get("print3d") {
            self.print.load_json(&s);
        }
        if let Some(s) = get("pcb") {
            self.pcb.load_json(&s);
            if self.extra_window {
                // its libraries, not its board: that one is open in the first window
                self.pcb.set_project(crate::pcb::Project::new("PCB0001"));
                self.pcb.dir = None;
            }
        }
        if let Some(s) = get("cameras") {
            self.cams.load_json(&s);
        }
        if let Some(s) = get("cnc") {
            self.cnc.load_json(&s);
        }
        if let Some(list) = get(RECENT).and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok()) {
            self.recent = list.into_iter().map(PathBuf::from).filter(|p| p.exists()).collect();
        }
        self.prefs = self.prefs_map();
    }

    pub fn save_prefs(&mut self) {
        let Some(f) = file() else { return };
        let now = self.prefs_map();
        match write_changes(&f, &self.prefs, &now) {
            Ok(()) => self.prefs = now,
            Err(e) => eprintln!("Einstellungen nicht gespeichert: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(l: &[(&str, &str)]) -> Map {
        l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Two windows started from the same settings: each saves only what it changed.
    #[test]
    fn windows_do_not_overwrite_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("settings.json");
        let start = map(&[("background", "a"), ("cnc", "1"), (RECENT, r#"["x"]"#)]);
        write_changes(&f, &Map::new(), &start).unwrap();
        write_changes(&f, &start, &map(&[("background", "b"), ("cnc", "1"), (RECENT, r#"["one","x"]"#)])).unwrap();
        write_changes(&f, &start, &map(&[("background", "a"), ("cnc", "2"), (RECENT, r#"["two","x"]"#)])).unwrap();
        let end = read(&f).unwrap();
        assert_eq!((end["background"].as_str(), end["cnc"].as_str()), ("b", "2"));
        assert_eq!(end[RECENT], r#"["two","x","one"]"#);
    }

    /// An entry the window does not keep (the board of the first window) stays as it is.
    #[test]
    fn entries_of_other_windows_stay() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("settings.json");
        write_changes(&f, &Map::new(), &map(&[("pcb", "board"), ("cnc", "1")])).unwrap();
        write_changes(&f, &map(&[("cnc", "1")]), &map(&[("cnc", "3")])).unwrap();
        assert_eq!(read(&f).unwrap(), map(&[("pcb", "board"), ("cnc", "3")]));
    }
}
