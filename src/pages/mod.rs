//! The three carousel pages and the context they share.

pub mod clock;
pub mod dial;
pub mod presets;

use egui::{Painter, Rect};

use crate::audio::Audio;
use crate::config::Config;
use crate::paint::Metrics;
use crate::theme::Palette;
use crate::timer::{Snapshot, Timer};

/// Everything a page needs that it does not own itself.
pub struct PageCtx<'a> {
    pub painter: &'a Painter,
    pub m: Metrics,
    pub p: &'a Palette,
    pub timer: &'a Timer,
    pub audio: &'a Audio,
    pub cfg: &'a Config,
    pub snap: Snapshot,
    /// Seconds since the last frame, for animations.
    pub dt: f32,
    /// False while the carousel is mid-slide, so a page in motion does not
    /// swallow the gesture that is moving it.
    pub interactive: bool,
}

/// The readout column is capped at this multiple of the dial's width. Beyond
/// it the column stops growing and the pair is centred instead, so a very wide
/// window does not strand the text far off to the right.
const COLUMN_MAX: f32 = 1.25;

/// Which part of the dial a touch landed on.
///
/// The card fills the window almost edge to edge, so "the dial owns its whole
/// interior" left nowhere to swipe from — about 18 px of corner at 444x450.
/// Splitting it means each region can own exactly one gesture:
///
/// * [`Region::Ring`] — the graduated band. Spins the card, and nothing else.
/// * [`Region::Hub`] — the middle. Tap to start or pause, hold to reset; a
///   *drag* here belongs to the carousel, which is what makes the page
///   swipeable without fighting the dial.
/// * [`Region::Outside`] — the corners. Carousel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Hub,
    Ring,
    Outside,
}

/// Classify a point against the dial. `dial_rect` is the square from [`split`].
pub fn region_at(dial_rect: Rect, pos: egui::Pos2) -> Region {
    let m = Metrics::new(dial_rect);
    let d = (pos - m.center).length();
    if d <= m.r_hub {
        Region::Hub
    } else if d <= m.r_card {
        Region::Ring
    } else {
        Region::Outside
    }
}

/// Split a page rect into the dial's square and an optional side column.
///
/// Below [`crate::paint::WIDE_ASPECT`] the whole rect is the dial — that is the
/// 444x450 case. Past it the dial takes a square on the left and the readout
/// moves into the freed width instead of the card growing past the short side.
pub fn split(rect: Rect) -> (Rect, Option<Rect>) {
    if !Metrics::is_wide(rect) {
        return (rect, None);
    }
    let dial_side = rect.height();
    let column = (dial_side * COLUMN_MAX).min(rect.width() - dial_side);
    let group = dial_side + column;
    let x0 = rect.min.x + (rect.width() - group) / 2.0;

    let dial = Rect::from_min_size(egui::pos2(x0, rect.min.y), egui::vec2(dial_side, dial_side));
    let side = Rect::from_min_size(
        egui::pos2(x0 + dial_side, rect.min.y),
        egui::vec2(column, rect.height()),
    );
    (dial, Some(side))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn rect(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    #[test]
    fn the_dial_splits_into_hub_ring_and_outside() {
        let r = rect(444.0, 450.0);
        let m = Metrics::new(r);
        let c = m.center;
        let at = |dx: f32| region_at(r, pos2(c.x + dx, c.y));

        assert_eq!(at(0.0), Region::Hub);
        assert_eq!(at(m.r_hub * 0.9), Region::Hub);
        assert_eq!(at(m.r_hub + 1.0), Region::Ring);
        assert_eq!(at(m.r_card * 0.95), Region::Ring);
        assert_eq!(at(m.r_card + 2.0), Region::Outside);
    }

    #[test]
    fn the_hub_is_a_usable_swipe_target() {
        // This is where a page swipe has to start, so it needs real estate.
        // At the 10 cm size the hub is a ~213 px circle.
        let m = Metrics::new(rect(444.0, 450.0));
        assert!(
            m.r_hub * 2.0 > 150.0,
            "hub is only {} px across",
            m.r_hub * 2.0
        );
    }

    #[test]
    fn the_regions_are_concentric_and_ordered() {
        for size in [260.0f32, 444.0, 1600.0] {
            let r = rect(size, size.min(450.0));
            let m = Metrics::new(r);
            assert!(m.r_hub < m.r_card, "at {size}px");
        }
    }

    #[test]
    fn the_ten_centimetre_window_gives_the_dial_everything() {
        let (dial, side) = split(rect(444.0, 450.0));
        assert!(side.is_none());
        assert_eq!(dial, rect(444.0, 450.0));
    }

    #[test]
    fn a_wide_window_yields_a_square_dial_plus_a_column() {
        let (dial, side) = split(rect(1600.0, 450.0));
        assert_eq!(dial.width(), 450.0, "dial stays square on the short side");
        assert_eq!(dial.height(), 450.0);
        let side = side.expect("wide layouts get a side column");
        assert!(
            side.min.x >= dial.max.x,
            "the column must not overlap the dial"
        );
    }

    #[test]
    fn a_very_wide_window_centres_the_pair_instead_of_stranding_the_text() {
        // Letting the column soak up all the leftover width put the readout
        // ~600 px from the dial on the 1600 px strip, with dead space between.
        let r = rect(1600.0, 450.0);
        let (dial, side) = split(r);
        let side = side.unwrap();
        assert!(side.width() <= 450.0 * COLUMN_MAX + 0.01);

        let group_left = dial.min.x;
        let group_right = side.max.x;
        let left_margin = group_left - r.min.x;
        let right_margin = r.max.x - group_right;
        assert!(
            (left_margin - right_margin).abs() < 0.01,
            "the pair should be centred: {left_margin} vs {right_margin}"
        );
        assert!(left_margin > 0.0, "a very wide window should have margins");
    }

    #[test]
    fn a_just_barely_wide_window_still_fills_the_width() {
        // At the breakpoint there is no slack to centre with, so the pair
        // should span the rect rather than shrinking away from the edges.
        let r = rect(600.0, 450.0);
        let (dial, side) = split(r);
        let side = side.unwrap();
        assert_eq!(dial.min.x, r.min.x);
        assert!((side.max.x - r.max.x).abs() < 0.01);
        assert!(side.width() > 0.0);
    }

    #[test]
    fn the_dial_is_square_at_every_wide_aspect() {
        // 450 * WIDE_ASPECT = 562.5 is the breakpoint.
        for w in [570.0f32, 600.0, 900.0, 1600.0, 2560.0] {
            let (dial, side) = split(rect(w, 450.0));
            assert!((dial.width() - dial.height()).abs() < 0.01, "at {w}px wide");
            assert!(side.is_some(), "at {w}px wide");
        }
    }

    #[test]
    fn just_below_the_breakpoint_the_dial_keeps_the_whole_rect() {
        // No side column, and no square crop — Metrics still uses the short
        // side, so the card stays circular and centred in the full width.
        let (dial, side) = split(rect(560.0, 450.0));
        assert!(side.is_none());
        assert_eq!(dial, rect(560.0, 450.0));
        assert_eq!(Metrics::new(dial).u, 450.0);
    }
}
