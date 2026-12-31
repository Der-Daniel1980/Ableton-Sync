//! Echte Projekte gegen den Test-Server: rundlauf <Ordner mit Projektkopien> <leerer Ordner als zweiter PC>
#[path = "../tests/gemeinsam/mod.rs"]
mod gemeinsam;
use ableton_sync::ableton::{self, Merker};
use ableton_sync::abgleich::{Abgleich, Ende};
use ableton_sync::daten::Konto;
use ableton_sync::wolke::{Wolke, Zaehler, pruefsumme};
use std::path::PathBuf;

fn main() {
    let a: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let s = gemeinsam::Server::starten("127.0.0.1:0");
    let w = Wolke::neu(Konto { server: s.adresse.clone(), login: gemeinsam::LOGIN.into(), uid: gemeinsam::UID.into() }, gemeinsam::KENNWORT);
    let z = Zaehler::default();
    let ab = Abgleich { wolke: &w, ziel: "Ableton Sync", zaehler: &z, live_offen: &|| false, melden: &|_| {} };
    let mut m = Merker::default();
    m.packs = ableton::aus_live().packs;
    for p in ableton::projekte_finden(&a[0]) {
        let t = std::time::Instant::now();
        let name = p.file_name().unwrap().to_str().unwrap().to_string();
        let Ende::Fertig(hoch) = ab.projekt(&name, &p, false, None).unwrap() else { panic!() };
        let x = ableton::projekt_lesen(&p, &mut m, None).unwrap();
        let e = ab.externe_hoch(&x.externe(false).cloned().collect::<Vec<_>>()).unwrap();
        let ziel = a[1].join(&name);
        let Ende::Fertig(runter) = ab.projekt(&name, &ziel, false, None).unwrap() else { panic!() };
        let (l, r) = (ableton::dateien(&p).unwrap(), ableton::dateien(&ziel).unwrap());
        assert_eq!(l.keys().collect::<Vec<_>>(), r.keys().collect::<Vec<_>>());
        for (k, d) in &l {
            assert_eq!(pruefsumme(&d.0, &z).unwrap(), pruefsumme(&r[k].0, &z).unwrap(), "{k}");
        }
        println!("{name}: {} hoch, {} runter, extern {} hoch, Probleme {:?} {:?} {:?}, alles gleich, {:.1} s", hoch.hoch, runter.runter, e.externe_hoch, hoch.probleme, runter.probleme, e.probleme, t.elapsed().as_secs_f32());
    }
    let stuecke = s.innen().protokoll.iter().filter(|p| p.starts_with("PUT /remote.php/dav/uploads")).count();
    println!("{stuecke} Stücke großer Dateien");
}
