//! Spricht mit der Nextcloud: Anmeldung im Browser (Login Flow v2) und Dateien über WebDAV
use crate::daten::Konto;
use base64::Engine;
use quick_xml::events::Event;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::fmt::{self, Write as _};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, UNIX_EPOCH};
use ureq::http::{Request, Response, Uri};
use ureq::{Agent, Body, ResponseExt, SendBody};

#[derive(Clone, Debug, PartialEq)]
pub enum Fehler {
    Abgebrochen,
    /// Das App-Passwort gilt nicht mehr
    Anmeldung,
    Voll,
    Netz(String),
    /// Jemand anderes war in der Zwischenzeit schneller
    Geaendert,
    Fehlt,
    /// Keine klare Antwort: Es kann trotzdem geklappt haben
    Offen,
    Anders(String),
}

impl Fehler {
    /// Dann haben auch alle weiteren Dateien keine Aussicht
    pub fn hoffnungslos(&self) -> bool {
        matches!(self, Fehler::Abgebrochen | Fehler::Anmeldung | Fehler::Voll | Fehler::Netz(_))
    }
}

impl fmt::Display for Fehler {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Fehler::Abgebrochen => "Abgebrochen",
            Fehler::Anmeldung => "Die Anmeldung gilt nicht mehr. Bitte neu anmelden.",
            Fehler::Voll => "In der Nextcloud ist kein Platz mehr.",
            Fehler::Netz(t) => return write!(f, "Keine Verbindung zur Nextcloud: {t}"),
            Fehler::Geaendert => "Die Datei wurde gerade woanders geändert. Der nächste Abgleich kümmert sich darum.",
            Fehler::Fehlt => "Die Datei gibt es in der Nextcloud nicht mehr.",
            Fehler::Offen => "Die Nextcloud ist mit dieser großen Datei noch nicht fertig. Bitte später noch einmal abgleichen.",
            Fehler::Anders(t) => t,
        })
    }
}

impl From<io::Error> for Fehler {
    fn from(e: io::Error) -> Self {
        Fehler::Anders(match e.raw_os_error() {
            Some(32 | 33) if cfg!(windows) => "Ein anderes Programm benutzt die Datei gerade.".into(),
            Some(112) if cfg!(windows) => "Auf dem Laufwerk ist kein Platz mehr.".into(),
            _ => e.to_string(),
        })
    }
}

type Antwort<T> = Result<T, Fehler>;

/// Zählt mit, was schon übertragen ist, und nimmt den Abbruch entgegen
#[derive(Clone, Default)]
pub struct Zaehler {
    pub gesamt: Arc<AtomicU64>,
    pub fertig: Arc<AtomicU64>,
    pub abbruch: Arc<AtomicBool>,
}

impl Zaehler {
    pub fn pruefen(&self) -> Antwort<()> {
        if self.abbruch.load(Relaxed) { Err(Fehler::Abgebrochen) } else { Ok(()) }
    }
}

struct Zaehlend<'a> {
    daten: &'a [u8],
    z: &'a Zaehler,
    gezaehlt: u64,
}

impl Read for Zaehlend<'_> {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        self.z.pruefen().map_err(|_| io::Error::other("abgebrochen"))?;
        let n = self.daten.read(p)?;
        self.gezaehlt += n as u64;
        self.z.fertig.fetch_add(n as u64, Relaxed);
        Ok(n)
    }
}

/// Eine Datei oder ein Ordner in der Nextcloud
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fern {
    pub weg: String,
    pub ordner: bool,
    pub etag: String,
    pub bytes: u64,
    pub sha1: Option<String>,
    /// Sekunden seit 1970
    pub zeit: i64,
}

fn agent(umleiten: u32) -> Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .max_redirects(umleiten)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        // Große Dateien setzt der Server erst am Ende zusammen, das kann dauern
        .timeout_recv_response(Some(Duration::from_secs(600)))
        .user_agent(format!("Ableton Sync ({})", crate::system::rechner()))
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

