//! Project file actions: new, open, save, export.

use super::{default_tracks, App};
use crate::engine::{stop_and_finish, NUM_PADS};
use crate::i18n::tr;
use crate::{project, trf};

impl App {
    pub(super) fn new_project(&mut self) {
        stop_and_finish(&self.engine);
        let mut e = self.engine.lock();
        e.tracks.clear();
        e.mastering = Default::default();
        for i in 0..NUM_PADS {
            e.pad_clear(i);
        }
        e.tr.pos = 0;
        default_tracks(&mut e);
        drop(e);
        self.path = None;
        self.sel_clip = None;
        self.scroll = 0.0;
    }

    pub(super) fn save(&mut self, save_as: bool) {
        if save_as || self.path.is_none() {
            let p = rfd::FileDialog::new()
                .set_title(tr("Save project", "Projekt speichern"))
                .add_filter(tr("GaragaBand project", "GaragaBand-Projekt"), &["gbp"])
                .set_file_name(tr("My Song.gbp", "Mein Song.gbp"))
                .save_file();
            match p {
                Some(p) => self.path = Some(p),
                None => return,
            }
        }
        let path = self.path.clone().unwrap();
        match project::save(&self.engine, &path) {
            Ok(()) => self.say(trf!("Saved: {}", "Gespeichert: {}", path.display())),
            Err(e) => self.say(trf!("Saving failed: {}", "Speichern fehlgeschlagen: {}", e)),
        }
    }

    pub(super) fn open(&mut self) {
        let Some(p) = rfd::FileDialog::new()
            .set_title(tr("Open project", "Projekt öffnen"))
            .add_filter(tr("GaragaBand project", "GaragaBand-Projekt"), &["gbp"])
            .pick_file()
        else {
            return;
        };
        stop_and_finish(&self.engine);
        match project::load(&self.engine, &p) {
            Ok(()) => {
                self.path = Some(p);
                self.sel_clip = None;
                self.scroll = 0.0;
                self.say(tr("Project loaded", "Projekt geladen"));
            }
            Err(e) => self.say(trf!("Opening failed: {}", "Öffnen fehlgeschlagen: {}", e)),
        }
    }

    pub(super) fn export(&mut self, mp3: bool) {
        let (filter, ext) = if mp3 { (tr("MP3 audio", "MP3-Audio"), "mp3") } else { (tr("WAV audio", "WAV-Audio"), "wav") };
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string());
        let name = name.unwrap_or_else(|| tr("My Song", "Mein Song").to_string());
        let Some(mut p) = rfd::FileDialog::new()
            .set_title(tr("Export song as audio file", "Song als Audiodatei exportieren"))
            .add_filter(filter, &[ext])
            .set_file_name(format!("{name}.{ext}"))
            .save_file()
        else {
            return;
        };
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
            p.set_extension(ext);
        }
        stop_and_finish(&self.engine);
        self.say(tr("Exporting… one moment", "Exportiere… einen Moment"));
        let (eng, res) = (self.engine.clone(), self.export_result.clone());
        std::thread::spawn(move || {
            let msg = match project::export(&eng, &p) {
                Ok(Some(lufs)) if lufs < -18.0 => trf!(
                    "Export finished: {} ({:.0} LUFS – quite quiet, try ✨ Auto-mastering on the master track)",
                    "Fertig exportiert: {} ({:.0} LUFS – recht leise, probier ✨ Auto-Mastering in der Master-Spur)",
                    p.display(),
                    lufs
                ),
                Ok(Some(lufs)) => trf!("Export finished: {} ({:.0} LUFS)", "Fertig exportiert: {} ({:.0} LUFS)", p.display(), lufs),
                Ok(None) => trf!("Export finished: {}", "Fertig exportiert: {}", p.display()),
                Err(e) => trf!("Export failed: {}", "Export fehlgeschlagen: {}", e),
            };
            *res.lock() = Some(msg);
        });
    }
}
