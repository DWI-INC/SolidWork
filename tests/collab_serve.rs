//! The host without a window as a program of its own: started, joined, stopped by a signal,
//! continued and ended by command.
#![cfg(unix)]

use freo::collab::auth::Code;
use freo::collab::client::{Client, Ev, Login, State, Target};
use freo::collab::entity::*;
use freo::collab::journal::Blobs;
use freo::collab::meta::*;
use freo::collab::proto::*;
use freo::collab::replica::Replica;
use freo::collab::server::saved;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Host {
    p: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Host {
    fn start(home: &Path, args: &[&str]) -> Host {
        let mut p = Command::new(env!("CARGO_BIN_EXE_solidwork")).arg("--serve").args(args).args(["--port", "0", "--bind", "127.0.0.1", "--no-announce"]).env("SOLIDWORK_COLLAB_DIR", home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        let out = p.stdout.take().unwrap();
        std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        Host { input: p.stdin.take().unwrap(), p, lines }
    }
    fn line(&self, what: &str, f: impl Fn(&str) -> bool) -> String {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(60) {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_secs(60)) {
                if f(&l) {
                    return l;
                }
            }
        }
        panic!("{what} fehlt in der Ausgabe");
    }
    fn code(&self) -> Code {
        Code::parse(self.line("die Einladung", |l| l.trim().starts_with("SW-")).trim()).unwrap()
    }
    fn done(mut self) {
        let t = Instant::now();
        while self.p.try_wait().unwrap().is_none() {
            assert!(t.elapsed() < Duration::from_secs(60), "der Host endet nicht");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(self.p.wait().unwrap().success());
    }
}

struct Guest {
    c: Client,
    r: Replica,
    state: State,
}

impl Guest {
    fn join(c: &Code, name: &str) -> Guest {
        let t = Target { addrs: vec![std::net::SocketAddr::new("127.0.0.1".parse().unwrap(), c.port)], print: c.print.map(|p| p.to_vec()), session: None, login: Login::Invite { id: c.id.clone(), secret: c.secret.clone() }, name: name.into(), color: None, team: String::new() };
        Guest { c: Client::start(t, Arc::new(Blobs::temporary().unwrap()), || {}).unwrap(), r: Replica::new("", None), state: State::Connecting }
    }
    fn until(&mut self, f: impl Fn(&Guest) -> bool) {
        let t = Instant::now();
        while !f(self) {
            assert!(t.elapsed() < Duration::from_secs(60), "{:?}", self.state);
            match self.c.wait(Duration::from_millis(50)) {
                Some(Ev::State(s)) => {
                    if s == State::Online {
                        self.c.send(Up::Sync { have: None });
                    }
                    self.state = s;
                }
                Some(Ev::Joined { user, .. }) => self.r.me = user,
                Some(Ev::Down(m)) => drop(self.r.apply(&m)),
                _ => {}
            }
        }
    }
}

#[test]
fn a_host_without_a_window() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("halter.swprt");
    std::fs::write(&file, serde_json::to_string(&freo::app::demo::bracket()).unwrap()).unwrap();
    let home = d.path().join("home");
    let h = Host::start(&home, &[file.to_str().unwrap(), "--name", "Halter"]);
    let mut g = Guest::join(&h.code(), "Anna");
    g.until(|g| g.r.synced);
    let m = Message { id: "eins".into(), chan: GLOBAL.into(), by: g.r.me.clone(), time: now_ms(), text: "da".into(), ..Default::default() };
    let e = freo::collab::project::Edit { key: "m/msg/eins".into(), val: Some(serde_json::json!(m)), after: None, soft: false };
    let t = g.r.edit("Nachricht", vec![e], &Default::default(), &g.c.blobs, false).unwrap().unwrap();
    g.c.send(Up::Txn(t));
    g.until(|g| g.r.pending.is_empty());
    let seq = g.r.seq;
    // stopped like a service: everybody hears of it, and it is all on the disk
    // SAFETY: the process was started here and still runs
    unsafe { libc::kill(h.p.id() as i32, libc::SIGTERM) };
    g.until(|g| !matches!(g.state, State::Online));
    h.done();
    let l = saved(&home.join("sessions"));
    assert!(l.len() == 1 && l[0].seq == seq && !l[0].ended && l[0].name == "Halter", "{l:?}");
    // continued
    let mut h = Host::start(&home, &["--resume", "Halter"]);
    let mut g = Guest::join(&h.code(), "Ben");
    g.until(|g| g.r.synced);
    assert!(g.r.view.get("m/msg/eins").is_some());
    writeln!(h.input, "teilnehmer").unwrap();
    h.line("Ben in der Liste", |l| l.starts_with("Ben") && l.ends_with("verbunden"));
    writeln!(h.input, "ende").unwrap();
    g.until(|g| matches!(g.state, State::Ended(_)));
    h.done();
    assert!(saved(&home.join("sessions"))[0].ended);
    // wrong use is answered, not ignored
    let r = Command::new(env!("CARGO_BIN_EXE_solidwork")).args(["--serve", "--resume", "gibt es nicht"]).env("SOLIDWORK_COLLAB_DIR", &home).output().unwrap();
    assert!(!r.status.success() && String::from_utf8_lossy(&r.stderr).contains("keine Sitzung"));
}
