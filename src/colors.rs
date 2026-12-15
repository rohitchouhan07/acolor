use std::{error::Error, f32::consts::PI, fmt, num::NonZero, ops::Range};

use rustfft::{FftPlanner, num_complex::Complex};

pub type Rgb = (u8, u8, u8);

/// Why audio couldn't be turned into a palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaletteError {
    TooShort,
    TooQuiet { level: f32 },
}

impl fmt::Display for PaletteError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            PaletteError::TooShort => write!(f, "audio is too short to analyze"),
            PaletteError::TooQuiet { level } => write!(
                f,
                "audio is too quiet (level {level:.2}, need at least {MIN_LEVEL:.2}). \
                 Turn the volume up, move closer to the mic, or pick another \
                 input with --device"
            ),
        }
    }
}

impl Error for PaletteError {}

// ---------------------------------------------------------------------------
// Frequency bands
// ---------------------------------------------------------------------------

/// Range of frequencies we turn into colors. Below 30 Hz is mostly rumble,
/// above 8 kHz is mostly cymbal/hiss with little pitch information.
const MIN_HZ: f32 = 30.0;
const MAX_HZ: f32 = 8000.0;

/// Splits MIN_HZ..MAX_HZ into `n` bands of equal width on a log scale, so
/// each band covers the same number of octaves (the way we hear pitch).
fn bands(n: usize) -> Vec<(f32, f32)> {
    let ratio = (MAX_HZ / MIN_HZ).powf(1.0 / n as f32);
    (0..n)
        .map(|i| {
            (
                MIN_HZ * ratio.powi(i as i32),
                MIN_HZ * ratio.powi(i as i32 + 1),
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Spectrum analysis
// ---------------------------------------------------------------------------

/// FFT window length. At 44.1 kHz this is ~1.5s per window and 0.67 Hz per
/// bin, fine enough to tell neighbouring notes apart even in the bass.
const FFT_SIZE: usize = 65_536;

struct BandStats {
    peak_freq: f32,    // strongest frequency inside the band
    chroma: [f32; 12], // power per pitch class (0 = C ... 11 = B)
    power: f32,        // total power in the band
    flatness: f32,     // 0 = pure tone, ~0.56 = white noise (see spectral_flatness)
}

/// Converts a Hz range into FFT bin indices (skipping bin 0, the DC offset).
fn bin_range(low_hz: f32, high_hz: f32, hz_per_bin: f32, bins: usize) -> Option<Range<usize>> {
    let start = ((low_hz / hz_per_bin).ceil() as usize).max(1);
    let end = ((high_hz / hz_per_bin).floor() as usize).min(bins);
    (start < end).then_some(start..end)
}

/// Analyzes each band using Welch's method: the audio is cut into
/// overlapping windows, each window gets its own FFT, and the power spectra
/// are averaged. Compared to one giant FFT this is much faster on long files,
/// and the result reflects the whole track instead of being dominated by
/// whichever single moment happened to be loudest.
fn analyze_bands(
    samples: &[f32],
    sample_rate: NonZero<u32>,
    bands: &[(f32, f32)],
) -> Vec<Option<BandStats>> {
    let size = FFT_SIZE.min(samples.len());
    let hop = (size / 2).max(1); // 50% overlap
    let bins = size / 2; // bins above Nyquist mirror the ones below
    let hz_per_bin = sample_rate.get() as f32 / size as f32;

    let ranges: Vec<Option<Range<usize>>> = bands
        .iter()
        .map(|&(lo, hi)| bin_range(lo, hi, hz_per_bin, bins))
        .collect();

    // Hann window: reduces spectral leakage so loud low frequencies
    // don't smear into the bands above them
    let window: Vec<f32> = (0..size)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / (size as f32 - 1.0).max(1.0)).cos()))
        .collect();

    let fft = FftPlanner::new().plan_fft_forward(size);
    let mut buffer = vec![Complex::new(0.0, 0.0); size];
    let mut avg_power = vec![0.0_f32; bins];
    // Flatness is measured per window (that's what the 0.56 noise reference
    // assumes) and averaged, weighted by power so silent gaps don't count.
    let mut flatness_sum = vec![0.0_f32; bands.len()];
    let mut flatness_weight = vec![0.0_f32; bands.len()];
    let mut windows = 0;

    for start in (0..=samples.len() - size).step_by(hop) {
        for ((b, &s), &w) in buffer
            .iter_mut()
            .zip(&samples[start..start + size])
            .zip(&window)
        {
            *b = Complex::new(s * w, 0.0);
        }
        fft.process(&mut buffer);

        let power: Vec<f32> = buffer[..bins].iter().map(|c| c.norm_sqr()).collect();
        for (avg, p) in avg_power.iter_mut().zip(&power) {
            *avg += p;
        }
        for (i, range) in ranges.iter().enumerate() {
            if let Some(range) = range {
                let slice = &power[range.clone()];
                let weight = slice.iter().sum::<f32>();
                flatness_sum[i] += spectral_flatness(slice) * weight;
                flatness_weight[i] += weight;
            }
        }
        windows += 1;
    }
    for p in &mut avg_power {
        *p /= windows as f32;
    }

    ranges
        .iter()
        .enumerate()
        .map(|(i, range)| {
            let range = range.clone()?;
            let slice = &avg_power[range.clone()];

            let (peak_offset, _) = slice
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))?;

            // Chroma: fold every bin's power into one of 12 pitch classes.
            // More robust than the single peak bin, since a note's energy
            // is spread over neighbouring bins and its octaves.
            let mut chroma = [0.0_f32; 12];
            for (offset, p) in slice.iter().enumerate() {
                let freq = (range.start + offset) as f32 * hz_per_bin;
                chroma[freq_to_pitch_class(freq)] += p;
            }

            let flatness = if flatness_weight[i] > 0.0 {
                flatness_sum[i] / flatness_weight[i]
            } else {
                1.0
            };

            Some(BandStats {
                peak_freq: (range.start + peak_offset) as f32 * hz_per_bin,
                chroma,
                // Total (not per-bin) power: log-spaced bands each span the
                // same number of octaves, so totals compare fairly
                power: slice.iter().sum(),
                flatness,
            })
        })
        .collect()
}

