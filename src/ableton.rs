//! Liest Lives Einstellungen, findet Projekte und die Samples, die ein Set benutzt
use crate::daten;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub const PROJEKTINFO: &str = "Ableton Project Info";
/// Hierhin kommen heruntergeladene Samples, die an ihrem alten Platz fehlen
pub const EXTERNE: &str = "_Externe Samples";

const TON: [&str; 13] = ["wav", "wave", "aif", "aiff", "aifc", "flac", "mp3", "ogg", "m4a", "rx2", "mp4", "mov", "amxd"];

// ---------- Projektordner aus Live ----------

/// Was Live sich gemerkt hat: zuletzt geöffnete Sets und Ordner, dazu der Platz der User Library
#[derive(Default, Debug, PartialEq)]
pub struct Gemerkt {
    pub pfade: Vec<PathBuf>,
    pub bibliothek: Option<PathBuf>,
    /// Installierte Packs: Kennung → Ordner
    pub packs: HashMap<String, PathBuf>,
}

pub fn gemerkt(ableton: &Path) -> Gemerkt {
    // Mehrere Live-Fassungen: die zuletzt benutzte zählt zuerst
    let mut fassungen: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(ableton)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("Preferences"))
        .filter_map(|p| Some((fs::metadata(p.join("Preferences.cfg")).ok()?.modified().ok()?, p)))
        .collect();
    fassungen.sort_by(|a, b| b.cmp(a));
    let mut g = Gemerkt::default();
    for (_, p) in fassungen {
        g.pfade.extend(fs::read(p.join("Preferences.cfg")).map(|b| pfade_in_cfg(&b)).unwrap_or_default());
        let (bibliothek, packs) = bibliothek_in_cfg(&fs::read_to_string(p.join("Library.cfg")).unwrap_or_default());
        g.bibliothek = g.bibliothek.or(bibliothek);
        for (k, o) in packs {
            g.packs.entry(k).or_insert(o);
        }
    }
    g
}

/// Preferences.cfg ist binär. Pfade stehen darin als Länge (4 Byte) und UTF-16-Text.
pub fn pfade_in_cfg(b: &[u8]) -> Vec<PathBuf> {
    let mut aus = vec![];
    let mut i = 4;
    while i + 6 <= b.len() {
        let anfang = b[i].is_ascii_alphabetic() && b[i + 1] == 0 && b[i + 2] == b':' && b[i + 3] == 0 && matches!(b[i + 4], b'/' | b'\\') && b[i + 5] == 0;
        let n = u32::from_le_bytes(b[i - 4..i].try_into().unwrap()) as usize;
        if anfang && (3..2000).contains(&n) && i + 2 * n <= b.len() {
            let u: Vec<u16> = b[i..i + 2 * n].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            if let Ok(t) = String::from_utf16(&u)
                && !t.chars().any(char::is_control)
            {
                aus.push(eigener_pfad(&t));
                i += 2 * n;
                continue;
            }
        }
        i += 1;
    }
    aus
}

fn bibliothek_in_cfg(t: &str) -> (Option<PathBuf>, Vec<(String, PathBuf)>) {
    let mut r = quick_xml::Reader::from_str(t);
    let (mut ort, mut packs) = (None, vec![]);
    while let Ok(e) = r.read_event() {
        match e {
            Event::Eof => break,
            Event::Empty(e) | Event::Start(e) => match e.name().as_ref() {
                b"ProjectPath" => ort = wert(&e).filter(|w| !w.is_empty()).map(|w| eigener_pfad(&w)),
                b"LibrarySliceInfo" => packs.extend(attribut(&e, "UniqueId").zip(attribut(&e, "Path")).map(|(k, o)| (k, eigener_pfad(&o)))),
                _ => {}
            },
            _ => {}
        }
    }
    (ort, packs)
}

/// Live schreibt Pfade mit „/“
fn eigener_pfad(t: &str) -> PathBuf {
    if cfg!(windows) { PathBuf::from(t.replace('/', "\\")) } else { PathBuf::from(t) }
}

