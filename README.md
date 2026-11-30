# pxlbldr

macOS-App, die Fotos eines per USB verbundenen Google Pixel über das adb-Protokoll (direkt per USB, ohne
adb-Installation) auflistet, ausgewählte Fotos
**byte-exakt und SHA-256-geprüft** in einen **neuen** Ordner exportiert und die geprüften Originale
anschließend in den Android-Papierkorb verschiebt (30 Tage wiederherstellbar, nie endgültig gelöscht).

## Installation

```sh
brew install --cask oberbichler/tap/pxlbldr
```

Oder das `.dmg` von der [Releases-Seite](https://github.com/oberbichler/pxlbldr/releases) laden.
Die App ist ad hoc signiert, nicht notarisiert; der Cask entfernt das Quarantäne-Attribut, damit
Gatekeeper den ersten Start erlaubt.

## Voraussetzungen

- macOS
- Auf dem Pixel: Entwickleroptionen aktivieren und **USB-Debugging** einschalten.
- Beim ersten Verbinden den Dialog **„USB-Debugging zulassen"** auf dem Handy bestätigen.
  (Ein bestimmter USB-Modus wie „Dateiübertragung" ist nicht nötig.)
- **`adb` ist optional**: Die App spricht direkt über USB mit dem Handy. Ist `adb` installiert
  (`brew install android-platform-tools`), nutzt die App einen bereits laufenden adb-Dienst mit, und
  `~/.android/adbkey` wird (nur lesend) verwendet – ein Mac, der adb schon freigegeben ist, braucht
  dann keine neue Freigabe am Handy. Nur wenn USB nicht nutzbar ist und auch kein `adb` gefunden wird,
  erscheint der Installationshinweis bzw. **„adb auswählen …"**.

## Verbindung

- Die App fragt alle 2 s die Geräteliste ab (USB bzw. adb-Dienst, wie `adb devices -l`); erst **zwei
  fehlgeschlagene Abfragen in Folge** gelten als Fehler (ein kurzer adb-Aussetzer trennt nichts).
- **Kein bereites Handy**: Ein Verbindungsbildschirm zeigt den Live-Status („Suche nach Handy …“) und die
  vier Schritte (Entwickleroptionen aktivieren → USB-Debugging einschalten → per USB-Kabel verbinden →
  „USB-Debugging zulassen“ bestätigen, am besten „Immer von diesem Computer zulassen“).
- **Weder USB-Zugriff noch adb**: Erklärung mit kopierbarem Befehl `brew install android-platform-tools`,
  **„adb auswählen …“** und **„Erneut prüfen“** (bei funktionierendem USB erscheint dieser Hinweis nicht).
- **Pro Gerät eine Karte**: „<Modell> wartet auf Freigabe“ (Handy entsperren und „Zulassen“ tippen),
  „Verbindung gestört“ (offline: Kabel ab- und wieder anstecken), andere adb-Zustände wörtlich. Geräte ohne
  Modellnamen (oft noch nicht freigegeben) heißen „Android-Gerät (<Seriennummer>)“.
- **Mehrere Handys**: Ist genau eins bereit, wird es automatisch geöffnet. Sonst wird das zuletzt verwendete
  Handy (gespeichert) bevorzugt; ist es nicht da, erscheint eine Geräteauswahl. Gewechselt wird später über
  **„Wechseln ▾“** oben in der Seitenleiste (gesperrt, solange ein Export-/Lösch-Dialog offen ist). Beim
  Wechsel wird die Auswahl verworfen (MediaStore-IDs gelten nur pro Handy).
- **Verbindung getrennt** (Handy weg oder nicht mehr bereit): Die Mediathek bleibt sichtbar, aber
  abgedunkelt, mit dem Hinweis „Verbindung zum <Modell> getrennt – bitte wieder anschließen.“ Alle Aktionen
  (Kopieren, Übernehmen, Papierkorb – auch in der Vorschau) sind gesperrt; bereits geladene Vorschaubilder
  bleiben sichtbar. Kommt **dasselbe** Handy zurück, wird die Mediathek automatisch neu geladen und die
  Auswahl bleibt erhalten (verschwundene Elemente fallen heraus). Ein **anderes** Handy wird nie automatisch
  geöffnet, solange eine Mediathek geladen ist – es erscheint als „Zu <Modell> wechseln“ im Hinweis bzw. in
  „Wechseln ▾“. Löschbefehle prüfen die Verbindung ohnehin unmittelbar vorher selbst; ein laufender Export
  beendet sich nach mehreren Verbindungsabbrüchen in Folge und zeigt sein Ergebnis wie gewohnt.
- Unten in der Seitenleiste: **● Verbunden über USB (ohne adb) · <Modell>** (grün; „über adb-Dienst“, wenn
  ein laufender adb-Dienst genutzt wird, „über adb“ beim `adb`-Programm als Ausweichweg),
  **Wartet auf Freigabe** (gelb),
  **Getrennt** (grau).

## Technik

- **Verbindung zum Handy** (in dieser Reihenfolge):
  1. Läuft bereits ein **adb-Dienst** (adb-Server, `localhost:5037`), spricht die App über dessen
     Socket-Protokoll mit dem Handy – der Dienst belegt die USB-Schnittstelle, er wird nie beendet.
  2. Sonst spricht die App das adb-Protokoll **direkt über USB** (Rust-Bibliothek `nusb`, ohne `adb`):
     Anmeldung per RSA-Schlüssel (`~/.android/adbkey`, sonst ein eigener Schlüssel `pxlbldr-adbkey` im
     App-Datenordner), mehrere Datenströme parallel über eine Verbindung, Abziehen wird sofort erkannt.
  3. Nur wenn USB nicht nutzbar ist (z. B. die Schnittstelle von einem anderen Programm belegt), startet
     die App `adb start-server` bzw. nutzt das `adb`-Programm.
  Die Seitenleiste zeigt „über USB (ohne adb)“, „über adb-Dienst“ bzw. „über adb“.
- **Dieselben Befehle auf allen Wegen**: `content query` (Mediathek), `stat` + `sha256sum` (Prüfsumme auf
  dem Handy), `head -c` (EXIF), `content read` (Vorschaubilder), Datei-Übertragung per adb-sync (wie
  `adb pull -a`, Änderungszeit bleibt erhalten). Einziger Schreibzugriff bleibt
  `content update … --bind is_trashed:i:1` (Papierkorb).
- **Export-Fortschritt** zählt auch innerhalb großer Dateien mit; **Abbrechen** stoppt auch eine laufende
  Übertragung sofort (die Datei gilt als „Abgebrochen“, die Teildatei wird entfernt, nichts wird gelöscht).
- Details und Messwerte: `docs/device-notes.md`.

## Entwicklung

```sh
npm install
npm run tauri dev      # App im Entwicklungsmodus
npm run tauri build    # .app / .dmg bauen

npm test                                  # Frontend-Tests
npx tsc --noEmit                          # Typprüfung
cd src-tauri && cargo test                # Rust-Tests
cargo clippy --all-targets -- -D warnings
# Nur lesende Tests gegen ein echtes Handy:
PXLBLDR_SERIAL=<seriennummer> cargo test -- --ignored
# USB-Test (direkt über USB) nur bei gestopptem adb-Dienst (`adb kill-server`, App vorher beenden):
PXLBLDR_SERIAL=<seriennummer> cargo test --test adb_smoke usb_smoke_then_server_parity -- --ignored --nocapture
```

## Bedienung

1. **Seitenleiste** (links, über das Symbol ganz links in der Werkzeugleiste ein-/ausblendbar):
   Oben stehen das Handy (mit **Wechseln**) und die **Speicheranzeige**: wie viel Platz frei ist und wie viel
   davon Fotos und Videos belegen. **Medientyp** zeigt **Alle**, nur **Fotos** (inkl. Screenshots) oder nur
   **Videos**; **Jahr** zeigt alle Jahre oder genau eines. Unter **Quellen** steht jeder Ordner-Typ des Handys
   als eigene Zeile mit Anzahl (z. B. Kamera, WhatsApp Bilder, Screenshots, Downloads, Bearbeitet …); jede
   Quelle ist einzeln an/aus, **Alle** / **Keine** schalten alle um. Die Zahlen berücksichtigen jeweils die
   anderen Filter. Unten steht, wie viele Elemente sichtbar sind. Die Einstellungen bleiben gespeichert; neue
   Quellen sind zunächst eingeschaltet. Der Schieberegler ändert die Zeilenhöhe, **Neu laden** liest die
   Mediathek neu ein.
   Die Übersicht zeigt die Bilder im **echten Seitenverhältnis** (Zeilen im Blocksatz, wie bei Google Fotos),
   Videos mit ihrer Dauer. Die **Zeitleiste** am rechten Rand zeigt Jahre und Monate; Überfahren zeigt den
   Monat an der Stelle, Klicken oder Ziehen springt dorthin.
   Aktionen wirken nur auf sichtbare (gefilterte) Elemente; ausgeblendete Elemente werden abgewählt.
2. **Auswählen** (wie in Google Fotos): Der runde **Haken** oben links auf jeder Kachel wählt sie aus bzw.
   wieder ab, **Shift+Klick** auf den Haken fügt den Bereich seit dem letzten Klick hinzu. Ein **Klick** auf
   die übrige Kachel öffnet die Vorschau; **Cmd+Klick** auf die Kachel wählt aus/ab, **Shift+Klick** fügt
   einen Bereich hinzu. **Cmd+A** = alle sichtbaren, **Esc** oder **✕** = Auswahl aufheben. Der runde Haken
   neben dem **Tag** wählt alle Elemente des Tages aus bzw. ab (halb gefüllt = teilweise ausgewählt).
   Beim Wechsel auf ein anderes Handy wird die Auswahl verworfen.
3. **Vorschau** (Detailansicht): **Klick** auf eine Kachel oder **Leertaste** (öffnet das markierte Element).
   Das Bild füllt das Fenster auf schwarzem Grund; die obere Leiste blendet sich nach kurzer Zeit ohne
   Mausbewegung aus. Oben links **←** führt zurück zur Übersicht, rechts stehen **Auswählen** (Haken, teilt
   die Auswahl mit der Übersicht), **Info** (ⓘ), **Kopieren** (⤓, exportiert nur dieses Element),
   **In den Papierkorb** (nur dieses Element, mit derselben Warnung wie oben) und **⋮** mit
   **Übernehmen & vom Handy löschen** sowie dem Ordner auf dem Handy. Nach dem Verschieben in den Papierkorb
   zeigt die Vorschau das nächste Element (bzw. das vorherige, wenn es das letzte war).
   Blättern mit den runden Pfeilen am linken/rechten Rand oder **←/→**.
   **Zoom** (Fotos): **Doppelklick** wechselt zwischen Einpassen und 100 % an der Klickstelle, **Mausrad** bzw.
   **Zwei-Finger-Zoom** zoomt 1×–4× um den Mauszeiger, **Ziehen** verschiebt den Ausschnitt; beim Blättern
   wird der Zoom zurückgesetzt. Bis das Original geladen ist, erscheint das Vorschaubild unscharf.
   Videos laufen mit Bedienelementen; die **Leertaste** startet/pausiert sie.
   Das **Info**-Feld (rechts, bleibt gespeichert) zeigt oben Datum und Uhrzeit und darunter die
   **Metadaten**: **Datei** (Name, Ordner, Größe, Typ, Auflösung, Dauer bei Videos), **Aufnahme**
   (Datum & Uhrzeit, Kamera, Objektiv, Blende, Belichtung, ISO, Brennweite – aus den EXIF-Daten, nur lesend vom
   Handy), **Ort** (GPS-Position mit **In Karten öffnen**) und **Status** (Motion Photo, RAW-Paar, in dieser
   Sitzung kopiert samt Export-Ordner).

   | Taste | in der Vorschau |
   |---|---|
   | **Esc** | zurück zur Übersicht (schließt zuerst ein offenes Menü) |
   | **← / →** | vorheriges / nächstes Element |
   | **X** | Element aus-/abwählen |
   | **I** | Info ein-/ausblenden |
   | **H** | HDR ein/aus (Pixel-Fotos sind Ultra HDR; standardmäßig in normaler Helligkeit) |
   | **Entf / ⌫** | In den Papierkorb (mit Bestätigung) |
   | **Leertaste** | Video: Wiedergabe/Pause · Foto: zurück zur Übersicht |
4. **Kopieren** exportiert die Auswahl in einen neuen Ordner, ohne etwas am Handy zu ändern. Der Fortschritt
   steht als Karte unten rechts; währenddessen kann man weiter durch die Übersicht blättern.
   Kopierte und geprüfte Elemente bekommen das Abzeichen **„✓ Kopiert"** (nur für diese Sitzung).
   Wie Ordner und Dateien darin heißen, legt die Vorlage in den **Einstellungen** fest (siehe
   [Export-Ordner](#export-ordner)).
5. **Übernehmen & vom Handy löschen** kopiert und prüft die Auswahl und bietet danach an, **nur die in
   diesem Export erfolgreich geprüften** Elemente in den Android-Papierkorb zu verschieben (RAW+JPG nur
   als vollständiges Paar; vorher wird jede Datei auf dem Handy erneut geprüft, ob sie unverändert ist).
   Wird der Export abgebrochen, wird nichts gelöscht.
6. **In den Papierkorb** verschiebt die Auswahl **ohne Prüfung** in den Android-Papierkorb. Elemente, die
   in dieser Sitzung nicht kopiert und geprüft wurden, werden vorher in einer roten Warnung gezählt.
   Für Fotos, die noch nicht gesichert sind, stattdessen „Übernehmen & vom Handy löschen" verwenden.

Das Verschieben in den Papierkorb zeigt den Fortschritt (`x / y` Dateien) und lässt sich **abbrechen**;
bereits verschobene Elemente bleiben im Papierkorb, der Rest bleibt unverändert auf dem Handy.

## Sicherheitsregeln

- Dateien werden **byte-exakt** kopiert; jede Datei wird per **Prüfsumme (SHA-256)** und **Rücklesen** der
  lokalen Kopie verifiziert.
- **Nie überschreiben**: Jeder Export geht in einen neuen Ordner; bestehende Dateien bleiben unangetastet.
- „Übernehmen & vom Handy löschen" löscht **nur**, was in diesem Export verifiziert wurde und auf dem Handy
  unverändert ist; nach einem **abgebrochenen** Export wird nichts gelöscht. Bricht die Verbindung zum
  Handy mehrmals hintereinander ab, wird der Export beendet.
- „In den Papierkorb" verschiebt **ohne** Prüfung (mit Warnung, siehe oben).
- Gelöscht wird nur **in den Android-Papierkorb** (30 Tage wiederherstellbar), nie endgültig.
  **Speicher auf dem Handy wird erst nach 30 Tagen frei** – oder sobald der Papierkorb in Google Fotos
  geleert wird.
- **Gerätebindung**: Löschen wirkt nur auf das Gerät, von dem die Mediathek geladen bzw. exportiert wurde;
  ist es nicht (mehr) verbunden, wird nichts gelöscht.
- Das **Google-Fotos-Backup bleibt unberührt**.

## Export-Ordner

```
pxlbldr-Export 2026-11-29 14-05/
├── manifest.jsonl
└── 2026/
    └── 2026-11-29/
        └── PXL_20261129_123456789.jpg
```

Die Struktur unterhalb von `pxlbldr-Export …` lässt sich in den **Einstellungen** (Zahnrad oder ⌘,)
als Vorlage festlegen. `/` beginnt einen neuen Ordner, die Dateiendung wird immer angehängt, gleiche
Namen bekommen `_1`, `_2`, … Standard ist `%Y/%Y-%m-%d/%N` (oben). Platzhalter:

| Platzhalter | Bedeutung | Beispiel |
|---|---|---|
| `%Y` / `%y` | Jahr, vier- / zweistellig | `2026` / `26` |
| `%m` | Monat, zweistellig | `11` |
| `%B` / `%b` | Monatsname / kurz | `November` / `Nov` |
| `%d` | Tag im Monat | `29` |
| `%A` / `%a` | Wochentag / kurz | `Sonntag` / `So` |
| `%j` | Tag im Jahr | `333` |
| `%W` | Kalenderwoche (ISO) | `48` |
| `%H` `%M` `%S` | Stunde, Minute, Sekunde | `14` `32` `05` |
| `%N` | Originalname ohne Endung | `PXL_20261129_143205123` |
| `%Q` | Quelle auf dem Handy | `Kamera`, `WhatsApp Bilder` |
| `%T` | Art | `Foto`, `Video`, `Screenshot` |
| `%%` | das Zeichen `%` | |

Datum und Uhrzeit sind die Aufnahmezeit in Ortszeit (ersatzweise die Änderungszeit der Datei).

`manifest.jsonl` enthält pro Zeile ein JSON-Objekt mit den Feldern `itemId`, `remotePath`, `relTarget`,
`sha256`, `size`, `mtimeS` und `verifiedAt`.

## Lizenz

ISC, siehe [LICENSE](LICENSE).
