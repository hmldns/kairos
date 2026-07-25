//! The compass card: a graduated scale that rotates under a fixed index.
//!
//! # Why angular pitch instead of "duration = one turn"
//!
//! Mapping the whole selected duration onto exactly 360° makes a full
//! revolution ambiguous — 0 and `span` land on the same angle and the card
//! cannot say which one you are looking at. So instead the card behaves like
//! real instrument tape: a **constant angular pitch per density level**. A
//! 90-minute dial is therefore 1.5 turns of the finger, and a running timer
//! keeps moving at a readable rate all the way down instead of crawling.
//!
//! Wrap-around is hidden by the fade window (see [`window_alpha`]): the far
//! side of the ring is empty, so the scale reads as tape running past a
//! window rather than a snake eating its tail.
//!
//! # Geometry conventions
//!
//! Screen angles are egui's: y points down, `0` is +x (right), and *increasing
//! θ moves clockwise on screen*. The index sits at [`INDEX_ANGLE`] (top).
//!
//! A graduation whose value is `g`, with the index reading `v`, is drawn at
//!
//! ```text
//! θ(g) = INDEX_ANGLE - (g - v) · 2π / rev_secs
//! ```
//!
//! so values *above* the reading lie counter-clockwise of the index. That is
//! what makes a clockwise drag increase the reading, exactly like a knob with
//! the scale printed on it.

use std::f32::consts::TAU;

/// Screen angle of the fixed index: straight up.
pub const INDEX_ANGLE: f32 = -std::f32::consts::FRAC_PI_2;

/// Graduations stay at full contrast within this angle of the index.
const FADE_FULL: f32 = 70.0 * (std::f32::consts::PI / 180.0);
/// ...and have completely dissolved by this one.
const FADE_ZERO: f32 = 150.0 * (std::f32::consts::PI / 180.0);

/// How long a density change takes to crossfade.
pub const CROSSFADE_SECS: f32 = 0.6;

/// One density step: how finely the tape is graduated and how fast it travels.
///
/// Every built-in level has exactly 60 minor graduations per revolution (6°
/// apiece), so only the *meaning* of a tick changes across a transition, never
/// its spacing. That is what keeps the crossfade calm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Seconds between minor graduations.
    pub minor_secs: f32,
    /// A major (longer, labelled) graduation every N minors.
    pub major_every: u32,
    /// Seconds represented by one full turn of the card.
    pub rev_secs: f32,
}

impl Level {
    pub fn major_secs(&self) -> f32 {
        self.minor_secs * self.major_every as f32
    }

    /// Text for a major graduation, in whatever unit keeps the number short.
    ///
    /// A multi-hour card labelled in minutes would read 60, 120, ... 900, which
    /// is both wide and hard to parse at a glance.
    pub fn label(&self, g: f32) -> String {
        let n = match self.major_secs() {
            m if m >= 86400.0 => g / 86400.0,
            m if m >= 3600.0 => g / 3600.0,
            m if m >= 60.0 => g / 60.0,
            _ => g,
        };
        format!("{}", n.round() as i64)
    }

    /// Unit the labels are in, printed in the dead zone at the bottom.
    pub fn label_unit(&self) -> &'static str {
        match self.major_secs() {
            m if m >= 86400.0 => "DAY",
            m if m >= 3600.0 => "HR",
            m if m >= 60.0 => "MIN",
            _ => "SEC",
        }
    }
}

/// Index of the finest level used while *dialling*. Below this the ladder is
/// countdown-only: a 1-second pitch would need 25 revolutions to set 25
/// minutes.
pub const DIAL_FINEST: usize = 4;

/// Below this reading the dial is allowed a finer pitch than [`DIAL_FINEST`].
///
/// A sub-two-minute timer wants adjusting in seconds — otherwise a five-second
/// hold sits on a card graduated in minutes and the first nudge snaps it to
/// zero or sixty. The band is short enough that the extra travel is negligible:
/// a fifth of a turn, against the two full turns a 1-second pitch would cost.
const DIAL_FINE_BELOW: f32 = 120.0;

/// Finest level dialling uses inside that band: 10-second graduations, one turn
/// per ten minutes.
const DIAL_FINEST_SHORT: usize = 6;

