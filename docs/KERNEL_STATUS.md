# Kernel-Status und Ausbauplan

Ziel: mindestens 250.000 produktive Zeilen Kernel-Code. „Produktiv“ heißt handgeschrieben,
kompiliert und von einem ausgelieferten Programm erreichbar. Diese Datei hält die Zählmethode, den
gemessenen Stand und den Plan fest. Der technische Verlauf der Etappen steht in
[KERNEL_ROADMAP.md](KERNEL_ROADMAP.md).

Die Zeilenzahl belegt weder geometrische Korrektheit noch Creo-Niveau. Dafür zählen die Tests und
die Abnahmekriterien unten.

## Zählmethode

```bash
python3 tools/kernel_loc.py --write
```

- `--files` zeigt jede Datei, `--dead` jede nicht gezählte ungenutzte Funktion,
  `--root <Verzeichnis>` zählt einen anderen Stand mit derselben Methode.
- **Eingeschlossen**: alles unter `src/kernel` sowie aus `src/model`, `src/sketch` und `src/draft`
  nur die Dateien mit Kernel-Aufgaben. Die Zuordnung steht in `tools/kernel_areas.json`. Eine neue
  Datei in `src/kernel` ohne Bereich bricht die Zählung ab.
- **Dateityp**: nur `.rs`.
- **Ausgeschlossen**: Oberfläche (`src/app`), Baugruppen, Zeichnungen, Mechanismen, Schweißen,
  Simulation, Slicer, CAM, Leiterplatten, `tests/`, `examples/`, `src/bin`, `vendor/`, Fremdcrates.
- **Zeile**: enthält nach dem Entfernen von Zeilen- und Blockkommentaren noch Code. Zeilen nur mit
  Klammern zählen mit.
- **Tests**: `#[cfg(test)]`-Blöcke zählen nicht.
- **Ungenutzter Code**: Das Skript baut unter `target/kernel-usage` eine Prüf-Crate, in der die
  Bibliothek und die drei Programme (`solidwork`, `solidwork-cli`, `solidwork-mcp`) private Module
  sind. Was `main` nicht erreicht, meldet rustc als `dead_code`, auch hinter
  `#[allow(dead_code)]`, und es zählt nicht.

Grenzen der Methode: Kopierten oder künstlich aufgeteilten Code erkennt sie nicht, das bleibt Sache
der Durchsicht. Ungenutzte Trait-Implementierungen meldet rustc nicht. Code hinter
`cfg(target_os)` zählt so, wie das messende System ihn baut (hier macOS).

Änderungen an der Methode: bisher keine. Jede künftige wird hier eingetragen und mit `--root` auf
den vorherigen Stand angewandt.

## Stand

