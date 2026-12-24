//! Artillery M1 Pro. Its firmware is Klipper with Moonraker on port 7125; the built-in camera
//! runs under crowsnest/ustreamer (640×480, 15 pictures a second). Read from a published image
//! of the firmware (github.com/TheDevMinerTV/Artillery-M1-Pro-rootfs, printer_data/config).
//!
//! Moonraker there gives the camera as `http://localhost:8080/webcam/?action=stream`, and crowsnest
//! binds ustreamer to 127.0.0.1. So it is only reached through the printer's web server: port 8078
//! (Fluidd) in some firmware versions; Artillery closed that port in later ones. Community
//! firmware uses 80 (Mainsail) or 8078.

use super::*;

pub struct ArtilleryM1Pro;

const FLUIDD: u16 = 8078;

impl Adapter for ArtilleryM1Pro {
    fn name(&self) -> &'static str {
        "Artillery M1 Pro"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Api, Support::Experimental)]
    }
    fn basis(&self) -> &'static str {
        "Der Weg ist aus einem veröffentlichten Abbild der Firmware abgeleitet, aber noch nicht an einem Drucker geprüft. Je nach Firmware ist die Kamera im Netzwerk nicht freigegeben."
    }
    fn fields(&self, _: &Camera) -> Fields {
        Fields { address: Some(("IP-Adresse des Druckers", "steht am Drucker unter Netzwerk, z. B. 192.168.1.50")), ..Default::default() }
    }
    fn check(&self, cam: &Camera, _: &Secret) -> Result<(), Fault> {
        moonraker::bases(cam).map(|_| ())
    }
    fn plain(&self, cam: &Camera) -> bool {
        moonraker::bases(cam).is_ok()
    }
    fn test_machine(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault> {
        moonraker::test(cam, secret, cancel)
    }
    fn find(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Found, Fault> {
        moonraker::cameras(cam, secret, &[FLUIDD], cancel)
    }
    fn advice(&self, _: &Camera) -> Option<&'static str> {
        Some("Diese Firmware gibt die eingebaute Kamera im Netzwerk nicht frei. Möglich sind: eine USB-Kamera an diesem Rechner, eine eigene Netzwerkkamera (als „Andere Kamera“), oder eine Community-Firmware mit Mainsail/Fluidd – die kann aber Garantie und spätere Updates kosten.")
    }
}