/// The density levels, coarsest first. See the module docs.
///
/// The top four exist for *range*: at a flat 1-minute pitch the dial turns once
/// an hour, so a 999-hour limit would be 999 turns of the finger. Coarsening as
/// the reading grows keeps the whole range within a handful of turns while
/// preserving 1-minute precision where timers actually live.
pub const LEVELS: [Level; 8] = [
    // > 5 days — 6 h minors, 1 day majors, one turn per fifteen days.
    Level {
        minor_secs: 21600.0,
        major_every: 4,
        rev_secs: 1_296_000.0,
    },
    // 24 h – 5 days — 1 h minors, 6 h majors, one turn per sixty hours.
    Level {
        minor_secs: 3600.0,
        major_every: 6,
        rev_secs: 216000.0,
    },
    // 6 – 24 h — 15 min minors, 1 h majors, one turn per fifteen hours.
    Level {
        minor_secs: 900.0,
        major_every: 4,
        rev_secs: 54000.0,
    },
    // 90 min – 6 h — 5 min minors, 1 h majors, one turn per five hours.
    Level {
        minor_secs: 300.0,
        major_every: 12,
        rev_secs: 18000.0,
    },
    // > 30 min — 1 min minors, 5 min majors, one turn per hour.
    Level {
        minor_secs: 60.0,
        major_every: 5,
        rev_secs: 3600.0,
    },
    // 10–30 min — 30 s minors, 5 min majors, one turn per half hour.
    Level {
        minor_secs: 30.0,
        major_every: 10,
        rev_secs: 1800.0,
    },
    // 2–10 min — 10 s minors, 1 min majors, one turn per ten minutes.
    Level {
        minor_secs: 10.0,
        major_every: 6,
        rev_secs: 600.0,
    },
    // < 2 min — 1 s minors, 10 s majors, one turn per minute.
    Level {
        minor_secs: 1.0,
        major_every: 10,
        rev_secs: 60.0,
    },
];

/// Upper bound of each level, in seconds. The finest level has none.
///
/// One ladder serves both the countdown and the dial. A fourteen-hour run left
/// on the 1-minute level labelled its majors 840, 845, 850 — minutes, three
/// digits, unreadable at a glance. The coarse levels label in hours instead.
const THRESHOLDS: [f32; 7] = [
    432_000.0, // 5 days
    86400.0,   // 24 h
    21600.0,   // 6 h
    5400.0,    // 90 min
    1800.0,    // 30 min
    600.0,     // 10 min
    120.0,     // 2 min
];

/// Stepping back *up* a level needs this much extra headroom, so a reading
/// hovering on a boundary cannot flap between two densities.
const HYSTERESIS: f32 = 1.12;

/// Which level a reading belongs in, ignoring hysteresis.
pub fn level_for(secs: f32) -> usize {
    THRESHOLDS
        .iter()
        .position(|t| secs > *t)
        .unwrap_or(THRESHOLDS.len())
}

/// Coarsening needs the reading to clear the threshold by this much, so a value
/// parked on a boundary cannot flap between two densities.
fn coarsen_allowed(secs: f32, want: usize) -> bool {
    secs > THRESHOLDS[want.min(THRESHOLDS.len() - 1)] * HYSTERESIS
}

/// Which level to dial at, given the reading and the level already in use.
///
/// The same ladder as the countdown, but floored so winding stays cheap: the
/// finest levels exist so the last minute reads in seconds, and dialling at a
/// 1-second pitch would need 25 revolutions to set 25 minutes. The floor drops
/// one notch below [`DIAL_FINE_BELOW`] so short timers can still be adjusted in
/// seconds. Hysteresis applies in *both* directions here, because winding goes
/// up and down across a boundary in a way a countdown never does.
pub fn dial_level_for(secs: f32, current: usize) -> usize {
    let floor = if secs <= DIAL_FINE_BELOW {
        DIAL_FINEST_SHORT
    } else {
        DIAL_FINEST
    };
    let want = level_for(secs).min(floor);
    let current = current.min(floor);
    if want == current {
        return current;
    }
    let settled = if want < current {
        coarsen_allowed(secs, want)
    } else {
        // Refining: it must fall decisively back below the boundary.
        secs < THRESHOLDS[current.min(THRESHOLDS.len() - 1)] / HYSTERESIS
    };
    if settled {
        want
    } else {
        current
    }
}

