use crate::ableton::{EXTERNE, Projekt};
use crate::abgleich::Bericht;
use crate::daten::{Versionen, anzahl, groesse};
use crate::motor::{Lage, Motor, Version, Zeile, Zugang, Zustand, kurzname};
use crate::update::{self, Lage as Neu, Ort, Quelle, Updater};
use crate::{system, tray};
use eframe::egui::{self, *};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const GRUND: Color32 = Color32::from_rgb(20, 23, 29);
const KARTE: Color32 = Color32::from_rgb(30, 34, 42);
const FELD: Color32 = Color32::from_rgb(44, 50, 61);
const RAND: Color32 = Color32::from_rgb(48, 54, 66);
const TEXT: Color32 = Color32::from_rgb(226, 230, 238);
const LEISE: Color32 = Color32::from_rgb(158, 166, 182);
const AKZENT: Color32 = Color32::from_rgb(0, 120, 190);
const GRUEN: Color32 = Color32::from_rgb(92, 200, 140);
const GELB: Color32 = Color32::from_rgb(240, 196, 96);
const FEHLER: Color32 = Color32::from_rgb(255, 128, 118);

pub struct App {
    pub motor: Motor,
    pub update: Updater,
    seit: Instant,
    /// Gezeichnete Bilder, None: hat schon gezeigt, dass es läuft
    bilder: Option<u32>,
    gemeldet: Option<Instant>,
    pub server: String,
    pub einstellungen: bool,
    /// Gezeigte Liste: Nextcloud oder dieser PC
    pub wolke: bool,
    autostart: bool,
    ordnerwahl: Option<Receiver<Option<PathBuf>>>,
    /// Haken in der Versionswahl. Sie gelten erst mit „Übernehmen“.
    haken: Option<BTreeSet<String>>,
}

/// Der Motor, noch ohne Fenster. So kann er schon arbeiten, bevor jemand das Fenster öffnet.
pub struct Antrieb {
    pub motor: Motor,
    pub update: Updater,
    fenster: Arc<OnceLock<egui::Context>>,
}

impl Antrieb {
    pub fn neu(oeffnen: fn(&str)) -> Antrieb {
        let fenster = Arc::new(OnceLock::<egui::Context>::new());
        let f = fenster.clone();
        let neu_zeichnen = move || {
            if let Some(c) = f.get() {
                c.request_repaint();
            }
        };
        let motor = Motor::starten(oeffnen, neu_zeichnen.clone());
        let update = Updater::neu(Quelle::github(), Ort::hier(), update::Version::diese(), neu_zeichnen);
        Antrieb { motor, update, fenster }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if ui.input(|i| i.viewport().close_requested()) && self.motor.zustand().e.automatik && tray::da() {
            ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
            tray::verstecken();
        }
        self.zeichnen(ui);
        if let Some(n) = &mut self.bilder {
            *n += 1;
            if *n > 3 && self.seit.elapsed() > Duration::from_secs(2) {
                self.bilder = None;
                self.update.laeuft();
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.motor.beenden();
        self.update.laeuft();
        tray::weg();
    }
}

impl App {
    pub fn neu(ctx: &egui::Context, oeffnen: fn(&str)) -> App {
        App::mit(ctx, Antrieb::neu(oeffnen))
    }

    pub fn mit(ctx: &egui::Context, a: Antrieb) -> App {
        aussehen(ctx);
        let _ = a.fenster.set(ctx.clone());
        let (motor, update) = (a.motor, a.update);
        let server = motor.zustand().e.konto.as_ref().map(|k| k.server.clone()).unwrap_or_default();
        App { motor, update, seit: Instant::now(), bilder: Some(0), gemeldet: None, server, einstellungen: false, wolke: false, autostart: system::autostart(), ordnerwahl: None, haken: None }
    }

    pub fn zeichnen(&mut self, ui: &mut Ui) {
        if let Some(r) = &self.ordnerwahl
            && let Ok(wahl) = r.try_recv()
        {
            self.ordnerwahl = None;
            if let Some(p) = wahl {
                let bisher = self.motor.zustand().ordner.clone();
                self.motor.einstellen(|e| {
                    // Der erste eigene Ordner kommt zu denen aus Live dazu
                    if e.ordner.is_empty() {
                        e.ordner = bisher;
                    }
                    if !e.ordner.contains(&p) {
                        e.ordner.push(p);
                    }
                });
                self.motor.einlesen();
            }
        }
        let z = self.motor.zustand().clone();
        CentralPanel::default().frame(Frame::new().fill(GRUND).inner_margin(18)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            if z.zugang != Zugang::An {
                return self.anmeldung(ui, &z);
            }
            self.kopf(ui, &z);
            if let Some(f) = &z.fehler {
                ui.label(RichText::new(f).color(FEHLER));
            }
            self.neuigkeit(ui, &z);
            if self.einstellungen {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.einstellungen(ui, &z));
            } else if let Some((name, liste)) = &z.versionen {
                self.versionswahl(ui, &z, name, liste.as_deref());
            } else {
                self.haken = None;
                self.fuss(ui, &z);
                self.reiter(ui, &z);
                if self.wolke {
                    self.liste_wolke(ui, &z);
                } else {
                    self.liste(ui, &z);
                }
            }
        });
    }

