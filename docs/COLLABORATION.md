# Zusammenarbeit im lokalen Netzwerk

Mehrere Personen arbeiten gleichzeitig am selben Projekt, jede in ihrem eigenen SolidWork. Ein Rechner ist
der Host: Er nimmt Änderungen an, prüft sie, bringt sie in eine Reihenfolge und verteilt sie. Alles läuft ohne
Internet, Cloud, Konto oder Telemetrie. Die Anforderungen stehen in `docs/COLLABORATION_SPEC.md`.

## Bedienung

- **Starten:** Projekt öffnen, Reiter *Zusammenarbeit* ▸ *Zusammenarbeit starten*. Geteilt wird das offene Teil
  oder die offene Baugruppe mit ihrer Zeichnung.
- **Beitreten:** *Beitreten* auf der Startseite oder im Reiter: aus der Liste im Netzwerk, mit Einladungscode
  (auch als QR-Code) oder mit der Adresse des Hosts.
- **Arbeitsbereich** (⇧⌘K): Teilnehmer, Aufgaben, Chat, Sprache, Anmerkungen, Prüfungen, Versionen, Konflikte,
  Verlauf.
- **Sprache:** Beim Betreten eines Kanals ist das Mikrofon aus. ⇧⌘U schaltet es ein oder aus, Q hält man beim
  Sprechen. Beides lässt sich in den Einstellungen ändern. Es wird nichts aufgezeichnet.
- **Beenden:** Endet die Sitzung, behält jeder das Projekt als eigene Kopie. Der Host kann sie später fortsetzen.

### Ohne Fenster

```
solidwork --serve Projekt.swasm --name "Flugzeug" --password-file passwort.txt
solidwork --serve --list
solidwork --serve --resume <Kennung>
```

Der Start gibt eine Einladung mit der Rolle *Administrator* aus. Befehle auf der Eingabe: `einladen [Rolle]
[Minuten]`, `teilnehmer`, `zulassen <Name>`, `sichern`, `protokoll`, `stand`, `ende`. SIGINT und SIGTERM halten den
Host sauber an.

## Aufbau

```
Fenster (src/app/collab)                 Host (src/collab/server.rs)
  App ── vergleicht das offene Modell      Netzfaden: QUIC, Anmeldung, Sprache, Zeiger
  │      mit der letzten Fassung            │
  Live ─ Replica (bestätigt + unterwegs)    Sitzungsfaden: Authority
  │                                         │   Rechte, Sperren, Zusammenführen, Rückgängig
  Client (Netzfaden, Wiederkehr) ◄─ QUIC ─► │   Validator: regeneriert, was betroffen ist
                                            └ Journal (fsync) + Schnappschüsse + Dateien nach Prüfsumme
```

| Datei | Aufgabe |
|---|---|
| `entity.rs`, `project.rs` | Dokumente als einzelne Einträge mit bleibenden Kennungen, und zurück |
| `authority.rs` | entscheidet über jede Änderung; ohne Netzwerk, deshalb einzeln prüfbar |
| `validate.rs` | regeneriert betroffene Teile und Komponenten außerhalb des Sitzungsfadens |
| `journal.rs` | fortlaufendes Protokoll, Schnappschüsse, Wiederherstellung, große Dateien |
| `policy.rs`, `roles.rs`, `locks.rs` | wer was darf, sieht und gerade bearbeitet |
| `auth.rs`, `proto.rs`, `server.rs`, `client.rs`, `discovery.rs` | Anmeldung, Nachrichten, Verbindung, Suche |
| `replica.rs` | Stand eines Teilnehmers mit unbestätigten Änderungen und Entwürfen |
| `compare.rs` | Unterschiede, Verzweigungen, Zusammenführen |
| `voice.rs` | Sprache: Opus, Puffer, Echo- und Geräuschunterdrückung |
| `headless.rs` | Host ohne Fenster |

### Einträge und Änderungen

Ein Teil besteht aus einem Kopf (`D/<Dokument>`), KEs (`d/<Dokument>/f/<Nr>`), Parametern (`p`), Feldern (`x`); eine
Baugruppe zusätzlich aus Komponenten (`c`), eine Zeichnung aus Blättern (`s`) und Elementen (`e`). Alles andere
(Personen, Aufgaben, Nachrichten, Prüfungen …) liegt als `m/<Art>/<Kennung>` im selben Strom.

Eine Änderung (`Txn`) hat eine eindeutige Kennung, nennt zu jedem Eintrag die Fassung, auf der sie beruht, und
gilt ganz oder gar nicht. Der Host

1. erkennt eine doppelt gesendete Änderung an ihrer Kennung und bestätigt sie nur noch einmal,
2. prüft Rechte, Sperren, eingefrorene Bereiche und Verweise,
3. führt Änderungen an verschiedenen Feldern desselben Eintrags zusammen; dieselben Felder sind ein Konflikt,
   es gewinnt nicht einfach der Letzte,
