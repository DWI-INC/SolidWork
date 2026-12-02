//! Startseite: a trail file recorded while working replays the same steps, and models that were
//! closed stay in the session until they are erased.

use freo::app::creo::Background;
use freo::app::App;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solidwork_trail_test_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs trail commands until playback ends (one command per frame).
fn play(app: &mut App) {
    let ctx = eframe::egui::Context::default();
    for _ in 0..500 {
        if app.creo.hm.trail_play.is_none() {
            return;
        }
        // "wait" commands: skip the pause
        if let Some(tp) = &mut app.creo.hm.trail_play {
            tp.wait_until = None;
        }
        app.trail_tick(&ctx);
    }
    panic!("trail did not finish");
}

#[test]
fn trail_records_and_replays_session() {
    let dir = tmp("rec");
    let trails = dir.join("trails");
    std::env::set_var("SOLIDWORK_TRAIL_DIR", &trails);

    // a saved part to open
    let part = dir.join("block.pfprt");
    let mut app = App::new(None);
    app.new_part_named("BLOCK");
    app.save_part_to(part.clone());
    assert!(part.is_file());

    // record: start on the Startseite, open the part, dark background, close it again
    let mut app = App::new(None);
    app.creo.hm.trail_rec = true;
    app.go_home();
    app.load(part.clone());
    assert!(!app.creo.home);
    app.set_background(Background::Dark);
    app.close_model();
    assert!(app.creo.home);
    // the closed part is kept in the session
    assert_eq!(app.creo.hm.session.len(), 1);
    assert_eq!(app.creo.hm.session[0].path, part);

    let files: Vec<PathBuf> = std::fs::read_dir(&trails).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(files.len(), 1, "one trail file per run");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.contains(&format!("open {}", part.display())), "{}", text);
    assert!(text.contains("background dark"), "{}", text);
    assert!(text.contains("close"), "{}", text);

    // replay in a fresh app with the standard background: ends on the Startseite, dark, the
    // part back in the session
    let mut app2 = App::new(None);
    app2.go_home();
    assert_eq!(app2.creo.bg, Background::Standard);
    app2.start_trail(files[0].clone());
    assert!(app2.creo.hm.trail_play.is_some());
    play(&mut app2);
    assert!(app2.creo.home);
    assert_eq!(app2.creo.bg, Background::Dark);
    assert_eq!(app2.creo.hm.session.len(), 1);
    let last = app2.messages.last().unwrap().text.clone();
    assert!(last.contains("abgespielt") && last.contains("0 fehlgeschlagen"), "{}", last);

    // a broken command is reported but does not stop the rest
    let bad = dir.join("bad.txt");
    std::fs::write(&bad, "!kommentar\nfliegen\nbackground white\nopen /gibt/es/nicht.pfprt\n").unwrap();
    app2.start_trail(bad);
    play(&mut app2);
    assert_eq!(app2.creo.bg, Background::White);
    let last = app2.messages.last().unwrap().text.clone();
    assert!(last.contains("1 Befehle ausgeführt, 2 fehlgeschlagen"), "{}", last);

    // erase the session
    app2.open_session_dialog(true);
    assert!(app2.creo.hm.session_dlg.as_ref().unwrap().erase);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn custom_background_key_roundtrip() {
    let b = Background::Custom([10, 200, 33], [255, 0, 128]);
    assert_eq!(Background::from_key(&b.key()), Some(b));
    assert_eq!(Background::from_key("dark"), Some(Background::Dark));
    assert_eq!(Background::from_key("custom-zz"), None);
}