    fn anmeldung(&mut self, ui: &mut Ui, z: &Zustand) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.16);
            ui.label(RichText::new("Ableton Sync").size(26.0).strong());
            ui.set_max_width(520.0);
            match z.zugang {
                Zugang::Browser => {
                    ui.label("Bestätige den Zugriff jetzt im Browser. Danach geht es hier von selbst weiter.");
                    ui.add_space(6.0);
                    ui.spinner();
                    ui.add_space(6.0);
                    if ui.button("Abbrechen").clicked() {
                        self.motor.abbrechen();
                    }
                }
                Zugang::Sucht => {
                    ui.label("Sucht deine Nextcloud …");
                    ui.add_space(6.0);
                    ui.spinner();
                }
                _ => {
                    ui.label(RichText::new("Hält deine Ableton-Projekte mit der Nextcloud gleich. Du meldest dich im Browser an, dein Passwort sieht dieses Programm nie.").color(LEISE));
                    ui.add_space(8.0);
                    let r = ui.add_sized(vec2(420.0, 38.0), TextEdit::singleline(&mut self.server).hint_text("Adresse, z. B. cloud.example.de").align(Align2::LEFT_CENTER).margin(vec2(10.0, 8.0)));
                    let eingabe = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.add(gross("Im Browser anmelden")).clicked() || eingabe {
                        self.motor.anmelden(&self.server);
                    }
                    if self.server.trim().starts_with("http://") {
                        ui.label(RichText::new("Ohne https:// kann jeder im Netzwerk mitlesen.").size(13.0).color(GELB));
                    }
                    if let Some(f) = &z.fehler {
                        ui.label(RichText::new(f).color(FEHLER));
                    }
                }
            }
        });
    }

    fn kopf(&mut self, ui: &mut Ui, z: &Zustand) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Ableton Sync").size(20.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(if self.einstellungen { "Zurück" } else { "Einstellungen" }).clicked() {
                    self.einstellungen = !self.einstellungen;
                }
                if !self.einstellungen && ui.add_enabled(!z.liest && !z.gleicht_ab, Button::new("Neu einlesen")).clicked() {
                    self.motor.einlesen();
                }
                if let Some(k) = &z.e.konto {
                    let ort = k.server.split("://").last().unwrap_or_default();
                    ui.add(Label::new(RichText::new(format!("{} bei {ort}", k.uid)).size(13.0).color(LEISE)).truncate());
                }
            });
        });
    }

    fn einstellungen(&mut self, ui: &mut Ui, z: &Zustand) {
        if z.blick.is_some() {
            // Beim Wählen braucht die Ordnerliste den ganzen Platz
            return karte(ui, |ui| {
                ui.label(RichText::new("In welchem Ordner der Nextcloud liegen die Projekte?").strong());
                self.zielordner(ui, z);
            });
        }
        karte(ui, |ui| {
            ui.label(RichText::new("Projektordner").strong());
            let aus_live = z.e.ordner.is_empty();
            ui.label(leise(if aus_live { "Aus den Einstellungen von Ableton Live gelesen:" } else { "Selbst festgelegt:" }));
            for (i, o) in z.ordner.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(o.display().to_string());
                    if i == 0 && z.ordner.len() > 1 {
                        ui.label(leise("(hierhin kommen neue Projekte aus der Nextcloud)"));
                    }
                    if z.ordner.len() > 1 && ui.small_button("Entfernen").clicked() {
                        let rest: Vec<PathBuf> = z.ordner.iter().filter(|x| *x != o).cloned().collect();
                        self.motor.einstellen(|e| e.ordner = rest);
                        self.motor.einlesen();
                    }
                });
            }
            if z.ordner.is_empty() && !z.liest {
                ui.label(RichText::new("Keinen gefunden. Bitte einen Ordner hinzufügen.").color(GELB));
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(self.ordnerwahl.is_none() && !z.gleicht_ab, Button::new("Ordner hinzufügen …")).clicked() {
                    self.ordner_waehlen(ui.ctx(), z.ordner.first().cloned());
                }
                if !aus_live && ui.button("Wieder aus Live lesen").clicked() {
                    self.motor.einstellen(|e| e.ordner.clear());
                    self.motor.einlesen();
                }
            });
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Automatik").strong());
            let mut an = z.e.automatik;
            if ui.checkbox(&mut an, "Ausgewählte Projekte automatisch abgleichen").changed() {
                self.motor.einstellen(|e| e.automatik = an);
            }
            ui.label(leise("Kurz nach jedem Speichern, und sobald in der Nextcloud etwas Neues liegt. Auch wenn du das Fenster schließt, läuft das Programm dann neben der Uhr weiter."));
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Programmstart").strong());
            let mut mit = self.autostart;
            if ui.checkbox(&mut mit, "Mit Windows starten").changed() {
                self.mitstarten(mit);
            }
            ui.label(leise("Startet ohne Fenster neben der Uhr. Dorthin kommt das Programm auch beim Minimieren."));
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Ausgelassen").strong());
            ui.label(leise("Direkt im Projekt bleiben „Technik“ und Ordner, die auf „-lokal“ enden, nur auf diesem PC. „Samples\\Technik“ wird mitgenommen."));
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Externe Samples").strong());
            let mut packs = z.e.packs;
            if ui.checkbox(&mut packs, "Auch Samples aus Ableton-Packs hochladen").changed() {
                self.motor.einstellen(|e| e.packs = packs);
            }
            ui.label(leise("Nicht nötig, wenn auf jedem PC dieselben Packs installiert sind."));
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Nextcloud").strong());
            if let Some(k) = &z.e.konto {
                ui.label(leise(&format!("Angemeldet als {} bei {}", k.login, k.server)));
            }
            self.zielordner(ui, z);
            if ui.add_enabled(!z.gleicht_ab, Button::new("Abmelden")).on_hover_text("Löscht nur den Zugang. Projekte bleiben auf dem PC und in der Nextcloud.").clicked() {
                self.motor.abmelden();
                self.einstellungen = false;
            }
        });
        karte(ui, |ui| {
            ui.label(RichText::new("Aktualisierung").strong());
            let mut an = z.e.aktualisieren;
            if ui.checkbox(&mut an, "Automatisch aktualisieren").changed() {
                self.motor.einstellen(|e| e.aktualisieren = an);
            }
            ui.label(leise("Sieht nach dem Start und dann einmal am Tag auf GitHub nach. Neue Versionen werden erst beim nächsten Start eingespielt."));
            let lage = self.update.zustand().lage.clone();
            ui.horizontal(|ui| {
                ui.label(format!("Version {}", update::VERSION));
                if ui.add_enabled(!matches!(lage, Neu::Sucht | Neu::Laedt(_)), Button::new("Jetzt suchen")).clicked() {
                    self.update.suchen();
                }
                match &lage {
                    Neu::Sucht => _ = ui.label(leise("Sucht …")),
                    Neu::Laedt(v) => _ = ui.label(leise(&format!("Lädt Version {v} …"))),
                    Neu::Aktuell => _ = ui.label(RichText::new("Das ist die neueste Version.").color(GRUEN)),
                    _ => {}
                }
            });
            if let Neu::Fehler(t) = &lage {
                ui.label(RichText::new(t).color(GELB));
            }
        });
    }

    /// Hinweise zu Updates, über der Liste und in den Einstellungen
    fn neuigkeit(&mut self, ui: &mut Ui, z: &Zustand) {
        let update::Zustand { lage, meldung } = self.update.zustand().clone();
        if let Some(t) = meldung {
            const DAUER: Duration = Duration::from_secs(10);
            if self.gemeldet.get_or_insert_with(Instant::now).elapsed() < DAUER {
                let farbe = if t.starts_with("Aktualisiert") { GRUEN } else { GELB };
                ui.label(RichText::new(t).color(farbe));
                ui.ctx().request_repaint_after(DAUER);
            } else {
                self.update.zustand().meldung = None;
            }
        }
        match lage {
            Neu::Bereit(v) => {
                ui.horizontal(|ui| {
                    let wann = if z.e.aktualisieren { " und wird beim nächsten Start eingespielt" } else { "" };
                    ui.label(RichText::new(format!("Version {v} ist bereit{wann}.")).color(GELB));
                    // Eine Übertragung oder Anmeldung wird dafür nie unterbrochen
                    let frei = !z.gleicht_ab && matches!(z.zugang, Zugang::An | Zugang::Aus);
                    if ui.add_enabled(frei, Button::new("Jetzt aktualisieren")).on_disabled_hover_text("Geht nach dem Abgleich.").clicked() {
                        match self.update.neustart() {
                            Ok(()) => tray::beenden(),
                            Err(f) => self.motor.melden(&f),
                        }
                    }
                });
            }
            Neu::Hinweis(v) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Version {v} ist da. In diesem Ordner kann sich das Programm nicht selbst austauschen.")).color(GELB));
                    if ui.button("Herunterladen").clicked() {
                        system::oeffnen(&Updater::seite());
                    }
                });
            }
            _ => {}
        }
    }

    fn mitstarten(&mut self, an: bool) {
        match system::autostart_setzen(an) {
            Ok(()) => self.autostart = an,
            Err(f) => self.motor.melden(&format!("Der Autostart ließ sich nicht ändern: {f}")),
        }
    }

    /// Welche Versionen eines Projekts abgeglichen werden
    fn versionswahl(&mut self, ui: &mut Ui, z: &Zustand, name: &str, liste: Option<&[Version]>) {
        ui.label(RichText::new(format!("Versionen von „{}“", kurzname(name))).size(18.0).strong());
        let Some(liste) = liste else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(leise("Sucht Versionen …"));
                if ui.button("Zurück").clicked() {
                    self.motor.versionen_zu();
                }
            });
            return;
        };
        let bisher = z.e.versionen.get(name);
        let haken = self.haken.get_or_insert_with(|| liste.iter().filter(|v| bisher.is_none_or(|b| b.nur.contains(&v.weg))).map(|v| v.weg.clone()).collect());
        let lokal = z.zeilen.iter().find(|x| x.name == name).and_then(|x| x.lokal.as_ref());
        let alle = haken.len() == liste.len();
        ui.label(leise("Angehakte Versionen kommen mit allen Samples, die sie brauchen. Alles andere bleibt, wo es ist, gelöscht wird dadurch nichts."));
        Panel::bottom("versionen").frame(Frame::new().fill(GRUND).inner_margin(Margin { top: 12, ..Default::default() })).show_separator_line(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if let Some(p) = lokal {
                let nur = (!alle).then_some(&*haken);
                let (n, bytes) = p.inhalt.umfang(nur);
                let aussen: BTreeSet<_> = p.inhalt.sets.iter().filter(|s| haken.contains(s.0)).flat_map(|s| &s.1.da).filter(|e| z.e.packs || !e.pack).collect();
                let mut t = format!("Auf diesem PC gehören dazu: {}, {}", anzahl(n, "Datei", "Dateien"), groesse(bytes));
                if !aussen.is_empty() {
                    t += &format!(", dazu {} von außerhalb ({})", anzahl(aussen.len(), "Sample", "Samples"), groesse(aussen.iter().map(|e| e.bytes).sum()));
                }
                ui.label(leise(&t));
            }
            ui.label(leise(if alle { "Das ganze Projekt ist gewählt. Neue Versionen kommen von selbst dazu." } else { "Neue Versionen kommen nicht von selbst dazu. Das Programm zeigt sie in der Liste an." }));
            ui.horizontal(|ui| {
                let t = if lokal.is_some() { "Übernehmen" } else { "Herunterladen" };
                if ui.add_enabled(!haken.is_empty() && !z.gleicht_ab && !z.liest, gross(t)).clicked() {
                    let wahl = (!alle).then(|| Versionen { nur: haken.clone(), bekannt: liste.iter().map(|v| v.weg.clone()).collect() });
                    self.motor.versionen_waehlen(name, wahl);
                    if lokal.is_none() {
                        self.motor.herunterladen(vec![name.into()]);
                    }
                }
                if ui.add(Button::new("Nicht ändern").min_size(vec2(0.0, 46.0))).clicked() {
                    self.motor.versionen_zu();
                }
                if haken.is_empty() {
                    ui.label(RichText::new("Mindestens eine Version anhaken").color(GELB));
                }
            });
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(!alle, Button::new("Alle anhaken")).clicked() {
                *haken = liste.iter().map(|v| v.weg.clone()).collect();
            }
            if ui.add_enabled(!haken.is_empty(), Button::new("Keine anhaken")).clicked() {
                haken.clear();
            }
        });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if liste.is_empty() {
                ui.label(leise("In diesem Projekt liegt kein Live-Set."));
            }
            for v in liste {
                ui.horizontal(|ui| {
                    let mut an = haken.contains(&v.weg);
                    if ui.checkbox(&mut an, versionsname(&v.weg)).changed() {
                        if an {
                            haken.insert(v.weg.clone());
                        } else {
                            haken.remove(&v.weg);
                        }
                    }
                    let wo = match (v.hier, v.oben) {
                        (true, false) => ", nur auf diesem PC",
                        (false, true) => ", nur in der Nextcloud",
                        _ => "",
                    };
                    ui.label(leise(&format!("{}{wo}", vor(v.zeit))));
                    if bisher.is_some_and(|b| !b.bekannt.contains(&v.weg)) {
                        ui.label(RichText::new("neu").size(13.0).color(GELB));
                    }
                });
            }
        });
    }

    /// Öffnet die Versionswahl, wenn es etwas zu wählen gibt
    fn versionsknopf(&self, ui: &mut Ui, z: &Zustand, x: &Zeile) {
        let mehrere = x.lokal.as_ref().is_none_or(|p| p.inhalt.sets.len() > 1) || z.e.versionen.contains_key(&x.name);
        if mehrere && ui.add_enabled(!z.gleicht_ab && !z.liest, Button::new("Versionen …")).on_hover_text("Nur einzelne Versionen dieses Projekts abgleichen").clicked() {
            self.motor.versionen_zeigen(&x.name);
        }
    }

    /// Sagt, wenn nicht das ganze Projekt abgeglichen wird
    fn versionstext(&self, ui: &mut Ui, z: &Zustand, x: &Zeile) {
        let Some(v) = z.e.versionen.get(&x.name) else { return };
        let hier: BTreeSet<&String> = x.lokal.iter().flat_map(|p| p.inhalt.sets.keys()).collect();
        let namen: Vec<&str> = v.nur.iter().map(|w| versionsname(w)).collect();
        let mut t = format!("Nur {}", namen.iter().take(3).copied().collect::<Vec<_>>().join(", "));
        if namen.len() > 3 {
            t += &format!(" und {} weitere", namen.len() - 3);
        }
        if x.lokal.is_some() {
            t += &format!(" ({} von {} Versionen)", v.nur.len(), hier.iter().copied().chain(&v.nur).collect::<BTreeSet<_>>().len());
        }
        ui.add(Label::new(leise(&t)).truncate()).on_hover_text(namen.join("\n"));
        let neu: Vec<&String> = hier.into_iter().filter(|w| !v.bekannt.contains(*w) && !v.nur.contains(*w)).collect();
        if !neu.is_empty() {
            ui.horizontal(|ui| {
                let t = format!("Neu und nicht ausgewählt: {}", neu.iter().map(|w| versionsname(w)).collect::<Vec<_>>().join(", "));
                ui.label(RichText::new(t).size(13.0).color(GELB));
                if ui.add_enabled(!z.gleicht_ab && !z.liest, Button::new("Dazunehmen")).clicked() {
                    let mut v = v.clone();
                    v.nur.extend(neu.iter().map(|w| w.to_string()));
                    v.bekannt.extend(neu.iter().map(|w| w.to_string()));
                    self.motor.versionen_waehlen(&x.name, Some(v));
                }
            });
        }
    }

    /// Ordner in der Nextcloud: anzeigen und durch die vorhandenen blättern
    fn zielordner(&self, ui: &mut Ui, z: &Zustand) {
        let Some((weg, inhalt)) = &z.blick else {
            ui.horizontal(|ui| {
                ui.label("Ordner:");
                ui.label(RichText::new(z.e.ziel.replace('/', " / ")).strong());
                if ui.add_enabled(!z.gleicht_ab, Button::new("Ordner wählen …")).clicked() {
                    self.motor.blaettern("");
                }
            });
            return;
        };
        ui.label(RichText::new(if weg.is_empty() { "Alle Dateien".into() } else { weg.replace('/', " / ") }).strong());
        let hoehe = (ui.ctx().content_rect().height() - 330.0).max(140.0);
        ScrollArea::vertical().max_height(hoehe).min_scrolled_height(hoehe).auto_shrink([false, true]).show(ui, |ui| {
            if !weg.is_empty() && ui.button("⬅ Zurück nach oben").clicked() {
                self.motor.blaettern(weg.rsplit_once('/').map_or("", |x| x.0));
            }
            match inhalt {
                None => _ = ui.spinner(),
                Some(l) if l.is_empty() => _ = ui.label(leise("Keine weiteren Ordner")),
                Some(l) => l.iter().for_each(|n| {
                    if ui.button(n).clicked() {
                        self.motor.blaettern(&if weg.is_empty() { n.clone() } else { format!("{weg}/{n}") });
                    }
                }),
            }
        });
        if inhalt.as_ref().is_some_and(|l| l.iter().any(|n| n == "Projekte")) {
            ui.label(RichText::new("Hier liegen schon Projekte von Ableton Sync. Das ist der richtige Ordner.").size(13.0).color(GRUEN));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!weg.is_empty() && inhalt.is_some(), Button::new(RichText::new("Diesen Ordner nehmen").color(Color32::WHITE)).fill(AKZENT)).clicked() {
                self.motor.blick_zu(true);
            }
            if ui.button("Nicht ändern").clicked() {
                self.motor.blick_zu(false);
            }
        });
        ui.label(leise("Bereits Hochgeladenes bleibt im alten Ordner liegen. In einem geteilten Ordner sehen und ändern alle Beteiligten die Projekte."));
    }

    fn ordner_waehlen(&mut self, ctx: &egui::Context, start: Option<PathBuf>) {
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title("In welchem Ordner liegen deine Projekte?");
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            let _ = tx.send(d.pick_folder());
            c.request_repaint();
        });
        self.ordnerwahl = Some(rx);
    }

    /// Unten: Knopf oder Fortschritt
    fn fuss(&mut self, ui: &mut Ui, z: &Zustand) {
        Panel::bottom("fuss").frame(Frame::new().fill(GRUND).inner_margin(Margin { top: 12, ..Default::default() })).show_separator_line(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if z.live {
                ui.label(RichText::new("Ableton Live ist offen. Hochladen und neue Projekte holen geht. Geänderte Dateien aus der Nextcloud kommen erst, wenn du Live geschlossen hast.").size(13.0).color(GELB));
            }
            if z.gleicht_ab {
                let (g, f) = (z.zaehler.gesamt.load(Relaxed), z.zaehler.fertig.load(Relaxed));
                let x = if g > 0 { (f as f32 / g as f32).min(1.0) } else { 0.0 };
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!z.zaehler.abbruch.load(Relaxed), Button::new("Abbrechen")).clicked() {
                            self.motor.abbrechen();
                        }
                        ui.add(ProgressBar::new(x).desired_width(ui.available_width()).fill(AKZENT).text(if g > 0 { format!("{} von {}", groesse(f.min(g)), groesse(g)) } else { String::new() }));
                    });
                });
                ui.add(Label::new(leise(&z.text)).truncate());
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            if let Some(b) = &z.externe
                && (b.externe_hoch + b.externe_runter + b.aufgeschoben > 0 || !b.probleme.is_empty())
            {
                let mut t = vec![];
                if b.externe_hoch > 0 {
                    t.push(format!("{} hochgeladen", b.externe_hoch));
                }
                if b.externe_runter > 0 {
                    t.push(format!("{} nach „{EXTERNE}“ geholt", b.externe_runter));
                }
                if b.aufgeschoben > 0 {
                    t.push(format!("{} warten, bis Live geschlossen ist", b.aufgeschoben));
                }
                if !t.is_empty() {
                    ui.label(RichText::new(format!("Externe Samples: {}", t.join(", "))).size(13.0).color(GRUEN));
                }
                probleme(ui, &b.probleme);
            }
            if self.wolke {
                return;
            }
            let namen: Vec<String> = z.zeilen.iter().filter(|x| x.lokal.is_some() && z.e.wahl.contains(&x.name)).map(|x| x.name.clone()).collect();
            let t = match namen.len() {
                0 => "Wähle oben Projekte aus".to_string(),
                n => format!("{} abgleichen", anzahl(n, "Projekt", "Projekte")),
            };
            ui.vertical_centered_justified(|ui| {
                if ui.add_enabled(!namen.is_empty() && !z.liest, gross(&t)).clicked() {
                    self.motor.abgleichen(namen, false);
                }
            });
        });
    }

    fn liste(&mut self, ui: &mut Ui, z: &Zustand) {
        let zeilen: Vec<&Zeile> = z.zeilen.iter().filter(|x| x.lokal.is_some()).collect();
        ui.horizontal(|ui| {
            ui.label(leise(if z.e.automatik { "Ausgewählte Projekte werden automatisch abgeglichen." } else { "Ausgewählte Projekte werden mit der Nextcloud abgeglichen." }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let alle = zeilen.iter().all(|x| z.e.wahl.contains(&x.name));
                if !zeilen.is_empty() && ui.add_enabled(!z.gleicht_ab, Button::new(if alle { "Keine auswählen" } else { "Alle auswählen" })).clicked() {
                    self.motor.einstellen(|e| zeilen.iter().for_each(|x| _ = if alle { e.wahl.remove(&x.name) } else { e.wahl.insert(x.name.clone()) }));
                }
            });
        });
        if zeilen.is_empty() && !z.liest {
            let wo = z.ordner.iter().map(|o| o.display().to_string()).collect::<Vec<_>>().join(", ");
            ui.label(leise(&if wo.is_empty() { "In den Einstellungen von Live steht kein Projektordner. Füge ihn unter „Einstellungen“ hinzu.".into() } else { format!("Keine Projekte gefunden in {wo}.") }));
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for x in zeilen {
                karte(ui, |ui| self.zeile(ui, z, x));
            }
        });
    }

    /// Umschalten zwischen den Projekten auf dem PC und denen in der Nextcloud
    fn reiter(&mut self, ui: &mut Ui, z: &Zustand) {
        let (hier, oben) = (z.zeilen.iter().filter(|x| x.lokal.is_some()).count(), z.zeilen.iter().filter(|x| x.fern.is_some()).count());
        let nur = z.zeilen.iter().filter(|x| x.lokal.is_none()).count();
        ui.horizontal(|ui| {
            for (w, t) in [(false, format!("Auf diesem PC ({hier})")), (true, if nur > 0 { format!("In der Nextcloud ({oben}, {nur} nicht hier)") } else { format!("In der Nextcloud ({oben})") })] {
                let an = self.wolke == w;
                let knopf = Button::new(RichText::new(t).strong().color(if an { Color32::WHITE } else { LEISE })).fill(if an { AKZENT } else { KARTE });
                if ui.add(knopf).clicked() {
                    self.wolke = w;
                }
            }
            if z.liest {
                ui.spinner();
                ui.label(leise("Liest Projekte …"));
            }
        });
    }

    fn liste_wolke(&self, ui: &mut Ui, z: &Zustand) {
        let zeilen: Vec<&Zeile> = z.zeilen.iter().filter(|x| x.fern.is_some()).collect();
        if let Some(o) = z.ordner.first() {
            ui.label(leise(&format!("Aus „{}“. Heruntergeladenes kommt nach {} und bleibt danach ausgewählt.", z.e.ziel.replace('/', " / "), o.display())));
        }
        if zeilen.is_empty() && !z.liest {
            ui.label(leise(if z.fern_gelesen { "Hier liegt noch kein Projekt." } else { "Die Nextcloud ist gerade nicht erreichbar." }));
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for x in zeilen {
                karte(ui, |ui| self.zeile_wolke(ui, z, x));
            }
        });
    }

    fn zeile_wolke(&self, ui: &mut Ui, z: &Zustand, x: &Zeile) {
        let Some(f) = &x.fern else { return };
        let frei = !z.gleicht_ab && !z.liest;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let was = match &x.lokal {
                    None => Some("Herunterladen"),
                    Some(_) if x.fern_neu() => Some("Änderungen holen"),
                    _ => None,
                };
                if let Some(t) = was
                    && ui.add_enabled(frei, Button::new(RichText::new(t).color(Color32::WHITE)).fill(AKZENT)).clicked()
                {
                    self.motor.herunterladen(vec![x.name.clone()]);
                }
                self.versionsknopf(ui, z, x);
                ui.label(leise(&format!("{}, geändert {}", groesse(f.bytes), vor(f.zeit))));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(kurzname(&x.name)).size(16.0).strong()).truncate());
                });
            });
        });
        if x.lokal.is_none() && x.lage == Lage::Ruht {
            ui.label(leise("Nur in der Nextcloud, nicht auf diesem PC"));
        } else {
            self.lage(ui, z, x);
        }
        self.versionstext(ui, z, x);
    }

    fn zeile(&self, ui: &mut Ui, z: &Zustand, x: &Zeile) {
        ui.horizontal(|ui| {
            let mut an = z.e.wahl.contains(&x.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.versionsknopf(ui, z, x);
                if let Some(p) = &x.lokal {
                    ui.label(leise(&format!("{}, {}", anzahl(p.dateien, "Datei", "Dateien"), groesse(p.bytes))));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let r = ui.add_enabled(!z.gleicht_ab, Checkbox::new(&mut an, RichText::new(kurzname(&x.name)).size(16.0).strong()));
                    let r = r.on_hover_text(x.lokal.as_ref().map_or_else(|| x.name.clone(), |p| p.pfad.display().to_string()));
                    if r.changed() {
                        self.motor.einstellen(|e| _ = if an { e.wahl.insert(x.name.clone()) } else { e.wahl.remove(&x.name) });
                    }
                });
            });
        });
        self.lage(ui, z, x);
        self.versionstext(ui, z, x);
        if let Some(p) = &x.lokal {
            externe(ui, p, x.bereit, z.e.packs);
        }
    }

    /// Wie es um den Abgleich dieses Projekts steht
    fn lage(&self, ui: &mut Ui, z: &Zustand, x: &Zeile) {
        let zeile = |ui: &mut Ui, t: &str, f: Color32| ui.label(RichText::new(t).size(13.0).color(f));
        match &x.lage {
            Lage::Ruht => {
                let (t, f) = ruhe(z, x);
                zeile(ui, &t, f);
            }
            Lage::Wartet => _ = zeile(ui, "Wartet", LEISE),
            Lage::Laeuft => {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new().size(13.0));
                    zeile(ui, "Gleicht ab …", LEISE);
                });
            }
            Lage::Fertig(b) => {
                // Seitdem weitergearbeitet: dann zählt das, nicht das alte Ergebnis
                let anders = x.anders_gewaehlt || x.geaendert > 0 || x.fern_neu() || (x.fern.is_none() && z.fern_gelesen);
                if anders && !z.gleicht_ab && b.probleme.is_empty() && b.aufgeschoben == 0 {
                    let (t, f) = ruhe(z, x);
                    zeile(ui, &t, f);
                } else {
                    zeile(ui, &ergebnis(b), if b.probleme.is_empty() { GRUEN } else { GELB });
                }
                if !b.konflikte.is_empty() {
                    zeile(ui, &format!("Auf zwei PCs geändert, beide Fassungen sind da: {}", b.konflikte.join(", ")), GELB);
                }
                probleme(ui, &b.probleme);
            }
            Lage::Frage(pc, wolke) => {
                let mut t = vec![];
                if *pc > 0 {
                    t.push(format!("{} auf dem PC", anzahl(*pc, "Datei", "Dateien")));
                }
                if *wolke > 0 {
                    t.push(format!("{} in der Nextcloud", anzahl(*wolke, "Datei", "Dateien")));
                }
                zeile(ui, &format!("Angehalten: Der Abgleich würde {} löschen, weil sie auf der anderen Seite fehlen.", t.join(" und ")), GELB);
                if ui.add_enabled(!z.gleicht_ab, Button::new("Ja, löschen und abgleichen")).on_hover_text("Auf dem PC landen sie im Papierkorb, in der Nextcloud unter „Gelöschte Dateien“.").clicked() {
                    self.motor.abgleichen(vec![x.name.clone()], true);
                }
            }
            Lage::Fehler(t) => _ = zeile(ui, t, FEHLER),
        }
    }
}

