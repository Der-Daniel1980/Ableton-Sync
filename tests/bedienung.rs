//! Bedient die Oberfläche ohne Fenster: sucht Knöpfe anhand ihrer Beschriftung und klickt sie an
mod gemeinsam;
use ableton_sync::daten;
use ableton_sync::oberflaeche::App;
use ableton_sync::update::{Ort, Quelle, Updater, Version};
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use gemeinsam::*;
use std::fs;
use std::time::{Duration, Instant};

struct Hand {
    ctx: egui::Context,
    app: App,
    zeit: f64,
    texte: Vec<(String, Rect)>,
}

fn sammeln(s: &Shape, aus: &mut Vec<(String, Rect)>) {
    match s {
        Shape::Text(t) => aus.push((t.galley.text().to_string(), t.visual_bounding_rect())),
        Shape::Vec(v) => v.iter().for_each(|s| sammeln(s, aus)),
        _ => {}
    }
}

impl Hand {
    fn neu() -> Hand {
        let ctx = egui::Context::default();
        // „Browser“: ruft die Seite einfach ab, der Test-Server wertet das als Zustimmung
        let app = App::neu(&ctx, |url| _ = ureq::get(url).call().unwrap());
        Hand { ctx, app, zeit: 0.0, texte: vec![] }
    }
    fn bild(&mut self, events: Vec<Event>) {
        self.zeit += 0.1;
        let e = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860.0, 1300.0))), time: Some(self.zeit), events, focused: true, ..Default::default() };
        let app = &mut self.app;
        let mut o = self.ctx.run_ui(e, |ui| app.zeichnen(ui));
        o.textures_delta.clear();
        self.texte.clear();
        o.shapes.iter().for_each(|s| sammeln(&s.shape, &mut self.texte));
    }
    fn da(&self, t: &str) -> bool {
        self.texte.iter().any(|(x, _)| x.contains(t))
    }
    /// Wartet auf einen Text, der genau so lautet
    fn warte_genau(&mut self, t: &str) {
        let start = Instant::now();
        while !self.texte.iter().any(|(x, _)| x == t) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
            self.bild(vec![]);
        }
    }
    fn klick(&mut self, t: &str) {
        // Während das Programm liest oder abgleicht, sind viele Knöpfe gesperrt
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let frei = { let z = self.app.motor.zustand(); !z.liest && !z.gleicht_ab };
            if frei {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.bild(vec![]);
        self.warte_genau(t);
        let pos = self.texte.iter().find(|(x, _)| x == t).unwrap_or_else(|| panic!("„{t}“ fehlt in {:#?}", self.texte)).1.center();
        let taste = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::default() };
        self.bild(vec![Event::PointerMoved(pos)]);
        self.bild(vec![taste(true)]);
        self.bild(vec![taste(false)]);
        self.bild(vec![]);
    }
    fn warte(&mut self, t: &str) {
        let start = Instant::now();
        loop {
            self.bild(vec![]);
            if self.da(t) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "„{t}“ kommt nicht: {:#?}", self.texte);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn cfg(pfade: &[String]) -> Vec<u8> {
    let mut b = b"\xab\x1eKopf".to_vec();
    for t in pfade {
        b.extend((t.encode_utf16().count() as u32).to_le_bytes());
        b.extend(t.encode_utf16().flat_map(u16::to_le_bytes));
    }
    b
}

/// Schalter und Hinweise zu Updates. Das Laden selbst prüft tests/update.rs.
fn updates(h: &mut Hand, dir: &std::path::Path) {
    let gemerkt = || fs::read_to_string(dir.join("daten/einstellungen.json")).unwrap();
    assert!(h.da(&format!("Version {}", ableton_sync::update::VERSION)));
    h.klick("Automatisch aktualisieren");
    assert!(gemerkt().contains("\"aktualisieren\":false"));
    h.app.update = Updater::neu(Quelle::test("http://127.0.0.1:1"), None, Version::diese(), || {});
    h.klick("Jetzt suchen");
    h.warte("GitHub ist nicht erreichbar");
    // Eine bereitliegende Fassung und eine Meldung vom letzten Start
    fs::create_dir_all(dir.join("AbletonSync-update")).unwrap();
    fs::write(dir.join("AbletonSync-update/stand.json"), r#"{"bereit":{"version":"99.0.0","sha256":""},"meldung":"Version 98.0.0 ließ sich nicht starten."}"#).unwrap();
    h.app.update = Updater::neu(Quelle::test("http://127.0.0.1:1"), Some(Ort { programm: dir.join("programm") }), Version::diese(), || {});
    h.warte("Version 99.0.0 ist bereit.");
    assert!(h.da("Jetzt aktualisieren") && h.da("98.0.0 ließ sich nicht starten"));
    h.klick("Automatisch aktualisieren");
    assert!(gemerkt().contains("\"aktualisieren\":true"));
    h.warte("Version 99.0.0 ist bereit und wird beim nächsten Start eingespielt.");
    // Ohne Klick auf den Knopf bleibt alles, wie es ist
    h.app.update = Updater::neu(Quelle::test("http://127.0.0.1:1"), None, Version::diese(), || {});
    h.bild(vec![]);
    assert!(!h.da("99.0.0"));
}

#[test]
fn von_anmeldung_bis_abgleich() {
    let dir = std::env::temp_dir().join(format!("ableton-sync-bedienung-{}", std::process::id()));
    let (projekte, live) = (dir.join("Projekte"), dir.join("Live/Live 12/Preferences"));
    let lied = projekte.join("Lied Project");
    for o in [&live, &lied.join("Ableton Project Info"), &projekte.join("Anderes Project/Ableton Project Info")] {
        fs::create_dir_all(o).unwrap();
    }
    fs::write(lied.join("Lied.als"), "kein echtes Set").unwrap();
    fs::write(lied.join("a.wav"), "ton").unwrap();
    // Live kennt nur ein zuletzt geöffnetes Set. Daraus ergibt sich der Projektordner.
    fs::write(live.join("Preferences.cfg"), cfg(&[lied.join("Lied.als").to_str().unwrap().replace('\\', "/")])).unwrap();
    unsafe {
        std::env::set_var("ABLETON_SYNC_DATEN", dir.join("daten"));
        std::env::set_var("ABLETON_SYNC_LIVE", dir.join("Live"));
    }
    // Ohne Laufwerksbuchstaben gibt es nichts aus Live zu lesen
    if cfg!(not(windows)) {
        fs::create_dir_all(dir.join("daten")).unwrap();
        fs::write(dir.join("daten/einstellungen.json"), format!(r#"{{"ordner":[{projekte:?}]}}"#)).unwrap();
    }
    unsafe { std::env::set_var("ABLETON_SYNC_LIVE_OFFEN", "nein") };
    let s = Server::starten("127.0.0.1:0");
    s.innen().legen("Ableton Sync/Projekte/Fern Project/f.wav", b"fern", true);

    let mut h = Hand::neu();
    h.bild(vec![]);
    h.app.server = "127.0.0.1:1".into();
    h.bild(vec![]);
    h.klick("Im Browser anmelden");
    h.warte("antwortet niemand");
    h.app.server = s.adresse.clone();
    h.bild(vec![]);
    h.klick("Im Browser anmelden");
    h.warte("In der Nextcloud (1, 1 nicht hier)");
    h.warte("Auf diesem PC (2)");
    assert!(h.da("Lied") && h.da("Anderes") && !h.da("Fern") && h.da("Wähle oben Projekte aus"), "{:#?}", h.texte);

    // Nur Ausgewähltes wird angefasst
    h.klick("Lied");
    h.klick("1 Projekt abgleichen");
    h.warte("2 hochgeladen");
    assert_eq!(s.innen().dateien(), ["Ableton Sync/Projekte/Fern Project/f.wav", "Ableton Sync/Projekte/Lied Project/Lied.als", "Ableton Sync/Projekte/Lied Project/a.wav"]);
    assert!(!projekte.join("Fern Project").exists());
    h.warte("1 Projekt abgleichen");
    // In der Nextcloud steht beides: das hochgeladene und das fremde
    h.klick("In der Nextcloud (2, 1 nicht hier)");
    h.warte("Nur in der Nextcloud, nicht auf diesem PC");
    assert!(h.da("Lied") && h.da("2 hochgeladen") && h.da("1,2 MB, geändert") && !h.da("Anderes"), "{:#?}", h.texte);
    h.klick("Herunterladen");
    h.warte("1 heruntergeladen");
    h.warte("In der Nextcloud (2)");
    h.klick("Auf diesem PC (3)");
    assert_eq!(fs::read(projekte.join("Fern Project/f.wav")).unwrap(), b"fern");
    h.warte("2 Projekte abgleichen");

    // Änderung wird nach dem Einlesen angezeigt
    fs::write(lied.join("neu.wav"), "neu").unwrap();
    h.klick("Neu einlesen");
    h.warte("1 Datei geändert seit dem letzten Abgleich");

    // Einstellungen zeigen den Ordner aus Live
    h.klick("Einstellungen");
    assert!(h.da("Aus den Einstellungen von Ableton Live gelesen") == cfg!(windows) && h.da(&projekte.display().to_string()));
    // Anderen Ordner in der Nextcloud wählen, etwa einen geteilten
    s.innen().legen("Austausch A-B/Ableton/Projekte/Von B Project/b.wav", b"b", true);
    // Viele Ordner: die Liste muss mehrere auf einmal zeigen, nicht nur zwei Zeilen
    for n in 1..=5 {
        s.innen().legen(&format!("A{n}/x"), b"", true);
    }
    h.klick("Ordner wählen …");
    h.warte("Austausch A-B");
    let hoehe = |t: &str| h.texte.iter().find(|x| x.0 == t).unwrap().1.center().y;
    let (letzter, knopf) = (hoehe("Austausch A-B"), hoehe("Diesen Ordner nehmen"));
    assert!(letzter < knopf && hoehe("A5") < letzter, "{letzter} {knopf}");
    s.innen().baum_ohne("A");
    h.klick("Austausch A-B");
    h.warte("⬅ Zurück nach oben");
    h.warte("Ableton");
    h.klick("Ableton");
    h.warte("Austausch A-B / Ableton");
    // Erst wenn der Inhalt geladen ist, lässt sich der Ordner nehmen
    h.warte_genau("Projekte");
    h.warte("Hier liegen schon Projekte");
    // Eine Ebene zu tief schadet nicht
    h.klick("Projekte");
    h.warte("Austausch A-B / Ableton / Projekte");
    h.warte_genau("Von B Project");
    h.klick("Diesen Ordner nehmen");
    h.warte_genau("Austausch A-B / Ableton");
    h.klick("Zurück");
    h.klick("In der Nextcloud (1, 1 nicht hier)");
    h.warte("Von B");
    h.klick("Auf diesem PC (3)");
    h.warte("2 Projekte abgleichen");
    h.klick("2 Projekte abgleichen");
    h.warte("3 hochgeladen");
    h.warte("2 Projekte abgleichen");
    assert_eq!(s.innen().text("Austausch A-B/Ableton/Projekte/Lied Project/a.wav").unwrap(), "ton");
    // Freigabe aufgehoben: nichts anlegen, nichts löschen
    s.innen().weg("Austausch A-B");
    h.klick("2 Projekte abgleichen");
    h.warte("gibt es in deiner Nextcloud nicht mehr");
    assert!(!s.innen().dateien().iter().any(|d| d.starts_with("Austausch")));
    assert!(lied.join("a.wav").exists());
    // Zurück zum ersten Ordner
    h.app.motor.blaettern("Ableton Sync");
    h.app.motor.blick_zu(true);
    h.warte("2 Projekte abgleichen");
    h.klick("2 Projekte abgleichen");
    h.warte("Alles war schon gleich");
    h.warte("2 Projekte abgleichen");
    drop(h);

    // Neustart: Anmeldung, Auswahl und Stand sind noch da
    let mut h = Hand::neu();
    h.warte("In der Nextcloud, abgeglichen gerade eben");
    h.warte("2 Projekte abgleichen");

    // Jemand anderes ändert etwas: wird angezeigt und lässt sich holen
    s.innen().legen("Ableton Sync/Projekte/Fern Project/f.wav", b"fern2", true);
    h.klick("Neu einlesen");
    h.warte("In der Nextcloud liegen neue Änderungen");
    h.klick("In der Nextcloud (2)");
    h.klick("Änderungen holen");
    h.warte("1 heruntergeladen");
    assert_eq!(fs::read(projekte.join("Fern Project/f.wav")).unwrap(), b"fern2");
    h.klick("Auf diesem PC (3)");

    // Einzelne Versionen: erst mit „Übernehmen“ gilt die Auswahl
    for n in ["Club v1", "Club v2"] {
        fs::write(lied.join(format!("{n}.als")), n).unwrap();
    }
    h.klick("Neu einlesen");
    h.warte("2 Dateien geändert seit dem letzten Abgleich");
    h.klick("Versionen …");
    h.warte_genau("Club v1");
    assert!(h.da("Das ganze Projekt ist gewählt") && h.da("nur auf diesem PC") && h.da("Auf diesem PC gehören dazu: 5 Dateien"), "{:#?}", h.texte);
    h.klick("Keine anhaken");
    assert!(h.da("Mindestens eine Version anhaken"));
    h.klick("Club v2");
    assert!(h.da("Neue Versionen kommen nicht von selbst dazu"));
    h.klick("Übernehmen");
    h.warte("Nur Club v2 (1 von 3 Versionen)");
    h.warte("Andere Versionen ausgewählt, noch nicht abgeglichen");
    h.klick("2 Projekte abgleichen");
    h.warte("1 hochgeladen");
    let oben = |n: &str| s.innen().dateien().contains(&format!("Ableton Sync/Projekte/{n}").as_str());
    assert!(oben("Lied Project/Club v2.als") && !oben("Lied Project/Club v1.als") && oben("Lied Project/Lied.als"));
    fs::write(lied.join("Club v3.als"), "neu").unwrap();
    h.klick("Neu einlesen");
    h.warte("Neu und nicht ausgewählt: Club v3");
    h.klick("Dazunehmen");
    h.warte("Nur Club v2, Club v3 (2 von 4 Versionen)");
    // Dasselbe beim Herunterladen
    for n in ["eins.als", "zwei.als", "Backup/zwei [alt].als"] {
        s.innen().legen(&format!("Ableton Sync/Projekte/Viel Project/{n}"), n.as_bytes(), true);
    }
    h.klick("Neu einlesen");
    h.klick("In der Nextcloud (3, 1 nicht hier)");
    // „Viel“ steht als neuestes Projekt nicht unbedingt oben, darum gleich über den Motor
    h.app.motor.versionen_zeigen("Viel Project");
    h.warte_genau("zwei");
    assert!(h.da("nur in der Nextcloud") && !h.da("alt"));
    h.klick("eins");
    h.klick("Herunterladen");
    h.warte("1 heruntergeladen");
    assert!(projekte.join("Viel Project/zwei.als").exists() && !projekte.join("Viel Project/eins.als").exists() && !projekte.join("Viel Project/Backup").exists());
    h.warte("In der Nextcloud (3)");
    fs::remove_dir_all(projekte.join("Viel Project")).unwrap();
    s.innen().weg("Ableton Sync/Projekte/Viel Project");
    h.klick("Neu einlesen");
    h.klick("Auf diesem PC (3)");

    // Automatik: Gespeichertes geht von selbst hoch, Fremdes kommt von selbst, Nichtausgewähltes bleibt
    let bis = |h: &mut Hand, was: &str, f: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "{was}: {:#?}", h.texte);
            std::thread::sleep(Duration::from_millis(20));
            h.bild(vec![]);
        }
    };
    h.klick("Einstellungen");
    updates(&mut h, &dir);
    h.klick("Ausgewählte Projekte automatisch abgleichen");
    h.klick("Zurück");
    fs::write(lied.join("a.wav"), "ton2").unwrap();
    bis(&mut h, "hoch", &|| s.innen().text("Ableton Sync/Projekte/Lied Project/a.wav").as_deref() == Some("ton2"));
    s.innen().legen("Ableton Sync/Projekte/Fern Project/g.wav", b"g", true);
    bis(&mut h, "runter", &|| fs::read(projekte.join("Fern Project/g.wav")).is_ok_and(|b| b == b"g"));
    s.innen().legen("Ableton Sync/Projekte/Neu Project/n.wav", b"n", true);
    h.warte("In der Nextcloud (3, 1 nicht hier)");
    assert!(!projekte.join("Neu Project").exists() && !s.innen().dateien().iter().any(|d| d.contains("Anderes")));
    // Ganz aus der Nextcloud genommen: kommt nicht von selbst zurück, und hier bleibt alles
    s.innen().weg("Ableton Sync/Projekte/Fern Project");
    h.warte("In der Nextcloud (2, 1 nicht hier)");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!s.innen().dateien().iter().any(|d| d.contains("Fern")) && projekte.join("Fern Project/f.wav").exists());
    h.warte("Liegt nicht mehr in der Nextcloud");
    h.klick("Einstellungen");
    h.klick("Ausgewählte Projekte automatisch abgleichen");
    h.klick("Abmelden");
    h.warte("Im Browser anmelden");
    assert!(s.innen().gesperrt);
    drop(h);
    // Das App-Passwort steht in keiner Datei
    for f in ableton_sync::ableton::dateien(daten::ordner()).unwrap().values() {
        assert!(!String::from_utf8_lossy(&fs::read(&f.0).unwrap()).contains(KENNWORT));
    }
    let _ = fs::remove_dir_all(dir);
}
