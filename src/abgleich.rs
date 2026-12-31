//! Vergleicht PC, Nextcloud und den Stand des letzten Abgleichs und führt aus, was daraus folgt
use crate::ableton::{self, EXTERNE, Extern, Filter, PROJEKTINFO, TEIL, zeit_ms};
use crate::daten;
use crate::system;
use crate::wolke::{Fehler, Fern, Nur, Wolke, Zaehler, pruefsumme};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::UNIX_EPOCH;

const GLEICHZEITIG: usize = 4;

/// So lag eine Datei beim letzten Abgleich auf beiden Seiten
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Eintrag {
    pub bytes: u64,
    pub zeit: i64,
    pub sha: String,
    pub etag: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stand {
    /// Konto und Zielordner; passt eins davon nicht, gilt der Stand nicht
    konto: String,
    pfad: PathBuf,
    /// Kennzeichen des Ordners in der Nextcloud, falls beide Seiten zuletzt völlig gleich waren
    pub wurzel: Option<String>,
    pub zuletzt: i64,
    pub dateien: BTreeMap<String, Eintrag>,
    /// Beim letzten Abgleich gewählte Versionen, None: das ganze Projekt
    #[serde(default)]
    pub nur: Option<BTreeSet<String>>,
    /// Was deshalb übergangen wurde
    #[serde(default)]
    uebergangen: BTreeSet<String>,
}

impl Stand {
    fn datei(name: &str) -> PathBuf {
        use sha1::{Digest, Sha1};
        daten::ordner().join("stand").join(format!("{}.json", &crate::wolke::hex(&Sha1::digest(name))[..20]))
    }

    pub fn laden(name: &str, konto: &str, pfad: &Path) -> Stand {
        let s: Stand = daten::json_laden(&Self::datei(name)).unwrap_or_default();
        if s.konto == konto && s.pfad == pfad { s } else { Stand { konto: konto.into(), pfad: pfad.into(), ..Default::default() } }
    }

    fn sichern(&self, name: &str) -> Result<(), Fehler> {
        daten::json_sichern(&Self::datei(name), self).map_err(|e| Fehler::Anders(format!("Der Stand ließ sich nicht speichern: {e}")))
    }

    /// Wie viele Dateien sich auf dem PC seit dem letzten Abgleich geändert haben
    pub fn geaendert(&self, pfad: &Path) -> usize {
        let Ok(l) = ableton::dateien(pfad) else { return 0 };
        let zaehlt = |w: &String| self.nur.as_ref().is_none_or(|n| !self.uebergangen.contains(w) && !ableton::im_backup(w) && (!ableton::ist_set(w) || n.contains(w)));
        let neu = l.iter().filter(|(w, _)| zaehlt(w)).filter(|(w, (_, b, z))| self.dateien.get(*w).is_none_or(|e| (e.bytes, e.zeit) != (*b, *z))).count();
        neu + self.dateien.keys().filter(|w| zaehlt(w) && !l.contains_key(*w)).count()
    }
}

/// Kennung für Konto und Zielordner
pub fn kontokennung(w: &Wolke, ziel: &str) -> String {
    format!("{}|{}|{ziel}", w.konto.server, w.konto.uid)
}

/// Prüft einen Weg aus der Nextcloud, bevor daraus ein Pfad auf dem PC wird.
/// Nichts darf den Projektordner verlassen, und Windows muss den Namen kennen.
pub fn name_erlaubt(weg: &str) -> bool {
    weg.split('/').all(|t| {
        let stamm = t.split('.').next().unwrap().trim_end().to_uppercase();
        let geraet = ["CON", "PRN", "AUX", "NUL"].contains(&stamm.as_str())
            || ((stamm.starts_with("COM") || stamm.starts_with("LPT")) && stamm.chars().count() == 4 && stamm.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
        !t.is_empty() && !t.ends_with(['.', ' ']) && !geraet && !t.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
    })
}

fn gehoert_dazu(weg: &str) -> bool {
    !ableton::ausgelassen(weg) && !ableton::uebergehen(weg.rsplit('/').next().unwrap())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tat {
    Hoch(Nur),
    /// true: ersetzt die vorhandene Datei
    Runter(bool),
    /// Auf beiden Seiten da, aber unklar, ob gleich
    Vergleichen,
    LokalWeg,
    WolkeWeg,
    Vergessen,
}

/// Lokale Datei, wie sie der Plan braucht: seit dem letzten Abgleich geändert?
pub type Lokal = BTreeMap<String, bool>;

pub fn planen(lokal: &Lokal, fern: &BTreeMap<String, Fern>, stand: &BTreeMap<String, Eintrag>) -> Vec<(String, Tat)> {
    let wege: BTreeSet<&String> = lokal.keys().chain(fern.keys()).chain(stand.keys()).collect();
    let mut aus = vec![];
    for w in wege {
        let fern_neu = |b: &Eintrag, r: &Fern| r.etag != b.etag;
        let tat = match (lokal.get(w), fern.get(w), stand.get(w)) {
            (None, None, _) => Tat::Vergessen,
            (Some(_), None, None) => Tat::Hoch(Nur::WennNeu),
            (None, Some(_), None) => Tat::Runter(false),
            (Some(_), Some(_), None) => Tat::Vergleichen,
            (Some(geaendert), Some(r), Some(b)) => match (geaendert, fern_neu(b, r)) {
                (false, false) => continue,
                (true, false) => Tat::Hoch(Nur::WennNoch(r.etag.clone())),
                (false, true) => Tat::Runter(true),
                (true, true) => Tat::Vergleichen,
            },
            // Auf einer Seite gelöscht: nur nachziehen, wenn die andere seitdem unverändert ist
            (Some(false), None, Some(_)) => Tat::LokalWeg,
            (Some(true), None, Some(_)) => Tat::Hoch(Nur::WennNeu),
            (None, Some(r), Some(b)) => if fern_neu(b, r) { Tat::Runter(false) } else { Tat::WolkeWeg },
        };
        aus.push((w.clone(), tat));
    }
    aus
}

/// Plant nur für Dateien, die zur Auswahl gehören. Alle anderen werden nicht angefasst, auch nicht gelöscht.
fn plan_mit(f: &Filter, lokal: &Lokal, fern: &BTreeMap<String, Fern>, stand: &BTreeMap<String, Eintrag>) -> Vec<(String, Tat)> {
    let mut plan = planen(lokal, fern, stand);
    plan.retain(|p| f.dabei(&p.0));
    plan
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bericht {
    pub hoch: usize,
    pub runter: usize,
    pub geloescht: usize,
    pub konflikte: Vec<String>,
    /// Wartet, bis Live geschlossen ist
    pub aufgeschoben: usize,
    pub externe_hoch: usize,
    pub externe_runter: usize,
    pub probleme: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ende {
    Fertig(Bericht),
    /// Ungewöhnlich viele Löschungen: erst nachfragen (auf dem PC, in der Nextcloud)
    Frage(usize, usize),
}

pub struct Abgleich<'a> {
    pub wolke: &'a Wolke,
    pub ziel: &'a str,
    pub zaehler: &'a Zaehler,
    pub live_offen: &'a (dyn Fn() -> bool + Sync),
    pub melden: &'a (dyn Fn(&str) + Sync),
}

#[derive(Clone, Copy, PartialEq)]
enum Schritt {
    /// Holt bei Bedarf zuerst die gewählten Versionen, damit klar ist, welche Samples sie brauchen
    Ganz,
    NurSets,
    Rest,
}

/// Was die Helfer gemeinsam füllen
struct Gemeinsam<'b> {
    stand: Mutex<(&'b mut Stand, std::time::Instant)>,
    bericht: Mutex<&'b mut Bericht>,
    name: &'b str,
}

impl Gemeinsam<'_> {
    fn merken(&self, weg: &str, e: Option<Eintrag>) -> Result<(), Fehler> {
        let mut s = self.stand.lock().unwrap();
        match e {
            Some(e) => _ = s.0.dateien.insert(weg.into(), e),
            None => _ = s.0.dateien.remove(weg),
        }
        // Zwischendurch sichern, damit nach einem Abbruch nicht alles neu verglichen werden muss
        if s.1.elapsed().as_secs() >= 5 {
            s.1 = std::time::Instant::now();
            s.0.sichern(self.name)?;
        }
        Ok(())
    }
}

impl Abgleich<'_> {
    pub fn projekte_weg(&self) -> String {
        format!("{}/Projekte", self.ziel)
    }

    fn externe_weg(&self) -> String {
        format!("{}/Externe Samples", self.ziel)
    }

    /// Gleicht ein Projekt in beide Richtungen ab. `pfad` darf noch fehlen, dann kommt es ganz aus der Nextcloud.
    /// Mit `nur` werden bloß diese Versionen und ihre Samples abgeglichen. Alles andere bleibt auf beiden Seiten, wie es ist.
    pub fn projekt(&self, name: &str, pfad: &Path, loeschen_erlaubt: bool, nur: Option<&BTreeSet<String>>) -> Result<Ende, Fehler> {
        if !name_erlaubt(name) || name.contains('/') {
            return Err(Fehler::Anders("Dieser Projektname ist unter Windows nicht möglich.".into()));
        }
        let mut bericht = Bericht::default();
        // Nach einem Konflikt liegt eine zweite Fassung auf dem PC, die auch hoch muss
        let mut nur = nur.cloned();
        for runde in 0..2 {
            if let Some(f) = self.runde(name, pfad, loeschen_erlaubt, nur.as_ref(), Schritt::Ganz, &mut bericht)? {
                return Ok(f);
            }
            if let Some(n) = &mut nur {
                n.extend(bericht.konflikte.iter().filter(|k| ableton::ist_set(k)).cloned());
            }
            if runde > 0 || bericht.konflikte.is_empty() {
                break;
            }
        }
        // Mehrere Runden melden dasselbe Problem mehrmals
        let mut gesehen = BTreeSet::new();
        bericht.probleme.retain(|p| gesehen.insert(p.clone()));
        Ok(Ende::Fertig(bericht))
    }

    fn runde(&self, name: &str, pfad: &Path, loeschen_erlaubt: bool, nur: Option<&BTreeSet<String>>, schritt: Schritt, bericht: &mut Bericht) -> Result<Option<Ende>, Fehler> {
        let z = self.zaehler;
        (self.melden)("Vergleicht …");
        let basis = format!("{}/{name}", self.projekte_weg());
        let mut stand = Stand::laden(name, &kontokennung(self.wolke, self.ziel), pfad);
        let da = pfad.is_dir();
        // Fehlt der Ordner auf dem PC, wird die ganze Liste gebraucht, auch wenn sich in der Nextcloud nichts geändert hat
        // Ebenso bei ausgewählten Versionen: der Stand kennt dann nicht alles, was dort liegt.
        let alles_bekannt = da && nur.is_none() && stand.nur.is_none();
        let (etag, liste) = match self.wolke.baum(&basis, stand.wurzel.as_deref().filter(|_| alles_bekannt), z) {
            Ok((e, l)) => (Some(e), l),
            Err(Fehler::Fehlt) => (None, Some(vec![])),
            Err(e) => return Err(e),
        };
        if !da && etag.is_none() {
            return Err(Fehler::Anders("Dieses Projekt gibt es weder auf dem PC noch in der Nextcloud.".into()));
        }
        // Fehlt das Projekt auf einer Seite ganz, wird es dort neu angelegt. Gelöscht wird nie ein ganzes Projekt.
        if !da || etag.is_none() {
            stand.dateien.clear();
        }
        let mut fern: BTreeMap<String, Fern> = match liste {
            Some(l) => l.into_iter().map(|f| (f.weg.clone(), f)).collect(),
            None => stand.dateien.iter().map(|(w, e)| (w.clone(), Fern { weg: w.clone(), etag: e.etag.clone(), bytes: e.bytes, sha1: Some(e.sha.clone()), ..Default::default() })).collect(),
        };
        fern.retain(|w, _| gehoert_dazu(w));
        fern.retain(|w, _| {
            let ok = name_erlaubt(w);
            if !ok {
                bericht.probleme.push(format!("{w}: Diesen Namen kann Windows nicht speichern."));
            }
            ok
        });
        if !da {
            // Der alte Stand muss vorher weg: Sonst sähe es nach einem Abbruch so aus, als wäre hier alles gelöscht worden
            stand.sichern(name)?;
            fs::create_dir_all(pfad.join(PROJEKTINFO))?;
        }
        reste_entfernen(pfad);
        let dateien = ableton::dateien(pfad)?;
        let mut lokal = Lokal::new();
        for (w, (p, bytes, zeit)) in &dateien {
            z.pruefen()?;
            let geaendert = match stand.dateien.get_mut(w) {
                None => true,
                Some(e) if (e.bytes, e.zeit) == (*bytes, *zeit) => false,
                // Nur die Zeit ist neu: der Inhalt entscheidet
                Some(e) if e.bytes == *bytes && pruefsumme(p, z).is_ok_and(|s| s == e.sha) => {
                    e.zeit = *zeit;
                    false
                }
                Some(_) => true,
            };
            lokal.insert(w.clone(), geaendert);
        }
        let wege: BTreeSet<String> = lokal.keys().chain(fern.keys()).chain(stand.dateien.keys()).cloned().collect();
        let mut filter = Filter::default();
        if let Some(n) = nur {
            let klein: BTreeSet<String> = wege.iter().map(|w| w.to_lowercase()).collect();
            let sets = n.iter().filter_map(|w| Some((w, &dateien.get(w)?.0)));
            filter = Filter::neu(n, sets.map(|(w, p)| ableton::verweise(p).ok().map(|v| ableton::gebraucht(&v, w, pfad, |x| klein.contains(x)))));
            filter.extra = bericht.konflikte.iter().cloned().collect();
            filter.nur_sets = schritt == Schritt::NurSets;
        }
        let mut plan = plan_mit(&filter, &lokal, &fern, &stand.dateien);
        if nur.is_some() && schritt == Schritt::Ganz && plan.iter().any(|(w, t)| ableton::ist_set(w) && matches!(t, Tat::Runter(_) | Tat::Vergleichen)) {
            let f = self.runde(name, pfad, loeschen_erlaubt, nur, Schritt::NurSets, bericht)?;
            return if f.is_some() { Ok(f) } else { self.runde(name, pfad, loeschen_erlaubt, nur, Schritt::Rest, bericht) };
        }
        let abgeglichen = stand.dateien.keys().filter(|w| filter.dabei(w)).count();

        let zahl = |t: Tat| plan.iter().filter(|p| p.1 == t).count();
        let (weg_pc, weg_wolke) = (zahl(Tat::LokalWeg), zahl(Tat::WolkeWeg));
        if !loeschen_erlaubt && weg_pc + weg_wolke >= 5 && (weg_pc + weg_wolke) * 2 > abgeglichen {
            return Ok(Some(Ende::Frage(weg_pc, weg_wolke)));
        }
        if (self.live_offen)() {
            // Live soll nie erleben, dass sich unter ihm vorhandene Dateien ändern. Neue stören nicht.
            let vorher = plan.len();
            let bleibt: BTreeSet<String> = plan.iter().filter(|p| p.1 == Tat::LokalWeg).map(|p| p.0.to_lowercase()).collect();
            plan.retain(|(w, t)| match t {
                Tat::Runter(true) | Tat::LokalWeg => false,
                Tat::Runter(false) => !bleibt.contains(&w.to_lowercase()),
                // Gleiche Größe und Prüfsumme: das lässt sich auch bei offenem Live abhaken
                Tat::Vergleichen => fern[w].bytes == dateien[w].1,
                _ => true,
            });
            bericht.aufgeschoben = vorher - plan.len();
        }
        let ruhig = plan.is_empty() && bericht.aufgeschoben == 0 && bericht.probleme.is_empty();

        let bytes = |(w, t): &(String, Tat)| match t {
            Tat::Hoch(_) => dateien[w].1,
            Tat::Runter(_) | Tat::Vergleichen => fern[w].bytes,
            _ => 0,
        };
        z.gesamt.fetch_add(plan.iter().map(bytes).sum(), Relaxed);
        let (loeschungen, arbeit): (Vec<_>, Vec<_>) = plan.into_iter().partition(|p| matches!(p.1, Tat::LokalWeg | Tat::WolkeWeg | Tat::Vergessen));

        let g = Gemeinsam { stand: Mutex::new((&mut stand, std::time::Instant::now())), bericht: Mutex::new(bericht), name };
        let lokal_weg = |w: &str| -> Result<(), Fehler> {
            let (p, b, zt) = &dateien[w];
            if (self.live_offen)() {
                g.bericht.lock().unwrap().aufgeschoben += 1;
                return Ok(());
            }
            if fs::metadata(p).is_ok_and(|m| (m.len(), zeit_ms(&m)) == (*b, *zt)) {
                system::weglegen(p, pfad)?;
                g.bericht.lock().unwrap().geloescht += 1;
            }
            g.merken(w, None)
        };
        // Nur die Groß-/Kleinschreibung hat sich geändert: Windows braucht dafür erst den alten Namen weg
        let kommt: BTreeSet<String> = arbeit.iter().filter(|a| a.1 == Tat::Runter(false)).map(|a| a.0.to_lowercase()).collect();
        let (zuerst, danach): (Vec<_>, Vec<_>) = loeschungen.into_iter().partition(|l| l.1 == Tat::LokalWeg && kommt.contains(&l.0.to_lowercase()));
        for (w, _) in &zuerst {
            lokal_weg(w)?;
        }

        // Ordner in der Nextcloud anlegen
        if etag.is_none() {
            self.wolke.ordner_anlegen(&format!("{basis}/{PROJEKTINFO}"))?;
        }
        let mut ordner: BTreeSet<&str> = fern.keys().flat_map(|w| oberordner(w)).collect();
        for (w, _) in arbeit.iter().filter(|a| matches!(a.1, Tat::Hoch(_))) {
            for o in oberordner(w) {
                if ordner.insert(o) {
                    z.pruefen()?;
                    self.wolke.ordner_anlegen(&format!("{basis}/{o}"))?;
                }
            }
        }

        let ergebnis = parallel(&arbeit, |(w, tat)| {
            (self.melden)(w);
            let fernweg = format!("{basis}/{w}");
            let r = match tat {
                Tat::Hoch(nur) => self.hoch(&dateien[w].0, &fernweg, nur).and_then(|e| {
                    g.bericht.lock().unwrap().hoch += 1;
                    g.merken(w, Some(e))
                }),
                Tat::Runter(ersetzen) => {
                    let alt = ersetzen.then(|| g.stand.lock().unwrap().0.dateien[w].clone());
                    let ziel = dateien.get(w).map_or_else(|| pfad.join(w), |d| d.0.clone());
                    self.runter(&fernweg, &fern[w], &ziel, alt.as_ref()).and_then(|e| match e {
                        Geholt::Neu(e) => {
                            g.bericht.lock().unwrap().runter += 1;
                            g.merken(w, Some(e))
                        }
                        Geholt::Gleich(e) => g.merken(w, Some(e)),
                        Geholt::LiveOffen => {
                            g.bericht.lock().unwrap().aufgeschoben += 1;
                            Ok(())
                        }
                    })
                }
                _ => self.vergleichen(&g, w, &fernweg, &fern[w], &dateien[w].0),
            };
            match r {
                Err(e) if !e.hoffnungslos() => {
                    g.bericht.lock().unwrap().probleme.push(format!("{w}: {e}"));
                    Ok(())
                }
                r => r,
            }
        });

        // Löschungen zuletzt, und nur, wenn alles andere angekommen ist
        let ergebnis = ergebnis.and_then(|_| {
            if !g.bericht.lock().unwrap().probleme.is_empty() {
                return Ok(());
            }
            for (w, t) in &danach {
                z.pruefen()?;
                match t {
                    Tat::LokalWeg => lokal_weg(w)?,
                    Tat::WolkeWeg => match self.wolke.loeschen(&format!("{basis}/{w}"), &fern[w].etag) {
                        Ok(()) => {
                            g.bericht.lock().unwrap().geloescht += 1;
                            g.merken(w, None)?;
                        }
                        // Dort inzwischen geändert: beim nächsten Mal kommt die neue Fassung
                        Err(Fehler::Geaendert) => {}
                        Err(e) => return Err(e),
                    },
                    _ => g.merken(w, None)?,
                }
            }
            Ok(())
        });
        if schritt == Schritt::NurSets {
            stand.wurzel = None;
            stand.sichern(name)?;
            return ergebnis.map(|_| None);
        }
        stand.wurzel = etag.filter(|_| ruhig);
        if !ruhig && ergebnis.is_ok() && bericht.aufgeschoben == 0 && bericht.probleme.is_empty() {
            // Nachsehen, ob wirklich alles gleich ist. Nur dann fällt später auf, wenn jemand anderes etwas ändert.
            (self.melden)("Prüft das Ergebnis …");
            if let Ok((e, Some(l))) = self.wolke.baum(&basis, None, z) {
                let l: Vec<Fern> = l.into_iter().filter(|f| gehoert_dazu(&f.weg) && filter.dabei(&f.weg)).collect();
                if l.len() == stand.dateien.keys().filter(|w| filter.dabei(w)).count() && l.iter().all(|f| stand.dateien.get(&f.weg).is_some_and(|s| s.etag == f.etag)) {
                    stand.wurzel = Some(e);
                }
            }
        }
        if ergebnis.is_ok() {
            stand.zuletzt = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs() as i64;
            stand.nur = nur.cloned();
            // Abgewähltes vergessen: Wer es hier löscht und später wieder wählt, will es zurück und nicht überall löschen
            stand.dateien.retain(|w, _| filter.dabei(w));
            stand.uebergangen = wege.into_iter().filter(|w| !filter.dabei(w)).collect();
        }
        stand.sichern(name)?;
        ergebnis.map(|_| None)
    }

    fn hoch(&self, datei: &Path, weg: &str, nur: &Nur) -> Result<Eintrag, Fehler> {
        let zeit = zeit_ms(&fs::metadata(datei)?);
        let (bytes, sha, etag) = self.wolke.hochladen(datei, weg, nur, self.zaehler)?;
        Ok(Eintrag { bytes, zeit, sha, etag })
    }

    /// Lädt in eine Nebendatei und tauscht erst zum Schluss. `alt` ist der bekannte Stand der Datei, die ersetzt wird.
    fn runter(&self, weg: &str, f: &Fern, ziel: &Path, alt: Option<&Eintrag>) -> Result<Geholt, Fehler> {
        let neu = |sha: String, bytes, zeit| Eintrag { bytes, zeit, sha, etag: f.etag.clone() };
        if let Some(a) = alt
            && f.sha1.as_ref() == Some(&a.sha)
        {
            self.zaehler.fertig.fetch_add(f.bytes, Relaxed);
            return Ok(Geholt::Gleich(neu(a.sha.clone(), a.bytes, a.zeit)));
        }
        fs::create_dir_all(ziel.parent().unwrap())?;
        let teil = nebendatei(ziel);
        let r = (|| {
            let (bytes, sha) = self.wolke.herunterladen(weg, &teil, self.zaehler)?;
            if bytes != f.bytes || f.sha1.as_ref().is_some_and(|s| *s != sha) {
                return Err(Fehler::Anders("Die Datei kam nicht heil an. Bitte noch einmal abgleichen.".into()));
            }
            if let Some(a) = alt.filter(|a| a.sha == sha) {
                return Ok(Geholt::Gleich(neu(sha, a.bytes, a.zeit)));
            }
            if f.zeit > 0 {
                fs::File::options().write(true).open(&teil)?.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(f.zeit as u64))?;
            }
            if alt.is_some() && (self.live_offen)() {
                return Ok(Geholt::LiveOffen);
            }
            let jetzt = fs::metadata(ziel).ok().map(|m| (m.len(), zeit_ms(&m)));
            if jetzt != alt.map(|a| (a.bytes, a.zeit)) {
                return Err(Fehler::Anders("Die Datei wurde gerade auf dem PC geändert. Bitte noch einmal abgleichen.".into()));
            }
            fs::rename(&teil, ziel)?;
            Ok(Geholt::Neu(neu(sha, bytes, zeit_ms(&fs::metadata(ziel)?))))
        })();
        if teil.exists() {
            let _ = fs::remove_file(&teil);
        }
        r
    }

    /// Beide Seiten haben die Datei. Ist der Inhalt verschieden, bleiben beide Fassungen erhalten.
    fn vergleichen(&self, g: &Gemeinsam, w: &str, weg: &str, f: &Fern, datei: &Path) -> Result<(), Fehler> {
        let m = fs::metadata(datei)?;
        let sha = pruefsumme(datei, self.zaehler)?;
        let gleich = Eintrag { bytes: m.len(), zeit: zeit_ms(&m), sha: sha.clone(), etag: f.etag.clone() };
        if f.bytes == m.len() && f.sha1.as_ref() == Some(&sha) {
            self.zaehler.fertig.fetch_add(f.bytes, Relaxed);
            return g.merken(w, Some(gleich));
        }
        let teil = nebendatei(datei);
        let r = (|| {
            let (bytes, fern_sha) = self.wolke.herunterladen(weg, &teil, self.zaehler)?;
            if fern_sha == sha {
                return g.merken(w, Some(gleich));
            }
            if bytes != f.bytes || f.sha1.as_ref().is_some_and(|s| *s != fern_sha) {
                return Err(Fehler::Anders("Die Datei kam nicht heil an. Bitte noch einmal abgleichen.".into()));
            }
            if (self.live_offen)() {
                g.bericht.lock().unwrap().aufgeschoben += 1;
                return Ok(());
            }
            // Erst die fremde Fassung unter eigenem Namen sichern, dann die eigene hochladen
            let zweite = freier_name(datei, f.zeit);
            if f.zeit > 0 {
                fs::File::options().write(true).open(&teil)?.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(f.zeit as u64))?;
            }
            fs::rename(&teil, &zweite)?;
            let name = ableton::normal(&zweite.file_name().unwrap().to_string_lossy());
            g.bericht.lock().unwrap().konflikte.push(w.rsplit_once('/').map_or(name.clone(), |o| format!("{}/{name}", o.0)));
            self.zaehler.gesamt.fetch_add(m.len(), Relaxed);
            let e = self.hoch(datei, weg, &Nur::WennNoch(f.etag.clone()))?;
            g.bericht.lock().unwrap().hoch += 1;
            g.merken(w, Some(e))
        })();
        if teil.exists() {
            let _ = fs::remove_file(&teil);
        }
        r
    }

    /// Lädt Samples hoch, die außerhalb der Projektordner liegen. Jede Datei liegt in der Nextcloud nur einmal.
    pub fn externe_hoch(&self, externe: &[Extern]) -> Result<Bericht, Fehler> {
        let z = self.zaehler;
        let mut bericht = Bericht::default();
        if externe.is_empty() {
            return Ok(bericht);
        }
        (self.melden)("Vergleicht externe Samples …");
        let basis = self.externe_weg();
        let mut stand = Stand::laden("|externe", &kontokennung(self.wolke, self.ziel), Path::new(""));
        let fern = self.externe_liste(&mut stand)?;
        let mut arbeit = vec![];
        for e in externe {
            let Some(w) = externer_weg(&e.pfad) else {
                bericht.probleme.push(format!("{}: Dieser Pfad lässt sich in der Nextcloud nicht ablegen.", e.pfad.display()));
                continue;
            };
            let Ok(m) = fs::metadata(&e.pfad) else { continue };
            let bekannt = stand.dateien.get(&w);
            let gleich = bekannt.is_some_and(|b| (b.bytes, b.zeit) == (m.len(), zeit_ms(&m)));
            match fern.get(&w) {
                Some(r) if gleich && bekannt.unwrap().etag == r.etag => {}
                r => arbeit.push((w, e.pfad.clone(), m.len(), r.cloned())),
            }
        }
        // Zwei Wege zur selben Datei (etwa aus „_Externe Samples“) nur einmal
        arbeit.sort_by(|a, b| a.0.cmp(&b.0));
        arbeit.dedup_by(|a, b| a.0 == b.0);
        z.gesamt.fetch_add(arbeit.iter().map(|a| a.2).sum(), Relaxed);
        let mut ordner: BTreeSet<&str> = fern.keys().flat_map(|w| oberordner(w)).collect();
        for a in arbeit.iter().filter(|a| a.3.is_none()) {
            for o in oberordner(&a.0) {
                if ordner.insert(o) {
                    z.pruefen()?;
                    self.wolke.ordner_anlegen(&format!("{basis}/{o}"))?;
                }
            }
        }
        let g = Gemeinsam { stand: Mutex::new((&mut stand, std::time::Instant::now())), bericht: Mutex::new(&mut bericht), name: "|externe" };
        let r = parallel(&arbeit, |(w, datei, bytes, r)| {
            (self.melden)(w);
            let e = (|| {
                let mut nur = Nur::WennNeu;
                if let Some(r) = r {
                    let m = fs::metadata(datei)?;
                    let sha = pruefsumme(datei, z)?;
                    if r.bytes == m.len() && r.sha1.as_ref().is_none_or(|s| *s == sha) {
                        z.fertig.fetch_add(*bytes, Relaxed);
                        return g.merken(w, Some(Eintrag { bytes: m.len(), zeit: zeit_ms(&m), sha, etag: r.etag.clone() }));
                    }
                    let bekannt = g.stand.lock().unwrap().0.dateien.get(w).cloned();
                    if bekannt.is_none_or(|b| b.etag != r.etag) {
                        return Err(Fehler::Anders("In der Nextcloud liegt unter diesem Pfad schon eine andere Datei. Sie bleibt, wie sie ist.".into()));
                    }
                    nur = Nur::WennNoch(r.etag.clone());
                }
                let e = self.hoch(datei, &format!("{basis}/{w}"), &nur)?;
                g.bericht.lock().unwrap().externe_hoch += 1;
                g.merken(w, Some(e))
            })();
            match e {
                Err(e) if !e.hoffnungslos() => {
                    g.bericht.lock().unwrap().probleme.push(format!("{w}: {e}"));
                    Ok(())
                }
                r => r,
            }
        });
        stand.sichern("|externe")?;
        r.map(|_| bericht)
    }

    fn externe_liste(&self, stand: &mut Stand) -> Result<BTreeMap<String, Fern>, Fehler> {
        match self.wolke.baum(&self.externe_weg(), None, self.zaehler) {
            Ok((_, l)) => Ok(l.unwrap_or_default().into_iter().map(|f| (f.weg.clone(), f)).collect()),
            Err(Fehler::Fehlt) => {
                stand.dateien.clear();
                self.wolke.ordner_anlegen(&self.externe_weg())?;
                Ok(BTreeMap::new())
            }
            Err(e) => Err(e),
        }
    }

    /// Holt Samples, die einem Projekt auf diesem PC fehlen, nach „_Externe Samples“ neben den Projekten
    pub fn externe_runter(&self, fehlend: &[String], wurzel: &Path) -> Result<Bericht, Fehler> {
        let mut bericht = Bericht::default();
        let gesucht: BTreeSet<String> = fehlend.iter().filter_map(|p| externer_weg(Path::new(p))).filter(|w| !wurzel.join(EXTERNE).join(w).exists()).collect();
        if gesucht.is_empty() {
            return Ok(bericht);
        }
        (self.melden)("Sucht fehlende Samples …");
        let fern = self.externe_liste(&mut Stand::default())?;
        let arbeit: Vec<&Fern> = gesucht.iter().filter_map(|w| fern.get(w)).collect();
        self.zaehler.gesamt.fetch_add(arbeit.iter().map(|f| f.bytes).sum(), Relaxed);
        let b = Mutex::new(&mut bericht);
        parallel(&arbeit, |f| {
            (self.melden)(&f.weg);
            match self.runter(&format!("{}/{}", self.externe_weg(), f.weg), f, &wurzel.join(EXTERNE).join(&f.weg), None) {
                Ok(Geholt::LiveOffen) => b.lock().unwrap().aufgeschoben += 1,
                Ok(_) => b.lock().unwrap().externe_runter += 1,
                Err(e) if e.hoffnungslos() => return Err(e),
                Err(e) => b.lock().unwrap().probleme.push(format!("{}: {e}", f.weg)),
            }
            Ok(())
        })?;
        Ok(bericht)
    }
}