fn ruhe(z: &Zustand, x: &Zeile) -> (String, Color32) {
    match (x.zuletzt, x.geaendert) {
        (0, _) if x.fern.is_some() => ("Liegt auf dem PC und in der Nextcloud, aber noch nicht abgeglichen".into(), GELB),
        (0, _) => ("Noch nicht in der Nextcloud".into(), LEISE),
        _ if x.fern.is_none() && z.fern_gelesen => ("Liegt nicht mehr in der Nextcloud. Abgleichen lädt es neu hoch.".into(), GELB),
        _ if x.anders_gewaehlt => ("Andere Versionen ausgewählt, noch nicht abgeglichen".into(), GELB),
        (_, 0) if x.fern_neu() => ("In der Nextcloud liegen neue Änderungen".into(), GELB),
        (_, n) if x.fern_neu() => (format!("{} auf dem PC geändert, und in der Nextcloud liegen neue Änderungen", anzahl(n, "Datei", "Dateien")), GELB),
        (z, 0) => (format!("In der Nextcloud, abgeglichen {}", vor(z)), GRUEN),
        (z, n) => (format!("{} seit dem letzten Abgleich {}", anzahl(n, "Datei geändert", "Dateien geändert"), vor(z)), GELB),
    }
}

/// „Archiv/Lied v2.als“ → „Archiv/Lied v2“
fn versionsname(w: &str) -> &str {
    w.get(..w.len().saturating_sub(4)).unwrap_or(w)
}

