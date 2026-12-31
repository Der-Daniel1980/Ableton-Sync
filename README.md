# Ableton Sync

Gleicht ausgewählte Ableton-Projekte mit einer Nextcloud ab, in beide Richtungen. Für Windows, ein einzelnes Programm ohne Setup.

- **Anmelden:** im Browser an der eigenen Nextcloud. Das Programm bekommt nur ein App-Passwort und legt es in der Windows-Anmeldeinformationsverwaltung ab.
- **Projektordner:** liest es aus den Einstellungen von Ableton Live. Unter „Einstellungen“ lassen sich andere festlegen. Packs und die User Library zählen nicht als Projekte.
- **Auf diesem PC:** Nur angehakte Projekte werden abgeglichen.
- **Versionen:** Über „Versionen …“ lassen sich einzelne Live-Sets eines Projekts auswählen, beim Hochladen und beim Herunterladen. Mit kommen nur die Samples, die sie benutzen. Abgewähltes bleibt auf beiden Seiten liegen.
- **In der Nextcloud:** zeigt alle Projekte, die dort liegen. „Herunterladen“ holt eines auf den PC, „Änderungen holen“ bringt es auf den neuesten Stand.
- **Automatik:** auf Wunsch. Gleicht ausgewählte Projekte kurz nach dem Speichern ab und sieht jede Minute nach Neuem in der Nextcloud. Das Programm läuft dann auch nach dem Schließen des Fensters neben der Uhr weiter.
- **Neben der Uhr:** Beim Minimieren verschwindet das Fenster aus der Taskleiste. Ein Klick auf das Symbol holt es zurück, ein Rechtsklick beendet das Programm. „Mit Windows starten“ ist ein eigener Haken und anfangs aus.
- **Updates:** Das Programm sieht nach dem Start und dann einmal am Tag auf GitHub nach einer neuen Version, lädt und prüft sie. Eingespielt wird sie beim nächsten Start oder mit „Jetzt aktualisieren“. Unter „Einstellungen“ abschaltbar.
- **Ordner in der Nextcloud:** anfangs `Ableton Sync`, unter „Einstellungen“ wählbar, auch ein geteilter.
- **Externe Samples:** Dateien außerhalb des Projektordners kommen dort nach `Externe Samples`, jede nur einmal. Fehlen sie auf einem anderen PC, landen sie dort in `_Externe Samples` neben den Projekten.
- **Ausgelassen:** `Technik` und Ordner auf `-lokal` direkt im Projekt.

## Schutz

- `.als`-Dateien werden nie verändert, nur kopiert.
- Auf zwei PCs geändert: beide Fassungen bleiben, die fremde als „… (andere Fassung Datum)“.
- Gelöschtes landet im Papierkorb, in der Nextcloud unter „Gelöschte Dateien“. Bei auffällig vielen Löschungen fragt das Programm nach.
- Von selbst wird nie ein ganzes Projekt gelöscht, und ein aus der Nextcloud genommenes nicht wieder hochgeladen.
- Solange Live offen ist, ändert das Programm nichts an vorhandenen Dateien auf dem PC.

## Bauen

In WSL mit Rust, cargo-zigbuild und zig: `bash tools/fertigstellen.sh` legt alles für ein Release nach `dist/`. Tests: `bash tools/cargo.sh test`, für Windows `bash tools/test-windows.sh <Ordner>` und dort die Programme starten.
Zum Ausprobieren ohne Nextcloud: `testserver.exe 8099`, dann im Programm `http://127.0.0.1:8099` eintragen.

## Neue Version veröffentlichen

1. Version in `Cargo.toml` erhöhen, nur dort. `cargo test` und die Bauskripte übernehmen sie.
2. Testen: `bash tools/cargo.sh test`, dann der ganze Weg eines Updates mit der echten EXE: `tools/update-probe.ps1` (Kopf der Datei lesen).
3. `bash tools/fertigstellen.sh`
4. Änderungen einchecken und hochladen, dann das Release mit dem Tag `vX.Y.Z` anlegen:
   `gh release create vX.Y.Z dist/AbletonSync.exe dist/LIZENZEN-DRITTER.md dist/SHA256SUMS --title "Ableton Sync X.Y.Z" --notes "…"`

Die Dateinamen bleiben immer gleich, denn der Updater nimmt nur `AbletonSync.exe` und nur mit passender Zeile in `SHA256SUMS`. Entwürfe und Vorabversionen übergeht er.

## Wie ein Update abläuft

- Alles liegt im Ordner `AbletonSync-update` neben dem Programm. `daten` fasst der Updater nie an.
- Beim Start läuft die neue EXE erst unsichtbar zur Probe (`--probe`; jede künftige Version muss das können). Dann ersetzt ein einziges Umbenennen die alte, die alte bleibt als `AbletonSync-<Version>.exe` erhalten.
- Startet die neue nicht, kommt die alte von selbst zurück und diese Version wird nie wieder versucht.
- Geht der Austausch am Speicherort nicht (kein Schreibrecht, kein NTFS), weist das Programm nur auf die neue Version hin.

Dies ist kein Produkt von Ableton. Lizenz: MIT, siehe `LICENSE`. Die Lizenzen der Bibliotheken stehen in `LIZENZEN-DRITTER.md` bei jedem Release.
