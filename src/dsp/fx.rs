//! Effects: equalizer, compressor, overdrive, chorus, echo, reverb.

use super::autotune::{Autotune, AutotuneParams};
use crate::i18n::Text;
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

pub const REVERB_NAMES: [Text; 4] = [
    Text::new("Ambience (very close)", "Ambience (ganz nah)"),
    Text::new("Room", "Raum"),
    Text::new("Hall", "Halle"),
    Text::new("Plate (studio)", "Platte (Studio)"),
];

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct FxParams {
    pub autotune: AutotuneParams,
    pub eq_on: bool,
    pub lowcut: f32,
    pub bass: f32,
    pub mid: f32,
    /// Peak around 3.5 kHz: clarity of voices and the attack of strings.
    pub presence: f32,
    pub treble: f32,
    pub comp_on: bool,
    pub comp: f32,
    pub drive_on: bool,
    pub drive: f32,
    pub chorus_on: bool,
    pub chorus: f32,
    pub delay_on: bool,
    pub delay_time: f32,
    pub delay_fb: f32,
    pub delay_mix: f32,
    pub reverb_on: bool,
    pub reverb_kind: u8,
    pub reverb_mix: f32,
    pub reverb_size: f32,
}

impl Default for FxParams {
    fn default() -> Self {
        Self {
            autotune: AutotuneParams::default(),
            eq_on: false,
            lowcut: 20.0,
            bass: 0.0,
            mid: 0.0,
            presence: 0.0,
            treble: 0.0,
            comp_on: false,
            comp: 0.4,
            drive_on: false,
            drive: 0.4,
            chorus_on: false,
            chorus: 0.5,
            delay_on: false,
            delay_time: 350.0,
            delay_fb: 0.35,
            delay_mix: 0.25,
            reverb_on: false,
            reverb_kind: 2,
            reverb_mix: 0.25,
            reverb_size: 0.5,
        }
    }
}

// ------------------------------------------------------------------ Biquad

/// Second-order IIR filter (RBJ cookbook coefficients, transposed direct form II).
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
    pub(crate) fn set(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }
    pub fn highpass(&mut self, sr: f32, f: f32, q: f32) {
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al);
    }
    pub fn lowpass(&mut self, sr: f32, f: f32, q: f32) {
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al);
    }
    pub fn bandpass(&mut self, sr: f32, f: f32, q: f32) {
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set(al, 0.0, -al, 1.0 + al, -2.0 * c, 1.0 - al);
    }
    pub fn peak(&mut self, sr: f32, f: f32, q: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a);
    }
    pub fn lowshelf(&mut self, sr: f32, f: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / 2.0 * 2f32.sqrt();
        let sq = 2.0 * a.sqrt() * al;
        self.set(
            a * ((a + 1.0) - (a - 1.0) * c + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - sq),
            (a + 1.0) + (a - 1.0) * c + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - sq,
        );
    }
    pub fn highshelf(&mut self, sr: f32, f: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / sr).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / 2.0 * 2f32.sqrt();
        let sq = 2.0 * a.sqrt() * al;
        self.set(
            a * ((a + 1.0) + (a - 1.0) * c + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - sq),
            (a + 1.0) - (a - 1.0) * c + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - sq,
        );
    }
}

// ------------------------------------------------------------------ Reverb
//
// Feedback delay network. The send is band-limited (steeply above a few kHz,
// so sibilants and pick noise do not hiss in the tail) and smeared by a short
// all-pass diffuser, then circulates through 16 delay lines that are mixed
// with a Hadamard matrix on every pass. That matrix spreads each line evenly
// over all the others, so the echo density builds up within a few passes and
// no single delay rings out as a comb filter (the "metallic" sound). The
// total delay length is large enough for a smooth, dense tail even at long
// reverb times, the highs decay faster than the lows as in a real room, and
// slightly modulated delay lengths blur the remaining resonances.