/// Spectral flatness of a band: geometric mean / arithmetic mean of power.
/// A pure tone puts all its power in a few bins -> close to 0.
/// Noise spreads it evenly -> high. For a single FFT of white noise the
/// expected value is about e^-0.5772 = 0.56, so that's our "fully noisy" point.
fn spectral_flatness(power: &[f32]) -> f32 {
    const EPS: f32 = 1e-12; // keeps ln() away from zero for silent bins
    let n = power.len() as f32;
    let arith = power.iter().sum::<f32>() / n;
    if arith <= EPS {
        return 1.0; // silence: treat as featureless noise
    }
    let geo = (power.iter().map(|p| (p + EPS).ln()).sum::<f32>() / n).exp();
    geo / arith
}

// ---------------------------------------------------------------------------
// Sound -> color mapping
// ---------------------------------------------------------------------------

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Maps a frequency (Hz) to its pitch class: 0 = C, 1 = C#, ... 11 = B.
/// Octave doesn't matter, so 110 Hz, 220 Hz and 440 Hz are all A (9).
fn freq_to_pitch_class(freq: f32) -> usize {
    // MIDI note number: A4 = 440 Hz = 69, one step per semitone
    let midi = 69.0 + 12.0 * (freq / 440.0).log2();
    (midi.round() as i32).rem_euclid(12) as usize
}

/// OKLCH hue of pure red, so that C is red.
const RED_HUE: f32 = 29.0;

/// Maps a pitch class to an OKLCH hue by walking the circle of fifths
/// (C, G, D, A, E, ...). Notes that sound good together sit next to
/// each other on the circle, so harmonious audio gives harmonious colors.
fn pitch_class_to_hue(pc: usize) -> f32 {
    let fifths_pos = (pc * 7) % 12; // 7 semitones = a perfect fifth
    (RED_HUE + fifths_pos as f32 * 30.0) % 360.0
}

/// Hue step between bands that share a note: big enough to see, smaller than
/// the 30 degrees between neighbouring notes.
const REPEAT_HUE_STEP: f32 = 18.0;

/// Hue offset for the nth band using the same note: 0, +18, -18, +36, ...
fn repeat_hue_offset(repeat: usize) -> f32 {
    let steps = repeat.div_ceil(2) as f32;
    if repeat % 2 == 1 {
        steps * REPEAT_HUE_STEP
    } else {
        -steps * REPEAT_HUE_STEP
    }
}

