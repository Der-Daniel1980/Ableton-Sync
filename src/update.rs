//! Hält das Programm über GitHub-Releases aktuell: suchen, laden, prüfen, einspielen und notfalls zurück.
//!
//! Alles dafür liegt im Ordner „AbletonSync-update“ neben dem Programm, nie im Ordner „daten“:
//!   geladen.teil           halb geladen, zählt nie
//!   geladen.exe            geprüfte neue Fassung, gehört zu `Stand::bereit`
//!   AbletonSync-1.2.3.exe  die vorige Fassung
//!   stand.json, sperre, stand.sperre
//!
//! Eingespielt wird nur beim Start, bevor irgendetwas anderes läuft (`vor_dem_start`):
//! Probelauf der neuen Fassung, dann ein einziges Umbenennen. Bis dahin gilt die alte, danach die neue Datei.
//! Künftige Fassungen müssen deshalb `--probe` beherrschen: Fenster unsichtbar aufbauen, Version ausgeben, Ende mit 0.
use crate::daten::{self, Sperre};
use crate::wolke::hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "Der-Daniel1980/Ableton-Sync";
/// So heißt das Programm in jedem Release
pub const DATEI: &str = if cfg!(windows) { "AbletonSync.exe" } else { "ableton-sync" };
const SUMMEN: &str = "SHA256SUMS";
const MAX_PROGRAMM: u64 = 100 << 20;
const MAX_TEXT: u64 = 1 << 20;
/// Startet das Programm neu und spielt dabei auch dann ein, wenn die Automatik aus ist
pub const EINSPIELEN: &str = "--einspielen";
pub const PROBE: &str = "--probe";

// ---------- Versionen ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// Nur „1.2.3“ oder „v1.2.3“. Vorabversionen wie „1.2.3-rc1“ gelten nicht.
    pub fn lesen(t: &str) -> Option<Version> {
        let mut z = t.strip_prefix('v').unwrap_or(t).split('.').map(|x| if x.bytes().all(|b| b.is_ascii_digit()) { x.parse().ok() } else { None });
        let v = Version(z.next()??, z.next()??, z.next()??);
        z.next().is_none().then_some(v)
    }
    pub fn diese() -> Version {
        Version::lesen(VERSION).expect("Version in Cargo.toml")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

// ---------- GitHub ----------

/// Woher Updates kommen. Im fertigen Programm gibt es nur `github()`.
#[derive(Clone)]
pub struct Quelle {
    /// Auskunft über das neueste Release
    pub neuestes: String,
    /// Davor steht „/<Tag>/<Datei>“
    pub dateien: String,
    pub nur_https: bool,
}

impl Quelle {
    pub fn github() -> Quelle {
        #[cfg(feature = "testbau")]
        if let Ok(a) = std::env::var("ABLETON_SYNC_UPDATE_TEST") {
            return Quelle::test(&a);
        }
        Quelle { neuestes: format!("https://api.github.com/repos/{REPO}/releases/latest"), dateien: format!("https://github.com/{REPO}/releases/download"), nur_https: true }
    }
    #[cfg(any(feature = "testbau", debug_assertions))]
    pub fn test(adresse: &str) -> Quelle {
        Quelle { neuestes: format!("{adresse}/latest"), dateien: format!("{adresse}/download"), nur_https: false }
    }
    fn holen(&self, url: &str, dauer: u64) -> Result<ureq::http::Response<ureq::Body>, String> {
        use ureq::tls::{RootCerts, TlsConfig};
        let a: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(self.nur_https)
            .max_redirects(5)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(dauer)))
            .user_agent(concat!("AbletonSync/", env!("CARGO_PKG_VERSION")))
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .build()
            .into();
        let r = a.get(url).call().map_err(|e| format!("GitHub ist nicht erreichbar: {e}"))?;
        match r.status().as_u16() {
            200 => Ok(r),
            404 => Err("Auf GitHub gibt es dafür noch keine Veröffentlichung.".into()),
            403 | 429 => Err("GitHub nimmt gerade keine weiteren Anfragen an. Bitte später noch einmal.".into()),
            n => Err(format!("GitHub antwortet mit Fehler {n}.")),
        }
    }
}

struct Angebot {
    version: Version,
    tag: String,
    bytes: u64,
}