4. regeneriert die betroffenen Teile und lehnt ab, was ein KE neu fehlschlagen lässt,
5. schreibt sie mit fsync ins Protokoll und verteilt sie erst danach.

Zwei Zähler: `seq` zählt jeden Eintrag, `rev` nur Änderungen am Modell. Eine Prüfsumme über alle Einträge geht mit
jeder Änderung mit; passt sie nicht, holt der Teilnehmer den Stand neu.

### Ohne Verbindung

Eine Unterbrechung bis 15 Sekunden wird überbrückt: Unbestätigte Änderungen werden erneut gesendet und normal
geprüft. Dauert sie länger, wird das, was danach entstanden ist, zum **Entwurf**. Er wird nie von selbst gesendet,
sondern liegt unter *Konflikte* mit einer Gegenüberstellung, bis man ihn übernimmt oder verwirft. Entwürfe
überstehen auch einen Absturz.

### Sicherheit

- TLS 1.3 über QUIC; der Host weist sich mit einem eigenen Zertifikat aus, dessen Fingerabdruck im langen
  Einladungscode steht und in *Sitzung verwalten* verglichen werden kann.
- Passwort und Einladungen werden nie übertragen: Beide Seiten beweisen sich gegenseitig, dass sie das Geheimnis
  kennen (wie SCRAM), gebunden an genau diese Verbindung. Gespeichert ist nur ein Prüfwert.
- Fehlversuche werden gebremst, Größe und Zahl der Nachrichten sind begrenzt, Rechte prüft allein der Host.
- Verbindungen von außerhalb des lokalen Netzwerks lehnt der Host ab, solange er nicht mit `--public` läuft.
- Angehängte Dateien werden nur gespeichert, nie geöffnet.

Als Kryptografie dient `ring`. rustls kennzeichnet es als veraltet, weil es keinen Schlüsseltausch gegen
Quantenrechner bietet; die Alternative braucht auf jeder Plattform CMake und einen C-Compiler.

## Plan und Stand

Abhängigkeiten: 1 → 2 → 3 → 4 → (5, 6) → (7, 8, 9) → 10 → 11 → 12 → 13.

Zeichen: ✔ automatisch geprüft, ○ gebaut und am Bildschirm oder von Hand angesehen, ◐ teilweise, – nicht enthalten.

| Phase | Inhalt | Stand | Geprüft durch |
|---|---|---|---|
| 1 | bleibende Kennungen, Dokumente als Einträge und zurück | ✔ | `collab_core`: documents_survive…, a_difference_applied_elsewhere… |
| 2 | Host, Protokoll, Anmeldung, Warteraum, Obergrenze, Einladungen (kurz, lang, QR), Suche, mehrere Sitzungen je Host | ✔ | `collab_net`: only_who_may_gets_in, waiting_room_and_limit, a_session_is_found_in_the_network (von Hand gestartet) |
| 2 | Host ohne Fenster | ✔ | `collab_serve` |
| 3 | Transaktionen, Revisionen, Bestätigung, doppelte Änderungen, Prüfsummen, Nachholen | ✔ | `collab_core`: sent_twice…, random_work…; `collab_net`: five_people_at_once… |
| 3 | Journal, Schnappschüsse, voller Datenträger, zerrissenes Journal | ✔ | `collab_core`: the_host_goes_on_after_a_crash, a_full_disk…; `collab_net`: the_host_crashes… |
| 4 | Sperren, Abhängigkeiten, Konflikte, gleiche Nummern, ungültige Geometrie | ✔ | `collab_core`: locks…, what_others_need…, failing_geometry…, numbers_of_new_features |
| 4 | Rückgängig je Person | ✔ | `collab_core`: undo…; `collab_app`: two_editors… |
| 5 | Rollen, Ausnahmen, Zuständigkeit, Bereiche, Anfragen | ✔ | `collab_core`: everybody_works_only_where_he_may; `collab_net`: forged_messages… |
| 6 | Zeiger, Kameras, Folgen, Vorführen, gemerkte Ansichten, Schnitt und Explosion | ✔ Übertragung, ○ Darstellung | `collab_net`: cameras_and_pointers… |
| 7 | Chat mit Verweisen, Erwähnungen, Suche, Reaktionen, Anheften, Dateien | ✔ | `collab_core`: chat_tasks_reviews; `collab_net`: large_objects… |
| 7 | Anmerkungen an Flächen, veraltete Verweise | ✔ | `collab_app`: the_aircraft_workflow |
| 8 | Sprache: Kanäle, Einzelgespräche, Stummschalten, Echo- und Geräuschunterdrückung | ✔ mit künstlichem Ton, ◐ Geräte | `collab_net`: speech…; `voice`: Modultests |
| 9 | Aufgaben (Liste, Tafel, Zeitplan), Vorlagen, Prüfungen an genau einem Stand, Einfrieren | ✔ Regeln, ○ Darstellung | `collab_core`: chat_tasks_reviews |
| 10 | Versionen, Zurücksetzen, Verzweigen und Zusammenführen, farbiger Vergleich | ✔ | `collab_app`: a_branch…; `compare`: Modultests |
| 11 | Entwürfe ohne Verbindung, Absturz eines Teilnehmers, Sicherung und Rückspielen | ✔ | `collab_app`: work_without…, a_client_that_crashes…; `collab_net`: a_backup… |
| 11 | Übergabe an einen anderen Host, auch gescheitert | ✔ | `collab_app`: the_session_moves…; `collab_net`: a_failed_handover… |
| 11 | Angriffe: Zufallsdaten, gefälschte Nachrichten, Erraten von Passwörtern | ✔ | `collab_net`: hostile_input…, forged_messages… |
| 12 | Schlechte Leitung: 40–60 ms, 4 % Verlust, doppelte und vertauschte Pakete | ✔ | `collab_net`: a_bad_line… |
| 12 | Dauerbetrieb und Speicher | ✔ | `collab_net`: long_run (von Hand gestartet) |
| 12 | Stückliste, Durchdringungen, Messung, Simulation, Konstruktionsregeln teilen; Wissen, Bericht, Suche, Aktivität | ○ | `demo`: every_page_and_button |
| 13 | Ablauf aus Abschnitt 23 mit sechs Programmen | ✔ | `collab_app`: the_aircraft_workflow |

