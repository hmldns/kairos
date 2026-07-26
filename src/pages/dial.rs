//! The dial: a graduated card rotating under a fixed index.
//!
//! Layers, outside in:
//!
//! 1. the rotating card — minor and major graduations with labels riding on it
//! 2. a screen-fixed progress arc — the at-a-glance "how far through am I",
//!    monotonic and immune to the card's rescaling
//! 3. the reading, echoed as digits
//! 4. status, and the index marker on top
//!
//! See [`crate::scale`] for why the card uses a constant angular pitch rather
//! than mapping the selected duration onto one revolution.

use std::f32::consts::TAU;
use std::time::Instant;

use egui::{Pos2, Rect, Sense, Vec2};

use super::PageCtx;
use crate::audio::Sound;
use crate::paint::{self, Metrics};
use crate::scale::{Dragger, Level, Scale, INDEX_ANGLE};
use crate::theme::{alpha, mix};
use crate::timer::Phase;

/// Press longer than this on the hub to reset.
const LONG_PRESS: f32 = 0.75;
/// ...but show nothing for this long first. A tap meant to start or pause the
/// timer is well under 200 ms, and flashing a reset countdown at someone who
/// just pressed *start* is alarming. The arc only appears once the press has
/// clearly outlived an ordinary tap.
const HOLD_GRACE: f32 = 0.22;
/// A press that travels further than [`crate::app::TOUCH_SLOP`] is a drag, not
/// a tap. Measured in points rather than as a fraction of the window, because a
/// finger is the same size whatever the window is doing.
/// How long a preset takes to wind the card up.
const WIND_SECS: f32 = 0.7;
/// Fraction of the hub radius within which `atan2` is too unstable to trust.
const ANGLE_DEAD_ZONE: f32 = 0.35;

/// An animated wind-up from a preset tap. Runs the value through the same
/// detent path a finger would, so the clicks whizz past exactly as if you had
/// spun it yourself.
struct Wind {
    from: f32,
    to: f32,
    t: f32,
    last_index: i64,
}

pub struct DialPage {
    scale: Scale,
    drag: Option<Dragger>,
    /// Snap index the last detent fired at, so each graduation clicks once.
    last_index: i64,
    press_at: Option<(Instant, Pos2)>,
    /// Consumed by the release handler when a long press already fired.
    press_handled: bool,
    wind: Option<Wind>,
    /// Decaying flare when the dial is pinned against 0 or the cap.
    clamp_flare: f32,
    /// Cleared once the card has been put on the pitch its reading calls for.
    /// Without this the first frames run at the default pitch and crossfade
    /// from it, so an immediate drag moves by the wrong amount.
    seeded: bool,
    /// 0..1 while the centre is held toward a reset. Drawn as a filling arc so
    /// the gesture announces itself instead of being a secret.
    hold: f32,
}

impl DialPage {
    pub fn new(max_minutes: u32) -> Self {
        Self {
            scale: Scale::new(max_minutes),
            drag: None,
            last_index: 0,
            press_at: None,
            press_handled: false,
            wind: None,
            clamp_flare: 0.0,
            seeded: false,
            hold: 0.0,
        }
    }

