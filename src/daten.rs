//! Ordner, Einstellungen und kleine Hilfen
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Konto {
    pub server: String,
    pub login: String,
    /// Interne Kennung bei Nextcloud, kann vom Anmeldenamen abweichen
    pub uid: String,
}

/// Wird bei Bedarf angelegt. Ein selbst gewählter Ordner muss dagegen schon da sein.
pub const ZIEL: &str = "Ableton Sync";

/// Nur diese Versionen (Live-Sets) eines Projekts abgleichen
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Versionen {
    /// Wege im Projekt, etwa „Lied v2.als“
    pub nur: BTreeSet<String>,
    /// Alle, die es beim Auswählen gab. Was später dazukommt, gilt als neu.
    pub bekannt: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Einstellungen {
    pub konto: Option<Konto>,
    /// Projektordner. Leer heißt: die aus Live nehmen
    pub ordner: Vec<PathBuf>,
    /// Namen der ausgewählten Projekte
    pub wahl: BTreeSet<String>,
    /// Projekte, von denen nur einzelne Versionen abgeglichen werden. Fehlt eins, gilt das ganze Projekt.
    pub versionen: BTreeMap<String, Versionen>,
    /// Ordner in der Nextcloud
    pub ziel: String,
    /// Auch Samples aus Ableton-Packs mitnehmen
    pub packs: bool,
    /// Ausgewählte Projekte von selbst abgleichen und beim Schließen im Infobereich bleiben
    pub automatik: bool,
    /// Neue Programmversionen von selbst laden und beim nächsten Start einspielen
    pub aktualisieren: bool,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen { konto: None, ordner: vec![], wahl: BTreeSet::new(), versionen: BTreeMap::new(), ziel: ZIEL.into(), packs: true, automatik: false, aktualisieren: true }
    }
}

impl Einstellungen {
    /// Die gewählten Versionen eines Projekts, None: das ganze Projekt
    pub fn nur(&self, projekt: &str) -> Option<&BTreeSet<String>> {
        self.versionen.get(projekt).map(|v| &v.nur)
    }
}

/// Alles, was das Programm selbst braucht, liegt im Ordner „daten“ neben dem Programm.
/// Darf dort nicht geschrieben werden (z. B. unter C:\Programme), dann im Benutzerprofil.
pub fn ordner() -> &'static Path {
    static O: OnceLock<PathBuf> = OnceLock::new();
    O.get_or_init(|| {
        let env = |n: &str| std::env::var_os(n).filter(|x| !x.is_empty()).map(PathBuf::from);
        if let Some(p) = env("ABLETON_SYNC_DATEN") {
            return p;
        }
        let neben = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("daten")));
        if let Some(p) = neben {
            let probe = p.join("schreibprobe");
            if std::fs::create_dir_all(&p).is_ok() && std::fs::write(&probe, b"").is_ok() {
                let _ = std::fs::remove_file(probe);
                return p;
            }
        }
        env("LOCALAPPDATA").or_else(|| env("HOME")).unwrap_or_default().join("Ableton Sync")
    })
}

/// Verhindert, dass das Programm zweimal mit denselben Daten läuft
pub struct Sperre(Option<std::fs::File>);

impl Sperre {
    /// Noch nicht genommen
    pub fn neu() -> Sperre {
        Sperre(None)
    }
    /// false: Es läuft schon eins. Lässt sich die Sperrdatei nicht anlegen, geht es ohne sie weiter.
    pub fn nehmen(&mut self) -> bool {
        if self.0.is_none() {
            let _ = std::fs::create_dir_all(ordner());
            self.0 = std::fs::File::create(ordner().join("laeuft.sperre")).ok();
            if self.0.as_ref().is_some_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))) {
                self.0 = None;
                return false;
            }
        }
        true
    }
    pub fn los(&mut self) {
        self.0 = None;
    }
}

pub fn json_laden<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

pub fn json_sichern<T: Serialize>(p: &Path, w: &T) -> std::io::Result<()> {
    std::fs::create_dir_all(p.parent().unwrap())?;
    // Erst daneben schreiben, dann umbenennen: ein Absturz hinterlässt nie eine halbe Datei
    let mut neu = p.as_os_str().to_owned();
    neu.push(".neu");
    std::fs::write(&neu, serde_json::to_vec(w)?)?;
    std::fs::rename(neu, p)
}

/// 1234567 → „1,2 MB“
pub fn groesse(b: u64) -> String {
    let (w, e) = match b {
        0..1_000_000 => (b as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => (b as f64 / 1e6, "MB"),
        _ => (b as f64 / 1e9, "GB"),
    };
    let stellen = if w < 10.0 && e != "KB" { 1 } else { 0 };
    format!("{w:.stellen$} {e}").replace('.', ",")
}

/// „1 Datei“, „3 Dateien“
pub fn anzahl(n: usize, eins: &str, viele: &str) -> String {
    format!("{n} {}", if n == 1 { eins } else { viele })
}
