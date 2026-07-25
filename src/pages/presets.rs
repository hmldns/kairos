//! Preset tiles. Faster than dialling for the durations you actually use.
//!
//! A tap does not just set the value — it hands the dial a wind-up target, so
//! the card spins to it with the detents whizzing past. Same code path a
//! finger takes, so it sounds like a dial being wound rather than a jump cut.

use egui::{Pos2, Rect, Sense, Vec2};

use super::PageCtx;
use crate::paint::{self, Metrics};
use crate::theme::alpha;

/// Minimum touch target. ~11 mm on the EDGE panel, which is a fingertip.
const MIN_TILE: f32 = 48.0;

/// What a tap produced, for the app to route to the dial.
pub struct Picked {
    pub secs: f32,
}

#[derive(Default)]
pub struct PresetsPage {
    /// Index of the tile under the finger, for the pressed state.
    active: Option<usize>,
}

impl PresetsPage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &PageCtx) -> Option<Picked> {
        let m = &cx.m;
        let p = cx.p;
        let painter = cx.painter;

        let values = &cx.cfg.dial.presets;
        if values.is_empty() {
            return None;
        }

        let cols = columns(m.rect, values.len());
        let rows = values.len().div_ceil(cols);

        // Leave room for the page dots the carousel draws along the bottom.
        let pad = 0.03 * m.u;
        let area = Rect::from_min_max(
            m.rect.min + Vec2::splat(pad),
            Pos2::new(m.rect.max.x - pad, m.rect.max.y - 0.09 * m.u),
        );
        let gap = 0.02 * m.u;
        let tw = (area.width() - gap * (cols - 1) as f32) / cols as f32;
        let th = (area.height() - gap * (rows - 1) as f32) / rows as f32;

        let mut picked = None;

        for (i, &mins) in values.iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            let tile = Rect::from_min_size(
                Pos2::new(
                    area.min.x + col as f32 * (tw + gap),
                    area.min.y + row as f32 * (th + gap),
                ),
                Vec2::new(tw, th),
            );

            let response = if cx.interactive {
                let r = ui.interact(tile, ui.id().with(("preset", i)), Sense::click());
                if r.is_pointer_button_down_on() {
                    self.active = Some(i);
                }
                if r.clicked() {
                    picked = Some(Picked {
                        secs: mins as f32 * 60.0,
                    });
                }
                Some(r)
            } else {
                None
            };

            let hot = self.active == Some(i)
                && response
                    .as_ref()
                    .is_some_and(|r| r.is_pointer_button_down_on());

            let border = if hot { p.accent } else { alpha(p.dim, 0.5) };
            painter.rect_filled(
                tile,
                m.hair * 2.0,
                if hot {
                    alpha(p.accent, 0.14)
                } else {
                    alpha(p.dim, 0.06)
                },
            );
            painter.rect_stroke(
                tile,
                m.hair * 2.0,
                egui::Stroke::new(m.hair, border),
                egui::StrokeKind::Inside,
            );

            // The number and its unit have to clear each other: a galley is
            // line-height tall, not cap-height, so they need more separation
            // than the digits alone suggest.
            let size = (th * 0.42).min(tw * 0.42).max(8.0);
            let galley = paint::layout(painter, &mins.to_string(), paint::thin(size), p.fg);
            paint::text_centered(
                painter,
                Pos2::new(tile.center().x, tile.center().y - size * 0.26),
                galley,
                if hot { p.accent } else { p.fg },
            );

            if th > MIN_TILE * 0.9 {
                paint::letterspaced(
                    painter,
                    Pos2::new(tile.center().x, tile.center().y + size * 0.62),
                    "MIN",
                    paint::med((size * 0.24).max(6.0)),
                    alpha(p.dim, 0.9),
                    size * 0.06,
                    true,
                );
            }
        }

        if ui.ctx().input(|i| !i.pointer.any_down()) {
            self.active = None;
        }

        picked
    }
}

/// Choose a column count that keeps tiles finger-sized.
///
/// Two columns on the narrow 10 cm window, more as the window widens — driven
/// by the actual pixel budget rather than a hardcoded breakpoint, so it also
/// does the right thing on the full 1600 px strip.
fn columns(rect: Rect, count: usize) -> usize {
    let m = Metrics::new(rect);
    let want = if m.rect.width() / m.rect.height() >= crate::paint::WIDE_ASPECT {
        4
    } else {
        2
    };
    // Never make a tile narrower than a fingertip, and never more columns than
    // there are tiles to put in them.
    let max_by_width = ((rect.width() / MIN_TILE).floor() as usize).max(1);
    want.min(max_by_width).min(count).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn rect(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), Vec2::new(w, h))
    }

    #[test]
    fn the_ten_centimetre_window_gets_two_columns() {
        assert_eq!(columns(rect(444.0, 450.0), 7), 2);
    }

    #[test]
    fn a_wide_window_gets_four() {
        assert_eq!(columns(rect(1600.0, 450.0), 7), 4);
    }

    #[test]
    fn columns_never_exceed_the_number_of_presets() {
        assert_eq!(columns(rect(1600.0, 450.0), 3), 3);
        assert_eq!(columns(rect(1600.0, 450.0), 1), 1);
    }

    #[test]
    fn tiles_never_get_narrower_than_a_fingertip() {
        for w in [100.0f32, 150.0, 260.0, 444.0, 1600.0] {
            let c = columns(rect(w, 450.0), 7);
            assert!(c >= 1);
            assert!(
                w / c as f32 >= MIN_TILE * 0.99,
                "{w}px split into {c} columns gives {}px tiles",
                w / c as f32
            );
        }
    }

    #[test]
    fn every_preset_fits_in_the_grid() {
        for count in 1..=12usize {
            for (w, h) in [(444.0, 450.0), (1600.0, 450.0), (260.0, 260.0)] {
                let cols = columns(rect(w, h), count);
                let rows = count.div_ceil(cols);
                assert!(cols * rows >= count, "{count} presets lost cells");
            }
        }
    }
}
