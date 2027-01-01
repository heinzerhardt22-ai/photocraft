# Objektauswahl per KI – Analyse und Implementierungsplan (Phase 1)

Arbeitsname: „Objektauswahl“. Der Name „AI Select“ gehört einem anderen Hersteller und darf nicht als Funktionsname verwendet werden (Regel 22 der Repo-Regeln).

Status: Entwurf. Grundlage ist der Stand des Repos `storytold/photocraft` (Klon vom 01.01.2027). Die Vorgabe nennt das Programm „AISEC“; gemeint ist PhotoCraft.

## 1. Bestehende Architektur (Befund)

- **Sprache und Oberfläche:** Rust, 24 Crates im Workspace. Die Oberfläche ist `crates/ui-egui` (egui). Canvas-Werkzeuge liegen unter `crates/ui-egui/src/canvas/tools`.
- **Automation:** `crates/automation` mit einem Control-Protokoll (`docs/control-protocol.md`). Es kann Zeigereingaben senden (`ui.pointer`), meldet aber keine Nutzerklicks zurück.
- **Dateidialog als Vorbild:** `crates/ui-egui/src/file_dialog.rs` hält eine Anfrage offen, bis der Nutzer antwortet, und führt danach einen Callback aus. Dasselbe Muster eignet sich für ein Punkt-Werkzeug.
- **Inferenz:** Keine. Die Workspace-Abhängigkeiten enthalten kein ONNX, kein Candle und kein Tract. Ein ONNX-Runtime-Crate wird neu aufgenommen (freigegeben).
- **Rendering und Zoom:** Vorhanden (CPU und GPU). Die Koordinaten für Zoom, Rotation und Ausschnitt müssen für die Maskenrückrechnung noch im Engine-Code genau nachgesehen werden.
- **Masken:** Nichtdestruktive Ebenenmasken sind vorhanden (im Companion genutzt über `layer.layerMask.revealSelection`). Die native Anbindung an die Engine ist noch zu prüfen.

Offen, was ich noch nicht geprüft habe: Undo/Redo-Mechanik der Engine, Speicherverwaltung und Threading im Detail.

## 2. Modellwahl

- **Erster Kandidat: SAM 2.1 tiny** (Meta). Im Companion validiert:
  - Encoder-Eingabe 1×3×1024×1024, Decoder mit Punkt-Prompts.
  - Iris: Python-IoU 0,825. Flächenanteil Python 11,52 %, Rust 11,53 %. Die Rust-Implementierung stimmt also mit Python praktisch überein.
- **Lizenz:** Der Quellcode von SAM 2 ist Apache-2.0. Die Gewichte muss man separat prüfen, bevor sie ausgeliefert werden. Das ist ein offener Punkt.
- **Weitere Kandidaten** (nicht in Phase 1): SAM 3, MobileSAM, EdgeTAM. Sie werden erst nach Benchmarks auf derselben Testbasis verglichen.
- **Face-Parsing** (BiSeNet) und **Matting** (ViTMatte) gehören zu späteren Phasen.

## 3. Betroffene Bereiche (Phase 1)

| Bereich | Neu oder geändert | Zweck |
|---|---|---|
| `crates/ml` (existiert als Platzhalter in `xtask/src/layers.rs`, Layer 4) | neu befüllt | ONNX-Runtime-Anbindung, Encoder/Decoder, Embedding-Cache, Hintergrund-Thread mit Abbruch |
| `crates/ui-egui/src/canvas/tools` | erweitert | Werkzeug „Objektauswahl“: Hover-Vorschau als Overlay, Klick übernimmt, Escape verwirft |
| Engine (Maskenbereich) | erweitert | Übernahme der Maske als Ebenenmaske, Undo/Redo |
| `crates/automation` | optional | Tests und Benchmarks über das Control-Protokoll |

## 4. Ablauf

1. **Bild öffnen:** Encoder läuft einmal im Hintergrund, Ergebnis wird im Cache gehalten.
2. **Hover:** Jede Mausbewegung startet einen Decoder-Lauf mit dem Punkt unter dem Cursor. Veraltete Läufe werden abgebrochen, die neueste Position hat Vorrang.
3. **Klick:** Die aktuelle Vorschau wird als Ebenenmaske übernommen. Die Übernahme geht als eine Undo-Aktion.
4. **Escape:** Vorschau verwerfen, nichts ändern.

## 5. Risiken

- **Große RAW-Dateien (24 bis 100 MP):** Der Encoder arbeitet mit 1024 Pixeln. Herunterskalieren oder Kacheln sind nötig. Die Genauigkeit bei Kanten muss danach in voller Auflösung geprüft werden.
- **Hover-Latenz:** Ziel unter 50 ms. Der Decoder ist auf CPU voraussichtlich schnell genug, der Encoder nicht. Deshalb ist der Cache zentral.
- **Encoder auf CPU:** Im Companion dauerte ein Lauf mit Laden und Encoding mehrere Sekunden. Der Cache entfällt dann bei jedem Klick.
- **UI darf nicht blockieren:** Inferenz läuft ausschließlich im Hintergrund-Thread. Das Ergebnis kommt per Kanal zurück.
- **Maskenqualität:** SAM liefert 256×256-Logits. Für feine Kanten ist eine Verfeinerung auf Originalauflösung nötig, das ist Phase 4.

## 6. Nicht in Phase 1

Positive und negative Punkte mit Shift und Alt, Rechteck-Segmentierung, Personenmaskierung, Textprompts, Matting, Modellverwaltung, GPU-Beschleunigung.

## 7. Tests (Phase 1)

- Koordinaten-Rückrechnung bei Zoom und Ausschnitt.
- Cache-Invalidierung bei neuem Bild.
- Abbruch veralteter Inferenzanfragen.
- Maske als Ebenenmaske, danach Undo und Redo.
- Messung: Encoder-Latenz, Decoder-Latenz und Hover-Latenz auf dem Mac, für 24 und 47 MP.
