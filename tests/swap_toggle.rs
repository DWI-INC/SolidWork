//! Nozzle and filament swaps in the 3D-Druck tab follow the "3D-Drucker" toggle: off, the
//! change is made at once, with no animation and without switching the printer view on.

use freo::app::App;
use freo::slicer::config::NozzleKind;

#[test]
fn nozzle_swap_without_printer_view_has_no_animation() {
    let mut app = App::new(None);
    app.print.in_printer = false;
    app.print_nozzle_start(NozzleKind::Brass, NozzleKind::HardenedSteel, None);
    assert!(app.print.nozzle_anim.is_none());
    assert!(!app.print.in_printer);
    assert_eq!(app.print.settings.printer.nozzle_kind, NozzleKind::HardenedSteel);
}

#[test]
fn nozzle_swap_with_printer_view_animates() {
    let mut app = App::new(None);
    app.print.in_printer = true;
    app.print_nozzle_start(NozzleKind::Brass, NozzleKind::HardenedSteel, None);
    assert!(app.print.nozzle_anim.is_some());
}

#[test]
fn filament_swap_without_printer_view_has_no_animation() {
    let mut app = App::new(None);
    app.print.in_printer = false;
    let c = app.print.settings.filament.color;
    let other = [c[0].wrapping_add(80), c[1].wrapping_add(40), c[2]];
    app.print_pick_color(other, true);
    assert!(app.print.fil_anim.is_none());
    assert!(!app.print.in_printer);
    assert_eq!(app.print.settings.filament.color, other);
}

#[test]
fn filament_swap_with_printer_view_animates() {
    let mut app = App::new(None);
    app.print.in_printer = true;
    let c = app.print.settings.filament.color;
    app.print_pick_color([c[0].wrapping_add(80), c[1].wrapping_add(40), c[2]], true);
    assert!(app.print.fil_anim.is_some());
}
