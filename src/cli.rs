//! Argument parsing.
//!
//! Hand-rolled rather than pulling in a parser crate: the flag set is small and
//! fixed, and this keeps the dependency tree (and the build) lean.

use crate::config::Config;

pub const HELP: &str = "\
kairos — a touch focus timer with a rotating graduated dial

USAGE:
    kairos [OPTIONS]

WINDOW
    --size <WxH>          Initial size in logical pixels, e.g. 444x450

    Where the window *lands* is the compositor's business, not this app's.
    Put monitor, workspace, floating and position in your Hyprland rules:
    ~/.config/hypr/apps/kairos.conf  (see `make install-hypr`)

CONFIG
    --config <PATH>       Use this file as the user config layer
    --print-config        Print the effective merged configuration and exit

    Layers, each overriding the last: built-in defaults, /etc/kairos/config.toml,
    ~/.config/kairos/config.toml, then these flags.

TIMER
    --start <DURATION>    Start immediately: 25m, 90s, 1h (bare = minutes)
    --hold <DURATION>     Same, but armed and waiting — tap the centre to run
    --until <HH:MM>       Start immediately, running until that wall-clock
                          time. Rolls to tomorrow if it has already passed.
    --repeat <W[/R]>      Go round again: 25m keeps restarting, 25m/5m
                          alternates work and rest. Each segment starts itself.
    --rounds <N>          Stop after N rounds. Without it --repeat runs until
                          you tap it. A round is one work segment plus the
                          break after it; the last break is skipped.

    --page <NAME>         Open on clock, dial or presets

    --start and --until are one-shot; neither repeats. Only --repeat loops.

DEBUG
    --time-scale <N>      Run the clock N times faster. --time-scale 60 walks
                          all four graduation densities in about 90 seconds.
    --test-sound <NAME>   Play click, major, tick or chime, then exit

    -h, --help            Show this
    -V, --version         Show the version
";

#[derive(Debug, Clone, Default)]
pub struct Args {
    pub size: Option<(f32, f32)>,
    pub start: Option<f32>,
    pub hold: Option<f32>,
    pub repeat: Option<crate::timer::Repeat>,
    pub rounds: Option<u32>,
    pub page: Option<usize>,
    pub time_scale: f32,
    pub test_sound: Option<String>,
    pub config: Option<std::path::PathBuf>,
    pub print_config: bool,
}

/// What `main` should do after parsing.
pub enum Parsed {
    Run(Box<Args>),
    /// Print the text and exit successfully.
    Print(String),
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> anyhow::Result<Parsed> {
    let mut args = Args {
        time_scale: 1.0,
        ..Default::default()
    };
    let mut it = argv.into_iter().skip(1).peekable();

    while let Some(arg) = it.next() {
        let mut value = || -> anyhow::Result<String> {
            it.next()
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
        };
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Print(HELP.to_string())),
            "-V" | "--version" => {
                return Ok(Parsed::Print(format!(
                    "kairos {}\n",
                    env!("CARGO_PKG_VERSION")
                )))
            }
            "--size" => args.size = Some(parse_size(&value()?)?),
            "--start" => args.start = Some(crate::timer::parse_duration(&value()?)?),
            "--hold" => args.hold = Some(crate::timer::parse_duration(&value()?)?),
            "--until" => {
                args.start = Some(crate::timer::secs_until(&value()?, chrono::Local::now())?)
            }
            "--repeat" => args.repeat = Some(crate::timer::parse_repeat(&value()?)?),
            "--rounds" => {
                let v = value()?;
                let n: u32 = v
                    .parse()
                    .map_err(|_| anyhow::anyhow!("--rounds wants a whole number, got {v:?}"))?;
                if n == 0 {
                    anyhow::bail!("--rounds must be at least 1");
                }
                args.rounds = Some(n);
            }
            "--page" => args.page = Some(crate::app::parse_page(&value()?)?),
            "--time-scale" => {
                let v = value()?;
                let n: f32 = v
                    .parse()
                    .map_err(|_| anyhow::anyhow!("--time-scale wants a number, got {v:?}"))?;
                if !(n.is_finite() && n > 0.0) {
                    anyhow::bail!("--time-scale must be positive, got {v:?}");
                }
                args.time_scale = n;
            }
            "--test-sound" => args.test_sound = Some(value()?),
            "--config" => args.config = Some(std::path::PathBuf::from(value()?)),
            "--print-config" => args.print_config = true,
            other => anyhow::bail!("unknown option {other:?}\n\n{HELP}"),
        }
    }

    Ok(Parsed::Run(Box::new(args)))
}

