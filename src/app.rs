//! The app shell: carousel, gesture routing, and the repaint policy.

use std::time::Instant;

use egui::{Sense, Vec2};

use crate::audio::Audio;
use crate::cli::Args;
use crate::config::Config;
use crate::pages::{clock::ClockPage, dial::DialPage, presets::PresetsPage, PageCtx};
use crate::paint::{self, Metrics};
use crate::theme::Theme;
use crate::timer::{Phase, Timer};

pub const PAGES: usize = 3;
pub const PAGE_CLOCK: usize = 0;
pub const PAGE_DIAL: usize = 1;
pub const PAGE_PRESETS: usize = 2;

/// Carousel spring stiffness. High enough to feel immediate, damped enough not
/// to wobble.
const SLIDE_SPEED: f32 = 9.0;
/// A horizontal swipe must beat this fraction of the window width to commit.
const SWIPE_FRACTION: f32 = 0.07;
/// ...and be at least this much more horizontal than vertical.
const SWIPE_RATIO: f32 = 1.3;
/// How far a finger may wander and still be considered to have stayed put, in
/// points.
///
/// One number, because three separate mechanisms have to agree on when a press
/// stops being a tap: egui's click detection, the long-press-to-reset, and the
/// swipe below. When they disagree, the gap between them is a gesture that
/// nothing claims — which is a tap that silently does nothing.
///
/// egui defaults to 6, a *mouse's* worth of slop — about 1.3 mm on the EDGE. A
/// finger rolls further than that just landing and letting go: the contact
/// patch spreads on the way down and shrinks off-centre on the way up, and the
/// reported position follows it.
pub const TOUCH_SLOP: f32 = 24.0;

/// How far the finger must travel before a press counts as a swipe *attempt*.
///
/// Until this is passed the gesture is still potentially a tap, and the page
/// underneath stays interactive. Treating the mere press as a swipe made every
/// tap dead: `swipe_from` went `Some` on press, which marked the carousel as
/// sliding, which made the page non-interactive — so the tap was never seen.
///
/// It must therefore sit *strictly past* [`TOUCH_SLOP`], never before it. At 8
/// points — below the slop — the carousel engaged while a tap was still
/// perfectly possible, took the page out of the interaction pass, and then
/// failed to commit the swipe either, because that needs 7% of the width. The
/// gesture fell between the two and nothing happened at all.
const SWIPE_ACTIVATE: f32 = TOUCH_SLOP + 4.0;

/// Retune egui's click detection from a mouse to a finger.
///
/// Nothing else blurs as a result. A spin is claimed by a drag-only widget,
/// which egui hands over immediately without waiting on the click/drag
/// decision; a page swipe is measured from raw pointer state, not from egui's
/// notion of a drag; and `has_moved_too_much_for_a_click` is sticky across the
/// whole press, so a finger that genuinely travels still cannot end as a tap
/// however it comes to rest.
pub fn tune_for_touch(ctx: &egui::Context) {
    ctx.options_mut(|o| o.input_options.max_click_dist = TOUCH_SLOP);
}

/// What the finger currently down is doing.
///
/// **Classification happens once, at the press, and is never revisited until
/// the finger lifts.** That is the whole point of this type. The previous code
/// asked "may this page swipe from where the finger is *now*?" every frame,
/// which meant a dial spin turned into a page swipe partway through: a finger
/// tracing a circle inevitably drifts out of the graduated ring into the hub
/// or past the card's edge, and at that instant the swipe question re-opened
/// and answered yes — mid-spin.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Gesture {
    /// Nothing down.
    None,
    /// The dial's ring owns this one. The carousel stays out of it entirely,
    /// however far the finger wanders afterwards.
    Dial,
    /// Down somewhere the carousel may claim, but still short of the travel
    /// that would prove it a swipe — so it could yet be a tap.
    Pending {
        start: egui::Pos2,
        base: f32,
        last: egui::Pos2,
    },
    /// Committed to changing page.
    Swiping {
        start: egui::Pos2,
        base: f32,
        last: egui::Pos2,
    },
}