const FDN: usize = 16;
/// Delay line lengths in samples at 44.1 kHz: primes, roughly evenly spaced on a log scale.
const FDN_TUNING: [usize; FDN] = [887, 953, 1031, 1109, 1193, 1283, 1381, 1487, 1601, 1723, 1861, 1999, 2153, 2311, 2503, 2687];
const DIFF_TUNING: [usize; 4] = [211, 157, 557, 409];
/// Largest size factor applied to `FDN_TUNING` (see `Reverb::configure`).
const MAX_SCALE: f32 = 1.25;
/// Delay modulation: depth in samples at 44.1 kHz and the two rates in Hz.
/// Enough to blur the ringing of single delay lines (about one cent of pitch
/// wobble), small enough that sustained notes do not audibly waver.
const MOD_DEPTH: f32 = 6.0;
const MOD_RATES: [f32; 2] = [0.43, 0.71];
const MOD_STEP: usize = 16;
/// Base reverb time in seconds per room type (the size knob scales it by 0.5 to 2.1).
const RT60: [f32; 4] = [0.3, 0.7, 2.0, 1.4];
/// Reverb time of the highest frequencies relative to `RT60`.
const HF_RATIO: [f32; 4] = [0.3, 0.3, 0.22, 0.35];
/// Upper corner of the reverb send per room type in Hz.
const SEND_LP: [f32; 4] = [6500.0, 6000.0, 5000.0, 6500.0];

/// In-place fast Walsh-Hadamard transform, scaled to be orthonormal.
#[inline]
fn hadamard(v: &mut [f32; FDN]) {
    let mut h = 1;
    while h < FDN {
        let mut i = 0;
        while i < FDN {
            for j in i..i + h {
                let (a, b) = (v[j], v[j + h]);
                v[j] = a + b;
                v[j + h] = a - b;
            }
            i += h * 2;
        }
        h *= 2;
    }
    let norm = 1.0 / (FDN as f32).sqrt();
    for x in v.iter_mut() {
        *x *= norm;
    }
}

/// Delay line with a fractional (linearly interpolated) read position.
struct Delay {
    buf: Vec<f32>,
    mask: usize,
    idx: usize,
}

impl Delay {
    fn new(max: usize) -> Self {
        let n = (max + 4).next_power_of_two();
        Self { buf: vec![0.0; n], mask: n - 1, idx: 0 }
    }
    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let pos = (self.idx + self.buf.len()) as f32 - delay;
        let i0 = pos as usize;
        let fr = pos - i0 as f32;
        let a = self.buf[i0 & self.mask];
        let b = self.buf[(i0 + 1) & self.mask];
        a + (b - a) * fr
    }
    #[inline]
    fn write(&mut self, x: f32) {
        self.buf[self.idx] = x;
        self.idx = (self.idx + 1) & self.mask;
    }
}

/// Schroeder all-pass used to diffuse the reverb send.
struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        // a little denser than the classic 0.6, so the onset is smooth instead of grainy
        const G: f32 = 0.7;
        let b = self.buf[self.idx];
        let v = x + G * b;
        self.buf[self.idx] = v;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        b - G * v
    }
}

pub struct Reverb {
    sr: f32,
    pre: Vec<f32>,
    pre_len: usize,
    pre_idx: usize,
    in_hp: Biquad,
    in_lp: [Biquad; 2],
    diff: Vec<Allpass>,
    lines: Vec<Delay>,
    len: [f32; FDN],
    gain: [f32; FDN],
    lp: [f32; FDN],
    /// Per-line high-frequency damping coefficient.
    damp: [f32; FDN],
    /// Per-line modulation phase offsets as (cos, sin).
    mod_rot: [(f32, f32); FDN],
    mod_ph: [f32; 2],
    /// Modulated read positions of the delay lines, updated every `MOD_STEP`
    /// samples (the LFOs move far too slowly to need more).
    mod_pos: [f32; FDN],
    mod_tick: usize,
    norm: f32,
    kind: u8,
    size: f32,
}

impl Reverb {
    pub fn new(sr: f32) -> Self {
        let k = sr / 44100.0;
        let max_line = |l: usize| (l as f32 * k * MAX_SCALE + MOD_DEPTH * k) as usize + 4;
        let mut in_hp = Biquad::default();
        in_hp.highpass(sr, 150.0, 0.707);
        let mut mod_rot = [(0.0, 0.0); FDN];
        for (i, m) in mod_rot.iter_mut().enumerate() {
            // neighbouring lines use different LFOs, so spread the phases per LFO
            let a = (i / 2) as f32 * 4.0 * PI / FDN as f32;
            *m = (a.cos(), a.sin());
        }
        let mut r = Self {
            sr,
            pre: vec![0.0; (sr * 0.05) as usize + 2],
            pre_len: 1,
            pre_idx: 0,
            in_hp,
            in_lp: [Biquad::default(); 2],
            diff: DIFF_TUNING.iter().map(|&l| Allpass::new((l as f32 * k) as usize)).collect(),
            lines: FDN_TUNING.iter().map(|&l| Delay::new(max_line(l))).collect(),
            len: [0.0; FDN],
            gain: [0.0; FDN],
            lp: [0.0; FDN],
            mod_rot,
            mod_ph: [0.0; 2],
            mod_pos: [0.0; FDN],
            mod_tick: 0,
            damp: [0.0; FDN],
            norm: 1.0,
            kind: 255,
            size: -1.0,
        };
        r.configure(2, 0.5);
        r
    }

