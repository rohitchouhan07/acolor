# acolor

**Turn sound into color palettes.**

`acolor` listens to a song or a live microphone recording and builds a color
palette from it. The notes in the audio set the hues, how tonal or noisy it is
sets how vivid they are, and how loud it is sets the lightness. The same audio
always gives the same palette.

```console
$ acolor song.mp3 -f hex
#2b1e22
#7acaff
#46e273
#00dfc2
#2a2019
```

## Features

- **Any audio source**: decodes WAV, MP3, FLAC, OGG and M4A files, reads from
  stdin, or records 5–30 seconds from a microphone.
- **Live mode**: listens continuously and flows the palette across an animated
  "acolor" wordmark in the terminal, updating as the sound changes.
- **1–12 colors**, ordered from bass to treble.
- **Several output formats**: hex, JSON, CSS custom properties, GIMP/Inkscape/Krita
  palettes (`.gpl`) and color swatches in the terminal.
- **Palette card**: saves a 1200×630 PNG with a gradient through the palette
  and a row of solid swatches.
- **Works in scripts**: the palette goes to stdout and everything else to
  stderr. When stdout is piped, the output switches to plain hex.

## Installation

### Prebuilt binaries

Download an archive for your platform from the
[releases page](https://github.com/rohitchouhan07/acolor/releases), extract it,
and put `acolor` (`acolor.exe` on Windows) somewhere on your `PATH`. There are
builds for Linux (x86_64, arm64), macOS (Apple Silicon, Intel) and Windows
(x86_64). Each release also lists SHA-256 checksums.

The Linux builds need the ALSA library at runtime. Almost every desktop
distribution already has it; if not, install `libasound2` (Debian/Ubuntu) or
`alsa-lib` (Fedora, Arch).

On macOS, the binary isn't signed, so Gatekeeper may block it the first time.
Allow it with `xattr -d com.apple.quarantine ./acolor`.

### From source

You need [Rust](https://rustup.rs) 1.88 or newer.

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

### Live mode

```sh
acolor live                # 5 colors from whatever your computer is playing
acolor live --mic          # from the default microphone instead
acolor live -n 8 -d usb    # 8 colors from a specific microphone
acolor live -w 1           # react faster
acolor live --swatches     # swatches with hex codes instead of the wordmark
```

On **Linux**, live mode listens to what your computer is playing (music,
videos, games) by recording the "monitor" of your current speakers or
headphones through PipeWire or PulseAudio. Nothing in your system settings
changes; only acolor listens to the monitor. To capture a different output,
set `PULSE_SOURCE` to that output's monitor (`pactl list short sources` lists
them). Use `--mic` or `--device` to listen to a microphone instead.

On **macOS and Windows**, capturing playback isn't supported yet, so live mode
uses the microphone.

`acolor live` keeps listening until you press Ctrl-C. In a terminal it draws a
large "acolor" wordmark with a gradient through the current palette flowing
slowly across it, the palette's hex codes under that, and a level meter and
status line at the bottom. It starts out grey, and the colors fade in once
there's enough sound. When it's too quiet to analyze, the last palette keeps
flowing.

The wordmark needs a terminal at least 70 columns wide. Down to 37 columns it
switches to a compact version, and below that it shows swatches. Very dark
colors are lightened slightly in the wordmark so they stay visible on a dark
background; the hex codes are always the exact palette.

Two things keep the colors steady while the music plays:

- **Notes are sticky.** A band keeps its note until another note has at least
  30% more power. Otherwise two nearly equal notes would make a color flip
  back and forth several times a second.
- **Colors fade.** When the palette does change, the colors on screen blend
  toward the new ones over about a second instead of jumping.

Each palette is made from the last few seconds of audio, set with `-w`. A
short window reacts quickly to the music, and a long one changes more slowly
and smoothly.

| Option                  | Description                                                    |
| ----------------------- | -------------------------------------------------------------- |
| `-n, --colors <N>`      | Number of colors, 1–12 (default: 5)                            |
| `--mic`                 | Listen to a microphone instead of what's playing               |
| `--playback`            | Listen to what's playing (the default on Linux)                |
| `-d, --device <DEVICE>` | Microphone to record from, by index or name (implies `--mic`)  |
| `-w, --window <SECS>`   | Seconds of recent audio per palette, 1–10 (default: 3)         |
| `--swatches`            | Show color swatches with hex codes instead of the wordmark     |

When stdout is piped, live mode prints one line of space-separated hex codes
each time the colors change, fades included, so another program (say, one
driving LED lights) can follow along:

```console
$ acolor live -n 3 | while read -r colors; do echo "now: $colors"; done
now: #28e6ff #b77f77 #886a00
now: #86dbff #b77e76 #886a00
now: #a6d3ff #b77d75 #876900
```

### Output formats

**`term`**: a strip of swatches with each hex code printed on it. It uses
24-bit color when the terminal sets `COLORTERM=truecolor` (or `24bit`) and the
nearest xterm 256-color otherwise. The strip fills the terminal width and wraps
on narrow terminals. Setting [`NO_COLOR`](https://no-color.org) switches the
default to `hex`.

**`hex`**: one color per line.

```
#2b1e22
#7acaff
```

**`json`**

```json
[
  { "hex": "#2b1e22", "rgb": [43, 30, 34] },
  { "hex": "#7acaff", "rgb": [122, 202, 255] }
]
```

**`css`**

```css
:root {
  --acolor-1: #2b1e22;
  --acolor-2: #7acaff;
}
```

**`gpl`**: a GIMP palette, which Inkscape and Krita also read.

```
GIMP Palette
Name: acolor
Columns: 2
#
 43  30  34	acolor-1
122 202 255	acolor-2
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
5. **Map to color.** Colors are built in [OKLCH](https://bottosson.github.io/posts/oklab/),
   where equal lightness looks about equally bright whatever the hue.
   - **Hue** comes from the band's strongest note, placed on the
     [circle of fifths](https://en.wikipedia.org/wiki/Circle_of_fifths) at 30°
     per step. Notes that sound good together sit next to each other on the
     circle, so harmonious audio gives harmonious colors. A band prefers a note
     that lower bands haven't used yet, as long as that note has at least 25% of
     the band's strongest note's power. Otherwise a song in one key would give
     every band the same hue. When bands do have to share a note, each repeat
     shifts the hue by 18°, so the colors stay related but distinct.
   - **Chroma** (vividness) comes from tonality: clear tones are vivid, noisy
     bands (drums, hiss) fade toward grey. Bands more than 50 dB below the
     loudest one fade too, and are almost grey from 70 dB down, because what's
     left there is measurement noise rather than audible notes. Range 0.02–0.20,
     reduced where sRGB can't show a color that vivid.
   - **Lightness** is `0.25 + 0.6 × loudness × (band power / loudest band power)^0.25`.
     Louder audio gives a brighter palette overall, and quieter bands are
     darker but still visible.
6. **Output.** The colors are converted to RGB and printed bass first.

Run with `--debug` to see the numbers behind a palette:

```
level: 0.93 (rms 0.2114), 4.0s at 44100 Hz
   30-92    Hz: peak    91 Hz, note F , power 6.67e-3, flatness 0.163, audible 0.00
   92-280   Hz: peak   277 Hz, note C#, power 1.20e7, flatness 0.000, audible 1.00
  280-856   Hz: peak   330 Hz, note E , power 1.20e7, flatness 0.000, audible 1.00
  856-2618  Hz: peak   989 Hz, note B , power 1.20e7, flatness 0.000, audible 1.00
 2618-8000  Hz: peak  3079 Hz, note G , power 3.45e-2, flatness 0.428, audible 0.00
```

## Troubleshooting

**"recording stopped early" or "microphone stopped delivering audio"**: another
program probably holds the device. On Linux, raw hardware devices are usually
held by PipeWire or PulseAudio. Use the default device, or try
`--device pipewire`. Run `acolor devices` to see what's available.

**"audio is too quiet"**: turn the volume up, move closer to the mic, or pick
another input with `--device`.

**Live mode stays "too quiet" while music plays**: acolor listens to your
*default* output. If the music plays through a different one (for example,
HDMI or Bluetooth headphones that aren't the default), make that output the
default, or point acolor at its monitor with `PULSE_SOURCE`. Muting the app
that's playing also mutes what acolor hears.

**"could not open playback input"**: capturing playback needs PipeWire or
PulseAudio and the ALSA `pulse` device (the `pipewire-pulse` or
`pulseaudio-alsa` package, depending on your distribution). Use `--mic` to
record from a microphone instead.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

CI runs these on Linux, macOS and Windows for every push to `main` and every
pull request. It fails on clippy warnings and unformatted code, and also checks
that the crate still builds with its minimum supported Rust version (1.88).

### Releasing

1. Bump `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` updates,
   and commit.
2. Tag the commit with that version and push the tag:
   ```sh
   git tag v0.3.0
   git push origin v0.3.0
   ```
3. The release workflow builds the binaries for every platform and publishes a
   GitHub release with them, their checksums and generated release notes. It
   stops without publishing if the tag doesn't match the version in `Cargo.toml`.

| File            | Contents                                                        |
| --------------- | --------------------------------------------------------------- |
| `src/main.rs`   | Command-line interface                                          |
| `src/live.rs`   | Live mode: the update loop and in-place terminal redraw         |
| `src/art.rs`    | The live-mode wordmark and its flowing gradient                 |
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
