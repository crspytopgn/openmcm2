//! The Extras page's "Your own AI riders" and "Share codes" cards: the
//! computer riders' line-up (`ai-riders.txt`), and short codes for the
//! settings, that line-up and Practice spawn markers a player can paste to
//! a friend (`mm2_settings::code`).

use crate::look::{self, icon};
use crate::{settings, Launcher, Slot};
use eframe::egui;
use mm2_settings::{ai_riders, sets, spawns};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// The cards' state.
#[derive(Default)]
pub struct Codes {
    /// The line-up as it is in `ai-riders.txt`, once read.
    line_up: Option<Vec<ai_riders::AiRider>>,
    /// The Bike & Rider page's bikes and outfits, from the game
    /// (`mm2-viewer --list-rides`), once asked for.
    names: Option<Result<(Vec<String>, Vec<String>), String>>,
    fetching: Option<Slot<(Vec<String>, Vec<String>)>>,
    /// The code shown to copy, and what it holds.
    shown: Option<(String, &'static str)>,
    /// What was pasted in.
    paste: String,
    /// The track whose spawn markers to share.
    spot_track: Option<String>,
}

/// What the game's lists hold, read from `mm2-viewer --list-rides`.
fn parse_names(out: &str) -> (Vec<String>, Vec<String>) {
    let (mut bikes, mut outfits) = (Vec::new(), Vec::new());
    for l in out.lines() {
        match l.split_once('\t') {
            Some(("bike", n)) => bikes.push(n.trim().to_string()),
            Some(("outfit", n)) => outfits.push(n.trim().to_string()),
            _ => {}
        }
    }
    (bikes, outfits)
}

impl Launcher {
    /// Asks the game for its bikes and outfits, in the background.
    fn fetch_ride_names(&mut self, ctx: &egui::Context) {
        let Some(viewer) = settings::viewer() else {
            self.codes.names = Some(Err("Can't find mm2-viewer next to the launcher.".into()));
            return;
        };
        let mut cmd = Command::new(viewer);
        cmd.args(self.settings.args()).arg("--list-rides").stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let slot: Slot<(Vec<String>, Vec<String>)> = Arc::new(Mutex::new(None));
        let back = slot.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let got = match cmd.output() {
                Ok(o) => {
                    let names = parse_names(&String::from_utf8_lossy(&o.stdout));
                    if names.0.is_empty() {
                        Err("The game's bike list couldn't be read. Set up the game on the Play page first.".into())
                    } else {
                        Ok(names)
                    }
                }
                Err(e) => Err(e.to_string()),
            };
            *back.lock().unwrap() = Some(got);
            ctx.request_repaint();
        });
        self.codes.fetching = Some(slot);
    }

    fn save_line_up(&mut self) {
        if let Some(l) = &self.codes.line_up {
            if let Err(e) = ai_riders::save(l) {
                self.note = Some((format!("Couldn't save the AI riders: {e}"), true));
            }
        }
    }

    /// "Your own AI riders": the switch, and each computer rider's bike,
    /// outfit and number, given out in turn.
    pub(crate) fn ai_riders_card(&mut self, ui: &mut egui::Ui) {
        look::card(ui, icon::ICON_GROUPS, "Your own AI riders", |ui| {
            let w = ui.available_width();
            look::switch_tile(
                ui,
                &mut self.settings.more.own_ai_riders,
                "Pick the AI riders' bikes",
                "Off unless you turn it on. In single races, the computer riders ride the bikes and outfits you pick here, in turn from the first. A box left on Game's pick keeps the game's choice. The Pro Circuit, network races and replays keep their own. Off, the riders are the original game's.",
                w,
            );
            if !self.settings.more.own_ai_riders {
                return;
            }
            self.codes.line_up.get_or_insert_with(ai_riders::load);
            let finished = self.codes.fetching.as_ref().and_then(|s| s.lock().unwrap().take());
            if let Some(got) = finished {
                self.codes.fetching = None;
                self.codes.names = Some(got);
            }
            if self.codes.names.is_none() && self.codes.fetching.is_none() {
                let ctx = ui.ctx().clone();
                self.fetch_ride_names(&ctx);
                return;
            }
            let (bikes, outfits) = match &self.codes.names {
                Some(Ok(n)) => n.clone(),
                Some(Err(e)) => {
                    ui.label(look::weak(e));
                    if ui.button("Try again").clicked() {
                        self.codes.names = None;
                    }
                    return;
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(look::weak("Reading the game's bikes..."));
                    });
                    return;
                }
            };
            let line_up = self.codes.line_up.as_mut().unwrap();
            let mut changed = false;
            let mut remove = None;
            let pick = |ui: &mut egui::Ui, id: (usize, &str), value: &mut String, list: &[String], width: f32| {
                let shown = if value.is_empty() { "Game's pick".to_string() } else { value.clone() };
                let mut changed = false;
                egui::ComboBox::from_id_salt(id).width(width).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(value.is_empty(), "Game's pick").clicked() {
                        value.clear();
                        changed = true;
                    }
                    for n in list {
                        if ui.selectable_label(value == n, n).clicked() {
                            *value = n.clone();
                            changed = true;
                        }
                    }
                });
                changed
            };
            for (i, r) in line_up.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(look::weak(format!("{:>2}", i + 1)));
                    changed |= pick(ui, (i, "ai_bike"), &mut r.bike, &bikes, 190.0);
                    changed |= pick(ui, (i, "ai_outfit"), &mut r.outfit, &outfits, 150.0);
                    changed |= ui
                        .add(egui::DragValue::new(&mut r.plate).range(0..=999).prefix("#"))
                        .on_hover_text("The plate number. 0 keeps the game's.")
                        .changed();
                    if ui.small_button(String::from(icon::ICON_CLOSE)).on_hover_text("Take this rider off the list.").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                line_up.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(line_up.len() < ai_riders::MOST, egui::Button::new(look::with(icon::ICON_PERSON_ADD, "Add a rider")))
                    .on_hover_text("One more on the list. With fewer on the list than on the gate, the list starts again from the first.")
                    .clicked()
                {
                    line_up.push(ai_riders::AiRider::default());
                    changed = true;
                }
                if line_up.is_empty() {
                    ui.label(look::weak("No riders yet: the game picks."));
                }
            });
            if changed {
                self.save_line_up();
            }
        });
    }

    /// "Share codes": copy a code for the settings, the AI riders or a
    /// track's spawn markers, or paste one in.
    pub(crate) fn codes_card(&mut self, ui: &mut egui::Ui) {
        look::card(ui, icon::ICON_SHARE, "Share codes", |ui| {
            look::note(
                ui,
                "Pass your setup to a friend as a short code.",
                "A share code is a short line of letters and numbers, like SETS-1A2B-.... Copy one and paste it in a chat; your friend pastes it in the box below. Settings codes carry the look, the effects and the extras, but not your game folder, window, screen or internet choices. AI riders codes carry the line-up, the difficulty, the riders on the gate and Cleaner starts. Spawn marker codes carry one track's Practice markers.",
            );
            ui.add_space(4.0);
            let before = self.codes.shown.clone();
            ui.horizontal_wrapped(|ui| {
                if ui.button(look::with(icon::ICON_FILE_COPY, "Settings")).on_hover_text("Makes a code of your settings and copies it.").clicked() {
                    self.codes.shown = Some((sets::encode(&self.settings), "settings"));
                }
                if ui.button(look::with(icon::ICON_FILE_COPY, "AI riders")).on_hover_text("Makes a code of your AI riders list, difficulty, riders on the gate and Cleaner starts, and copies it.").clicked() {
                    let line_up = self.codes.line_up.get_or_insert_with(ai_riders::load);
                    self.codes.shown = Some((ai_riders::encode(&self.settings, line_up), "AI riders"));
                }
                let tracks: Vec<String> = spawns::tracks().into_iter().filter(|t| !spawns::load(t).is_empty()).collect();
                if !tracks.is_empty() {
                    if self.codes.spot_track.as_ref().is_none_or(|t| !tracks.contains(t)) {
                        self.codes.spot_track = tracks.first().cloned();
                    }
                    let picked = self.codes.spot_track.clone().unwrap_or_default();
                    egui::ComboBox::from_id_salt("spot_track")
                        .selected_text(&picked)
                        .show_ui(ui, |ui| {
                            for t in &tracks {
                                if ui.selectable_label(*t == picked, t).clicked() {
                                    self.codes.spot_track = Some(t.clone());
                                }
                            }
                        })
                        .response
                        .on_hover_text("The tracks you dropped Practice spawn markers on, by their file name.");
                    if ui.button(look::with(icon::ICON_FILE_COPY, "Markers")).on_hover_text("Makes a code of this track's spawn markers and copies it.").clicked() {
                        self.codes.shown = Some((spawns::encode(&picked, &spawns::load(&picked)), "spawn markers"));
                    }
                }
            });
            if let Some((code, what)) = &self.codes.shown {
                // Copied once, as it's made.
                if before.as_ref() != Some(&(code.clone(), what)) {
                    ui.ctx().copy_text(code.clone());
                }
                let mut text = code.clone();
                ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace))
                    .on_hover_text("Copied. Select it to copy again.");
                ui.label(look::weak(format!("Your {what} code is copied.")));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.codes.paste).hint_text("Paste a code").desired_width(260.0).font(egui::TextStyle::Monospace));
                let code = self.codes.paste.trim().to_string();
                if ui.add_enabled(!code.is_empty(), egui::Button::new("Use it")).on_hover_text("Puts the code's settings, AI riders or spawn markers in place of yours.").clicked() {
                    self.note = Some(self.use_code(&code));
                    if !self.note.as_ref().is_some_and(|n| n.1) {
                        self.codes.paste.clear();
                        self.codes.shown = None;
                    }
                }
            });
        });
    }

    /// Puts a pasted code in place; what to tell the player, and whether
    /// it's bad news.
    fn use_code(&mut self, code: &str) -> (String, bool) {
        let Some((kind, _)) = mm2_settings::code::decode(code) else {
            return ("That code doesn't read. Check it was copied whole.".into(), true);
        };
        match kind.as_str() {
            sets::KIND => match sets::apply(&self.settings, code) {
                Some(s) => {
                    self.settings = s;
                    ("Settings from the code are in place.".into(), false)
                }
                None => ("That settings code doesn't read.".into(), true),
            },
            ai_riders::KIND => match ai_riders::apply(&mut self.settings, code) {
                Some(l) => {
                    let n = l.len();
                    self.codes.line_up = Some(l);
                    self.save_line_up();
                    (format!("AI riders from the code are in place ({n} on the list)."), false)
                }
                None => ("That AI riders code doesn't read.".into(), true),
            },
            spawns::KIND => match spawns::decode(code) {
                Some((track, list)) => match spawns::save(&track, &list) {
                    Ok(()) => {
                        self.settings.more.spawn_markers = true;
                        (format!("{} spawn markers for {track} are in place. Ride it in Practice.", list.len()), false)
                    }
                    Err(e) => (format!("Couldn't save the spawn markers: {e}"), true),
                },
                None => ("That spawn markers code doesn't read.".into(), true),
            },
            other => (format!("{other} codes don't go here."), true),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_games_list_reads() {
        let (b, o) = super::parse_names("bike\tHonda CR250\nbike\tOpenMX Ridgeback 250\noutfit\tThor Red\nnoise\n");
        assert_eq!(b, ["Honda CR250", "OpenMX Ridgeback 250"]);
        assert_eq!(o, ["Thor Red"]);
    }
}