// ---------- Anmeldung ----------

/// Macht aus der Eingabe die Grundadresse und prüft, ob dort eine Nextcloud antwortet
pub fn server_finden(eingabe: &str) -> Result<String, String> {
    let t = eingabe.trim().trim_end_matches('/');
    let t = ["/index.php", "/apps/", "/login", "/remote.php", "/s/"].iter().fold(t, |t, x| t.split(x).next().unwrap());
    if t.is_empty() {
        return Err("Bitte die Adresse deiner Nextcloud eintragen.".into());
    }
    let t = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    if !t.starts_with("https://") && !t.starts_with("http://") {
        return Err("Die Adresse muss mit https:// beginnen.".into());
    }
    let mut a = agent(5).get(format!("{t}/status.php")).call().map_err(|e| format!("Unter {t} antwortet niemand: {e}"))?;
    let ende = a.get_uri().to_string();
    #[derive(Deserialize)]
    struct Status {
        installed: bool,
    }
    let nein = || format!("Unter {t} wurde keine Nextcloud gefunden.");
    if !a.body_mut().read_json::<Status>().map_err(|_| nein())?.installed {
        return Err(nein());
    }
    if t.starts_with("https://") && !ende.starts_with("https://") {
        return Err("Der Server leitet auf eine unverschlüsselte Adresse um. Das wäre unsicher.".into());
    }
    Ok(ende.split("/status.php").next().unwrap().to_string())
}

pub struct Anmeldung {
    pub browser: String,
    abfrage: String,
    token: String,
}

/// Manche Server nennen hinter einem Proxy die falsche Adresse. Es gilt immer die eingegebene.
fn auf_server(server: &str, url: &str) -> Option<String> {
    let (s, u): (Uri, Uri) = (server.parse().ok()?, url.parse().ok()?);
    Some(format!("{}://{}{}", s.scheme_str()?, s.authority()?, u.path_and_query()?))
}

pub fn anmelden(server: &str) -> Result<Anmeldung, String> {
    #[derive(Deserialize)]
    struct Poll {
        token: String,
        endpoint: String,
    }
    #[derive(Deserialize)]
    struct Start {
        poll: Poll,
        login: String,
    }
    let mut a = agent(0).post(format!("{server}/index.php/login/v2")).send_empty().map_err(|e| e.to_string())?;
    let falsch = || "Der Server hat die Anmeldung nicht angenommen.".to_string();
    let s: Start = a.body_mut().read_json().map_err(|_| falsch())?;
    Ok(Anmeldung {
        browser: auf_server(server, &s.login).ok_or_else(falsch)?,
        abfrage: auf_server(server, &s.poll.endpoint).ok_or_else(falsch)?,
        token: s.poll.token,
    })
}

impl Anmeldung {
    /// None: im Browser noch nicht bestätigt. Sonst Anmeldename und App-Passwort.
    pub fn fragen(&self) -> Result<Option<(String, String)>, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Da {
            login_name: String,
            app_password: String,
        }
        // Ein kurzer Aussetzer im Netz soll die Anmeldung nicht beenden
        let Ok(mut a) = agent(0).post(&self.abfrage).send_form([("token", self.token.as_str())]) else { return Ok(None) };
        match a.status().as_u16() {
            200 => a.body_mut().read_json::<Da>().map(|d| Some((d.login_name, d.app_password))).map_err(|e| e.to_string()),
            _ => Ok(None),
        }
    }
}

// ---------- Dateien ----------

#[derive(Clone)]
pub struct Wolke {
    agent: Agent,
    pub konto: Konto,
    kopf: String,
    /// Größere Dateien gehen in Stücken dieser Größe hoch (Nextcloud verlangt mindestens 5 MB)
    pub stueck: usize,
}

/// Bedingung beim Hochladen: Datei darf es noch nicht geben, oder sie muss noch die bekannte sein
#[derive(Clone, Debug, PartialEq)]
pub enum Nur {
    WennNeu,
    WennNoch(String),
}

