//! Liest nur: vergleicht ein Projekt auf dem PC mit der Nextcloud und lädt dafür jede Datei zur Probe herunter.
//! gegenprobe <Projektordner> <Ordner für die Probedatei>
use ableton_sync::daten::{self, Einstellungen};
use ableton_sync::wolke::{Wolke, Zaehler, pruefsumme};
use ableton_sync::{ableton, system};
use std::path::{Path, PathBuf};

fn main() {
    let a: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let e: Einstellungen = daten::json_laden(&daten::ordner().join("einstellungen.json")).expect("Einstellungen");
    let k = e.konto.expect("nicht angemeldet");
    let w = Wolke::neu(k.clone(), &system::kennwort_holen(&k.server).expect("kein Zugang"));
    if a.len() == 1 {
        // gegenprobe <Ordner in der Nextcloud>: nur auflisten
        match w.auflisten(a[0].to_str().unwrap(), true) {
            Ok(l) => l.iter().for_each(|f| println!("{}{} {} {:?}", f.weg, if f.ordner { "/" } else { "" }, f.bytes, f.sha1)),
            Err(f) => println!("{f}"),
        }
        return;
    }
    if a.len() == 3 {
        // gegenprobe <Datei in der Nextcloud> <Datei auf dem PC> <Probedatei>: eine Datei laden und vergleichen
        let z = Default::default();
        let sha = pruefsumme(Path::new(&a[1]), &z).unwrap();
        let r = w.herunterladen(a[0].to_str().unwrap(), Path::new(&a[2]), &z);
        let _ = std::fs::remove_file(&a[2]);
        println!("{}: {}", a[1].to_string_lossy(), if r.as_ref().is_ok_and(|r| r.1 == sha) { "gleich".into() } else { format!("ANDERS {r:?}, hier {sha}") });
        return;
    }
    let (z, probe) = (Zaehler::default(), a[1].join("probe.tmp"));
    let name = a[0].file_name().unwrap().to_str().unwrap();
    let basis = format!("{}/Projekte/{name}", e.ziel);
    let lokal = ableton::dateien(&a[0]).unwrap();
    let fern = w.baum(&basis, None, &z).unwrap().1.unwrap();
    println!("PC: {} Dateien, Nextcloud: {}", lokal.len(), fern.len());
    fern.iter().filter(|f| !lokal.contains_key(&f.weg)).for_each(|f| println!("nur in der Nextcloud: {}", f.weg));
    lokal.keys().filter(|l| !fern.iter().any(|f| f.weg == **l)).for_each(|l| println!("fehlt in der Nextcloud: {l}"));
    let (mut gut, mut bytes) = (0, 0);
    for f in fern.iter().filter(|f| lokal.contains_key(&f.weg)) {
        let l = &lokal[&f.weg];
        let (n, sha) = w.herunterladen(&format!("{basis}/{}", f.weg), &probe, &z).unwrap();
        if n == l.1 && sha == pruefsumme(&l.0, &z).unwrap() {
            (gut, bytes) = (gut + 1, bytes + n);
            if (f.zeit - l.2 / 1000).abs() > 1 || f.sha1.as_ref() != Some(&sha) {
                println!("Inhalt gleich, aber Zeit {} statt {} / Prüfsumme am Server {:?}: {}", f.zeit, l.2 / 1000, f.sha1, f.weg);
            }
        } else {
            println!("VERSCHIEDEN: {} ({} am PC, {n} in der Nextcloud)", f.weg, l.1);
        }
    }
    let _ = std::fs::remove_file(probe);
    println!("{gut} Dateien Byte für Byte gleich, {}", daten::groesse(bytes));
}
