# Changelog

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
