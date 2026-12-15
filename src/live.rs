use std::{
    error::Error,
    fmt::Write as _,
    io::{IsTerminal, Write, stderr, stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    art::{self, Oklab},
    audio::{self, LiveSource},
    colors::{self, PaletteError, Rgb},
    output::{self, ColorMode, Format},
};

/// How often the palette is recomputed from the audio.
const ANALYZE_EVERY: Duration = Duration::from_millis(250);

/// How often the ASCII art is redrawn, so its gradient flows smoothly.
/// The swatch view and piped output only change when the palette does, so
/// they update at ANALYZE_EVERY.
const ART_FRAME_EVERY: Duration = Duration::from_millis(50);

/// Seconds for the art's gradient to flow once all the way around.
const FLOW_PERIOD_SECS: f32 = 8.0;

/// Audio needed before the first palette. Less than this and the bass bands
/// are too coarse to say much.
const MIN_AUDIO_SECS: usize = 1;

/// Width of the level meter in the status line, in characters.
const METER_WIDTH: usize = 10;

/// Per ANALYZE_EVERY, shown colors move this fraction of the way to the
/// latest palette, so a change fades in over about a second (82% after 1s).
const FADE: f32 = 0.35;

/// Colors this close to their target (in OKLab) jump the rest of the way.
/// Without it a fade would keep nudging the last RGB digit for many updates.
const SNAP_DISTANCE: f32 = 0.002;

/// The art starts out grey and the first palette fades in from it.
const START_GREY: Rgb = (128, 128, 128);

const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";

/// What live mode shows in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The "acolor" wordmark with the palette flowing across it
    Art,
    /// Color swatches with their hex codes
    Swatches,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Still collecting the first second of audio
    Listening,
    /// The palette on screen matches what the mic hears now
    Live,
    /// Too quiet to analyze; the last palette (if any) stays on screen
    TooQuiet,
}

/// Shows the terminal cursor again when dropped, however live mode ends.
struct CursorGuard;

impl Drop for CursorGuard {
    fn drop(&mut self) {
        print!("{SHOW_CURSOR}");
        let _ = stdout().flush();
    }
}