<!-- kernel_loc:begin -->
| Bereich | Produktive Zeilen | Fertig implementiert | Getestet | Offene Arbeit |
|---|---:|---|---|---|
| Numerik und Prädikate | 2.124 | adaptive orient/incircle-Prädikate, SVD/QR, Quadratur, BVH, konvexe Hüllen | 40 Modultests | robuste 3D-Prädikate im Boolean nutzen, Intervallarithmetik, dünnbesetzte Löser |
| Analytische Kurven und Flächen | 678 | Ebene, Zylinder, Kegel, Kugel, Torus, Gerade, Kreis, Ellipse, exakter Versatz | 10 Modultests | exakte Rotations- und Extrusionsflächen von Splines (heute Polylinien), Regelflächen, Schraubflächen |
| NURBS und Freiform | 977 | Auswertung, Interpolation, Teilkurven, G2/G3-Ecken | 16 Modultests | Freiformflächen als B-rep-Fläche im Produktpfad, Lofts, Sweeps, Approximation mit Fehlerschranke |
| Schnitt, Projektion, Kurvenverfolgung | 2.197 | analytische Schnitte, Marching, getrimmte Flächen, Kurvengraph | 58 Modultests; tests/ssi_kernel.rs | NURBS–NURBS mit garantierten Zweigen, Berührschnitte, Kurve–Fläche exakt |
| B-rep-Topologie und Körperaufbau | 2.139 | Extrusion und Rotation exakt; Sweep, Loft, Schraube nur als Polygone | 12 Modultests; tests/exact_booleans.rs | exakte Sweeps, Lofts und verjüngte Extrusionen, Schalen als eigene Topologiestufe, vollständige Invariantenprüfung |
| Booleans | 2.050 | exakt für analytische Flächen, auch mit mehreren sich berührenden Körpern je Teil; Polygon-CSG als Rückfall | 26 Modultests; tests/brep_boolean.rs | Freiformflächen, nicht-mannigfaltige Ergebnisse, Netze unveränderter Flächen wiederverwenden |
| Heilung und Toleranzen | 1.302 | lose Flächen zu Körpern nähen: Lücken und Splitterkanten bis 0,01 mm schließen, T-Stöße teilen, Nähte entfernen, Flächen ausrichten, Fehler mit Ort; Ecken nach Polygon-Booleans auf exakte Flächen setzen | 9 Modultests; tests/step_heal.rs, tests/exact_booleans.rs | Toleranz je Ecke und Kante im Körper, Splitterflächen, fehlende Flächen ergänzen, geschlossene Freiformflächen mit Naht |
| Rundungen und Fasen | 450 | konstante Rundung und Fase an geraden und kreisförmigen Kanten exakt; Rundungen, die sich treffen: Kugelecke, Gehrung, tangentialer Übergang | 9 Modultests; tests/exact_rounds.rs, tests/brep_boolean.rs | Ecken mit verschiedenen Radien oder aus Innen- und Außenkanten, Eckfase, variable und volle Rundungen, Kanten zwischen beliebigen Flächen |
| Versatz, Schale, Schräge | 364 | Schale (innen, außen, Dicke je Fläche) und Formschräge exakt, solange keine Fläche verschwindet | 7 Modultests; tests/exact_shell_draft.rs, tests/shell_options.rs | verschwindende und sich teilende Flächen, ausgeschlossene Flächen, Aufdicken von Sammelflächen |
| Tessellation und Netze | 1.629 | wasserdichte Netze exakter Körper, Constrained Delaunay, Netzreduktion | 17 Modultests | krümmungsgesteuerte Freiformnetze, inkrementelle Neuvernetzung, Qualitätsgarantien |
| Parametrik, Regeneration, Referenzen | 9.391 | KE-Folge, Beziehungen, Muster, Referenzen über Erzeugerschlüssel | 1 Modultests; tests/topological_naming.rs, tests/reference_owners.rs, tests/regen_cache.rs | Topologieabbildung durch exakte Booleans (geteilt, vereint), Abhängigkeitsgraph statt linearer Folge |
| Skizzen und Bedingungslöser | 1.389 | Levenberg–Marquardt für 2D-Skizzen, geschlossene Profile | 2 Modultests; tests/sketch_and_patterns.rs | Zerlegung in Teilsysteme, Freiheitsgrad- und Konfliktdiagnose, 3D-Skizzen |
| CAD-Import und -Export | 2.702 | STEP-Import als exakter Körper, auch mehrere sich berührende (Netz als Rückfall), STEP-Export mit exakten Flächen | 11 Modultests; tests/step_heal.rs, tests/step_exact.rs, tests/export_formats.rs | Export sich berührender Körper mit exakten Flächen, IGES- und SAT-Flächen, AP242-PMI |
| Direktmodellierung, Blech, Flächen | 3.181 | Flächen verschieben, Blech mit Abwicklung, Sammelflächen – alle auf Polygonen | 0 Modultests; tests/flex_direct.rs, tests/sheetmetal.rs, tests/surface_features.rs | auf exakte Körper umstellen (`brep::offset::with_surfaces` ist die Grundlage) |
| Analyse und Ansichten | 823 | Masseneigenschaften und Querschnitte auf exakten Flächen, verdeckte Kanten | 3 Modultests; tests/analysis.rs | exakte Silhouetten, Krümmungs- und Wandstärkenanalyse auf B-rep |
| **Summe** | **31.396** | | 221 Modultests | Ziel 250.000 (12.6 %) |