fn ergebnis(b: &Bericht) -> String {
    let mut t = vec![];
    for (n, was) in [(b.hoch, "hochgeladen"), (b.runter, "heruntergeladen"), (b.geloescht, "gelöscht")] {
        if n > 0 {
            t.push(format!("{n} {was}"));
        }
    }
    if b.aufgeschoben > 0 {
        t.push(format!("{} warten, bis Live geschlossen ist", anzahl(b.aufgeschoben, "Änderung", "Änderungen")));
    }
    match (t.is_empty(), b.probleme.is_empty()) {
        (true, true) => "Alles war schon gleich".into(),
        (true, false) => "Nicht ganz fertig geworden".into(),
        _ => t.join(", "),
    }
}

fn probleme(ui: &mut Ui, p: &[String]) {
    if p.is_empty() {
        return;
    }
    let mut t = p.iter().take(3).cloned().collect::<Vec<_>>().join("\n");
    if p.len() > 3 {
        t += &format!("\n… und {} weitere", p.len() - 3);
    }
    ui.label(RichText::new(t).size(13.0).color(FEHLER)).on_hover_text(p.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}

/// Hinweise zu Samples, die nicht im Projektordner liegen
fn externe(ui: &mut Ui, p: &Projekt, bereit: usize, packs: bool) {
    let klein = |t: String, f| RichText::new(t).size(13.0).color(f);
    let kurz = |v: Vec<String>| v.iter().take(20).cloned().collect::<Vec<_>>().join("\n") + if v.len() > 20 { "\n…" } else { "" };
    let (n, bytes) = p.externe(packs).fold((0, 0), |a, e| (a.0 + 1, a.1 + e.bytes));
    if n > 0 {
        let t = format!("{} außerhalb des Projektordners ({}), {} mit hochgeladen", anzahl(n, "Sample liegt", "Samples liegen"), groesse(bytes), if n == 1 { "wird" } else { "werden" });
        ui.label(klein(t, LEISE)).on_hover_ui(|ui| {
            ui.set_max_width(560.0);
            ui.label("Sollen sie fest in den Projektordner? Öffne das Set in Live und wähle „Datei > Alle sammeln und sichern“.");
            ui.label(klein(kurz(p.externe(packs).map(|e| e.pfad.display().to_string()).collect()), LEISE));
        });
    }
    if bereit > 0 {
        ui.label(klein(format!("{} in „{EXTERNE}“ bereit", anzahl(bereit, "fehlendes Sample liegt", "fehlende Samples liegen")), GELB))
            .on_hover_text(format!("In Live: „Datei > Dateien verwalten > Set verwalten“, bei fehlenden Dateien auf „Suchen“ und dort den Ordner „{EXTERNE}“ neben deinen Projekten angeben."));
    }
    let fehlt = p.extern_fehlt.len().saturating_sub(bereit);
    if fehlt > 0 {
        ui.label(klein(format!("{} auf diesem PC", anzahl(fehlt, "Sample fehlt", "Samples fehlen")), GELB)).on_hover_text(kurz(p.extern_fehlt.clone()));
    }
}

/// „vor 5 Minuten“
fn vor(zeit: i64) -> String {
    let jetzt = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs() as i64;
    match (jetzt - zeit).max(0) {
        0..90 => "gerade eben".into(),
        s @ 90..5400 => format!("vor {} Minuten", (s + 30) / 60),
        s @ 5400..129_600 => format!("vor {} Stunden", (s + 1800) / 3600),
        s => format!("vor {} Tagen", (s + 43_200) / 86_400),
    }
}

fn leise(t: &str) -> RichText {
    RichText::new(t).size(13.0).color(LEISE)
}

fn gross(t: &str) -> Button<'_> {
    Button::new(RichText::new(t).size(18.0).strong().color(Color32::WHITE)).fill(AKZENT).min_size(vec2(260.0, 46.0))
}