/// Listens to `source` until Ctrl-C, keeping a palette made from the
/// last `window_secs` seconds of audio.
///
/// Two things keep the palette steady: bands keep their note through near
/// ties (see [`colors::generate_palette_with_memory`]), and the colors on
/// screen fade toward each new palette instead of jumping (see [`fade`]).
///
/// In a terminal it redraws in place: the art or swatches, then a status
/// line. When stdout is piped, it prints one line of space-separated hex
/// codes each time the shown palette changes, for other programs to consume.
pub fn run(
    n_colors: usize,
    source: &LiveSource,
    window_secs: u8,
    view: View,
) -> Result<(), Box<dyn Error>> {
    let mut mic = audio::start_live(source)?;
    let sample_rate = mic.sample_rate;
    let window_len = window_secs as usize * sample_rate.get() as usize;
    let min_len = (MIN_AUDIO_SECS * sample_rate.get() as usize).min(window_len);

    let running = Arc::new(AtomicBool::new(true));
    {
        let running = running.clone();
        // Fails only if a handler is already set; Ctrl-C then still exits,
        // just without the cleanup, so it's not worth stopping for
        let _ = ctrlc::set_handler(move || running.store(false, Ordering::SeqCst));
    }

    let tty = stdout().is_terminal();
    let _cursor = tty.then(|| {
        print!("{HIDE_CURSOR}");
        CursorGuard
    });
    if !tty && stderr().is_terminal() {
        eprintln!("Listening... press Ctrl-C to stop");
    }

    let animate = tty && view == View::Art;
    let frame_every = if animate {
        ART_FRAME_EVERY
    } else {
        ANALYZE_EVERY
    };
    let frames_per_analysis = (ANALYZE_EVERY.as_millis() / frame_every.as_millis()).max(1) as u64;
    // Same overall fade speed whatever the frame rate
    let fade_per_frame = 1.0 - (1.0 - FADE).powf(1.0 / frames_per_analysis as f32);
    let mode = ColorMode::detect();

    let mut out = stdout().lock();
    let mut buffer: Vec<f32> = Vec::with_capacity(window_len * 2);
    let mut memory = colors::NoteMemory::default();
    let mut state = State::Listening;
    let mut level = 0.0;
    // The latest analyzed palette, and the colors currently on screen
    let mut target: Option<Vec<Rgb>> = None;
    let mut shown: Option<Vec<Oklab>> =
        animate.then(|| vec![colors::rgb_to_oklab(START_GREY); n_colors]);
    let mut palette: Option<Vec<Rgb>> = None;
    let mut drawn_lines = 0;
    let start = Instant::now();
    let mut next_frame = start;
    let mut frame: u64 = 0;

    while running.load(Ordering::SeqCst) {
        if let Some(wait) = next_frame.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        next_frame += frame_every;

        if frame.is_multiple_of(frames_per_analysis) {
            let before = buffer.len();
            mic.drain_into(&mut buffer)?;
            // The meter shows just the newest audio, so it reacts instantly
            level = colors::level(&buffer[before..]);
            keep_last(&mut buffer, window_len);

            state = if buffer.len() < min_len {
                State::Listening
            } else {
                match colors::generate_palette_with_memory(
                    &buffer,
                    sample_rate,
                    n_colors,
                    &mut memory,
                ) {
                    Ok(new) => {
                        target = Some(new);
                        State::Live
                    }
                    Err(PaletteError::TooQuiet { .. }) => State::TooQuiet,
                    Err(PaletteError::TooShort) => State::Listening,
                }
            };
        }
        frame += 1;

        // Keep fading toward the last palette even while it's too quiet
        if let Some(target) = &target {
            let next = fade(shown.take(), target, fade_per_frame);
            let rgb: Vec<Rgb> = next.iter().map(|&c| colors::oklab_to_rgb(c)).collect();
            if !tty && palette.as_ref() != Some(&rgb) {
                writeln!(out, "{}", hex_line(&rgb))?;
                out.flush()?;
            }
            shown = Some(next);
            palette = Some(rgb);
        }

        if tty {
            let cols = output::terminal_cols();
            let phase = start.elapsed().as_secs_f32() / FLOW_PERIOD_SECS;
            let body = match view {
                View::Art => art_body(shown.as_deref(), palette.as_deref(), phase, cols, mode),
                View::Swatches => palette
                    .as_deref()
                    .map(|p| output::render(p, Format::Term))
                    .unwrap_or_default(),
            };
            let status = status_line(state, level, source.label(), window_secs, palette.is_some());
            let (sequence, lines) = redraw(&format!("{body}{status}\n"), drawn_lines);
            out.write_all(sequence.as_bytes())?;
            out.flush()?;
            drawn_lines = lines;
        }
    }
    Ok(())
}

/// The art view above the status line: the wordmark, then the palette's hex
/// codes. Falls back to the swatches when the terminal is too narrow.
fn art_body(
    shown: Option<&[Oklab]>,
    palette: Option<&[Rgb]>,
    phase: f32,
    cols: usize,
    mode: ColorMode,
) -> String {
    let Some(shown) = shown else {
        return String::new();
    };
    let Some(art) = art::render(shown, phase, cols, mode) else {
        return palette
            .map(|p| output::render_swatches(p, cols, mode))
            .unwrap_or_default();
    };
    let hex_row = palette
        .map(|p| art::hex_row(p, cols, mode))
        .unwrap_or_default();
    format!("\n{art}\n{hex_row}\n\n")
}

/// Drops the oldest samples so at most `len` remain.
fn keep_last(buffer: &mut Vec<f32>, len: usize) {
    if buffer.len() > len {
        buffer.drain(..buffer.len() - len);
    }
}