/// Bands this far below the loudest one (in dB) start losing their color,
/// and are fully grey at SILENT_DB. What's left down there is mostly FFT
/// leakage and rounding noise, not notes anyone can hear.
const FADE_DB: f32 = -50.0;
const SILENT_DB: f32 = -70.0;

/// How much to trust a band's note, from its share of the loudest band's
/// power: 1.0 = clearly audible, 0.0 = effectively silent.
fn audibility(power_ratio: f32) -> f32 {
    let db = 10.0 * power_ratio.max(1e-12).log10();
    ((db - SILENT_DB) / (FADE_DB - SILENT_DB)).clamp(0.0, 1.0)
}

/// A band only switches to a less dominant note if that note has at least
/// this fraction of the band's strongest note's power. Stops us inventing
/// colors from notes that are barely there (e.g. a single sine wave).
const DISTINCT_NOTE_MIN: f32 = 0.25;

/// In live mode, how much stronger a new note must be than a band's current
/// one before the band switches to it.
const NOTE_SWITCH_RATIO: f32 = 1.3;

/// Each band's note in the previous palette, so live mode can keep bands on
/// their note until another is clearly stronger. See [`pick_notes`].
#[derive(Debug, Default)]
pub struct NoteMemory(Vec<usize>);

/// Picks the strongest note in each band, preferring notes that earlier
/// bands haven't used yet. Without this, a song in one key tends to give
/// every band the same root note, and so the same hue.
///
/// Bands that aren't `audible` don't reserve their note, so leakage can't
/// push a real band off its strongest note.
///
/// With a `previous` note per band (live mode), a band keeps that note unless
/// the newly picked one has at least NOTE_SWITCH_RATIO times its power. When
/// two notes are nearly tied, tiny changes in the audio would otherwise flip
/// the band between them, and its hue by 30 degrees or more, many times a
/// second.
///
/// Returns each band's note and how many earlier audible bands share it.
fn pick_notes(
    chromas: &[[f32; 12]],
    audible: &[bool],
    previous: Option<&[usize]>,
) -> Vec<(usize, usize)> {
    // Notes from a palette with a different number of bands don't line up
    let previous = previous.filter(|p| p.len() == chromas.len());
    let mut uses = [0_usize; 12];
    chromas
        .iter()
        .zip(audible)
        .enumerate()
        .map(|(band, (chroma, &audible))| {
            let mut ranked: Vec<usize> = (0..12).collect();
            ranked.sort_by(|&a, &b| chroma[b].total_cmp(&chroma[a]));
            let top = ranked[0];
            if !audible {
                return (top, uses[top]);
            }
            let mut pick = ranked
                .iter()
                .copied()
                .take_while(|&pc| chroma[pc] >= chroma[top] * DISTINCT_NOTE_MIN)
                .find(|&pc| uses[pc] == 0)
                .unwrap_or(top);

            if let Some(&prev) = previous.map(|p| &p[band]) {
                let still_present = chroma[prev] >= chroma[top] * DISTINCT_NOTE_MIN;
                let free = uses[prev] == 0;
                let clearly_beaten = chroma[pick] >= chroma[prev] * NOTE_SWITCH_RATIO;
                if still_present && free && !clearly_beaten {
                    pick = prev;
                }
            }

            let repeat = uses[pick];
            uses[pick] += 1;
            (pick, repeat)
        })
        .collect()
}

const NOISE_FLATNESS: f32 = 0.56;

/// Maps flatness to tonality: 1.0 = pure tone, 0.0 = white noise.
fn tonality_from_flatness(flatness: f32) -> f32 {
    1.0 - (flatness / NOISE_FLATNESS).clamp(0.0, 1.0)
}

/// OKLCH chroma range, from noisy or inaudible bands to clear tones.
const MIN_CHROMA: f32 = 0.02;
const MAX_CHROMA: f32 = 0.20;