/// Das neueste Release, None: Es ist keine fertige Version
fn angebot(q: &Quelle) -> Result<Option<Angebot>, String> {
    #[derive(Deserialize)]
    struct Datei {
        name: String,
        size: u64,
    }
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
        assets: Vec<Datei>,
    }
    let b = q.holen(&q.neuestes, 60)?.into_body().into_with_config().limit(MAX_TEXT).read_to_vec().map_err(|e| format!("Die Antwort von GitHub kam nicht ganz an: {e}"))?;
    let r: Release = serde_json::from_slice(&b).map_err(|_| "Die Antwort von GitHub ist nicht lesbar.")?;
    let Some(version) = Version::lesen(&r.tag_name).filter(|_| !r.draft && !r.prerelease) else { return Ok(None) };
    let bytes = r.assets.iter().find(|d| d.name == DATEI).map(|d| d.size);
    Ok(bytes.map(|bytes| Angebot { version, tag: r.tag_name, bytes }))
}

/// Sucht in SHA256SUMS die Zeile für das Programm
fn summe(text: &str) -> Option<String> {
    text.lines().find_map(|z| {
        let (s, n) = z.split_once(char::is_whitespace)?;
        let gut = s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        (gut && n.trim_start().trim_start_matches('*').trim_end() == DATEI).then(|| s.to_ascii_lowercase())
    })
}

// ---------- Ablage neben dem Programm ----------