/// Die Ordner, in denen Projekte liegen; der mit den meisten zuletzt benutzten Sets zuerst
pub fn projektordner(g: &Gemerkt) -> Vec<PathBuf> {
    let mut zahl: Vec<(PathBuf, usize)> = vec![];
    for p in &g.pfade {
        // Auch wer ein Demo aus einem Pack öffnet, hat dort keine eigenen Projekte
        if p.ancestors().any(gehoert_live) {
            continue;
        }
        // Das äußerste Projekt gilt: Projekte können ineinander liegen
        let Some(projekt) = p.ancestors().filter(|a| a.join(PROJEKTINFO).is_dir()).last() else { continue };
        let Some(o) = projekt.parent().filter(|o| o.parent().is_some()) else { continue };
        match zahl.iter_mut().find(|(x, _)| x == o) {
            Some(z) => z.1 += 1,
            None => zahl.push((o.into(), 1)),
        }
    }
    zahl.sort_by_key(|z| std::cmp::Reverse(z.1));
    let mut aus: Vec<PathBuf> = zahl.into_iter().map(|z| z.0).collect();
    if aus.is_empty() {
        // Frisches Live ohne Projekte: der Ordner, in dem auch die User Library liegt
        aus.extend(g.bibliothek.clone().filter(|p| p.is_dir()));
    }
    aus
}

pub fn aus_live() -> Gemerkt {
    let a = std::env::var_os("ABLETON_SYNC_LIVE").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Ableton")));
    a.map(|a| gemerkt(&a)).unwrap_or_default()
}

// ---------- Projekte ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Projekt {
    pub name: String,
    pub pfad: PathBuf,
    pub dateien: usize,
    pub bytes: u64,
    /// Letzte Änderung eines Sets, Sekunden seit 1970
    pub zuletzt: i64,
    pub extern_da: Vec<Extern>,
    pub extern_fehlt: Vec<String>,
    /// Alles im Ordner, auch was nicht ausgewählt ist
    pub inhalt: Arc<Inhalt>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inhalt {
    /// Weg → Größe
    pub dateien: BTreeMap<String, u64>,
    /// Die Live-Sets ohne Backups
    pub sets: BTreeMap<String, SetInhalt>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetInhalt {
    /// Letzte Änderung, Sekunden seit 1970
    pub zeit: i64,
    /// Benutzte Töne im Projekt, kleingeschrieben. None: Das Set ließ sich nicht lesen.
    pub braucht: Option<BTreeSet<String>>,
    pub da: Vec<Extern>,
    pub fehlt: Vec<String>,
}

impl Inhalt {
    pub fn filter(&self, nur: Option<&BTreeSet<String>>) -> Filter {
        nur.map_or_else(Filter::default, |n| Filter::neu(n, self.sets.iter().filter(|s| n.contains(s.0)).map(|s| s.1.braucht.clone())))
    }
    /// Anzahl und Größe der Dateien im Projekt, die mit dieser Auswahl abgeglichen werden
    pub fn umfang(&self, nur: Option<&BTreeSet<String>>) -> (usize, u64) {
        let f = self.filter(nur);
        self.dateien.iter().filter(|d| f.dabei(d.0)).fold((0, 0), |a, d| (a.0 + 1, a.1 + d.1))
    }
}

/// Welche Dateien eines Projekts abgeglichen werden, wenn nur einzelne Versionen gewählt sind
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// None: alles. Alle Wege kleingeschrieben.
    sets: Option<BTreeSet<String>>,
    /// Töne, die gewählte Sets benutzen. None: unbekannt, dann lieber alle
    toene: Option<BTreeSet<String>>,
    /// Nur die Sets selbst, sonst nichts
    pub nur_sets: bool,
    /// Gehört auf jeden Fall dazu
    pub extra: BTreeSet<String>,
}