impl Gesture {
    /// Advance one frame. Returns the page direction when a swipe commits.
    ///
    /// `allowed` is consulted *only* in the [`Gesture::None`] arm — that is
    /// what latches the decision for the rest of the gesture.
    fn step(
        &mut self,
        down: bool,
        pos: Option<egui::Pos2>,
        allowed: bool,
        page_pos: f32,
        width: f32,
    ) -> Option<i32> {
        if !down {
            let committed = match *self {
                Self::Swiping { start, last, .. } => {
                    let dx = last.x - start.x;
                    let far_enough = width > 0.0 && dx.abs() / width > SWIPE_FRACTION;
                    far_enough.then_some(if dx < 0.0 { 1 } else { -1 })
                }
                _ => None,
            };
            *self = Self::None;
            return committed;
        }

        let p = pos?;

        match self {
            Self::None => {
                *self = if allowed {
                    Self::Pending {
                        start: p,
                        base: page_pos,
                        last: p,
                    }
                } else {
                    Self::Dial
                };
            }
            // Latched: the ring keeps it for the whole gesture.
            Self::Dial => {}
            Self::Pending { start, base, last } => {
                *last = p;
                let d = p - *start;
                if d.x.abs() > d.y.abs() * SWIPE_RATIO && d.x.abs() >= SWIPE_ACTIVATE {
                    *self = Self::Swiping {
                        start: *start,
                        base: *base,
                        last: p,
                    };
                }
            }
            Self::Swiping { last, .. } => *last = p,
        }
        None
    }

    /// `(page position at press, fraction of a page travelled)`, while swiping.
    fn follow(&self, width: f32) -> Option<(f32, f32)> {
        match self {
            Self::Swiping { start, base, last } if width > 0.0 => {
                Some((*base, (last.x - start.x) / width))
            }
            _ => None,
        }
    }

    /// True only once a swipe is committed — a merely *possible* swipe must not
    /// stop the page underneath from taking taps.
    fn is_swiping(&self) -> bool {
        matches!(self, Self::Swiping { .. })
    }
}

pub struct KairosApp {
    cfg: Config,
    theme: Theme,
    timer: Timer,
    audio: Audio,

    clock: ClockPage,
    dial: DialPage,
    presets: PresetsPage,

    /// Fractional page position; integral when settled.
    pos: f32,
    target: usize,
    /// What the finger currently down is doing. See [`Gesture`].
    gesture: Gesture,

    last_frame: Instant,
}

impl KairosApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config, args: &Args) -> Self {
        paint::install_fonts(&cc.egui_ctx);
        tune_for_touch(&cc.egui_ctx);

        let audio = Audio::new(cfg.sound.clone());
        let timer = Timer::new(audio.clone(), cfg.sound.clone(), args.time_scale);
        timer.attach_ctx(cc.egui_ctx.clone());

        // An explicit --start wins over a restored session. Restoring first
        // would leave the timer Running, and `select` deliberately ignores
        // changes while running — so the requested duration was swallowed.
        match (args.repeat, args.start, args.hold) {
            // A repeating cycle supersedes anything saved, same as --start.
            (Some(mut rp), _, _) => {
                rp.rounds = args.rounds;
                timer.reset();
                timer.set_repeat(Some(rp));
                timer.start();
            }
            (None, Some(secs), _) => {
                timer.reset();
                timer.select(secs);
                timer.start();
            }
            // Armed and waiting: dial it further or tap the centre to run.
            (None, None, Some(secs)) => {
                timer.reset();
                timer.select(secs);
            }
            (None, None, None) => timer.restore(),
        }

        let start_page = args
            .page
            .unwrap_or(if args.start.is_some() || args.repeat.is_some() {
                PAGE_DIAL
            } else {
                PAGE_CLOCK
            });

