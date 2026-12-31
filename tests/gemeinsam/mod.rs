//! Kleiner Test-Server, der sich an den benutzten Stellen wie eine Nextcloud verhält
#![allow(dead_code)]
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

pub const LOGIN: &str = "dani@test.de";
pub const UID: &str = "dani";
pub const KENNWORT: &str = "app-kennwort";

#[derive(Clone, Default)]
pub struct Knoten {
    pub ordner: bool,
    pub inhalt: Vec<u8>,
    pub etag: String,
    pub zeit: i64,
    pub summe: Option<String>,
}

#[derive(Default)]
pub struct Innen {
    pub baum: BTreeMap<String, Knoten>,
    halden: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    nr: u64,
    /// Nächste Anfrage dieser Art (und mit diesem Text im Weg) scheitert mit dem Status
    /// Beim Zusammensetzen großer Dateien: arbeitet erst so viele ms später, meldet aber gleich 504
    pub langsam: Option<u64>,
    pub stoerungen: Vec<(&'static str, &'static str, u16)>,
    pub protokoll: Vec<String>,
    pub bestaetigt: bool,
    pub gesperrt: bool,
}

#[derive(Clone)]
pub struct Server {
    pub adresse: String,
    innen: Arc<Mutex<Innen>>,
}

impl Innen {
    fn beruehren(&mut self, weg: &str) {
        self.nr += 1;
        let e = format!("e{}", self.nr);
        let mut w = weg;
        loop {
            if let Some(k) = self.baum.get_mut(w) {
                k.etag = e.clone();
            }
            if w.is_empty() {
                break;
            }
            w = w.rsplit_once('/').map_or("", |x| x.0);
        }
    }
    /// Legt eine Datei an, als käme sie von einem anderen PC
    pub fn legen(&mut self, weg: &str, inhalt: &[u8], mit_summe: bool) {
        for (i, _) in weg.match_indices('/') {
            if !self.baum.contains_key(&weg[..i]) {
                self.baum.insert(weg[..i].into(), Knoten { ordner: true, ..Default::default() });
            }
        }
        let summe = mit_summe.then(|| format!("SHA1:{}", hex(inhalt)));
        self.baum.insert(weg.into(), Knoten { inhalt: inhalt.into(), zeit: 1_700_000_000, summe, ..Default::default() });
        self.beruehren(weg);
    }
    pub fn baum_ohne(&mut self, vorn: &str) {
        self.baum.retain(|w, _| !(w.starts_with(vorn) && w.as_bytes().get(1).is_some_and(u8::is_ascii_digit)));
    }
    pub fn weg(&mut self, weg: &str) {
        let vorn = format!("{weg}/");
        self.baum.retain(|w, _| w != weg && !w.starts_with(&vorn));
        self.beruehren(weg);
    }
    pub fn text(&self, weg: &str) -> Option<String> {
        self.baum.get(weg).map(|k| String::from_utf8_lossy(&k.inhalt).into_owned())
    }
    pub fn dateien(&self) -> Vec<&str> {
        self.baum.iter().filter(|(_, k)| !k.ordner).map(|(w, _)| w.as_str()).collect()
    }
}