pub fn kodieren(t: &str) -> String {
    let mut aus = String::new();
    for b in t.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => aus.push(b as char),
            _ => _ = write!(aus, "%{b:02X}"),
        }
    }
    aus
}

fn dekodieren(t: &str) -> String {
    let (b, mut aus, mut i) = (t.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| t.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        aus.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&aus).into_owned()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut t, b| {
        let _ = write!(t, "{b:02x}");
        t
    })
}

impl Wolke {
    pub fn neu(konto: Konto, kennwort: &str) -> Wolke {
        let kopf = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{kennwort}", konto.login)));
        // Ohne Umleitungen, damit das Passwort nie an eine andere Adresse geht
        Wolke { agent: agent(0), konto, kopf, stueck: 20_000_000 }
    }

    fn url(&self, weg: &str) -> String {
        format!("{}/remote.php/dav/files/{}/{}", self.konto.server, kodieren(&self.konto.uid), kodieren(weg))
    }

    /// Schickt eine Anfrage. Bei Aussetzern bis zu drei weitere Versuche.
    fn senden(&self, art: &str, url: &str, koepfe: &[(&str, &str)], daten: Option<(&[u8], &Zaehler)>) -> Antwort<Response<Body>> {
        self.senden_mal(art, url, koepfe, daten, 3)
    }

    fn senden_mal(&self, art: &str, url: &str, koepfe: &[(&str, &str)], daten: Option<(&[u8], &Zaehler)>, wiederholen: u32) -> Antwort<Response<Body>> {
        let mut versuch = 0;
        loop {
            let mut r = Request::builder().method(art).uri(url).header("Authorization", &self.kopf);
            for (k, w) in koepfe {
                r = r.header(*k, *w);
            }
            let falsch = |e: ureq::http::Error| Fehler::Anders(format!("Ungültige Anfrage: {e}"));
            let mut gesendet = 0;
            let a = match daten {
                None => self.agent.run(r.body(()).map_err(falsch)?),
                Some((d, z)) => {
                    z.pruefen()?;
                    let mut l = Zaehlend { daten: d, z, gezaehlt: 0 };
                    // Feste Länge angeben: Manche Server legen sonst leere Dateien an
                    let r = r.header("Content-Length", d.len()).body(SendBody::from_reader(&mut l)).map_err(falsch)?;
                    let a = self.agent.run(r);
                    gesendet = l.gezaehlt;
                    a
                }
            };
            let nochmal = match &a {
                Err(_) => true,
                Ok(a) => matches!(a.status().as_u16(), 423 | 429 | 502 | 503 | 504),
            };
            if let Some((_, z)) = daten {
                z.pruefen()?;
                if nochmal {
                    z.fertig.fetch_sub(gesendet, Relaxed);
                }
            }
            // Gesperrt oder zu viele Anfragen: da ist sicher noch nichts passiert
            let grenze = if a.as_ref().is_ok_and(|a| matches!(a.status().as_u16(), 423 | 429)) { 3 } else { wiederholen };
            if nochmal && versuch < grenze {
                versuch += 1;
                std::thread::sleep(Duration::from_millis(if cfg!(debug_assertions) { 50 } else { 1500 } << versuch));
                continue;
            }
            let a = a.map_err(|e| Fehler::Netz(e.to_string()))?;
            return match a.status().as_u16() {
                200..300 => Ok(a),
                401 => Err(Fehler::Anmeldung),
                404 => Err(Fehler::Fehlt),
                412 => Err(Fehler::Geaendert),
                507 => Err(Fehler::Voll),
                s => Err(Fehler::Anders(match s {
                    403 => "Die Nextcloud erlaubt das nicht (403).".into(),
                    413 => "Der Server nimmt so große Stücke nicht an (413).".into(),
                    423 => "Die Datei ist in der Nextcloud gerade gesperrt (423).".into(),
                    408 | 499 | 500..600 if art == "MOVE" => return Err(Fehler::Offen),
                    _ => format!("Die Nextcloud meldet Fehler {s} bei {art}."),
                })),
            };
        }
    }