        Self {
            theme: Theme::new(cfg.theme.clone()),
            dial: DialPage::new(cfg.dial.max_minutes),
            clock: ClockPage::new(),
            presets: PresetsPage::new(),
            cfg,
            timer,
            audio,
            pos: start_page as f32,
            target: start_page,
            gesture: Gesture::None,
            last_frame: Instant::now(),
        }
    }

    fn goto(&mut self, page: usize) {
        self.target = page.min(PAGES - 1);
    }

    /// Pages other than the dial swipe from anywhere. On the dial only the
    /// graduated ring is reserved — winding the timer and changing page would
    /// otherwise be the same gesture. The hub in the middle is a generous
    /// swipe target (~213 px across at the 10 cm size) and taps there still
    /// start and pause, because a tap is not a drag.
    fn swipe_allowed_at(&self, page: usize, pos: egui::Pos2, m: &Metrics) -> bool {
        if page != PAGE_DIAL {
            return true;
        }
        let (dial_rect, _) = crate::pages::split(m.rect);
        // Only the graduated ring is off limits; the hub and the corners are
        // the carousel's, which is what gives the swipe somewhere to start.
        crate::pages::region_at(dial_rect, pos) != crate::pages::Region::Ring
    }

    /// Hit rectangle for one of the page dots, generous enough for a fingertip.
    fn dot_rect(&self, m: &Metrics, y: f32, page: usize) -> egui::Rect {
        let gap = (0.011 * m.u).max(2.0) * 4.0;
        let total = gap * (PAGES - 1) as f32;
        let x = m.center.x - total / 2.0 + gap * page as f32;
        let r = (gap * 0.5).max(22.0);
        egui::Rect::from_center_size(egui::pos2(x, y), egui::vec2(r * 2.0, r * 2.0))
    }

    /// The dots double as buttons. On a dial that owns most of the surface,
    /// this is the one page control that can never be ambiguous.
    fn handle_dots(&mut self, ui: &mut egui::Ui, m: &Metrics, y: f32) {
        for page in 0..PAGES {
            let r = ui.interact(
                self.dot_rect(m, y, page),
                ui.id().with(("dot", page)),
                Sense::click(),
            );
            if r.clicked() {
                self.goto(page);
            }
        }
    }

    /// The swipe is read from raw pointer state, not an `egui` widget.
    ///
    /// While this was a full-rect `Sense::drag()` widget, clicks on the page
    /// beneath it never arrived: the dial's start button and the preset tiles
    /// were dead. Verified directly against the compositor with synthetic
    /// input — with the widget registered a tap on the hub did nothing, and
    /// with it suppressed the same tap started the timer.
    ///
    /// The exact interaction inside egui was not pinned down: an isolated
    /// repro of "click widget over full-rect drag widget" *does* deliver the
    /// click, with or without pointer jitter, so something about the real
    /// frame sequence differs. Registering no widget at all sidesteps the
    /// question entirely.
    ///
    /// Each gesture now uses the mechanism that suits it. Taps stay egui
    /// widgets, because a tap can arrive as a single press+release inside one
    /// frame and only egui's click detection spans that. A swipe is inherently
    /// many frames of travel, so raw pointer state tracks it perfectly well —
    /// and registers nothing that could take priority over a page's buttons.
    fn handle_swipe(&mut self, ui: &mut egui::Ui, m: &Metrics) {
        let (down, pos) = ui
            .ctx()
            .input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));

        // `allowed` is only consulted when classifying a *new* press — see
        // `Gesture::step`.
        let allowed = pos.is_some_and(|p| self.swipe_allowed_at(self.target, p, m));
        let committed = self
            .gesture
            .step(down, pos, allowed, self.pos, m.rect.width());

        if let Some(dir) = committed {
            let next = (self.target as i32 + dir).clamp(0, PAGES as i32 - 1);
            self.goto(next as usize);
        }

        if let Some((base, dx)) = self.gesture.follow(m.rect.width()) {
            // Follow the finger, with resistance past the ends.
            let raw = base - dx;
            self.pos = if raw < 0.0 {
                raw * 0.35
            } else if raw > (PAGES - 1) as f32 {
                (PAGES - 1) as f32 + (raw - (PAGES - 1) as f32) * 0.35
            } else {
                raw
            };
        }
    }

    fn handle_keys(&mut self, ui: &egui::Ui) {
        use egui::Key;
        let (left, right, space, esc) = ui.ctx().input(|i| {
            (
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Space),
                i.key_pressed(Key::Escape),
            )
        });
        if left && self.target > 0 {
            self.goto(self.target - 1);
        }
        if right {
            self.goto(self.target + 1);
        }
        if space {
            self.timer.toggle();
            self.goto(PAGE_DIAL);
        }
        if esc {
            self.timer.reset();
        }
    }
}