fn karte(ui: &mut Ui, inhalt: impl FnOnce(&mut Ui)) {
    Frame::new().fill(KARTE).stroke(Stroke::new(1.0, RAND)).corner_radius(8).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        inhalt(ui);
    });
}

/// Schriften und Farben
pub fn aussehen(ctx: &egui::Context) {
    schriften(ctx);
    stil(ctx);
}

fn schriften(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let ordner = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let liste = f.families.get_mut(&FontFamily::Proportional).unwrap();
    for (i, n) in ["segoeui.ttf", "seguisym.ttf", "YuGothM.ttc", "malgun.ttf"].iter().enumerate() {
        if let Ok(b) = std::fs::read(format!("{ordner}\\Fonts\\{n}")) {
            f.font_data.insert(n.to_string(), FontData::from_owned(b).into());
            // Segoe UI ist die Hauptschrift, alle anderen springen nur ein
            liste.insert(if i == 0 { 0 } else { liste.len() }, n.to_string());
        }
    }
    ctx.set_fonts(f);
}

fn stil(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = GRUND;
        v.window_fill = KARTE;
        v.extreme_bg_color = Color32::from_rgb(16, 18, 23);
        v.selection.bg_fill = Color32::from_rgb(0, 80, 130);
        v.selection.stroke = Stroke::new(1.0, AKZENT);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(6);
        }
        v.widgets.inactive.weak_bg_fill = FELD;
        v.widgets.inactive.bg_fill = FELD;
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.icon_width = 20.0;
        for (_, f) in s.text_styles.iter_mut() {
            f.size = f.size.max(15.0);
        }
    });
}
