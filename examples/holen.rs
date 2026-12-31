//! Holt einzelne Versionen eines Projekts aus der echten Nextcloud in einen leeren Probeordner: holen <Projekt> <Ordner> <Version> …
//! Lädt nichts hoch: Der Ordner muss leer sein, und der Datenordner gehört in ABLETON_SYNC_DATEN umgelenkt.
use ableton_sync::{abgleich::Abgleich, daten, system, wolke::{Wolke, Zaehler}};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let e: daten::Einstellungen = daten::json_laden(&daten::ordner().join("einstellungen.json")).unwrap();
    let k = e.konto.clone().unwrap();
    let w = Wolke::neu(k.clone(), &system::kennwort_holen(&k.server).unwrap());
    let ziel = std::path::Path::new(&a[1]).join(&a[0]);
    assert!(!ziel.exists(), "Der Probeordner ist nicht leer");
    let nur = a[2..].iter().cloned().collect();
    for _ in 0..2 {
        let ab = Abgleich { wolke: &w, ziel: &e.ziel, zaehler: &Zaehler::default(), live_offen: &|| false, melden: &|_| {} };
        println!("{:?}", ab.projekt(&a[0], &ziel, false, Some(&nur)));
    }
}
