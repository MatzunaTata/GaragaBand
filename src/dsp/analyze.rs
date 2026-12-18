//! Offline analysis of a short live take for the song wizard: key, tempo,
//! sung/played range, tuning and input levels.
//!
//! Everything here runs on a background thread, never on the audio thread.

use super::autotune::PitchDetector;
use super::fx::Biquad;
use std::f32::consts::PI;

/// A key such as G major (`key` 7, `minor` false).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyGuess {
    /// Root note 0 = C ... 11 = B
    pub key: u8,
    pub minor: bool,
    /// Correlation with the key profile, -1..1. Above ~0.6 is a clear result.
    pub score: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct TempoGuess {
    pub bpm: f32,
    /// How regular the rhythm is, 0..1.
    pub strength: f32,
    /// The accents repeat every three beats rather than every two or four.
    pub triple: bool,
}

/// What was heard on one device input.
#[derive(Clone, Debug)]
pub struct InputReport {
    /// Same encoding as `TrackParams::input_ch`.
    pub input_ch: u8,
    /// Highest sample value, 0..1.
    pub peak: f32,
    pub clipped: bool,
    /// Level of the quietest moments in dBFS (background noise).
    pub noise_db: f32,
    /// Lowest and highest note as MIDI pitches, if single notes were heard.
    pub range: Option<(f32, f32)>,
    /// Average deviation from concert pitch in cents, if it is consistent.
    pub tuning_cents: Option<f32>,
}

impl InputReport {
    /// Too quiet to tell anything.
    pub fn silent(&self) -> bool {
        self.peak < SILENT_PEAK
    }
}

#[derive(Clone, Debug, Default)]
pub struct SongAnalysis {
    pub key: Option<KeyGuess>,
    /// Second-best key, usually the relative major/minor.
    pub key_alt: Option<KeyGuess>,
    pub tempo: Option<TempoGuess>,
    pub inputs: Vec<InputReport>,
}

const SILENT_PEAK: f32 = 0.01;

/// Analyses what was captured on each input (`(input_ch, samples)`).
pub fn analyze(inputs: &[(u8, Vec<f32>)], sr: f32) -> SongAnalysis {
    let mut out = SongAnalysis::default();
    let len = inputs.iter().map(|(_, d)| d.len()).min().unwrap_or(0);
    let mut mix = vec![0.0f32; len];
    let mut all_pitches = vec![];
    for (ch, data) in inputs {
        let peak = data.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let mut rep = InputReport {
            input_ch: *ch,
            peak,
            clipped: data.iter().filter(|v| v.abs() >= 0.99).count() > 8,
            noise_db: noise_floor_db(data, sr),
            range: None,
            tuning_cents: None,
        };
        if !rep.silent() {
            for (m, v) in mix.iter_mut().zip(data) {
                *m += v;
            }
            let pitches = stable_pitches(data, sr);
            // at least half a second of clear single notes
            if pitches.len() >= 100 {
                let mut sorted = pitches.clone();
                sorted.sort_by(|a, b| a.total_cmp(b));
                rep.range = Some((sorted[sorted.len() / 20].round(), sorted[sorted.len() - 1 - sorted.len() / 20].round()));
                rep.tuning_cents = tuning_cents(&pitches);
            }
            all_pitches.extend(pitches);
        }
        out.inputs.push(rep);
    }
    if out.inputs.iter().all(|r| r.silent()) {
        return out;
    }
    let tune = if all_pitches.len() >= 100 { tuning_cents(&all_pitches).unwrap_or(0.0) } else { 0.0 };
    if let Some(ch) = chroma(&mix, sr, tune) {
        let (best, alt) = match_key(&ch);
        out.key = Some(best);
        out.key_alt = Some(alt);
    }
    out.tempo = detect_tempo(&mix, sr);
    out
}

// ------------------------------------------------------------------ Levels

fn noise_floor_db(x: &[f32], sr: f32) -> f32 {
    let w = ((sr * 0.05) as usize).max(1);
    let mut rms: Vec<f32> = x.chunks_exact(w).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / w as f32).sqrt()).collect();
    if rms.is_empty() {
        return -120.0;
    }
    rms.sort_by(|a, b| a.total_cmp(b));
    20.0 * (rms[rms.len() / 10] + 1e-6).log10()
}

