//! Der Updater gegen einen eigenen kleinen Server, der sich wie GitHub verhält
use ableton_sync::daten::Sperre;
use ableton_sync::update::{DATEI, Lage, Ort, Quelle, Updater, Version, vor_dem_start};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct Innen {
    /// Weg → Inhalt und wie viel davon wirklich ankommt
    wege: BTreeMap<String, (Vec<u8>, usize)>,
    /// Anfragen samt Kopfzeilen
    protokoll: Vec<String>,
}

struct Pult {
    dir: PathBuf,
    adresse: String,
    server: Arc<Mutex<Innen>>,
    ort: Ort,
    _allein: MutexGuard<'static, ()>,
}

fn v(t: &str) -> Version {
    Version::lesen(t).unwrap()
}

impl Pult {
    fn neu(name: &str) -> Pult {
        // Die Programmsperre gibt es je Testprogramm nur einmal
        static EINZELN: Mutex<()> = Mutex::new(());
        let _allein = EINZELN.lock().unwrap_or_else(|e| e.into_inner());
        let wurzel = std::env::temp_dir().join(format!("ableton-sync-update-{}", std::process::id()));
        unsafe { std::env::set_var("ABLETON_SYNC_DATEN", wurzel.join("sperre")) };
        let dir = wurzel.join(name);
        fs::create_dir_all(dir.join("daten")).unwrap();
        fs::write(dir.join("daten/einstellungen.json"), "{\"wahl\":[\"Lied\"]}").unwrap();
        let ort = Ort { programm: dir.join(DATEI) };
        fs::write(&ort.programm, "alt").unwrap();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let adresse = format!("http://{}", l.local_addr().unwrap());
        let server = Arc::new(Mutex::new(Innen::default()));
        let s = server.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let kopf: Vec<String> = BufReader::new(c.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|z| !z.is_empty()).collect();
                let weg = kopf.first().and_then(|z| z.split(' ').nth(1)).unwrap_or_default().to_string();
                let mut i = s.lock().unwrap();
                i.protokoll.push(kopf.join("\n"));
                let _ = match i.wege.get(&weg) {
                    Some((b, n)) => write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b[..*n])),
                    None => write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            }
        });
        Pult { dir, adresse, server, ort, _allein }
    }
    fn legen(&self, weg: &str, b: &[u8]) {
        self.server.lock().unwrap().wege.insert(weg.into(), (b.to_vec(), b.len()));
    }
    fn auskunft(&self, tag: &str, bytes: usize, mehr: &str) {
        self.legen("/latest", format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"anderes.zip","size":1}},{{"name":"{DATEI}","size":{bytes}}}]{mehr}}}"#).as_bytes());
    }
    fn release(&self, tag: &str, b: &[u8]) {
        self.auskunft(tag, b.len(), "");
        self.legen(&format!("/download/{tag}/{DATEI}"), b);
        self.legen(&format!("/download/{tag}/SHA256SUMS"), format!("{}  {DATEI}\n", ableton_sync::wolke::hex(&Sha256::digest(b))).as_bytes());
    }
    fn updater(&self, ich: &str) -> Updater {
        Updater::neu(Quelle::test(&self.adresse), Some(self.ort.clone()), v(ich), || {})
    }
    fn suchen(&self, ich: &str) -> Lage {
        let u = self.updater(ich);
        u.suchlauf(true);
        let l = u.zustand().lage.clone();
        l
    }
    fn p(&self, n: &str) -> PathBuf {
        self.dir.join("AbletonSync-update").join(n)
    }
    fn stand(&self) -> String {
        fs::read_to_string(self.p("stand.json")).unwrap_or_default()
    }
    fn programm(&self) -> String {
        fs::read_to_string(&self.ort.programm).unwrap()
    }
    fn nichts_da(&self) {
        assert!(!self.p("geladen.exe").exists() && !self.p("geladen.teil").exists(), "Reste vom Laden");
        assert!(!self.stand().contains("sha256"), "{}", self.stand());
        self.unberuehrt("alt");
    }
    fn unberuehrt(&self, programm: &str) {
        assert_eq!(self.programm(), programm);
        assert_eq!(fs::read_to_string(self.dir.join("daten/einstellungen.json")).unwrap(), "{\"wahl\":[\"Lied\"]}");
        assert_eq!(fs::read_dir(self.dir.join("daten")).unwrap().count(), 1);
    }
}

