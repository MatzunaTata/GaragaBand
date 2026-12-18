//! Mastering on the master track: makes the finished mix loud and safe.
//!
//! [`LiveMaster`] runs in real time on the sum of all tracks: a gain stage, a
//! gentle "glue" compressor that brings quiet and loud parts a little closer
//! together, and a look-ahead true-peak limiter that keeps every peak, also
//! those between the samples, below -1 dB.
//!
//! [`auto_gain`] is the auto-mastering: it measures the song in LUFS (ITU-R
//! BS.1770, the scale streaming services use) and finds the gain that brings
//! it to -14 LUFS through the very same processor, so what you hear while
//! playing is exactly what gets exported.

use super::fx::Biquad;
use std::f32::consts::PI;

/// Loudness the export is brought to: what Spotify and YouTube play back at.
pub const TARGET_LUFS: f32 = -14.0;
/// Most the mastering may raise a quiet mix, in dB.
const MAX_GAIN_DB: f32 = 30.0;
/// Most loudness compressor and limiter may take away together, in dB. A
/// very spiky mix stays below the target rather than being squashed audibly.
const MAX_SQUASH_DB: f32 = 5.0;

/// Integrated loudness of an interleaved stereo signal in LUFS, or `None` for silence.
pub fn loudness(st: &[f32], sr: f32) -> Option<f32> {
    // K-weighting: the head's high-frequency boost plus a low cut, with the
    // exact BS.1770 filters re-derived for any sample rate
    let mut shelf = Biquad::default();
    let k = (PI * 1_681.974_5 / sr).tan();
    let (q, vh) = (0.707_175_25, 10f32.powf(3.999_843_8 / 20.0));
    let vb = vh.powf(0.499_666_77);
    shelf.set(vh + vb * k / q + k * k, 2.0 * (k * k - vh), vh - vb * k / q + k * k, 1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k);
    let mut hp = Biquad::default();
    let k = (PI * 38.135_47 / sr).tan();
    let q = 0.500_327;
    hp.set(1.0, -2.0, 1.0, 1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k);
    let mut f = [[shelf, hp]; 2];
    let block = (sr * 0.4) as usize;
    let hop = block / 4;
    if block == 0 || st.len() / 2 < block {
        return None;
    }
    // mean square per hop, then 400 ms blocks overlapping by 75 %
    let mut hops = Vec::with_capacity(st.len() / 2 / hop + 1);
    let mut acc = 0.0f64;
    for (i, s) in st.as_chunks::<2>().0.iter().enumerate() {
        for c in 0..2 {
            let [shelf, hp] = &mut f[c];
            let y = hp.process(shelf.process(s[c]));
            acc += (y * y) as f64;
        }
        if (i + 1) % hop == 0 {
            hops.push(acc / hop as f64);
            acc = 0.0;
        }
    }
    let blocks: Vec<f64> = hops.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let lufs = |ms: f64| -0.691 + 10.0 * ms.max(1e-20).log10();
    let gated = |thr: f64| {
        let v: Vec<f64> = blocks.iter().copied().filter(|&b| lufs(b) > thr).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    };
    // absolute gate at -70 LUFS, then relative gate 10 LU below that level
    let abs = gated(-70.0)?;
    let rel = gated(lufs(abs) - 10.0)?;
    Some(lufs(rel) as f32)
}

/// Gentle stereo-linked bus compressor ("glue"): 2:1 with a wide soft knee.
struct Glue {
    att: f32,
    rel: f32,
    avg: f32,
    ms: f32,
    red: f32,
    /// The (slow) gain curve is only recomputed every few frames.
    tick: u8,
    g: f32,
}