/// Contrast of a graduation given its angular distance from the index.
///
/// This is a function of *screen* angle, not card angle — the bright window is
/// nailed to the top of the display and the tape slides through it.
pub fn window_alpha(delta_from_index: f32) -> f32 {
    let a = delta_from_index.abs();
    if a <= FADE_FULL {
        1.0
    } else if a >= FADE_ZERO {
        0.0
    } else {
        let t = (a - FADE_FULL) / (FADE_ZERO - FADE_FULL);
        // smoothstep, so graduations dissolve rather than ramp out linearly
        let t = 1.0 - t;
        t * t * (3.0 - 2.0 * t)
    }
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One graduation to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Graduation {
    /// The value it represents, in seconds.
    pub value: f32,
    /// Where it sits on screen, in radians.
    pub angle: f32,
    pub is_major: bool,
    /// Contrast from the fade window, already applied.
    pub alpha: f32,
}

/// The rotating card's state: current density, and any crossfade in progress.
#[derive(Debug, Clone)]
pub struct Scale {
    level: usize,
    prev_level: usize,
    /// Crossfade progress, 1.0 when settled.
    t: f32,
    max_secs: f32,
}

impl Scale {
    pub fn new(max_minutes: u32) -> Self {
        Self {
            // Start at the 1-minute pitch, not index 0 — index 0 is the
            // coarsest level in the ladder (fifteen hours a turn), and opening
            // there would make the first drag frames wildly over-sensitive
            // while the crossfade settled.
            level: DIAL_FINEST,
            prev_level: DIAL_FINEST,
            t: 1.0,
            max_secs: max_minutes as f32 * 60.0,
        }
    }

    pub fn max_secs(&self) -> f32 {
        self.max_secs
    }

    pub fn level(&self) -> Level {
        LEVELS[self.level]
    }

    pub fn level_index(&self) -> usize {
        self.level
    }

    pub fn is_crossfading(&self) -> bool {
        self.t < 1.0
    }

    /// Pick the density for a reading, starting a crossfade if it changed.
    ///
    /// Moving to a *coarser* level (back up the scale) needs the reading to
    /// clear the threshold by [`HYSTERESIS`], so a value parked on a boundary
    /// does not oscillate.
    pub fn set_reading(&mut self, secs: f32) {
        let want = level_for(secs);
        let target = if want < self.level {
            // Coarser than we are now: demand headroom before allowing it.
            if coarsen_allowed(secs, want) {
                want
            } else {
                self.level
            }
        } else {
            want
        };
        self.set_level(target);
    }

    /// Move to a specific density, animating the change.
    ///
    /// Used while dialling, where the pitch must *not* adapt: a card that
    /// rescales under your finger changes how many minutes a degree is worth
    /// partway through the gesture — and the snap granularity with it, so the
    /// reading stops landing on whole minutes. The adaptive behaviour belongs
    /// to the countdown, once the duration is settled.
    pub fn set_level(&mut self, target: usize) {
        if target == self.level {
            return;
        }
        // Retarget mid-crossfade from wherever we visually are, so a fast
        // scrub through several levels never snaps.
        self.prev_level = if self.t < 1.0 {
            self.prev_level
        } else {
            self.level
        };
        self.level = target;
        self.t = 0.0;
    }

    /// Jump straight to a level with no crossfade.
    ///
    /// For seeding on the first frame: a card that opens at one pitch and
    /// animates to another spends that animation at the *wrong* pitch, and a
    /// drag in those first 600 ms moves by the wrong amount.
    pub fn snap_to_level(&mut self, target: usize) {
        self.level = target.min(LEVELS.len() - 1);
        self.prev_level = self.level;
        self.t = 1.0;
    }

    pub fn advance(&mut self, dt: f32) {
        if self.t < 1.0 {
            self.t = (self.t + dt / CROSSFADE_SECS).min(1.0);
        }
    }

    /// Seconds per revolution right now, interpolated during a crossfade.
    ///
    /// Interpolated *geometrically* (constant ratio per unit time) because the
    /// levels are an order-of-magnitude ladder — a linear blend from 3600 to
    /// 1800 would spend most of the transition near the top.
    pub fn rev_secs(&self) -> f32 {
        if self.t >= 1.0 || self.prev_level == self.level {
            return LEVELS[self.level].rev_secs;
        }
        let a = LEVELS[self.prev_level].rev_secs.ln();
        let b = LEVELS[self.level].rev_secs.ln();
        (a + (b - a) * ease_in_out(self.t)).exp()
    }

    /// The two levels to render and their opacities. During a crossfade both
    /// are drawn; when settled the outgoing one has zero weight.
    pub fn layers(&self) -> [(Level, f32); 2] {
        if self.t >= 1.0 || self.prev_level == self.level {
            [(LEVELS[self.level], 1.0), (LEVELS[self.level], 0.0)]
        } else {
            let f = ease_in_out(self.t);
            [(LEVELS[self.level], f), (LEVELS[self.prev_level], 1.0 - f)]
        }
    }

    /// Screen angle at which a graduation of value `g` appears.
    pub fn angle_of(&self, g: f32, reading: f32) -> f32 {
        INDEX_ANGLE - (g - reading) * TAU / self.rev_secs()
    }

    /// Change in reading produced by rotating the card through `d_theta`
    /// radians clockwise. Inverse of [`Scale::angle_of`].
    pub fn value_delta(&self, d_theta: f32) -> f32 {
        d_theta * self.rev_secs() / TAU
    }

    /// Graduations of `level` that fall inside the fade window, ready to draw.
    ///
    /// Values below zero or above the cap are omitted — the tape simply runs
    /// out, which is also what tells you visually that you have hit the end.
    pub fn graduations(&self, level: Level, reading: f32) -> Vec<Graduation> {
        let rev = self.rev_secs();
        // Half-width of the visible window, in seconds of tape.
        let span = rev * (FADE_ZERO / TAU);
        let lo = ((reading - span) / level.minor_secs).floor() as i64;
        let hi = ((reading + span) / level.minor_secs).ceil() as i64;

        let mut out = Vec::with_capacity((hi - lo + 1).max(0) as usize);
        for k in lo..=hi {
            let value = k as f32 * level.minor_secs;
            if value < 0.0 || value > self.max_secs {
                continue;
            }
            let angle = self.angle_of(value, reading);
            let a = window_alpha(angle - INDEX_ANGLE);
            if a <= 0.0 {
                continue;
            }
            out.push(Graduation {
                value,
                angle,
                is_major: k.rem_euclid(level.major_every as i64) == 0,
                alpha: a,
            });
        }
        out
    }
}

/// Accumulates finger rotation into a reading.
///
/// Keeps a continuous `raw` value and exposes a snapped one, so a slow drag
/// still moves smoothly while the committed reading always lands on a
/// graduation. Deltas are taken as shortest-path angle differences, which is
/// what makes crossing 12 o'clock and multi-turn winding work without a jump.
#[derive(Debug, Clone)]
pub struct Dragger {
    last_angle: f32,
    raw: f32,
    /// Set while the drag is pinned against 0 or the cap.
    pub clamped: bool,
}

impl Dragger {
    pub fn new(start_angle: f32, value: f32) -> Self {
        Self {
            last_angle: start_angle,
            raw: value,
            clamped: false,
        }
    }

    /// Feed the pointer's current angle; returns the new continuous reading.
    ///
    /// `stable` says whether the angle is meaningful. Close to the centre it is
    /// not: `atan2` swings wildly there, so a finger that strays near the
    /// middle mid-spin would otherwise inject a huge bogus rotation. When it is
    /// false the dragger re-anchors to the current angle without moving the
    /// reading, so coming back out resumes cleanly from wherever the finger is.
    pub fn update(&mut self, angle: f32, stable: bool, scale: &Scale) -> f32 {
        let d = if stable {
            wrap_pi(angle - self.last_angle)
        } else {
            0.0
        };
        self.last_angle = angle;
        let next = self.raw + scale.value_delta(d);
        let clamped = next.clamp(0.0, scale.max_secs());
        self.clamped = clamped != next;
        self.raw = clamped;
        self.raw
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn raw(&self) -> f32 {
        self.raw
    }

    /// The reading snapped to the nearest minor graduation.
    pub fn snapped(&self, level: Level) -> f32 {
        (self.raw / level.minor_secs).round() * level.minor_secs
    }

    /// Index of the snapped graduation, used to detect detent crossings.
    pub fn snap_index(&self, level: Level) -> i64 {
        (self.raw / level.minor_secs).round() as i64
    }
}

/// Shortest signed difference between two angles, in `(-π, π]`.
pub fn wrap_pi(a: f32) -> f32 {
    let mut x = a % TAU;
    if x > std::f32::consts::PI {
        x -= TAU;
    } else if x <= -std::f32::consts::PI {
        x += TAU;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-3;

    fn settled(level: usize) -> Scale {
        let mut s = Scale::new(90);
        s.level = level;
        s.prev_level = level;
        s.t = 1.0;
        s
    }

    #[test]
    fn every_level_has_sixty_minors_per_revolution() {
        // The whole crossfade design rests on this: tick *spacing* never
        // changes across a transition, only what a tick means.
        for l in LEVELS {
            let minors = l.rev_secs / l.minor_secs;
            assert!(
                (minors - 60.0).abs() < EPS,
                "{l:?} has {minors} minors per revolution, expected 60"
            );
        }
    }

    #[test]
    fn levels_are_ordered_and_strictly_finer() {
        for w in LEVELS.windows(2) {
            assert!(w[1].minor_secs < w[0].minor_secs);
            assert!(w[1].rev_secs < w[0].rev_secs);
        }
    }

    #[test]
    fn level_selection_at_threshold_boundaries() {
        assert_eq!(level_for(3600.0), DIAL_FINEST);
        assert_eq!(level_for(1801.0), DIAL_FINEST);
        // A boundary belongs to the finer level.
        assert_eq!(level_for(1800.0), DIAL_FINEST + 1);
        assert_eq!(level_for(601.0), DIAL_FINEST + 1);
        assert_eq!(level_for(600.0), DIAL_FINEST + 2);
        assert_eq!(level_for(121.0), DIAL_FINEST + 2);
        assert_eq!(level_for(120.0), DIAL_FINEST + 3);
        assert_eq!(level_for(0.0), DIAL_FINEST + 3);
        // The coarse end, which a multi-hour run reaches.
        assert_eq!(level_for(200.0 * 3600.0), 0);
        assert_eq!(level_for(40.0 * 3600.0), 1);
        assert_eq!(level_for(7.0 * 3600.0), 2);
        assert_eq!(level_for(3.0 * 3600.0), 3);
    }

    #[test]
    fn reading_at_index_is_always_straight_up() {
        for l in 0..LEVELS.len() {
            let s = settled(l);
            for reading in [0.0, 37.0, 600.0, 1234.5, 5400.0] {
                assert!((s.angle_of(reading, reading) - INDEX_ANGLE).abs() < EPS);
            }
        }
    }

    #[test]
    fn higher_values_sit_counter_clockwise_of_the_index() {
        // This is the property that makes a clockwise drag increase the
        // reading. If it ever flips, the dial feels backwards.
        let s = settled(DIAL_FINEST);
        let reading = 600.0;
        let above = s.angle_of(reading + 300.0, reading);
        assert!(
            above < INDEX_ANGLE,
            "value above the reading should be at a smaller (counter-clockwise) angle"
        );
    }

    #[test]
    fn angle_and_value_delta_are_inverses() {
        for (l, level) in LEVELS.iter().enumerate() {
            let s = settled(l);
            let reading = level.rev_secs * 0.3;
            for offset in [-90.0, -1.0, 0.0, 1.0, 90.0, 300.0] {
                let g = reading + offset;
                let theta = s.angle_of(g, reading);
                // Rotating the card by this much brings g to the index.
                let d_theta = INDEX_ANGLE - theta;
                let recovered = reading + s.value_delta(d_theta);
                assert!(
                    (recovered - g).abs() < EPS,
                    "level {l}: {g} -> {theta} -> {recovered}"
                );
            }
        }
    }

    #[test]
    fn wrap_pi_covers_the_seam() {
        assert!((wrap_pi(0.0) - 0.0).abs() < EPS);
        assert!((wrap_pi(TAU) - 0.0).abs() < EPS);
        assert!((wrap_pi(std::f32::consts::PI + 0.1) - (-std::f32::consts::PI + 0.1)).abs() < EPS);
        assert!((wrap_pi(-std::f32::consts::PI - 0.1) - (std::f32::consts::PI - 0.1)).abs() < EPS);
        for x in [-10.0f32, -3.0, -0.5, 0.5, 3.0, 10.0] {
            let w = wrap_pi(x);
            assert!(w > -std::f32::consts::PI - EPS && w <= std::f32::consts::PI + EPS);
        }
    }

    #[test]
    fn clockwise_drag_increases_the_reading() {
        let s = settled(DIAL_FINEST);
        let mut d = Dragger::new(INDEX_ANGLE, 0.0);
        // A small clockwise step: angle increases in egui's y-down space.
        let v = d.update(INDEX_ANGLE + 0.2, true, &s);
        assert!(v > 0.0, "clockwise drag must wind the timer up, got {v}");
    }

    #[test]
    fn multi_turn_winding_accumulates_past_a_full_revolution() {
        let s = settled(DIAL_FINEST); // one turn = 3600 s
        let mut d = Dragger::new(0.0, 0.0);
        // Three-quarters of a turn in twelve steps, crossing the ±π seam.
        let step = TAU / 16.0;
        for i in 1..=12 {
            d.update(step * i as f32, true, &s);
        }
        let expected = 3600.0 * 12.0 / 16.0;
        assert!(
            (d.raw() - expected).abs() < 1.0,
            "expected ~{expected}, got {}",
            d.raw()
        );
    }

    #[test]
    fn winding_clamps_at_the_cap_and_reports_it() {
        let s = settled(DIAL_FINEST);
        let mut d = Dragger::new(0.0, 0.0);
        // Two full turns' worth = 7200 s, well past the 90 min cap.
        let step = TAU / 8.0;
        for i in 1..=16 {
            d.update(step * i as f32, true, &s);
        }
        assert!((d.raw() - 5400.0).abs() < EPS, "should pin at the cap");
        assert!(
            d.clamped,
            "hitting the cap must be reported so the UI can flare"
        );
    }

    #[test]
    fn winding_clamps_at_zero() {
        let s = settled(DIAL_FINEST);
        let mut d = Dragger::new(0.0, 60.0);
        for i in 1..=8 {
            d.update(-(TAU / 8.0) * i as f32, true, &s);
        }
        assert!(d.raw() >= 0.0);
        assert!(d.clamped);
    }

    #[test]
    fn an_unstable_angle_does_not_move_the_reading() {
        // Passing near the centre swings atan2 arbitrarily. Those frames must
        // contribute nothing rather than injecting a huge bogus rotation.
        let s = settled(DIAL_FINEST);
        let mut d = Dragger::new(0.0, 1800.0);
        for wild in [3.0f32, -2.5, 1.7, -0.4, 2.9] {
            d.update(wild, false, &s);
        }
        assert_eq!(d.raw(), 1800.0, "unstable frames must not wind the dial");
    }

    #[test]
    fn the_dial_resumes_cleanly_after_an_unstable_excursion() {
        // Re-anchoring matters: without it, the first stable frame after the
        // excursion would apply the whole accumulated angle difference at once.
        let s = settled(DIAL_FINEST);
        let mut d = Dragger::new(0.0, 1800.0);
        d.update(3.0, false, &s); // wandered near the centre
        let step = TAU / 72.0; // 5 degrees, from wherever it re-anchored
        d.update(3.0 + step, true, &s);
        let moved = d.raw() - 1800.0;
        let expected = 3600.0 / 72.0; // 5 degrees of a 60-minute revolution
        assert!(
            (moved - expected).abs() < 1.0,
            "expected ~{expected} s, got {moved}"
        );
    }

    #[test]
    fn snapping_lands_on_graduations_and_indexes_them() {
        let s = settled(DIAL_FINEST); // 60 s minors
        let mut d = Dragger::new(0.0, 0.0);
        d.update(TAU * 130.0 / 3600.0, true, &s); // ~130 s of tape
        assert!((d.snapped(s.level()) - 120.0).abs() < EPS);
        assert_eq!(d.snap_index(s.level()), 2);
    }

    #[test]
    fn hysteresis_stops_flapping_on_a_boundary() {
        let mut s = Scale::new(90);
        s.set_reading(1000.0); // level 1
        assert_eq!(s.level_index(), DIAL_FINEST + 1);
        // Nudging just over 1800 must NOT jump straight back a level...
        s.set_reading(1805.0);
        assert_eq!(
            s.level_index(),
            DIAL_FINEST + 1,
            "needs headroom before coarsening"
        );
        // ...but a decisive move does.
        s.set_reading(1800.0 * HYSTERESIS + 10.0);
        assert_eq!(s.level_index(), DIAL_FINEST);
    }

    #[test]
    fn descending_switches_immediately_without_hysteresis() {
        // Time only runs one way during a countdown; making the finer level
        // wait would leave the card under-graduated exactly when it matters.
        let mut s = Scale::new(90);
        s.set_reading(3600.0);
        assert_eq!(s.level_index(), DIAL_FINEST);
        s.set_reading(1799.0);
        assert_eq!(s.level_index(), DIAL_FINEST + 1);
        s.set_reading(599.0);
        assert_eq!(s.level_index(), DIAL_FINEST + 2);
        s.set_reading(119.0);
        assert_eq!(s.level_index(), DIAL_FINEST + 3);
    }

    #[test]
    fn dialling_holds_one_minute_precision_where_timers_actually_live() {
        // Everything from two minutes to 90 stays at the 1-minute pitch,
        // whatever the configured limit — raising the cap must not coarsen
        // ordinary use. (Below two minutes it deliberately goes finer; see
        // `a_short_timer_can_be_adjusted_in_seconds`.)
        for secs in [121.0, 1500.0, 3600.0, 5400.0] {
            assert_eq!(
                dial_level_for(secs, DIAL_FINEST),
                DIAL_FINEST,
                "{secs}s should dial at 1-minute graduations"
            );
        }
    }

    #[test]
    fn dialling_coarsens_so_a_long_range_stays_windable() {
        // At a flat 1-minute pitch the dial turns once an hour, so 999 h would
        // be 999 turns of the finger. Each step up the ladder cuts that.
        assert_eq!(dial_level_for(3.0 * 3600.0, DIAL_FINEST), DIAL_FINEST - 1);
        assert_eq!(
            dial_level_for(12.0 * 3600.0, DIAL_FINEST - 1),
            DIAL_FINEST - 2
        );
        assert_eq!(
            dial_level_for(40.0 * 3600.0, DIAL_FINEST - 2),
            DIAL_FINEST - 3
        );
        // A reading deep in a coarser band jumps straight there rather than
        // stepping down one level at a time.
        assert_eq!(dial_level_for(200.0 * 3600.0, DIAL_FINEST), 0);

        // Winding the whole range must stay in single-figure turns. Integrated
        // rather than summed per band: the band *above* a threshold takes that
        // threshold's level, which is easy to get backwards by hand.
        let full = 999.0 * 3600.0;
        let step = 60.0;
        let mut turns = 0.0;
        let mut secs = 0.0;
        while secs < full {
            turns += step / LEVELS[level_for(secs).min(DIAL_FINEST)].rev_secs;
            secs += step;
        }
        assert!(turns < 9.0, "999 h takes {turns} turns of the finger");
        assert!(turns > 3.0, "and should not be so coarse it is imprecise");

        // ...while the first 90 minutes stay at a flat one turn per hour.
        assert!(
            (5400.0 / LEVELS[DIAL_FINEST].rev_secs - 1.5).abs() < 1e-3,
            "90 min should still be 1.5 turns"
        );
    }

    #[test]
    fn the_dial_never_reaches_the_one_second_pitch() {
        // That level exists so the *countdown's* last minute reads in seconds.
        // Dialling at it would cost two full turns just to cross two minutes.
        for secs in [0.0, 1.0, 30.0, 119.0, 600.0, 5400.0] {
            assert!(
                dial_level_for(secs, DIAL_FINEST) <= DIAL_FINEST_SHORT,
                "dialling reached the 1-second pitch at {secs}s"
            );
        }
    }

    #[test]
    fn snapping_to_a_level_skips_the_crossfade() {
        let mut s = Scale::new(90);
        s.snap_to_level(DIAL_FINEST_SHORT);
        assert!(!s.is_crossfading(), "seeding must not animate");
        assert_eq!(s.rev_secs(), LEVELS[DIAL_FINEST_SHORT].rev_secs);
        // Out-of-range indices clamp rather than panicking.
        s.snap_to_level(999);
        assert_eq!(s.level_index(), LEVELS.len() - 1);
    }

    #[test]
    fn a_short_timer_can_be_adjusted_in_seconds() {
        // The bug: `--hold 5s` armed at five seconds but the card was
        // graduated in minutes, so the first nudge snapped it to 0 or 60.
        // A paused countdown at the same reading dialled in seconds, which
        // made the two states behave differently for no reason.
        for secs in [0.0, 5.0, 45.0, 119.0] {
            let level = dial_level_for(secs, DIAL_FINEST);
            assert_eq!(
                level, DIAL_FINEST_SHORT,
                "{secs}s should dial in seconds, got {:?}",
                LEVELS[level]
            );
            assert_eq!(LEVELS[level].minor_secs, 10.0);
        }
    }

    #[test]
    fn the_finer_short_band_costs_almost_no_winding() {
        // The reason it is the 10-second level and not the 1-second one.
        let cheap = DIAL_FINE_BELOW / LEVELS[DIAL_FINEST_SHORT].rev_secs;
        let dear = DIAL_FINE_BELOW / LEVELS[LEVELS.len() - 1].rev_secs;
        assert!(cheap < 0.25, "crossing two minutes costs {cheap} turns");
        assert!(dear > 1.5, "at a 1-second pitch it would cost {dear}");
    }

    #[test]
    fn the_dialling_ladder_does_not_flap_on_a_boundary() {
        // Winding back and forth across 90 minutes must not thrash the pitch.
        let mut level = DIAL_FINEST;
        for secs in [5400.0, 5410.0, 5390.0, 5405.0, 5395.0] {
            level = dial_level_for(secs, level);
            assert_eq!(level, DIAL_FINEST, "flapped at {secs}s");
        }
        // A decisive move still coarsens, by exactly one step.
        assert_eq!(
            dial_level_for(5400.0 * HYSTERESIS + 60.0, level),
            DIAL_FINEST - 1
        );
    }

    #[test]
    fn every_dialling_level_labels_in_a_short_unit() {
        // "900 MIN" is neither short nor readable; the coarse levels count hours.
        assert_eq!(LEVELS[0].label_unit(), "DAY");
        assert_eq!(LEVELS[0].label(15.0 * 86400.0), "15");
        assert_eq!(LEVELS[1].label_unit(), "HR");
        assert_eq!(LEVELS[1].label(60.0 * 3600.0), "60");
        assert_eq!(LEVELS[2].label_unit(), "HR");
        assert_eq!(LEVELS[3].label_unit(), "HR");
        assert_eq!(LEVELS[DIAL_FINEST].label_unit(), "MIN");
    }

    #[test]
    fn a_pinned_level_gives_uniform_sensitivity_across_the_whole_dial_range() {
        // The dialling bug: with adaptive rescaling active while setting the
        // duration, a drag starting at 0 began at the finest density (60 s per
        // revolution) and coarsened as the value grew, so a degree was worth a
        // different number of minutes depending on where you already were.
        let mut s = Scale::new(90);
        s.set_level(DIAL_FINEST);
        s.advance(1.0);

        let mut d = Dragger::new(0.0, 0.0);
        let step = TAU / 72.0; // 5 degrees
        let mut last = 0.0;
        let mut deltas = Vec::new();
        for i in 1..=24 {
            // Feed the reading back in the way the page does; a pinned level
            // must ignore it completely.
            s.set_level(DIAL_FINEST);
            s.advance(1.0 / 60.0);
            let v = d.update(step * i as f32, true, &s);
            deltas.push(v - last);
            last = v;
        }
        let first = deltas[0];
        for (i, dv) in deltas.iter().enumerate() {
            assert!(
                (dv - first).abs() < 0.5,
                "step {i} moved {dv} s but the first moved {first} s"
            );
        }
        // 120 degrees at one revolution per hour is 20 minutes.
        assert!((last - 1200.0).abs() < 1.0, "got {last}");
    }

    #[test]
    fn ninety_minutes_is_exactly_one_and_a_half_turns() {
        // The claim the README makes about the dial.
        let mut s = Scale::new(90);
        s.set_level(DIAL_FINEST);
        s.advance(1.0);
        let mut d = Dragger::new(0.0, 0.0);
        // In 5-degree steps, the way a finger actually moves. Steps larger
        // than pi are folded by `wrap_pi` — as they must be, or a fast flick
        // would reverse direction.
        let step = TAU / 72.0;
        for i in 1..=108 {
            d.update(step * i as f32, true, &s);
        }
        assert!((d.raw() - 5400.0).abs() < 1.0, "got {}", d.raw());
    }

    #[test]
    fn set_level_still_animates_the_change() {
        // Starting the countdown must produce the same visible rescale as an
        // adaptive threshold crossing, not a snap.
        let mut s = Scale::new(90);
        s.set_level(DIAL_FINEST);
        s.advance(1.0);
        assert!(!s.is_crossfading());
        s.set_level(DIAL_FINEST + 2);
        assert!(s.is_crossfading());
        assert!(
            (s.rev_secs() - 3600.0).abs() < 1.0,
            "starts at the old pitch"
        );
        s.advance(CROSSFADE_SECS);
        assert!((s.rev_secs() - 600.0).abs() < EPS);
    }

    #[test]
    fn crossfade_runs_for_its_full_duration_then_settles() {
        let mut s = Scale::new(90);
        s.set_reading(3600.0);
        s.advance(1.0);
        assert!(!s.is_crossfading());

        s.set_reading(1000.0);
        assert!(s.is_crossfading());
        assert!(
            (s.rev_secs() - 3600.0).abs() < 1.0,
            "starts at the old pitch"
        );

        s.advance(CROSSFADE_SECS / 2.0);
        let mid = s.rev_secs();
        assert!(mid < 3600.0 && mid > 1800.0, "midway pitch was {mid}");

        s.advance(CROSSFADE_SECS);
        assert!(!s.is_crossfading());
        assert!((s.rev_secs() - 1800.0).abs() < EPS);
    }

    #[test]
    fn crossfade_layer_weights_sum_to_one() {
        let mut s = Scale::new(90);
        s.set_reading(3600.0);
        s.advance(1.0);
        s.set_reading(1000.0);
        for _ in 0..8 {
            let [(_, a), (_, b)] = s.layers();
            assert!((a + b - 1.0).abs() < EPS, "weights {a} + {b}");
            s.advance(CROSSFADE_SECS / 8.0);
        }
    }

    #[test]
    fn settled_scale_draws_only_one_layer() {
        let s = settled(DIAL_FINEST + 2);
        let [(_, a), (_, b)] = s.layers();
        assert!((a - 1.0).abs() < EPS);
        assert!(b.abs() < EPS);
    }

    #[test]
    fn fade_window_is_bright_at_the_index_and_dark_behind() {
        assert!((window_alpha(0.0) - 1.0).abs() < EPS);
        assert!((window_alpha(FADE_FULL) - 1.0).abs() < EPS);
        assert!(window_alpha(FADE_ZERO) <= EPS);
        assert!(window_alpha(std::f32::consts::PI) <= EPS);
        // Symmetric, and monotonically decreasing across the ramp.
        assert!((window_alpha(2.0) - window_alpha(-2.0)).abs() < EPS);
        let mid = window_alpha((FADE_FULL + FADE_ZERO) / 2.0);
        assert!(mid > 0.0 && mid < 1.0, "ramp midpoint was {mid}");
    }

    #[test]
    fn graduations_stay_inside_the_visible_window() {
        let s = settled(DIAL_FINEST);
        let gs = s.graduations(s.level(), 1800.0);
        assert!(!gs.is_empty());
        for g in &gs {
            assert!(g.alpha > 0.0);
            assert!(
                wrap_pi(g.angle - INDEX_ANGLE).abs() <= FADE_ZERO + EPS,
                "graduation at {} is outside the window",
                g.value
            );
        }
    }

    #[test]
    fn graduations_never_run_past_the_ends_of_the_tape() {
        let s = settled(DIAL_FINEST);
        for reading in [0.0, 30.0, 5370.0, 5400.0] {
            for g in s.graduations(s.level(), reading) {
                assert!(g.value >= 0.0, "negative time on the card: {}", g.value);
                assert!(g.value <= s.max_secs(), "past the cap: {}", g.value);
            }
        }
    }

    #[test]
    fn majors_appear_at_the_expected_cadence() {
        let s = settled(DIAL_FINEST); // majors every 5 minors = every 5 min
        let gs = s.graduations(s.level(), 1800.0);
        let majors: Vec<f32> = gs.iter().filter(|g| g.is_major).map(|g| g.value).collect();
        assert!(!majors.is_empty());
        for m in majors {
            assert!(
                (m % 300.0).abs() < EPS,
                "{m} is not a multiple of the major interval"
            );
        }
    }

    #[test]
    fn labels_use_the_right_unit_per_level() {
        assert_eq!(LEVELS[DIAL_FINEST].label(300.0), "5");
        assert_eq!(LEVELS[DIAL_FINEST].label_unit(), "MIN");
        assert_eq!(LEVELS[DIAL_FINEST + 2].label(120.0), "2");
        assert_eq!(LEVELS[DIAL_FINEST + 2].label_unit(), "MIN");
        assert_eq!(LEVELS[DIAL_FINEST + 3].label(30.0), "30");
        assert_eq!(LEVELS[DIAL_FINEST + 3].label_unit(), "SEC");
    }

    #[test]
    fn the_tape_runs_out_at_both_ends() {
        // The countdown must never invent time past either end.
        let s = settled(DIAL_FINEST + 3);
        for g in s.graduations(s.level(), 2.0) {
            assert!(g.value >= 0.0);
        }
        let near_cap = s.graduations(s.level(), s.max_secs());
        for g in near_cap {
            assert!(g.value <= s.max_secs());
        }
    }
}
