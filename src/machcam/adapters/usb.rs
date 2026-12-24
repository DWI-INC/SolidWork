//! USB cameras (UVC) at this computer: for machines without a camera, or with a closed one.

use super::*;
use crate::machcam::usb;

pub struct Usb;

impl Adapter for Usb {
    fn name(&self) -> &'static str {
        "USB-Kamera an diesem Rechner"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Usb, Support::Experimental)]
    }
    fn basis(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "Über die Kameraschnittstelle von macOS. Die Kameraliste ist geprüft; das Bild braucht eine Freigabe und ist noch nicht geprüft."
        } else {
            "Über ein installiertes ffmpeg; auf diesem System noch nicht geprüft."
        }
    }
    fn fields(&self, _: &Camera) -> Fields {
        Fields::default()
    }
    fn check(&self, cam: &Camera, _: &Secret) -> Result<(), Fault> {
        if cam.address.is_empty() {
            return Err(Fault::Config("Keine USB-Kamera gewählt.".into()));
        }
        Ok(())
    }
    fn plain(&self, _: &Camera) -> bool {
        false
    }
    fn test_machine(&self, cam: &Camera, _: &Secret, _: &Cancel) -> Result<String, Fault> {
        match usb::list()?.into_iter().find(|d| d.id == cam.address) {
            Some(d) => Ok(format!("„{}“ ist angeschlossen", d.name)),
            None => Err(Fault::Unreachable("Die Kamera ist nicht angeschlossen.".into())),
        }
    }
    fn find(&self, cam: &Camera, _: &Secret, _: &Cancel) -> Result<Found, Fault> {
        Ok(Found { sources: vec![Source::Usb(cam.address.clone())], ..Default::default() })
    }
}