impl eframe::App for KairosApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = self.theme.palette.bg;
        let f = |x: u8| (x as f32 / 255.0).powf(2.2);
        [f(c.r()), f(c.g()), f(c.b()), 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;

        if self.theme.poll() {
            ui.ctx().request_repaint();
        }
        let palette = self.theme.palette;

        let full = ui.max_rect();
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, palette.bg);

        let m = Metrics::new(full);
        self.handle_keys(ui);
        self.handle_swipe(ui, &m);

        // Spring toward the target page.
        let settled = (self.pos - self.target as f32).abs() < 0.001;
        if !self.gesture.is_swiping() && !settled {
            self.pos += (self.target as f32 - self.pos) * (dt * SLIDE_SPEED).min(1.0);
            if (self.pos - self.target as f32).abs() < 0.002 {
                self.pos = self.target as f32;
            }
        }
        // A page stops taking input only once a swipe has actually engaged —
        // not merely because a finger went down on it.
        let sliding = (self.pos - self.target as f32).abs() > 0.002 || self.gesture.is_swiping();

        let snap = self.timer.snapshot();

        // Draw every page that has any part on screen, offset by its distance
        // from the current position.
        for page in 0..PAGES {
            let offset = (page as f32 - self.pos) * full.width();
            if offset.abs() >= full.width() {
                continue;
            }
            let page_rect = full.translate(Vec2::new(offset, 0.0));
            let interactive = !sliding && page == self.target;

            let clipped = painter.with_clip_rect(full.intersect(page_rect));
            let cx = PageCtx {
                painter: &clipped,
                m: Metrics::new(page_rect),
                p: &palette,
                timer: &self.timer,
                audio: &self.audio,
                cfg: &self.cfg,
                snap,
                dt,
                interactive,
            };

            match page {
                PAGE_CLOCK => self.clock.ui(&cx),
                PAGE_DIAL => self.dial.ui(ui, &cx),
                PAGE_PRESETS => {
                    if let Some(picked) = self.presets.ui(ui, &cx) {
                        // Hand the value to the dial as a wind-up target so it
                        // spins there audibly, then follow it over.
                        self.dial.wind_to(snap.remaining, picked.secs);
                        self.goto(PAGE_DIAL);
                    }
                }
                _ => {}
            }
        }

        let dots_y = full.max.y - 0.035 * m.u;
        paint::page_dots(&painter, &m, dots_y, PAGES, self.pos, &palette);
        self.handle_dots(ui, &m, dots_y);

        // Repaint policy: continuous whenever something is moving, otherwise
        // just fast enough for the clock's second hand.
        let busy = sliding
            || self.dial.animating()
            || matches!(snap.phase, Phase::Running | Phase::Finished);
        if busy {
            ui.ctx().request_repaint();
        } else {
            let fps = self.cfg.dial.idle_fps.clamp(1.0, 120.0);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f32(1.0 / fps));
        }
    }
}