enum Geholt {
    Neu(Eintrag),
    /// Inhalt war schon derselbe
    Gleich(Eintrag),
    LiveOffen,
}

/// Weg eines externen Samples in der Nextcloud. Schon einmal heruntergeladene behalten ihren ursprünglichen.
pub fn externer_weg(p: &Path) -> Option<String> {
    let w = ableton::weg_in_wolke(p)?;
    let marke = format!("/{EXTERNE}/");
    Some(w.rsplit_once(&marke).map_or(w.clone(), |x| x.1.to_string()))
}

/// „a/b/c.wav“ → „a“, „a/b“
fn oberordner(w: &str) -> impl Iterator<Item = &str> {
    w.match_indices('/').map(move |(i, _)| &w[..i])
}

fn nebendatei(p: &Path) -> PathBuf {
    let mut t = p.as_os_str().to_owned();
    t.push(TEIL);
    t.into()
}

/// Halbe Dateien eines abgebrochenen Laufs
fn reste_entfernen(p: &Path) {
    for e in fs::read_dir(p).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => reste_entfernen(&e.path()),
            Ok(t) if t.is_file() && e.file_name().to_string_lossy().ends_with(TEIL) => _ = fs::remove_file(e.path()),
            _ => {}
        }
    }
}

/// „Song.als“ → „Song (andere Fassung 2026-12-30).als“
fn freier_name(p: &Path, zeit: i64) -> PathBuf {
    let stamm = p.file_stem().unwrap_or_default().to_string_lossy();
    let endung = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|n| {
            let nr = if n == 1 { String::new() } else { format!(" {n}") };
            p.with_file_name(format!("{stamm} (andere Fassung {}{nr}){endung}", datum(zeit)))
        })
        .find(|x| !x.exists())
        .unwrap()
}