    /// Fragt nach der internen Kennung und prüft damit zugleich die Anmeldung
    pub fn kennung(&self) -> Antwort<String> {
        #[derive(Deserialize)]
        struct Aussen {
            ocs: Mitte,
        }
        #[derive(Deserialize)]
        struct Mitte {
            data: Innen,
        }
        #[derive(Deserialize)]
        struct Innen {
            id: String,
        }
        let url = format!("{}/ocs/v2.php/cloud/user?format=json", self.konto.server);
        let mut a = self.senden("GET", &url, &[("OCS-APIRequest", "true")], None)?;
        a.body_mut().read_json::<Aussen>().map(|a| a.ocs.data.id).map_err(|e| Fehler::Anders(format!("Unerwartete Antwort der Nextcloud: {e}")))
    }

    pub fn abmelden(&self) {
        let _ = self.senden("DELETE", &format!("{}/ocs/v2.php/core/apppassword", self.konto.server), &[("OCS-APIRequest", "true")], None);
    }

    /// Der Ordner selbst und alles direkt darin. Wege sind vom Hauptordner des Benutzers aus.
    pub fn auflisten(&self, weg: &str, inhalt: bool) -> Antwort<Vec<Fern>> {
        const FRAGE: &str = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:prop><d:resourcetype/><d:getetag/><d:getcontentlength/><d:getlastmodified/><oc:size/><oc:checksums/></d:prop></d:propfind>"#;
        let koepfe = [("Depth", if inhalt { "1" } else { "0" }), ("Content-Type", "application/xml")];
        let mut a = self.senden("PROPFIND", &self.url(weg), &koepfe, Some((FRAGE.as_bytes(), &Zaehler::default())))?;
        let t = a.body_mut().with_config().limit(200_000_000).read_to_string().map_err(|e| Fehler::Netz(e.to_string()))?;
        antwort_lesen(&t, &self.konto.uid)
    }

    /// Alle Dateien unterhalb eines Ordners, Wege von dort aus, dazu das Kennzeichen des Ordners.
    /// Hat es noch den Wert `bekannt`, hat sich darunter nichts geändert, und die Liste fehlt.
    pub fn baum(&self, weg: &str, bekannt: Option<&str>, z: &Zaehler) -> Antwort<(String, Option<Vec<Fern>>)> {
        let mut etag = None;
        let (mut offen, mut aus) = (vec![weg.to_string()], vec![]);
        while let Some(o) = offen.pop() {
            z.pruefen()?;
            for mut f in self.auflisten(&o, true)? {
                if f.weg == o {
                    if etag.is_none() {
                        if bekannt == Some(&f.etag) {
                            return Ok((f.etag, None));
                        }
                        etag = Some(f.etag);
                    }
                } else if f.ordner {
                    offen.push(f.weg);
                } else if let Some(r) = f.weg.strip_prefix(weg).and_then(|r| r.strip_prefix('/')) {
                    f.weg = r.to_string();
                    aus.push(f);
                }
            }
        }
        Ok((etag.unwrap_or_default(), Some(aus)))
    }

    pub fn ordner_anlegen(&self, weg: &str) -> Antwort<()> {
        match self.senden("MKCOL", &self.url(weg), &[], None) {
            Err(Fehler::Anders(t)) if t.contains("405") => Ok(()),
            Err(Fehler::Anders(t)) if t.contains("409") => {
                let oben = weg.rsplit_once('/').ok_or(Fehler::Anders(t))?.0;
                self.ordner_anlegen(oben)?;
                self.senden("MKCOL", &self.url(weg), &[], None).map(|_| ())
            }
            r => r.map(|_| ()),
        }
    }

