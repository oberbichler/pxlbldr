# pxlbldr

macOS-App, die Fotos eines per USB verbundenen Google Pixel über `adb` auflistet, ausgewählte Fotos
**byte-exakt und SHA-256-geprüft** in einen **neuen** Ordner exportiert und die geprüften Originale
anschließend in den Android-Papierkorb verschiebt (30 Tage wiederherstellbar, nie endgültig gelöscht).

## Voraussetzungen

- macOS
- `brew install android-platform-tools` (stellt `adb` bereit)
- Auf dem Pixel: Entwickleroptionen aktivieren und **USB-Debugging** einschalten.
- USB-Modus auf **Dateiübertragung** stellen.
- Beim ersten Verbinden den Dialog **„Zulassen"** (USB-Debugging-Fingerabdruck) auf dem Handy bestätigen.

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
```

## Bedienung

1. **Filter** setzen (Zeitraum, Ordner usw.), um die Fotoliste einzugrenzen.
2. **Auswählen**: Klick = einzeln, Shift+Klick = Bereich, Cmd+Klick = hinzufügen/entfernen.
   Die **Tag-Checkbox** wählt alle Fotos eines Tages.
3. **Leertaste** öffnet die Vorschau des markierten Fotos.
4. **Kopieren** exportiert die Auswahl in einen neuen Ordner, ohne etwas am Handy zu ändern.
5. **Übernehmen & vom Handy löschen** kopiert, prüft und verschiebt nur erfolgreich geprüfte Dateien
   in den Papierkorb.
6. **In den Papierkorb** verschiebt bereits exportierte, geprüfte Dateien nachträglich.

## Sicherheitsregeln

- Dateien werden **byte-exakt** kopiert; jede Datei wird per **Prüfsumme (SHA-256)** und **Rücklesen** der
  lokalen Kopie verifiziert.
- **Nie überschreiben**: Jeder Export geht in einen neuen Ordner; bestehende Dateien bleiben unangetastet.
- Vom Handy wird **nur** gelöscht, was verifiziert wurde, und nur **in den Android-Papierkorb**
  (30 Tage wiederherstellbar), nie endgültig.
- **Gerätebindung**: Löschen wirkt nur auf das Gerät, von dem exportiert wurde.
- Das **Google-Fotos-Backup bleibt unberührt**.

## Export-Ordner

```
pxlbldr-Export 2026-11-29 14-05/
├── manifest.jsonl
└── 2026/
    └── 2026-11-29/
        └── PXL_20261129_123456789.jpg
```

`manifest.jsonl` enthält pro Zeile ein JSON-Objekt mit den Feldern `itemId`, `remotePath`, `relTarget`,
`sha256`, `size`, `mtimeS` und `verifiedAt`.