impl Glue {
    const RATIO: f32 = 2.0;
    const KNEE: f32 = 8.0;
    const STEP: u8 = 4;
    fn new(sr: f32) -> Self {
        // the time constants apply per update, i.e. every `STEP` frames
        let k = |t: f32| 1.0 - (-(Self::STEP as f32) / (sr * t)).exp();
        Self { att: k(0.020), rel: k(0.250), avg: 1.0 - (-1.0 / (sr * 0.010)).exp(), ms: 0.0, red: 0.0, tick: 0, g: 1.0 }
    }
    /// Gain for this frame.
    #[inline]
    fn gain(&mut self, l: f32, r: f32, threshold_db: f32) -> f32 {
        // RMS detector, so single peaks are left to the limiter
        self.ms += ((l * l).max(r * r) - self.ms) * self.avg;
        self.tick += 1;
        if self.tick < Self::STEP {
            return self.g;
        }
        self.tick = 0;
        let over = 10.0 * (self.ms + 1e-12).log10() - threshold_db;
        let slope = 1.0 - 1.0 / Self::RATIO;
        let want = if over <= -Self::KNEE / 2.0 {
            0.0
        } else if over >= Self::KNEE / 2.0 {
            over * slope
        } else {
            slope * (over + Self::KNEE / 2.0).powi(2) / (2.0 * Self::KNEE)
        };
        self.red += (want - self.red) * if want > self.red { self.att } else { self.rel };
        self.g = 10f32.powf(-self.red / 20.0);
        self.g
    }
}

/// Taps of the true-peak interpolator; the frame under test sits at `TP_TAPS / 2 - 1`.
const TP_TAPS: usize = 12;

/// Windowed-sinc filters that compute the waveform at 1/4, 2/4 and 3/4 of the
/// way to the next sample (4x oversampling, as in ITU-R BS.1770 true peak).
fn tp_filters() -> [[f32; TP_TAPS]; 3] {
    let mut f = [[0.0; TP_TAPS]; 3];
    let c = (TP_TAPS / 2 - 1) as f32;
    for (k, taps) in f.iter_mut().enumerate() {
        let t = (k + 1) as f32 / 4.0;
        for (j, h) in taps.iter_mut().enumerate() {
            let d = j as f32 - c - t;
            let sinc = (PI * d).sin() / (PI * d);
            let win = 0.5 + 0.5 * (PI * d / (TP_TAPS as f32 / 2.0 + 0.5)).cos();
            *h = sinc * win;
        }
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|h| *h /= sum);
    }
    f
}

/// Settings of the master track, stored in the project.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MasterParams {
    pub on: bool,
    /// Gain in front of compressor and limiter, in dB (set by auto-mastering).
    pub gain_db: f32,
}

impl Default for MasterParams {
    fn default() -> Self {
        Self { on: true, gain_db: 0.0 }
    }
}

/// Real-time mastering chain: gain, glue compressor, look-ahead true-peak limiter.
///
/// The limiter works like the offline classic: the gain each sample needs is
/// held as a sliding minimum over +-`w` samples, recovers slowly, and is then
/// averaged over 2w+1 samples. Every value in that average is at most the
/// need of the sample in the middle, so no peak gets through, and the gain
/// fades in over `w` samples instead of jumping. The audio is delayed by the
/// look-ahead to line up with its gain.
pub struct LiveMaster {
    glue: Glue,
    w: usize,
    /// Last compressed frames, newest last (for the true-peak estimate).
    hist: [[f32; 2]; TP_TAPS],
    tp: [[f32; TP_TAPS]; 3],
    /// Peak between the frame under test and the one before it.
    seg_before: f32,
    /// Delay line for the audio: 2w frames, on top of the one frame the
    /// true-peak estimate waits for.
    dl: Vec<[f32; 2]>,
    /// Sliding minimum of the needed gain: (frame number, gain).
    minq: std::collections::VecDeque<(u64, f32)>,
    /// Last 2w+1 released gains and their sum.
    box_buf: Vec<f32>,
    box_sum: f64,
    rel: f32,
    g: f32,
    n: u64,
    /// `MasterParams::gain_db` and its linear gain, cached.
    gain_key: (f32, f32),
    /// Lowest gain of compressor and limiter, recovering slowly (for the meter).
    meter_gain: f32,
}