    pub fn loeschen(&self, weg: &str, etag: &str) -> Antwort<()> {
        match self.senden("DELETE", &self.url(weg), &[("If-Match", &format!("\"{etag}\""))], None) {
            Ok(_) | Err(Fehler::Fehlt) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Lädt eine Datei hoch und gibt Größe, SHA-1 und ihr neues Kennzeichen zurück.
    /// Ändert sie sich währenddessen, kommt nichts Halbes an, sondern ein Fehler zurück.
    pub fn hochladen(&self, datei: &Path, weg: &str, nur: &Nur, z: &Zaehler) -> Antwort<(u64, String, String)> {
        let vorher = std::fs::metadata(datei)?;
        let zeit = (crate::ableton::zeit_ms(&vorher) / 1000).to_string();
        let gleich = || std::fs::metadata(datei).is_ok_and(|m| m.len() == vorher.len() && m.modified().ok() == vorher.modified().ok());
        let veraendert = || Fehler::Anders("Die Datei wird gerade geändert. Bitte gleich noch einmal abgleichen.".into());
        let ziel = self.url(weg);
        let a;
        let sha;
        if vorher.len() <= self.stueck as u64 {
            let inhalt = std::fs::read(datei)?;
            if !gleich() || inhalt.len() as u64 != vorher.len() {
                return Err(veraendert());
            }
            sha = hex(&Sha1::digest(&inhalt));
            let marke = match nur {
                Nur::WennNeu => ("If-None-Match", "*".to_string()),
                Nur::WennNoch(e) => ("If-Match", format!("\"{e}\"")),
            };
            let summe = format!("SHA1:{sha}");
            a = self.senden("PUT", &ziel, &[(marke.0, &marke.1), ("X-OC-MTime", &zeit), ("OC-Checksum", &summe), ("Content-Type", "application/octet-stream")], Some((&inhalt, z)))?;
        } else {
            sha = pruefsumme(datei, z)?;
            let gesamt = vorher.len().to_string();
            let stueck = (self.stueck as u64).max(vorher.len() / 9_000 + 1) as usize;
            static NR: AtomicU64 = AtomicU64::new(0);
            let nr = format!("ableton-sync-{}-{}-{}", std::process::id(), UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos(), NR.fetch_add(1, Relaxed));
            let halde = format!("{}/remote.php/dav/uploads/{}/{nr}", self.konto.server, kodieren(&self.konto.uid));
            let mut etag_da = None;
            let r = (|| {
                self.senden("MKCOL", &halde, &[("Destination", &ziel)], None)?;
                let (mut f, mut summe, mut puffer) = (std::fs::File::open(datei)?, Sha1::new(), vec![]);
                for n in 1.. {
                    puffer.clear();
                    (&mut f).take(stueck as u64).read_to_end(&mut puffer)?;
                    if puffer.is_empty() {
                        break;
                    }
                    summe.update(&puffer);
                    self.senden("PUT", &format!("{halde}/{n:05}"), &[("Destination", &ziel), ("OC-Total-Length", &gesamt)], Some((&puffer, z)))?;
                }
                if hex(&summe.finalize()) != sha || !gleich() {
                    return Err(veraendert());
                }
                let marke = match nur {
                    Nur::WennNeu => ("Overwrite", "F".to_string()),
                    Nur::WennNoch(e) => ("If", format!("<{ziel}> ([\"{e}\"])")),
                };
                let k = [("Destination", ziel.as_str()), (marke.0, &marke.1), ("OC-Total-Length", &gesamt), ("X-OC-Mtime", &zeit), ("OC-Checksum", &format!("SHA1:{sha}"))];
                // Nicht blind wiederholen: Der Server arbeitet oft weiter, obwohl die Verbindung schon weg ist
                match self.senden_mal("MOVE", &format!("{halde}/.file"), &k, None, 0) {
                    Ok(a) => Ok(Some(a)),
                    Err(Fehler::Offen | Fehler::Netz(_)) => self.angekommen(weg, vorher.len(), &sha, nur, z).map(|e| {
                        etag_da = Some(e);
                        None
                    }),
                    Err(e) => Err(e),
                }
            })();
            // Setzt der Server vielleicht noch zusammen, bleiben die Stücke liegen. Er räumt sie später selbst weg.
            if r.as_ref().is_err_and(|e| *e != Fehler::Offen) {
                let _ = self.senden("DELETE", &halde, &[], None);
            }
            match (r?, etag_da) {
                (Some(x), _) => a = x,
                (None, e) => return Ok((vorher.len(), sha, e.unwrap_or_default())),
            }
        }
        let etag = a.headers().get("OC-ETag").and_then(|e| e.to_str().ok()).map(kennzeichen).filter(|e| !e.is_empty());
        let etag = match etag {
            Some(e) => e,
            None => self.auflisten(weg, false)?.pop().ok_or(Fehler::Fehlt)?.etag,
        };
        Ok((vorher.len(), sha, etag))
    }

    /// Wartet, bis eine große Datei fertig zusammengesetzt in der Nextcloud liegt, und gibt ihr Kennzeichen zurück
    fn angekommen(&self, weg: &str, bytes: u64, sha: &str, nur: &Nur, z: &Zaehler) -> Antwort<String> {
        let takt = Duration::from_millis(if cfg!(debug_assertions) { 20 } else { 3000 });
        // Auch eine langsame Platte schafft 5 MB in der Sekunde
        let frist = takt * 20 + Duration::from_secs(bytes / 5_000_000);
        let start = std::time::Instant::now();
        loop {
            z.pruefen()?;
            match self.auflisten(weg, false).map(|mut l| l.pop()) {
                Ok(Some(f)) if f.bytes == bytes && f.sha1.as_deref().is_none_or(|s| s == sha) && !matches!(nur, Nur::WennNoch(e) if *e == f.etag) => return Ok(f.etag),
                Err(e @ Fehler::Anmeldung) => return Err(e),
                _ if start.elapsed() > frist => return Err(Fehler::Offen),
                _ => std::thread::sleep(takt),
            }
        }
    }

    /// Schreibt den Inhalt nach `ziel` und gibt Größe und SHA-1 zurück
    pub fn herunterladen(&self, weg: &str, ziel: &Path, z: &Zaehler) -> Antwort<(u64, String)> {
        let mut versuch = 0;
        loop {
            let mut a = self.senden("GET", &self.url(weg), &[], None)?;
            let mut l = a.body_mut().with_config().limit(u64::MAX).reader();
            let mut f = std::fs::File::create(ziel)?;
            let (mut puffer, mut summe, mut n) = (vec![0; 1 << 17], Sha1::new(), 0u64);
            let r = loop {
                z.pruefen()?;
                match l.read(&mut puffer) {
                    Ok(0) => break Ok(()),
                    Ok(k) => {
                        f.write_all(&puffer[..k])?;
                        summe.update(&puffer[..k]);
                        z.fertig.fetch_add(k as u64, Relaxed);
                        n += k as u64;
                    }
                    Err(e) => break Err(Fehler::Netz(e.to_string())),
                }
            };
            match r {
                Ok(()) => {
                    f.sync_all()?;
                    return Ok((n, hex(&summe.finalize())));
                }
                Err(e) if versuch >= 3 => return Err(e),
                Err(_) => {
                    versuch += 1;
                    z.fertig.fetch_sub(n, Relaxed);
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}

pub fn pruefsumme(p: &Path, z: &Zaehler) -> Antwort<String> {
    let (mut f, mut puffer, mut summe) = (std::fs::File::open(p)?, vec![0; 1 << 20], Sha1::new());
    loop {
        z.pruefen()?;
        match f.read(&mut puffer)? {
            0 => return Ok(hex(&summe.finalize())),
            n => summe.update(&puffer[..n]),
        }
    }
}

fn kennzeichen(t: &str) -> String {
    t.trim().trim_start_matches("W/").trim_matches('"').to_string()
}

fn antwort_lesen(t: &str, uid: &str) -> Antwort<Vec<Fern>> {
    let kaputt = |e: String| Fehler::Anders(format!("Unlesbare Antwort der Nextcloud: {e}"));
    let mut r = quick_xml::Reader::from_str(t);
    let (mut aus, mut f, mut text) = (vec![], Fern::default(), String::new());
    loop {
        match r.read_event().map_err(|e| kaputt(e.to_string()))? {
            Event::Eof => return Ok(aus),
            Event::Start(e) => {
                text.clear();
                match e.local_name().as_ref() {
                    b"response" => f = Fern::default(),
                    b"collection" => f.ordner = true,
                    _ => {}
                }
            }
            Event::Empty(e) if e.local_name().as_ref() == b"collection" => f.ordner = true,
            Event::Text(e) => text += &e.decode().map_err(|e| kaputt(e.to_string()))?,
            Event::GeneralRef(e) => {
                let roh = format!("&{};", e.decode().map_err(|e| kaputt(e.to_string()))?);
                text += &quick_xml::escape::unescape(&roh).map_err(|e| kaputt(e.to_string()))?;
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"href" => {
                    let w = dekodieren(text.trim());
                    let marke = format!("/dav/files/{uid}/");
                    // Mit oder ohne „/“ am Ende; der Hauptordner selbst wird zum leeren Weg
                    f.weg = format!("{w}/").split_once(&marke).map(|x| x.1.trim_end_matches('/').to_string()).ok_or_else(|| kaputt(format!("Weg {w}")))?;
                }
                b"getetag" => f.etag = kennzeichen(&text),
                b"getcontentlength" => f.bytes = text.trim().parse().unwrap_or(0),
                // Nur Ordner haben allein diese Angabe
                b"size" if f.bytes == 0 => f.bytes = text.trim().parse().unwrap_or(0),
                b"getlastmodified" => f.zeit = httpdate::parse_http_date(text.trim()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64),
                // Mehrere Prüfsummen stehen durch Leerzeichen getrennt
                b"checksum" => f.sha1 = f.sha1.take().or_else(|| text.split_whitespace().find_map(|s| s.to_uppercase().strip_prefix("SHA1:").map(str::to_lowercase))),
                b"response" => aus.push(std::mem::take(&mut f)),
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liste_lesen() {
        let t = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">
        <d:response><d:href>/nc/remote.php/dav/files/dani%40x/A%20Project/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>&quot;aa&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
        <d:response><d:href>/nc/remote.php/dav/files/dani%40x/A%20Project/K%C3%BCrz%20%26%20gut.wav</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"bb"</d:getetag><d:getcontentlength>12</d:getcontentlength><d:getlastmodified>Thu, 01 Jan 1970 00:01:00 GMT</d:getlastmodified><oc:checksums><oc:checksum>MD5:1 SHA1:ABCD</oc:checksum></oc:checksums></d:prop></d:propstat></d:response></d:multistatus>"#;
        let l = antwort_lesen(t, "dani@x").unwrap();
        assert_eq!(l[0], Fern { weg: "A Project".into(), ordner: true, etag: "aa".into(), ..Default::default() });
        assert_eq!(l[1], Fern { weg: "A Project/Kürz & gut.wav".into(), etag: "bb".into(), bytes: 12, sha1: Some("abcd".into()), zeit: 60, ..Default::default() });
    }

    #[test]
    fn adressen() {
        assert_eq!(kodieren("a b/ü#%.wav"), "a%20b/%C3%BC%23%25.wav");
        assert_eq!(dekodieren(&kodieren("a b/ü#%.wav")), "a b/ü#%.wav");
        assert_eq!(auf_server("https://x.de/nc", "http://intern:80/nc/login/v2/poll?a=1").unwrap(), "https://x.de/nc/login/v2/poll?a=1");
    }
}