    fn configure(&mut self, kind: u8, size: f32) {
        let kind = kind.min(3);
        let ki = kind as usize;
        // room dimensions: shorter delay lines for the smaller spaces
        let scale = [0.35, 0.55, MAX_SCALE, 0.8][ki];
        let rt60 = RT60[ki] * (0.5 + 1.6 * size.clamp(0.0, 1.0));
        let k = self.sr / 44100.0;
        for (i, &tuning) in FDN_TUNING.iter().enumerate() {
            self.len[i] = tuning as f32 * k * scale;
            self.gain[i] = 10f32.powf(-3.0 * self.len[i] / (self.sr * rt60));
            // Highs die away faster than the rest, as in a real room. The
            // damping is derived from the line length so that the tone of
            // the tail does not depend on the room size.
            let hf = 10f32.powf(-3.0 * self.len[i] / (self.sr * rt60 * HF_RATIO[ki]));
            let q = hf / self.gain[i];
            self.damp[i] = (1.0 - q) / (1.0 + q);
        }
        // two stages in Butterworth alignment: a soft 24 dB/octave roll-off
        self.in_lp[0].lowpass(self.sr, SEND_LP[ki], 0.541);
        self.in_lp[1].lowpass(self.sr, SEND_LP[ki], 1.307);
        self.pre_len = ((self.sr * [0.004, 0.010, 0.025, 0.012][ki]) as usize).max(1);
        // keeps the loudness of the tail roughly independent of its length
        // (the 0.7 makes up for the 16 output taps)
        self.norm = 0.7 * (scale / rt60).sqrt();
        if kind != self.kind {
            for l in self.lines.iter_mut() {
                l.buf.fill(0.0);
            }
            for a in self.diff.iter_mut() {
                a.buf.fill(0.0);
            }
            self.lp = [0.0; FDN];
            self.pre.fill(0.0);
            self.pre_idx = 0;
        }
        self.kind = kind;
        self.size = size;
    }

    /// Adds the wet reverb signal to l/r.
    // The delay lines and their per-line state are indexed in lockstep.
    #[allow(clippy::needless_range_loop)]
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], kind: u8, size: f32, mix: f32) {
        if kind != self.kind || (size - self.size).abs() > 1e-4 {
            self.configure(kind, size);
        }
        let wet = mix * self.norm;
        let depth = MOD_DEPTH * self.sr / 44100.0;
        let inc = [2.0 * PI * MOD_RATES[0] / self.sr, 2.0 * PI * MOD_RATES[1] / self.sr];
        for i in 0..l.len() {
            let x = self.in_hp.process((l[i] + r[i]) * 0.5);
            let x = self.in_lp[0].process(x);
            let x = self.in_lp[1].process(x);
            let mut d = self.pre[self.pre_idx];
            self.pre[self.pre_idx] = x;
            self.pre_idx += 1;
            if self.pre_idx >= self.pre_len {
                self.pre_idx = 0;
            }
            for a in self.diff.iter_mut() {
                d = a.process(d);
            }
            // the tiny offset keeps the decaying tail out of the (slow) denormal range
            d += 1e-18;

            if self.mod_tick == 0 {
                let mut lfo = [(0.0f32, 0.0f32); 2];
                for k in 0..2 {
                    lfo[k] = self.mod_ph[k].sin_cos();
                    self.mod_ph[k] += inc[k] * MOD_STEP as f32;
                    if self.mod_ph[k] > 2.0 * PI {
                        self.mod_ph[k] -= 2.0 * PI;
                    }
                }
                for j in 0..FDN {
                    let (ms, mc) = lfo[j & 1];
                    let (rc, rs) = self.mod_rot[j];
                    self.mod_pos[j] = self.len[j] + depth * (ms * rc + mc * rs);
                }
            }
            self.mod_tick = (self.mod_tick + 1) % MOD_STEP;
            let mut o = [0.0f32; FDN];
            for j in 0..FDN {
                let v = self.lines[j].read(self.mod_pos[j]);
                self.lp[j] = v + (self.lp[j] - v) * self.damp[j];
                o[j] = self.lp[j] * self.gain[j];
            }
            let (mut wl, mut wr) = (0.0, 0.0);
            for j in (0..FDN).step_by(4) {
                wl += o[j] - o[j + 2];
                wr += o[j + 1] - o[j + 3];
            }
            hadamard(&mut o);
            for j in 0..FDN {
                let inj = if j & 1 == 0 { d } else { -d };
                self.lines[j].write(inj + o[j]);
            }
            l[i] += wl * wet;
            r[i] += wr * wet;
        }
    }
}