fn parse_size(s: &str) -> anyhow::Result<(f32, f32)> {
    let (w, h) = s
        .split_once(['x', 'X', ','])
        .ok_or_else(|| anyhow::anyhow!("--size wants WxH, got {s:?}"))?;
    let w: f32 = w
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("--size width is not a number: {s:?}"))?;
    let h: f32 = h
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("--size height is not a number: {s:?}"))?;
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
        anyhow::bail!("--size must be positive, got {s:?}");
    }
    Ok((w, h))
}

impl Args {
    /// Command line beats the config file, field by field.
    pub fn merge_into(&self, cfg: &mut Config) {
        if let Some((w, h)) = self.size {
            cfg.window.width = w;
            cfg.window.height = h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> anyhow::Result<Args> {
        let mut v = vec!["kairos".to_string()];
        v.extend(list.iter().map(|s| s.to_string()));
        match parse(v)? {
            Parsed::Run(a) => Ok(*a),
            Parsed::Print(_) => panic!("expected Run"),
        }
    }

    #[test]
    fn the_app_has_no_placement_flags_left() {
        // Placement is the compositor's job. These used to shell out to
        // hyprctl from inside the app, which raced the window map and
        // duplicated what window rules do declaratively.
        for flag in ["--monitor", "--workspace", "--float", "--position", "--at"] {
            assert!(!HELP.contains(flag), "{flag} is still advertised in --help");
            assert!(args(&[flag, "x"]).is_err(), "{flag} still parses");
        }
    }

    #[test]
    fn the_size_hint_survives_because_a_client_may_ask_for_its_own_size() {
        let mut cfg = Config::default();
        args(&["--size", "444x450"]).unwrap().merge_into(&mut cfg);
        assert_eq!(cfg.window.width, 444.0);
        assert_eq!(cfg.window.height, 450.0);
    }

    #[test]
    fn help_and_version_short_circuit() {
        for flag in ["-h", "--help", "-V", "--version"] {
            let v = vec!["kairos".to_string(), flag.to_string()];
            assert!(matches!(parse(v).unwrap(), Parsed::Print(_)), "{flag}");
        }
    }

    #[test]
    fn size_accepts_the_usual_separators() {
        assert_eq!(parse_size("444x450").unwrap(), (444.0, 450.0));
        assert_eq!(parse_size("444X450").unwrap(), (444.0, 450.0));
        assert_eq!(parse_size("444,450").unwrap(), (444.0, 450.0));
        assert_eq!(parse_size(" 444 x 450 ").unwrap(), (444.0, 450.0));
    }

    #[test]
    fn size_rejects_nonsense() {
        for bad in ["444", "x450", "0x0", "-1x10", "axb", ""] {
            assert!(parse_size(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn hold_arms_without_starting() {
        let a = args(&["--hold", "5s"]).unwrap();
        assert_eq!(a.hold, Some(5.0));
        assert_eq!(a.start, None, "--hold must not also start it");
    }

    #[test]
    fn durations_and_pages() {
        let a = args(&["--start", "25m", "--page", "presets"]).unwrap();
        assert_eq!(a.start, Some(1500.0));
        assert_eq!(a.page, Some(crate::app::PAGE_PRESETS));
    }

    #[test]
    fn time_scale_must_be_positive() {
        assert_eq!(args(&["--time-scale", "60"]).unwrap().time_scale, 60.0);
        assert!(args(&["--time-scale", "0"]).is_err());
        assert!(args(&["--time-scale", "-3"]).is_err());
        assert!(args(&["--time-scale", "fast"]).is_err());
    }

    #[test]
    fn missing_values_and_unknown_flags_are_errors() {
        assert!(args(&["--monitor"]).is_err());
        assert!(args(&["--size"]).is_err());
        assert!(args(&["--frobnicate"]).is_err());
    }
}
