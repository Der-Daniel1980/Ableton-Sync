//! Arbeitet im Hintergrund: anmelden, Projekte einlesen, abgleichen
use crate::ableton::{self, EXTERNE, Merker, Projekt};
use crate::abgleich::{Abgleich, Bericht, Ende, Stand, externer_weg, kontokennung, name_erlaubt};
use crate::daten::{self, Einstellungen, Konto, Versionen};
use crate::system;
use crate::wolke::{self, Fehler, Wolke, Zaehler};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Lage {
    Ruht,
    Wartet,
    Laeuft,
    Fertig(Bericht),
    Frage(usize, usize),
    Fehler(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zeile {
    pub name: String,
    pub lokal: Option<Projekt>,
    pub fern: Option<InWolke>,
    /// Kennzeichen in der Nextcloud beim letzten Abgleich, falls danach beide Seiten gleich waren
    pub wurzel: Option<String>,
    /// Letzter Abgleich, Sekunden seit 1970, 0 = nie
    pub zuletzt: i64,
    /// Seitdem auf dem PC geänderte Dateien
    pub geaendert: usize,
    /// Seitdem wurden andere Versionen ausgewählt
    pub anders_gewaehlt: bool,
    /// Fehlende Samples, die schon in „_Externe Samples“ liegen
    pub bereit: usize,
    pub lage: Lage,
}

impl Zeile {
    /// Seit dem letzten Abgleich hat sich in der Nextcloud etwas geändert
    pub fn fern_neu(&self) -> bool {
        self.wurzel.as_ref().zip(self.fern.as_ref()).is_some_and(|(w, f)| *w != f.etag)
    }
}

/// Ein Live-Set im Projekt, auf dem PC oder in der Nextcloud
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub weg: String,
    /// Letzte Änderung, Sekunden seit 1970
    pub zeit: i64,
    pub hier: bool,
    pub oben: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InWolke {
    pub bytes: u64,
    /// Letzte Änderung, Sekunden seit 1970
    pub zeit: i64,
    pub etag: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zugang {
    Aus,
    Sucht,
    Browser,
    An,
}

#[derive(Clone)]
pub struct Zustand {
    pub e: Einstellungen,
    pub zugang: Zugang,
    pub fehler: Option<String>,
    /// Die geltenden Projektordner
    pub ordner: Vec<PathBuf>,
    pub zeilen: Vec<Zeile>,
    pub liest: bool,
    pub gleicht_ab: bool,
    /// Was gerade passiert
    pub text: String,
    pub zaehler: Zaehler,
    /// Ergebnis der externen Samples im letzten Lauf
    pub externe: Option<Bericht>,
    pub live: bool,
    /// Die Liste aus der Nextcloud ist da. Sonst sagt ein fehlendes Projekt nichts aus.
    pub fern_gelesen: bool,
    /// Ordnerwahl in der Nextcloud: gezeigter Ordner und was darin liegt (None: wird geholt)
    pub blick: Option<(String, Option<Vec<String>>)>,
    /// Versionswahl: Projekt und seine Versionen, die neuesten zuerst (None: werden geholt)
    pub versionen: Option<(String, Option<Vec<Version>>)>,
}

enum Auftrag {
    Blaettern(String),
    Versionen(String),
    Einlesen,
    Anmelden(String),
    Abmelden,
    Abgleichen(Vec<String>, bool),
}

struct Innen {
    zustand: Mutex<Zustand>,
    ruhe: Condvar,
    abbruch: Arc<AtomicBool>,
    neu_zeichnen: Box<dyn Fn() + Send + Sync>,
    oeffnen: fn(&str),
}

#[derive(Clone)]
pub struct Motor(Arc<Innen>, Sender<Auftrag>);

/// „Lied Project“ → „Lied“
pub fn kurzname(n: &str) -> &str {
    n.strip_suffix(" Project").unwrap_or(n)
}

/// Die Projekte im Zielordner der Nextcloud
fn in_wolke(w: &Wolke, ziel: &str) -> Result<BTreeMap<String, InWolke>, Fehler> {
    let basis = format!("{ziel}/Projekte");
    match w.auflisten(&basis, true) {
        Ok(l) => Ok(l
            .into_iter()
            .filter(|f| f.ordner && f.weg != basis)
            .filter_map(|f| Some((f.weg.rsplit('/').next()?.to_string(), InWolke { bytes: f.bytes, zeit: f.zeit, etag: f.etag })))
            .filter(|(n, _)| name_erlaubt(n))
            .collect()),
        Err(Fehler::Fehlt) => Ok(BTreeMap::new()),
        Err(f) => Err(f),
    }
}

fn einstellungsdatei() -> PathBuf {
    daten::ordner().join("einstellungen.json")
}

impl Motor {
    pub fn starten(oeffnen: fn(&str), neu_zeichnen: impl Fn() + Send + Sync + 'static) -> Motor {
        let e: Einstellungen = daten::json_laden(&einstellungsdatei()).unwrap_or_default();
        let an = e.konto.as_ref().is_some_and(|k| system::kennwort_holen(&k.server).is_some());
        let z = Zustand {
            e,
            zugang: if an { Zugang::An } else { Zugang::Aus },
            fehler: None,
            ordner: vec![],
            zeilen: vec![],
            liest: true,
            gleicht_ab: false,
            text: String::new(),
            zaehler: Zaehler::default(),
            externe: None,
            live: false,
            fern_gelesen: false,
            blick: None,
            versionen: None,
        };
        let innen = Innen { zustand: Mutex::new(z), ruhe: Condvar::new(), abbruch: Default::default(), neu_zeichnen: Box::new(neu_zeichnen), oeffnen };
        let (tx, rx) = channel();
        let m = Motor(Arc::new(innen), tx);
        let n = m.clone();
        std::thread::spawn(move || n.arbeiten(rx));
        let n = m.clone();
        std::thread::spawn(move || {
            loop {
                let da = system::live_laeuft();
                if n.zustand().live != da {
                    n.aendern(|z| z.live = da);
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let n = m.clone();
        std::thread::spawn(move || n.wachen());
        m.einlesen();
        m
    }

    pub fn zustand(&self) -> MutexGuard<'_, Zustand> {
        self.0.zustand.lock().unwrap()
    }

    fn aendern(&self, f: impl FnOnce(&mut Zustand)) {
        f(&mut self.zustand());
        self.0.ruhe.notify_all();
        (self.0.neu_zeichnen)();
    }

    fn auftrag(&self, a: Auftrag) {
        let _ = self.1.send(a);
    }

    // ---------- Bedienung ----------

    pub fn einstellen(&self, f: impl FnOnce(&mut Einstellungen)) {
        self.aendern(|z| {
            f(&mut z.e);
            if let Err(e) = daten::json_sichern(&einstellungsdatei(), &z.e) {
                z.fehler = Some(format!("Die Einstellungen ließen sich nicht speichern: {e}"));
            }
        });
    }

    pub fn melden(&self, fehler: &str) {
        self.aendern(|z| z.fehler = Some(fehler.into()));
    }

    pub fn einlesen(&self) {
        self.aendern(|z| (z.liest, z.fehler) = (true, None));
        self.auftrag(Auftrag::Einlesen);
    }

    pub fn anmelden(&self, server: &str) {
        self.0.abbruch.store(false, Relaxed);
        self.aendern(|z| (z.zugang, z.fehler) = (Zugang::Sucht, None));
        self.auftrag(Auftrag::Anmelden(server.into()));
    }

    pub fn abmelden(&self) {
        self.auftrag(Auftrag::Abmelden);
    }

    pub fn abgleichen(&self, namen: Vec<String>, loeschen_erlaubt: bool) {
        {
            // Prüfen und Belegen in einem Zug: Bedienung und Automatik können zugleich kommen
            let mut z = self.zustand();
            if namen.is_empty() || z.gleicht_ab {
                return;
            }
            z.gleicht_ab = true;
        }
        self.0.abbruch.store(false, Relaxed);
        self.aendern(|z| {
            (z.fehler, z.externe) = (None, None);
            z.zeilen.iter_mut().filter(|x| namen.contains(&x.name)).for_each(|x| x.lage = Lage::Wartet);
        });
        self.auftrag(Auftrag::Abgleichen(namen, loeschen_erlaubt));
    }

    /// Zeigt in der Ordnerwahl diesen Ordner der Nextcloud
    pub fn blaettern(&self, weg: &str) {
        self.aendern(|z| z.blick = Some((weg.into(), None)));
        self.auftrag(Auftrag::Blaettern(weg.into()));
    }

    /// Schließt die Ordnerwahl; mit `nehmen` gilt ab jetzt der gezeigte Ordner
    pub fn blick_zu(&self, nehmen: bool) {
        let weg = self.zustand().blick.as_ref().map(|b| b.0.clone());
        self.aendern(|z| {
            z.blick = None;
            if nehmen {
                // Die alten Ergebnisse gelten für den alten Ordner
                z.zeilen.iter_mut().for_each(|x| x.lage = Lage::Ruht);
                (z.externe, z.fehler) = (None, None);
            }
        });
        if let Some(w) = weg.filter(|_| nehmen) {
            // Eine Ebene zu tief: „Projekte“ legt das Programm selbst im gewählten Ordner an
            let w = w.strip_suffix("/Projekte").unwrap_or(&w).to_string();
            self.einstellen(|e| e.ziel = w);
            self.einlesen();
        }
    }

    /// Zeigt die Versionen eines Projekts zur Auswahl
    pub fn versionen_zeigen(&self, projekt: &str) {
        self.aendern(|z| z.versionen = Some((projekt.into(), None)));
        self.auftrag(Auftrag::Versionen(projekt.into()));
    }

    pub fn versionen_zu(&self) {
        self.aendern(|z| z.versionen = None);
    }

    /// Ab jetzt nur diese Versionen abgleichen, None: das ganze Projekt
    pub fn versionen_waehlen(&self, projekt: &str, wahl: Option<Versionen>) {
        self.einstellen(|e| {
            match wahl {
                Some(v) => _ = e.versionen.insert(projekt.into(), v),
                None => _ = e.versionen.remove(projekt),
            };
        });
        self.versionen_zu();
        self.einlesen();
    }

    /// Holt ein Projekt aus der Nextcloud und hält es ab dann mit abgeglichen
    pub fn herunterladen(&self, namen: Vec<String>) {
        self.einstellen(|e| e.wahl.extend(namen.iter().cloned()));
        self.abgleichen(namen, false);
    }

    /// Alles Ausgewählte, das auf diesem PC liegt
    pub fn auswahl_abgleichen(&self) {
        let z = self.zustand().clone();
        if z.zugang == Zugang::An && !z.liest {
            self.abgleichen(z.zeilen.iter().filter(|x| x.lokal.is_some() && z.e.wahl.contains(&x.name)).map(|x| x.name.clone()).collect(), false);
        }
    }

    pub fn abbrechen(&self) {
        self.0.abbruch.store(true, Relaxed);
        self.0.ruhe.notify_all();
    }

    /// Beim Schließen: laufende Übertragung anhalten und kurz warten, bis der Stand gesichert ist
    pub fn beenden(&self) {
        self.abbrechen();
        let _ = self.0.ruhe.wait_timeout_while(self.zustand(), Duration::from_secs(4), |z| z.gleicht_ab);
    }

    // ---------- Arbeit ----------

    fn arbeiten(&self, rx: Receiver<Auftrag>) {
        let mut merker = Merker::laden();
        for a in rx {
            match a {
                Auftrag::Einlesen => self.lesen(&mut merker),
                Auftrag::Blaettern(weg) => {
                    let Some(w) = self.wolke() else { continue };
                    let r = w.auflisten(&weg, true).map(|l| {
                        let mut l: Vec<String> = l.into_iter().filter(|f| f.ordner && f.weg != weg).filter_map(|f| f.weg.rsplit('/').next().map(str::to_string)).collect();
                        l.sort_by_key(|n| n.to_lowercase());
                        l
                    });
                    self.aendern(|z| {
                        // Inzwischen weitergeblättert oder geschlossen: Antwort verwerfen
                        if z.blick.as_ref().is_some_and(|b| b.0 == weg) {
                            match r {
                                Ok(l) => z.blick = Some((weg, Some(l))),
                                Err(f) => (z.blick, z.fehler) = (None, Some(f.to_string())),
                            }
                        }
                    });
                }
                Auftrag::Versionen(n) => {
                    let (lokal, ziel, fern) = {
                        let z = self.zustand();
                        let x = z.zeilen.iter().find(|x| x.name == n);
                        (x.and_then(|x| x.lokal.clone()), z.e.ziel.clone(), x.is_some_and(|x| x.fern.is_some()))
                    };
                    let mut l: BTreeMap<String, Version> = BTreeMap::new();
                    for (w, s) in lokal.iter().flat_map(|p| &p.inhalt.sets) {
                        l.insert(w.clone(), Version { weg: w.clone(), zeit: s.zeit, hier: true, oben: false });
                    }
                    let mut fehler = None;
                    if let Some(w) = self.wolke().filter(|_| fern) {
                        match w.baum(&format!("{ziel}/Projekte/{n}"), None, &Zaehler::default()) {
                            Ok((_, b)) => {
                                for f in b.unwrap_or_default().into_iter().filter(|f| ableton::ist_set(&f.weg) && !ableton::ausgelassen(&f.weg) && name_erlaubt(&f.weg)) {
                                    l.entry(f.weg.clone()).or_insert(Version { weg: f.weg, zeit: f.zeit, hier: false, oben: false }).oben = true;
                                }
                            }
                            Err(f) => fehler = Some(f.to_string()),
                        }
                    }
                    let mut l: Vec<Version> = l.into_values().collect();
                    l.sort_by_key(|v| std::cmp::Reverse(v.zeit));
                    self.aendern(|z| {
                        if z.versionen.as_ref().is_some_and(|v| v.0 == n) {
                            z.versionen = (!l.is_empty() || fehler.is_none()).then_some((n, Some(l)));
                        }
                        z.fehler = fehler;
                    });
                }
                Auftrag::Anmelden(s) => {
                    let r = self.zugang_holen(&s);
                    let an = r.is_ok();
                    self.aendern(|z| {
                        z.zugang = if an { Zugang::An } else { Zugang::Aus };
                        z.fehler = r.err().filter(|f| !f.is_empty());
                    });
                    if an {
                        self.lesen(&mut merker);
                    }
                }
                Auftrag::Abmelden => {
                    if let Some(w) = self.wolke() {
                        w.abmelden();
                        system::kennwort_loeschen(&w.konto.server);
                    }
                    self.einstellen(|e| e.konto = None);
                    self.aendern(|z| (z.zugang, z.fehler) = (Zugang::Aus, None));
                }
                Auftrag::Abgleichen(namen, erlaubt) => {
                    self.lauf(&namen, erlaubt, &mut merker);
                    self.lesen(&mut merker);
                    self.aendern(|z| (z.gleicht_ab, z.text) = (false, String::new()));
                }
            }
        }
    }

    /// Automatik: gleicht ausgewählte Projekte ab, sobald sich auf einer Seite etwas getan hat
    fn wachen(&self) {
        const TEST: bool = cfg!(debug_assertions);
        // Nach dem Speichern kurz warten, bis Live mit allen Dateien fertig ist
        const RUHE: i64 = if TEST { 500 } else { 15_000 };
        const TAKT: Duration = Duration::from_millis(if TEST { 100 } else { 5000 });
        const WOLKE: Duration = Duration::from_millis(if TEST { 400 } else { 60_000 });
        struct Versuch {
            was: (u64, String, Option<BTreeSet<String>>),
            live: bool,
            wann: Instant,
        }
        let mut versuche: HashMap<String, Versuch> = HashMap::new();
        let mut zuletzt: Option<Instant> = None;
        let mut halt: Option<Instant> = None;
        let mut offline = false;
        // Zielordner und was dort schon gesehen wurde
        let mut bekannt: Option<(String, BTreeSet<String>)> = None;
        loop {
            std::thread::sleep(TAKT);
            // Wer abbricht, will nicht, dass es gleich wieder losgeht
            if self.0.abbruch.load(Relaxed) {
                if halt.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(600) {
                    continue;
                }
            } else {
                halt = None;
            }
            let z = self.zustand().clone();
            if !z.e.automatik || z.zugang != Zugang::An || z.liest || z.gleicht_ab {
                continue;
            }
            let Some(w) = self.wolke() else { continue };
            if zuletzt.is_none_or(|t| t.elapsed() > WOLKE) {
                zuletzt = Some(Instant::now());
                // Ohne Netz einfach beim nächsten Mal wieder
                let Ok(fern) = in_wolke(&w, &z.e.ziel) else {
                    offline = true;
                    continue;
                };
                let namen: BTreeSet<String> = fern.keys().cloned().collect();
                if let Some((_, b)) = bekannt.as_ref().filter(|b| b.0 == z.e.ziel) {
                    let neue: Vec<&str> = namen.difference(b).filter(|n| !z.zeilen.iter().any(|x| x.name == **n && x.lokal.is_some())).map(|n| kurzname(n)).collect();
                    if !neue.is_empty() {
                        system::hinweis(&format!("Neu in der Nextcloud: {}", neue.join(", ")));
                    }
                }
                let fehlt = namen.iter().any(|n| !z.zeilen.iter().any(|x| x.name == *n));
                bekannt = Some((z.e.ziel.clone(), namen));
                if fehlt || std::mem::take(&mut offline) {
                    self.einlesen();
                    continue;
                }
                self.aendern(|z| z.zeilen.iter_mut().for_each(|x| x.fern = fern.get(&x.name).cloned()));
            }
            let kennung = kontokennung(&w, &z.e.ziel);
            let jetzt = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
            let faellig: Vec<String> = self
                .zustand()
                .zeilen
                .clone()
                .into_iter()
                .filter(|x| z.e.wahl.contains(&x.name))
                .filter_map(|x| {
                    let pfad = &x.lokal.as_ref()?.pfad;
                    let (abdruck, geschrieben) = ableton::abdruck(pfad)?;
                    if (jetzt - geschrieben).abs() < RUHE {
                        return None;
                    }
                    let etag = x.fern.as_ref().map(|f| f.etag.clone()).unwrap_or_default();
                    let stand = Stand::laden(&x.name, &kennung, pfad);
                    // Jemand hat das ganze Projekt aus der Nextcloud genommen: nicht von selbst wieder hochladen
                    if stand.zuletzt > 0 && x.fern.is_none() {
                        return None;
                    }
                    let nur = z.e.nur(&x.name).cloned();
                    if stand.zuletzt > 0 && stand.nur == nur && stand.wurzel.as_ref() == Some(&etag) && stand.geaendert(pfad) == 0 {
                        return None;
                    }
                    let was = (abdruck, etag, nur);
                    if let Some(v) = versuche.get(&x.name)
                        && v.was == was
                    {
                        // Derselbe Zustand hatte schon keinen Erfolg: nach dem Schließen von Live gleich, sonst später noch einmal.
                        // Auf eine Rückfrage wird gewartet.
                        let live_zu = v.live && !z.live;
                        if matches!(x.lage, Lage::Frage(..)) || (!live_zu && v.wann.elapsed() < Duration::from_secs(600)) {
                            return None;
                        }
                    }
                    versuche.insert(x.name.clone(), Versuch { was, live: z.live, wann: Instant::now() });
                    Some(x.name)
                })
                .collect();
            if faellig.is_empty() {
                continue;
            }
            self.abgleichen(faellig.clone(), false);
            let z = self.0.ruhe.wait_while(self.zustand(), |z| z.gleicht_ab).unwrap().clone();
            // Nach dem eigenen Hochladen hat der Ordner ein neues Kennzeichen
            zuletzt = None;
            let mut t = vec![];
            for x in z.zeilen.iter().filter(|x| faellig.contains(&x.name)) {
                match &x.lage {
                    Lage::Frage(..) => t.push(format!("{}: Es würden viele Dateien gelöscht. Bitte im Fenster entscheiden.", kurzname(&x.name))),
                    Lage::Fertig(b) if !b.konflikte.is_empty() => t.push(format!("{}: Auf zwei PCs geändert, beide Fassungen sind da.", kurzname(&x.name))),
                    _ => {}
                }
            }
            if z.zugang == Zugang::Aus {
                t.push(Fehler::Anmeldung.to_string());
            }
            if !t.is_empty() {
                system::hinweis(&t.join("\n"));
            }
        }
    }

    fn wolke(&self) -> Option<Wolke> {
        let k = self.zustand().e.konto.clone()?;
        let kennwort = system::kennwort_holen(&k.server)?;
        Some(Wolke::neu(k, &kennwort))
    }

    /// Leerer Fehlertext heißt: vom Benutzer abgebrochen
    fn zugang_holen(&self, eingabe: &str) -> Result<(), String> {
        let server = wolke::server_finden(eingabe)?;
        let a = wolke::anmelden(&server)?;
        (self.0.oeffnen)(&a.browser);
        self.aendern(|z| z.zugang = Zugang::Browser);
        let start = Instant::now();
        let (login, kennwort) = loop {
            if self.0.abbruch.load(Relaxed) {
                return Err(String::new());
            }
            if let Some(x) = a.fragen()? {
                break x;
            }
            if start.elapsed() > Duration::from_secs(20 * 60) {
                return Err("Die Anmeldung ist abgelaufen. Bitte noch einmal versuchen.".into());
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        let mut konto = Konto { server, login, uid: String::new() };
        konto.uid = Wolke::neu(konto.clone(), &kennwort).kennung().map_err(|e| e.to_string())?;
        system::kennwort_ablegen(&konto.server, &konto.login, &kennwort).map_err(|e| format!("Windows konnte das App-Passwort nicht speichern: {e}"))?;
        self.einstellen(|e| e.konto = Some(konto));
        Ok(())
    }

    fn lesen(&self, merker: &mut Merker) {
        let (e, an) = {
            let z = self.zustand();
            (z.e.clone(), z.zugang == Zugang::An)
        };
        let live = ableton::aus_live();
        let ordner = if e.ordner.is_empty() { ableton::projektordner(&live) } else { e.ordner.clone() };
        merker.packs = live.packs;
        let mut da: BTreeMap<String, Projekt> = BTreeMap::new();
        let mut doppelt = vec![];
        for p in ordner.iter().flat_map(|o| ableton::projekte_finden(o)) {
            let nur = e.nur(&ableton::normal(&p.file_name().unwrap_or_default().to_string_lossy()));
            let Ok(p) = ableton::projekt_lesen(&p, merker, nur) else { continue };
            match da.get(&p.name) {
                // Überlappende Ordner finden dasselbe Projekt zweimal
                Some(x) if x.pfad == p.pfad => {}
                Some(_) => doppelt.push(p.pfad.display().to_string()),
                None => _ = da.insert(p.name.clone(), p),
            }
        }
        merker.sichern();
        let wolke = self.wolke().filter(|_| an);
        let mut fehler = None;
        let mut fern = BTreeMap::new();
        let mut gelesen = false;
        if let Some(w) = &wolke {
            match in_wolke(w, &e.ziel) {
                Ok(l) => (fern, gelesen) = (l, true),
                Err(f) => fehler = Some(f),
            }
        }
        if !doppelt.is_empty() && fehler.is_none() {
            fehler = Some(Fehler::Anders(format!("Diese Projekte heißen wie ein anderes und werden ausgelassen: {}", doppelt.join(", "))));
        }
        let namen: BTreeSet<&String> = da.keys().chain(fern.keys()).collect();
        let mut zeilen: Vec<Zeile> = namen
            .into_iter()
            .map(|n| {
                let lokal = da.get(n).cloned();
                let stand = wolke.as_ref().zip(lokal.as_ref()).map(|(w, p)| Stand::laden(n, &kontokennung(w, &e.ziel), &p.pfad));
                let stand = stand.filter(|s| s.zuletzt > 0);
                let bereit = lokal.as_ref().map_or(0, |p| {
                    let ort = p.pfad.parent().unwrap_or(&p.pfad).join(EXTERNE);
                    p.extern_fehlt.iter().filter_map(|f| externer_weg(Path::new(f))).filter(|w| ort.join(w).exists()).count()
                });
                Zeile {
                    name: n.clone(),
                    fern: fern.get(n).cloned(),
                    wurzel: stand.as_ref().and_then(|s| s.wurzel.clone()),
                    zuletzt: stand.as_ref().map_or(0, |s| s.zuletzt),
                    anders_gewaehlt: stand.as_ref().is_some_and(|s| s.nur.as_ref() != e.nur(n)),
                    geaendert: stand.zip(lokal.as_ref()).map_or(0, |(s, p)| s.geaendert(&p.pfad)),
                    bereit,
                    lage: Lage::Ruht,
                    lokal,
                }
            })
            .collect();
        zeilen.sort_by_key(|z| std::cmp::Reverse(z.lokal.as_ref().map_or(0, |p| p.zuletzt)));
        self.aendern(|z| {
            // Ergebnisse des letzten Laufs stehen lassen
            for neu in &mut zeilen {
                if let Some(alt) = z.zeilen.iter().find(|a| a.name == neu.name)
                    && !matches!(alt.lage, Lage::Laeuft | Lage::Wartet)
                {
                    neu.lage = alt.lage.clone();
                }
            }
            (z.zeilen, z.ordner, z.liest) = (zeilen, ordner, false);
            z.fern_gelesen = gelesen;
            if let Some(f) = fehler {
                if f == Fehler::Anmeldung {
                    z.zugang = Zugang::Aus;
                }
                z.fehler = Some(f.to_string());
            }
        });
    }

    fn zeile(&self, name: &str, lage: Lage) {
        self.aendern(|z| z.zeilen.iter_mut().filter(|x| x.name == name).for_each(|x| x.lage = lage.clone()));
    }

    /// Frischer Zähler für den nächsten Abschnitt, damit der Balken wieder bei null beginnt
    fn abschnitt(&self) -> Zaehler {
        let n = Zaehler { abbruch: self.0.abbruch.clone(), ..Default::default() };
        self.aendern(|z| z.zaehler = n.clone());
        n
    }

    fn lauf(&self, namen: &[String], erlaubt: bool, merker: &mut Merker) {
        let Some(w) = self.wolke() else {
            return self.aendern(|z| (z.zugang, z.fehler) = (Zugang::Aus, Some(Fehler::Anmeldung.to_string())));
        };
        let (e, ordner, zeilen) = {
            let z = self.zustand();
            (z.e.clone(), z.ordner.clone(), z.zeilen.clone())
        };
        // Ein geteilter Ordner kann verschwinden. Dann nicht heimlich einen eigenen gleichen Namens anlegen.
        let da = match w.auflisten(&e.ziel, false) {
            Err(Fehler::Fehlt) if e.ziel == daten::ZIEL => Ok(()),
            Err(Fehler::Fehlt) => Err(format!("Den Ordner „{}“ gibt es in deiner Nextcloud nicht mehr. Bitte in den Einstellungen neu wählen.", e.ziel)),
            Err(f) => {
                if f == Fehler::Anmeldung {
                    self.aendern(|z| z.zugang = Zugang::Aus);
                }
                Err(f.to_string())
            }
            Ok(_) => Ok(()),
        };
        if let Err(f) = da {
            return self.aendern(|z| {
                z.zeilen.iter_mut().filter(|x| x.lage == Lage::Wartet).for_each(|x| x.lage = Lage::Ruht);
                z.fehler = Some(f);
            });
        }
        let gemeldet = Mutex::new(Instant::now() - Duration::from_secs(1));
        let melden = |t: &str| {
            // Bei vielen kleinen Dateien nicht für jede neu zeichnen
            let mut g = gemeldet.lock().unwrap();
            if g.elapsed() > Duration::from_millis(80) {
                *g = Instant::now();
                self.aendern(|z| z.text = t.into());
            }
        };
        let (mut extern_hoch, mut extern_runter) = (BTreeSet::new(), BTreeMap::<PathBuf, Vec<String>>::new());
        let mut schluss = None;
        for n in namen {
            let lokal = zeilen.iter().find(|z| z.name == *n).and_then(|z| z.lokal.as_ref()).map(|p| p.pfad.clone());
            let Some(pfad) = lokal.or_else(|| ordner.first().map(|o| o.join(n))) else {
                self.zeile(n, Lage::Fehler("Lege zuerst in den Einstellungen einen Projektordner fest.".into()));
                continue;
            };
            // Ein abgezogenes Laufwerk darf nicht wie „alles gelöscht“ aussehen
            if !pfad.parent().is_some_and(|o| o.is_dir()) {
                self.zeile(n, Lage::Fehler(format!("Der Ordner {} ist nicht erreichbar.", pfad.parent().unwrap_or(&pfad).display())));
                continue;
            }
            self.zeile(n, Lage::Laeuft);
            let zaehler = self.abschnitt();
            let a = Abgleich { wolke: &w, ziel: &e.ziel, zaehler: &zaehler, live_offen: &system::live_laeuft, melden: &melden };
            let mut nur = e.nur(n).cloned();
            match a.projekt(n, &pfad, erlaubt, nur.as_ref()) {
                Ok(Ende::Fertig(b)) => {
                    // Die zweite Fassung einer gewählten Version gehört ab jetzt auch dazu
                    let neu: Vec<String> = b.konflikte.iter().filter(|k| ableton::ist_set(k)).cloned().collect();
                    if let Some(x) = nur.as_mut().filter(|_| !neu.is_empty()) {
                        x.extend(neu.iter().cloned());
                        self.einstellen(|e| {
                            if let Some(v) = e.versionen.get_mut(n) {
                                v.nur.extend(neu.iter().cloned());
                                v.bekannt.extend(neu);
                            }
                        });
                    }
                    self.zeile(n, Lage::Fertig(b));
                }
                Ok(Ende::Frage(pc, wolke)) => {
                    self.zeile(n, Lage::Frage(pc, wolke));
                    continue;
                }
                Err(f) => {
                    self.zeile(n, if f == Fehler::Abgebrochen { Lage::Ruht } else { Lage::Fehler(f.to_string()) });
                    if f.hoffnungslos() {
                        schluss = Some(f);
                        break;
                    }
                }
            }
            if let Ok(p) = ableton::projekt_lesen(&pfad, merker, nur.as_ref()) {
                extern_hoch.extend(p.externe(e.packs).cloned());
                extern_runter.entry(pfad.parent().unwrap().into()).or_default().extend(p.extern_fehlt);
            }
        }
        if schluss.is_none() {
            let zaehler = self.abschnitt();
            let a = Abgleich { wolke: &w, ziel: &e.ziel, zaehler: &zaehler, live_offen: &system::live_laeuft, melden: &melden };
            let r = a.externe_hoch(&extern_hoch.into_iter().collect::<Vec<_>>()).and_then(|mut b| {
                for (wurzel, fehlt) in &extern_runter {
                    let x = a.externe_runter(fehlt, wurzel)?;
                    b.externe_runter += x.externe_runter;
                    b.aufgeschoben += x.aufgeschoben;
                    b.probleme.extend(x.probleme);
                }
                Ok(b)
            });
            match r {
                Ok(b) => self.aendern(|z| z.externe = Some(b)),
                Err(f) => schluss = Some(f),
            }
        }
        self.aendern(|z| {
            z.zeilen.iter_mut().filter(|x| x.lage == Lage::Wartet).for_each(|x| x.lage = Lage::Ruht);
            if let Some(f) = schluss {
                if f == Fehler::Anmeldung {
                    z.zugang = Zugang::Aus;
                }
                z.fehler = Some(f.to_string());
            }
        });
    }
}
