//! Configuration, layered.
//!
//! Read in order, each layer overriding the one before, merged key by key:
//!
//! 1. built-in [`Default`]s, so the binary always runs with no files at all
//! 2. `/etc/kairos/config.toml` — system-wide, what a package installs
//! 3. `$XDG_CONFIG_HOME/kairos/config.toml` — per user
//! 4. command-line flags
//!
//! Merging matters: a user file that sets only `[sound] volume` must not reset
//! everything else to the built-in defaults and silently discard the system
//! layer. So the layers are deep-merged as TOML *before* deserialising once.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The shipped default configuration, compiled in so the binary is
/// self-contained and can seed a user config on first run. The file it comes
/// from is also what `make install` puts in `/etc/kairos/`, so there is one
/// authoritative copy rather than a source constant and a packaged file that
/// can drift apart.
const TEMPLATE: &str = include_str!("../install/config.toml");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: WindowConfig,
    pub sound: SoundConfig,
    pub theme: ThemeConfig,
    pub dial: DialConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Initial surface size in logical pixels.
    ///
    /// This is the only window property kairos sets, and it is a request a
    /// Wayland client makes for itself. *Placement* — monitor, workspace,
    /// floating, position — belongs to the compositor, and lives in
    /// `~/.config/hypr/apps/kairos.conf`. An app reaching into Hyprland to
    /// move itself races the map, needs a retry loop, and duplicates what
    /// window rules already do declaratively.
    pub width: f32,
    pub height: f32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 444.0,
            height: 450.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundConfig {
    pub mute: bool,
    pub volume: f32,
    pub click_minor: f32,
    pub click_major: f32,
    pub tick: f32,
    pub chime: f32,
    pub tick_while_running: bool,
}

impl Default for SoundConfig {
    fn default() -> Self {
        Self {
            mute: false,
            volume: 0.8,
            click_minor: 0.5,
            click_major: 0.7,
            tick: 0.22,
            chime: 0.9,
            tick_while_running: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub follow_omarchy: bool,
    pub background: Option<String>,
    pub foreground: Option<String>,
    pub accent: Option<String>,
    pub accent2: Option<String>,
    pub alert: Option<String>,
    pub dim: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            follow_omarchy: true,
            background: None,
            foreground: None,
            accent: None,
            accent2: None,
            alert: None,
            dim: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DialConfig {
    pub max_minutes: u32,
    pub presets: Vec<u32>,
    pub idle_fps: f32,
}

impl Default for DialConfig {
    fn default() -> Self {
        Self {
            max_minutes: 59940,
            presets: vec![5, 10, 15, 25, 45, 60, 90, 120],
            idle_fps: 10.0,
        }
    }
}

/// System-wide configuration, the layer a package or `make install` writes.
pub fn system_config_path() -> PathBuf {
    PathBuf::from("/etc/kairos/config.toml")
}

pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("kairos"))
}

pub fn config_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("config.toml"))
}

pub fn state_path() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("kairos").join("state.json"))
}

/// Deep-merge `over` into `base`. Tables merge key by key; anything else
/// replaces wholesale, so a user setting one key keeps the rest of the layer
/// underneath instead of blanking it.
fn merge(base: &mut toml::Value, over: toml::Value) {
    match (base, over) {
        (toml::Value::Table(b), toml::Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (slot, v) => *slot = v,
    }
}

/// Parse one layer, reporting a broken file rather than failing the launch.
fn parse_layer(text: &str, what: &str) -> Option<toml::Value> {
    match toml::from_str::<toml::Value>(text) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("kairos: {what}: {e}; ignoring this layer");
            None
        }
    }
}

