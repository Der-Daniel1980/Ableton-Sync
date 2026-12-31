#![cfg_attr(windows, windows_subsystem = "windows")]

use ableton_sync::{daten::Sperre, oberflaeche::{self, Antrieb, App}, tray, update::{self, Ort, Version}};
use eframe::egui;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hat = |a: &str| args.iter().any(|x| x == a);
    if hat(update::PROBE) {
        return probe();
    }
    // Zwei Fenster würden sich beim Abgleichen in die Quere kommen
    let mut sperre = Sperre::neu();
    let mut allein = sperre.nehmen();
    let einspielen = hat(update::EINSPIELEN);
    // Nach „Jetzt aktualisieren“ beendet sich die alte Fassung gerade noch
    for _ in 0..100 {
        if allein || !einspielen {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        allein = sperre.nehmen();
    }

    let symbol = egui::IconData { rgba: include_bytes!("../symbol/fenster.rgba").to_vec(), width: 64, height: 64 };
    let fenster = egui::ViewportBuilder::default().with_title("Ableton Sync").with_app_id("ableton-sync").with_icon(symbol);
    if !allein {
        if tray::andere_zeigen() {
            return Ok(());
        }
        let o = eframe::NativeOptions { viewport: fenster.with_inner_size([360.0, 90.0]).with_resizable(false), centered: true, ..Default::default() };
        return eframe::run_ui_native("Ableton Sync", o, |ui, _| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.label("Ableton Sync läuft bereits.");
                    if ui.button("OK").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
    }
    if let Some(o) = Ort::hier()
        && update::vor_dem_start(&o, Version::diese(), einspielen || update::von_selbst(), &args, &mut sperre)
    {
        return Ok(());
    }
    let antrieb = Antrieb::neu(ableton_sync::system::oeffnen);
    let (motor, neu) = (antrieb.motor.clone(), antrieb.update.clone());
    neu.starten(move || motor.zustand().e.aktualisieren);
    tray::starten(antrieb.motor.clone(), neu.clone());
    // Beim Windows-Start gleich neben die Uhr
    if hat("--still") {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            neu.laeuft();
        });
        tray::warten();
    }
    let o = eframe::NativeOptions { viewport: fenster.with_inner_size([860.0, 720.0]).with_min_inner_size([680.0, 480.0]), centered: true, ..Default::default() };
    eframe::run_native("Ableton Sync", o, Box::new(|cc| Ok(Box::new(App::mit(&cc.egui_ctx, antrieb)))))
}

/// Der alten Fassung zeigen, dass diese hier startet: Fenster unsichtbar aufbauen, Version nennen, Ende. Fasst keine Daten an.
fn probe() -> eframe::Result {
    let o = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_visible(false).with_taskbar(false), ..Default::default() };
    eframe::run_native(
        "Ableton Sync Probe",
        o,
        Box::new(|cc| {
            oberflaeche::aussehen(&cc.egui_ctx);
            println!("{}", update::VERSION);
            std::process::exit(0)
        }),
    )
}