fn fehler(l: Lage, t: &str) {
    assert!(matches!(&l, Lage::Fehler(f) if f.contains(t)), "{l:?} statt {t}");
}

#[test]
fn neue_version_wird_geladen() {
    let p = Pult::neu("neu");
    p.release("v0.10.0", b"neues programm");
    assert_eq!(p.suchen("0.9.9"), Lage::Bereit("0.10.0".into()));
    assert_eq!(fs::read(p.p("geladen.exe")).unwrap(), b"neues programm");
    assert!(!p.p("geladen.teil").exists());
    p.unberuehrt("alt");
    {
        let i = p.server.lock().unwrap();
        assert_eq!(i.protokoll.len(), 3, "{:?}", i.protokoll);
        for a in &i.protokoll {
            assert!(a.to_lowercase().contains(&format!("user-agent: abletonsync/{}", ableton_sync::update::VERSION)), "{a}");
            assert!(!a.contains(&ableton_sync::system::rechner()) && !a.to_lowercase().contains("authorization"), "{a}");
        }
    }
    // Schon geladen: kein zweites Mal
    assert_eq!(p.suchen("0.9.9"), Lage::Bereit("0.10.0".into()));
    assert_eq!(p.server.lock().unwrap().protokoll.len(), 4);
    // Fällt das Netz danach aus, bleibt sie bereit. Eine noch neuere ersetzt sie.
    p.server.lock().unwrap().wege.clear();
    assert_eq!(p.suchen("0.9.9"), Lage::Bereit("0.10.0".into()));
    p.release("v0.10.1", b"noch neuer");
    assert_eq!(p.suchen("0.9.9"), Lage::Bereit("0.10.1".into()));
    assert_eq!(fs::read(p.p("geladen.exe")).unwrap(), b"noch neuer");
}

