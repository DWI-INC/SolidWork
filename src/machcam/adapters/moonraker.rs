//! Klipper machines with Moonraker (Mainsail, Fluidd): Moonraker keeps the list of cameras.
//! https://moonraker.readthedocs.io/en/latest/external_api/webcams/

use super::*;
use crate::machcam::http;

pub struct Moonraker;

const PORT: u16 = 7125;

/// Moonraker answers at its own port and behind the web server of Mainsail or Fluidd. An address
/// without a port means the first.
pub(super) fn bases(cam: &Camera) -> Result<Vec<Url>, Fault> {
    let u = Url::parse(&cam.address, "http")?;
    if !u.scheme.starts_with("http") {
        return Err(Fault::Config("Hier gehört die Adresse der Maschine hin (http://…), nicht die eines Streams.".into()));
    }
    let typed = cam.address.trim();
    let rest = typed.split_once("://").map(|x| x.1).unwrap_or(typed);
    let host_part = rest.split('/').next().unwrap_or("");
    let has_port = host_part.rsplit_once(':').is_some_and(|(h, p)| p.parse::<u16>().is_ok() && (!h.contains(':') || h.ends_with(']')));
    if has_port || u.tls() {
        return Ok(vec![Url { path: String::new(), ..u }]);
    }
    Ok(vec![u.at("http", PORT, ""), u.at("http", 80, "")])
}

/// Ports of the machine's web servers, for camera paths.
pub(super) fn web_ports(base: &Url) -> Vec<u16> {
    let mut v = vec![];
    if base.port != PORT && !base.tls() {
        v.push(base.port);
    }
    v.push(80);
    v.dedup();
    v
}

fn login(secret: &Secret) -> Login {
    Login { header: (!secret.password.is_empty()).then(|| ("X-Api-Key".to_string(), secret.password.clone())), ..Default::default() }
}

/// Asks Moonraker at each of its places; the answer and the place.
pub(super) fn ask(cam: &Camera, secret: &Secret, path: &str, cancel: &Cancel) -> Result<(serde_json::Value, Url), Fault> {
    let mut first = None;
    for b in bases(cam)? {
        cancel.check()?;
        let r = http::get(&Url { path: path.into(), ..b.clone() }, &login(secret), &trust(cam), cancel).and_then(|mut a| a.read_all(1024 * 1024));
        match r {
            Ok(body) => match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(v) if v["result"].is_object() => return Ok((v["result"].clone(), b)),
                _ => {
                    first.get_or_insert(Fault::Protocol(format!("{} antwortet, ist aber kein Moonraker. Adresse und Port prüfen (üblich ist {PORT}).", b.authority())));
                }
            },
            // the sign-in, a certificate or a stop: another port changes nothing
            Err(f) if f.permanent() => return Err(f),
            Err(f) => {
                first.get_or_insert(f);
            }
        }
    }
    Err(first.unwrap_or(Fault::Cancelled))
}

