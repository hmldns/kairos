//! Colour palette, sourced from the current Omarchy theme when available.
//!
//! `~/.config/omarchy/current/theme` is a symlink that `omarchy-theme-set`
//! repoints. We poll both the link target and the mtime of `colors.toml` so a
//! theme switch restyles a running kairos without a restart.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use egui::Color32;

use crate::config::ThemeConfig;

const POLL_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: Color32,
    pub fg: Color32,
    /// The one colour that carries meaning: the swept arc, the index, the reading.
    pub accent: Color32,
    /// Secondary accent, used for the progress arc so it reads apart from the card.
    pub accent2: Color32,
    pub alert: Color32,
    /// Graduations, rules, inactive text.
    pub dim: Color32,
}

impl Default for Palette {
    /// The built-in fallback is a copy of the palette this was designed against,
    /// so kairos looks right even with no Omarchy install.
    fn default() -> Self {
        Self {
            bg: Color32::from_rgb(0x0a, 0x0a, 0x0a),
            fg: Color32::from_rgb(0xFF, 0xF5, 0xEE),
            accent: Color32::from_rgb(0x8F, 0xEC, 0xD5),
            accent2: Color32::from_rgb(0x7c, 0xf0, 0xef),
            alert: Color32::from_rgb(0xD3, 0x5F, 0x5F),
            dim: Color32::from_rgb(0x64, 0x6d, 0x7a),
        }
    }
}

/// Linear blend in gamma space; good enough for UI chrome and cheap.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Multiply alpha, keeping RGB. Used everywhere for the fade window.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb(
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
    ))
}

fn omarchy_theme_dir() -> Option<PathBuf> {
    crate::config::config_dir()
        .and_then(|d| d.parent().map(PathBuf::from))
        .map(|c| c.join("omarchy/current/theme"))
}

/// Identity of the currently-loaded theme, so we can tell when it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    target: Option<PathBuf>,
    mtime: Option<SystemTime>,
}

fn stamp(dir: &std::path::Path) -> Stamp {
    Stamp {
        target: std::fs::read_link(dir).ok(),
        mtime: std::fs::metadata(dir.join("colors.toml"))
            .and_then(|m| m.modified())
            .ok(),
    }
}

/// Reads the `key = "#rrggbb"` pairs out of an Omarchy `colors.toml`.
///
/// Hand-rolled rather than routed through `toml` because the file is a flat
/// list of string assignments and we want it to survive any stray keys.
fn read_omarchy(dir: &std::path::Path) -> Option<Vec<(String, Color32)>> {
    let text = std::fs::read_to_string(dir.join("colors.toml")).ok()?;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim().trim_matches('"');
        if let Some(c) = parse_hex(v) {
            out.push((k.trim().to_string(), c));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Owns the palette and refreshes it when the Omarchy theme changes.
pub struct Theme {
    pub palette: Palette,
    cfg: ThemeConfig,
    dir: Option<PathBuf>,
    stamp: Option<Stamp>,
    next_poll: Instant,
}

impl Theme {
    pub fn new(cfg: ThemeConfig) -> Self {
        let dir = cfg.follow_omarchy.then(omarchy_theme_dir).flatten();
        let mut t = Self {
            palette: Palette::default(),
            cfg,
            dir,
            stamp: None,
            next_poll: Instant::now(),
        };
        t.reload();
        t
    }

    /// Cheap to call every frame; only touches the filesystem every
    /// [`POLL_INTERVAL`] and only rebuilds the palette when something moved.
    /// Returns true if the palette changed.
    pub fn poll(&mut self) -> bool {
        let Some(dir) = self.dir.clone() else {
            return false;
        };
        if Instant::now() < self.next_poll {
            return false;
        }
        self.next_poll = Instant::now() + POLL_INTERVAL;

        let now = stamp(&dir);
        if self.stamp.as_ref() == Some(&now) {
            return false;
        }
        let before = self.palette;
        self.reload();
        self.palette != before
    }

    fn reload(&mut self) {
        let mut p = Palette::default();

        if let Some(dir) = &self.dir {
            self.stamp = Some(stamp(dir));
            if let Some(colors) = read_omarchy(dir) {
                let get = |name: &str| colors.iter().find(|(k, _)| k == name).map(|(_, c)| *c);
                if let Some(c) = get("background") {
                    p.bg = c;
                }
                if let Some(c) = get("foreground") {
                    p.fg = c;
                }
                // Prefer the theme's declared accent; fall back to the green
                // slot, which is the vivid one in most terminal palettes.
                if let Some(c) = get("accent").or_else(|| get("color2")) {
                    p.accent = c;
                }
                if let Some(c) = get("color6").or_else(|| get("cursor")) {
                    p.accent2 = c;
                }
                if let Some(c) = get("color1") {
                    p.alert = c;
                }
                if let Some(c) = get("color7").or_else(|| get("color8")) {
                    p.dim = c;
                }
            }
        }

        // Explicit config colours win over whatever the theme said.
        let over = |slot: &mut Color32, s: &Option<String>| {
            if let Some(c) = s.as_deref().and_then(parse_hex) {
                *slot = c;
            }
        };
        over(&mut p.bg, &self.cfg.background);
        over(&mut p.fg, &self.cfg.foreground);
        over(&mut p.accent, &self.cfg.accent);
        over(&mut p.accent2, &self.cfg.accent2);
        over(&mut p.alert, &self.cfg.alert);
        over(&mut p.dim, &self.cfg.dim);

        self.palette = p;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("#8FECD5"), Some(Color32::from_rgb(143, 236, 213)));
        assert_eq!(parse_hex("8FECD5"), Some(Color32::from_rgb(143, 236, 213)));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("not a colour"), None);
    }

    #[test]
    fn mix_endpoints_and_midpoint() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(100, 200, 255);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color32::from_rgb(50, 100, 128));
        // Out-of-range t clamps rather than overshooting into wraparound.
        assert_eq!(mix(a, b, 5.0), b);
        assert_eq!(mix(a, b, -5.0), a);
    }

    #[test]
    fn alpha_scales_and_clamps() {
        let c = Color32::from_rgb(10, 20, 30);
        assert_eq!(alpha(c, 1.0).a(), 255);
        assert_eq!(alpha(c, 0.0).a(), 0);
        assert_eq!(alpha(c, 9.0).a(), 255);
        // RGB must survive untouched — these are unmultiplied.
        assert_eq!(alpha(c, 0.5).to_srgba_unmultiplied()[0], 10);
    }

    #[test]
    fn config_colours_override_theme() {
        let cfg = ThemeConfig {
            follow_omarchy: false,
            accent: Some("#ff0000".into()),
            ..Default::default()
        };
        let t = Theme::new(cfg);
        assert_eq!(t.palette.accent, Color32::from_rgb(255, 0, 0));
        // Untouched slots keep the built-in fallback.
        assert_eq!(t.palette.bg, Palette::default().bg);
    }
}
