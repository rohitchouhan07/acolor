mod art;
mod audio;
mod colors;
mod live;
mod output;

use std::{
    error::Error,
    io::{IsTerminal, stdout},
    path::PathBuf,
    process,
};

use clap::{Parser, Subcommand};

use crate::{audio::LiveSource, output::Format};

#[derive(Parser, Debug)]
#[command(name = "acolor", version)]
#[command(args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    analyze: AnalyzeArgs,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List microphones and other input devices
    Devices,
    /// Listen continuously and update the palette as the sound changes. On
    /// Linux it listens to what the computer is playing; elsewhere, and with
    /// --mic, to a microphone
    Live(LiveArgs),
}

#[derive(clap::Args, Debug)]
struct LiveArgs {
    /// Number of colors in the palette
    #[arg(short = 'n', long, default_value_t = 5,
          value_parser = clap::value_parser!(u8).range(1..=12))]
    colors: u8,

    /// Listen to a microphone instead of what's playing
    #[arg(long)]
    mic: bool,

    /// Listen to what the computer is playing (the default on Linux; not yet
    /// supported elsewhere)
    #[arg(long, conflicts_with_all = ["mic", "device"])]
    playback: bool,

    /// Microphone to record from, by index or name (see `acolor devices`).
    /// Implies --mic
    #[arg(short, long)]
    device: Option<String>,

    /// Seconds of recent audio each palette is made from. Shorter reacts
    /// faster, longer changes more smoothly
    #[arg(short, long, default_value_t = 3, value_name = "SECONDS",
          value_parser = clap::value_parser!(u8).range(1..=10))]
    window: u8,

    /// Show color swatches with hex codes instead of the animated wordmark
    #[arg(long)]
    swatches: bool,
}

#[derive(clap::Args, Debug)]
struct AnalyzeArgs {
    /// Audio file to analyze (wav, mp3, flac, ogg, m4a), or - to read from
    /// stdin. Records from the microphone if omitted.
    file: Option<PathBuf>,

    /// Number of colors in the palette
    #[arg(short = 'n', long, default_value_t = 5,
          value_parser = clap::value_parser!(u8).range(1..=12))]
    colors: u8,

    /// Output format [default: term in a terminal, hex when piped]
    #[arg(short, long, value_enum)]
    format: Option<Format>,

    /// Also save a palette card image to this path
    #[arg(short, long, value_name = "PNG")]
    output: Option<PathBuf>,

    /// Microphone recording length in seconds
    #[arg(short, long, default_value_t = 5, conflicts_with = "file",
          value_parser = clap::value_parser!(u8).range(5..=30))]
    seconds: u8,

    /// Microphone to record from, by index or name (see `acolor devices`)
    #[arg(short, long, conflicts_with = "file")]
    device: Option<String>,

    /// Print analysis details, and play back microphone recordings
    #[arg(long)]
    debug: bool,
}

fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Some(Command::Devices) => audio::print_devices(),
        Some(Command::Live(args)) => {
            let view = if args.swatches {
                live::View::Swatches
            } else {
                live::View::Art
            };
            let source = live_source(&args, cfg!(target_os = "linux"));
            if source == LiveSource::Playback {
                // Before anything else starts a thread (see its docs)
                audio::prepare_playback_capture();
            }
            live::run(args.colors as usize, &source, args.window, view)
        }
        None => analyze(cli.analyze),
    };

    if let Err(e) = result {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

/// Picks what live mode listens to. Playback is the default where it's
/// supported (`playback_supported`, i.e. Linux); choosing a microphone, with
/// --mic or --device, overrides it.
fn live_source(args: &LiveArgs, playback_supported: bool) -> LiveSource {
    let wants_mic = args.mic || args.device.is_some();
    if args.playback || (playback_supported && !wants_mic) {
        LiveSource::Playback
    } else {
        LiveSource::Mic(args.device.clone())
    }
}

fn analyze(args: AnalyzeArgs) -> Result<(), Box<dyn Error>> {
    let from_mic = args.file.is_none();
    let audio = match &args.file {
        Some(path) => audio::load(path)?,
        None => audio::record_mic(args.seconds, args.device.as_deref())?,
    };

    let palette = colors::generate_palette(
        &audio.mono,
        audio.sample_rate,
        args.colors as usize,
        args.debug,
    )?;

    // Palette goes to stdout so it can be piped; everything else goes to stderr
    let format = args.format.unwrap_or_else(default_format);
    print!("{}", output::render(&palette, format));

    if let Some(path) = &args.output {
        output::save_palette_card(&palette, path)?;
        eprintln!("Saved {}", path.display());
    }

    if args.debug && from_mic {
        audio::play(&audio)?;
    }
    Ok(())
}

/// Color swatches for humans, plain hex for scripts.
/// Respects the NO_COLOR convention (https://no-color.org).
fn default_format() -> Format {
    if stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        Format::Term
    } else {
        Format::Hex
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn file_and_mic_options_conflict() {
        assert!(Cli::try_parse_from(["acolor", "song.mp3", "-s", "10"]).is_err());
        assert!(Cli::try_parse_from(["acolor", "song.mp3", "-d", "1"]).is_err());
        assert!(Cli::try_parse_from(["acolor", "song.mp3", "-n", "8", "-f", "json"]).is_ok());
    }

    #[test]
    fn devices_subcommand_parses() {
        let cli = Cli::try_parse_from(["acolor", "devices"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Devices)));
    }

    #[test]
    fn live_subcommand_parses() {
        let cli =
            Cli::try_parse_from(["acolor", "live", "-n", "8", "-w", "5", "-d", "usb"]).unwrap();
        let Some(Command::Live(args)) = cli.command else {
            panic!("expected live, got {:?}", cli.command);
        };
        assert_eq!(
            (args.colors, args.window, args.device.as_deref()),
            (8, 5, Some("usb"))
        );

        let defaults = Cli::try_parse_from(["acolor", "live"]).unwrap();
        assert!(matches!(
            defaults.command,
            Some(Command::Live(LiveArgs {
                colors: 5,
                window: 3,
                swatches: false,
                ..
            }))
        ));

        let swatches = Cli::try_parse_from(["acolor", "live", "--swatches"]).unwrap();
        assert!(matches!(
            swatches.command,
            Some(Command::Live(LiveArgs { swatches: true, .. }))
        ));

        assert!(Cli::try_parse_from(["acolor", "live", "-w", "0"]).is_err());
        assert!(Cli::try_parse_from(["acolor", "live", "-w", "11"]).is_err());
    }

    fn live_args(argv: &[&str]) -> LiveArgs {
        let cli = Cli::try_parse_from(argv).unwrap();
        match cli.command {
            Some(Command::Live(args)) => args,
            other => panic!("expected live, got {other:?}"),
        }
    }

    #[test]
    fn live_listens_to_playback_by_default_where_supported() {
        let args = live_args(&["acolor", "live"]);
        assert_eq!(live_source(&args, true), LiveSource::Playback);
        // Elsewhere it falls back to the default microphone
        assert_eq!(live_source(&args, false), LiveSource::Mic(None));
    }

    #[test]
    fn choosing_a_microphone_overrides_playback() {
        let args = live_args(&["acolor", "live", "--mic"]);
        assert_eq!(live_source(&args, true), LiveSource::Mic(None));
        let args = live_args(&["acolor", "live", "-d", "usb"]);
        assert_eq!(
            live_source(&args, true),
            LiveSource::Mic(Some("usb".into()))
        );
    }

    #[test]
    fn asking_for_playback_explicitly() {
        // Even where unsupported, so the user gets a clear error, not the mic
        let args = live_args(&["acolor", "live", "--playback"]);
        assert_eq!(live_source(&args, false), LiveSource::Playback);
        assert!(Cli::try_parse_from(["acolor", "live", "--playback", "--mic"]).is_err());
        assert!(Cli::try_parse_from(["acolor", "live", "--playback", "-d", "1"]).is_err());
    }
}
