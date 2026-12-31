//! Ganze Abläufe gegen den Test-Server, mit zwei „PCs“
mod gemeinsam;
use ableton_sync::ableton::{self, Extern, Merker};
use ableton_sync::abgleich::{Abgleich, Bericht, Ende};
use ableton_sync::daten::Konto;
use ableton_sync::wolke::{self, Fehler, Wolke, Zaehler};
use gemeinsam::*;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, UNIX_EPOCH};

// Der Datenordner gilt für das ganze Programm, darum laufen die Tests nacheinander
static NACHEINANDER: Mutex<()> = Mutex::new(());
static EINMAL: Once = Once::new();
const BASIS: &str = "Ableton Sync/Projekte";

struct Probe {
    s: Server,
    w: Wolke,
    dir: PathBuf,
    live: AtomicBool,
    _sperre: MutexGuard<'static, ()>,
}

impl Probe {
    fn neu(name: &str) -> Probe {
        let sperre = NACHEINANDER.lock().unwrap_or_else(|e| e.into_inner());
        let basis = std::env::temp_dir().join(format!("ableton-sync-test-{}", std::process::id()));
        EINMAL.call_once(|| unsafe { std::env::set_var("ABLETON_SYNC_DATEN", basis.join("daten")) });
        let dir = basis.join(name);
        fs::create_dir_all(&dir).unwrap();
        let s = Server::starten("127.0.0.1:0");
        let mut w = Wolke::neu(Konto { server: s.adresse.clone(), login: LOGIN.into(), uid: UID.into() }, KENNWORT);
        w.stueck = 1000;
        Probe { s, w, dir, live: AtomicBool::new(false), _sperre: sperre }
    }
    fn mit<T>(&self, f: impl FnOnce(&Abgleich) -> T) -> T {
        let live = || self.live.load(Relaxed);
        f(&Abgleich { wolke: &self.w, ziel: "Ableton Sync", zaehler: &Zaehler::default(), live_offen: &live, melden: &|_| {} })
    }
    /// Gleicht „X Project“ auf PC a oder b ab. Jeder PC hat seinen eigenen Stand.
    fn ab(&self, pc: &str) -> Bericht {
        match self.ab_roh(pc, false).unwrap() {
            Ende::Fertig(b) => b,
            f => panic!("{f:?}"),
        }
    }
    /// Wie ab, aber nur diese Versionen
    fn nur(&self, pc: &str, sets: &[&str]) -> Bericht {
        match self.ab_mit(pc, false, Some(&sets.iter().map(|s| s.to_string()).collect())).unwrap() {
            Ende::Fertig(b) => b,
            f => panic!("{f:?}"),
        }
    }
    fn ab_roh(&self, pc: &str, ja: bool) -> Result<Ende, Fehler> {
        self.ab_mit(pc, ja, None)
    }
    fn ab_mit(&self, pc: &str, ja: bool, nur: Option<&BTreeSet<String>>) -> Result<Ende, Fehler> {
        let stand = ableton_sync::daten::ordner().join("stand");
        let fach = self.dir.join(format!("stand-{pc}"));
        let _ = fs::remove_dir_all(&stand);
        if fach.exists() {
            fs::rename(&fach, &stand).unwrap();
        }
        let r = self.mit(|a| a.projekt("X Project", &self.p(pc, ""), ja, nur));
        if stand.exists() {
            fs::rename(&stand, &fach).unwrap();
        }
        r
    }
    fn p(&self, pc: &str, w: &str) -> PathBuf {
        let p = self.dir.join(pc).join("X Project");
        if w.is_empty() { p } else { p.join(w) }
    }
    fn schreib(&self, pc: &str, w: &str, t: &str, alter: u64) {
        let p = self.p(pc, w);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, t).unwrap();
        fs::File::options().write(true).open(&p).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1_790_000_000 - alter)).unwrap();
    }
    fn lies(&self, pc: &str, w: &str) -> Option<String> {
        fs::read_to_string(self.p(pc, w)).ok()
    }
    fn wolke(&self, w: &str) -> Option<String> {
        self.s.innen().text(&format!("{BASIS}/X Project/{w}"))
    }
    fn anfragen(&self, art: &str) -> usize {
        self.s.innen().protokoll.iter().filter(|p| p.starts_with(art)).count()
    }
    /// Beide PCs mit demselben Grundstand
    fn grund(&self) {
        fs::create_dir_all(self.p("a", "Ableton Project Info")).unwrap();
        self.schreib("a", "Lied.als", "v1", 100);
        self.schreib("a", "Samples/Ku\u{308}rz & gut #1.wav", &"s".repeat(3500), 100);
        self.schreib("a", "Samples/leer.wav", "", 100);
        self.schreib("a", "desktop.ini", "weg damit", 100);
        self.ab("a");
        self.ab("b");
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn dateien(p: &Path) -> Vec<String> {
    ableton::dateien(p).unwrap().into_keys().collect()
}

#[test]
fn hin_und_zurueck() {
    let p = Probe::neu("hin");
    p.grund();
    assert_eq!(p.wolke("Samples/Kürz & gut #1.wav").unwrap().len(), 3500);
    assert_eq!(p.wolke("Samples/leer.wav").unwrap(), "");
    assert_eq!(p.wolke("desktop.ini"), None);
    // Zweiter PC bekommt alles, samt leerem Ordner für Live und Änderungszeit
    assert_eq!(dateien(&p.p("b", "")), dateien(&p.p("a", "")));
    assert!(p.p("b", "Ableton Project Info").is_dir());
    assert_eq!(fs::metadata(p.p("b", "Lied.als")).unwrap().modified().unwrap(), UNIX_EPOCH + Duration::from_secs(1_790_000_000 - 100));
    // Danach ist Ruhe, und es genügt eine einzige Anfrage
    p.s.innen().protokoll.clear();
    assert_eq!(p.ab("a"), Bericht::default());
    assert_eq!(p.s.innen().protokoll.len(), 1);
    // Änderung wandert weiter
    p.schreib("a", "Lied.als", "v2", 50);
    assert_eq!(p.ab("a").hoch, 1);
    assert_eq!(p.ab("b").runter, 1);
    assert_eq!(p.lies("b", "Lied.als").unwrap(), "v2");
    // Nur angefasst, nicht geändert
    p.schreib("a", "Lied.als", "v2", 10);
    assert_eq!(p.ab("a"), Bericht::default());
}

#[test]
fn konflikt_behaelt_beide() {
    let p = Probe::neu("konflikt");
    p.grund();
    p.schreib("a", "Lied.als", "von a", 50);
    p.schreib("b", "Lied.als", "von b!", 40);
    p.ab("a");
    let b = p.ab("b");
    assert_eq!(b.konflikte.len(), 1);
    let zweite = &b.konflikte[0];
    assert!(zweite.starts_with("Lied (andere Fassung 2026-09-") && zweite.ends_with(".als"), "{zweite}");
    // Die eigene Datei bleibt unangetastet, die fremde liegt daneben
    assert_eq!((p.lies("b", "Lied.als").unwrap(), p.lies("b", zweite).unwrap()), ("von b!".into(), "von a".into()));
    p.ab("a");
    assert_eq!((p.lies("a", "Lied.als").unwrap(), p.lies("a", zweite).unwrap()), ("von b!".into(), "von a".into()));
}

#[test]
fn schon_vorhandenes_ist_kein_konflikt() {
    let p = Probe::neu("schonda");
    for (w, summe) in [("Lied.als", true), ("ohne.wav", false)] {
        p.s.innen().legen(&format!("{BASIS}/X Project/{w}"), b"gleich", summe);
        p.schreib("a", w, "gleich", 5);
    }
    assert_eq!(p.ab("a"), Bericht::default());
    assert_eq!((p.anfragen("GET"), p.anfragen("PUT")), (1, 0));
}

#[test]
fn loeschen() {
    let p = Probe::neu("loeschen");
    p.grund();
    fs::remove_file(p.p("a", "Samples/leer.wav")).unwrap();
    assert_eq!(p.ab("a").geloescht, 1);
    assert_eq!(p.wolke("Samples/leer.wav"), None);
    assert_eq!(p.ab("b").geloescht, 1);
    assert_eq!(p.lies("b", "Samples/leer.wav"), None);
    if cfg!(not(windows)) {
        assert!(p.dir.join("b/_Gelöscht von Ableton Sync/X Project/Samples/leer.wav").exists());
    }
    // Hier gelöscht, dort geändert: kommt zurück
    fs::remove_file(p.p("a", "Lied.als")).unwrap();
    p.schreib("b", "Lied.als", "neuer", 1);
    p.ab("b");
    p.ab("a");
    assert_eq!(p.lies("a", "Lied.als").unwrap(), "neuer");
}

#[test]
fn viele_loeschungen_erst_nach_rueckfrage() {
    let p = Probe::neu("viele");
    for n in 0..6 {
        p.schreib("a", &format!("{n}.wav"), "x", 9);
    }
    p.ab("a");
    for n in 0..5 {
        fs::remove_file(p.p("a", &format!("{n}.wav"))).unwrap();
    }
    assert_eq!(p.ab_roh("a", false).unwrap(), Ende::Frage(0, 5));
    assert!(p.wolke("0.wav").is_some());
    assert!(matches!(p.ab_roh("a", true).unwrap(), Ende::Fertig(b) if b.geloescht == 5));
    // Ganzer Ordner weg: kommt aus der Nextcloud zurück, gelöscht wird nichts
    fs::remove_dir_all(p.p("a", "")).unwrap();
    assert_eq!(p.ab("a").runter, 1);
    // In der Nextcloud ganz weg: wird wieder hochgeladen
    p.s.innen().weg(&format!("{BASIS}/X Project"));
    assert_eq!(p.ab("a").hoch, 1);
}

#[test]
fn live_offen_ruehrt_nichts_an() {
    let p = Probe::neu("live");
    p.grund();
    p.schreib("a", "Lied.als", "v2", 50);
    p.schreib("a", "neu.wav", "neu", 50);
    fs::remove_file(p.p("a", "Samples/leer.wav")).unwrap();
    p.ab("a");
    p.live.store(true, Relaxed);
    p.schreib("b", "eigenes.wav", "b", 50);
    let vorher = dateien(&p.p("b", ""));
    let b = p.ab("b");
    // Neues kommt, Vorhandenes bleibt unberührt
    assert_eq!((b.hoch, b.runter, b.geloescht, b.aufgeschoben), (1, 1, 0, 2));
    assert_eq!((dateien(&p.p("b", "")).len(), p.lies("b", "Lied.als").unwrap()), (vorher.len() + 1, "v1".into()));
    // Ein ganz neues Projekt lässt sich bei offenem Live holen
    assert_eq!(p.ab("c").aufgeschoben, 0);
    assert_eq!(p.lies("c", "Lied.als").unwrap(), "v2");
    p.live.store(false, Relaxed);
    let b = p.ab("b");
    assert_eq!((b.runter, b.geloescht, b.aufgeschoben), (1, 1, 0));
}

#[test]
fn stoerungen() {
    let p = Probe::neu("stoerung");
    p.schreib("a", "gross.wav", &"g".repeat(5000), 9);
    p.schreib("a", "klein.wav", "k", 9);
    // Kurze Aussetzer werden wiederholt
    p.s.innen().stoerungen = vec![("PUT", "uploads", 503), ("PUT", "klein", 423), ("PROPFIND", "", 502)];
    assert_eq!(p.ab("a").hoch, 2);
    assert_eq!(p.wolke("gross.wav").unwrap(), "g".repeat(5000));
    // Eine Datei scheitert: die andere kommt trotzdem an, gelöscht wird dann vorsichtshalber nichts
    p.schreib("a", "neu1.wav", "1", 9);
    p.schreib("a", "neu2.wav", "2", 9);
    fs::remove_file(p.p("a", "klein.wav")).unwrap();
    p.s.innen().stoerungen = vec![("PUT", "neu1", 403)];
    let b = p.ab("a");
    assert_eq!((b.hoch, b.probleme.len(), b.geloescht), (1, 1, 0));
    let b = p.ab("a");
    assert_eq!((b.hoch, b.probleme.len(), b.geloescht), (1, 0, 1));
    // Voll und abgemeldet
    p.schreib("a", "neu3.wav", "3", 9);
    p.s.innen().stoerungen = vec![("PUT", "neu3", 507)];
    assert_eq!(p.ab_roh("a", false), Err(Fehler::Voll));
    p.s.innen().gesperrt = true;
    assert_eq!(p.ab_roh("a", false), Err(Fehler::Anmeldung));
}

#[test]
fn langsames_zusammensetzen() {
    let p = Probe::neu("langsam");
    p.schreib("a", "gross.wav", &"g".repeat(5000), 9);
    // Verbindung bricht ab, die Datei wird trotzdem fertig: kein Fehler, kein zweiter Versuch
    p.s.innen().langsam = Some(150);
    let b = p.ab("a");
    assert_eq!((b.hoch, b.probleme), (1, vec![]));
    assert_eq!(p.wolke("gross.wav").unwrap(), "g".repeat(5000));
    assert_eq!(p.s.innen().protokoll.iter().filter(|x| x.starts_with("MOVE")).count(), 1);
    assert_eq!(p.ab("a"), Bericht::default());
    // Geändert und noch einmal: das alte Kennzeichen zählt nicht als angekommen
    p.schreib("a", "gross.wav", &"h".repeat(5000), 20);
    assert_eq!(p.ab("a").hoch, 1);
    assert_eq!(p.wolke("gross.wav").unwrap(), "h".repeat(5000));
    // Dauert es viel zu lange, kommt ein Hinweis. Beim nächsten Mal ist alles gut, ohne doppelte Datei.
    p.schreib("a", "zweite.wav", &"z".repeat(5000), 9);
    p.s.innen().langsam = Some(1500);
    let b = p.ab("a");
    assert!(b.hoch == 0 && b.probleme.len() == 1 && b.probleme[0].contains("noch nicht fertig"), "{b:?}");
    std::thread::sleep(std::time::Duration::from_millis(1600));
    let b = p.ab("a");
    assert!(b.probleme.is_empty() && b.konflikte.is_empty() && b.hoch == 0, "{b:?}");
    assert_eq!(p.wolke("zweite.wav").unwrap(), "z".repeat(5000));
}

#[test]
fn dazwischengekommen() {
    let p = Probe::neu("dazwischen");
    p.schreib("a", "gross.wav", &"g".repeat(5000), 9);
    p.ab("a");
    // Bedingtes Ersetzen: mit altem Kennzeichen darf nichts überschrieben werden, weder am Stück noch in Stücken
    let weg = format!("{BASIS}/X Project/gross.wav");
    let alt = p.s.innen().baum[&weg].etag.clone();
    p.s.innen().legen(&weg, b"von anderswo", true);
    p.schreib("a", "k.wav", "k", 1);
    for d in ["gross.wav", "k.wav"] {
        for nur in [wolke::Nur::WennNoch(alt.clone()), wolke::Nur::WennNeu] {
            assert_eq!(p.w.hochladen(&p.p("a", d), &weg, &nur, &Zaehler::default()), Err(Fehler::Geaendert));
        }
    }
    assert_eq!(p.wolke("gross.wav").unwrap(), "von anderswo");
}

#[test]
fn boese_namen_bleiben_draussen() {
    let p = Probe::neu("boese");
    p.s.innen().legen(&format!("{BASIS}/X Project/gut.wav"), b"g", true);
    p.s.innen().legen(&format!("{BASIS}/X Project/a\\..\\..\\b.wav"), b"x", true);
    p.s.innen().legen(&format!("{BASIS}/X Project/NUL.wav"), b"x", true);
    let b = p.ab("a");
    assert_eq!((b.runter, b.probleme.len()), (1, 2));
    assert_eq!(dateien(&p.p("a", "")), ["gut.wav"]);
    assert!(p.mit(|a| a.projekt("..", &p.p("a", ""), false, None)).is_err());
}

#[test]
fn beschaedigt_ersetzt_nichts() {
    let p = Probe::neu("kaputt");
    p.grund();
    let weg = format!("{BASIS}/X Project/Lied.als");
    p.s.innen().legen(&weg, b"v2", true);
    p.s.innen().baum.get_mut(&weg).unwrap().summe = Some("SHA1:0000".into());
    assert_eq!(p.ab("b").probleme.len(), 1);
    assert_eq!(p.lies("b", "Lied.als").unwrap(), "v1");
    assert!(!p.p("b", "Lied.als.ableton-sync-teil").exists());
}

#[test]
fn externe_samples() {
    let p = Probe::neu("extern");
    let sample = p.dir.join("Samples/Kick.wav");
    fs::create_dir_all(sample.parent().unwrap()).unwrap();
    fs::write(&sample, "kick".repeat(500)).unwrap();
    // Ein echtes, gepacktes Set, das darauf verweist
    let xml = format!(r#"<Ableton><SampleRef><FileRef><Path Value="{}"/></FileRef></SampleRef></Ableton>"#, sample.to_str().unwrap().replace('\\', "/"));
    let mut z = flate2::write::GzEncoder::new(vec![], Default::default());
    std::io::Write::write_all(&mut z, xml.as_bytes()).unwrap();
    fs::create_dir_all(p.p("a", "Ableton Project Info")).unwrap();
    fs::write(p.p("a", "Lied.als"), z.finish().unwrap()).unwrap();

    let lesen = |pc: &str| ableton::projekt_lesen(&p.p(pc, ""), &mut Merker::default(), None).unwrap();
    let x = lesen("a");
    assert_eq!(x.extern_da, [Extern { pfad: sample.clone(), bytes: 2000, pack: false }]);
    let hoch = |e: &[Extern]| p.mit(|a| a.externe_hoch(e)).unwrap();
    assert_eq!(hoch(&x.extern_da).externe_hoch, 1);
    assert_eq!(hoch(&x.extern_da), Bericht::default());

    // Zweiter PC ohne diesen Pfad
    p.ab("a");
    p.ab("b");
    fs::remove_file(&sample).unwrap();
    let x = lesen("b");
    assert_eq!((x.extern_da.len(), x.extern_fehlt.len()), (0, 1));
    let wurzel = p.dir.join("b");
    assert_eq!(p.mit(|a| a.externe_runter(&x.extern_fehlt, &wurzel)).unwrap().externe_runter, 1);
    assert_eq!(p.mit(|a| a.externe_runter(&x.extern_fehlt, &wurzel)).unwrap(), Bericht::default());
    let neu = wurzel.join(ableton::EXTERNE).join(ableton::weg_in_wolke(&sample).unwrap());
    assert_eq!(fs::read(&neu).unwrap().len(), 2000);
    // Von dort benutzt, wird es nicht noch einmal hochgeladen
    let zahl = p.s.innen().dateien().len();
    hoch(&[Extern { pfad: neu, bytes: 2000, pack: false }]);
    assert_eq!(p.s.innen().dateien().len(), zahl);
    // Anderer Inhalt unter demselben Pfad wird nicht überschrieben
    fs::write(&sample, "anders").unwrap();
    let _ = fs::remove_dir_all(ableton_sync::daten::ordner().join("stand"));
    assert_eq!(hoch(&[Extern { pfad: sample, bytes: 6, pack: false }]).probleme.len(), 1);
}

fn set_mit(xml: &str) -> Vec<u8> {
    let mut z = flate2::write::GzEncoder::new(vec![], Default::default());
    std::io::Write::write_all(&mut z, xml.as_bytes()).unwrap();
    z.finish().unwrap()
}

#[test]
fn umgezogenes_pack() {
    let p = Probe::neu("pack");
    let neu = p.dir.join("Packs/Drop/Samples/k.aif");
    fs::create_dir_all(neu.parent().unwrap()).unwrap();
    fs::write(&neu, "k").unwrap();
    fs::create_dir_all(p.p("a", "")).unwrap();
    fs::write(p.p("a", "Lied.als"), set_mit(r#"<Ableton><SampleRef><FileRef><RelativePath Value="Samples/k.aif"/><Path Value="C:/alt/Drop/Samples/k.aif"/><LivePackId Value="pack/1"/></FileRef></SampleRef></Ableton>"#)).unwrap();
    let mut m = Merker::default();
    assert_eq!(ableton::projekt_lesen(&p.p("a", ""), &mut m, None).unwrap().extern_fehlt.len(), 1);
    m.packs.insert("pack/1".into(), p.dir.join("Packs/Drop"));
    let x = ableton::projekt_lesen(&p.p("a", ""), &mut m, None).unwrap();
    assert_eq!((x.extern_fehlt.len(), x.externe(true).count(), x.externe(false).count()), (0, 1, 0));
    assert_eq!(x.extern_da[0].pfad.canonicalize().unwrap(), neu.canonicalize().unwrap());
}

#[test]
fn technik_bleibt_draussen() {
    let p = Probe::neu("technik");
    // Früher schon einmal abgeglichen, weil der Ordner anders hieß
    p.schreib("a", "Zeug/alt.py", "alt", 9);
    p.ab("a");
    p.schreib("a", "Technik/bau.py", "x", 9);
    p.schreib("a", "Technik-lokal/bau.py", "x", 9);
    p.schreib("a", "Samples/Technik/Sidechain-Auslöser.wav", "s", 9);
    p.s.innen().legen(&format!("{BASIS}/X Project/technik/fern.log"), b"f", true);
    let b = p.ab("a");
    assert_eq!((b.hoch, b.runter, b.geloescht), (1, 0, 0));
    assert!(p.wolke("Samples/Technik/Sidechain-Auslöser.wav").is_some() && p.wolke("Technik/bau.py").is_none() && p.wolke("Technik-lokal/bau.py").is_none());
    // Weder hier noch dort wird darin etwas gelöscht oder geholt
    assert!(p.lies("a", "Technik/bau.py").is_some() && p.lies("a", "technik/fern.log").is_none() && p.wolke("technik/fern.log").is_some());
    // Benutzt ein Set doch etwas daraus, geht genau diese Datei als externes Sample mit
    let ton = p.p("a", "Technik/ton.wav");
    fs::write(&ton, "ton").unwrap();
    fs::write(p.p("a", "Lied.als"), set_mit(&format!(r#"<Ableton><SampleRef><FileRef><RelativePath Value="Technik/ton.wav"/><Path Value="{}"/></FileRef></SampleRef></Ableton>"#, ton.to_str().unwrap().replace('\\', "/")))).unwrap();
    let x = ableton::projekt_lesen(&p.p("a", ""), &mut Merker::default(), None).unwrap();
    assert_eq!((x.extern_da.len(), x.extern_fehlt.len()), (1, 0));
}

/// Ein Set, das diese Töne aus dem Projekt benutzt. Der volle Pfad stammt immer von PC a.
fn set(p: &Probe, toene: &[&str]) -> Vec<u8> {
    let r: String = toene.iter().map(|t| format!(r#"<SampleRef><FileRef><RelativePath Value="{t}"/><Path Value="{}"/></FileRef></SampleRef>"#, p.p("a", t).to_str().unwrap().replace('\\', "/"))).collect();
    set_mit(&format!("<Ableton>{r}</Ableton>"))
}

#[test]
fn einzelne_versionen() {
    let p = Probe::neu("versionen");
    for t in ["Samples/beide.wav", "Samples/beide.wav.asd", "Samples/eins.wav", "Samples/Zwei.wav", "Samples/unbenutzt.wav", "MIDI/x.mid", "Backup/v1 [alt].als"] {
        p.schreib("a", t, t, 9);
    }
    fs::create_dir_all(p.p("a", "Ableton Project Info")).unwrap();
    fs::write(p.p("a", "v1.als"), set(&p, &["Samples/beide.wav", "Samples/eins.wav"])).unwrap();
    fs::write(p.p("a", "v2.als"), set(&p, &["Samples/beide.wav", "Samples/zwei.wav"])).unwrap();
    let oben = |p: &Probe| p.s.innen().dateien().iter().filter_map(|d| d.strip_prefix(&format!("{BASIS}/X Project/")).map(str::to_string)).collect::<Vec<_>>();
    // Hoch: nur v2 und was es braucht
    let b = p.nur("a", &["v2.als"]);
    assert_eq!((b.hoch, b.probleme.len()), (5, 0));
    let v2 = ["MIDI/x.mid", "Samples/Zwei.wav", "Samples/beide.wav", "Samples/beide.wav.asd", "v2.als"];
    assert_eq!(oben(&p), v2);
    assert_eq!(p.nur("a", &["v2.als"]), Bericht::default());
    // Was nicht gewählt ist, darf sich ändern und verschwinden, ohne dass etwas geschieht
    p.schreib("a", "Samples/unbenutzt.wav", "neu", 1);
    p.schreib("a", "v3.als", "neu", 1);
    assert_eq!(p.nur("a", &["v2.als"]), Bericht::default());

    // Dazunehmen lädt nur das Fehlende, danach das ganze Projekt den Rest
    assert_eq!(p.nur("a", &["v1.als", "v2.als"]).hoch, 2);
    let b = p.ab("a");
    assert_eq!((b.hoch, b.runter, b.geloescht), (3, 0, 0));
    assert_eq!(oben(&p).len(), 10);
    assert_eq!(p.ab("a"), Bericht::default());

    // Herunter auf einen leeren PC: erst das Set, dann seine Samples
    let b = p.nur("b", &["v1.als"]);
    assert_eq!((b.runter, b.hoch, b.geloescht, b.probleme.len()), (5, 0, 0, 0));
    let v1 = ["MIDI/x.mid", "Samples/beide.wav", "Samples/beide.wav.asd", "Samples/eins.wav", "v1.als"];
    assert_eq!(dateien(&p.p("b", "")), v1);
    assert_eq!(p.nur("b", &["v1.als"]), Bericht::default());
    assert_eq!(oben(&p).len(), 10);

    // Auf PC a kommt ein Sample zu v1 dazu, b bekommt beides
    fs::write(p.p("a", "v1.als"), set(&p, &["Samples/beide.wav", "Samples/eins.wav", "Samples/drei.wav"])).unwrap();
    p.schreib("a", "Samples/drei.wav", "drei", 5);
    p.ab("a");
    let b = p.nur("b", &["v1.als"]);
    assert_eq!((b.runter, b.hoch), (2, 0));
    assert_eq!(p.lies("b", "Samples/drei.wav").unwrap(), "drei");

    // Abwählen löscht nirgends etwas, auch nicht nach dem Aufräumen auf dem PC
    p.nur("b", &["v2.als"]);
    assert!(p.lies("b", "Samples/eins.wav").is_some() && p.p("b", "v1.als").exists());
    fs::remove_file(p.p("b", "v1.als")).unwrap();
    fs::remove_file(p.p("b", "Samples/eins.wav")).unwrap();
    assert_eq!(p.nur("b", &["v2.als"]), Bericht::default());
    assert!(p.wolke("Samples/eins.wav").is_some() && oben(&p).contains(&"v1.als".to_string()));
    // Wieder gewählt: kommt zurück, statt auch in der Nextcloud zu verschwinden
    let b = p.nur("b", &["v1.als", "v2.als"]);
    assert_eq!((b.runter, b.geloescht), (2, 0));
    // Eine gelöschte gewählte Version verschwindet dagegen auch oben (dort im Papierkorb), ihre Samples bleiben
    fs::remove_file(p.p("b", "v2.als")).unwrap();
    assert_eq!(p.nur("b", &["v2.als"]).geloescht, 1);
    assert!(!oben(&p).contains(&"v2.als".to_string()) && p.wolke("Samples/Zwei.wav").is_some());
}

#[test]
fn versionen_konflikt_und_unlesbar() {
    let p = Probe::neu("versionen2");
    p.schreib("a", "Samples/a.wav", "a", 9);
    p.schreib("a", "Samples/b.wav", "b", 9);
    fs::create_dir_all(p.p("a", "Ableton Project Info")).unwrap();
    fs::write(p.p("a", "v1.als"), set(&p, &["Samples/a.wav"])).unwrap();
    p.ab("a");
    p.nur("b", &["v1.als"]);
    assert!(p.lies("b", "Samples/b.wav").is_none());
    // Beide ändern dieselbe Version: beide Fassungen bleiben, auch die Samples der fremden
    fs::write(p.p("a", "v1.als"), set(&p, &["Samples/a.wav", "Samples/b.wav"])).unwrap();
    p.ab("a");
    p.schreib("b", "Samples/c.wav", "c", 9);
    fs::write(p.p("b", "v1.als"), set(&p, &["Samples/c.wav"])).unwrap();
    let b = p.nur("b", &["v1.als"]);
    assert_eq!((b.konflikte.len(), b.probleme.len()), (1, 0), "{b:?}");
    assert!(p.lies("b", "Samples/b.wav").is_some() && p.wolke("Samples/c.wav").is_some());
    assert!(p.s.innen().dateien().iter().any(|d| d.contains("andere Fassung")));
    // Lässt sich ein gewähltes Set nicht lesen, kommen lieber alle Töne mit
    p.schreib("a", "kaputt.als", "kein Set", 3);
    p.schreib("a", "Samples/neu.wav", "n", 3);
    p.nur("a", &["kaputt.als"]);
    assert!(p.wolke("Samples/neu.wav").is_some());
}

#[test]
fn abbruch_beim_wiederholen() {
    // Ordner auf dem PC gelöscht, das Zurückholen bricht ab: das darf nicht wie „hier alles gelöscht“ aussehen
    let p = Probe::neu("abbruch");
    p.grund();
    fs::remove_dir_all(p.p("b", "")).unwrap();
    p.s.innen().stoerungen = vec![("GET", "Lied", 507)];
    assert!(p.ab_roh("b", false).is_err());
    let b = p.ab("b");
    assert_eq!(b.geloescht, 0);
    assert!(p.lies("b", "Lied.als").is_some() && p.wolke("Lied.als").is_some());
}

#[test]
fn projekte_finden() {
    let p = Probe::neu("finden");
    for o in ["A Project", "A Project/Alt Project", "Ordner/B Project", "leer"] {
        fs::create_dir_all(p.dir.join(o)).unwrap();
        if o != "leer" {
            fs::create_dir_all(p.dir.join(o).join("Ableton Project Info")).unwrap();
        }
    }
    // Packs und die User Library sehen innen aus wie Projekte
    for (o, datei) in [("User Library", "x"), ("Factory Packs/Piano", "x"), ("Live Recordings/2026-12-28 204944 Temp Project", "x"), ("Meine Packs/Piano", "Ableton Folder Info/Properties.cfg"), ("Altes Pack", "Ableton Project Info/InstalledFactoryAlp.ico")] {
        let o = p.dir.join(o);
        fs::create_dir_all(o.join("Ableton Project Info")).unwrap();
        fs::create_dir_all(o.join("Ableton Folder Info")).unwrap();
        fs::write(o.join(datei), b"Ableton#04I\x00\xffFolderConfigData { String PackUniqueID = \"www.ableton.com/91\"; }").unwrap();
    }
    let l: Vec<_> = ableton::projekte_finden(&p.dir).into_iter().map(|x| x.strip_prefix(&p.dir).unwrap().to_path_buf()).collect();
    assert_eq!(l, [Path::new("A Project"), Path::new("Ordner/B Project")]);
    let g = ableton::Gemerkt { pfade: vec![p.dir.join("A Project/Alt Project/x.als"), p.dir.join("A Project/y.als"), p.dir.join("Ordner/B Project/z.als"), p.dir.join("Meine Packs/Piano/Demo Songs/d.als"), "Z:/fort/x.als".into()], ..Default::default() };
    assert_eq!(ableton::projektordner(&g), [p.dir.clone(), p.dir.join("Ordner")]);
}

#[test]
fn anmeldung() {
    let p = Probe::neu("anmeldung");
    let s = wolke::server_finden(&format!(" {}/index.php/apps/files/ ", p.s.adresse)).unwrap();
    assert_eq!(s, p.s.adresse);
    let a = wolke::anmelden(&s).unwrap();
    assert!(a.browser.starts_with(&s));
    assert_eq!(a.fragen().unwrap(), None);
    p.s.innen().bestaetigt = true;
    let (login, kennwort) = a.fragen().unwrap().unwrap();
    let w = Wolke::neu(Konto { server: s, login, uid: String::new() }, &kennwort);
    assert_eq!(w.kennung().unwrap(), UID);
    w.abmelden();
    assert_eq!(w.kennung(), Err(Fehler::Anmeldung));
    assert!(wolke::server_finden("127.0.0.1:1").is_err());
}