// ------------------------------------------------------------------ Pitch

/// MIDI pitches of all analysis steps (5 ms apart) that sit in a steady
/// note. Isolated detections, as chords and noise produce them, are dropped.
fn stable_pitches(x: &[f32], sr: f32) -> Vec<f32> {
    let mut det = PitchDetector::new(sr);
    let mut raw: Vec<Option<f32>> = vec![];
    for &v in x {
        if let Some(res) = det.push(v) {
            raw.push(res.filter(|f| *f > 60.0 && *f < 1100.0).map(|f| 69.0 + 12.0 * (f / 440.0).log2()));
        }
    }
    let mut out = vec![];
    for w in raw.windows(5) {
        if let [Some(a), Some(b), Some(c), Some(d), Some(e)] = *w {
            if [a, b, d, e].iter().all(|v| (v - c).abs() < 0.5) {
                out.push(c);
            }
        }
    }
    out
}

/// Average distance of the pitches from the nearest semitone, in cents.
/// `None` if they are spread all over (e.g. a voice sliding around).
fn tuning_cents(pitches: &[f32]) -> Option<f32> {
    // circular mean: +49 and -49 cents are neighbours, not opposites
    let (mut s, mut c) = (0.0f32, 0.0f32);
    for p in pitches {
        let a = 2.0 * PI * (p - p.round());
        s += a.sin();
        c += a.cos();
    }
    let n = pitches.len().max(1) as f32;
    let concentration = (s * s + c * c).sqrt() / n;
    (concentration > 0.5).then(|| s.atan2(c) / (2.0 * PI) * 100.0)
}

// ------------------------------------------------------------------ Key

/// How strongly each of the twelve pitch classes is present (index 0 = C).
///
/// Every note from C2 to B5 gets its own band-pass measurement whose window
/// is just long enough to separate it from its neighbours a semitone away.
/// Unlike a pitch detector this also works for chords.
fn chroma(x: &[f32], sr: f32, tune_cents: f32) -> Option<[f32; 12]> {
    const LOW: i32 = 36;
    const HIGH: i32 = 84;
    // window length in periods: a Hann window this long has its first zero one semitone away
    const PERIODS: f32 = 34.0;
    let freq = |note: i32| 440.0 * 2f32.powf((note as f32 - 69.0 + tune_cents / 100.0) / 12.0);
    let longest = (PERIODS * sr / freq(LOW)) as usize;
    let hop = (sr * 0.1) as usize;
    if x.len() < longest + hop * 20 {
        return None;
    }
    let mut out = [0.0f32; 12];
    for note in LOW..HIGH {
        let f = freq(note);
        let n = (PERIODS * sr / f) as usize;
        let w = 2.0 * PI * f / sr;
        let table: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let hann = 0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos();
                let (s, c) = (w * i as f32).sin_cos();
                (c * hann, s * hann)
            })
            .collect();
        let mut centre = longest / 2;
        while centre + longest / 2 <= x.len() {
            let start = centre - n / 2;
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (v, (c, s)) in x[start..start + n].iter().zip(&table) {
                re += v * c;
                im += v * s;
            }
            out[note.rem_euclid(12) as usize] += (re * re + im * im).sqrt() / n as f32;
            centre += hop;
        }
    }
    (out.iter().sum::<f32>() > 1e-6).then_some(out)
}