/// Clamp a page index coming from the command line.
pub fn parse_page(s: &str) -> anyhow::Result<usize> {
    match s.to_ascii_lowercase().as_str() {
        "clock" | "time" => Ok(PAGE_CLOCK),
        "dial" | "timer" => Ok(PAGE_DIAL),
        "presets" | "preset" => Ok(PAGE_PRESETS),
        other => anyhow::bail!("unknown page {other:?}; try clock, dial or presets"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    const W: f32 = 444.0;

    /// Feed a whole gesture: press at `start`, drag through `path`, release.
    /// `allowed` is what `swipe_allowed_at` would say *at the press*.
    fn gesture(allowed: bool, start: egui::Pos2, path: &[egui::Pos2]) -> (Gesture, Option<i32>) {
        let mut g = Gesture::None;
        g.step(true, Some(start), allowed, 1.0, W);
        for p in path {
            // A real frame re-evaluates `allowed` from wherever the finger is
            // now. Passing the opposite value proves it is never consulted
            // again — which is exactly what the spin-becomes-swipe bug was.
            g.step(true, Some(*p), !allowed, 1.0, W);
        }
        let committed = g.step(
            false,
            path.last().copied().or(Some(start)),
            !allowed,
            1.0,
            W,
        );
        (g, committed)
    }

    #[test]
    fn a_spin_that_wanders_off_the_ring_never_becomes_a_swipe() {
        // The reported bug. A finger tracing the graduated ring drifts inward
        // to the hub and outward past the card; both are places the carousel
        // would happily claim a *new* press. It must not claim this one.
        let mut g = Gesture::None;
        g.step(true, Some(pos2(222.0, 30.0)), false, 1.0, W); // press on the ring
        assert_eq!(g, Gesture::Dial);

        // Now wander far and wide, horizontally, with `allowed` saying yes.
        for x in (30..420).step_by(10) {
            g.step(true, Some(pos2(x as f32, 225.0)), true, 1.0, W);
            assert_eq!(g, Gesture::Dial, "the ring must keep the gesture");
        }
        let committed = g.step(false, Some(pos2(420.0, 225.0)), true, 1.0, W);
        assert_eq!(committed, None, "a spin must never change page");
        assert_eq!(g, Gesture::None);
    }

    #[test]
    fn a_horizontal_drag_from_the_hub_changes_page() {
        let path: Vec<_> = (1..=12)
            .map(|i| pos2(222.0 - i as f32 * 20.0, 225.0))
            .collect();
        let (g, committed) = gesture(true, pos2(222.0, 225.0), &path);
        assert_eq!(committed, Some(1), "leftward swipe goes to the next page");
        assert_eq!(g, Gesture::None);
    }

    #[test]
    fn a_rightward_drag_goes_back_a_page() {
        let path: Vec<_> = (1..=12)
            .map(|i| pos2(222.0 + i as f32 * 20.0, 225.0))
            .collect();
        let (_, committed) = gesture(true, pos2(222.0, 225.0), &path);
        assert_eq!(committed, Some(-1));
    }

    #[test]
    fn a_still_press_stays_a_tap() {
        // Nothing moved, so it never engages and the page keeps taking taps.
        let mut g = Gesture::None;
        g.step(true, Some(pos2(222.0, 225.0)), true, 1.0, W);
        assert!(matches!(g, Gesture::Pending { .. }));
        assert!(
            !g.is_swiping(),
            "a possible swipe must not disable the page"
        );
        let committed = g.step(false, Some(pos2(222.0, 225.0)), true, 1.0, W);
        assert_eq!(committed, None);
    }

    #[test]
    fn a_tap_with_a_few_pixels_of_jitter_stays_a_tap() {
        let path = [pos2(224.0, 227.0), pos2(225.0, 226.0)];
        let (_, committed) = gesture(true, pos2(222.0, 225.0), &path);
        assert_eq!(
            committed, None,
            "{}px of jitter must not turn into a swipe",
            3
        );
    }

    #[test]
    fn a_roll_within_the_touch_slop_never_engages_the_carousel() {
        // The second half of the missed-tap bug. Engaging takes the page out
        // of the interaction pass, so egui's click — which is still perfectly
        // valid at this distance — lands on a widget that no longer exists and
        // is discarded. Meanwhile the swipe does not commit either, needing 7%
        // of the width. Anything the click detector would still accept must
        // therefore leave the carousel asleep.
        for roll in [4.0_f32, 9.0, 16.0, TOUCH_SLOP] {
            let mut g = Gesture::None;
            g.step(true, Some(pos2(222.0, 225.0)), true, 1.0, W);
            for i in 1..=6 {
                let p = pos2(222.0 + roll * i as f32 / 6.0, 225.0 + roll * 0.2);
                g.step(true, Some(p), true, 1.0, W);
                assert!(
                    !g.is_swiping(),
                    "{roll}px of roll must leave the page taking taps"
                );
            }
            let committed = g.step(false, Some(pos2(222.0 + roll, 225.0)), true, 1.0, W);
            assert_eq!(committed, None, "{roll}px of roll must not change page");
        }
    }

    #[test]
    fn a_deliberate_swipe_still_commits() {
        // ...and the threshold that protects the tap must not have priced the
        // swipe out of reach: a real drag past it still turns the page.
        let path: Vec<_> = (1..=8)
            .map(|i| pos2(222.0 - (SWIPE_ACTIVATE + 4.0) * i as f32, 225.0))
            .collect();
        let (_, committed) = gesture(true, pos2(222.0, 225.0), &path);
        assert_eq!(committed, Some(1));
    }

    #[test]
    fn a_vertical_drag_is_not_a_swipe() {
        let path: Vec<_> = (1..=12)
            .map(|i| pos2(224.0, 225.0 + i as f32 * 20.0))
            .collect();
        let (_, committed) = gesture(true, pos2(222.0, 225.0), &path);
        assert_eq!(committed, None);
    }

    #[test]
    fn a_short_horizontal_flick_engages_but_does_not_commit() {
        // Past the activation distance, so the page follows the finger, but
        // short of the commit fraction, so it springs back. The two thresholds
        // are independent, and raising the first one to clear the touch slop
        // squeezed the gap between them — if it ever closes, a swipe commits
        // the instant it engages and there is no peek-and-change-your-mind.
        let d = SWIPE_ACTIVATE + 1.0;
        assert!(
            d < SWIPE_FRACTION * W,
            "nothing engages without committing at {W}px wide"
        );
        let path = [pos2(222.0 - d + 1.0, 225.0), pos2(222.0 - d, 225.0)];
        let mut g = Gesture::None;
        g.step(true, Some(pos2(222.0, 225.0)), true, 1.0, W);
        for p in path {
            g.step(true, Some(p), true, 1.0, W);
        }
        assert!(
            g.is_swiping(),
            "{d}px is past the {SWIPE_ACTIVATE}px activation"
        );
        assert!(g.follow(W).is_some());
        let committed = g.step(false, Some(path[1]), true, 1.0, W);
        assert_eq!(committed, None, "but under {SWIPE_FRACTION} of the width");
    }

    #[test]
    fn follow_reports_the_travel_as_a_fraction_of_a_page() {
        let mut g = Gesture::None;
        g.step(true, Some(pos2(222.0, 225.0)), true, 1.0, W);
        g.step(true, Some(pos2(222.0 - W / 4.0, 225.0)), true, 1.0, W);
        let (base, dx) = g.follow(W).expect("engaged");
        assert_eq!(base, 1.0);
        assert!((dx + 0.25).abs() < 1e-4, "got {dx}");
    }

    #[test]
    fn a_release_with_no_press_does_nothing() {
        let mut g = Gesture::None;
        assert_eq!(g.step(false, Some(pos2(1.0, 1.0)), true, 1.0, W), None);
        assert_eq!(g, Gesture::None);
    }

    #[test]
    fn a_zero_width_window_cannot_divide_by_zero() {
        let mut g = Gesture::None;
        g.step(true, Some(pos2(0.0, 0.0)), true, 1.0, 0.0);
        g.step(true, Some(pos2(50.0, 0.0)), true, 1.0, 0.0);
        assert!(g.follow(0.0).is_none());
        assert_eq!(g.step(false, Some(pos2(50.0, 0.0)), true, 1.0, 0.0), None);
    }

    #[test]
    fn page_names_map_to_indices() {
        assert_eq!(parse_page("clock").unwrap(), PAGE_CLOCK);
        assert_eq!(parse_page("DIAL").unwrap(), PAGE_DIAL);
        assert_eq!(parse_page("presets").unwrap(), PAGE_PRESETS);
        assert!(parse_page("nope").is_err());
    }

    #[test]
    fn every_page_index_is_in_range() {
        for p in [PAGE_CLOCK, PAGE_DIAL, PAGE_PRESETS] {
            assert!(p < PAGES);
        }
    }
}