pub fn hex(b: &[u8]) -> String {
    Sha1::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

fn dekodieren(t: &str) -> String {
    let (b, mut aus, mut i) = (t.as_bytes(), vec![], 0);
    while i < b.len() {
        if b[i] == b'%' {
            aus.push(u8::from_str_radix(&t[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            aus.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(aus).unwrap()
}

type Antwort = (u16, Vec<(String, String)>, Vec<u8>);

impl Server {
    pub fn starten(adresse: &str) -> Server {
        let l = TcpListener::bind(adresse).unwrap();
        let mut i = Innen::default();
        i.baum.insert(String::new(), Knoten { ordner: true, etag: "e0".into(), ..Default::default() });
        let s = Server { adresse: format!("http://{}", l.local_addr().unwrap()), innen: Arc::new(Mutex::new(i)) };
        let t = s.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let t = t.clone();
                std::thread::spawn(move || t.bedienen(c));
            }
        });
        s
    }

    pub fn innen(&self) -> MutexGuard<'_, Innen> {
        self.innen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bedienen(&self, c: TcpStream) -> Option<()> {
        let mut l = BufReader::new(c.try_clone().unwrap());
        let mut z = String::new();
        l.read_line(&mut z).ok()?;
        let mut t = z.split_whitespace();
        let (art, url) = (t.next()?.to_string(), t.next()?.to_string());
        let mut k = BTreeMap::new();
        loop {
            let mut z = String::new();
            l.read_line(&mut z).ok()?;
            match z.trim().split_once(':') {
                Some((a, b)) => _ = k.insert(a.to_lowercase(), b.trim().to_string()),
                None => break,
            }
        }
        let mut daten = vec![];
        if let Some(n) = k.get("content-length") {
            l.take(n.parse().unwrap()).read_to_end(&mut daten).ok()?;
        }
        let (s, koepfe, inhalt) = if k.contains_key("transfer-encoding") { (400, vec![], vec![]) } else { self.antwort(&art, &url, &k, daten) };
        let mut c = c;
        let mut aus = format!("HTTP/1.1 {s} X\r\nConnection: close\r\nContent-Length: {}\r\n", inhalt.len());
        for (a, b) in koepfe {
            aus += &format!("{a}: {b}\r\n");
        }
        c.write_all(aus.as_bytes()).ok()?;
        c.write_all(b"\r\n").ok()?;
        c.write_all(&inhalt).ok()
    }

    fn antwort(&self, art: &str, url: &str, k: &BTreeMap<String, String>, daten: Vec<u8>) -> Antwort {
        let nur = |s: u16| (s, vec![], vec![]);
        let json = |t: String| (200, vec![("Content-Type".into(), "application/json".into())], t.into_bytes());
        let mut i = self.innen();
        let pfad = dekodieren(url.split('?').next().unwrap());
        i.protokoll.push(format!("{art} {pfad}"));
        match (art, pfad.as_str()) {
            ("GET", "/status.php") => return json(r#"{"installed":true,"versionstring":"32.0.0"}"#.into()),
            // Absichtlich mit falscher Adresse, wie hinter einem schlecht eingestellten Proxy
            ("POST", "/index.php/login/v2") => return json(r#"{"poll":{"token":"tok","endpoint":"http://intern.local/login/v2/poll"},"login":"http://intern.local/index.php/login/v2/flow/abc"}"#.into()),
            ("GET", "/index.php/login/v2/flow/abc") => {
                i.bestaetigt = true;
                return (200, vec![("Content-Type".into(), "text/html; charset=utf-8".into())], b"<h1>Test-Server: Zugriff erteilt</h1>".to_vec());
            }
            ("POST", "/login/v2/poll") => {
                return if i.bestaetigt && daten == b"token=tok" { json(format!(r#"{{"server":"http://intern.local","loginName":"{LOGIN}","appPassword":"{KENNWORT}"}}"#)) } else { nur(404) };
            }
            _ => {}
        }
        use base64::Engine;
        let soll = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{LOGIN}:{KENNWORT}")));
        if i.gesperrt || k.get("authorization") != Some(&soll) {
            return nur(401);
        }
        if let Some(n) = i.stoerungen.iter().position(|s| s.0 == art && pfad.contains(s.1)) {
            return nur(i.stoerungen.remove(n).2);
        }
        match (art, pfad.as_str()) {
            ("GET", "/ocs/v2.php/cloud/user") if k.contains_key("ocs-apirequest") => return json(format!(r#"{{"ocs":{{"meta":{{}},"data":{{"id":"{UID}"}}}}}}"#)),
            ("DELETE", "/ocs/v2.php/core/apppassword") => {
                i.gesperrt = true;
                return nur(200);
            }
            _ => {}
        }
        if let Some(rest) = pfad.strip_prefix(&format!("/remote.php/dav/uploads/{UID}/")) {
            let ziel = k.get("destination").map(|d| self.dateiweg(d));
            let (halde, stueck) = rest.split_once('/').unwrap_or((rest, ""));
            return match art {
                "DELETE" => {
                    i.halden.remove(halde);
                    nur(204)
                }
                _ if ziel.is_none() => nur(400),
                "MKCOL" => {
                    i.halden.insert(halde.into(), BTreeMap::new());
                    nur(201)
                }
                "PUT" => {
                    i.halden.get_mut(halde).unwrap().insert(stueck.into(), daten);
                    nur(201)
                }
                "MOVE" if stueck == ".file" => {
                    let ziel = ziel.unwrap();
                    // Wie die echte Nextcloud, wenn sie die Stücke schon verarbeitet
                    if !i.halden.contains_key(halde) {
                        return nur(403);
                    }
                    if let Some(ms) = i.langsam {
                        let inhalt: Vec<u8> = i.halden.remove(halde).unwrap().into_values().flatten().collect();
                        let (s, k) = (self.clone(), k.clone());
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(ms));
                            Self::ablegen(&mut s.innen(), &ziel, inhalt, &k);
                        });
                        return nur(504);
                    }
                    let da = i.baum.get(&ziel).map(|x| x.etag.clone());
                    let gut = match k.get("if") {
                        Some(b) => da.is_some_and(|e| *b == format!("<{}> ([\"{e}\"])", k["destination"])),
                        None => da.is_none() || k.get("overwrite").is_none_or(|o| o != "F"),
                    };
                    if !gut {
                        return nur(412);
                    }
                    let inhalt: Vec<u8> = i.halden.remove(halde).unwrap().into_values().flatten().collect();
                    if inhalt.len().to_string() != k["oc-total-length"] {
                        return nur(400);
                    }
                    Self::ablegen(&mut i, &ziel, inhalt, k)
                }
                _ => nur(405),
            };
        }
        let Some(weg) = pfad.strip_prefix(&format!("/remote.php/dav/files/{UID}")) else { return nur(404) };
        let weg = weg.trim_matches('/').to_string();
        let da = i.baum.get(&weg).cloned();
        let gut = match (k.get("if-match"), k.get("if-none-match")) {
            (Some(m), _) => da.as_ref().is_some_and(|d| *m == format!("\"{}\"", d.etag)),
            (_, Some(_)) => da.is_none(),
            _ => true,
        };
        match art {
            "PROPFIND" => {
                let Some(d) = da else { return nur(404) };
                let mut t = String::from(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns">"#);
                Self::eintrag(&mut t, &weg, &d);
                if k["depth"] == "1" && d.ordner {
                    for (w, d) in &i.baum {
                        if !w.is_empty() && w.rsplit_once('/').map_or("", |x| x.0) == weg {
                            Self::eintrag(&mut t, w, d);
                        }
                    }
                }
                (207, vec![], (t + "</d:multistatus>").into_bytes())
            }
            "MKCOL" if da.is_some() => nur(405),
            "MKCOL" if !i.baum.contains_key(weg.rsplit_once('/').map_or("", |x| x.0)) => nur(409),
            "MKCOL" => {
                i.baum.insert(weg.clone(), Knoten { ordner: true, ..Default::default() });
                i.beruehren(&weg);
                nur(201)
            }
            "GET" => da.map_or(nur(404), |d| (200, vec![], d.inhalt)),
            "DELETE" if da.is_none() => nur(404),
            _ if !gut => nur(412),
            "DELETE" => {
                i.weg(&weg);
                nur(204)
            }
            "PUT" => Self::ablegen(&mut i, &weg, daten, k),
            _ => nur(405),
        }
    }

    fn ablegen(i: &mut Innen, weg: &str, inhalt: Vec<u8>, k: &BTreeMap<String, String>) -> Antwort {
        if !i.baum.contains_key(weg.rsplit_once('/').map_or("", |x| x.0)) {
            return (409, vec![], vec![]);
        }
        let zeit = k.get("x-oc-mtime").map_or(0, |z| z.parse().unwrap());
        i.baum.insert(weg.into(), Knoten { inhalt, zeit, summe: k.get("oc-checksum").cloned(), ..Default::default() });
        i.beruehren(weg);
        (201, vec![("OC-ETag".into(), format!("\"{}\"", i.baum[weg].etag))], vec![])
    }

    fn dateiweg(&self, d: &str) -> String {
        dekodieren(d.strip_prefix(&format!("{}/remote.php/dav/files/{UID}/", self.adresse)).expect("Destination"))
    }

    fn eintrag(t: &mut String, weg: &str, k: &Knoten) {
        let mut href = format!("/remote.php/dav/files/{UID}/");
        for b in weg.bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.()".contains(&b) { href.push(b as char) } else { href += &format!("%{b:02x}") }
        }
        if k.ordner && !weg.is_empty() {
            href.push('/');
        }
        *t += &format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:getetag>&quot;{}&quot;</d:getetag>", k.etag);
        if k.ordner {
            *t += "<d:resourcetype><d:collection/></d:resourcetype><oc:size>1234567</oc:size><d:getlastmodified>Wed, 30 Dec 2026 10:00:00 GMT</d:getlastmodified>";
        } else {
            let zeit = httpdate::fmt_http_date(std::time::UNIX_EPOCH + std::time::Duration::from_secs(k.zeit as u64));
            *t += &format!("<d:resourcetype/><d:getcontentlength>{}</d:getcontentlength><d:getlastmodified>{zeit}</d:getlastmodified>", k.inhalt.len());
            if let Some(s) = &k.summe {
                *t += &format!("<oc:checksums><oc:checksum>{s}</oc:checksum></oc:checksums>");
            }
        }
        *t += "</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>";
    }
}