impl LiveMaster {
    /// Highest level after the limiter: -1.3 dB, so the true peak stays below
    /// -1 dB even after MP3 encoding.
    pub const CEILING: f32 = 0.861;

    pub fn new(sr: f32) -> Self {
        let w = ((sr * 0.0015) as usize).max(1);
        let delay = 2 * w;
        Self {
            glue: Glue::new(sr),
            w,
            hist: [[0.0; 2]; TP_TAPS],
            tp: tp_filters(),
            seg_before: 0.0,
            dl: vec![[0.0; 2]; delay],
            minq: std::collections::VecDeque::with_capacity(2 * w + 4),
            box_buf: vec![1.0; 2 * w + 1],
            box_sum: (2 * w + 1) as f64,
            rel: 1.0 - (-1.0 / (sr * 0.080)).exp(),
            g: 1.0,
            n: 0,
            gain_key: (0.0, 1.0),
            meter_gain: 1.0,
        }
    }

    /// Frames by which the output lags behind the input.
    /// Current gain reduction of compressor and limiter in dB, for the meter.
    pub fn reduction_db(&self) -> f32 {
        -20.0 * self.meter_gain.max(1e-6).log10()
    }

    pub fn latency(&self) -> usize {
        self.dl.len() + TP_TAPS / 2
    }

    /// Processes one stereo frame.
    #[inline]
    pub fn process(&mut self, l: f32, r: f32, p: &MasterParams) -> (f32, f32) {
        if p.gain_db != self.gain_key.0 {
            self.gain_key = (p.gain_db, 10f32.powf(p.gain_db.clamp(-24.0, 36.0) / 20.0));
        }
        let gain = self.gain_key.1;
        let (l, r) = (l * gain, r * gain);
        // the compressor starts working a few dB below the target loudness
        let cg = self.glue.gain(l, r, TARGET_LUFS - 4.0);
        let (l, r) = (l * cg, r * cg);
        self.hist.rotate_left(1);
        self.hist[TP_TAPS - 1] = [l, r];
        // True peak of the frame under test: the sample itself and the
        // oversampled waveform on both sides of it.
        const C: usize = TP_TAPS / 2 - 1;
        let mut seg = 0.0f32;
        for taps in &self.tp {
            for c in 0..2 {
                let v: f32 = taps.iter().zip(&self.hist).map(|(h, x)| h * x[c]).sum();
                seg = seg.max(v.abs());
            }
        }
        let pk = self.hist[C][0].abs().max(self.hist[C][1].abs()).max(seg).max(self.seg_before);
        self.seg_before = seg;
        let need = (Self::CEILING / pk.max(1e-9)).min(1.0);
        // sliding minimum over the last 2w+1 needs, centred on frame n-1-w
        let n = self.n;
        self.n += 1;
        while self.minq.back().is_some_and(|&(_, v)| v >= need) {
            self.minq.pop_back();
        }
        self.minq.push_back((n, need));
        let span = 2 * self.w as u64;
        while self.minq.front().is_some_and(|&(i, _)| i + span < n) {
            self.minq.pop_front();
        }
        let held = self.minq.front().map_or(1.0, |&(_, v)| v);
        self.g = if held < self.g { held } else { self.g + (held - self.g) * self.rel };
        // moving average over 2w+1 gains
        let bi = (n % self.box_buf.len() as u64) as usize;
        self.box_sum += (self.g - self.box_buf[bi]) as f64;
        self.box_buf[bi] = self.g;
        let lg = (self.box_sum / self.box_buf.len() as f64) as f32;
        // delay the frame under test by 2w frames so it meets its gain
        let di = (n % self.dl.len() as u64) as usize;
        let [ol, or] = std::mem::replace(&mut self.dl[di], self.hist[C]);
        let mg = cg * lg;
        self.meter_gain = if mg < self.meter_gain { mg } else { self.meter_gain + (1.0 - self.meter_gain) * 0.00005 };
        ((ol * lg).clamp(-Self::CEILING, Self::CEILING), (or * lg).clamp(-Self::CEILING, Self::CEILING))
    }