/// Krumhansl-Kessler key profiles: how well each scale degree fits a key.
const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn correlation(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let (ma, mb) = (a.iter().sum::<f32>() / 12.0, b.iter().sum::<f32>() / 12.0);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        let (x, y) = (a[i] - ma, b[i] - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    ab / (aa * bb).sqrt().max(1e-12)
}

/// Best and second-best key for a pitch class profile.
fn match_key(chroma: &[f32; 12]) -> (KeyGuess, KeyGuess) {
    let mut all = vec![];
    for key in 0..12u8 {
        for (minor, profile) in [(false, &MAJOR), (true, &MINOR)] {
            let mut rotated = [0.0f32; 12];
            for (i, v) in profile.iter().enumerate() {
                rotated[(i + key as usize) % 12] = *v;
            }
            all.push(KeyGuess { key, minor, score: correlation(chroma, &rotated) });
        }
    }
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    (all[0], all[1])
}

// ------------------------------------------------------------------ Tempo

/// Onset strength (how much louder each moment is than the one before, in
/// three frequency bands) at roughly 200 values per second.
/// Returns the envelope and its exact rate.
fn onset_envelope(x: &[f32], sr: f32) -> (Vec<f32>, f32) {
    let hop = ((sr / 200.0) as usize).max(1);
    let mut bands = [Biquad::default(); 3];
    bands[0].lowpass(sr, 250.0, 0.707);
    bands[1].bandpass(sr, 1000.0, 0.7);
    bands[2].highpass(sr, 4000.0, 0.707);
    let mut level: Vec<[f32; 3]> = vec![];
    for chunk in x.chunks_exact(hop) {
        let mut e = [0.0f32; 3];
        for &v in chunk {
            for (b, band) in bands.iter_mut().enumerate() {
                let y = band.process(v);
                e[b] += y * y / hop as f32;
            }
        }
        level.push(e);
    }
    // Average the energy over 40 ms: a single hop is shorter than one cycle
    // of a bass note, so the raw values wobble with the waveform itself.
    const SMOOTH: usize = 8;
    let mut flux = vec![0.0f32; level.len()];
    let mut prev = [[0.0f32; 3]; 2];
    for f in SMOOTH..level.len() {
        let mut sum = 0.0;
        let mut now = [0.0f32; 3];
        for b in 0..3 {
            let mean = level[f + 1 - SMOOTH..=f].iter().map(|e| e[b]).sum::<f32>() / SMOOTH as f32;
            now[b] = (1.0 + 1000.0 * mean.sqrt()).ln();
            sum += (now[b] - prev[0][b]).max(0.0);
        }
        prev = [prev[1], now];
        if f >= SMOOTH + 2 {
            flux[f] = sum;
        }
    }
    // keep only what stands out from the surrounding quarter second
    let w = 50usize;
    let env = (0..flux.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(w), (i + w + 1).min(flux.len()));
            let mean = flux[a..b].iter().sum::<f32>() / (b - a) as f32;
            (flux[i] - mean).max(0.0)
        })
        .collect();
    (env, sr / hop as f32)
}

/// Position of the peak next to `i`, refined between the samples.
fn peak_near(a: &[f32], i: usize, radius: usize) -> Option<(f32, f32)> {
    let lo = i.saturating_sub(radius).max(1);
    let hi = (i + radius).min(a.len().checked_sub(2)?);
    let m = (lo..=hi).max_by(|x, y| a[*x].total_cmp(&a[*y]))?;
    let (l, c, r) = (a[m - 1], a[m], a[m + 1]);
    let den = l - 2.0 * c + r;
    let off = if den.abs() > 1e-12 { (0.5 * (l - r) / den).clamp(-0.5, 0.5) } else { 0.0 };
    Some((m as f32 + off, c))
}