impl Filter {
    /// `braucht`: was die gewählten Sets benutzen. Ist eines nicht lesbar (None), kommen alle Töne mit.
    pub fn neu(nur: &BTreeSet<String>, braucht: impl Iterator<Item = Option<BTreeSet<String>>>) -> Filter {
        let toene = braucht.collect::<Option<Vec<_>>>().map(|v| v.into_iter().flatten().collect());
        Filter { sets: Some(nur.iter().map(|n| n.to_lowercase()).collect()), toene, ..Default::default() }
    }

    pub fn dabei(&self, weg: &str) -> bool {
        let Some(sets) = &self.sets else { return true };
        let w = weg.to_lowercase();
        if w.ends_with(".als") {
            return sets.contains(&w) || self.extra.contains(weg);
        }
        if self.nur_sets || im_backup(weg) {
            return false;
        }
        // „Kick.wav.asd“ ist Lives Analyse zu „Kick.wav“
        let ton = w.strip_suffix(".asd").unwrap_or(&w);
        let ist_ton = ton.rsplit_once('.').is_some_and(|x| TON.contains(&x.1));
        !ist_ton || self.toene.as_ref().is_none_or(|t| t.contains(ton)) || self.extra.contains(weg)
    }
}

/// Backup enthält nur ältere Stände derselben Sets
pub fn im_backup(weg: &str) -> bool {
    weg.starts_with("Backup/") || weg.contains("/Backup/")
}

/// Eine Version des Projekts, also ein Live-Set außerhalb von Backup
pub fn ist_set(weg: &str) -> bool {
    weg.to_lowercase().ends_with(".als") && !im_backup(weg)
}

/// Welche Dateien im Projekt ein Set benutzt, kleingeschrieben. `da` sagt, ob es einen kleingeschriebenen Weg gibt.
/// Das Set darf von einem anderen PC stammen, die vollen Pfade stimmen dann nicht.
pub fn gebraucht(verweise: &[Verweis], set: &str, projekt: &Path, da: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let gleich = |t: &str| normal(&t.replace('\\', "/")).to_lowercase();
    let hier = gleich(&projekt.to_string_lossy()) + "/";
    let name = format!("/{}/", gleich(&projekt.file_name().unwrap_or_default().to_string_lossy()));
    let set = set.to_lowercase();
    let mut aus = BTreeSet::new();
    for v in verweise {
        let (p, r) = (gleich(&v.pfad), gleich(&v.relativ));
        let mut wege: Vec<String> = p.strip_prefix(&hier).map(str::to_string).into_iter().collect();
        wege.extend(p.rsplit_once(&name).map(|x| x.1.to_string()));
        if v.pack.is_empty() && !r.is_empty() && !r.contains("..") {
            wege.push(r.clone());
            wege.extend(set.match_indices('/').map(|(i, _)| format!("{}/{r}", &set[..i])));
        }
        aus.extend(wege.into_iter().filter(|w| da(w)));
    }
    aus
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Extern {
    pub pfad: PathBuf,
    pub bytes: u64,
    pub pack: bool,
}

impl Projekt {
    pub fn externe(&self, packs: bool) -> impl Iterator<Item = &Extern> {
        self.extern_da.iter().filter(move |e| packs || !e.pack)
    }
}

/// Packs, die User Library und ungespeicherte Aufnahmen sind innen wie Projekte aufgebaut, gehören aber zu Live
fn gehoert_live(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "User Library" || n == "Factory Packs" || n == "Live Recordings")
        || p.join(PROJEKTINFO).join("InstalledFactoryAlp.ico").exists()
        || fs::read(p.join("Ableton Folder Info/Properties.cfg")).is_ok_and(|b| b.windows(12).any(|w| w == b"PackUniqueID"))
}

