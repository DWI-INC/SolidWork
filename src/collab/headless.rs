//! A host without a window: `solidwork --serve`. It keeps the project, checks and records every
//! change and is controlled by a few commands on its standard input.

use super::entity::{new_uid, now_ms};
use super::meta::*;
use super::project::{Project, Root};
use super::proto::{Admin, Reply};
use super::roles;
use super::server::{host_table, saved, sessions_dir, stamp, Core, Options, Saved, Server, Setup};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const HELP: &str = "\
solidwork --serve <Datei.swprt|Datei.swasm> [Optionen]   ein Projekt teilen
solidwork --serve --resume <Kennung|Ordner> [Optionen]   eine Sitzung fortsetzen
solidwork --serve --list                                 gespeicherte Sitzungen zeigen

Optionen:
  --name <Text>            Name der Sitzung (sonst der des Projekts)
  --host <Text>            Name, unter dem der Host erscheint (sonst: Server)
  --port <Zahl>            Port (sonst 47800)
  --bind <Adresse>         nur auf dieser Adresse annehmen
  --password-file <Datei>  Passwort aus der ersten Zeile dieser Datei
  --role <Rolle>           Rolle neuer Teilnehmer (sonst engineer)
  --max <Zahl>             höchstens so viele Teilnehmer (sonst 12)
  --open                   ohne Zustimmung einlassen
  --no-announce            nicht im Netzwerk anzeigen
  --public                 auch Verbindungen von außerhalb des lokalen Netzwerks annehmen

Befehle während des Betriebs:
  einladen [Rolle] [Minuten]   teilnehmer   zulassen <Name>   sichern   protokoll   stand   ende";

static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn catch_signals() {
    extern "C" fn on(_: libc::c_int) {
        STOP.store(true, Relaxed);
    }
    // SAFETY: the handler only stores into an atomic, which is allowed in a signal handler
    unsafe {
        libc::signal(libc::SIGINT, on as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on as *const () as libc::sighandler_t);
    }
}
#[cfg(not(unix))]
fn catch_signals() {}

/// What was asked for on the command line.
#[derive(Default, Debug)]
struct Args {
    file: Option<PathBuf>,
    resume: Option<String>,
    list: bool,
    name: Option<String>,
    host: Option<String>,
    password: Option<PathBuf>,
    role: Option<String>,
    max: Option<usize>,
    open: bool,
    o: Options,
}

impl Args {
    fn parse(l: Vec<String>) -> Result<Args, String> {
        let mut a = Args::default();
        let mut it = l.into_iter();
        while let Some(x) = it.next() {
            let mut val = || it.next().ok_or(format!("Nach {x} fehlt ein Wert."));
            match x.as_str() {
                "--resume" => a.resume = Some(val()?),
                "--name" => a.name = Some(val()?),
                "--host" => a.host = Some(val()?),
                "--password-file" => a.password = Some(val()?.into()),
                "--role" => a.role = Some(val()?),
                "--port" => a.o.port = val()?.parse().map_err(|_| "Der Port ist keine Zahl.")?,
                "--bind" => a.o.bind = val()?.parse().map_err(|_| "Die Adresse ist ungültig.")?,
                "--max" => a.max = Some(val()?.parse().map_err(|_| "Die Anzahl ist keine Zahl.")?),
                "--list" => a.list = true,
                "--open" => a.open = true,
                "--no-announce" => a.o.announce = false,
                "--public" => a.o.public = true,
                f if !f.starts_with('-') && a.file.is_none() => a.file = Some(f.into()),
                _ => return Err(format!("Unbekannt: {x}\n\n{HELP}")),
            }
        }
        if !a.list && a.file.is_some() == a.resume.is_some() {
            return Err(HELP.into());
        }
        Ok(a)
    }
}

/// Reads a part or an assembly from its file.
pub fn load(p: &Path) -> Result<Project, String> {
    let s = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let bad = |e: serde_json::Error| format!("{}: {e}", p.display());
    let root = match p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        crate::filetypes::ASSEMBLY | "pfasm" => Root::Asm(serde_json::from_str(&s).map_err(bad)?),
        crate::filetypes::PART | "pfprt" => {
            let m: crate::model::features::ModelData = serde_json::from_str(&s).map_err(bad)?;
            Root::Part(crate::model::regen::anchor_references(&m).0)
        }
        _ => return Err("Bitte ein Teil (.swprt) oder eine Baugruppe (.swasm) angeben.".into()),
    };
    Ok(Project::new(root, vec![]))
}

fn find(what: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(what);
    if p.join("journal.log").is_file() {
        return Ok(p);
    }
    let l: Vec<Saved> = sessions_dir().map(|d| saved(&d)).unwrap_or_default().into_iter().filter(|s| s.id.starts_with(what) || s.name == what).collect();
    match &l[..] {
        [s] => Ok(s.dir.clone()),
        [] => Err(format!("Es gibt keine Sitzung „{what}“ (siehe --list).")),
        _ => Err(format!("„{what}“ passt auf mehrere Sitzungen (siehe --list).")),
    }
}

