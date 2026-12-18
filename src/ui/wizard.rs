//! Song wizard: listens to the inputs for a few seconds and works out the
//! tempo, the key, the range of the notes, the tuning and the input levels.

use super::theme::*;
use super::widgets::meter_h;
use super::App;
use crate::dsp::analyze::{analyze, InputReport, KeyGuess, SongAnalysis, TempoGuess};
use crate::dsp::autotune::{key_name, note_name};
use crate::engine::{stop_and_finish, Snapshot, TrackKind};
use crate::i18n::{lang, tr, Lang};
use crate::trf;
use eframe::egui::{self, Align2, RichText};
use parking_lot::Mutex;
use std::sync::Arc;

/// How long the wizard listens, and from when on it may be cut short.
const LISTEN_SECS: f32 = 20.0;
const MIN_SECS: f32 = 8.0;

enum Step {
    Intro,
    Listening,
    Analyzing,
    Done(SongAnalysis),
}

pub(super) struct Wizard {
    step: Step,
    /// Filled by the analysis thread.
    result: Arc<Mutex<Option<SongAnalysis>>>,
    /// Tempo to apply (the detected one, possibly halved or doubled by the user).
    bpm: f32,
    use_tempo: bool,
    use_key: bool,
    /// Apply the second-best key instead of the best one.
    alt_key: bool,
}

impl Wizard {
    /// A finished wizard with made-up results (`--demo --wizard`, for screenshots).
    pub(super) fn demo() -> Self {
        let input = |input_ch, peak, range, tuning_cents| InputReport {
            input_ch,
            peak,
            clipped: false,
            noise_db: -62.0,
            range: Some(range),
            tuning_cents,
        };
        let analysis = SongAnalysis {
            key: Some(KeyGuess { key: 7, minor: false, score: 0.82 }),
            key_alt: Some(KeyGuess { key: 4, minor: true, score: 0.71 }),
            tempo: Some(TempoGuess { bpm: 96.0, strength: 0.4, triple: false }),
            inputs: vec![input(0, 0.5, (50.0, 64.0), Some(3.0)), input(1, 0.04, (40.0, 67.0), Some(-18.0))],
        };
        Self { step: Step::Done(analysis), bpm: 96.0, ..Self::new() }
    }

    pub(super) fn new() -> Self {
        Self { step: Step::Intro, result: Arc::default(), bpm: 0.0, use_tempo: true, use_key: true, alt_key: false }
    }
}

/// "G major" / "G-Dur", "E minor" / "e-Moll".
fn key_label(k: KeyGuess) -> String {
    let name = key_name(k.key);
    match (lang(), k.minor) {
        (Lang::En, false) => format!("{name} major"),
        (Lang::En, true) => format!("{name} minor"),
        (Lang::De, false) => format!("{name}-Dur"),
        (Lang::De, true) => format!("{}-Moll", name.to_lowercase()),
    }
}

impl App {
    /// Names of the audio tracks that record from the given input.
    fn input_label(snap: &Snapshot, input_ch: u8) -> String {
        let names: Vec<&str> = snap
            .tracks
            .iter()
            .filter(|t| t.params.kind == TrackKind::Audio && t.params.input_ch == input_ch)
            .map(|t| t.params.name.as_str())
            .collect();
        if names.is_empty() {
            tr("Input", "Eingang").to_string()
        } else {
            names.join(" + ")
        }
    }

    /// Hands the captured audio to a background thread for analysis.
    fn wizard_analyze(&mut self, w: &mut Wizard, sr: f32) {
        let Some(heard) = self.engine.lock().stop_listen() else {
            w.step = Step::Intro;
            return;
        };
        w.result = Arc::default();
        let result = w.result.clone();
        std::thread::spawn(move || {
            let analysis = analyze(&heard.inputs, sr);
            *result.lock() = Some(analysis);
        });
        w.step = Step::Analyzing;
    }

