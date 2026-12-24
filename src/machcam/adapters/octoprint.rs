//! OctoPrint: its settings name the stream of the default camera.
//! https://docs.octoprint.org/en/main/api/settings.html

use super::*;
use crate::machcam::http;

pub struct OctoPrint;

fn base(cam: &Camera) -> Result<Url, Fault> {
    let u = Url::parse(&cam.address, "http")?;
    if !u.scheme.starts_with("http") {
        return Err(Fault::Config("Hier gehört die Adresse von OctoPrint hin (http://…), nicht die eines Streams.".into()));
    }
    Ok(Url { path: u.path.trim_end_matches('/').to_string(), ..u })
}

fn ask(cam: &Camera, secret: &Secret, path: &str, cancel: &Cancel) -> Result<(serde_json::Value, Url), Fault> {
    let b = base(cam)?;
    let login = Login { header: Some(("X-Api-Key".into(), secret.password.clone())), ..Default::default() };
    let body = http::get(&Url { path: format!("{}{path}", b.path), ..b.clone() }, &login, &trust(cam), cancel)?.read_all(4 * 1024 * 1024)?;
    match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(v) if v.is_object() => Ok((v, b)),
        _ => Err(Fault::Protocol(format!("{} antwortet, ist aber kein OctoPrint. Adresse prüfen.", b.authority()))),
    }
}

impl Adapter for OctoPrint {
    fn name(&self) -> &'static str {
        "OctoPrint"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Api, Support::Experimental)]
    }
    fn basis(&self) -> &'static str {
        "Nach der veröffentlichten OctoPrint-Schnittstelle gebaut und gegen einen Nachbau geprüft, noch nicht an einer Maschine."
    }
    fn fields(&self, _: &Camera) -> Fields {
        Fields { address: Some(("Adresse von OctoPrint", "z. B. octopi.local oder 192.168.1.20:5000")), secret: Some("API-Schlüssel (Einstellungen ▸ Application Keys)"), secret_needed: true, ..Default::default() }
    }
    fn check(&self, cam: &Camera, secret: &Secret) -> Result<(), Fault> {
        base(cam)?;
        if secret.password.is_empty() {
            return Err(Fault::Config("OctoPrint braucht einen API-Schlüssel (OctoPrint ▸ Einstellungen ▸ Application Keys).".into()));
        }
        Ok(())
    }
    fn plain(&self, cam: &Camera) -> bool {
        base(cam).is_ok_and(|u| !u.tls())
    }
    fn test_machine(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault> {
        let (v, b) = ask(cam, secret, "/api/version", cancel)?;
        Ok(format!("{} unter {} antwortet", v["text"].as_str().unwrap_or("OctoPrint"), b.authority()))
    }
    fn find(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Found, Fault> {
        let (v, b) = ask(cam, secret, "/api/settings", cancel)?;
        let w = &v["webcam"];
        let s = w["streamUrl"].as_str().unwrap_or("");
        if s.is_empty() || w["webcamEnabled"].as_bool() == Some(false) {
            return Err(Fault::NoStream("OctoPrint ist erreichbar, gibt aber keine Kamera an. In OctoPrint unter Einstellungen ▸ Webcam die Stream-Adresse eintragen; der API-Schlüssel braucht das Recht „Webcam“.".into()));
        }
        // relative to OctoPrint's web server, or complete
        let mut us = if b.tls() && !s.contains("://") { vec![b.join(s)?] } else { outside(&b, s, &[b.port, 80])? };
        us.dedup();
        let mut sources = vec![];
        for u in us {
            // "webrtc://…" and the like fail in Url::parse; http pages of go2rtc and camera-streamer are told by their path
            let service = if u.path.contains("/webrtc") { "webrtc-camerastreamer" } else if u.path.contains("stream.html") { "webrtc-go2rtc" } else { "" };
            sources.extend(receivable(service, &allowed(cam, &b, u)?));
        }
        Ok(Found {
            sources,
            cameras: vec![],
            // OctoPrint's "rotate 90°" turns to the left
            turn: if w["rotate90"].as_bool().unwrap_or(false) { 3 } else { 0 },
            flip_h: w["flipH"].as_bool().unwrap_or(false),
            flip_v: w["flipV"].as_bool().unwrap_or(false),
        })
    }
    fn advice(&self, _: &Camera) -> Option<&'static str> {
        Some("Prüfen, ob OctoPrint selbst im Browser ein Bild zeigt (Steuerung). Wenn ja, dessen Adresse unter „Andere Kamera“ eintragen.")
    }
}