// ------------------------------------------------------------------ Chain

pub struct FxChain {
    sr: f32,
    pub autotune: Autotune,
    hp: Biquad,
    ls: Biquad,
    pk: Biquad,
    pr: Biquad,
    hs: Biquad,
    eq_key: (f32, f32, f32, f32, f32),
    comp_env: f32,
    /// Current gain reduction in dB.
    comp_red: f32,
    dr_hp: Biquad,
    dr_lp: Biquad,
    ch_buf: Vec<f32>,
    ch_idx: usize,
    ch_ph: f32,
    dl_buf: Vec<f32>,
    dl_idx: usize,
    dl_lp: f32,
    dl_time: f32,
    reverb: Reverb,
}

impl FxChain {
    pub fn new(sr: f32) -> Self {
        let mut dr_hp = Biquad::default();
        dr_hp.highpass(sr, 90.0, 0.7);
        let mut dr_lp = Biquad::default();
        dr_lp.lowpass(sr, 5200.0, 0.7);
        Self {
            sr,
            autotune: Autotune::new(sr),
            hp: Biquad::default(),
            ls: Biquad::default(),
            pk: Biquad::default(),
            pr: Biquad::default(),
            hs: Biquad::default(),
            eq_key: (-1.0, 0.0, 0.0, 0.0, 0.0),
            comp_env: 0.0,
            comp_red: 0.0,
            dr_hp,
            dr_lp,
            ch_buf: vec![0.0; 8192],
            ch_idx: 0,
            ch_ph: 0.0,
            dl_buf: vec![0.0; (sr * 2.0) as usize + 4],
            dl_idx: 0,
            dl_lp: 0.0,
            dl_time: 350.0,
            reverb: Reverb::new(sr),
        }
    }