/// Moves each shown color `amount` (0-1) of the way toward its target,
/// blending in OKLab so the in-between colors look natural (an RGB blend
/// from blue to yellow passes through grey). The first palette, or one with
/// a different number of colors, is shown as is.
fn fade(shown: Option<Vec<Oklab>>, target: &[Rgb], amount: f32) -> Vec<Oklab> {
    let target: Vec<Oklab> = target.iter().map(|&c| colors::rgb_to_oklab(c)).collect();
    match shown {
        Some(shown) if shown.len() == target.len() => shown
            .iter()
            .zip(&target)
            .map(|(s, t)| {
                let distance = s
                    .iter()
                    .zip(t)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f32>()
                    .sqrt();
                if distance < SNAP_DISTANCE {
                    *t
                } else {
                    [0, 1, 2].map(|i| s[i] + (t[i] - s[i]) * amount)
                }
            })
            .collect(),
        _ => target,
    }
}

/// "#rrggbb #rrggbb ..." for piped output.
fn hex_line(palette: &[Rgb]) -> String {
    output::render(palette, Format::Hex)
        .lines()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A bar like "██████░░░░" for a 0-1 level.
fn meter(level: f32) -> String {
    let filled = (level.clamp(0.0, 1.0) * METER_WIDTH as f32).round() as usize;
    "█".repeat(filled) + &"░".repeat(METER_WIDTH - filled)
}

/// The line at the bottom, e.g.
/// "  ● live  ██████░░░░  playback · 3s window · Ctrl-C to stop"
fn status_line(
    state: State,
    level: f32,
    source: &str,
    window_secs: u8,
    has_palette: bool,
) -> String {
    const DIM: &str = "\x1b[2m";
    const RESET: &str = "\x1b[0m";
    let label = match state {
        State::Listening => "◌ listening...",
        State::Live => "● live",
        State::TooQuiet if has_palette => "○ too quiet, holding the last palette",
        State::TooQuiet => "○ too quiet",
    };
    let mut line = String::new();
    write!(
        line,
        "  {label}  {}  {DIM}{source} · {window_secs}s window · Ctrl-C to stop{RESET}",
        meter(level)
    )
    .unwrap();
    line
}

/// Builds the escape sequence that replaces the previous frame, which was
/// `prev_lines` lines tall, with `frame`. Returns it with the new height.
///
/// The cursor moves back up to the start of the old frame and each line is
/// overwritten and cleared to its end, instead of clearing the whole frame
/// first, so nothing flickers.
fn redraw(frame: &str, prev_lines: usize) -> (String, usize) {
    let mut sequence = String::new();
    if prev_lines > 0 {
        write!(sequence, "\x1b[{prev_lines}F").unwrap(); // up N lines, column 1
    }
    let mut lines = 0;
    for line in frame.lines() {
        sequence.push_str(line);
        sequence.push_str("\x1b[K\n"); // clear what's left of the old line
        lines += 1;
    }
    sequence.push_str("\x1b[J"); // clear leftovers from a taller old frame
    (sequence, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_palette_is_shown_immediately() {
        let shown = fade(None, &[(255, 0, 0)], FADE);
        assert_eq!(colors::oklab_to_rgb(shown[0]), (255, 0, 0));
    }

    #[test]
    fn colors_fade_toward_the_new_palette_and_arrive() {
        let red = vec![(255, 0, 0)];
        let blue = [(0, 0, 255)];
        let mut shown = fade(None, &red, FADE);
        let start = shown[0];

        shown = fade(Some(shown), &blue, FADE);
        let after_one = colors::oklab_to_rgb(shown[0]);
        assert!(
            after_one != (255, 0, 0) && after_one != (0, 0, 255),
            "{after_one:?}"
        );
        // Moved FADE of the way in OKLab
        let target = colors::rgb_to_oklab((0, 0, 255));
        for i in 0..3 {
            let expected = start[i] + (target[i] - start[i]) * FADE;
            assert!((shown[0][i] - expected).abs() < 1e-5);
        }

        for _ in 0..30 {
            shown = fade(Some(shown), &blue, FADE);
        }
        assert_eq!(shown[0], target, "snapped onto the target");
    }

    #[test]
    fn fade_speed_does_not_depend_on_frame_rate() {
        // 5 art frames at the per-frame amount = 1 analysis step at FADE
        let per_frame = 1.0 - (1.0 - FADE).powf(1.0 / 5.0);
        let red = [(255, 0, 0)];
        let blue = [(0, 0, 255)];
        let mut fast = fade(None, &red, FADE);
        for _ in 0..5 {
            fast = fade(Some(fast), &blue, per_frame);
        }
        let slow = fade(Some(fade(None, &red, FADE)), &blue, FADE);
        for i in 0..3 {
            assert!(
                (fast[0][i] - slow[0][i]).abs() < 1e-4,
                "{fast:?} vs {slow:?}"
            );
        }
    }

    #[test]
    fn palette_size_change_skips_the_fade() {
        let shown = fade(None, &[(255, 0, 0)], FADE);
        let next = fade(Some(shown), &[(0, 0, 255), (0, 255, 0)], FADE);
        assert_eq!(next.len(), 2);
        assert_eq!(colors::oklab_to_rgb(next[0]), (0, 0, 255));
    }

    #[test]
    fn art_view_layout() {
        let shown = [colors::rgb_to_oklab((200, 60, 60))];
        let palette = [(200, 60, 60)];
        let body = art_body(Some(&shown), Some(&palette), 0.0, 80, ColorMode::TrueColor);
        // blank, 5 art lines, blank, hex row, blank
        assert_eq!(body.lines().count(), 9, "{body:?}");
        assert!(body.contains("#c83c3c"));
        // Too narrow for any art: swatches instead
        let narrow = art_body(Some(&shown), Some(&palette), 0.0, 30, ColorMode::TrueColor);
        assert!(
            !narrow.contains('▀') && narrow.contains("#c83c3c"),
            "{narrow:?}"
        );
        // Nothing to show yet
        assert_eq!(art_body(None, None, 0.0, 80, ColorMode::TrueColor), "");
    }

    #[test]
    fn grey_art_shows_before_the_first_palette() {
        let grey = [colors::rgb_to_oklab(START_GREY); 5];
        let body = art_body(Some(&grey), None, 0.0, 80, ColorMode::TrueColor);
        assert!(body.contains('█') && !body.contains('#'), "{body:?}");
    }

    #[test]
    fn buffer_keeps_only_the_newest_samples() {
        let mut buffer: Vec<f32> = (0..10).map(|i| i as f32).collect();
        keep_last(&mut buffer, 4);
        assert_eq!(buffer, vec![6.0, 7.0, 8.0, 9.0]);
        keep_last(&mut buffer, 10);
        assert_eq!(buffer.len(), 4);
    }

    #[test]
    fn piped_line_is_space_separated_hex() {
        assert_eq!(hex_line(&[(255, 0, 128), (16, 32, 48)]), "#ff0080 #102030");
    }

    #[test]
    fn meter_fills_with_level() {
        assert_eq!(meter(0.0), "░░░░░░░░░░");
        assert_eq!(meter(0.5), "█████░░░░░");
        assert_eq!(meter(1.0), "██████████");
        assert_eq!(meter(7.0), "██████████"); // clamped
    }

    #[test]
    fn status_says_what_is_happening() {
        assert!(status_line(State::Listening, 0.0, "mic", 3, false).contains("listening"));
        let live = status_line(State::Live, 0.5, "playback", 3, true);
        assert!(
            live.contains("● live") && live.contains("playback · 3s window"),
            "{live}"
        );
        assert!(
            status_line(State::TooQuiet, 0.0, "mic", 3, true).contains("holding the last palette")
        );
        assert!(!status_line(State::TooQuiet, 0.0, "mic", 3, false).contains("holding"));
    }

    #[test]
    fn first_frame_does_not_move_the_cursor_up() {
        let (sequence, lines) = redraw("a\nb\n", 0);
        assert_eq!(sequence, "a\x1b[K\nb\x1b[K\n\x1b[J");
        assert_eq!(lines, 2);
    }

    #[test]
    fn later_frames_overwrite_the_previous_one() {
        let (sequence, lines) = redraw("\nswatches\nstatus\n", 2);
        assert!(sequence.starts_with("\x1b[2F"), "{sequence:?}");
        assert!(sequence.ends_with("\x1b[J"));
        assert_eq!(lines, 3); // the blank first line counts too
    }
}