/// Below this loudness level (0.1 = -55 dBFS) we refuse to make a palette.
/// Typical mic self-noise in a quiet room sits around -60 to -70 dBFS.
const MIN_LEVEL: f32 = 0.1;

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Maps RMS to a 0-1 loudness level on a dB scale.
/// -60 dBFS (near silence) -> 0.0, -10 dBFS (very loud) -> 1.0.
fn level_from_rms(rms: f32) -> f32 {
    const FLOOR_DB: f32 = -60.0;
    const CEIL_DB: f32 = -10.0;
    let db = 20.0 * rms.max(1e-9).log10();
    ((db - FLOOR_DB) / (CEIL_DB - FLOOR_DB)).clamp(0.0, 1.0)
}

/// Loudness of `samples` from 0.0 (silence) to 1.0 (very loud), on the same
/// scale the palette uses. Empty input counts as silence.
pub fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    level_from_rms(rms(samples))
}

/// Converts OKLCH (l: 0-1, c: 0-~0.37, h: degrees) to linear-light sRGB.
/// Channels fall outside 0-1 when the color doesn't exist in sRGB.
/// Matrices are from https://bottosson.github.io/posts/oklab/
fn oklch_to_linear_rgb(l: f32, c: f32, h: f32) -> [f32; 3] {
    let (sin, cos) = h.to_radians().sin_cos();
    let (a, b) = (c * cos, c * sin);

    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);

    [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ]
}

/// Converts OKLCH to RGB (0-255 each). Colors too vivid for sRGB keep their
/// lightness and hue and lose just enough chroma to fit; clipping the
/// channels instead would shift both.
fn oklch_to_rgb(l: f32, c: f32, h: f32) -> Rgb {
    const EPS: f32 = 1e-4;
    let fits = |c: f32| {
        oklch_to_linear_rgb(l, c, h)
            .iter()
            .all(|v| (-EPS..=1.0 + EPS).contains(v))
    };

    let mut chroma = c;
    if !fits(c) {
        // Binary search for the largest chroma that fits (0 = grey always does)
        let (mut low, mut high) = (0.0, c);
        for _ in 0..16 {
            let mid = (low + high) / 2.0;
            if fits(mid) { low = mid } else { high = mid }
        }
        chroma = low;
    }

    let [r, g, b] = oklch_to_linear_rgb(l, chroma, h).map(|v| {
        let v = v.clamp(0.0, 1.0);
        let gamma = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (gamma * 255.0).round() as u8
    });
    (r, g, b)
}