/// Wo dieses Programm liegt
#[derive(Clone, Debug)]
pub struct Ort {
    pub programm: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Bereit {
    version: String,
    sha256: String,
}

/// Eine frisch eingespielte Fassung, die noch nicht gezeigt hat, dass sie läuft
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Probe {
    von: String,
    auf: String,
    starts: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Stand {
    bereit: Option<Bereit>,
    probe: Option<Probe>,
    /// Ließen sich nicht starten, nie wieder versuchen
    gesperrt: Vec<String>,
    /// Einmal im Fenster zeigen
    meldung: Option<String>,
}

impl Ort {
    pub fn hier() -> Option<Ort> {
        Some(Ort { programm: std::env::current_exe().ok()? })
    }
    fn datei(&self, name: &str) -> PathBuf {
        self.programm.parent().unwrap_or(Path::new("")).join("AbletonSync-update").join(name)
    }
    fn geladen(&self) -> PathBuf {
        self.datei("geladen.exe")
    }
    fn vorige(&self, version: &str) -> PathBuf {
        self.datei(&format!("AbletonSync-{version}.exe"))
    }
    /// None: gerade nicht lesbar. Fehlt die Datei, gilt der leere Stand.
    fn lesen(&self) -> Option<Stand> {
        match fs::read(self.datei("stand.json")) {
            Ok(b) => Some(serde_json::from_slice(&b).unwrap_or_default()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Stand::default()),
            Err(_) => None,
        }
    }
    fn stand(&self) -> Stand {
        self.lesen().unwrap_or_default()
    }
    fn aendern(&self, f: impl FnOnce(&mut Stand)) -> io::Result<()> {
        fs::create_dir_all(self.datei(""))?;
        let s = File::create(self.datei("stand.sperre"))?;
        s.lock()?;
        let mut stand = self.stand();
        let vorher = stand.clone();
        f(&mut stand);
        if stand == vorher {
            return Ok(());
        }
        let neu = self.datei("stand.json.neu");
        let mut d = File::create(&neu)?;
        d.write_all(&serde_json::to_vec(&stand)?)?;
        d.sync_all()?;
        drop(d);
        fs::rename(neu, self.datei("stand.json"))
    }
    /// Nur ein Programm zugleich lädt oder spielt ein
    fn sperren(&self) -> Option<File> {
        fs::create_dir_all(self.datei("")).ok()?;
        let f = File::create(self.datei("sperre")).ok()?;
        f.try_lock().ok().map(|_| f)
    }
    /// Lässt sich das Programm hier gefahrlos austauschen? Das braucht Schreibrecht und einen zweiten Namen für dieselbe Datei.
    fn austauschbar(&self) -> bool {
        let p = self.datei("schreibprobe");
        let _ = fs::remove_file(&p);
        let gut = fs::create_dir_all(self.datei("")).is_ok() && fs::hard_link(&self.programm, &p).is_ok();
        let _ = fs::remove_file(p);
        gut
    }
    /// Legt `neu` an die Stelle des Programms und hebt das bisherige unter `alt` auf.
    /// Das Umbenennen ist ein einziger Schritt: Auch nach einem Absturz liegt dort immer ein ganzes Programm.
    /// Eine laufende EXE lässt sich unter Windows nur ersetzen, wenn sie noch einen zweiten Namen hat.
    fn tauschen(&self, neu: &Path, alt: &Path) -> io::Result<()> {
        if alt.exists() {
            fs::remove_file(alt)?;
        }
        fs::hard_link(&self.programm, alt)?;
        // Gleich nach dem Probelauf hält Windows oder ein Virenscanner die Datei manchmal noch kurz fest
        for _ in 0..30 {
            if fs::rename(neu, &self.programm).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        fs::rename(neu, &self.programm)
    }
    /// Zurück zur vorigen Fassung; `auf` wird nie wieder versucht
    fn zurueck(&self, von: &str, auf: &str) -> io::Result<()> {
        let kopie = self.datei("zurueck.exe");
        let _ = fs::remove_file(&kopie);
        fs::hard_link(self.vorige(von), &kopie)?;
        let schlecht = self.vorige(auf);
        self.tauschen(&kopie, &schlecht)?;
        // Läuft sie noch, bleibt sie bis zum nächsten Aufräumen liegen
        let _ = fs::remove_file(schlecht);
        self.aendern(|s| {
            s.probe = None;
            s.gesperrt.push(auf.into());
            s.meldung = Some(format!("Version {auf} ließ sich nicht starten. Es läuft weiter Version {von}."));
        })
    }
    /// Von den alten Fassungen bleibt nur diese eine
    fn aufraeumen(&self, behalten: &Path) {
        for p in fs::read_dir(self.datei("")).into_iter().flatten().flatten().map(|e| e.path()) {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if p != behalten && n.strip_prefix("AbletonSync-").and_then(|n| n.strip_suffix(".exe")).is_some_and(|v| Version::lesen(v).is_some()) {
                let _ = fs::remove_file(p);
            }
        }
    }
}

fn pruefsumme(p: &Path) -> io::Result<String> {
    let (mut f, mut h, mut b) = (File::open(p)?, Sha256::new(), vec![0; 1 << 16]);
    loop {
        match f.read(&mut b)? {
            0 => return Ok(hex(&h.finalize())),
            n => h.update(&b[..n]),
        }
    }
}

/// Lädt das Programm und legt es erst nach bestandener Prüfung als „geladen.exe“ ab
fn laden(q: &Quelle, ort: &Ort, a: &Angebot) -> Result<(), String> {
    let Some(_sperre) = ort.sperren() else { return Err("Ein anderes Fenster lädt das Update gerade schon.".into()) };
    if a.bytes == 0 || a.bytes > MAX_PROGRAMM {
        return Err("Das Update hat eine unerwartete Größe und wird nicht geladen.".into());
    }
    let summen = q.holen(&format!("{}/{}/{SUMMEN}", q.dateien, a.tag), 60).and_then(|r| r.into_body().into_with_config().limit(MAX_TEXT).read_to_string().map_err(|e| e.to_string()));
    let soll = summen.ok().and_then(|t| summe(&t)).ok_or("Zum Update fehlt die Prüfsumme. Es wird nicht eingespielt.")?;
    let teil = ort.datei("geladen.teil");
    let r = (|| {
        let r = q.holen(&format!("{}/{}/{DATEI}", q.dateien, a.tag), 1800)?;
        let mut von = r.into_body().into_with_config().limit(MAX_PROGRAMM).reader();
        let platte = |e: io::Error| format!("Das Update ließ sich nicht speichern: {e}");
        let (mut nach, mut h, mut b, mut n) = (File::create(&teil).map_err(platte)?, Sha256::new(), vec![0; 1 << 16], 0);
        loop {
            let k = von.read(&mut b).map_err(|e| format!("Das Update kam nicht ganz an: {e}"))?;
            if k == 0 {
                break;
            }
            n += k as u64;
            h.update(&b[..k]);
            nach.write_all(&b[..k]).map_err(platte)?;
        }
        if n != a.bytes || hex(&h.finalize()) != soll {
            return Err("Die Prüfsumme des Updates stimmt nicht. Es wird nicht eingespielt.".into());
        }
        #[cfg(unix)]
        nach.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(platte)?;
        nach.sync_all().map_err(platte)?;
        drop(nach);
        fs::rename(&teil, ort.geladen()).map_err(platte)?;
        ort.aendern(|s| s.bereit = Some(Bereit { version: a.version.to_string(), sha256: soll })).map_err(platte)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&teil);
    }
    r
}

// ---------- Einspielen ----------

enum Lauf {
    Gut,
    Schlecht,
    /// Die Datei ist gerade belegt, etwa vom Virenscanner
    Spaeter,
}

/// Startet die neue Fassung unsichtbar und lässt sich ihre Version nennen
fn probelauf(p: &Path, version: Version) -> Lauf {
    let mut k = match Command::new(p).arg(PROBE).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(k) => k,
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(32) => return Lauf::Spaeter,
        Err(_) => return Lauf::Schlecht,
    };
    let start = Instant::now();
    while let Ok(None) = k.try_wait() {
        if start.elapsed() > Duration::from_secs(30) {
            let _ = k.kill();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let gut = k.wait().is_ok_and(|s| s.success());
    let mut t = String::new();
    let _ = k.stdout.take().unwrap().take(100).read_to_string(&mut t);
    if gut && t.trim() == version.to_string() { Lauf::Gut } else { Lauf::Schlecht }
}

/// Ganz am Anfang aufrufen, mit gehaltener Programmsperre. Spielt eine bereitliegende Fassung ein und startet sie.
/// true: Eine andere Fassung läuft jetzt, dieses Programm soll sich beenden.
pub fn vor_dem_start(ort: &Ort, ich: Version, erlaubt: bool, args: &[String], sperre: &mut Sperre) -> bool {
    let s = ort.stand();
    if s == Stand::default() {
        return false;
    }
    let starten = |sperre: &mut Sperre| {
        sperre.los();
        Command::new(&ort.programm).args(args.iter().filter(|a| *a != EINSPIELEN)).spawn()
    };
    if let Some(p) = &s.probe {
        if Version::lesen(&p.auf) == Some(ich) {
            // Diese Fassung ist neu. Kam sie schon zweimal nicht richtig hoch, geht es zurück.
            if p.starts >= 2 && ort.zurueck(&p.von, &p.auf).is_ok() {
                if starten(sperre).is_ok() {
                    return true;
                }
                sperre.nehmen();
                return false;
            }
            let _ = ort.aendern(|s| s.probe.iter_mut().for_each(|p| p.starts += 1));
            return false;
        }
        // Das Einspielen wurde unterbrochen, bevor die neue Datei an ihrem Platz war
        let _ = ort.aendern(|s| s.probe = None);
    }
    let Some(b) = s.bereit else { return false };
    let Some(_einzeln) = ort.sperren() else { return false };
    let verwerfen = |meldung: Option<String>, sperren: bool| {
        let _ = fs::remove_file(ort.geladen());
        let _ = ort.aendern(|s| {
            s.bereit = None;
            if sperren {
                s.gesperrt.push(b.version.clone());
            }
            if meldung.is_some() {
                s.meldung = meldung;
            }
        });
        false
    };
    let Some(neu) = Version::lesen(&b.version).filter(|v| *v > ich && !s.gesperrt.contains(&b.version)) else { return verwerfen(None, false) };
    if !erlaubt {
        return false;
    }
    if pruefsumme(&ort.geladen()).ok().as_ref() != Some(&b.sha256) {
        return verwerfen(None, false);
    }
    let von = ich.to_string();
    match probelauf(&ort.geladen(), neu) {
        Lauf::Gut => {}
        Lauf::Spaeter => return false,
        Lauf::Schlecht => return verwerfen(Some(format!("Version {neu} ließ sich nicht starten. Es läuft weiter Version {von}.")), true),
    }
    let alt = ort.vorige(&von);
    ort.aufraeumen(&alt);
    // Erst vormerken, dann tauschen: So weiß die neue Fassung in jedem Fall, dass sie sich noch beweisen muss
    if ort.aendern(|s| s.probe = Some(Probe { von: von.clone(), auf: b.version.clone(), starts: 0 })).is_err() || ort.tauschen(&ort.geladen(), &alt).is_err() {
        let _ = ort.aendern(|s| s.probe = None);
        return false;
    }
    let _ = ort.aendern(|s| s.bereit = None);
    let zurueck = |sperre: &mut Sperre| {
        // Hat inzwischen jemand das Programm geöffnet, kümmert sich das
        if !sperre.nehmen() {
            return true;
        }
        let _ = ort.zurueck(&von, &b.version);
        false
    };
    let Ok(mut kind) = starten(sperre) else { return zurueck(sperre) };
    // Kurz zusehen, ob sie hochkommt. Danach passt sie beim nächsten Start selbst auf sich auf.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if ort.lesen().is_some_and(|s| s.probe.is_none()) {
            return true;
        }
        match kind.try_wait() {
            Ok(Some(s)) if !s.success() => return zurueck(sperre),
            Ok(Some(_)) => return true,
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    true
}

// ---------- Im laufenden Programm ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Lage {
    Ruht,
    Sucht,
    Laedt(String),
    Aktuell,
    /// Geladen und geprüft
    Bereit(String),
    /// Neue Version da, aber hier nicht austauschbar
    Hinweis(String),
    Fehler(String),
}

#[derive(Clone, Debug)]
pub struct Zustand {
    pub lage: Lage,
    /// Einmal kurz zeigen, etwa „Aktualisiert auf Version 1.2.3“
    pub meldung: Option<String>,
}

struct Innen {
    quelle: Quelle,
    ort: Option<Ort>,
    ich: Version,
    zustand: Mutex<Zustand>,
    neu_zeichnen: Box<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
pub struct Updater(Arc<Innen>);

impl Updater {
    pub fn neu(quelle: Quelle, ort: Option<Ort>, ich: Version, neu_zeichnen: impl Fn() + Send + Sync + 'static) -> Updater {
        let s = ort.as_ref().map(Ort::stand).unwrap_or_default();
        let da = s.bereit.map(|b| b.version).filter(|v| Version::lesen(v).is_some_and(|v| v > ich) && !s.gesperrt.contains(v));
        let frisch = s.probe.filter(|p| Version::lesen(&p.auf) == Some(ich)).map(|p| format!("Aktualisiert auf Version {}", p.auf));
        let z = Zustand { lage: da.map_or(Lage::Ruht, Lage::Bereit), meldung: frisch.or(s.meldung) };
        Updater(Arc::new(Innen { quelle, ort, ich, zustand: Mutex::new(z), neu_zeichnen: Box::new(neu_zeichnen) }))
    }

    pub fn zustand(&self) -> MutexGuard<'_, Zustand> {
        self.0.zustand.lock().unwrap()
    }

    fn lage(&self, l: Lage) {
        self.zustand().lage = l;
        (self.0.neu_zeichnen)();
    }

    /// Sieht kurz nach dem Start und dann einmal am Tag nach, solange `an` das erlaubt
    pub fn starten(&self, an: impl Fn() -> bool + Send + 'static) {
        let u = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(if cfg!(feature = "testbau") { 3 } else { 15 }));
            let mut wieder = Instant::now();
            loop {
                if an() && Instant::now() >= wieder {
                    // Ohne Netz, etwa gleich nach dem Einschalten, eine Stunde später noch einmal
                    wieder = Instant::now() + Duration::from_secs(if u.suchlauf(false) { 24 * 3600 } else { 3600 });
                }
                std::thread::sleep(Duration::from_secs(60));
            }
        });
    }