/// Projektordner unterhalb von „wurzel“, höchstens drei Ebenen tief. Projekte in Projekten gehören zum äußeren.
pub fn projekte_finden(wurzel: &Path) -> Vec<PathBuf> {
    fn suche(p: &Path, tiefe: u32, aus: &mut Vec<PathBuf>) {
        let mut unter: Vec<PathBuf> = fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        unter.sort();
        for u in unter {
            if gehoert_live(&u) {
                continue;
            }
            if u.join(PROJEKTINFO).is_dir() {
                aus.push(u);
            } else if tiefe > 0 && u.file_name().is_some_and(|n| n != EXTERNE && !n.to_string_lossy().starts_with(['.', '$'])) {
                suche(&u, tiefe - 1, aus);
            }
        }
    }
    let mut aus = vec![];
    suche(wurzel, 2, &mut aus);
    aus
}

/// Alle Dateien eines Ordners: Weg mit „/“ → (Pfad, Größe, Änderungszeit in ms).
/// Verknüpfungen auf andere Ordner werden nicht verfolgt.
pub fn dateien(wurzel: &Path) -> std::io::Result<BTreeMap<String, (PathBuf, u64, i64)>> {
    fn lauf(p: &Path, vor: &str, aus: &mut BTreeMap<String, (PathBuf, u64, i64)>) -> std::io::Result<()> {
        for e in fs::read_dir(p)? {
            let e = e?;
            let (art, name) = (e.file_type()?, e.file_name());
            let Some(name) = name.to_str().filter(|n| !uebergehen(n)) else { continue };
            let weg = format!("{vor}{name}");
            if art.is_dir() {
                if vor.is_empty() && ausgelassen(&weg) {
                    continue;
                }
                lauf(&e.path(), &format!("{weg}/"), aus)?;
            } else if art.is_file() {
                let m = e.metadata()?;
                aus.insert(normal(&weg), (e.path(), m.len(), zeit_ms(&m)));
            }
        }
        Ok(())
    }
    let mut aus = BTreeMap::new();
    lauf(wurzel, "", &mut aus)?;
    Ok(aus)
}

/// Fingerabdruck eines Projektordners und wann darin zuletzt etwas geschrieben wurde (ms seit 1970)
pub fn abdruck(pfad: &Path) -> Option<(u64, i64)> {
    use std::hash::{Hash, Hasher};
    let d = dateien(pfad).ok()?;
    let mut h = std::hash::DefaultHasher::new();
    d.iter().for_each(|(w, x)| (w, x.1, x.2).hash(&mut h));
    Some((h.finish(), d.values().map(|x| x.2).max().unwrap_or(0)))
}

/// Umlaute gibt es in Unicode in zwei Schreibweisen. Nextcloud speichert immer die zusammengesetzte.
pub fn normal(t: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    t.nfc().collect()
}