    /// Mono in, stereo out (l/r are overwritten).
    pub fn process(&mut self, mono: &mut [f32], l: &mut [f32], r: &mut [f32], p: &FxParams, audio: bool) {
        let n = mono.len();
        let sr = self.sr;
        if audio && p.autotune.on {
            self.autotune.process(mono, &p.autotune);
        } else {
            self.autotune.disp_midi = 0.0;
        }
        if p.eq_on {
            let key = (p.lowcut, p.bass, p.mid, p.presence, p.treble);
            if key != self.eq_key {
                self.eq_key = key;
                self.hp.highpass(sr, p.lowcut.clamp(20.0, 400.0), 0.707);
                self.ls.lowshelf(sr, 150.0, p.bass);
                self.pk.peak(sr, 1200.0, 0.8, p.mid);
                self.pr.peak(sr, 3500.0, 0.9, p.presence);
                self.hs.highshelf(sr, 6000.0, p.treble);
            }
            for x in mono.iter_mut() {
                let y = self.pk.process(self.ls.process(self.hp.process(*x)));
                *x = self.hs.process(self.pr.process(y));
            }
        }
        // compressor: a single knob drives threshold, ratio and make-up gain
        if p.comp_on {
            let amt = p.comp.clamp(0.0, 1.0);
            let thr = -10.0 - 16.0 * amt;
            let slope = 1.0 - 1.0 / (1.5 + 2.5 * amt);
            const KNEE: f32 = 10.0;
            let makeup = 10f32.powf(-thr * slope * 0.4 / 20.0);
            let hold = (-1.0 / (sr * 0.012)).exp();
            let att = 1.0 - (-1.0 / (sr * 0.008)).exp();
            let rel = 1.0 - (-1.0 / (sr * 0.18)).exp();
            for x in mono.iter_mut() {
                // The peak follower bridges single cycles, so the gain follows
                // the loudness of the phrase instead of the waveform itself.
                self.comp_env = x.abs().max(self.comp_env * hold);
                let over = 20.0 * (self.comp_env + 1e-6).log10() - thr;
                // soft knee: the compression sets in gradually around the threshold
                let want = if over <= -KNEE / 2.0 {
                    0.0
                } else if over >= KNEE / 2.0 {
                    over * slope
                } else {
                    slope * (over + KNEE / 2.0).powi(2) / (2.0 * KNEE)
                };
                let c = if want > self.comp_red { att } else { rel };
                self.comp_red += (want - self.comp_red) * c;
                *x *= 10f32.powf(-self.comp_red / 20.0) * makeup;
            }
        }
        // overdrive: band-limited, slightly asymmetric tanh waveshaper
        if p.drive_on {
            let d = p.drive.clamp(0.0, 1.0);
            let g = 1.0 + d * d * 40.0;
            let lvl = (1.0 + 0.5 * d) / g.sqrt();
            for x in mono.iter_mut() {
                let v = self.dr_hp.process(*x) * g;
                let y = (v + 0.15 * v * v.abs().min(1.0)).tanh();
                *x = self.dr_lp.process(y) * lvl;
            }
        }
        // stereo from here on
        if p.chorus_on {
            let amt = p.chorus.clamp(0.0, 1.0);
            // 16 to 24 ms: below about 10 ms the sweep turns into a flanger
            let base = 0.020 * sr;
            let depth = 0.0035 * sr * (0.4 + 0.6 * amt);
            let inc = 0.7 / sr;
            let mix = 0.5 * amt + 0.2;
            for i in 0..n {
                let x = mono[i];
                self.ch_buf[self.ch_idx] = x;
                let tap = |ph: f32, buf: &Vec<f32>, idx: usize| {
                    let d = base + depth * (2.0 * PI * ph).sin();
                    let pos = idx as f32 + 8192.0 - d;
                    let i0 = pos as usize;
                    let fr = pos - i0 as f32;
                    let a = buf[i0 & 8191];
                    let b = buf[(i0 + 1) & 8191];
                    a + (b - a) * fr
                };
                let wl = tap(self.ch_ph, &self.ch_buf, self.ch_idx);
                let wr = tap(self.ch_ph + 0.25, &self.ch_buf, self.ch_idx);
                l[i] = x * (1.0 - mix * 0.5) + wl * mix;
                r[i] = x * (1.0 - mix * 0.5) + wr * mix;
                self.ch_idx = (self.ch_idx + 1) & 8191;
                self.ch_ph += inc;
                if self.ch_ph >= 1.0 {
                    self.ch_ph -= 1.0;
                }
            }
        } else {
            l[..n].copy_from_slice(mono);
            r[..n].copy_from_slice(mono);
        }
        if p.delay_on {
            let len = self.dl_buf.len();
            let fb = p.delay_fb.clamp(0.0, 0.85);
            let mix = p.delay_mix.clamp(0.0, 1.0);
            for i in 0..n {
                // glide the delay time so that turning the knob does not click
                self.dl_time += (p.delay_time - self.dl_time) * 0.0005;
                let d = (self.dl_time.clamp(20.0, 1500.0) * 0.001 * sr) as usize;
                let rd = (self.dl_idx + len - d.min(len - 2)) % len;
                let y = self.dl_buf[rd];
                self.dl_lp += (y - self.dl_lp) * 0.45;
                self.dl_buf[self.dl_idx] = (l[i] + r[i]) * 0.5 + self.dl_lp * fb;
                self.dl_idx = (self.dl_idx + 1) % len;
                l[i] += y * mix;
                r[i] += y * mix;
            }
        }
        if p.reverb_on {
            self.reverb.process(&mut l[..n], &mut r[..n], p.reverb_kind, p.reverb_size, p.reverb_mix);
        }
    }
}

// ------------------------------------------------------------------ Presets

pub struct FxPreset {
    pub name: Text,
    /// Only offered on audio tracks (voice/guitar).
    pub audio: bool,
    pub make: fn() -> FxParams,
}

fn base() -> FxParams {
    FxParams::default()
}

