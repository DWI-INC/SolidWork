//! Bambu Lab in the local network. Two ways, by model (github.com/Doridian/OpenBambuAPI
//! video.md; the same split in ha-bambulab):
//!
//! * A1, A1 mini, A2L, P1P, P1S: JPEG pictures over TLS on port 6000, about one a second.
//! * X1, X1C, X1E, P2S, P3C, X2D, H2 and H3 series: RTSPS on port 322, H.264. Must be switched on at
//!   the printer ("LAN Only Liveview").
//!
//! Both sign in as `bblp` with the access code. The printer's certificate comes from Bambu Lab's own
//! authority, so the user agrees to its fingerprint once.

use super::*;
use crate::machcam::net::connect;

pub struct Bambu;

pub const USER: &str = "bblp";
const IMAGE: [&str; 5] = ["A1", "A1 mini", "A2L", "P1P", "P1S"];
const MODELS: [&str; 17] = ["A1", "A1 mini", "A2L", "P1P", "P1S", "P2S", "P3C", "X1", "X1 Carbon", "X1E", "X2D", "H2S", "H2D", "H2D Pro", "H2C", "H3C", "Anderes Modell"];

fn image(cam: &Camera) -> bool {
    match cam.method {
        Method::BambuImage => true,
        Method::BambuRtsp => false,
        _ => IMAGE.contains(&cam.model.as_str()),
    }
}

fn host(cam: &Camera) -> Result<Url, Fault> {
    let a = cam.address.trim();
    // whatever was pasted, only the host counts
    let u = Url::parse(a, "https")?;
    Ok(u)
}

fn urls(cam: &Camera) -> Result<Vec<Url>, Fault> {
    let h = host(cam)?;
    let img = h.at("https", 6000, "/");
    let rtsp = h.at("rtsps", 322, "/streaming/live/1");
    Ok(match cam.method {
        Method::Api if cam.model == MODELS[16] => vec![img, rtsp],
        _ if image(cam) => vec![img],
        _ => vec![rtsp],
    })
}

/// The first packet on port 6000: sizes and type, then name and code padded with zeros.
pub fn hello(code: &str) -> [u8; 80] {
    let mut b = [0u8; 80];
    b[0..4].copy_from_slice(&0x40u32.to_le_bytes());
    b[4..8].copy_from_slice(&0x3000u32.to_le_bytes());
    b[16..16 + USER.len()].copy_from_slice(USER.as_bytes());
    let c = &code.as_bytes()[..code.len().min(32)];
    b[48..48 + c.len()].copy_from_slice(c);
    b
}

impl Adapter for Bambu {
    fn name(&self) -> &'static str {
        "Bambu Lab"
    }
    fn methods(&self) -> &'static [(Method, Support)] {
        &[(Method::Api, Support::Experimental), (Method::BambuImage, Support::Experimental), (Method::BambuRtsp, Support::Experimental)]
    }
    fn basis(&self) -> &'static str {
        "Nach der Protokollbeschreibung OpenBambuAPI gebaut und gegen einen Nachbau geprüft, noch nicht an einem Drucker. Bambu Lab selbst dokumentiert den Zugriff nicht und kann ihn mit einer Firmware ändern."
    }
    fn fields(&self, _: &Camera) -> Fields {
        Fields { address: Some(("IP-Adresse des Druckers", "am Drucker unter Einstellungen ▸ WLAN/Netzwerk")), secret: Some("Zugangscode (am Drucker unter Einstellungen ▸ LAN-Modus)"), secret_needed: true, models: &MODELS, ..Default::default() }
    }
    fn check(&self, cam: &Camera, secret: &Secret) -> Result<(), Fault> {
        host(cam)?;
        if secret.password.trim().is_empty() {
            return Err(Fault::Config("Der Zugangscode fehlt. Er steht am Drucker unter Einstellungen ▸ LAN-Modus.".into()));
        }
        if cam.model.is_empty() && cam.method == Method::Api {
            return Err(Fault::Config("Das Druckermodell wählen: davon hängt ab, wie das Kamerabild übertragen wird.".into()));
        }
        Ok(())
    }
    fn plain(&self, _: &Camera) -> bool {
        false
    }
    fn test_machine(&self, cam: &Camera, _: &Secret, cancel: &Cancel) -> Result<String, Fault> {
        let mut first = None;
        for u in urls(cam)? {
            match connect(&u, &trust(cam), cancel) {
                Ok((_, rtt)) => return Ok(format!("Drucker unter {} erreichbar ({} ms), Verbindung verschlüsselt. Den Zugangscode prüft der Kamerastream.", u.authority(), rtt.as_millis().max(1))),
                Err(f) if f.permanent() => return Err(f),
                Err(f) => {
                    first.get_or_insert(f);
                }
            }
        }
        Err(first.unwrap_or(Fault::Cancelled))
    }
    fn find(&self, cam: &Camera, _: &Secret, _: &Cancel) -> Result<Found, Fault> {
        let sources = urls(cam)?.into_iter().map(|u| if u.port == 6000 { Source::BambuImage(u) } else { Source::Rtsp(u) }).collect();
        Ok(Found { sources, ..Default::default() })
    }
    fn login(&self, _: &Camera, secret: &Secret) -> Login {
        Login { user: USER.into(), secret: Secret { password: secret.password.trim().to_string(), ..Default::default() }, header: None }
    }
    fn advice(&self, cam: &Camera) -> Option<&'static str> {
        Some(if image(cam) {
            "Am Drucker prüfen: gleiches Netzwerk, Zugangscode noch derselbe (er ändert sich beim Umschalten des LAN-Modus), Kamera eingeschaltet. Manche Firmware verlangt den LAN- oder Entwicklermodus."
        } else {
            "Am Drucker „LAN Only Liveview“ einschalten (Einstellungen ▸ Allgemein bzw. Netzwerk ▸ LAN-Modus); ab Werk ist es bei vielen Modellen aus. Andere Programme mit diesem Kamerabild schließen."
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_matches_the_description() {
        let b = hello("12345678");
        assert_eq!(&b[..16], &[0x40, 0, 0, 0, 0, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!((&b[16..21], &b[48..57]), (&b"bblp\0"[..], &b"12345678\0"[..]));
        assert_eq!(hello(&"x".repeat(50)).len(), 80);
    }

    #[test]
    fn the_model_decides_the_way() {
        let way = |model: &str, method| {
            let c = Camera { address: "192.168.1.9".into(), model: model.into(), method, ..Camera::new(AdapterId::Bambu) };
            urls(&c).unwrap().iter().map(|u| u.port).collect::<Vec<_>>()
        };
        assert_eq!(way("P1S", Method::Api), [6000]);
        assert_eq!(way("X1 Carbon", Method::Api), [322]);
        assert_eq!(way("H2D", Method::Api), [322]);
        assert_eq!(way("Anderes Modell", Method::Api), [6000, 322]);
        assert_eq!(way("P1S", Method::BambuRtsp), [322]);
        assert!(IMAGE.iter().all(|m| MODELS.contains(m)));
    }
}