    /// Runs a whole interleaved stereo buffer through the chain, aligned so
    /// that the output starts with the first input frame.
    pub fn process_buffer(&mut self, st: &[f32], p: &MasterParams) -> Vec<f32> {
        let lat = self.latency();
        let mut out = Vec::with_capacity(st.len());
        let tail = std::iter::repeat_n([0.0f32; 2], lat);
        for (i, [l, r]) in st.as_chunks::<2>().0.iter().copied().chain(tail).enumerate() {
            let (a, b) = self.process(l, r, p);
            if i >= lat {
                out.push(a);
                out.push(b);
            }
        }
        out
    }
}

/// Auto-mastering: finds the gain that brings the (unmastered) mix to
/// `target` LUFS through [`LiveMaster`]. Compressor and limiter may take at
/// most `MAX_SQUASH_DB` of loudness away; a very spiky mix stays below the
/// target instead. Returns the gain in dB and the loudness before and after,
/// or `None` if the song is silent.
pub fn auto_gain(st: &[f32], sr: f32, target: f32) -> Option<(f32, f32, f32)> {
    let before = loudness(st, sr)?;
    let eval = |g: f32| loudness(&LiveMaster::new(sr).process_buffer(st, &MasterParams { on: true, gain_db: g }), sr);
    // best gain found so far that is neither too loud nor squashed, and the
    // smallest gain known to be too much
    let mut ok = (f32::MIN, before);
    let mut too_much = f32::MAX;
    let mut g = (target - before).min(MAX_GAIN_DB);
    for _ in 0..14 {
        let after = eval(g)?;
        let squash = g - (after - before);
        if (after - target).abs() < 0.2 && squash <= MAX_SQUASH_DB + 0.2 {
            return Some((g, before, after));
        }
        if after > target || squash > MAX_SQUASH_DB {
            too_much = too_much.min(g);
        } else {
            ok = (g, after);
            if g >= MAX_GAIN_DB {
                break;
            }
        }
        // secant step towards the target, bisection once both sides are known
        g = if too_much < f32::MAX && ok.0 > f32::MIN {
            if too_much - ok.0 < 0.1 {
                break;
            }
            (ok.0 + too_much) / 2.0
        } else if too_much < f32::MAX {
            g - (after - target).max(squash - MAX_SQUASH_DB).max(0.5)
        } else {
            (g + target - after).min(MAX_GAIN_DB)
        };
    }
    if ok.0 == f32::MIN {
        // even the first step was too much (a mix that is already loud)
        let g = (target - before).min(0.0);
        return Some((g, before, eval(g)?));
    }
    Some((ok.0, before, ok.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_loudness_matches_the_standard() {
        // BS.1770: a 1 kHz sine at 0 dBFS reads -3 LUFS per channel, 0 LUFS in both
        let sr = 48000.0;
        let st: Vec<f32> = (0..48000 * 5).flat_map(|i| [(2.0 * PI * 1000.0 * i as f32 / sr).sin(); 2]).collect();
        let l = loudness(&st, sr).unwrap();
        assert!(l.abs() < 0.1, "{l}");
        assert!(loudness(&[0.0; 96000 * 2], sr).is_none());
    }

    /// Quiet tone with noise bursts every half second; `burst` sets how spiky it is.
    fn strums(tone: f32, burst: f32) -> Vec<f32> {
        let sr = 44100.0;
        let mut seed = 7u32;
        // noise softened above a few kHz, like the attack of real strings
        let mut lp = 0.0f32;
        (0..44100 * 20)
            .flat_map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                lp += ((seed >> 8) as f32 / 8388608.0 - 1.0 - lp) * 0.5;
                let t = (i % 22050) as f32 / sr;
                let v = (2.0 * PI * 196.0 * i as f32 / sr).sin() * tone + lp * 1.7 * burst * (-t * 30.0).exp();
                [v, v * 0.9]
            })
            .collect()
    }

    fn peak(st: &[f32]) -> f32 {
        st.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// Auto-mastering followed by the live chain, as in the app.
    fn master(st: &mut Vec<f32>, sr: f32) -> (f32, f32, f32) {
        let (gain_db, before, after) = auto_gain(st, sr, TARGET_LUFS).unwrap();
        *st = LiveMaster::new(sr).process_buffer(st, &MasterParams { on: true, gain_db });
        (gain_db, before, after)
    }

    /// Largest value of the waveform between the samples (8x interpolated).
    fn true_peak(st: &[f32]) -> f32 {
        let mut pk = 0.0f32;
        for c in 0..2 {
            let x: Vec<f32> = st.iter().skip(c).step_by(2).copied().collect();
            for i in 0..x.len().saturating_sub(1) {
                for k in 0..8 {
                    // windowed-sinc interpolation over 16 neighbours
                    let t = k as f32 / 8.0;
                    let mut v = 0.0;
                    for j in -7i32..=8 {
                        let idx = i as i32 + j;
                        if idx < 0 || idx as usize >= x.len() {
                            continue;
                        }
                        let d = j as f32 - t;
                        let sinc = if d.abs() < 1e-6 { 1.0 } else { (PI * d).sin() / (PI * d) };
                        let win = 0.5 + 0.5 * (PI * d / 8.5).cos();
                        v += x[idx as usize] * sinc * win;
                    }
                    pk = pk.max(v.abs());
                }
            }
        }
        pk
    }

    #[test]
    fn quiet_mix_reaches_target_without_overs() {
        let mut st = strums(0.03, 0.1);
        let n = st.len();
        let (_, before, after) = master(&mut st, 44100.0);
        assert_eq!(st.len(), n);
        println!("before {before:.1} LUFS, after {after:.1} LUFS");
        assert!(before < -22.0);
        assert!((after - TARGET_LUFS).abs() < 0.3, "after {after}");
        assert!(peak(&st) <= LiveMaster::CEILING + 1e-6, "peak {}", peak(&st));
        // between the samples, too (-1 dB = 0.891)
        let tp = true_peak(&st[..44100 * 2 * 3]);
        assert!(tp < 0.891, "true peak {tp}");
    }

    #[test]
    fn very_spiky_mix_is_not_squashed() {
        let mut st = strums(0.005, 0.5);
        let (gain, before, after) = master(&mut st, 44100.0);
        println!("gain {gain:.1} dB: before {before:.1} LUFS, after {after:.1} LUFS");
        // louder, but it stops short of the target instead of squashing the peaks
        assert!(after > before + 0.5 && after < TARGET_LUFS - 0.5, "after {after}");
        assert!(gain - (after - before) <= MAX_SQUASH_DB + 0.2, "squashed by {}", gain - (after - before));
        assert!(peak(&st) <= LiveMaster::CEILING + 1e-6);
    }

    #[test]
    fn limiter_is_transparent_below_the_ceiling() {
        let sr = 48000.0;
        let st: Vec<f32> = (0..48000).flat_map(|i| [(2.0 * PI * 440.0 * i as f32 / sr).sin() * 0.05; 2]).collect();
        let mut lm = LiveMaster::new(sr);
        let out = lm.process_buffer(&st, &MasterParams { on: true, gain_db: 0.0 });
        let err = out.iter().zip(&st).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(err < 1e-4, "changed a quiet signal by {err}");
    }

    #[test]
    fn high_frequency_overs_are_caught() {
        // a tone near a quarter of the sample rate whose peaks fall between the samples
        let sr = 44100.0;
        let st: Vec<f32> = (0..44100 * 2).flat_map(|i| [(2.0 * PI * 11025.0 * i as f32 / sr + PI / 4.0).sin() * 0.99; 2]).collect();
        let out = LiveMaster::new(sr).process_buffer(&st, &MasterParams { on: true, gain_db: 3.0 });
        let tp = true_peak(&out[44100..44100 * 3]);
        assert!(tp < 0.891, "true peak {tp}");
    }
}