pub const PRESETS: &[FxPreset] = &[
    FxPreset { name: Text::new("No effects (dry)", "Ohne Effekte (trocken)"), audio: false, make: base },
    FxPreset {
        name: Text::new("Voice: natural", "Stimme: natürlich"),
        audio: true,
        // tuned on a real take: less boom around 200 Hz, clarity back at 2-5 kHz
        make: || FxParams {
            eq_on: true,
            lowcut: 110.0,
            bass: -3.0,
            mid: -1.0,
            presence: 6.0,
            treble: 3.0,
            comp_on: true,
            comp: 0.5,
            reverb_on: true,
            reverb_kind: 2,
            reverb_mix: 0.08,
            reverb_size: 0.3,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Voice: pop with Autotune", "Stimme: Pop mit Autotune"),
        audio: true,
        make: || FxParams {
            autotune: AutotuneParams { on: true, natural: 0.65, ..Default::default() },
            eq_on: true,
            lowcut: 100.0,
            mid: -1.0,
            presence: 4.0,
            treble: 2.5,
            comp_on: true,
            comp: 0.6,
            delay_on: true,
            delay_time: 320.0,
            delay_fb: 0.25,
            delay_mix: 0.1,
            reverb_on: true,
            reverb_kind: 3,
            reverb_mix: 0.14,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Voice: big hall", "Stimme: große Halle"),
        audio: true,
        make: || FxParams {
            eq_on: true,
            lowcut: 100.0,
            presence: 4.0,
            treble: 1.5,
            comp_on: true,
            comp: 0.45,
            reverb_on: true,
            reverb_kind: 2,
            reverb_mix: 0.3,
            reverb_size: 0.7,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Voice: robot (hard Autotune)", "Stimme: Roboter (hartes Autotune)"),
        audio: true,
        make: || FxParams {
            autotune: AutotuneParams { on: true, natural: 0.0, ..Default::default() },
            eq_on: true,
            lowcut: 100.0,
            presence: 3.0,
            treble: 3.0,
            comp_on: true,
            comp: 0.7,
            reverb_on: true,
            reverb_kind: 3,
            reverb_mix: 0.12,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Guitar: clean", "Gitarre: clean"),
        audio: true,
        // tuned on a real take: the body boom around 150 Hz tamed, more string detail
        make: || FxParams {
            eq_on: true,
            lowcut: 120.0,
            bass: -6.0,
            mid: 1.5,
            presence: 4.0,
            treble: 3.0,
            comp_on: true,
            comp: 0.4,
            reverb_on: true,
            reverb_kind: 2,
            reverb_mix: 0.08,
            reverb_size: 0.3,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Guitar: crunch", "Gitarre: Crunch"),
        audio: true,
        make: || FxParams {
            eq_on: true,
            lowcut: 80.0,
            mid: 2.0,
            drive_on: true,
            drive: 0.45,
            reverb_on: true,
            reverb_kind: 0,
            reverb_mix: 0.12,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("Guitar: rock solo", "Gitarre: Rock-Solo"),
        audio: true,
        make: || FxParams {
            eq_on: true,
            lowcut: 90.0,
            mid: 3.0,
            drive_on: true,
            drive: 0.8,
            delay_on: true,
            delay_time: 380.0,
            delay_fb: 0.35,
            delay_mix: 0.2,
            reverb_on: true,
            reverb_kind: 2,
            reverb_mix: 0.1,
            ..base()
        },
    },
    FxPreset {
        name: Text::new("A little room", "Etwas Raum"),
        audio: false,
        make: || FxParams { reverb_on: true, reverb_kind: 0, reverb_mix: 0.3, ..base() },
    },
    FxPreset {
        name: Text::new("Lots of reverb", "Viel Hall"),
        audio: false,
        make: || FxParams { reverb_on: true, reverb_kind: 2, reverb_mix: 0.4, reverb_size: 0.7, ..base() },
    },
    FxPreset {
        name: Text::new("Echo + reverb", "Echo + Hall"),
        audio: false,
        make: || FxParams { delay_on: true, delay_mix: 0.3, reverb_on: true, reverb_kind: 2, reverb_mix: 0.25, ..base() },
    },
    FxPreset {
        name: Text::new("Wide and soft (chorus)", "Breit und weich (Chorus)"),
        audio: false,
        make: || FxParams { chorus_on: true, chorus: 0.6, reverb_on: true, reverb_kind: 1, reverb_mix: 0.25, ..base() },
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<f32> {
        let mut seed = 1u32;
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                ((seed >> 8) as f32 / 8388608.0 - 1.0) * 0.2
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn reverb_level_is_similar_for_all_rooms() {
        let sr = 48000.0;
        for kind in 0..4u8 {
            for size in [0.0, 0.5, 1.0] {
                let mut rv = Reverb::new(sr);
                let n = 48000 * 6;
                let dry = noise(n);
                let (mut l, mut r) = (dry.clone(), dry.clone());
                rv.process(&mut l, &mut r, kind, size, 0.25);
                let wet: Vec<f32> = l[n / 2..].iter().zip(&dry[n / 2..]).map(|(a, b)| a - b).collect();
                let ratio = rms(&wet) / rms(&dry[n / 2..]);
                println!("kind {kind} size {size}: wet/dry {ratio:.3}");
                assert!(ratio > 0.12 && ratio < 0.4, "kind {kind} size {size}: wet/dry {ratio}");
            }
        }
    }

    #[test]
    fn reverb_tail_decays() {
        let sr = 48000.0;
        for kind in 0..4u8 {
            let mut rv = Reverb::new(sr);
            let rt60 = RT60[kind as usize] * 2.1;
            let n = (sr * rt60 * 2.0) as usize;
            let mut l = vec![0.0f32; n];
            l[..480].copy_from_slice(&noise(480));
            let mut r = l.clone();
            rv.process(&mut l, &mut r, kind, 1.0, 0.5);
            assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() < 2.0));
            let w = (sr * 0.05) as usize;
            let at = |t: f32| rms(&l[(sr * t) as usize..(sr * t) as usize + w]);
            let early = at(0.06);
            let half = 20.0 * (at(rt60 * 0.5) / early).log10();
            let late = 20.0 * (at(rt60 * 1.5) / early).log10();
            println!("kind {kind}: {half:.1} dB at rt60/2, {late:.1} dB at 1.5 rt60");
            assert!(half > -50.0 && half < -12.0, "kind {kind}: {half} dB at rt60/2");
            assert!(late < -60.0, "kind {kind}: {late} dB at 1.5 rt60");
        }
    }

    /// The tail should be warm: little energy above a few kHz compared with the dry signal.
    #[test]
    fn reverb_tail_is_soft() {
        let sr = 48000.0;
        // high-pass by first difference: ~ +6 dB/octave, so its level measures brightness
        let bright = |x: &[f32]| rms(&x.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()) / rms(x);
        let dry = noise(48000 * 3);
        let mut worst = 0.0f32;
        for kind in 0..4u8 {
            let mut rv = Reverb::new(sr);
            let (mut l, mut r) = (dry.clone(), dry.clone());
            rv.process(&mut l, &mut r, kind, 0.6, 0.3);
            let wet: Vec<f32> = l.iter().zip(&dry).map(|(a, b)| a - b).skip(48000).collect();
            let ratio = bright(&wet) / bright(&dry);
            println!("kind {kind}: tail brightness {ratio:.3}");
            worst = worst.max(ratio);
        }
        // before the send was softened this was 0.40 to 0.53
        assert!(worst < 0.35, "tail too bright ({worst})");
    }

    #[test]
    fn compressor_evens_out_levels() {
        let sr = 48000.0;
        let p = FxParams { comp_on: true, comp: 0.5, ..FxParams::default() };
        let level = |amp: f32| {
            let mut fx = FxChain::new(sr);
            let mut out = vec![];
            let sig: Vec<f32> = (0..48000).map(|i| (2.0 * PI * 220.0 * i as f32 / sr).sin() * amp).collect();
            for ch in sig.chunks(64) {
                let mut mono = ch.to_vec();
                let (mut l, mut r) = (vec![0.0; ch.len()], vec![0.0; ch.len()]);
                fx.process(&mut mono, &mut l, &mut r, &p, true);
                out.extend_from_slice(&l);
            }
            20.0 * rms(&out[24000..]).log10()
        };
        let (quiet, loud) = (level(0.02), level(0.7));
        println!("quiet {quiet:.1} dB, loud {loud:.1} dB");
        // 31 dB apart going in
        assert!(loud - quiet < 22.0 && loud - quiet > 12.0, "{}", loud - quiet);
        assert!(loud < -3.0, "loud {loud}");
    }
}

