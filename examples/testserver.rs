//! Test-Server zum Ausprobieren des Fensters ohne echte Nextcloud: testserver [Port]
#[path = "../tests/gemeinsam/mod.rs"]
mod gemeinsam;
fn main() {
    let port = std::env::args().nth(1).unwrap_or("8099".into());
    if std::env::args().nth(2).as_deref() == Some("aufraeumen") {
        return ableton_sync::system::kennwort_loeschen(&format!("http://127.0.0.1:{port}"));
    }
    let s = gemeinsam::Server::starten(&format!("127.0.0.1:{port}"));
    s.innen().legen("Ableton Sync/Projekte/Nur in der Wolke Project/Lied.als", b"fern", true);
    // „zugang“ legt das Test-Kennwort in der Windows-Anmeldeinformationsverwaltung ab, „aufraeumen“ nimmt es wieder weg
    if std::env::args().nth(2).as_deref() == Some("zugang") {
        ableton_sync::system::kennwort_ablegen(&s.adresse, gemeinsam::LOGIN, gemeinsam::KENNWORT).unwrap();
    }
    println!("{}", s.adresse);
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
