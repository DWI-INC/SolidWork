//! Any camera with an address: IP cameras, ustreamer, mjpg-streamer, go2rtc, MediaMTX, phones with
//! a camera app, or a bridge for a device SolidWork does not know.

use super::*;
use crate::machcam::net::connect;

pub struct Generic;

fn url(cam: &Camera) -> Result<Url, Fault> {
    let rtsp = cam.method == Method::Rtsp;
    let u = Url::parse(&cam.address, if rtsp { "rtsp" } else { "http" })?;
    match (rtsp, u.scheme.starts_with("rtsp")) {
        (true, false) => Err(Fault::Config("Eine RTSP-Adresse beginnt mit rtsp:// oder rtsps://. Für http:// als Verbindung den HTTP-Livestream wählen.".into())),
        (false, true) => Err(Fault::Config("Das ist eine RTSP-Adresse. Als Verbindung RTSP wählen.".into())),
        _ => Ok(u),
    }
}

impl Adapter for Generic {
    fn name(&self) -> &'static str {
        "Andere Kamera oder Maschine"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Mjpeg, Support::Verified), (Method::Snapshot, Support::Verified), (Method::Rtsp, Support::Experimental), (Method::WebRtc, Support::Unavailable)]
    }
    fn basis(&self) -> &'static str {
        "Für jede Kamera mit einer Stream-Adresse, auch über eine Bridge wie go2rtc, MediaMTX oder ustreamer. HTTP ist gegen ffmpeg als Server geprüft, RTSP nur gegen einen Nachbau mit echtem H.264- und H.265-Video."
    }
    fn fields(&self, cam: &Camera) -> Fields {
        let hint = match cam.method {
            Method::Rtsp => "z. B. rtsp://192.168.1.60:554/stream1 oder rtsps://…",
            Method::Snapshot => "z. B. http://192.168.1.50/webcam/?action=snapshot",
            _ => "z. B. http://192.168.1.50:8080/?action=stream",
        };
        Fields { address: Some(("Adresse des Kamerabilds", hint)), user: Some("Benutzername (falls nötig)"), secret: Some("Passwort (falls nötig)"), ..Default::default() }
    }
    fn check(&self, cam: &Camera, _: &Secret) -> Result<(), Fault> {
        if cam.method == Method::WebRtc {
            return Err(Fault::NoStream(WEBRTC.into()));
        }
        url(cam).map(|_| ())
    }
    fn plain(&self, cam: &Camera) -> bool {
        url(cam).is_ok_and(|u| !u.tls())
    }
    fn test_machine(&self, cam: &Camera, _: &Secret, cancel: &Cancel) -> Result<String, Fault> {
        let u = url(cam)?;
        let (_, rtt) = connect(&u, &trust(cam), cancel)?;
        Ok(format!("{} ist erreichbar ({} ms)", u.authority(), rtt.as_millis().max(1)))
    }
    fn find(&self, cam: &Camera, _: &Secret, _: &Cancel) -> Result<Found, Fault> {
        let u = url(cam)?;
        let s = match cam.method {
            Method::Rtsp => Source::Rtsp(u),
            Method::Snapshot => Source::Snapshot(u),
            _ => Source::Mjpeg(u),
        };
        Ok(Found { sources: vec![s], ..Default::default() })
    }
    fn login(&self, cam: &Camera, secret: &Secret) -> Login {
        Login { user: cam.user.clone(), secret: secret.clone(), header: None }
    }
}