impl Config {
    /// Merge an ordered list of already-read layers, lowest priority first.
    ///
    /// Split out from the filesystem so the merge itself is testable.
    pub fn from_layers(layers: &[(String, String)]) -> Self {
        let mut merged = toml::Value::Table(Default::default());
        for (what, text) in layers {
            if let Some(v) = parse_layer(text, what) {
                merge(&mut merged, v);
            }
        }
        match merged.try_into() {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("kairos: config is not valid ({e}); using defaults");
                Self::default()
            }
        }
    }

    /// Never fails: a broken or unreadable config falls back to defaults with a
    /// warning on stderr, because a focus timer that refuses to start over a
    /// stray comma is worse than one with default colours.
    ///
    /// `explicit` (from `--config`) replaces the *user* layer; the system layer
    /// still applies underneath it.
    pub fn load(explicit: Option<&Path>) -> Self {
        let mut layers = Vec::new();

        let system = system_config_path();
        if let Ok(text) = std::fs::read_to_string(&system) {
            layers.push((system.display().to_string(), text));
        }

        let user = explicit.map(PathBuf::from).or_else(config_path);
        if let Some(path) = &user {
            match std::fs::read_to_string(path) {
                Ok(text) => layers.push((path.display().to_string(), text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // Seed a user config only when there is no system layer to
                    // shadow — otherwise a full copy of the defaults would
                    // silently override everything the system file set.
                    if explicit.is_none() && !system.exists() {
                        Self::write_template(path);
                        layers.push((path.display().to_string(), TEMPLATE.to_string()));
                    }
                }
                Err(e) => eprintln!("kairos: {}: {e}; skipping", path.display()),
            }
        }

        Self::from_layers(&layers)
    }

    /// The effective configuration as TOML, for `--print-config`.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_else(|e| format!("# not serialisable: {e}\n"))
    }

    fn write_template(path: &Path) {
        if let Some(dir) = path.parent() {
            if std::fs::create_dir_all(dir).is_err() {
                return;
            }
        }
        let _ = std::fs::write(path, TEMPLATE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_and_matches_defaults() {
        let cfg: Config = toml::from_str(TEMPLATE).expect("template must be valid TOML");
        let d = Config::default();
        // Values the template sets explicitly must agree with the code defaults,
        // otherwise the file misleads about what happens when you delete a line.
        assert_eq!(cfg.window.width, d.window.width);
        assert_eq!(cfg.window.height, d.window.height);
        assert_eq!(cfg.sound.volume, d.sound.volume);
        assert_eq!(cfg.sound.tick_while_running, d.sound.tick_while_running);
        assert_eq!(cfg.dial.max_minutes, d.dial.max_minutes);
        assert_eq!(cfg.dial.presets, d.dial.presets);
    }

    fn layers(list: &[&str]) -> Config {
        let owned: Vec<(String, String)> = list
            .iter()
            .enumerate()
            .map(|(i, t)| (format!("layer{i}"), (*t).to_string()))
            .collect();
        Config::from_layers(&owned)
    }

    #[test]
    fn a_later_layer_overrides_an_earlier_one() {
        let cfg = layers(&["[sound]\nvolume = 0.2\n", "[sound]\nvolume = 0.9\n"]);
        assert_eq!(cfg.sound.volume, 0.9);
    }

    #[test]
    fn a_user_layer_keeps_the_system_layers_other_keys() {
        // The whole point of merging rather than replacing: setting one key in
        // a user file must not blank everything the system file established.
        let system = "[window]\nwidth = 800\nheight = 600\n[sound]\nvolume = 0.4\n";
        let user = "[sound]\nvolume = 0.9\n";
        let cfg = layers(&[system, user]);

        assert_eq!(cfg.sound.volume, 0.9, "the user layer wins where it speaks");
        assert_eq!(
            cfg.window.width, 800.0,
            "and the system layer survives where it does not"
        );
        assert_eq!(cfg.window.height, 600.0);
    }

    #[test]
    fn merging_reaches_into_nested_tables() {
        let cfg = layers(&[
            "[window]\nheight = 600\nwidth = 800\n",
            "[window]\nwidth = 444\n",
        ]);
        assert_eq!(cfg.window.width, 444.0);
        assert_eq!(cfg.window.height, 600.0, "the untouched key survives");
    }

    #[test]
    fn arrays_replace_rather_than_concatenate() {
        // Appending would make it impossible to *shorten* the preset list.
        let cfg = layers(&[
            "[dial]\npresets = [5, 10, 15]\n",
            "[dial]\npresets = [25]\n",
        ]);
        assert_eq!(cfg.dial.presets, vec![25]);
    }

    #[test]
    fn a_broken_layer_is_skipped_not_fatal() {
        // A stray comma in one file must not stop the timer from starting.
        let cfg = layers(&["[sound]\nvolume = 0.3\n", "this is not toml {{{"]);
        assert_eq!(cfg.sound.volume, 0.3);
    }

    #[test]
    fn no_layers_at_all_still_yields_defaults() {
        let cfg = Config::from_layers(&[]);
        assert_eq!(cfg.dial.max_minutes, DialConfig::default().max_minutes);
        assert_eq!(cfg.window.width, WindowConfig::default().width);
    }

    #[test]
    fn the_effective_config_round_trips_through_toml() {
        // `--print-config` has to be something you can paste back into a file.
        let mut cfg = Config::default();
        cfg.window.width = 321.0;
        cfg.sound.volume = 0.42;

        let back: Config = toml::from_str(&cfg.to_toml()).expect("print-config must be valid TOML");
        assert_eq!(back.window.width, 321.0);
        assert_eq!(back.sound.volume, 0.42);
        assert_eq!(back.dial.presets, cfg.dial.presets);
    }

    #[test]
    fn the_shipped_file_is_the_one_that_gets_compiled_in() {
        // include_str! of install/config.toml — the same file `make install`
        // copies to /etc, so the two cannot drift.
        assert!(TEMPLATE.contains("[window]"));
        assert!(TEMPLATE.contains("[dial]"));
        assert!(
            TEMPLATE.contains("/etc/kairos/config.toml"),
            "the shipped file should document the layering"
        );
    }

    #[test]
    fn empty_config_is_all_defaults() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.dial.max_minutes, DialConfig::default().max_minutes);
    }

    #[test]
    fn partial_section_keeps_sibling_defaults() {
        let cfg: Config = toml::from_str("[sound]\nvolume = 0.3\n").unwrap();
        assert_eq!(cfg.sound.volume, 0.3);
        assert_eq!(cfg.sound.click_minor, SoundConfig::default().click_minor);
    }
}