Nicht gezählt: 4.087 Zeilen unbenutzter Code, 3.901 Zeilen Testcode in denselben Dateien. Physische Zeilen der Dateien: 45.322.
<!-- kernel_loc:end -->

„Fertig implementiert“ beschreibt, was heute im Produktpfad läuft, nicht den vollen Umfang des
Bereichs.

## Verlauf

| Datum | Schritt | Produktive Zeilen | Änderung |
|---|---|---:|---:|
| 2026-12-23 | Ausgangsstand | 28.171 | |
| 2026-12-23 | Schale und Formschräge auf exakten Körpern (`brep::offset`) | 28.647 | +476 |
| 2026-12-23 | Heilung und exakter STEP-Import (`brep::heal`, `step_import::exact`), Schnitte an runden Rändern (`ssi::trim`) | 30.521 | +1.874 |
| 2026-12-24 | Mehrere sich berührende Körper je Teil (`brep::lumps`), Schnitte längs fremder Kanten und an sehr niedrigen Wänden (`brep::boolean`) | 30.884 | +363 |
| 2026-12-24 | Rundungen, die sich in Ecken treffen (`brep::blendnet`), Netz längs der Mantellinien (`tess::ruled`) | 31.396 | +512 |

## Befund zum Ausgangsstand

4.550 Zeilen in den Kernel-Dateien sind geschrieben und getestet, aber von keinem Programm
erreichbar. Die größten Posten: `spline.rs` (904), `mesh.rs` (690), `polygon2d.rs` (530),
`roots.rs` (481), `hull.rs` (267), `intersect.rs` (252), `brep/primitives.rs` (229),
`brep/geom.rs` (223). Sie zählen erst, wenn ein KE, ein Import oder eine Analyse sie braucht. Es
wird nichts nur deshalb angeschlossen, damit es zählt.

## Ausbauplan

Die Spalte „Zielgröße“ ist eine **Schätzung**, kein vorhandener Code. Sie verteilt das Ziel auf
Bereiche, in denen ein parametrischer CAD-Kernel tatsächlich Funktionalität braucht.

