//! Liest nur: zeigt, welche Projektordner Live nennt und was in den Projekten steckt
use ableton_sync::ableton::*;
fn main() {
    // pruefen <Adresse>: nur nachsehen, ob dort eine Nextcloud antwortet
    if let Some(a) = std::env::args().nth(1) {
        // pruefen <Ordner>: nur zeigen, was darin als Projekt gilt
        if std::path::Path::new(&a).is_dir() {
            // pruefen <Projekt> versionen: welche Dateien jede Version braucht, eine Zeile JSON je Version
            if std::env::args().nth(2).is_some() {
                let mut m = Merker::default();
                m.packs = aus_live().packs;
                let p = projekt_lesen(a.as_ref(), &mut m, None).unwrap();
                for (w, s) in &p.inhalt.sets {
                    let (n, b) = p.inhalt.umfang(Some(&[w.clone()].into()));
                    println!("{}", serde_json::json!({ "set": w, "dateien": n, "mb": b / 1_000_000, "braucht": s.braucht, "extern": s.da.len(), "fehlt": s.fehlt.len(), "alle": p.inhalt.dateien.keys().collect::<Vec<_>>() }));
                }
                return;
            }
            return projekte_finden(a.as_ref()).iter().for_each(|p| println!("{}", p.display()));
        }
        return println!("{:?}", ableton_sync::wolke::server_finden(&a));
    }
    let t = std::time::Instant::now();
    let mut m = Merker::default();
    let live = aus_live();
    m.packs = live.packs.clone();
    for o in projektordner(&live) {
        println!("{}", o.display());
        for p in projekte_finden(&o) {
            let p = projekt_lesen(&p, &mut m, None).unwrap();
            let mb = |packs| p.externe(packs).map(|e| e.bytes).sum::<u64>() / 1_000_000;
            println!("  {}: {} Dateien, {} MB | extern {} ({} MB), ohne Packs {} ({} MB) | fehlt {}", p.name, p.dateien, p.bytes / 1_000_000, p.extern_da.len(), mb(true), p.externe(false).count(), mb(false), p.extern_fehlt.len());
            p.extern_fehlt.iter().take(3).for_each(|f| println!("      fehlt: {f}"));
        }
    }
    println!("Live läuft: {}", ableton_sync::system::live_laeuft());
    println!("{:.1} s", t.elapsed().as_secs_f32());
}