/// Sekunden seit 1970 → „2026-12-30“ (Weltzeit)
pub fn datum(zeit: i64) -> String {
    let z = zeit.div_euclid(86400) + 719_468;
    let aera = z.div_euclid(146_097);
    let t = z.rem_euclid(146_097);
    let j = (t - t / 1460 + t / 36_524 - t / 146_096) / 365;
    let tag = t - (365 * j + j / 4 - j / 100);
    let m = (5 * tag + 2) / 153;
    let monat = if m < 10 { m + 3 } else { m - 9 };
    format!("{:04}-{monat:02}-{:02}", j + aera * 400 + i64::from(monat <= 2), tag - (153 * m + 2) / 5 + 1)
}

/// Verteilt die Arbeit auf mehrere Helfer. Der erste aussichtslose Fehler hält alle an.
fn parallel<T: Sync>(arbeit: &[T], f: impl Fn(&T) -> Result<(), Fehler> + Sync) -> Result<(), Fehler> {
    let (naechste, halt, fehler) = (AtomicUsize::new(0), AtomicBool::new(false), Mutex::new(None));
    std::thread::scope(|s| {
        for _ in 0..GLEICHZEITIG.min(arbeit.len()) {
            s.spawn(|| {
                while !halt.load(Relaxed)
                    && let Some(a) = arbeit.get(naechste.fetch_add(1, Relaxed))
                {
                    if let Err(e) = f(a) {
                        halt.store(true, Relaxed);
                        fehler.lock().unwrap().get_or_insert(e);
                    }
                }
            });
        }
    });
    fehler.into_inner().unwrap().map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namen() {
        for gut in ["a.als", "Samples/Processed/Kürz 1.wav", ".versteckt", "Console.wav"] {
            assert!(name_erlaubt(gut), "{gut}");
        }
        for schlecht in ["../a", "a/../b", "/a", "a//b", "C:/x", "a\\b", "a/..", "x.", "x ", "NUL", "con.wav", "Com1.txt", "a\u{0}", ""] {
            assert!(!name_erlaubt(schlecht), "{schlecht}");
        }
    }

    #[test]
    fn plan() {
        let l = |g: Option<bool>| g.map(|g| ("x".to_string(), g)).into_iter().collect::<Lokal>();
        let r = |e: Option<&str>| e.map(|e| ("x".to_string(), Fern { etag: e.into(), ..Default::default() })).into_iter().collect::<BTreeMap<_, _>>();
        let b = |e: Option<&str>| e.map(|e| ("x".to_string(), Eintrag { etag: e.into(), ..Default::default() })).into_iter().collect::<BTreeMap<_, _>>();
        let p = |lo, fe, st| planen(&l(lo), &r(fe), &b(st)).pop().map(|x| x.1);
        assert_eq!(p(Some(false), Some("1"), Some("1")), None);
        assert_eq!(p(Some(true), None, None), Some(Tat::Hoch(Nur::WennNeu)));
        assert_eq!(p(Some(true), Some("1"), Some("1")), Some(Tat::Hoch(Nur::WennNoch("1".into()))));
        assert_eq!(p(Some(true), Some("2"), Some("1")), Some(Tat::Vergleichen));
        assert_eq!(p(Some(true), Some("1"), None), Some(Tat::Vergleichen));
        assert_eq!(p(Some(false), Some("2"), Some("1")), Some(Tat::Runter(true)));
        assert_eq!(p(None, Some("1"), None), Some(Tat::Runter(false)));
        assert_eq!(p(None, Some("1"), Some("1")), Some(Tat::WolkeWeg));
        // Auf einer Seite gelöscht, auf der anderen geändert: die Änderung gewinnt
        assert_eq!(p(None, Some("2"), Some("1")), Some(Tat::Runter(false)));
        assert_eq!(p(Some(true), None, Some("1")), Some(Tat::Hoch(Nur::WennNeu)));
        assert_eq!(p(Some(false), None, Some("1")), Some(Tat::LokalWeg));
        assert_eq!(p(None, None, Some("1")), Some(Tat::Vergessen));
    }

    #[test]
    fn kleinkram() {
        assert_eq!(datum(1_798_588_800), "2026-12-30");
        assert_eq!(datum(951_782_400), "2000-02-29");
        assert_eq!(oberordner("a/b/c.wav").collect::<Vec<_>>(), ["a", "a/b"]);
        assert_eq!(externer_weg(Path::new("D:\\P\\_Externe Samples\\F\\S\\a.wav")).unwrap(), "F/S/a.wav");
    }
}