pub(super) fn test(cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault> {
    let (v, b) = ask(cam, secret, "/server/info", cancel)?;
    let klipper = match v["klippy_state"].as_str() {
        Some("ready") => "Klipper bereit",
        Some("shutdown" | "error") => "Klipper gestoppt",
        Some("startup") => "Klipper startet",
        _ => "Klipper getrennt",
    };
    Ok(format!("Moonraker {} unter {} antwortet, {klipper}", v["moonraker_version"].as_str().unwrap_or(""), b.authority()))
}

/// The chosen camera of Moonraker's list as sources; `web` are further ports to look at.
pub(super) fn cameras(cam: &Camera, secret: &Secret, web: &[u16], cancel: &Cancel) -> Result<Found, Fault> {
    let (v, base) = ask(cam, secret, "/server/webcams/list", cancel)?;
    let all: Vec<&serde_json::Value> = v["webcams"].as_array().map(|a| a.iter().filter(|w| w["enabled"].as_bool() != Some(false)).collect()).unwrap_or_default();
    let name = |w: &serde_json::Value| w["name"].as_str().unwrap_or("").to_string();
    let names: Vec<String> = all.iter().map(|w| name(w)).collect();
    if all.is_empty() {
        return Err(Fault::NoStream("Moonraker ist erreichbar, kennt aber keine eingeschaltete Kamera. Die Kamera in Mainsail oder Fluidd unter Einstellungen ▸ Kameras anlegen, oder hier „Andere Kamera“ mit der Stream-Adresse wählen.".into()));
    }
    let Some(w) = all.iter().find(|w| cam.pick.is_empty() || name(w) == cam.pick) else {
        return Err(Fault::Config(format!("Die Maschine hat keine Kamera „{}“ mehr. Vorhanden: {}.", cam.pick, names.join(", "))));
    };
    let mut ports = web_ports(&base);
    ports.extend(web);
    let service = w["service"].as_str().unwrap_or("");
    let mut sources = vec![];
    let mut other = None;
    let mut add = |u: Url, s: Option<Source>| match (allowed(cam, &base, u), s) {
        (Ok(_), Some(s)) if !sources.contains(&s) => sources.push(s),
        (Err(f), _) => other = other.take().or(Some(f)),
        _ => {}
    };
    if let Some(s) = w["stream_url"].as_str().filter(|s| !s.is_empty()) {
        for u in outside(&base, s, &ports)? {
            let s = receivable(service, &u);
            add(u, s);
        }
    }
    // single pictures as the last way
    if let Some(s) = w["snapshot_url"].as_str().filter(|s| !s.is_empty()) {
        for u in outside(&base, s, &ports)? {
            add(u.clone(), u.scheme.starts_with("http").then_some(Source::Snapshot(u)));
        }
    }
    if sources.is_empty() {
        return Err(other.unwrap_or_else(|| Fault::NoStream(format!("Die Kamera „{}“ wird über „{service}“ ausgegeben, das SolidWork nicht empfangen kann. {WEBRTC}", name(w)))));
    }
    Ok(Found {
        sources,
        cameras: names,
        turn: (w["rotation"].as_u64().unwrap_or(0) / 90 % 4) as u8,
        flip_h: w["flip_horizontal"].as_bool().unwrap_or(false),
        flip_v: w["flip_vertical"].as_bool().unwrap_or(false),
    })
}

impl Adapter for Moonraker {
    fn name(&self) -> &'static str {
        "Klipper-Maschine (Moonraker, Mainsail, Fluidd)"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Api, Support::Experimental)]
    }
    fn basis(&self) -> &'static str {
        "Nach der veröffentlichten Moonraker-Schnittstelle gebaut und gegen einen Nachbau geprüft, noch nicht an einer Maschine."
    }
    fn fields(&self, _: &Camera) -> Fields {
        Fields { address: Some(("Adresse der Maschine", "z. B. 192.168.1.50 oder drucker.local:7125")), secret: Some("API-Schlüssel (meist nicht nötig)"), ..Default::default() }
    }
    fn check(&self, cam: &Camera, _: &Secret) -> Result<(), Fault> {
        bases(cam).map(|_| ())
    }
    fn plain(&self, cam: &Camera) -> bool {
        bases(cam).is_ok_and(|b| b.iter().any(|u| !u.tls()))
    }
    fn test_machine(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<String, Fault> {
        test(cam, secret, cancel)
    }
    fn find(&self, cam: &Camera, secret: &Secret, cancel: &Cancel) -> Result<Found, Fault> {
        cameras(cam, secret, &[], cancel)
    }
    fn advice(&self, _: &Camera) -> Option<&'static str> {
        Some("Prüfen, ob Mainsail oder Fluidd im Browser ein Bild zeigt. Wenn ja, dessen Adresse unter „Andere Kamera“ eintragen; wenn nein, läuft der Kameradienst (crowsnest) der Maschine nicht.")
    }
}