    pub(super) fn wizard_window(&mut self, ctx: &egui::Context, snap: &Snapshot) {
        let Some(mut w) = self.wizard.take() else { return };
        match w.step {
            Step::Listening => match snap.listen {
                Some((got, want)) if got >= want => self.wizard_analyze(&mut w, snap.sr),
                Some(_) => {}
                None => w.step = Step::Intro,
            },
            Step::Analyzing => {
                let done = w.result.lock().take();
                if let Some(a) = done {
                    w.bpm = a.tempo.map_or(0.0, |t| t.bpm.round());
                    w.use_tempo = a.tempo.is_some();
                    w.use_key = a.key.is_some();
                    w.alt_key = false;
                    w.step = Step::Done(a);
                }
            }
            _ => {}
        }

        let mut open = true;
        let mut close = false;
        egui::Window::new(tr("🔍 Detect song", "🔍 Song erkennen"))
            .id(egui::Id::new("wizard"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.set_width(460.0);
                match &w.step {
                    Step::Intro => self.wizard_intro(ui, &mut w, snap),
                    Step::Listening => self.wizard_listening(ui, &mut w, snap, &mut close),
                    Step::Analyzing => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Working it out…", "Wird ausgewertet…"));
                        });
                    }
                    Step::Done(_) => self.wizard_result(ui, &mut w, snap, &mut close),
                }
            });
        if open && !close {
            self.wizard = Some(w);
        } else {
            self.engine.lock().stop_listen();
        }
    }

    fn wizard_intro(&mut self, ui: &mut egui::Ui, w: &mut Wizard, snap: &Snapshot) {
        ui.label(trf!(
            "Play and sing a part of your song for {} seconds – ideally guitar and vocals together, the way you would perform it.",
            "Spiel und sing {} Sekunden lang ein Stück aus deinem Song – am besten Gitarre und Gesang zusammen, so wie du ihn spielen würdest.",
            LISTEN_SECS as i32
        ));
        ui.add_space(4.0);
        ui.label(tr(
            "The app only listens, nothing is recorded. It then tells you:\n• the tempo (and whether it sounds like 4/4 or 3/4 time)\n• the key, for Autotune\n• your highest and lowest note\n• whether voice and guitar are in tune\n• whether the input levels are right",
            "Die App hört nur zu, es wird nichts aufgenommen. Danach erfährst du:\n• das Tempo (und ob es nach 4/4- oder 3/4-Takt klingt)\n• die Tonart, für Autotune\n• deinen höchsten und tiefsten Ton\n• ob Stimme und Gitarre sauber gestimmt sind\n• ob die Eingangspegel passen",
        ));
        ui.add_space(8.0);
        let running = self.status().running;
        if !running {
            ui.colored_label(pal().amber, tr("No audio device is running (see ⚙ Audio).", "Es läuft kein Audiogerät (siehe ⚙ Audio)."));
        }
        if ui.add_enabled(running, egui::Button::new(RichText::new(tr("🎤  Start listening", "🎤  Los, zuhören")).size(16.0))).clicked()
        {
            // also ends a running recording properly
            stop_and_finish(&self.engine);
            self.engine.lock().start_listen(LISTEN_SECS);
            w.step = Step::Listening;
        }
        let _ = snap;
    }

    fn wizard_listening(&mut self, ui: &mut egui::Ui, w: &mut Wizard, snap: &Snapshot, close: &mut bool) {
        let (got, want) = snap.listen.unwrap_or((0.0, LISTEN_SECS));
        ui.label(RichText::new(tr("Listening – play and sing now!", "Ich höre zu – jetzt spielen und singen!")).font(semibold(16.0)));
        ui.add(egui::ProgressBar::new(got / want).text(trf!("{} s left", "noch {} s", (want - got).ceil() as i32)));
        ui.add_space(4.0);
        for t in snap.tracks.iter().filter(|t| t.params.kind == TrackKind::Audio) {
            ui.horizontal(|ui| {
                meter_h(ui, t.in_meter, 160.0);
                ui.label(RichText::new(&t.params.name).small());
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(got >= MIN_SECS, egui::Button::new(tr("That's enough – show me", "Reicht – jetzt auswerten")))
                .on_disabled_hover_text(trf!("Needs at least {} seconds", "Braucht mindestens {} Sekunden", MIN_SECS as i32))
                .clicked()
            {
                self.wizard_analyze(w, snap.sr);
            }
            if ui.button(tr("Cancel", "Abbrechen")).clicked() {
                *close = true;
            }
        });
    }

    fn wizard_result(&mut self, ui: &mut egui::Ui, w: &mut Wizard, snap: &Snapshot, close: &mut bool) {
        let Step::Done(a) = &w.step else { return };
        let a = a.clone();
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(6.0);
            ui.label(RichText::new(t).font(semibold(15.0)));
        };
        let hint = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).small().weak());
        };
        if a.inputs.iter().all(|r| r.silent()) {
            ui.colored_label(
                pal().amber,
                tr(
                    "I could not hear anything. Check the microphone, the cable and the gain knob on the interface.",
                    "Ich habe nichts gehört. Prüf Mikrofon, Kabel und den Gain-Regler am Interface.",
                ),
            );
        }

        head(ui, "Tempo");
        match a.tempo {
            Some(t) => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.use_tempo, trf!("{} BPM", "{} BPM", w.bpm as i32));
                    if ui
                        .add_enabled(w.bpm / 2.0 >= 40.0, egui::Button::new("½×").small())
                        .on_hover_text(tr("Half as fast", "Halb so schnell"))
                        .clicked()
                    {
                        w.bpm = (w.bpm / 2.0).round();
                    }
                    if ui
                        .add_enabled(w.bpm * 2.0 <= 240.0, egui::Button::new("2×").small())
                        .on_hover_text(tr("Twice as fast", "Doppelt so schnell"))
                        .clicked()
                    {
                        w.bpm *= 2.0;
                    }
                    if t.strength < 0.15 {
                        ui.label(RichText::new(tr("(not sure)", "(unsicher)")).small().color(pal().amber));
                    }
                });
                if t.triple {
                    hint(
                        ui,
                        tr(
                            "This sounds like 3/4 time (a waltz). The grid and the metronome of the app count in 4/4.",
                            "Das klingt nach 3/4-Takt (Walzer). Raster und Metronom der App zählen im 4/4-Takt.",
                        ),
                    );
                } else {
                    hint(ui, tr("Sounds like 4/4 time.", "Klingt nach 4/4-Takt."));
                }
                if snap.tracks.iter().any(|t| !t.clips.is_empty()) {
                    hint(
                        ui,
                        tr(
                            "Recordings you already made stay where they are when the tempo changes.",
                            "Schon gemachte Aufnahmen bleiben beim Tempowechsel an ihrer Stelle liegen.",
                        ),
                    );
                }
            }
            None => hint(
                ui,
                tr(
                    "No steady rhythm found. Strum a clear, even rhythm on the guitar.",
                    "Kein gleichmäßiger Rhythmus gefunden. Schlag auf der Gitarre einen klaren, gleichmäßigen Rhythmus.",
                ),
            ),
        }

        head(ui, tr("Key", "Tonart"));
        match (a.key, a.key_alt) {
            (Some(best), alt) => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.use_key, "");
                    ui.radio_value(&mut w.alt_key, false, key_label(best));
                    if let Some(alt) = alt {
                        ui.radio_value(&mut w.alt_key, true, trf!("or {}", "oder {}", key_label(alt)));
                    }
                    if best.score < 0.5 {
                        ui.label(RichText::new(tr("(not sure)", "(unsicher)")).small().color(pal().amber));
                    }
                });
                hint(
                    ui,
                    tr(
                        "Is set as the key for Autotune on all voice and guitar tracks.",
                        "Wird bei allen Stimm- und Gitarrenspuren als Tonart für Autotune eingestellt.",
                    ),
                );
            }
            _ => hint(ui, tr("Not enough notes to tell the key.", "Zu wenige Töne, um die Tonart zu erkennen.")),
        }

        for r in a.inputs.iter().filter(|r| !r.silent()) {
            head(ui, &Self::input_label(snap, r.input_ch));
            Self::wizard_input(ui, r);
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let tempo = a.tempo.filter(|_| w.use_tempo).map(|_| w.bpm.clamp(40.0, 240.0));
            let key = if w.alt_key { a.key_alt } else { a.key }.filter(|_| w.use_key);
            if ui.add_enabled(tempo.is_some() || key.is_some(), egui::Button::new(tr("✔ Apply", "✔ Übernehmen"))).clicked() {
                let mut done = vec![];
                {
                    let mut e = self.engine.lock();
                    if let Some(bpm) = tempo {
                        e.tr.bpm = bpm;
                        done.push(format!("{} BPM", bpm as i32));
                    }
                    if let Some(k) = key {
                        for t in e.tracks.iter_mut().filter(|t| t.params.kind == TrackKind::Audio) {
                            t.params.fx.autotune.key = k.key;
                            t.params.fx.autotune.scale = if k.minor { 2 } else { 1 };
                        }
                        done.push(key_label(k));
                    }
                }
                self.say(trf!("Applied: {}", "Übernommen: {}", done.join(", ")));
                *close = true;
            }
            if ui.button(tr("↻ Listen again", "↻ Nochmal zuhören")).clicked() {
                w.step = Step::Intro;
            }
            if ui.button(tr("Close", "Schließen")).clicked() {
                *close = true;
            }
        });
    }

    /// Range, tuning and level of one input.
    fn wizard_input(ui: &mut egui::Ui, r: &InputReport) {
        if let Some((lo, hi)) = r.range {
            ui.label(trf!("Notes from {} to {}", "Töne von {} bis {}", note_name(lo), note_name(hi)));
        }
        match r.tuning_cents {
            Some(c) if c.abs() >= 10.0 => {
                let text = if c < 0.0 {
                    trf!(
                        "About {:.0} cents flat on average – tune up a little.",
                        "Im Schnitt etwa {:.0} Cent zu tief – etwas höher stimmen.",
                        -c
                    )
                } else {
                    trf!(
                        "About {:.0} cents sharp on average – tune down a little.",
                        "Im Schnitt etwa {:.0} Cent zu hoch – etwas tiefer stimmen.",
                        c
                    )
                };
                ui.colored_label(pal().amber, text);
            }
            Some(_) => {
                ui.label(tr("In tune ✔", "Sauber gestimmt ✔"));
            }
            None => {}
        }
        let peak_db = 20.0 * (r.peak + 1e-6).log10();
        if r.clipped {
            ui.colored_label(
                pal().red,
                tr("Level: too loud, it distorts – turn the gain down.", "Pegel: zu laut, es verzerrt – Gain am Interface zurückdrehen."),
            );
        } else if r.peak < 0.06 {
            ui.colored_label(
                pal().amber,
                trf!(
                    "Level: very quiet (peak {:.0} dB) – turn the gain up.",
                    "Pegel: sehr leise (Spitze {:.0} dB) – Gain am Interface aufdrehen.",
                    peak_db
                ),
            );
        } else {
            ui.label(trf!("Level fits ✔ (peak {:.0} dB)", "Pegel passt ✔ (Spitze {:.0} dB)", peak_db));
        }
        if r.noise_db > -45.0 && !r.clipped {
            ui.colored_label(
                pal().amber,
                trf!(
                    "A lot of background noise ({:.0} dB) – get closer to the microphone or find a quieter room.",
                    "Viel Grundrauschen ({:.0} dB) – näher ans Mikrofon gehen oder einen ruhigeren Raum suchen.",
                    r.noise_db
                ),
            );
        }
    }
}
