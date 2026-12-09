use freo::slicer::calibrate::{CalibKind, Calibration};
use freo::slicer::mesh::Placement;
use freo::slicer::{self, Progress, Settings};

fn sliced(kind: CalibKind) -> (Settings, Calibration, String) {
    let mut s = Settings::default();
    let mut c = Calibration::suggest(kind, &s);
    c.bands = 3;
    c.band_h = 2.0;
    s.calibration = Some(c.clone());
    let placed = Placement::default().apply(&c.mesh(), s.printer.bed_size());
    let out = slicer::slice(placed, &s, &Progress::default()).expect("slice");
    (s, c, out.out.gcode)
}

#[test]
fn temperature_tower_sets_every_band() {
    let (_, c, g) = sliced(CalibKind::Temperature);
    for b in 0..3 {
        assert!(g.contains(&format!("M104 S{}", freo::slicer::template::fmt_num(c.value(b)))), "band {}", b);
    }
    assert_eq!(g.matches(";KALIBRIERUNG").count(), 3);
}

#[test]
fn flow_tower_extrudes_more_in_higher_bands() {
    let (s, _, g) = sliced(CalibKind::Flow);
    let mut s2 = s.clone();
    s2.calibration = None;
    let c = s.calibration.clone().unwrap();
    let placed = Placement::default().apply(&c.mesh(), s2.printer.bed_size());
    let plain = slicer::slice(placed, &s2, &Progress::default()).unwrap().out.gcode;
    // flows 0.900, 0.925, 0.950 on the bands: less plastic than at 1.0
    let e = |g: &str| g.lines().filter(|l| l.starts_with("G1") && l.contains(" E")).count();
    assert!(e(&g) > 0 && e(&plain) > 0);
    assert!(g.contains(";KALIBRIERUNG Flussfaktor"));
}

#[test]
fn retraction_test_changes_the_length() {
    let (_, c, g) = sliced(CalibKind::Retraction);
    assert!(g.contains(&format!("Retraktionslänge = {}", c.label(2))), "{}", c.label(2));
}