// The lag is used as a number (a beat length), not only as an index.
#[allow(clippy::needless_range_loop)]
fn detect_tempo(x: &[f32], sr: f32) -> Option<TempoGuess> {
    let (env, rate) = onset_envelope(x, sr);
    if (env.len() as f32) < rate * 6.0 {
        return None;
    }
    // candidate beat lengths: 50 to 220 beats per minute
    let lag_min = (rate * 60.0 / 220.0) as usize;
    let lag_max = (rate * 60.0 / 50.0).ceil() as usize;
    let max_lag = (4 * lag_max + 8).min(env.len() / 2);
    let acf: Vec<f32> = (0..=max_lag)
        .map(|l| env[..env.len() - l].iter().zip(&env[l..]).map(|(a, b)| a * b).sum::<f32>() / (env.len() - l) as f32)
        .collect();
    if acf[0] < 1e-9 {
        return None;
    }
    let at = |l: f32| {
        let i = l as usize;
        if i + 1 >= acf.len() {
            return 0.0;
        }
        acf[i] + (acf[i + 1] - acf[i]) * (l - i as f32)
    };
    let mut best = (0usize, f32::MIN);
    for l in lag_min..=lag_max.min(max_lag) {
        let bpm = 60.0 * rate / l as f32;
        // A beat also repeats after two and four beats. Between a tempo and
        // its double or half, the one closer to a moderate tempo wins.
        let prior = (-0.5 * ((bpm / 110.0).log2() / 0.7).powi(2)).exp();
        let score = (acf[l] + 0.5 * at(2.0 * l as f32) + 0.25 * at(4.0 * l as f32)) * prior;
        if score > best.1 {
            best = (l, score);
        }
    }
    let (mut lag, height) = peak_near(&acf, best.0, 2)?;
    // four beats later the same peak pins the tempo down four times as precisely
    for k in [4.0f32, 2.0] {
        if let Some((p, h)) = peak_near(&acf, (lag * k).round() as usize, k as usize + 1) {
            if h > 0.5 * height && (p / k - lag).abs() < 1.5 {
                lag = p / k;
                break;
            }
        }
    }
    let strength = (height / acf[0]).clamp(0.0, 1.0);
    if strength < 0.05 {
        return None;
    }
    let (a2, a3, a4) = (at(2.0 * lag), at(3.0 * lag), at(4.0 * lag));
    Some(TempoGuess { bpm: 60.0 * rate / lag, strength, triple: a3 > 1.3 * a2 && a3 > 1.3 * a4 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48000.0;

    /// Plucked-string-like note with overtones, added to `out` at `start` seconds.
    fn pluck(out: &mut [f32], midi: f32, start: f32, len: f32, amp: f32) {
        let f = 440.0 * 2f32.powf((midi - 69.0) / 12.0);
        let s0 = (start * SR) as usize;
        for i in 0..(len * SR) as usize {
            let Some(o) = out.get_mut(s0 + i) else { break };
            let t = i as f32 / SR;
            let mut v = 0.0;
            for h in 1..7 {
                v += (2.0 * PI * f * h as f32 * t).sin() / (h * h) as f32 * (-t * (1.0 + h as f32)).exp();
            }
            *o += v * amp * (t * 400.0).min(1.0);
        }
    }

    fn strum(out: &mut [f32], notes: &[f32], start: f32, len: f32, amp: f32) {
        for (i, n) in notes.iter().enumerate() {
            pluck(out, *n, start + i as f32 * 0.008, len, amp / notes.len() as f32);
        }
    }

    const G: [f32; 4] = [43.0, 59.0, 62.0, 67.0];
    const EM: [f32; 4] = [40.0, 59.0, 64.0, 67.0];
    const C: [f32; 4] = [48.0, 55.0, 60.0, 64.0];
    const D: [f32; 4] = [50.0, 57.0, 62.0, 66.0];

    /// G - Em - C - D, strummed in quarter notes at `bpm`.
    fn song(bpm: f32, secs: f32) -> Vec<f32> {
        let mut x = vec![0.0f32; (secs * SR) as usize];
        let beat = 60.0 / bpm;
        let mut b = 0;
        while b as f32 * beat < secs {
            let chord = [G, EM, C, D][(b / 4) % 4];
            strum(&mut x, &chord, b as f32 * beat, beat * 1.5, if b % 4 == 0 { 0.9 } else { 0.6 });
            b += 1;
        }
        x
    }

    #[test]
    fn finds_key_and_tempo_of_strummed_chords() {
        for bpm in [72.0f32, 96.0, 120.0, 143.0] {
            let a = analyze(&[(1, song(bpm, 20.0))], SR);
            let key = a.key.expect("no key");
            assert_eq!((key.key, key.minor), (7, false), "at {bpm} BPM: {key:?}, alt {:?}", a.key_alt);
            let t = a.tempo.expect("no tempo");
            assert!((t.bpm - bpm).abs() < 1.0, "{bpm} BPM detected as {}", t.bpm);
            assert!(!t.triple, "{bpm} BPM heard as triple time");
        }
    }

    #[test]
    fn finds_minor_key_of_a_sung_melody() {
        // A minor: a e' c' a | d' c' b a | e' d' c' b | a (long)
        let tune = [57.0, 64.0, 60.0, 57.0, 62.0, 60.0, 59.0, 57.0, 64.0, 62.0, 60.0, 59.0, 57.0, 57.0, 52.0, 57.0];
        let mut x = vec![0.0f32; (16.0 * SR) as usize];
        for (i, n) in tune.iter().cycle().take(32).enumerate() {
            let s0 = (i as f32 * 0.5 * SR) as usize;
            let f = 440.0 * 2f32.powf((n - 69.0) / 12.0);
            for k in 0..(0.45 * SR) as usize {
                let t = k as f32 / SR;
                let env = (t * 50.0).min(1.0) * ((0.45 - t) * 50.0).min(1.0);
                x[s0 + k] += (1..8).map(|h| (2.0 * PI * f * h as f32 * t).sin() / h as f32).sum::<f32>() * 0.15 * env;
            }
        }
        let a = analyze(&[(0, x)], SR);
        let key = a.key.unwrap();
        assert_eq!((key.key, key.minor), (9, true), "{key:?}, alt {:?}", a.key_alt);
        let (lo, hi) = a.inputs[0].range.expect("no range");
        assert_eq!((lo, hi), (52.0, 64.0));
        let tuning = a.inputs[0].tuning_cents.expect("no tuning");
        assert!(tuning.abs() < 4.0, "tuning {tuning}");
    }

    #[test]
    fn tolerates_human_timing() {
        // every stroke up to 25 ms early or late, as when playing without a click
        let mut x = vec![0.0f32; (20.0 * SR) as usize];
        let beat = 60.0 / 88.0;
        let mut seed = 3u32;
        for b in 0..29 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let jitter = ((seed >> 8) as f32 / 8388608.0 - 1.0) * 0.025;
            strum(&mut x, &[G, EM, C, D][(b / 4) % 4], 0.05 + b as f32 * beat + jitter, beat * 1.5, 0.7);
        }
        let a = analyze(&[(1, x)], SR);
        let t = a.tempo.unwrap();
        assert!((t.bpm - 88.0).abs() < 2.0, "{}", t.bpm);
        assert_eq!(a.key.map(|k| (k.key, k.minor)), Some((7, false)));
    }

    #[test]
    fn eighth_note_strumming_is_not_double_tempo() {
        let mut x = vec![0.0f32; (20.0 * SR) as usize];
        let beat = 60.0 / 100.0;
        for i in 0..66 {
            // down strokes on the beat, lighter up strokes in between
            strum(&mut x, &G, i as f32 * beat * 0.5, beat, if i % 2 == 0 { 0.8 } else { 0.4 });
        }
        let t = analyze(&[(1, x)], SR).tempo.unwrap();
        assert!((t.bpm - 100.0).abs() < 1.0, "{}", t.bpm);
    }

    #[test]
    fn hears_waltz_time() {
        let mut x = vec![0.0f32; (20.0 * SR) as usize];
        let beat = 60.0 / 132.0;
        for i in 0..44 {
            if i % 3 == 0 {
                pluck(&mut x, 43.0, i as f32 * beat, beat * 2.0, 0.9);
            } else {
                strum(&mut x, &G[1..], i as f32 * beat, beat, 0.35);
            }
        }
        let t = analyze(&[(1, x)], SR).tempo.unwrap();
        assert!((t.bpm - 132.0).abs() < 1.5, "{}", t.bpm);
        assert!(t.triple, "waltz not heard as triple time");
    }

    #[test]
    fn reports_flat_tuning_and_levels() {
        // every note 30 cents flat, and far too quiet
        let mut x = vec![0.0f32; (10.0 * SR) as usize];
        for i in 0..10 {
            pluck(&mut x, 45.0 + (i % 5) as f32 * 2.0 - 0.3, i as f32, 1.0, 0.05);
        }
        let mut loud = x.clone();
        for v in loud.iter_mut() {
            *v = (*v * 80.0).clamp(-1.0, 1.0);
        }
        let a = analyze(&[(0, x), (1, loud), (3, vec![0.0; (10.0 * SR) as usize])], SR);
        let t = a.inputs[0].tuning_cents.expect("no tuning");
        assert!((t + 30.0).abs() < 6.0, "tuning {t}");
        assert!(a.inputs[0].peak < 0.1 && !a.inputs[0].clipped);
        assert!(a.inputs[1].clipped);
        assert!(a.inputs[2].silent());
    }

    #[test]
    fn silence_gives_no_results() {
        let a = analyze(&[(0, vec![0.0; (20.0 * SR) as usize])], SR);
        assert!(a.key.is_none() && a.tempo.is_none());
    }
}
