//! Öffnet das Fenster gleich in einer bestimmten Ansicht, für Bilder: ansicht pc|wolke|einstellungen|ordner [Weg]|versionen Projekt
use ableton_sync::{oberflaeche::App, system};
use eframe::egui;
fn main() -> eframe::Result {
    let a = std::env::args().nth(1).unwrap_or_default();
    let o = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([860.0, 720.0]), ..Default::default() };
    eframe::run_native(
        "Ableton Sync",
        o,
        Box::new(move |cc| {
            let mut app = App::neu(&cc.egui_ctx, system::oeffnen);
            (app.wolke, app.einstellungen) = (a == "wolke", a == "einstellungen" || a == "ordner");
            if a == "ordner" {
                app.motor.blaettern(&std::env::args().nth(2).unwrap_or_default());
            }
            if a == "versionen" {
                app.motor.versionen_zeigen(&std::env::args().nth(2).unwrap_or_default());
            }
            Ok(Box::new(app))
        }),
    )
}
