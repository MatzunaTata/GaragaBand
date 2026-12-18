//! Listening to the live inputs for the song wizard, without recording a take.

use super::{input_sample, Engine, TrackKind};

/// A capture of the device inputs that the audio tracks use.
pub struct Listen {
    /// Samples per input, keyed by `TrackParams::input_ch`.
    pub inputs: Vec<(u8, Vec<f32>)>,
    /// Number of frames to capture.
    len: usize,
}

impl Listen {
    fn frames(&self) -> usize {
        self.inputs.first().map_or(0, |(_, d)| d.len())
    }
}

impl Engine {
    /// Starts capturing `seconds` of every input an audio track listens to.
    pub fn start_listen(&mut self, seconds: f32) {
        let len = (self.sr * seconds) as usize;
        let mut chans: Vec<u8> = self.tracks.iter().filter(|t| t.params.kind == TrackKind::Audio).map(|t| t.params.input_ch).collect();
        chans.sort_unstable();
        chans.dedup();
        if chans.is_empty() {
            chans.push(0);
        }
        self.listen = Some(Listen { inputs: chans.into_iter().map(|c| (c, Vec::with_capacity(len))).collect(), len });
    }

    /// Ends the capture and hands over what was heard so far.
    pub fn stop_listen(&mut self) -> Option<Listen> {
        self.listen.take()
    }

    /// Seconds captured so far and seconds wanted, while a capture is running.
    pub fn listen_progress(&self) -> Option<(f32, f32)> {
        self.listen.as_ref().map(|l| (l.frames() as f32 / self.sr, l.len as f32 / self.sr))
    }

    /// Appends one block of device input to the running capture.
    pub(super) fn listen_block(&mut self, input: &[f32]) {
        let Some(l) = self.listen.as_mut() else { return };
        let room = l.len - l.frames();
        // the buffers were sized up front, so this never allocates
        for frame in input.chunks_exact(self.in_channels.max(1)).take(room) {
            for (ch, data) in l.inputs.iter_mut() {
                data.push(input_sample(*ch, frame));
            }
        }
    }
}
