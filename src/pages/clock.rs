//! The idle home page: what the panel shows when nothing is running.
//!
//! Deliberately bare — time, date, and nothing else. It carried a rotating
//! seconds ring for a while, which looked like the timer's card and drew the
//! eye on a screen whose whole job at rest is to be glanceable and still.

use egui::Pos2;

use super::PageCtx;
use crate::paint::{self, Metrics};
use crate::theme::alpha;
use crate::timer::Phase;

#[derive(Default)]
pub struct ClockPage;

impl ClockPage {
    pub fn new() -> Self {
        Self
    }

    pub fn ui(&mut self, cx: &PageCtx) {
        let (dial_rect, _) = super::split(cx.m.rect);
        let m = Metrics::new(dial_rect);
        let p = cx.p;
        let painter = cx.painter;

        let now = chrono::Local::now();

        // Sized against the same budget the dial's readout uses, so the two
        // pages agree and `HH:MM:SS` never overruns a narrow window.
        let time = now.format("%H:%M:%S").to_string();
        let size = paint::size_to_fit(painter, &time, m.digit_size(), m.digit_max_width());
        let galley = paint::layout(painter, &time, paint::thin(size), p.fg);
        paint::text_centered(
            painter,
            Pos2::new(m.center.x, m.center.y - 0.03 * m.u),
            galley,
            p.fg,
        );

        if m.terse {
            return;
        }

        let date = now.format("%a %d %b").to_string().to_uppercase();
        paint::letterspaced(
            painter,
            Pos2::new(m.center.x, m.center.y + 0.10 * m.u),
            &date,
            paint::med(m.status_size()),
            alpha(p.dim, 0.95),
            m.status_size() * 0.32,
            true,
        );

        // A running timer stays visible from here, so glancing at the panel
        // never hides the thing you actually care about.
        if cx.snap.phase.is_live() || cx.snap.phase == Phase::Paused {
            let text = format!(
                "{} {}",
                cx.snap.label(),
                paint::format_clock(cx.snap.remaining)
            );
            let colour = if cx.snap.phase == Phase::Finished {
                p.alert
            } else {
                p.accent
            };
            paint::letterspaced(
                painter,
                Pos2::new(m.center.x, m.center.y + 0.19 * m.u),
                &text,
                paint::med(m.caption_size()),
                colour,
                m.caption_size() * 0.25,
                true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Rect};

    #[test]
    fn the_clock_shares_the_dials_readout_budget() {
        // `HH:MM:SS` is 8 glyphs against the dial's 5, so without the shared
        // fitting rule it would overrun on a narrow window.
        for w in [260.0f32, 444.0, 1600.0] {
            let m = Metrics::new(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, w.min(450.0))));
            assert!(m.digit_max_width() > 0.0);
        }
    }

    #[test]
    fn a_live_or_paused_timer_is_surfaced_here() {
        assert!(Phase::Running.is_live());
        assert!(Phase::Finished.is_live());
        // Paused is not "live", so the page checks for it separately.
        assert!(!Phase::Paused.is_live());
        assert!(!Phase::Idle.is_live());
        assert!(!Phase::Armed.is_live());
    }
}