    /// „Jetzt suchen“
    pub fn suchen(&self) {
        let u = self.clone();
        std::thread::spawn(move || u.suchlauf(true));
    }

    /// Sucht und lädt. Von selbst bleibt ein Fehler still.
    pub fn suchlauf(&self, von_hand: bool) -> bool {
        let vorher = {
            let mut z = self.zustand();
            if matches!(z.lage, Lage::Sucht | Lage::Laedt(_)) {
                return true;
            }
            std::mem::replace(&mut z.lage, Lage::Sucht)
        };
        (self.0.neu_zeichnen)();
        let r = self.nachsehen();
        let gut = r.is_ok();
        self.lage(match r {
            // Was schon bereitliegt, bleibt bereit
            Ok(Lage::Aktuell) | Err(_) if matches!(vorher, Lage::Bereit(_)) => vorher,
            Ok(l) => l,
            Err(t) if von_hand => Lage::Fehler(t),
            Err(_) => Lage::Ruht,
        });
        gut
    }

    fn nachsehen(&self) -> Result<Lage, String> {
        let Some(a) = angebot(&self.0.quelle)?.filter(|a| a.version > self.0.ich) else { return Ok(Lage::Aktuell) };
        let v = a.version.to_string();
        let Some(ort) = self.0.ort.as_ref().filter(|o| o.austauschbar()) else { return Ok(Lage::Hinweis(v)) };
        let s = ort.stand();
        if s.gesperrt.contains(&v) {
            return Err(format!("Version {v} ließ sich auf diesem PC nicht starten und wird ausgelassen."));
        }
        if !s.bereit.is_some_and(|b| b.version == v && pruefsumme(&ort.geladen()).is_ok_and(|p| p == b.sha256)) {
            self.lage(Lage::Laedt(v.clone()));
            laden(&self.0.quelle, ort, &a)?;
        }
        Ok(Lage::Bereit(v))
    }

