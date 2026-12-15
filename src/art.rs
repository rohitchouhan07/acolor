use std::fmt::Write as _;

use crate::{
    colors::{self, Rgb},
    output::{self, ColorMode},
};

/// A color in OKLab: [lightness, a, b].
pub type Oklab = [f32; 3];

// ---------------------------------------------------------------------------
// The "acolor" wordmark
// ---------------------------------------------------------------------------

/// 5-pixel-tall lowercase letters, '#' = filled.
const LETTERS: [&[&str; 5]; 6] = [
    // a
    &[".###.", "....#", ".####", "#...#", ".####"],
    // c
    &[".####", "#....", "#....", "#....", ".####"],
    // o
    &[".###.", "#...#", "#...#", "#...#", ".###."],
    // l (a curved tail; with serifs it reads as a 1)
    &["#..", "#..", "#..", "#..", ".##"],
    // o
    &[".###.", "#...#", "#...#", "#...#", ".###."],
    // r
    &["#.##.", "##..#", "#....", "#....", "#...."],
];

/// Empty pixel columns between letters.
const LETTER_GAP: usize = 1;

/// The wordmark as rows of pixels, true = filled.
fn wordmark() -> Vec<Vec<bool>> {
    (0..5)
        .map(|row| {
            let mut pixels = Vec::new();
            for (i, letter) in LETTERS.iter().enumerate() {
                if i > 0 {
                    pixels.extend(std::iter::repeat_n(false, LETTER_GAP));
                }
                pixels.extend(letter[row].chars().map(|c| c == '#'));
            }
            pixels
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Flowing gradient
// ---------------------------------------------------------------------------

/// How far the gradient leans: each pixel row down shifts it this fraction
/// of a full cycle, so the colors flow in diagonal bands.
const DIAGONAL: f32 = 0.03;

/// Art pixels are never darker than this (OKLab lightness), so the darkest
/// palette colors don't vanish into a dark terminal background.
const MIN_LIGHTNESS: f32 = 0.4;

/// Smooth 0-1 ease, so each color lingers before blending into the next.
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Samples a gradient that runs through every palette color and back to the
/// first, at position `p` (any number; it wraps around every 1.0). Looping
/// back means the gradient can scroll forever without a seam.
fn sample_loop(palette: &[Oklab], p: f32) -> Oklab {
    let n = palette.len();
    if n == 1 {
        return palette[0];
    }
    let t = p.rem_euclid(1.0) * n as f32;
    let i = (t.floor() as usize).min(n - 1);
    let f = smoothstep(t - i as f32);
    let (a, b) = (palette[i], palette[(i + 1) % n]);
    [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * f)
}

/// Color of the art pixel at (`x`, `y`) when the flow is at `phase`
/// (in cycles; it increases over time to move the colors along).
fn pixel_color(palette: &[Oklab], x: usize, y: usize, width: usize, phase: f32) -> Rgb {
    let p = x as f32 / width as f32 + y as f32 * DIAGONAL - phase;
    let [l, a, b] = sample_loop(palette, p);
    colors::oklab_to_rgb([l.max(MIN_LIGHTNESS), a, b])
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

const RESET: &str = "\x1b[0m";

/// Renders the wordmark colored by a flowing gradient through `palette`,
/// centered in `cols` columns. Uses the large version (each pixel 2 columns
/// by 1 line, which looks square) when it fits, otherwise a compact one
/// (half-block characters, half the size). Returns None if neither fits.
pub fn render(palette: &[Oklab], phase: f32, cols: usize, mode: ColorMode) -> Option<String> {
    if palette.is_empty() {
        return None;
    }
    let pixels = wordmark();
    let width = pixels[0].len();

    // Leave at least a 2-column margin each side
    if cols >= width * 2 + 4 {
        Some(render_large(&pixels, palette, phase, cols, mode))
    } else if cols >= width + 4 {
        Some(render_compact(&pixels, palette, phase, cols, mode))
    } else {
        None
    }
}

/// One line per pixel row, "██" per pixel.
fn render_large(
    pixels: &[Vec<bool>],
    palette: &[Oklab],
    phase: f32,
    cols: usize,
    mode: ColorMode,
) -> String {
    let width = pixels[0].len();
    let pad = " ".repeat((cols - width * 2) / 2);
    let mut out = String::new();
    for (y, row) in pixels.iter().enumerate() {
        let cells = row.iter().enumerate().map(|(x, &on)| {
            on.then(|| pixel_color(palette, x, y, width, phase))
                .map(|c| (c, "██"))
                .unwrap_or(((0, 0, 0), "  "))
        });
        push_line(&mut out, &pad, cells, row, mode);
    }
    out
}

/// Two pixel rows per line using ▀ ▄ █, one column per pixel.
fn render_compact(
    pixels: &[Vec<bool>],
    palette: &[Oklab],
    phase: f32,
    cols: usize,
    mode: ColorMode,
) -> String {
    let width = pixels[0].len();
    let pad = " ".repeat((cols - width) / 2);
    let empty = vec![false; width];
    let mut out = String::new();
    for y in (0..pixels.len()).step_by(2) {
        let top = &pixels[y];
        let bottom = pixels.get(y + 1).unwrap_or(&empty);
        let filled: Vec<bool> = top.iter().zip(bottom).map(|(&t, &b)| t || b).collect();
        let cells = (0..width).map(|x| {
            let glyph = match (top[x], bottom[x]) {
                (true, true) => "█",
                (true, false) => "▀",
                (false, true) => "▄",
                (false, false) => " ",
            };
            (pixel_color(palette, x, y, width, phase), glyph)
        });
        push_line(&mut out, &pad, cells, &filled, mode);
    }
    out
}

/// Appends one line of colored cells, only switching color when it changes.
fn push_line(
    out: &mut String,
    pad: &str,
    cells: impl Iterator<Item = (Rgb, &'static str)>,
    filled: &[bool],
    mode: ColorMode,
) {
    out.push_str(pad);
    let mut current = None;
    for ((color, glyph), &on) in cells.zip(filled) {
        if on && current != Some(color) {
            out.push_str(&mode.fg(color));
            current = Some(color);
        }
        out.push_str(glyph);
    }
    out.push_str(RESET);
    out.push('\n');
}

/// The palette as a centered row of hex codes, each in its own color.
/// Falls back to small blocks when the codes don't fit, and to nothing
/// when even those don't.
pub fn hex_row(palette: &[Rgb], cols: usize, mode: ColorMode) -> String {
    let n = palette.len();
    let (label_width, gap): (usize, usize) = if n * 9 + 4 <= cols { (7, 2) } else { (2, 1) };
    let width = n * label_width + n.saturating_sub(1) * gap;
    if n == 0 || width + 4 > cols {
        return String::new();
    }
    let mut out = " ".repeat((cols - width) / 2);
    for (i, color) in palette.iter().enumerate() {
        if i > 0 {
            out.push_str(&" ".repeat(gap));
        }
        let label = if label_width == 7 {
            output::hex(color)
        } else {
            "██".into()
        };
        write!(out, "{}{label}", mode.fg(*color)).unwrap();
    }
    out.push_str(RESET);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strips ANSI escape codes so we can check the visible layout
    fn visible(s: &str) -> String {
        let mut out = String::new();
        let mut in_escape = false;
        for ch in s.chars() {
            match (in_escape, ch) {
                (false, '\x1b') => in_escape = true,
                (true, 'm') => in_escape = false,
                (true, _) => {}
                (false, c) => out.push(c),
            }
        }
        out
    }

    fn lab(rgb: Rgb) -> Oklab {
        colors::rgb_to_oklab(rgb)
    }

    #[test]
    fn wordmark_rows_line_up() {
        let pixels = wordmark();
        assert_eq!(pixels.len(), 5);
        assert!(
            pixels.iter().all(|row| row.len() == 33),
            "letters + gaps = 33 px"
        );
    }

    #[test]
    fn large_art_on_wide_terminals() {
        let out = render(&[lab((200, 50, 50))], 0.0, 80, ColorMode::TrueColor).unwrap();
        let lines: Vec<String> = out.lines().map(visible).collect();
        assert_eq!(lines.len(), 5);
        assert!(lines.iter().all(|l| l.chars().count() <= 80), "{lines:#?}");
        // Centered: (80 - 66) / 2 = 7 columns of padding, then the "a"
        assert!(lines[0].starts_with("         ██████"), "{:?}", lines[0]);
    }

    #[test]
    fn compact_art_on_narrow_terminals() {
        let out = render(&[lab((200, 50, 50))], 0.0, 50, ColorMode::TrueColor).unwrap();
        let lines: Vec<String> = out.lines().map(visible).collect();
        assert_eq!(lines.len(), 3, "5 pixel rows in 3 half-block lines");
        assert!(lines.iter().all(|l| l.chars().count() <= 50), "{lines:#?}");
        assert!(
            lines[2].contains('▀') && !lines[2].contains('▄'),
            "last line has only the top half"
        );
    }

    #[test]
    fn no_art_when_too_narrow() {
        assert!(render(&[lab((200, 50, 50))], 0.0, 30, ColorMode::TrueColor).is_none());
        assert!(render(&[], 0.0, 80, ColorMode::TrueColor).is_none());
    }

    #[test]
    fn gradient_loops_without_a_seam() {
        let palette = [lab((255, 0, 0)), lab((0, 0, 255)), lab((0, 255, 0))];
        let close = |a: Oklab, b: Oklab| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5);
        // Starts at the first color, passes through the others, comes back
        assert!(close(sample_loop(&palette, 0.0), palette[0]));
        assert!(close(sample_loop(&palette, 1.0 / 3.0), palette[1]));
        assert!(close(sample_loop(&palette, 1.0), palette[0]));
        assert!(close(sample_loop(&palette, -2.0 / 3.0), palette[1]));
        // Just before the wrap it's almost back to the first color
        let near_end = sample_loop(&palette, 0.999);
        assert!((near_end[0] - palette[0][0]).abs() < 0.01, "{near_end:?}");
    }

    #[test]
    fn colors_flow_as_the_phase_moves() {
        let palette = [lab((255, 0, 0)), lab((0, 0, 255))];
        let a = render(&palette, 0.0, 80, ColorMode::TrueColor).unwrap();
        let b = render(&palette, 0.25, 80, ColorMode::TrueColor).unwrap();
        assert_ne!(a, b);
        assert_eq!(visible(&a), visible(&b), "shape stays the same");
        // A full cycle later it looks the same again
        let c = render(&palette, 1.0, 80, ColorMode::TrueColor).unwrap();
        assert_eq!(a, c);
    }

    #[test]
    fn dark_colors_are_lifted_to_stay_visible() {
        let black = [lab((0, 0, 0))];
        let (r, g, b) = pixel_color(&black, 0, 0, 33, 0.0);
        assert!(r > 50 && g > 50 && b > 50, "{:?}", (r, g, b));
    }

    #[test]
    fn hex_row_shows_codes_or_blocks() {
        let palette = [(255, 0, 128), (16, 32, 48)];
        let row = visible(&hex_row(&palette, 80, ColorMode::TrueColor));
        assert_eq!(row.trim(), "#ff0080  #102030");

        let many = [(10, 20, 30); 12];
        let blocks = visible(&hex_row(&many, 60, ColorMode::TrueColor));
        assert_eq!(blocks.trim().matches("██").count(), 12);

        assert_eq!(hex_row(&many, 20, ColorMode::TrueColor), "");
    }
}