pub fn zeit_ms(m: &fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

/// Ordner direkt im Projekt, die nie abgeglichen werden: „Technik“ und alles auf „-lokal“.
/// „Samples/Technik“ ist nicht gemeint, daraus benutzen Sets einzelne Samples.
pub fn ausgelassen(weg: &str) -> bool {
    weg.split('/').next().is_some_and(|t| {
        let t = t.to_lowercase();
        t == "technik" || t.ends_with("-lokal")
    })
}

pub const TEIL: &str = ".ableton-sync-teil";

/// Reste und Systemdateien, die nicht zum Projekt gehören
pub fn uebergehen(name: &str) -> bool {
    let n = name.to_lowercase();
    ["desktop.ini", "thumbs.db", ".ds_store", ".htaccess"].contains(&n.as_str()) || [TEIL, ".part", ".filepart", ".tmp"].iter().any(|e| n.ends_with(e)) || n.starts_with("~$")
}

/// Gemerkte Verweise je Set, damit unveränderte Sets nicht jedes Mal neu gelesen werden
#[derive(Default, Serialize, Deserialize)]
pub struct Merker {
    sets: HashMap<PathBuf, (u64, i64, Vec<Verweis>)>,
    /// Wo die installierten Packs liegen: Kennung → Ordner
    #[serde(skip)]
    pub packs: HashMap<String, PathBuf>,
}

impl Merker {
    fn datei() -> PathBuf {
        daten::ordner().join("sets.json")
    }
    pub fn laden() -> Merker {
        daten::json_laden(&Self::datei()).unwrap_or_default()
    }
    pub fn sichern(&mut self) {
        self.sets.retain(|p, _| p.exists());
        let _ = daten::json_sichern(&Self::datei(), self);
    }
    fn verweise(&mut self, pfad: &Path, bytes: u64, zeit: i64) -> Option<Vec<Verweis>> {
        if let Some((b, z, v)) = self.sets.get(pfad)
            && (*b, *z) == (bytes, zeit)
        {
            return Some(v.clone());
        }
        let v = verweise(pfad).ok()?;
        self.sets.insert(pfad.into(), (bytes, zeit, v.clone()));
        Some(v)
    }
}

/// `nur`: die gewählten Versionen, None für das ganze Projekt
pub fn projekt_lesen(pfad: &Path, merker: &mut Merker, nur: Option<&BTreeSet<String>>) -> std::io::Result<Projekt> {
    let alle = dateien(pfad)?;
    let mut p = Projekt {
        name: normal(&pfad.file_name().unwrap_or_default().to_string_lossy()),
        pfad: pfad.into(),
        ..Default::default()
    };
    let klein: BTreeSet<String> = alle.keys().map(|w| w.to_lowercase()).collect();
    let mut inhalt = Inhalt { dateien: alle.iter().map(|(w, d)| (w.clone(), d.1)).collect(), ..Default::default() };
    let (mut da, mut fehlt) = (BTreeSet::new(), BTreeSet::new());
    for (weg, (d, bytes, zeit)) in &alle {
        if !ist_set(weg) {
            continue;
        }
        p.zuletzt = p.zuletzt.max(zeit / 1000);
        let verweise = merker.verweise(d, *bytes, *zeit);
        let mut s = SetInhalt { zeit: zeit / 1000, braucht: verweise.as_ref().map(|v| gebraucht(v, weg, pfad, |w| klein.contains(w))), ..Default::default() };
        for v in verweise.unwrap_or_default() {
            match v.suchen(pfad, d, &merker.packs) {
                Fund::Projekt => {}
                Fund::Extern(e) => s.da.push(e),
                Fund::Fehlt => s.fehlt.push(v.pfad),
            }
        }
        if nur.is_none_or(|n| n.contains(weg)) {
            da.extend(s.da.iter().cloned());
            fehlt.extend(s.fehlt.iter().cloned());
        }
        inhalt.sets.insert(weg.clone(), s);
    }
    (p.dateien, p.bytes) = inhalt.umfang(nur);
    p.inhalt = Arc::new(inhalt);
    p.extern_da = da.into_iter().collect();
    p.extern_fehlt = fehlt.into_iter().collect();
    Ok(p)
}

// ---------- Live-Sets ----------

/// Ein Sample, wie es im Set steht
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Verweis {
    pub pfad: String,
    pub relativ: String,
    /// Kennung des Ableton-Packs, sonst leer
    pub pack: String,
}

enum Fund {
    Projekt,
    Extern(Extern),
    Fehlt,
}

impl Verweis {
    fn suchen(&self, projekt: &Path, set: &Path, packs: &HashMap<String, PathBuf>) -> Fund {
        let p = eigener_pfad(&self.pfad);
        if im_projekt(&p, projekt) && p.is_file() {
            return Fund::Projekt;
        }
        // Verschobene Projekte: Live sucht dann nach dem Weg innerhalb des Projekts
        let r = eigener_pfad(&self.relativ);
        if self.pack.is_empty() && !self.relativ.is_empty() && !self.relativ.contains("..") {
            let innen = set.ancestors().skip(1).take_while(|a| beginnt_mit(a, projekt));
            if r.is_relative() && innen.map(|a| a.join(&r)).any(|x| im_projekt(&x, projekt) && x.is_file()) {
                return Fund::Projekt;
            }
        }
        // Umgezogene Packs findet Live über ihre Kennung
        let im_pack = packs.get(&self.pack).filter(|_| r.is_relative()).map(|o| o.join(&r));
        for x in [Some(p), im_pack].into_iter().flatten() {
            if let Ok(m) = fs::metadata(&x)
                && m.is_file()
            {
                return Fund::Extern(Extern { pfad: x, bytes: m.len(), pack: !self.pack.is_empty() });
            }
        }
        Fund::Fehlt
    }
}

fn klein(p: &Path) -> PathBuf {
    PathBuf::from(p.to_string_lossy().to_lowercase())
}

/// Wie Path::starts_with, aber ohne auf Groß- und Kleinschreibung zu achten
fn beginnt_mit(p: &Path, vorn: &Path) -> bool {
    klein(p).starts_with(klein(vorn))
}

/// Liegt die Datei im Projekt und wird mit ihm abgeglichen? Benutzt ein Set etwas aus einem
/// ausgelassenen Ordner, zählt es als externes Sample und geht so nicht verloren.
fn im_projekt(p: &Path, projekt: &Path) -> bool {
    klein(p).strip_prefix(klein(projekt)).is_ok_and(|r| !ausgelassen(&r.to_string_lossy().replace('\\', "/")))
}

/// Alle Samples, die ein Set benutzt. Live-Sets sind gepacktes XML.
pub fn verweise(als: &Path) -> std::io::Result<Vec<Verweis>> {
    let f = fs::File::open(als)?;
    verweise_im_xml(BufReader::with_capacity(1 << 16, flate2::bufread::MultiGzDecoder::new(BufReader::new(f))))
}

pub fn verweise_im_xml(q: impl BufRead) -> std::io::Result<Vec<Verweis>> {
    let mut r = quick_xml::Reader::from_reader(q);
    let (mut puffer, mut aus) = (vec![], BTreeSet::new());
    // Tiefe innerhalb von OriginalFileRef: das ist nur die Herkunft, benutzt wird die Datei nicht
    let (mut herkunft, mut in_sample, mut offen) = (0u32, 0u32, None::<Verweis>);
    loop {
        puffer.clear();
        match r.read_event_into(&mut puffer).map_err(std::io::Error::other)? {
            Event::Eof => break,
            Event::Start(e) => match e.name().as_ref() {
                b"OriginalFileRef" => herkunft += 1,
                b"SampleRef" => in_sample += 1,
                b"FileRef" if herkunft == 0 => offen = Some(Verweis::default()),
                _ => {}
            },
            Event::End(e) => match e.name().as_ref() {
                b"OriginalFileRef" => herkunft = herkunft.saturating_sub(1),
                b"SampleRef" => in_sample = in_sample.saturating_sub(1),
                b"FileRef" if herkunft == 0 => {
                    if let Some(v) = offen.take() {
                        let endung = v.pfad.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
                        // Was mit Live selbst kommt, ist auf jedem PC mit Live schon da
                        let von_live = v.pfad.contains("/Ableton/Live ") && v.pfad.contains("/Resources/");
                        if (in_sample > 0 || endung == "amxd") && TON.contains(&endung.as_str()) && !von_live {
                            aus.insert(v);
                        }
                    }
                }
                _ => {}
            },
            Event::Empty(e) => {
                if herkunft == 0
                    && let Some(v) = &mut offen
                {
                    match e.name().as_ref() {
                        b"Path" => v.pfad = wert(&e).unwrap_or_default(),
                        b"RelativePath" => v.relativ = wert(&e).unwrap_or_default(),
                        b"LivePackId" => v.pack = wert(&e).unwrap_or_default(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(aus.into_iter().collect())
}

fn wert(e: &quick_xml::events::BytesStart) -> Option<String> {
    attribut(e, "Value")
}

fn attribut(e: &quick_xml::events::BytesStart, name: &str) -> Option<String> {
    let a = e.try_get_attribute(name).ok()??;
    let roh = std::str::from_utf8(&a.value).ok()?;
    Some(quick_xml::escape::unescape(roh).ok()?.into_owned())
}

// ---------- Externe Samples in der Nextcloud ----------

/// F:\Samples\Kick.wav → F/Samples/Kick.wav
pub fn weg_in_wolke(p: &Path) -> Option<String> {
    let t = p.to_str()?.replace('\\', "/");
    let t = match t.split_once(":/") {
        Some((l, rest)) if l.len() == 1 => format!("{}/{rest}", l.to_uppercase()),
        _ => t.trim_start_matches('/').to_string(),
    };
    let t = normal(&t);
    crate::abgleich::name_erlaubt(&t).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: &str = r#"<?xml version="1.0"?><Ableton><LiveSet>
      <SampleRef><FileRef><RelativePath Value="Samples/a.wav"/><Path Value="F:/P/X Project/Samples/a &amp; b.wav"/><LivePackName Value=""/></FileRef>
        <SourceContext><SourceContext Id="0"><OriginalFileRef><FileRef Id="1"><Path Value="F:/Woanders/alt.wav"/></FileRef></OriginalFileRef></SourceContext></SourceContext></SampleRef>
      <SampleRef><FileRef><RelativePath Value="Samples/k.aif"/><Path Value="F:/Packs/k.aif"/><LivePackId Value="www.ableton.com/254"/></FileRef></SampleRef>
      <SampleRef><FileRef><Path Value="C:/ProgramData/Ableton/Live 12 Standard/Resources/Core Library/x.aif"/></FileRef></SampleRef>
      <LastPresetRef><Value><FileRef><Path Value="F:/Presets/p.adg"/></FileRef></Value></LastPresetRef>
    </LiveSet></Ableton>"#;

    #[test]
    fn set_lesen() {
        let v = verweise_im_xml(SET.as_bytes()).unwrap();
        assert_eq!(v.iter().map(|v| (v.pfad.as_str(), v.pack.as_str())).collect::<Vec<_>>(), [("F:/P/X Project/Samples/a & b.wav", ""), ("F:/Packs/k.aif", "www.ableton.com/254")]);
    }

    #[test]
    fn einstellungen_lesen() {
        let mut b = b"\xab\x1eVorspann".to_vec();
        for t in ["F:/Ableton/Projekte/Schöner Track Project/v1.als", "F:/Ableton/Live Recordings"] {
            b.extend((t.encode_utf16().count() as u32).to_le_bytes());
            b.extend(t.encode_utf16().flat_map(u16::to_le_bytes));
            b.extend([0, 7, 0xff]);
        }
        let p = pfade_in_cfg(&b);
        assert_eq!(p.len(), 2);
        assert!(p[0].to_string_lossy().ends_with("v1.als") && p[0].to_string_lossy().contains("Schöner"));
        let x = r#"<A><ProjectLocation /><ProjectName Value="User Library" /><ProjectPath Value="F:/Ableton" /><LibrarySliceInfo Id="1" Path="F:/Packs/Drop" UniqueId="www.ableton.com/254" /></A>"#;
        assert_eq!(bibliothek_in_cfg(x), (Some(eigener_pfad("F:/Ableton")), vec![("www.ableton.com/254".into(), eigener_pfad("F:/Packs/Drop"))]));
    }

    #[test]
    fn wege() {
        assert_eq!(weg_in_wolke(Path::new("f:\\Samples\\Ku\u{308}rz.wav")).unwrap(), "F/Samples/Kürz.wav");
        assert_eq!(weg_in_wolke(Path::new("/home/x/a.wav")).unwrap(), "home/x/a.wav");
        assert!(ausgelassen("Technik/a.py") && ausgelassen("Technik-lokal/x/a.py") && !ausgelassen("Samples/Technik/a.wav") && !ausgelassen("Technik 2/a"));
        assert!(uebergehen("Desktop.ini") && uebergehen("a.wav.ableton-sync-teil") && !uebergehen("a.als"));
    }
}