| Bereich | Zielgröße (Schätzung) | Wesentlicher Umfang | API | Abnahme |
|---|---:|---|---|---|
| Numerik und Prädikate | 12.000 | exakte 3D-Prädikate, Intervalle, dünnbesetzte Löser, Nullstellen mit Garantie | `kernel::{predicates, linalg, roots}` | Vorzeichen stimmen bei entarteten Lagen mit rationaler Rechnung überein |
| Analytische Kurven und Flächen | 14.000 | Regel-, Schraub-, Rotations- und Extrusionsflächen exakt, Versatzflächen, Umparametrierung | `brep::geom` | Punkt → Parameter → Punkt unter 1e-9; Ableitungen gegen Differenzen |
| NURBS und Freiform | 24.000 | Knoten- und Gradalgebra, Loft, Sweep, Gordon- und Randflächen, Approximation, Stetigkeit G0–G3 | `kernel::spline`, `kernel::freeform` | Approximationsfehler gemessen und unter Vorgabe; Stetigkeit an Nähten geprüft |
| Schnitt, Projektion, Kurvenverfolgung | 20.000 | alle Flächenpaare einschließlich NURBS, Berührfälle, alle Zweige, Projektion auf Flächen | `kernel::ssi` | jeder Zweig gefunden (Vergleich mit dichter Abtastung); Kurve auf beiden Flächen |
| B-rep-Topologie und Körperaufbau | 14.000 | Schalen, Drähte, Sammelflächen, Euler-Operatoren, exakter Sweep und Loft | `brep::{topo, make}` | `validate` prüft alle Invarianten; Volumina gegen Formeln |
| Booleans | 18.000 | Freiform, nicht-mannigfaltige Ergebnisse, mehrere Werkzeuge, Wiederverwendung | `brep::boolean` | V(A∪B) + V(A∩B) = V(A) + V(B); Zufallstests gegen den Polygon-Kernel |
| Heilung und Toleranzen | 16.000 | Toleranz je Element, Nähen, Splitter, Lücken, Flächenvereinfachung | `brep::heal` | defekte Importe werden geschlossen oder mit Ort des Fehlers abgelehnt |
| Rundungen und Fasen | 24.000 | rollende Kugel auf beliebigen Flächen, variable Radien, Eckflächen, Überlauf an Kanten | `brep::blend` | Tangentialität an beiden Rändern; Radius im Querschnitt |
| Versatz, Schale, Schräge | 12.000 | verschwindende Flächen, Aufdicken, Schräge mit Trennkurve, Freiformversatz | `brep::offset` | Wanddicke überall gemessen gleich Vorgabe |
| Tessellation und Netze | 14.000 | Freiformnetze mit Sehnenfehler, inkrementell, Netz → B-rep | `brep::tess`, `kernel::mesh` | wasserdicht; Sehnenfehler unter Vorgabe |
| Parametrik, Regeneration, Referenzen | 20.000 | Abhängigkeitsgraph, Topologieabbildung über alle Operationen, Fehlerbehandlung | `model::{regen, features}` | Referenzen überleben Maß- und Skizzenänderungen |
| Skizzen und Bedingungslöser | 12.000 | Zerlegung, Diagnose, Splines, 3D-Skizzen | `sketch::solver` | Freiheitsgrade korrekt; Konflikte benannt |
| CAD-Import und -Export | 24.000 | STEP AP203/214/242 als B-rep, IGES, SAT, Baugruppenstruktur | `model::{step_import, step_export}` | Hin- und Rückweg erhält Volumen, Flächentypen und Topologie |
| Direktmodellierung, Blech, Flächen | 14.000 | Fläche verschieben, ersetzen, entfernen; Blech und Sammelflächen exakt | `model::{flex, sheet, surfaces}` | Ergebnis gleich dem parametrisch neu aufgebauten Teil |
| Analyse und Ansichten | 14.000 | exakte Silhouetten, Wandstärke, Krümmung, Durchdringung | `model::massprops`, `kernel::hlr` | gegen Formeln und dichte Abtastung |
| **Summe** | **252.000** | | | |

### Wie belastbar ist die Schätzung?

Die bisherigen Etappen sprechen dagegen, dass dieser Umfang 250.000 Zeilen braucht:

- Die Roadmap schätzte alle acht Etappen vor ihrem Bau zusammen auf etwa 33.000 bis 46.000 Zeilen.
- Exakte Schale und Formschräge samt Einbindung brauchten 476 Zeilen.

Fällt ein Bereich fertig und getestet kleiner aus als geplant, bleibt er kleiner. Die Differenz wird
dann durch weitere Funktionen gedeckt, die ein KE oder ein Import braucht, oder das Ziel bleibt
offen. Aufgefüllt wird nicht.

### Bedingungen für jeden Schritt

1. Der Code ist im selben Schritt von einem KE, Import, Export oder einer Analyse aus erreichbar.
2. Tests prüfen gegen Formeln oder ein unabhängiges zweites Verfahren.
3. Was nicht lösbar ist, liefert einen Fehler mit Ort und Grund oder fällt auf den Polygon-Kernel
   zurück, nie einen falschen Körper.
4. `cargo test` bleibt grün, ohne neue Warnungen.
5. Danach `python3 tools/kernel_loc.py --write` und eine Zeile im Verlauf.

### Nächste Schritte

1. **Toleranz je Ecke und Kante** (Etappe 4, Rest): im Körper gespeichert und von den Booleans
   beachtet.
2. **Verschwindende Flächen beim Versatz** (Etappe 6, Rest).
3. **STEP-Export sich berührender Körper** (Etappe 8, Rest): sie werden heute als Facetten
   geschrieben, weil der Export auf den verschweißten Polygonen arbeitet.
4. **Übrige Ecken und variable Rundungen** (Etappe 5, Rest): verschiedene Radien in einer Ecke,
   Innen- und Außenkanten zusammen, Eckfase.