/// Converts RGB (0-255 each) to OKLab [L, a, b], where straight-line blends
/// between colors look even.
pub fn rgb_to_oklab((r, g, b): Rgb) -> [f32; 3] {
    let linear = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (linear(r), linear(g), linear(b));

    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();

    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Converts OKLab [L, a, b] to RGB, fitting it into sRGB like [`oklch_to_rgb`].
pub fn oklab_to_rgb([l, a, b]: [f32; 3]) -> Rgb {
    oklch_to_rgb(l.clamp(0.0, 1.0), a.hypot(b), b.atan2(a).to_degrees())
}

/// Generates a palette of up to `n_colors` colors, one per frequency band,
/// ordered from bass to treble.
///
/// Hue comes from each band's dominant note (via the circle of fifths),
/// chroma (vividness) from how tonal vs noisy the band is, and lightness from
/// the overall loudness combined with how loud the band is relative to the
/// others. Colors are built in OKLCH, where equal lightness looks equally
/// bright whatever the hue.
///
/// Returns an error instead of a palette when the audio is too short or
/// too quiet to say anything meaningful (otherwise you'd get colors made
/// from mic hiss).
pub fn generate_palette(
    samples: &[f32],
    sample_rate: NonZero<u32>,
    n_colors: usize,
    debug: bool,
) -> Result<Vec<Rgb>, PaletteError> {
    build_palette(samples, sample_rate, n_colors, debug, None)
}

/// Like [`generate_palette`], but for a stream of overlapping audio: each
/// band sticks with its note from the previous call until another note is
/// clearly stronger, so the palette doesn't flicker.
pub fn generate_palette_with_memory(
    samples: &[f32],
    sample_rate: NonZero<u32>,
    n_colors: usize,
    memory: &mut NoteMemory,
) -> Result<Vec<Rgb>, PaletteError> {
    build_palette(samples, sample_rate, n_colors, false, Some(memory))
}

fn build_palette(
    samples: &[f32],
    sample_rate: NonZero<u32>,
    n_colors: usize,
    debug: bool,
    memory: Option<&mut NoteMemory>,
) -> Result<Vec<Rgb>, PaletteError> {
    // Need at least 0.1s of audio for the bass bands to have any FFT bins
    if samples.len() < (sample_rate.get() / 10) as usize {
        return Err(PaletteError::TooShort);
    }

    let level = level(samples);
    if level < MIN_LEVEL {
        return Err(PaletteError::TooQuiet { level });
    }

    let bands = bands(n_colors);
    // Bands too narrow for the FFT resolution (very short audio) are dropped
    let (bands, stats): (Vec<&(f32, f32)>, Vec<BandStats>) = bands
        .iter()
        .zip(analyze_bands(samples, sample_rate, &bands))
        .filter_map(|(band, s)| Some((band, s?)))
        .unzip();

    let max_power = stats.iter().map(|s| s.power).fold(0.0_f32, f32::max);
    let ratios: Vec<f32> = stats
        .iter()
        .map(|s| {
            if max_power > 0.0 {
                s.power / max_power
            } else {
                0.0
            }
        })
        .collect();

    let chromas: Vec<[f32; 12]> = stats.iter().map(|s| s.chroma).collect();
    let audible: Vec<bool> = ratios.iter().map(|&r| audibility(r) > 0.0).collect();
    let previous = memory.as_deref().map(|m| m.0.as_slice());
    let notes = pick_notes(&chromas, &audible, previous);
    if let Some(memory) = memory {
        memory.0 = notes.iter().map(|&(note, _)| note).collect();
    }

    if debug {
        eprintln!(
            "level: {level:.2} (rms {:.4}), {:.1}s at {} Hz",
            rms(samples),
            samples.len() as f32 / sample_rate.get() as f32,
            sample_rate
        );
        for (((band, s), &(note, _)), &ratio) in bands.iter().zip(&stats).zip(&notes).zip(&ratios) {
            eprintln!(
                "{:>5.0}-{:<5.0} Hz: peak {:>5.0} Hz, note {:<2}, power {:.2e}, flatness {:.3}, audible {:.2}",
                band.0,
                band.1,
                s.peak_freq,
                NOTE_NAMES[note],
                s.power,
                s.flatness,
                audibility(ratio)
            );
        }
    }

    let palette = stats
        .iter()
        .zip(&notes)
        .zip(&ratios)
        .map(|((s, &(note, repeat)), &ratio)| {
            let hue = pitch_class_to_hue(note) + repeat_hue_offset(repeat);
            // Overall loudness sets how bright the palette can get; each band's
            // share of the power scales it down from there. powf(0.25)
            // compresses the range so quiet bands stay visible.
            // Capped at 0.85 so the loudest band doesn't wash out to white.
            let lightness = 0.25 + 0.6 * level * ratio.powf(0.25);
            let vividness = tonality_from_flatness(s.flatness) * audibility(ratio);
            let chroma = MIN_CHROMA + (MAX_CHROMA - MIN_CHROMA) * vividness;

            oklch_to_rgb(lightness, chroma, hue)
        })
        .collect();

    Ok(palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn sr() -> NonZero<u32> {
        NonZero::new(SR).unwrap()
    }

    fn sine(freq: f32, secs: f32) -> Vec<f32> {
        let n = (SR as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * PI * freq * i as f32 / SR as f32).sin())
            .collect()
    }

    /// Deterministic white noise in [-1, 1] (xorshift, no rand crate needed)
    fn noise(secs: f32) -> Vec<f32> {
        let mut x: u32 = 0x1234_5678;
        (0..(SR as f32 * secs) as usize)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect()
    }

    fn scaled(samples: Vec<f32>, amp: f32) -> Vec<f32> {
        samples.into_iter().map(|s| s * amp).collect()
    }

    /// Stats for a single 250-2000 Hz band
    fn mid_band(samples: &[f32]) -> BandStats {
        analyze_bands(samples, sr(), &[(250.0, 2000.0)])
            .pop()
            .flatten()
            .expect("band should have bins")
    }

    fn top_note(chroma: &[f32; 12]) -> usize {
        (0..12)
            .max_by(|&a, &b| chroma[a].total_cmp(&chroma[b]))
            .unwrap()
    }

    // --- bands & spectrum ---

    #[test]
    fn bands_cover_the_range_contiguously() {
        let b = bands(5);
        assert_eq!(b.len(), 5);
        assert!((b[0].0 - MIN_HZ).abs() < 1e-3);
        assert!((b[4].1 - MAX_HZ).abs() < 1e-1);
        for pair in b.windows(2) {
            assert!((pair[0].1 - pair[1].0).abs() < 1e-3);
        }
    }

    #[test]
    fn sine_440hz_peaks_at_440_and_is_note_a() {
        let s = mid_band(&sine(440.0, 1.0));
        assert!(
            (s.peak_freq - 440.0).abs() < 2.0,
            "peak was {} Hz",
            s.peak_freq
        );
        assert_eq!(NOTE_NAMES[top_note(&s.chroma)], "A");
    }

    #[test]
    fn long_audio_uses_multiple_windows() {
        // 10s at 48kHz = 480k samples, several 64k windows. Still finds A.
        let s = mid_band(&sine(440.0, 10.0));
        assert!(
            (s.peak_freq - 440.0).abs() < 1.0,
            "peak was {} Hz",
            s.peak_freq
        );
    }

    #[test]
    fn stereo_without_downmix_halves_frequencies() {
        // Documents the v0.1 bug: interleaved stereo treated as mono
        let interleaved: Vec<f32> = sine(440.0, 1.0).into_iter().flat_map(|s| [s, s]).collect();
        let s = analyze_bands(&interleaved, sr(), &[(20.0, 250.0)])
            .pop()
            .flatten()
            .unwrap();
        assert!(
            (s.peak_freq - 220.0).abs() < 2.0,
            "peak was {} Hz",
            s.peak_freq
        );
    }

    #[test]
    fn sine_is_tonal_noise_is_flat() {
        let tone = mid_band(&sine(440.0, 3.0)).flatness;
        let hiss = mid_band(&noise(3.0)).flatness;
        assert!(tone < 0.05, "sine flatness was {tone}");
        assert!(hiss > 0.4, "noise flatness was {hiss}");
        assert!(tonality_from_flatness(tone) > 0.9);
        assert!(tonality_from_flatness(hiss) < 0.3);
    }

    // --- notes & hues ---

    #[test]
    fn pitch_classes() {
        assert_eq!(freq_to_pitch_class(440.0), 9); // A4
        assert_eq!(freq_to_pitch_class(110.0), 9); // A2, octave ignored
        assert_eq!(freq_to_pitch_class(261.63), 0); // C4
        assert_eq!(freq_to_pitch_class(392.0), 7); // G4
        assert_eq!(freq_to_pitch_class(27.5), 9); // A0, low edge of piano
    }

    #[test]
    fn circle_of_fifths_hues() {
        assert_eq!(pitch_class_to_hue(0), RED_HUE); // C
        assert_eq!(pitch_class_to_hue(7), RED_HUE + 30.0); // G, one fifth up
        assert_eq!(pitch_class_to_hue(2), RED_HUE + 60.0); // D, two fifths up
        assert_eq!(pitch_class_to_hue(5), RED_HUE + 330.0); // F, one fifth down
    }

    #[test]
    fn bands_prefer_distinct_notes() {
        // A (9) strongest, E (4) also clearly present
        let mut chroma = [0.0; 12];
        chroma[9] = 1.0;
        chroma[4] = 0.6;
        assert_eq!(
            pick_notes(&[chroma; 2], &[true; 2], None),
            vec![(9, 0), (4, 0)]
        );
    }

    #[test]
    fn faint_notes_are_not_promoted() {
        // E is too weak to count, so the second band repeats A
        let mut chroma = [0.0; 12];
        chroma[9] = 1.0;
        chroma[4] = 0.1;
        assert_eq!(
            pick_notes(&[chroma; 2], &[true; 2], None),
            vec![(9, 0), (9, 1)]
        );
    }

    #[test]
    fn inaudible_bands_do_not_reserve_notes() {
        let mut chroma = [0.0; 12];
        chroma[9] = 1.0;
        chroma[4] = 0.6;
        assert_eq!(
            pick_notes(&[chroma; 2], &[false, true], None),
            vec![(9, 0), (9, 0)]
        );
    }

    #[test]
    fn bands_stick_with_their_note_through_near_ties() {
        // E has edged ahead of A, but by less than NOTE_SWITCH_RATIO
        let mut chroma = [0.0; 12];
        chroma[4] = 1.0;
        chroma[9] = 0.9;
        assert_eq!(pick_notes(&[chroma], &[true], None), vec![(4, 0)]);
        assert_eq!(pick_notes(&[chroma], &[true], Some(&[9])), vec![(9, 0)]);
    }

    #[test]
    fn bands_switch_when_another_note_is_clearly_stronger() {
        let mut chroma = [0.0; 12];
        chroma[4] = 1.0;
        chroma[9] = 0.7; // E is 1.43x A
        assert_eq!(pick_notes(&[chroma], &[true], Some(&[9])), vec![(4, 0)]);
        chroma[9] = 0.0; // A is gone entirely
        assert_eq!(pick_notes(&[chroma], &[true], Some(&[9])), vec![(4, 0)]);
    }

    #[test]
    fn sticking_does_not_steal_a_note_from_a_lower_band() {
        // E and A nearly tied: both bands keep their notes
        let mut chroma = [0.0; 12];
        chroma[4] = 1.0;
        chroma[9] = 0.85;
        assert_eq!(
            pick_notes(&[chroma; 2], &[true; 2], Some(&[9, 4])),
            vec![(9, 0), (4, 0)]
        );
        // A vanishes from band 0, which takes E; band 1 must give E up
        let mut low = chroma;
        low[9] = 0.0;
        assert_eq!(
            pick_notes(&[low, chroma], &[true; 2], Some(&[9, 4])),
            vec![(4, 0), (9, 0)]
        );
    }

    #[test]
    fn memory_from_a_different_band_count_is_ignored() {
        let mut chroma = [0.0; 12];
        chroma[4] = 1.0;
        chroma[9] = 0.9;
        assert_eq!(pick_notes(&[chroma], &[true], Some(&[9, 9])), vec![(4, 0)]);
    }

    #[test]
    fn repeated_notes_alternate_around_the_hue() {
        let offsets: Vec<f32> = (0..5).map(repeat_hue_offset).collect();
        assert_eq!(offsets, vec![0.0, 18.0, -18.0, 36.0, -36.0]);
    }

    #[test]
    fn audibility_fades_between_thresholds() {
        assert_eq!(audibility(1.0), 1.0);
        assert_eq!(audibility(1e-4), 1.0); // -40 dB, quiet treble in a real mix
        assert!((audibility(1e-6) - 0.5).abs() < 1e-3); // -60 dB, halfway
        assert_eq!(audibility(1e-9), 0.0);
        assert_eq!(audibility(0.0), 0.0);
    }

    // --- color conversion ---

    #[test]
    fn oklab_round_trips_rgb() {
        for rgb in [
            (0, 0, 0),
            (255, 255, 255),
            (255, 0, 0),
            (12, 200, 90),
            (91, 125, 149),
        ] {
            let back = oklab_to_rgb(rgb_to_oklab(rgb));
            let off = rgb
                .0
                .abs_diff(back.0)
                .max(rgb.1.abs_diff(back.1))
                .max(rgb.2.abs_diff(back.2));
            assert!(off <= 1, "{rgb:?} -> {back:?}");
        }
        let white = rgb_to_oklab((255, 255, 255));
        assert!(
            (white[0] - 1.0).abs() < 1e-3 && white[1].abs() < 1e-3,
            "{white:?}"
        );
    }

    #[test]
    fn oklch_matches_known_srgb_colors() {
        let close = |a: Rgb, b: Rgb| {
            a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1 && a.2.abs_diff(b.2) <= 1
        };
        assert!(close(oklch_to_rgb(0.0, 0.0, 0.0), (0, 0, 0)));
        assert!(close(oklch_to_rgb(1.0, 0.0, 0.0), (255, 255, 255)));
        let red = oklch_to_rgb(0.62796, 0.25768, 29.234);
        assert!(close(red, (255, 0, 0)), "got {red:?}");
        let blue = oklch_to_rgb(0.45201, 0.31321, 264.052);
        assert!(close(blue, (0, 0, 255)), "got {blue:?}");
    }

    #[test]
    fn same_lightness_looks_equally_bright_for_every_note() {
        // WCAG luminance is a rough stand-in for perceived brightness. With
        // HSL, yellow came out several times more luminous than blue.
        let luminance = |(r, g, b): Rgb| {
            let lin = |v: u8| (v as f32 / 255.0).powf(2.2);
            0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
        };
        let lums: Vec<f32> = (0..12)
            .map(|pc| luminance(oklch_to_rgb(0.7, MAX_CHROMA, pitch_class_to_hue(pc))))
            .collect();
        let max = lums.iter().copied().fold(f32::MIN, f32::max);
        let min = lums.iter().copied().fold(f32::MAX, f32::min);
        assert!(max / min < 1.6, "luminances {lums:?}");
    }

    // --- loudness ---

    #[test]
    fn loudness_levels() {
        assert_eq!(level_from_rms(0.0), 0.0); // silence
        assert_eq!(level_from_rms(0.001), 0.0); // -60 dBFS
        assert_eq!(level_from_rms(1.0), 1.0); // full scale
        let mid = level_from_rms(0.01); // -40 dBFS
        assert!((mid - 0.4).abs() < 1e-4, "got {mid}");
    }

    // --- whole palette ---

    #[test]
    fn palette_has_requested_size() {
        let audio = scaled(noise(3.0), 0.3);
        for n in [1, 3, 5, 8, 12] {
            assert_eq!(generate_palette(&audio, sr(), n, false).unwrap().len(), n);
        }
    }

    #[test]
    fn bands_sharing_a_note_get_different_colors() {
        // A2, A4 and A6, equally loud: one A in each of the three bands
        let audio: Vec<f32> = sine(110.0, 3.0)
            .iter()
            .zip(sine(440.0, 3.0))
            .zip(sine(1760.0, 3.0))
            .map(|((a, b), c)| (a + b + c) * 0.2)
            .collect();
        let p = generate_palette(&audio, sr(), 3, false).unwrap();
        assert!(p[0] != p[1] && p[1] != p[2] && p[0] != p[2], "{p:?}");
    }

    #[test]
    fn inaudible_bands_are_nearly_grey() {
        // Only the middle of 5 bands has any sound in it
        let p = generate_palette(&scaled(sine(440.0, 3.0), 0.3), sr(), 5, false).unwrap();
        let spread = |(r, g, b): Rgb| r.max(g).max(b) - r.min(g).min(b);
        assert!(spread(p[2]) > 80, "{p:?}");
        for i in [0, 4] {
            assert!(spread(p[i]) < 30, "band {i} of {p:?}");
        }
    }

    #[test]
    fn same_input_gives_same_palette() {
        let audio = scaled(sine(440.0, 2.0), 0.3);
        let a = generate_palette(&audio, sr(), 5, false).unwrap();
        let b = generate_palette(&audio, sr(), 5, false).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn louder_audio_gives_lighter_palette() {
        let brightness = |amp: f32| -> u32 {
            generate_palette(&scaled(sine(440.0, 1.0), amp), sr(), 5, false)
                .unwrap()
                .iter()
                .map(|&(r, g, b)| r as u32 + g as u32 + b as u32)
                .sum()
        };
        assert!(brightness(0.5) > brightness(0.01));
    }

    #[test]
    fn silence_is_rejected() {
        let err = generate_palette(&vec![0.0; SR as usize], sr(), 5, false).unwrap_err();
        assert!(err.to_string().contains("too quiet"), "got: {err}");
    }

    #[test]
    fn faint_hiss_is_rejected() {
        // Noise at roughly -70 dBFS, like a mic in a silent room
        assert!(generate_palette(&scaled(noise(1.0), 0.0005), sr(), 5, false).is_err());
    }

    #[test]
    fn quiet_but_real_sound_is_accepted() {
        // -43 dBFS sine: quiet, but well above the noise floor
        assert!(generate_palette(&scaled(sine(440.0, 1.0), 0.01), sr(), 5, false).is_ok());
    }

    #[test]
    fn too_short_is_rejected() {
        let err = generate_palette(&sine(440.0, 0.01), sr(), 5, false).unwrap_err();
        assert!(err.to_string().contains("too short"), "got: {err}");
    }
}