Noch nicht erprobt: zwei echte Rechner nebeneinander, echte Mikrofone und Lautsprecher in einem Gespräch, Windows und
Linux (dort wurde nicht gebaut).

## Gemessene Grenzen

Gemessen am 24. Dezember 2026 auf einem Mac mit 10 Kernen und 16 GB, Host und alle Teilnehmer auf demselben Rechner,
Release-Bau, nebenher liefen andere Übersetzungen. Beispielbaugruppe mit fünf Komponenten; jede Änderung verändert ein
Maß, wird regeneriert, die Baugruppe neu gelöst, und die Zeit läuft vom Absenden bis zur Bestätigung.

| Teilnehmer | alle beigetreten nach | Bestätigung (Mitte) | Bestätigung (95 %) |
|---:|---:|---:|---:|
| 2 | 0,07 s | 17 ms | 41 ms |
| 5 | 0,32 s | 18 ms | 39 ms |
| 10 | 0,86 s | 17 ms | 39 ms |
| 20 | 0,65 s | 17 ms | 19 ms |
| 40 | 1,23 s | 16 ms | 19 ms |

- **Obergrenze:** Die Dialoge lassen 40 Teilnehmer zu; mehr wurde nicht gemessen. Vorgabe sind 12.
- **Die Bestätigung hängt vom Modell ab, nicht von der Zahl der Teilnehmer.** Der Host regeneriert jedes geänderte Teil. Braucht ein
  Teil zwei Sekunden, dauert auch die Bestätigung so lange; die eigene Arbeit läuft währenddessen weiter.
- **Speicher:** 18 349 Änderungen in fünf Minuten mit fünf Teilnehmern: Host und Teilnehmer zusammen 46 MB am Anfang, 54 MB am Ende.
- **Größen:** eine Datei bis 512 MB, ein einzelner Eintrag bis 4 MB (größere Geometrie wandert als Datei), eine
  Änderung bis 20 000 Einträge.
- **Sprache:** nur mit künstlichem Ton gemessen, nicht mit vielen Sprechern zugleich.
- **Firewall:** macOS und Windows fragen beim ersten Start eines Hosts, ob SolidWork eingehende Verbindungen annehmen darf.
  Bis das erlaubt ist, erreicht ihn niemand von außen.

## Nicht enthalten

| Funktion | Grund |
|---|---|
| Fernübertragung der 3D-Ansicht als Bild | Ansichten werden als Kamerastellung geteilt, jeder rechnet sein Bild selbst |
| Fernsteuerung eines anderen Rechners | bewusst nicht gebaut; Mitansehen, Zeigen und Sprache gehen |
| Unterbaugruppen als eigene Dokumente | Baugruppen sind in SolidWork flach; *Bereiche* fassen Komponenten zusammen |
| Dunkle Oberfläche | SolidWork hat zwei helle Designs (Original, Rot); die Zusammenarbeit folgt ihnen |
| Benachrichtigungen außerhalb des Fensters | Hinweise erscheinen im Fenster |
| Exportverbot | Wer ein Modell ansehen darf, hat seine Daten. Der Host kann den Export nur im Programm sperren |
| Sprache über das Internet | die Sitzung ist für das lokale Netzwerk gemacht |

## Bauen

Linux braucht `libasound2-dev` zum Bauen und `libasound2` zum Starten. `scripts/bundle.sh` trägt für macOS die
Begründungen für Mikrofon und lokales Netzwerk ein. Tests: `tests/collab_core.rs` (ohne Netzwerk),
`tests/collab_net.rs` (echte Verbindungen, Störungen), `tests/collab_app.rs` (mehrere vollständige Programme).
Messen: `cargo test --release --test collab_net -- --ignored --nocapture`.