    /// Start the wind-up animation toward `secs` (used by the presets page).
    pub fn wind_to(&mut self, from: f32, secs: f32) {
        self.wind = Some(Wind {
            from,
            to: secs.clamp(0.0, self.scale.max_secs()),
            t: 0.0,
            last_index: (from / self.scale.level().minor_secs).round() as i64,
        });
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_winding(&self) -> bool {
        self.wind.is_some()
    }

    /// True when the dial wants continuous repaints.
    pub fn animating(&self) -> bool {
        self.wind.is_some()
            || self.scale.is_crossfading()
            || self.clamp_flare > 0.001
            || self.hold > 0.0
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &PageCtx) {
        let (dial_rect, side) = super::split(cx.m.rect);
        let m = Metrics::new(dial_rect);
        let snap = cx.snap;

        // Dialling uses its own ladder: a flat 1-minute pitch everywhere
        // timers actually live, coarsening only once the reading is long
        // enough that winding would otherwise dominate. Never the countdown's
        // fine levels, where setting 25 minutes would take 25 revolutions.
        let wanted = match snap.phase {
            Phase::Idle | Phase::Armed => {
                crate::scale::dial_level_for(snap.remaining, self.scale.level_index())
            }
            _ => crate::scale::level_for(snap.remaining.max(1.0)),
        };
        if self.seeded {
            match snap.phase {
                Phase::Idle | Phase::Armed => self.scale.set_level(wanted),
                _ => self.scale.set_reading(snap.remaining.max(1.0)),
            }
        } else {
            // First frame: start on the right pitch rather than sliding to it.
            self.seeded = true;
            self.scale.snap_to_level(wanted);
        }
        self.scale.advance(cx.dt);
        self.clamp_flare = (self.clamp_flare - cx.dt * 3.0).max(0.0);

        if cx.interactive {
            self.handle_input(ui, &m, cx);
        }
        self.advance_wind(cx);

        self.draw_card(cx, &m, snap.remaining);
        self.draw_progress(cx, &m);
        self.draw_readout(cx, &m);
        self.draw_hold(cx, &m);
        self.draw_index(cx, &m);

        if let Some(side) = side {
            self.draw_side_column(cx, side);
        }

        if snap.phase == Phase::Finished {
            paint::flash(cx.painter, &cx.m, cx.p, snap.since_finish);
        }
    }

    // ----- input -------------------------------------------------------

    /// Two widgets, deliberately: a click-sense hub and a drag-sense ring.
    ///
    /// egui resolves click and drag targets separately, so the hub can own
    /// taps while drags over the same pixels fall through to the carousel —
    /// which is what makes the page swipeable from the middle. Registering one
    /// `click_and_drag` widget over the whole dial claimed every drag before
    /// the carousel saw it, and swiping never worked on this page at all.
    fn handle_input(&mut self, ui: &mut egui::Ui, m: &Metrics, cx: &PageCtx) {
        let phase = cx.snap.phase;
        let (dial_rect, _) = super::split(cx.m.rect);

        // `latest_pos` is the *live* position. `pointer_interact_pos` latches
        // to where a press began and stays there for the whole drag, so using
        // it to track rotation froze the angle at the press point and the ring
        // never turned at all. Everything here wants the live position; only
        // egui's own click detection wants the latched one, and that is inside
        // `Response::clicked`.
        let hover = ui
            .ctx()
            .input(|i| i.pointer.latest_pos())
            .or_else(|| ui.ctx().pointer_interact_pos());
        let region = hover.map(|p| super::region_at(dial_rect, p));
        let can_dial = matches!(phase, Phase::Idle | Phase::Armed | Phase::Paused);

        // The hub is a click-sense widget, never a drag one. egui tracks click
        // and drag targets separately, so this claims taps for the dial while
        // leaving drags to the carousel underneath — which is what keeps the
        // page swipeable from the middle.
        //
        // It has to be a widget rather than raw pointer state: a quick tap can
        // deliver its press and release inside a single frame (at the 10 fps
        // idle rate, any tap under ~100 ms does), and only egui's own click
        // detection spans that. Reading `primary_down` directly missed the
        // press entirely and the start button stopped responding.
        let hub_rect = egui::Rect::from_center_size(m.center, Vec2::splat(m.r_hub * 2.0));
        let tap_rect = if phase == Phase::Finished {
            // A finished alarm is dismissed by a tap anywhere.
            m.rect
        } else {
            hub_rect
        };
        let tap = ui.interact(tap_rect, ui.id().with("dial-tap"), Sense::click());

        // Claim the drag only while the finger is on the ring, or while a spin
        // this page already owns is still in flight.
        let owns_ring = self.drag.is_some() || (can_dial && region == Some(super::Region::Ring));
        let response =
            owns_ring.then(|| ui.interact(m.rect, ui.id().with("dial-ring"), Sense::drag()));

        let down = tap.is_pointer_button_down_on()
            || response.as_ref().is_some_and(|r| r.dragged())
            || ui.ctx().input(|i| i.pointer.primary_down());
        let pointer = hover
            .or_else(|| response.as_ref().and_then(|r| r.interact_pointer_pos()))
            .or_else(|| tap.interact_pointer_pos());

        // --- tap: start, pause, resume, or dismiss ---
        // Taken from egui's click detection, so it is immune to the frame
        // timing that broke the raw-input version.
        if tap.clicked() && !self.press_handled {
            // Judged from where the finger *landed*, not where it left. egui's
            // tap rect is the square around the hub, so this is what keeps its
            // corners from counting — but a tap belongs to the button it came
            // down on, and a finger that rolls out over the boundary on the
            // way up has still tapped the hub. Using the live position let the
            // roll disown the press it had already committed to.
            let target = self.press_at.map(|(_, p)| p).or(pointer);
            let on_target = target
                .map(|p| {
                    phase == Phase::Finished || super::region_at(dial_rect, p) == super::Region::Hub
                })
                .unwrap_or(true);
            if on_target {
                cx.timer.toggle();
                cx.audio.play(Sound::ClickMajor);
            }
        }

        // --- press ---
        if let Some(pos) = pointer.filter(|_| down && self.press_at.is_none()) {
            self.press_at = Some((Instant::now(), pos));
            self.press_handled = false;

            // A *running* session never grabs the card — a palm brush must not
            // rewind a live countdown; pause first.
            if can_dial
                && self.wind.is_none()
                && super::region_at(dial_rect, pos) == super::Region::Ring
            {
                self.drag = Some(Dragger::new(angle_at(m.center, pos), cx.snap.remaining));
                self.last_index =
                    (cx.snap.remaining / self.scale.level().minor_secs).round() as i64;
            }
        }

        // --- long press on the hub resets ---
        // Only meaningful when there is something to clear; holding on an
        // empty dial should not pretend to be doing anything.
        self.hold = 0.0;
        if let Some((at, start)) = self.press_at {
            let still =
                pointer.map(|p| (p - start).length()).unwrap_or(0.0) < crate::app::TOUCH_SLOP;
            let on_hub = (start - m.center).length() <= m.r_hub;
            if !self.press_handled && on_hub && still && phase != Phase::Idle {
                // Normalised across the *visible* part of the hold, so the arc
                // starts empty when it appears rather than jumping to a third.
                let held = at.elapsed().as_secs_f32();
                self.hold = ((held - HOLD_GRACE) / (LONG_PRESS - HOLD_GRACE)).clamp(0.0, 1.0);
                if held >= LONG_PRESS {
                    cx.timer.reset();
                    cx.audio.play(Sound::ClickMajor);
                    self.drag = None;
                    self.press_handled = true;
                    self.hold = 0.0;
                }
            }
        }

        // --- rotate ---
        if down {
            if let (Some(drag), Some(pos)) = (self.drag.as_mut(), pointer) {
                // The angle is meaningless within a few pixels of the centre,
                // which a wandering spin can reach now that the ring keeps the
                // gesture all the way through the hub.
                let stable = (pos - m.center).length() > m.r_hub * ANGLE_DEAD_ZONE;
                drag.update(angle_at(m.center, pos), stable, &self.scale);
                if drag.clamped {
                    self.clamp_flare = 1.0;
                }
                let level = self.scale.level();
                let index = drag.snap_index(level);
                if index != self.last_index {
                    // One click per graduation, even if a fast flick crossed
                    // several between frames — a burst would just smear.
                    play_detent(cx, index, level);
                    self.last_index = index;
                }
                cx.timer.select(drag.snapped(level));
            }
        }

        // --- release ---
        // The tap itself is handled above by egui; this only tears down the
        // per-press state once the finger is off.
        if !down {
            self.drag = None;
            self.press_at = None;
            self.press_handled = false;
        }
    }

    fn advance_wind(&mut self, cx: &PageCtx) {
        let Some(w) = self.wind.as_mut() else {
            return;
        };
        w.t = (w.t + cx.dt / WIND_SECS).min(1.0);
        let value = w.from + (w.to - w.from) * paint::smoothstep(w.t);

        let level = self.scale.level();
        let index = (value / level.minor_secs).round() as i64;
        if index != w.last_index {
            w.last_index = index;
            play_detent(cx, index, level);
        }
        cx.timer.select(value);

        if w.t >= 1.0 {
            cx.timer.select(w.to);
            self.wind = None;
        }
    }

    // ----- drawing -----------------------------------------------------

    /// The rotating card. During a crossfade both density levels are drawn,
    /// weighted so one dissolves into the other.
    fn draw_card(&self, cx: &PageCtx, m: &Metrics, reading: f32) {
        let p = cx.p;
        let painter = cx.painter;

        // Inert base ring, so the card reads as a physical disc even where the
        // graduations have faded out.
        paint::ring(painter, m.center, m.r_card, m.hair, alpha(p.dim, 0.16));

        for (level, weight) in self.scale.layers() {
            if weight <= 0.002 {
                continue;
            }
            let stride = self.label_stride(cx, m, level, reading);

            for g in self.scale.graduations(level, reading) {
                let a = g.alpha * weight;
                if a <= 0.004 {
                    continue;
                }

                if g.is_major {
                    paint::graduation(
                        painter,
                        m,
                        g.angle,
                        m.r_card,
                        m.major_len,
                        m.hair * 1.7,
                        alpha(p.fg, a * 0.85),
                    );
                    if !m.terse {
                        let k = (g.value / level.major_secs()).round() as i64;
                        if k.rem_euclid(stride) == 0 {
                            let galley = paint::layout(
                                painter,
                                &level.label(g.value),
                                paint::med(m.label_size()),
                                p.fg,
                            );
                            paint::text_rotated(
                                painter,
                                m.at(g.angle, m.r_label),
                                galley,
                                // Upright exactly at the index, leaning away
                                // from it — the card is a disc, not a dial face.
                                g.angle - INDEX_ANGLE,
                                alpha(p.fg, a * 0.9),
                            );
                        }
                    }
                } else {
                    paint::graduation(
                        painter,
                        m,
                        g.angle,
                        m.r_card,
                        m.minor_len,
                        m.hair,
                        alpha(p.dim, a * 0.8),
                    );
                }
            }

            // What the numbers on the card mean. Without it "90" at the finest
            // density reads as 90 minutes rather than 90 seconds. It goes at
            // the bottom of the ring — the dead zone the fade window leaves
            // empty, which is exactly where an instrument prints its units.
            if !m.terse {
                let unit = paint::layout(
                    painter,
                    level.label_unit(),
                    paint::med(m.caption_size()),
                    p.dim,
                );
                paint::text_centered(
                    painter,
                    m.at(-INDEX_ANGLE, m.r_label),
                    unit,
                    alpha(p.dim, 0.75 * weight),
                );
            }
        }
    }

    /// Drop labels before they can collide: majors are 6-12 to a revolution,
    /// so this only ever bites on genuinely small windows.
    ///
    /// The sample is sized from the widest label actually in play, not a fixed
    /// two digits — a multi-hour range labels majors up to "240", which is half
    /// again as wide and would otherwise be measured as if it fit.
    fn label_stride(&self, cx: &PageCtx, m: &Metrics, level: Level, reading: f32) -> i64 {
        let pitch = level.major_secs() / self.scale.rev_secs() * TAU;
        let available = m.r_label * pitch;

        let widest = (reading + self.scale.rev_secs() * 0.42).max(level.major_secs());
        let sample_text = "8".repeat(level.label(widest).trim_start_matches('-').len().max(1));
        let sample = paint::layout(
            cx.painter,
            &sample_text,
            paint::med(m.label_size()),
            cx.p.fg,
        )
        .size()
        .x;
        if sample > available * 1.5 {
            4
        } else if sample > available * 0.75 {
            2
        } else {
            1
        }
    }

    /// Screen-fixed depletion arc for the whole session.
    fn draw_progress(&self, cx: &PageCtx, m: &Metrics) {
        let p = cx.p;
        let snap = cx.snap;
        paint::ring(
            cx.painter,
            m.center,
            m.r_progress,
            m.hair,
            alpha(p.dim, 0.22),
        );

        if snap.duration <= 0.0 || snap.phase == Phase::Idle {
            return;
        }
        let left = 1.0 - snap.progress();
        if left <= 0.0 {
            return;
        }
        // Paused has to be unmistakable at a glance, because it is also the
        // state in which the ring is live to the touch. Dropping the hue
        // entirely and killing the bloom reads instantly as "held" — a
        // half-shade of the running colour did not.
        let (colour, glow) = match snap.phase {
            Phase::Paused => (mix(p.accent2, p.dim, 0.9), 0.0),
            Phase::Finished => (p.alert, 0.5),
            Phase::Running => (p.accent2, 1.0),
            _ => (p.accent2, 0.35),
        };
        paint::glow_arc(
            cx.painter,
            m.center,
            m.r_progress,
            INDEX_ANGLE,
            INDEX_ANGLE + left * TAU,
            m.progress_w,
            colour,
            glow,
        );

        // While paused the dial is adjustable, so the index picks up the
        // accent to say the card will answer to a finger.
        if snap.phase == Phase::Paused {
            paint::ring(
                cx.painter,
                m.center,
                m.r_progress,
                m.hair,
                alpha(p.accent, 0.3),
            );
        }
    }

    fn draw_readout(&self, cx: &PageCtx, m: &Metrics) {
        let p = cx.p;
        let snap = cx.snap;
        let painter = cx.painter;

        let digits = paint::format_clock(snap.remaining);
        let colour = match snap.phase {
            Phase::Finished => p.alert,
            Phase::Paused => mix(p.fg, p.dim, 0.4),
            _ => p.fg,
        };
        let size = paint::size_to_fit(painter, &digits, m.digit_size(), m.digit_max_width());
        let galley = paint::layout(painter, &digits, paint::thin(size), colour);
        paint::text_centered(
            painter,
            Pos2::new(m.center.x, m.center.y - 0.015 * m.u),
            galley,
            colour,
        );

        if m.terse {
            return;
        }

        // Caption above: where this run lands on the wall clock. Armed and
        // paused get it too, recomputed each frame, so it answers "when would
        // I be free?" while you are still winding the card — which is when the
        // question is actually being asked. A projection is drawn fainter than
        // a running timer's committed deadline.
        if let Some(ends) = snap.wall_end() {
            let dt: chrono::DateTime<chrono::Local> = ends.into();
            let a = if snap.phase == Phase::Running {
                0.9
            } else {
                0.55
            };
            paint::letterspaced(
                painter,
                Pos2::new(m.center.x, m.center.y - 0.155 * m.u),
                &paint::format_ends(dt, chrono::Local::now()),
                paint::med(m.caption_size()),
                alpha(p.dim, a),
                m.caption_size() * 0.22,
                true,
            );
        }

        // Status below. While the centre is held, say what is about to happen
        // rather than what the timer currently is.
        let holding = self.hold > 0.0;
        // A repeating timer says which segment it is on, or the identical
        // FOCUS caption every cycle tells you nothing about where you are.
        let status = if holding {
            "RESET".to_string()
        } else if snap.repeating {
            match snap.rounds {
                Some(n) => format!("{} \u{00b7}{}/{}", snap.label(), snap.round, n),
                None => format!("{} \u{00b7}{}", snap.label(), snap.round),
            }
        } else {
            snap.label().to_string()
        };
        let status_colour = if holding {
            p.alert
        } else {
            match snap.phase {
                Phase::Finished => p.alert,
                Phase::Running => p.accent,
                _ => p.dim,
            }
        };
        paint::letterspaced(
            painter,
            Pos2::new(m.center.x, m.center.y + 0.135 * m.u),
            &status,
            paint::med(m.status_size()),
            status_colour,
            m.status_size() * 0.35,
            true,
        );
    }

    /// The reset gesture, made visible: an arc closing around the hub as you
    /// hold it. Without this the only way to discover a long press is to be
    /// told about it.
    fn draw_hold(&self, cx: &PageCtx, m: &Metrics) {
        if self.hold <= 0.0 {
            return;
        }
        // Drawn over the progress arc, thicker, so the session visibly winds
        // back to nothing as you hold.
        paint::glow_arc(
            cx.painter,
            m.center,
            m.r_hold,
            INDEX_ANGLE,
            INDEX_ANGLE + self.hold * TAU,
            m.progress_w * 1.8,
            cx.p.alert,
            0.5,
        );
    }

    fn draw_index(&self, cx: &PageCtx, m: &Metrics) {
        let p = cx.p;
        // Flares toward the alert colour when the dial is pinned at an end.
        let colour = mix(p.accent, p.alert, self.clamp_flare);
        let glow = if cx.snap.phase == Phase::Running {
            1.0
        } else {
            0.55
        };
        paint::index_marker(cx.painter, m, INDEX_ANGLE, colour, glow + self.clamp_flare);
    }

    /// The extra column a stretched window earns. Deliberately sparse — the
    /// dial is still the subject.
    fn draw_side_column(&self, cx: &PageCtx, rect: Rect) {
        let p = cx.p;
        let snap = cx.snap;
        let painter = cx.painter;
        let u = cx.m.u;
        let x = rect.center().x;

        let title_size = (0.075 * u).max(9.0);
        paint::letterspaced(
            painter,
            Pos2::new(x, rect.center().y - 0.12 * u),
            snap.label(),
            paint::med(title_size),
            if snap.phase == Phase::Running {
                p.accent
            } else {
                p.dim
            },
            title_size * 0.4,
            true,
        );

        let line = |dy: f32, text: &str| {
            paint::letterspaced(
                painter,
                Pos2::new(x, rect.center().y + dy * u),
                text,
                paint::med((0.05 * u).max(8.0)),
                alpha(p.dim, 0.95),
                (0.05 * u) * 0.2,
                true,
            );
        };

        if snap.duration > 0.0 {
            line(0.0, &format!("OF {}", paint::format_clock(snap.duration)));
            line(
                0.09,
                &format!("{}%", (snap.progress() * 100.0).round() as i64),
            );
        } else {
            line(0.0, "SPIN TO SET");
        }
    }
}

fn play_detent(cx: &PageCtx, index: i64, level: Level) {
    let major = index.rem_euclid(level.major_every as i64) == 0;
    cx.audio.play(if major {
        Sound::ClickMajor
    } else {
        Sound::ClickMinor
    });
}

/// Screen angle of `pos` about `center`, in egui's y-down convention.
fn angle_at(center: Pos2, pos: Pos2) -> f32 {
    let v: Vec2 = pos - center;
    v.y.atan2(v.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Audio;
    use crate::config::{Config, SoundConfig};
    use crate::timer::Timer;
    use egui::pos2;

    /// Drives the real page through a real `egui::Context`, headlessly.
    ///
    /// This exercises the actual interaction code — `ui.interact`, drag
    /// detection, the `Dragger` — rather than a reimplementation of it, which
    /// is the only way to catch wiring mistakes between egui and the dial.
    struct Harness {
        ctx: egui::Context,
        dial: DialPage,
        timer: Timer,
        audio: Audio,
        cfg: Config,
        rect: Rect,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            crate::paint::install_fonts(&ctx);
            crate::app::tune_for_touch(&ctx);
            Self {
                ctx,
                dial: DialPage::new(90),
                timer: Timer::new(Audio::silent(), SoundConfig::default(), 1.0),
                audio: Audio::silent(),
                cfg: Config::default(),
                rect: Rect::from_min_size(pos2(0.0, 0.0), Vec2::new(444.0, 450.0)),
            }
        }

        fn metrics(&self) -> Metrics {
            Metrics::new(self.rect)
        }

        /// A point on the card at `deg` clockwise from twelve o'clock.
        fn on_card(&self, deg: f32) -> Pos2 {
            let m = self.metrics();
            let a = deg.to_radians() + INDEX_ANGLE;
            m.at(a, m.r_card * 0.8)
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(self.rect),
                events,
                ..Default::default()
            };
            let snap = self.timer.snapshot();
            let rect = self.rect;

            // Same shape as the real app: a root Ui over the whole viewport,
            // which is what `eframe::App::ui` hands us.
            self.ctx.begin_pass(input);
            let mut ui = egui::Ui::new(
                self.ctx.clone(),
                egui::Id::new("test-root"),
                egui::UiBuilder::new().max_rect(rect),
            );
            let painter = ui.painter().clone();
            let cx = PageCtx {
                painter: &painter,
                m: Metrics::new(rect),
                p: &crate::theme::Palette::default(),
                timer: &self.timer,
                audio: &self.audio,
                cfg: &self.cfg,
                snap,
                dt: 1.0 / 60.0,
                interactive: true,
            };
            self.dial.ui(&mut ui, &cx);
            let _ = self.ctx.end_pass();
        }

        fn press(&mut self, pos: Pos2) {
            // Move first: egui needs to know where the pointer is before the
            // button goes down, exactly as a real backend would report it.
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }]);
        }

        fn move_to(&mut self, pos: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
        }

        fn release(&mut self, pos: Pos2) {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }]);
        }

        fn remaining(&self) -> f32 {
            self.timer.snapshot().remaining
        }

        /// Press and release in a *single* frame — what a real quick tap looks
        /// like when the app is idling at 10 fps.
        fn tap_one_frame(&mut self, pos: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]);
            self.frame(vec![]);
        }
    }

    #[test]
    fn dragging_clockwise_winds_the_timer_up() {
        let mut h = Harness::new();
        // Arm above the short band *before* the first frame, so the card seeds
        // on the 1-minute pitch and the whole sweep happens there.
        h.timer.select(600.0);
        h.frame(vec![]);
        let before = h.remaining();

        h.press(h.on_card(0.0));
        for deg in (5..=150).step_by(5) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(150.0));

        // 150 degrees at 60 min per revolution adds 25 minutes.
        let added = h.remaining() - before;
        assert!(
            (added - 1500.0).abs() < 61.0,
            "expected ~1500 s added by a 150 degree sweep, got {added}"
        );
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Armed);
    }

    #[test]
    fn dragging_anticlockwise_from_zero_stays_pinned() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.press(h.on_card(0.0));
        for deg in (5..=90).step_by(5) {
            let p = h.on_card(-(deg as f32));
            h.move_to(p);
        }
        h.release(h.on_card(-90.0));
        assert_eq!(h.remaining(), 0.0, "must not wind below zero");
    }

    #[test]
    fn the_reading_snaps_to_whole_graduations() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.press(h.on_card(0.0));
        // 47 degrees is not a whole number of anything.
        h.move_to(h.on_card(47.0));
        h.release(h.on_card(47.0));

        // The reading always lands *on a graduation*, never between two. Which
        // graduation depends on the pitch at the moment of the drag: a sweep
        // that crosses the two-minute boundary is snapped at the finer pitch on
        // the way through, so the invariant is the finest dialling granularity
        // rather than whatever level it happens to settle on.
        let got = h.remaining();
        assert!((got % 10.0).abs() < 1e-3, "{got} is not on a graduation");
        assert!(
            h.dial.scale.level().minor_secs <= 60.0,
            "dialling should never be coarser than a minute here"
        );
    }

    #[test]
    fn a_tap_delivered_in_one_frame_still_starts_the_timer() {
        // The regression: reading raw `primary_down` missed presses whose
        // release arrived in the same frame, which at the 10 fps idle rate is
        // any tap under ~100 ms — so the start button stopped responding.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        h.tap_one_frame(h.metrics().center);

        assert_eq!(
            h.timer.snapshot().phase,
            crate::timer::Phase::Running,
            "a single-frame tap on the hub must start the timer"
        );
    }

    #[test]
    fn a_tap_that_rolls_under_the_finger_still_starts_the_timer() {
        // A finger is not a mouse. It lands, spreads, and lets go somewhere
        // other than where it touched down — several millimetres on a bad tap.
        // egui's default tolerance is 6 points, and past it the pending click
        // is not merely downgraded but discarded (`interaction.rs` clears
        // `potential_click_id` the moment `could_any_button_be_click` goes
        // false), so the centre button just silently does nothing.
        for roll in [4.0_f32, 9.0, 16.0, 24.0] {
            let mut h = Harness::new();
            h.frame(vec![]);
            h.timer.select(1500.0);

            let c = h.metrics().center;
            let off = Vec2::new(roll * 0.8, roll * 0.6);
            h.press(c);
            h.move_to(c + off);
            h.release(c + off);
            h.frame(vec![]);

            assert_eq!(
                h.timer.snapshot().phase,
                crate::timer::Phase::Running,
                "a tap that rolled {roll} px must still start the timer"
            );
        }
    }

    #[test]
    fn a_tap_that_rolls_off_the_hub_edge_still_counts() {
        // Aim near the rim of the hub — where most people aim, because the
        // digits are there — and let the finger roll outward on the way up,
        // over the boundary into the ring. Judged from where it left, that is
        // not a tap on the button; judged from where it landed, it plainly is.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        let m = h.metrics();
        let start = m.center + Vec2::new(m.r_hub * 0.9, 0.0);
        let end = start + Vec2::new(crate::app::TOUCH_SLOP * 0.8, 0.0);
        assert_eq!(
            super::super::region_at(h.rect, end),
            super::super::Region::Ring,
            "the test is pointless unless the finger really left the hub"
        );

        h.press(start);
        h.move_to(end);
        h.release(end);
        h.frame(vec![]);

        assert_eq!(
            h.timer.snapshot().phase,
            crate::timer::Phase::Running,
            "a tap that landed on the hub must count as one"
        );
    }

    #[test]
    fn a_one_frame_tap_also_pauses_and_resumes() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);
        h.timer.start();

        h.tap_one_frame(h.metrics().center);
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Paused);

        h.tap_one_frame(h.metrics().center);
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
    }

    #[test]
    fn a_one_frame_tap_on_the_ring_does_not_start_anything() {
        // Only the hub is a button; the ring is for dialling.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        h.tap_one_frame(h.on_card(90.0));

        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Armed);
    }

    #[test]
    fn a_short_armed_value_dials_in_seconds_from_the_very_first_drag() {
        // `--hold 5s` used to open on the minute pitch and crossfade to the
        // finer one over 600 ms, so a drag in those first frames moved by
        // whole minutes and snapped a 5-second hold to 0 or 60.
        let mut h = Harness::new();
        h.timer.select(5.0);
        h.frame(vec![]);

        assert_eq!(
            h.dial.scale.level().minor_secs,
            10.0,
            "a five-second hold should open on the 10-second pitch"
        );
        assert!(!h.dial.scale.is_crossfading(), "and not animate into it");

        h.press(h.on_card(0.0));
        for deg in (2..=18).step_by(2) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(18.0));

        let got = h.remaining();
        assert!(
            got > 5.0 && got < 60.0,
            "a small nudge should move it by seconds, got {got}"
        );
        assert!((got % 10.0).abs() < 1e-3, "{got} is not on a graduation");
    }

    #[test]
    fn dragging_from_the_hub_does_not_spin_the_dial() {
        // The hub belongs to the carousel: this is the gesture that changes
        // page. Before the ring/hub split the dial claimed every drag over its
        // whole rect, so the page could never be swiped at all.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(600.0);
        let before = h.remaining();

        let centre = h.metrics().center;
        h.press(centre);
        for i in 1..=12 {
            h.move_to(Pos2::new(centre.x - i as f32 * 8.0, centre.y));
        }
        h.release(Pos2::new(centre.x - 96.0, centre.y));

        assert_eq!(
            h.remaining(),
            before,
            "a drag across the hub must not wind the timer"
        );
    }

    #[test]
    fn dragging_from_outside_the_card_does_not_spin_the_dial() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(600.0);
        let before = h.remaining();

        // A corner, outside the card entirely.
        let corner = h.rect.min + Vec2::splat(4.0);
        h.press(corner);
        for i in 1..=10 {
            h.move_to(corner + Vec2::new(i as f32 * 10.0, 0.0));
        }
        h.release(corner + Vec2::new(100.0, 0.0));

        assert_eq!(h.remaining(), before);
    }

    #[test]
    fn the_ring_still_spins_after_the_split() {
        // The other half of the same rule: the graduated band must keep
        // working exactly as before.
        let mut h = Harness::new();
        h.timer.select(600.0);
        h.frame(vec![]);
        let before = h.remaining();
        h.press(h.on_card(0.0));
        for deg in (5..=60).step_by(5) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(60.0));
        assert!(
            h.remaining() > before + 500.0,
            "got {} from {before}",
            h.remaining()
        );
    }

    #[test]
    fn a_paused_timer_can_be_adjusted_by_dragging() {
        // Pausing is how you reach the dial mid-session, so the ring has to be
        // live in exactly that state.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);
        h.timer.start();
        h.timer.pause();
        let before = h.remaining();

        h.press(h.on_card(0.0));
        for deg in (5..=60).step_by(5) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(60.0));

        let after = h.remaining();
        assert!(
            after > before + 60.0,
            "dragging a paused timer must add time: {before} -> {after}"
        );
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Paused);
    }

    #[test]
    fn tapping_the_hub_pauses_a_running_timer_then_resumes_it() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);
        h.timer.start();

        let centre = h.metrics().center;
        h.press(centre);
        h.release(centre);
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Paused);

        h.press(centre);
        h.release(centre);
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
    }

    #[test]
    fn holding_the_centre_resets_and_shows_progress_while_it_does() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);
        h.timer.start();

        let centre = h.metrics().center;
        h.press(centre);

        // Hold without moving. The arc should fill before anything happens.
        let start = std::time::Instant::now();
        let mut saw_partial = false;
        while start.elapsed().as_secs_f32() < LONG_PRESS + 0.25 {
            h.frame(vec![]);
            let hold = h.dial.hold;
            if hold > 0.05 && hold < 1.0 {
                saw_partial = true;
            }
            if h.timer.snapshot().phase == crate::timer::Phase::Idle {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(saw_partial, "the hold arc must fill visibly, not jump");
        assert_eq!(
            h.timer.snapshot().phase,
            crate::timer::Phase::Idle,
            "holding the centre must reset"
        );
        assert_eq!(h.remaining(), 0.0);
    }

    #[test]
    fn holding_an_empty_dial_shows_nothing() {
        // Nothing to clear, so the gesture must not pretend to be working.
        let mut h = Harness::new();
        h.frame(vec![]);
        let centre = h.metrics().center;
        h.press(centre);
        for _ in 0..10 {
            h.frame(vec![]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(h.dial.hold, 0.0);
    }

    #[test]
    fn a_quick_centre_tap_never_triggers_a_reset() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        let centre = h.metrics().center;
        h.press(centre);
        h.release(centre);

        // It should have started, not cleared.
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
        assert!(h.remaining() > 1400.0);
    }

    #[test]
    fn pressing_to_start_shows_no_reset_arc() {
        // The complaint: pressing the centre to *start* flashed a reset
        // countdown. Nothing should appear until the press has clearly
        // outlived an ordinary tap.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        let centre = h.metrics().center;
        h.press(centre);

        // Hold for a realistic tap — comfortably inside the grace window.
        let start = std::time::Instant::now();
        while start.elapsed().as_secs_f32() < HOLD_GRACE * 0.8 {
            h.frame(vec![]);
            assert_eq!(
                h.dial.hold,
                0.0,
                "reset arc appeared {} s into a start tap",
                start.elapsed().as_secs_f32()
            );
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        h.release(centre);
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
    }

    #[test]
    fn the_hold_arc_starts_empty_when_it_appears() {
        // Normalising across the visible window, rather than the whole hold,
        // is what stops the arc popping in already a third full.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);
        h.timer.start();

        let centre = h.metrics().center;
        h.press(centre);

        let start = std::time::Instant::now();
        let mut first_visible = None;
        while start.elapsed().as_secs_f32() < LONG_PRESS * 0.75 {
            h.frame(vec![]);
            if h.dial.hold > 0.0 && first_visible.is_none() {
                first_visible = Some(h.dial.hold);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let first = first_visible.expect("the arc must become visible during a long hold");
        assert!(
            first < 0.25,
            "the arc popped in at {first} instead of starting near empty"
        );
    }

    #[test]
    fn a_running_timer_ignores_the_ring() {
        // The palm-brush guard, exercised through the real event path.
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(600.0);
        h.timer.start();
        let before = h.remaining();

        h.press(h.on_card(0.0));
        for deg in (5..=120).step_by(5) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(120.0));

        let after = h.remaining();
        assert!(
            after <= before && after > before - 5.0,
            "a drag mid-session changed the countdown: {before} -> {after}"
        );
        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
    }

    #[test]
    fn winding_past_the_cap_pins_at_ninety_minutes() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.press(h.on_card(0.0));
        // Two and a bit revolutions: well past 90 minutes.
        for deg in (5..=800).step_by(5) {
            let p = h.on_card(deg as f32);
            h.move_to(p);
        }
        h.release(h.on_card(800.0));
        assert!(
            (h.remaining() - 5400.0).abs() < 1e-3,
            "got {}",
            h.remaining()
        );
    }

    #[test]
    fn tapping_the_hub_starts_an_armed_timer() {
        let mut h = Harness::new();
        h.frame(vec![]);
        h.timer.select(1500.0);

        let centre = h.metrics().center;
        h.press(centre);
        h.release(centre);

        assert_eq!(h.timer.snapshot().phase, crate::timer::Phase::Running);
    }

    #[test]
    fn angle_at_matches_the_screen_convention() {
        let c = pos2(100.0, 100.0);
        // Straight up is -pi/2 with y pointing down.
        assert!((angle_at(c, pos2(100.0, 50.0)) - INDEX_ANGLE).abs() < 1e-4);
        // Right is 0.
        assert!(angle_at(c, pos2(150.0, 100.0)).abs() < 1e-4);
        // Down is +pi/2 — increasing angle goes clockwise on screen.
        assert!((angle_at(c, pos2(100.0, 150.0)) - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn a_new_dial_is_not_animating() {
        let d = DialPage::new(90);
        assert!(!d.animating());
        assert!(!d.is_winding());
    }

    #[test]
    fn winding_targets_are_clamped_to_the_cap() {
        let mut d = DialPage::new(90);
        d.wind_to(0.0, 99_999.0);
        assert_eq!(d.wind.as_ref().unwrap().to, 5400.0);
        assert!(d.is_winding());
        assert!(d.animating(), "a wind-up must request repaints");
    }

    #[test]
    fn winding_from_a_preset_records_its_start_detent() {
        let mut d = DialPage::new(90);
        d.wind_to(300.0, 1500.0);
        let w = d.wind.as_ref().unwrap();
        // 300 s at 60 s minors is index 5; without this the first frame would
        // fire a spurious click.
        assert_eq!(w.last_index, 5);
        assert_eq!(w.from, 300.0);
    }
}
