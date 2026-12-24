//! Addresses of cameras. A password in an address (`rtsp://user:pw@host`, `?pwd=…`) is taken out
//! before anything is saved or shown.

use super::{Fault, Secret};

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Url {
    /// lower case: http, https, rtsp, rtsps
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// with query, starts with "/"
    pub path: String,
}

/// Names of query entries that hold a password. Their values become `{geheim}` in the address.
const SECRET_KEYS: [&str; 16] = ["password", "passwd", "passwort", "pass", "pwd", "pw", "token", "access_token", "auth", "key", "apikey", "api_key", "secret", "loginpas", "psw", "usr_pwd"];
pub const HIDDEN: &str = "{geheim}";

fn default_port(scheme: &str) -> Option<u16> {
    Some(match scheme {
        "http" => 80,
        "https" => 443,
        "rtsp" => 554,
        "rtsps" => 322,
        _ => return None,
    })
}

/// What a typed address says: the address without secrets, the user name and the secrets.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Typed {
    pub address: String,
    pub user: Option<String>,
    pub password: Option<String>,
    pub query: Vec<(String, String)>,
}

/// Takes user name and passwords out of a typed address.
pub fn split_secrets(s: &str) -> Typed {
    let s = s.trim();
    let mut t = Typed::default();
    let (scheme, rest) = match s.split_once("://") {
        Some((a, b)) => (format!("{a}://"), b),
        None => (String::new(), s),
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, path) = rest.split_at(cut);
    // the last @: passwords may contain one
    let host = match auth.rsplit_once('@') {
        Some((login, h)) => {
            let (u, p) = login.split_once(':').map(|(u, p)| (u, Some(p))).unwrap_or((login, None));
            t.user = Some(decode(u));
            t.password = p.map(decode);
            h
        }
        None => auth,
    };
    let path = match path.split_once('?') {
        Some((p, q)) => {
            let parts: Vec<String> = q
                .split('&')
                .map(|kv| match kv.split_once('=') {
                    Some((k, v)) if SECRET_KEYS.contains(&k.to_ascii_lowercase().as_str()) && !v.is_empty() && v != HIDDEN => {
                        t.query.push((k.to_string(), v.to_string()));
                        format!("{k}={HIDDEN}")
                    }
                    _ => kv.to_string(),
                })
                .collect();
            format!("{p}?{}", parts.join("&"))
        }
        None => path.to_string(),
    };
    t.address = format!("{scheme}{host}{path}");
    t
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Url {
    /// Reads an address; without a scheme it gets `scheme`. Says in words what is wrong with it.
    pub fn parse(s: &str, scheme: &str) -> Result<Url, Fault> {
        let bad = |t: String| Err(Fault::Config(t));
        let s = s.trim();
        if s.is_empty() {
            return bad("Es ist keine Adresse eingetragen.".into());
        }
        if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return bad("Die Adresse enthält Leerzeichen oder unsichtbare Zeichen.".into());
        }
        let (scheme, rest) = match s.split_once("://") {
            Some((a, b)) => (a.to_ascii_lowercase(), b),
            None => (scheme.to_string(), s),
        };
        let Some(dflt) = default_port(&scheme) else {
            return bad(format!("Adressen mit „{scheme}://“ werden nicht unterstützt. Möglich sind http, https, rtsp und rtsps."));
        };
        let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (auth, path) = rest.split_at(cut);
        let hp = auth.rsplit_once('@').map(|(_, h)| h).unwrap_or(auth);
        let port = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| Fault::Config(format!("„{p}“ ist kein gültiger Port (1–65535).")));
        let (host, port) = if let Some(r) = hp.strip_prefix('[') {
            let Some(end) = r.find(']') else { return bad("Bei der IPv6-Adresse fehlt die schließende Klammer.".into()) };
            let p = r[end + 1..].strip_prefix(':').map(port).transpose()?;
            (r[..end].to_string(), p.unwrap_or(dflt))
        } else {
            match hp.split_once(':') {
                Some((_, p)) if p.contains(':') => return bad("IPv6-Adressen in eckige Klammern setzen, zum Beispiel [fe80::1]:8080.".into()),
                Some((h, p)) => (h.to_string(), port(p)?),
                None => (hp.to_string(), dflt),
            }
        };
        if host.is_empty() || rustls::pki_types::ServerName::try_from(host.clone()).is_err() {
            return bad(format!("„{host}“ ist kein gültiger Rechnername und keine IP-Adresse."));
        }
        let path = path.split('#').next().unwrap_or("");
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        Ok(Url { scheme, host, port, path })
    }

    pub fn tls(&self) -> bool {
        matches!(self.scheme.as_str(), "https" | "rtsps")
    }

    /// `host` or `host:port` for a Host header, IPv6 in brackets.
    pub fn authority(&self) -> String {
        let h = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if default_port(&self.scheme) == Some(self.port) {
            h
        } else {
            format!("{h}:{}", self.port)
        }
    }

    /// For messages: hidden values stay hidden.
    pub fn shown(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), split_secrets(&format!("x{}", self.path)).address.trim_start_matches('x'))
    }

    /// The path as sent, with the hidden values put back.
    pub fn path_with(&self, s: &Secret) -> String {
        let Some((p, q)) = self.path.split_once('?') else { return self.path.clone() };
        let q: Vec<String> = q
            .split('&')
            .map(|kv| match kv.split_once('=') {
                Some((k, HIDDEN)) => format!("{k}={}", s.query.get(k).cloned().unwrap_or_default()),
                _ => kv.to_string(),
            })
            .collect();
        format!("{p}?{}", q.join("&"))
    }

    /// Same machine, another place.
    pub fn at(&self, scheme: &str, port: u16, path: &str) -> Url {
        Url { scheme: scheme.into(), host: self.host.clone(), port, path: path.into() }
    }

    /// Resolves what a machine gives as the address of its camera: complete, or a path.
    pub fn join(&self, s: &str) -> Result<Url, Fault> {
        if s.contains("://") {
            return Url::parse(s, &self.scheme);
        }
        let path = if s.starts_with('/') { s.to_string() } else { format!("{}/{}", self.path.split('?').next().unwrap_or("").rsplit_once('/').map(|x| x.0).unwrap_or(""), s) };
        Ok(Url { path, ..self.clone() })
    }

    pub fn loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost") || self.host.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback() || a.is_unspecified())
    }

    pub fn same_host(&self, o: &Url) -> bool {
        self.host.eq_ignore_ascii_case(&o.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_leave_the_address() {
        let t = split_secrets("rtsp://admin:p%40ss@w0rd@10.0.0.9:554/live?channel=1&pwd=abc&x=2");
        assert_eq!(t.address, "rtsp://10.0.0.9:554/live?channel=1&pwd={geheim}&x=2");
        assert_eq!((t.user.as_deref(), t.password.as_deref()), (Some("admin"), Some("p@ss@w0rd")));
        assert_eq!(t.query, [("pwd".to_string(), "abc".to_string())]);
        // a second pass finds nothing more
        assert_eq!(split_secrets(&t.address).address, t.address);
        assert!(split_secrets(&t.address).query.is_empty());
        let u = Url::parse(&t.address, "http").unwrap();
        let s = Secret { query: t.query.into_iter().collect(), ..Default::default() };
        assert_eq!(u.path_with(&s), "/live?channel=1&pwd=abc&x=2");
        assert!(!u.shown().contains("abc") && u.shown().contains("channel=1"));
        // even an address that slipped through with a password is shown without it
        assert!(!Url::parse("http://u:geheim1@h/v?token=T0K", "http").unwrap().shown().contains("geheim1"));
        assert!(!Url::parse("http://h/v?token=T0K", "http").unwrap().shown().contains("T0K"));
    }

    #[test]
    fn addresses_parse_or_say_why_not() {
        let u = Url::parse("192.168.1.5:8080/?action=stream", "http").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.path.as_str(), u.shown().as_str()), ("192.168.1.5", 8080, "/?action=stream", "http://192.168.1.5:8080/?action=stream"));
        assert_eq!(Url::parse("rtsps://p1.local/x", "http").unwrap().port, 322);
        assert_eq!(Url::parse("[fe80::1]:81", "http").unwrap().authority(), "[fe80::1]:81");
        assert_eq!(Url::parse("http://h?x=1", "http").unwrap().path, "/?x=1");
        for (bad, word) in [("", "keine Adresse"), ("ftp://h/", "ftp"), ("http://h:99999/", "Port"), ("http://h:0/", "Port"), ("http:///x", "Rechnername"), ("http://a b/", "Leerzeichen"), ("fe80::1", "Klammern"), ("http://[fe80::1/", "Klammer")] {
            match Url::parse(bad, "http") {
                Err(Fault::Config(t)) => assert!(t.contains(word), "{bad}: {t}"),
                r => panic!("{bad}: {r:?}"),
            }
        }
    }

    #[test]
    fn camera_paths_of_a_machine_resolve() {
        let m = Url::parse("http://m1.local:7125", "http").unwrap();
        assert_eq!(m.at("http", 80, "/").join("/webcam/?action=stream").unwrap().shown(), "http://m1.local/webcam/?action=stream");
        assert!(m.join("http://localhost:8080/?a=1").unwrap().loopback());
        assert!(!m.join("http://10.0.0.2/x").unwrap().same_host(&m));
        assert!(Url::parse("http://127.0.0.1/", "http").unwrap().loopback());
    }
}