    /// Das Programm läuft nachweislich. Eine frisch eingespielte Fassung gilt damit als gut.
    pub fn laeuft(&self) {
        let Some(o) = self.0.ort.as_ref().filter(|o| o.datei("stand.json").exists()) else { return };
        let ich = self.0.ich.to_string();
        let _ = o.aendern(|s| {
            s.meldung = None;
            s.probe.take_if(|p| p.auf == ich);
        });
    }

    /// Startet die zweite Ausführung, die gleich einspielt. Danach muss sich dieses Programm beenden.
    pub fn neustart(&self) -> Result<(), String> {
        let o = self.0.ort.as_ref().ok_or("Der Ort des Programms ist unbekannt.")?;
        Command::new(&o.programm).arg(EINSPIELEN).spawn().map(|_| ()).map_err(|e| format!("Der Neustart hat nicht geklappt: {e}"))
    }

    /// Seite zum Herunterladen von Hand
    pub fn seite() -> String {
        format!("https://github.com/{REPO}/releases/latest")
    }
}

/// Darf von selbst eingespielt werden? Liest nur die Einstellungen.
pub fn von_selbst() -> bool {
    daten::json_laden::<daten::Einstellungen>(&daten::ordner().join("einstellungen.json")).unwrap_or_default().aktualisieren
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versionen() {
        let v = |t| Version::lesen(t);
        assert!(v("v0.10.0") > v("0.9.9") && v("1.0.0") > v("v0.99.99") && v("v1.2.3") == v("1.2.3"));
        for t in ["", "v", "1.2", "1.2.3.4", "1.2.3-rc1", "1.2.x", "+1.2.3", "1..3", "vv1.2.3", " 1.2.3", "99999999999.0.0"] {
            assert_eq!(v(t), None, "{t}");
        }
        assert_eq!(Version::diese().to_string(), VERSION);
    }

    #[test]
    fn summen() {
        let s = "ab".repeat(32);
        assert_eq!(summe(&format!("{}  anderes.exe\n{}  {DATEI}\r\n", "0".repeat(64), s.to_uppercase())), Some(s.clone()));
        assert_eq!(summe(&format!("{s} *{DATEI}")), Some(s.clone()));
        for t in [String::new(), format!("{s}  x{DATEI}"), format!("{s}  ../{DATEI}"), format!("abc  {DATEI}"), format!("{}g  {DATEI}", &s[1..])] {
            assert_eq!(summe(&t), None, "{t}");
        }
    }

    #[test]
    fn nur_github() {
        let q = Quelle::github();
        assert!(q.nur_https && q.neuestes.starts_with("https://api.github.com/repos/") && q.dateien.starts_with("https://github.com/"));
        // Unverschlüsselt geht gar nicht erst hinaus
        assert!(q.holen("http://127.0.0.1:9/", 5).err().unwrap().contains("https"), "ohne https");
    }
}