#[test]
fn nur_echte_hoehere_versionen() {
    let p = Pult::neu("gleich");
    for (tag, mehr) in [("v0.5.0", ""), ("v0.4.9", ""), ("v0.0.99", ""), ("v0.6.0-rc1", ""), ("neueste", ""), ("v0.6.0", ",\"prerelease\":true"), ("v0.6.0", ",\"draft\":true")] {
        p.release(tag, b"x");
        p.auskunft(tag, 1, mehr);
        assert_eq!(p.suchen("0.5.0"), Lage::Aktuell, "{tag}{mehr}");
    }
    // Release ohne das Programm
    p.legen("/latest", br#"{"tag_name":"v0.6.0","assets":[{"name":"AbletonSync-x.exe","size":1}]}"#);
    assert_eq!(p.suchen("0.5.0"), Lage::Aktuell);
    assert!(p.server.lock().unwrap().protokoll.iter().all(|a| a.starts_with("GET /latest ")));
    p.nichts_da();
}

#[test]
fn falsches_wird_verworfen() {
    let p = Pult::neu("falsch");
    let (prog, summen) = (format!("/download/v0.6.0/{DATEI}"), "/download/v0.6.0/SHA256SUMS");
    let gut = b"programm".repeat(50_000);
    p.release("v0.6.0", &gut);
    p.legen(summen, format!("{}  {DATEI}\n", "0".repeat(64)).as_bytes());
    fehler(p.suchen("0.5.0"), "Prüfsumme des Updates stimmt nicht");
    p.nichts_da();
    p.legen(summen, format!("{}  anderes.exe\n", "0".repeat(64)).as_bytes());
    fehler(p.suchen("0.5.0"), "fehlt die Prüfsumme");
    p.server.lock().unwrap().wege.remove(summen);
    fehler(p.suchen("0.5.0"), "fehlt die Prüfsumme");
    p.nichts_da();
    // Abbruch mitten im Laden
    p.release("v0.6.0", &gut);
    p.server.lock().unwrap().wege.get_mut(&prog).unwrap().1 = 123_456;
    fehler(p.suchen("0.5.0"), "kam nicht ganz an");
    p.nichts_da();
    // Andere Größe als angekündigt, viel zu groß
    p.release("v0.6.0", &gut);
    p.auskunft("v0.6.0", gut.len() - 1, "");
    fehler(p.suchen("0.5.0"), "stimmt nicht");
    p.auskunft("v0.6.0", 200 << 20, "");
    fehler(p.suchen("0.5.0"), "unerwartete Größe");
    p.legen("/latest", b"<html>");
    fehler(p.suchen("0.5.0"), "nicht lesbar");
    p.nichts_da();
    // Danach klappt es trotzdem noch
    p.release("v0.6.0", &gut);
    assert_eq!(p.suchen("0.5.0"), Lage::Bereit("0.6.0".into()));
}

#[test]
fn ohne_netz_still() {
    let p = Pult::neu("netz");
    let u = Updater::neu(Quelle::test("http://127.0.0.1:1"), Some(p.ort.clone()), v("0.5.0"), || {});
    assert!(!u.suchlauf(false));
    assert_eq!(u.zustand().lage, Lage::Ruht);
    u.suchlauf(true);
    fehler(u.zustand().lage.clone(), "nicht erreichbar");
    p.nichts_da();
}

#[test]
fn manipulierte_datei_wird_nicht_eingespielt() {
    let p = Pult::neu("manipuliert");
    p.release("v0.6.0", b"echt");
    assert_eq!(p.suchen("0.5.0"), Lage::Bereit("0.6.0".into()));
    fs::write(p.p("geladen.exe"), "boese").unwrap();
    assert!(!vor_dem_start(&p.ort, v("0.5.0"), true, &[], &mut Sperre::neu()));
    p.nichts_da();
}

/// Mit kleinen Skripten als Programm. Den ganzen Weg mit der echten EXE prüft tools/update-probe.ps1.
#[cfg(unix)]
mod einspielen {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    /// Antwortet auf --probe mit `version`, schreibt sonst seine Argumente auf und tut dann `dann`
    fn skript(p: &Pult, version: &str, dann: &str) -> String {
        format!("#!/bin/sh\n[ \"$1\" = --probe ] && {{ echo {version}; exit 0; }}\necho \"{version} $*\" >> '{}'\n{dann}\n", p.dir.join("lief").display())
    }
    /// Meldet wie das echte Programm, dass es läuft
    const GESUND: &str = "echo '{}' > \"$(dirname \"$0\")/AbletonSync-update/stand.json\"";

    fn bereit(name: &str, alt: impl Fn(&Pult) -> String, neu: impl Fn(&Pult) -> String) -> (Pult, String) {
        let p = Pult::neu(name);
        let a = alt(&p);
        fs::write(&p.ort.programm, &a).unwrap();
        fs::set_permissions(&p.ort.programm, fs::Permissions::from_mode(0o755)).unwrap();
        p.release("v0.6.0", neu(&p).as_bytes());
        assert_eq!(p.suchen("0.5.0"), Lage::Bereit("0.6.0".into()));
        (p, a)
    }
    fn start(p: &Pult, ich: &str, args: &[&str]) -> bool {
        let mut s = Sperre::neu();
        assert!(s.nehmen());
        vor_dem_start(&p.ort, v(ich), true, &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), &mut s)
    }
    fn lief(p: &Pult, soll: &str) {
        let t = Instant::now();
        while fs::read_to_string(p.dir.join("lief")).unwrap_or_default() != soll {
            assert!(t.elapsed() < Duration::from_secs(5), "{:?} statt {soll:?}", fs::read_to_string(p.dir.join("lief")));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn ganzer_weg() {
        let (p, alt) = bereit("weg", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", GESUND));
        // Automatik aus: nichts passiert
        assert!(!vor_dem_start(&p.ort, v("0.5.0"), false, &[], &mut Sperre::neu()));
        p.unberuehrt(&alt);
        assert!(start(&p, "0.5.0", &["--still", "--einspielen"]));
        lief(&p, "0.6.0 --still\n");
        p.unberuehrt(&skript(&p, "0.6.0", GESUND));
        assert_eq!(fs::read_to_string(p.p("AbletonSync-0.5.0.exe")).unwrap(), alt);
        assert_ne!(fs::metadata(&p.ort.programm).unwrap().permissions().mode() & 0o111, 0);
        // Beim nächsten Start ist nichts mehr zu tun, und zurück geht es nie
        assert!(!start(&p, "0.6.0", &[]));
        assert_eq!(p.suchen("0.6.0"), Lage::Aktuell);
    }

    #[test]
    fn startet_nicht() {
        for (n, neu) in [("kaputt", "kein Programm".to_string()), ("ende1", "#!/bin/sh\nexit 1\n".into()), ("andere", "#!/bin/sh\necho 0.5.9\n".into())] {
            let (p, alt) = bereit(n, |p| skript(p, "0.5.0", ""), |_| neu.clone());
            assert!(!start(&p, "0.5.0", &[]), "{n}");
            p.unberuehrt(&alt);
            assert!(!p.p("geladen.exe").exists());
            fehler(p.suchen("0.5.0"), "ließ sich auf diesem PC nicht starten");
            assert!(p.updater("0.5.0").zustand().meldung.as_ref().unwrap().contains("0.6.0 ließ sich nicht starten"));
            assert!(!start(&p, "0.5.0", &[]));
            // Die nächste darf wieder
            p.release("v0.6.1", skript(&p, "0.6.1", GESUND).as_bytes());
            assert_eq!(p.suchen("0.5.0"), Lage::Bereit("0.6.1".into()));
            assert!(start(&p, "0.5.0", &[]));
            assert!(p.programm().contains("0.6.1"));
        }
    }

    #[test]
    fn stuerzt_nach_dem_start_ab() {
        let (p, alt) = bereit("absturz", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", "exit 3"));
        assert!(!start(&p, "0.5.0", &[]));
        lief(&p, "0.6.0 \n");
        p.unberuehrt(&alt);
        fehler(p.suchen("0.5.0"), "ausgelassen");
        assert!(p.updater("0.5.0").zustand().meldung.as_ref().unwrap().contains("Es läuft weiter Version 0.5.0"));
    }

    #[test]
    fn geht_nach_zwei_fehlstarts_selbst_zurueck() {
        let (p, alt) = bereit("selbst", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", ""));
        // Eingespielt, aber ohne Aufsicht abgebrochen, etwa durch Stromausfall
        assert!(start(&p, "0.5.0", &[]));
        assert!(p.programm().contains("0.6.0") && p.stand().contains("\"starts\":0"), "{}", p.stand());
        assert_eq!(p.updater("0.6.0").zustand().meldung.as_deref(), Some("Aktualisiert auf Version 0.6.0"));
        assert!(!start(&p, "0.6.0", &[]) && !start(&p, "0.6.0", &[]));
        assert!(start(&p, "0.6.0", &["--still"]));
        p.unberuehrt(&alt);
        lief(&p, "0.6.0 \n0.5.0 --still\n");
        assert!(!start(&p, "0.5.0", &[]));
        fehler(p.suchen("0.5.0"), "ausgelassen");
    }

    #[test]
    fn laeuft_nachweislich() {
        let (p, _) = bereit("laeuft", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", ""));
        assert!(start(&p, "0.5.0", &[]));
        assert!(!start(&p, "0.6.0", &[]));
        p.updater("0.6.0").laeuft();
        for _ in 0..4 {
            assert!(!start(&p, "0.6.0", &[]));
        }
        assert!(p.programm().contains("0.6.0"));
        assert_eq!(p.updater("0.6.0").zustand().meldung, None);
    }

    #[test]
    fn abbruch_vor_dem_tausch() {
        let (p, _) = bereit("abbruch", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", GESUND));
        // Vorgemerkt, aber die Datei war noch nicht getauscht
        let s = p.stand().replace("\"probe\":null", r#""probe":{"von":"0.5.0","auf":"0.6.0","starts":0}"#);
        fs::write(p.p("stand.json"), s).unwrap();
        assert!(start(&p, "0.5.0", &[]));
        assert!(p.programm().contains("0.6.0"));
    }

    #[test]
    fn nur_einer_zugleich() {
        let (p, alt) = bereit("einer", |p| skript(p, "0.5.0", ""), |p| skript(p, "0.6.0", GESUND));
        let f = fs::File::create(p.p("sperre")).unwrap();
        f.lock().unwrap();
        assert!(!start(&p, "0.5.0", &[]));
        p.unberuehrt(&alt);
        p.release("v0.6.1", b"x");
        assert_eq!(p.suchen("0.5.0"), Lage::Bereit("0.6.0".into()));
        drop(f);
        assert!(start(&p, "0.5.0", &[]));
    }

    #[test]
    fn ordner_nicht_beschreibbar() {
        let p = Pult::neu("fest");
        p.release("v0.6.0", b"x");
        fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o555)).unwrap();
        let l = p.suchen("0.5.0");
        fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(l, Lage::Hinweis("0.6.0".into()));
        assert!(!p.dir.join("AbletonSync-update").exists());
    }
}
