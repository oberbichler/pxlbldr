# Changelog

## 0.7.0

- **Neues Design im Stil von macOS**, einheitlich in allen Ansichten: Seitenleiste über die volle
  Fensterhöhe mit den Fensterknöpfen darüber, Symbolleiste mit macOS-Knöpfen, Auswahl und ihre Aktionen
  direkt in der Symbolleiste, Dialoge als Sheets, Detailansicht mit Titelleiste (Datum, Uhrzeit, Name)
  und Infobereich, Foto/Bewegung als Segmentschalter. Hell und Dunkel aus denselben Farben.
- Quellen in der Seitenleiste sind nach der aktuellen Anzahl sortiert, leere Quellen erscheinen blass.
- Behoben: Beim ersten Klick auf „Bewegung“ kam manchmal „No such file or directory (os error 2)“.

## 0.6.0

- **Neues Design im Stil von Google Fotos / Material 3**: Bilder im echten Seitenverhältnis (Zeilen im
  Blocksatz), Videodauer auf der Kachel, Auswahlkreise erst beim Überfahren, eine Auswahlleiste mit den
  Aktionen nur bei Auswahl (über der oberen Leiste, nichts verschiebt sich), Export-Fortschritt als Karte
  unten rechts statt als Dialog, integrierte Titelleiste.
- **Export etwa 5× schneller** bei vielen kleinen Dateien: 4 Dateien parallel, Prüfsummen auf dem Handy
  gebündelt (gemessen: 202 Dateien in 3,6 s statt 18 s). Alle Prüfungen pro Datei bleiben.
- **Motion-Fotos**: In der Detailansicht spielt „Bewegung“ (Taste M) das eingebettete Video ab.
- **Ganzen Monat oder ganzes Jahr auswählen** über den Haken am Monats- bzw. Jahreskopf.
- **⌘A** wählt alle sichtbaren Elemente aus (vorher fing das macOS-Menü die Taste ab); Knopf
  „Auswahl aufheben“.
- Filter: **Medientyp** (Alle / Fotos / Videos) und **Jahr** (Dropdown: alle oder eines) als
  Einzelauswahl, Quellen weiterhin mehrfach.
- Zeitleiste: jedes Jahr bekommt einen eigenen Abschnitt mit Beschriftung, auch die alten Jahre, die
  alle im letzten Bildschirm liegen.
- **Speicheranzeige** in der Seitenleiste: freier und gesamter Speicher des Handys, als Balken
  aufgeteilt in Fotos, Videos und Sonstiges.

## 0.5.0

- **Jahresfilter** in der Seitenleiste: jedes Jahr einzeln ein-/ausblendbar, mit Anzahl; die Zähler
  berücksichtigen die anderen Filter.
- **Löschen etwa 10× schneller**: Die Papierkorb-Befehle laufen parallel, die Bestätigung erfolgt
  gebündelt (am Pixel 8 gemessen 0,26 s statt rund 2,7 s pro Foto).

## 0.4.0

- **Zeitleiste** am rechten Rand der Übersicht (wie bei Google Fotos): Jahre und Monate an ihrer
  Position, Monatsanzeige beim Überfahren und Scrollen, Klicken oder Ziehen springt dorthin.
- Die Zähler in der Seitenleiste berücksichtigen den jeweils anderen Filter.
- Fehlermeldungen sind auch in der Detailansicht sichtbar.
- „In den Papierkorb“ ohne Export: Ein Abbruch trennt kein RAW+JPG-Paar mehr.

## 0.3.0

- Detailansicht zeigt Pixel-Fotos (Ultra HDR) und HDR-Videos standardmäßig in normaler Helligkeit,
  passend zur Übersicht. Der neue **HDR**-Schalter in der Leiste (Taste **H**) zeigt die volle
  HDR-Helligkeit; die Wahl wird gespeichert.

## 0.2.0

- **Einstellungen** (Zahnrad oben rechts oder ⌘,) mit einer **Vorlage für Ordner und Dateinamen** beim
  Export, z. B. `%Y/%Y-%m-%d/%N` oder `%Q/%Y/%B/%N`: Platzhalter für Aufnahmedatum, Originalname,
  Quelle und Art, mit Live-Vorschau echter Zielpfade, Tooltips zu jedem Platzhalter und fertigen
  Vorlagen. Standard bleibt die bisherige Struktur `JJJJ/JJJJ-MM-TT/Name`.

## 0.1.0

Erste Version.

- Übersicht aller Fotos und Videos des Handys (MediaStore), gruppiert nach Monat und Tag, mit
  Vorschaubildern (auch für Videos, HEIC und RAW) und einer Seitenleiste zum Filtern nach Medientyp
  und Quelle (Kamera, WhatsApp, Screenshots, …).
- Detailansicht mit Zoom, Metadaten (Kamera, Belichtung, Ort, Datei) und Aktionen.
- **Kopieren**: byte-exakter Export in einen neuen Ordner (`JJJJ/JJJJ-MM-TT/Name`), geprüft per
  SHA-256 und Rücklesen, Zeitstempel bleiben erhalten, `manifest.jsonl` als Nachweis.
- **Übernehmen & vom Handy löschen**: nur geprüfte Dateien werden in den Android-Papierkorb verschoben
  (30 Tage wiederherstellbar), nach erneuter Prüfsummenkontrolle am Handy.
- Verbindung direkt per USB (ohne adb-Installation), alternativ über einen laufenden adb-Dienst.
- Geführte Einrichtung, Geräteauswahl bei mehreren Handys, sauberes Verhalten beim Abstecken.