/// Runs until the session is ended or the program is asked to stop.
pub fn serve(args: Vec<String>) -> Result<(), String> {
    let a = Args::parse(args)?;
    if a.list {
        for s in sessions_dir().map(|d| saved(&d)).unwrap_or_default() {
            println!("{}  {}  {}  {}{}", s.id, stamp(s.time), s.name, s.project, if s.ended { "" } else { "  (nicht beendet)" });
        }
        return Ok(());
    }
    catch_signals();
    let table = host_table()?;
    let mut server = Server::start(a.o.clone(), &table)?;
    let id = match (&a.file, &a.resume) {
        (Some(f), _) => {
            let p = load(f)?;
            let password = a.password.as_ref().map(|f| std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))).transpose()?.map(|s| s.lines().next().unwrap_or_default().to_string());
            if password.as_ref().is_some_and(|p| p.chars().count() < 6) {
                return Err("Das Passwort braucht mindestens sechs Zeichen.".into());
            }
            let role = a.role.clone().unwrap_or_else(|| "engineer".into());
            if role == roles::HOST || !roles::default_roles().iter().any(|r| r.id == role) {
                return Err(format!("Die Rolle „{role}“ gibt es nicht. Möglich: {}", roles::default_roles().iter().filter(|r| r.id != roles::HOST).map(|r| r.id.clone()).collect::<Vec<_>>().join(", ")));
            }
            let me = new_uid();
            let host = Person { id: me.clone(), name: a.host.clone().unwrap_or_else(|| "Server".into()), color: COLORS[0], role: roles::HOST.into(), state: PersonState::Member, team: String::new(), joined: now_ms(), seen: now_ms() };
            let session = Session { name: a.name.clone().unwrap_or_else(|| p.name().into()), host: me, paused: false, chat: true, voice: true, strict: true, default_role: role, approval: !a.open, max_people: a.max.unwrap_or(12).clamp(2, 40), checkpoint_min: 30 };
            server.open(&p, Setup { session, host, password, keep: Some(sessions_dir().ok_or("Kein Ordner für Sitzungen.")?) }, table)?.0
        }
        (_, Some(r)) => server.resume(&find(r)?, &table, None)?.0,
        _ => unreachable!("checked by Args::parse"),
    };
    println!("Sitzung {id} läuft auf Port {}.", server.addr.port());
    for l in server.addresses() {
        println!("  erreichbar unter {l}");
    }
    // somebody has to be able to manage it from a window
    println!("Einladung für die Verwaltung (eine Person, 60 Minuten):");
    command(&server, &id, "einladen admin 60");
    let (tx, rx) = channel::<String>();
    let _ = std::thread::Builder::new().name("console".into()).spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    let mut open = true;
    while !STOP.load(Relaxed) && server.running(&id) {
        let wait = Duration::from_millis(300);
        let line = if open { rx.recv_timeout(wait) } else { std::thread::sleep(wait); Err(RecvTimeoutError::Timeout) };
        match line {
            Ok(l) if l.trim() == "ende" => {
                server.with(&id, |c| c.command(Admin::End));
                break;
            }
            Ok(l) => command(&server, &id, l.trim()),
            // started as a service: no input, only signals
            Err(RecvTimeoutError::Disconnected) => open = false,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    server.stop(&id);
    println!("Beendet. Fortsetzen: solidwork --serve --resume {id}");
    Ok(())
}

fn command(server: &Server, id: &str, l: &str) {
    let mut w = l.splitn(2, ' ');
    let (cmd, rest) = (w.next().unwrap_or_default(), w.next().unwrap_or_default().trim().to_string());
    let show = |r: Option<Option<Reply>>| match r.flatten() {
        Some(Reply::Invite { short, long, until }) => println!("  {short}\n  {long}\n  gültig bis {}", stamp(until)),
        Some(Reply::Lines(l)) => l.iter().for_each(|l| println!("{l}")),
        Some(Reply::Ok(t) | Reply::Error(t)) => println!("{t}"),
        _ => {}
    };
    match cmd {
        "" => {}
        "einladen" => {
            let mut p = rest.split_whitespace();
            let role = p.next().unwrap_or("engineer").to_string();
            let minutes = p.next().and_then(|m| m.parse().ok()).unwrap_or(60);
            show(server.with(id, move |c| c.command(Admin::Invite { role, minutes, uses: 1, direct: true })));
        }
        "teilnehmer" => {
            for (p, on) in server.with(id, |c: &mut Core| c.everybody()).unwrap_or_default() {
                println!("{}  {}  {}", p.name, p.role, match (p.state, on) { (PersonState::Waiting, _) => "wartet auf Zustimmung", (_, true) => "verbunden", _ => "nicht verbunden" });
            }
        }
        "zulassen" => {
            let n = rest.clone();
            let ok = server.with(id, move |c| c.admit(&n)).unwrap_or(false);
            println!("{}", if ok { format!("{rest} ist eingelassen.") } else { format!("Niemand namens „{rest}“ wartet.") });
        }
        "sichern" => {
            show(server.with(id, |c| c.command(Admin::Backup)));
            println!("Die Sicherung läuft, siehe „protokoll“.");
        }
        "protokoll" => show(server.with(id, |c| c.command(Admin::Log))),
        "stand" => {
            if let Some((seq, rev, n)) = server.with(id, |c| (c.auth.seq, c.auth.rev, c.everybody().iter().filter(|p| p.1).count())) {
                println!("Revision {rev}, Eintrag {seq}, {n} verbunden");
            }
        }
        _ => println!("{HELP}"),
    }
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_checked() {
        let p = |l: &[&str]| Args::parse(l.iter().map(|s| s.to_string()).collect());
        let a = p(&["x.swasm", "--port", "5000", "--no-announce", "--max", "7"]).unwrap();
        assert_eq!((a.o.port, a.o.announce, a.max, a.o.public), (5000, false, Some(7), false));
        assert!(p(&[]).is_err() && p(&["x.swprt", "--resume", "y"]).is_err() && p(&["x.swprt", "--port"]).is_err() && p(&["x.swprt", "--port", "z"]).is_err() && p(&["--weiter"]).is_err());
        assert!(p(&["--list"]).unwrap().list);
    }
}
