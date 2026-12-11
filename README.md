# acolor

**Turn sound into color palettes.**

`acolor` listens to a song or a live microphone recording and builds a color
palette from it. The notes in the audio set the hues, how tonal or noisy it is
sets the saturation, and how loud it is sets the lightness. The same audio
always gives the same palette.

```console
$ acolor song.mp3 -f hex
#430b27
#6eb5fb
#6efb6e
#6efbb5
#35271a
```

## Features

- **Any audio source**: decodes WAV, MP3, FLAC, OGG and M4A files, reads from
  stdin, or records 5–30 seconds from a microphone.
- **1–12 colors**, ordered from bass to treble.
- **Several output formats**: hex, JSON, CSS custom properties, GIMP/Inkscape/Krita
  palettes (`.gpl`) and color swatches in the terminal.
- **Palette card**: saves a 1200×630 PNG with a gradient through the palette
  and a row of solid swatches.
- **Works in scripts**: the palette goes to stdout and everything else to
  stderr. When stdout is piped, the output switches to plain hex.

## Installation

You need [Rust](https://rustup.rs) 1.85 or newer (the crate uses the 2024 edition).

```sh
cargo install --git https://github.com/rohitchouhan07/acolor
```

Or build from a clone:

```sh
git clone https://github.com/rohitchouhan07/acolor
cd acolor
cargo build --release   # binary at target/release/acolor
```

On **Linux**, microphone support needs the ALSA development headers and
`pkg-config`:

| Distro          | Command                                     |
| --------------- | ------------------------------------------- |
| Debian / Ubuntu | `sudo apt install libasound2-dev pkg-config` |
| Fedora          | `sudo dnf install alsa-lib-devel pkgconf`    |
| Arch            | `sudo pacman -S alsa-lib pkgconf`            |

macOS and Windows need nothing extra.

## Usage

```sh
# Palette from a file (swatches in the terminal)
acolor song.mp3

# 8 colors as CSS variables
acolor song.flac -n 8 -f css

# Read from stdin
cat song.wav | acolor -

# Record 5 seconds from the default microphone
acolor

# Record 10 seconds from a specific microphone
acolor devices            # list input devices
acolor -s 10 -d usb       # by name fragment (case-insensitive)...
acolor -s 10 -d 2         # ...or by index

# Save a palette card image too
acolor song.mp3 -o palette.png

# Make a palette file for GIMP, Inkscape or Krita
acolor song.mp3 -f gpl > song.gpl
```

### Options

| Option                  | Description                                                                 |
| ----------------------- | --------------------------------------------------------------------------- |
| `[FILE]`                | Audio file to analyze, or `-` for stdin. Records from the microphone if omitted. |
| `-n, --colors <N>`      | Number of colors, 1–12 (default: 5)                                          |
| `-f, --format <FORMAT>` | `hex`, `json`, `css`, `gpl` or `term` (default: `term` in a terminal, `hex` when piped) |
| `-o, --output <PNG>`    | Also save a palette card image to this path                                 |
| `-s, --seconds <SECS>`  | Microphone recording length, 5–30 (default: 5). Microphone only.            |
| `-d, --device <DEVICE>` | Microphone to record from, by index or name. Microphone only.               |
| `--debug`               | Print the per-band analysis to stderr, and play back microphone recordings  |
| `acolor devices`        | List the available input devices                                            |

### Output formats

**`term`**: a strip of swatches with each hex code printed on it. It uses
24-bit color when the terminal sets `COLORTERM=truecolor` (or `24bit`) and the
nearest xterm 256-color otherwise. The strip fills the terminal width and wraps
on narrow terminals. Setting [`NO_COLOR`](https://no-color.org) switches the
default to `hex`.

**`hex`**: one color per line.

```
#430b27
#6eb5fb
```

**`json`**

```json
[
  { "hex": "#430b27", "rgb": [67, 11, 39] },
  { "hex": "#6eb5fb", "rgb": [110, 181, 251] }
]
```

**`css`**

```css
:root {
  --acolor-1: #430b27;
  --acolor-2: #6eb5fb;
}
```

**`gpl`**: a GIMP palette, which Inkscape and Krita also read.

```
GIMP Palette
Name: acolor
Columns: 2
#
 67  11  39	acolor-1
110 181 251	acolor-2
```

## How it works

1. **Load.** The audio is decoded and averaged down to mono. Microphone
   recordings drop their first 0.5 s, where mics often click as they start.
2. **Check.** Audio shorter than 0.1 s, or quieter than about −55 dBFS, is
   rejected with an error. Without this check, a silent room would give a
   palette made of mic hiss.
3. **Split into bands.** The range 30 Hz – 8 kHz is split into one band per
   color. The bands are spaced on a log scale, so each covers the same number of
   octaves, which matches how we hear pitch.
4. **Analyze the spectrum.** The audio is cut into 65,536-sample Hann windows
   with 50% overlap (Welch's method). Each window gets an FFT and the power
   spectra are averaged, so the result reflects the whole track rather than its
   loudest moment. For each band, acolor measures:
   - its **chroma**: the power of each of the 12 pitch classes (C, C#, … B),
     ignoring octave;
   - its total **power**;
   - its **spectral flatness**: near 0 for a pure tone, about 0.56 for white noise.
5. **Map to color (HSL).**
   - **Hue** comes from the band's strongest note, placed on the
     [circle of fifths](https://en.wikipedia.org/wiki/Circle_of_fifths) at 30°
     per step. Notes that sound good together sit next to each other on the
     circle, so harmonious audio gives harmonious colors. A band prefers a note
     that lower bands haven't used yet, as long as that note has at least 25% of
     the band's strongest note's power. Otherwise a song in one key would give
     every band the same hue.
   - **Saturation** comes from tonality: clear tones are vivid, noisy bands
     (drums, hiss) fade toward grey. Range 0.15–0.95.
   - **Lightness** is `0.15 + 0.6 × loudness × (band power / loudest band power)^0.25`.
     Louder audio gives a brighter palette overall, and quieter bands are
     darker but still visible.
6. **Output.** The colors are converted to RGB and printed bass first.

Run with `--debug` to see the numbers behind a palette:

```
level: 0.93 (rms 0.2114), 4.0s at 44100 Hz
   30-92    Hz: peak    91 Hz, note F , power 6.67e-3, flatness 0.163
   92-280   Hz: peak   277 Hz, note C#, power 1.20e7, flatness 0.000
  280-856   Hz: peak   330 Hz, note E , power 1.20e7, flatness 0.000
  856-2618  Hz: peak   989 Hz, note B , power 1.20e7, flatness 0.000
 2618-8000  Hz: peak  3079 Hz, note G , power 3.45e-2, flatness 0.428
```

## Troubleshooting

**"recording stopped early" or "microphone stopped delivering audio"**: another
program probably holds the device. On Linux, raw hardware devices are usually
held by PipeWire or PulseAudio. Use the default device, or try
`--device pipewire`. Run `acolor devices` to see what's available.

**"audio is too quiet"**: turn the volume up, move closer to the mic, or pick
another input with `--device`.

## Development

```sh
cargo test
cargo clippy
```

| File            | Contents                                                        |
| --------------- | --------------------------------------------------------------- |
| `src/main.rs`   | Command-line interface                                          |
| `src/audio.rs`  | Decoding files and stdin, recording from the mic, playback       |
| `src/colors.rs` | Spectrum analysis and the sound-to-color mapping                |
| `src/output.rs` | Output formats, terminal swatches and the PNG palette card      |

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
