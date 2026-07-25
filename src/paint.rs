//! Shared drawing primitives, and the one rule that makes the UI responsive.
//!
//! Nothing here takes an absolute pixel size. Every radius, stroke width and
//! font size is a fraction of `u = min(width, height)` (see [`Metrics`]), so
//! the same code renders correctly from a ~260 px window up to the full
//! 1600×450 strip.

use std::sync::Arc;

use egui::{
    epaint::{PathShape, TextShape},
    Align2, Color32, FontFamily, FontId, Galley, Painter, Pos2, Rect, Shape, Stroke, Vec2,
};

use crate::theme::{alpha, Palette};

pub const F_THIN: &str = "kairos-thin";
pub const F_MED: &str = "kairos-med";

pub fn thin(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(F_THIN.into()))
}

pub fn med(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(F_MED.into()))
}

/// Install the embedded faces. Both are OFL JetBrains Mono, shipped in the
/// binary so kairos does not depend on fontconfig finding them.
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions};

    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        F_THIN.to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../assets/JetBrainsMono-Thin.ttf"
        ))),
    );
    fonts.font_data.insert(
        F_MED.to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../assets/JetBrainsMono-Medium.ttf"
        ))),
    );
    fonts
        .families
        .insert(FontFamily::Name(F_THIN.into()), vec![F_THIN.to_owned()]);
    fonts
        .families
        .insert(FontFamily::Name(F_MED.into()), vec![F_MED.to_owned()]);
    // Keep the default stacks as fallback so nothing renders as tofu.
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.insert(0, F_MED.to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

/// Two-column above this aspect ratio, single centred stack below.
///
/// The 10 cm target window is 444×450 — ratio 0.99 — so it takes the stacked
/// branch, and only a deliberately stretched window goes wide.
pub const WIDE_ASPECT: f32 = 1.25;

/// Secondary text is dropped below this width; the dial itself stays usable.
pub const TERSE_BELOW: f32 = 260.0;

/// Everything the pages need to lay themselves out, derived from one number.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub rect: Rect,
    pub center: Pos2,
    /// The unit every other measurement is a fraction of.
    pub u: f32,
    /// Outer edge of the graduated card.
    pub r_card: f32,
    pub minor_len: f32,
    pub major_len: f32,
    pub r_label: f32,
    pub r_progress: f32,
    pub progress_w: f32,
    /// Radius of the hold-to-reset arc.
    ///
    /// It rides on the progress arc rather than getting a ring of its own.
    /// Around the hub it cut through the digits, which reach nearly
    /// `digit_max_width / 2`; pushed outward it clipped the graduation labels,
    /// whose glyphs extend inward from `r_label`. The clear bands either side
    /// are only a few pixels wide. Drawing it over the progress ring sidesteps
    /// the problem entirely, and reads well: the session visibly winds back to
    /// nothing as you hold.
    pub r_hold: f32,
    pub hair: f32,
    /// Radius of the centre tap target.
    pub r_hub: f32,
    pub terse: bool,
}

impl Metrics {
    pub fn new(rect: Rect) -> Self {
        let u = rect.width().min(rect.height());
        Self {
            rect,
            center: rect.center(),
            u,
            r_card: 0.46 * u,
            minor_len: 0.035 * u,
            major_len: 0.075 * u,
            r_label: 0.345 * u,
            r_progress: 0.285 * u,
            progress_w: 0.013 * u,
            r_hold: 0.285 * u,
            hair: (0.0035 * u).max(1.0),
            r_hub: 0.24 * u,
            terse: u < TERSE_BELOW,
        }
    }

    pub fn is_wide(rect: Rect) -> bool {
        rect.height() > 0.0 && rect.width() / rect.height() >= WIDE_ASPECT
    }

    pub fn digit_size(&self) -> f32 {
        0.158 * self.u
    }

    /// Widest the readout may be without touching the progress arc.
    pub fn digit_max_width(&self) -> f32 {
        (self.r_progress - self.progress_w) * 2.0 * 0.90
    }

    pub fn label_size(&self) -> f32 {
        (0.055 * self.u).max(7.0)
    }

    pub fn status_size(&self) -> f32 {
        (0.045 * self.u).max(7.0)
    }

    pub fn caption_size(&self) -> f32 {
        (0.038 * self.u).max(6.0)
    }

    pub fn at(&self, angle: f32, radius: f32) -> Pos2 {
        self.center + Vec2::angled(angle) * radius
    }
}

/// Font size for `text` that keeps it inside `max_width`.
///
/// One measurement is enough: the face is monospaced, so laid-out width is
/// linear in size. This is what stops `1:30:00` from overrunning the ring that
/// `25:00` sits comfortably inside.
pub fn size_to_fit(painter: &Painter, text: &str, ideal: f32, max_width: f32) -> f32 {
    let w = layout(painter, text, thin(ideal), Color32::WHITE).size().x;
    if w <= max_width || w <= 0.0 {
        ideal
    } else {
        ideal * max_width / w
    }
}

pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Points along an arc, with enough segments that the curve reads as smooth at
/// this radius but no more than that.
pub fn arc_points(center: Pos2, radius: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let sweep = (a1 - a0).abs();
    let steps = ((sweep * radius / 3.0).ceil() as usize).clamp(2, 720);
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            center + Vec2::angled(a0 + (a1 - a0) * t) * radius
        })
        .collect()
}

/// An arc with bloom: the same path stroked three times, wide and faint
/// underneath, tight and solid on top. Cheap, and it is what separates the
/// live arc from the inert chrome.
#[allow(clippy::too_many_arguments)]
pub fn glow_arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    a0: f32,
    a1: f32,
    w: f32,
    c: Color32,
    glow: f32,
) {
    if (a1 - a0).abs() < 1e-4 {
        return;
    }
    let pts = arc_points(center, radius, a0, a1);
    if glow > 0.0 {
        for (mult, a) in [(3.0, 0.07), (1.8, 0.14)] {
            painter.add(Shape::Path(PathShape::line(
                pts.clone(),
                Stroke::new(w * mult, alpha(c, a * glow)),
            )));
        }
    }
    painter.add(Shape::Path(PathShape::line(pts, Stroke::new(w, c))));
}

/// A full hairline ring.
pub fn ring(painter: &Painter, center: Pos2, radius: f32, w: f32, c: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(w, c));
}

/// One graduation, drawn inward from `r_outer`.
pub fn graduation(
    painter: &Painter,
    m: &Metrics,
    angle: f32,
    r_outer: f32,
    len: f32,
    w: f32,
    c: Color32,
) {
    let dir = Vec2::angled(angle);
    painter.line_segment(
        [m.center + dir * r_outer, m.center + dir * (r_outer - len)],
        Stroke::new(w, c),
    );
}

pub fn layout(painter: &Painter, text: &str, font: FontId, color: Color32) -> Arc<Galley> {
    painter.layout_no_wrap(text.to_owned(), font, color)
}

/// Text centred on `pos` and rotated `angle` radians clockwise.
///
/// Used for the graduation labels, which ride on the card — a label is upright
/// exactly when it reaches the index, and leans progressively as it travels
/// away, which is what sells the card as a physical rotating disc.
pub fn text_rotated(painter: &Painter, pos: Pos2, galley: Arc<Galley>, angle: f32, c: Color32) {
    let top_left = pos - galley.size() / 2.0;
    painter.add(Shape::Text(
        TextShape::new(top_left, galley, c)
            .with_angle_and_anchor(angle, Align2::CENTER_CENTER)
            .with_override_text_color(c),
    ));
}

/// Upright text centred on `pos`.
pub fn text_centered(painter: &Painter, pos: Pos2, galley: Arc<Galley>, c: Color32) {
    painter.galley(pos - galley.size() / 2.0, galley, c);
}

/// Uppercase text with manual letter spacing.
///
/// egui has no letter-spacing, and tight mono caps are the single strongest
/// "technical instrument" cue in the whole UI — so labels are laid out glyph
/// by glyph. Returns the total width.
pub fn letterspaced(
    painter: &Painter,
    center: Pos2,
    text: &str,
    font: FontId,
    c: Color32,
    extra: f32,
    draw: bool,
) -> f32 {
    let glyphs: Vec<Arc<Galley>> = text
        .chars()
        .map(|ch| layout(painter, &ch.to_string(), font.clone(), c))
        .collect();
    if glyphs.is_empty() {
        return 0.0;
    }
    let total: f32 =
        glyphs.iter().map(|g| g.size().x).sum::<f32>() + extra * (glyphs.len() - 1) as f32;

    if draw {
        let mut x = center.x - total / 2.0;
        for g in glyphs {
            let (w, h) = (g.size().x, g.size().y);
            painter.galley(Pos2::new(x, center.y - h / 2.0), g, c);
            x += w + extra;
        }
    }
    total
}

/// The fixed index: a chevron above the card plus a hairline dropping toward
/// the centre, so the reading is unambiguous even mid-crossfade.
pub fn index_marker(painter: &Painter, m: &Metrics, angle: f32, c: Color32, glow: f32) {
    let tip = m.at(angle, m.r_card + m.hair * 2.0);
    let size = 0.045 * m.u;
    let dir = Vec2::angled(angle);
    let side = Vec2::new(-dir.y, dir.x);

    let pts = vec![
        tip,
        tip - dir * size + side * size * 0.62,
        tip - dir * size - side * size * 0.62,
    ];

    if glow > 0.0 {
        painter.add(Shape::convex_polygon(
            pts.clone(),
            Color32::TRANSPARENT,
            Stroke::new(m.hair * 5.0, alpha(c, 0.18 * glow)),
        ));
    }
    painter.add(Shape::convex_polygon(pts, c, Stroke::NONE));

    painter.line_segment(
        [
            m.at(angle, m.r_card),
            m.at(angle, m.r_card - m.major_len * 1.3),
        ],
        Stroke::new(m.hair * 1.6, c),
    );
}

/// Full-window flash for the finish alarm: an accent wash that pulses, plus an
/// expanding ring leaving the centre. Sized to be legible from across a room,
/// which is the entire point of it.
pub fn flash(painter: &Painter, m: &Metrics, p: &Palette, since: f32) {
    // ~2 Hz pulse. The wash is deliberately restrained: past about a third it
    // stops reading as a flash and starts reading as a tint, muting the DONE
    // readout underneath. The shockwave does the across-the-room work instead
    // — a moving ring catches the eye far better than a flat colour.
    let phase = (since * 2.0).fract();
    let wash = (1.0 - phase).powf(2.2) * 0.32;
    painter.rect_filled(m.rect, 0.0, alpha(p.accent, wash));

    let t = phase;
    let r = m.r_card * (0.15 + 1.9 * t);
    let a = (1.0 - t).powf(1.4) * 0.9;
    if a > 0.01 {
        ring(
            painter,
            m.center,
            r,
            m.hair * 4.0 * (1.0 - t) + m.hair,
            alpha(p.accent, a),
        );
    }
}

/// Carousel page dots.
pub fn page_dots(painter: &Painter, m: &Metrics, y: f32, count: usize, pos: f32, p: &Palette) {
    if count < 2 {
        return;
    }
    let r = (0.011 * m.u).max(2.0);
    let gap = r * 4.0;
    let total = gap * (count - 1) as f32;
    let x0 = m.center.x - total / 2.0;
    for i in 0..count {
        // Weight by distance from the (fractional) current page so the dot
        // brightens smoothly as the carousel slides rather than snapping.
        let d = (i as f32 - pos).abs().clamp(0.0, 1.0);
        let c = crate::theme::mix(p.accent, p.dim, d);
        let rr = r * (1.0 + 0.45 * (1.0 - d));
        painter.circle_filled(
            Pos2::new(x0 + gap * i as f32, y),
            rr,
            alpha(c, 1.0 - 0.55 * d),
        );
    }
}

/// When a run will finish, as wall clock — with a day marker when it lands on
/// a later date.
///
/// The dial reaches far enough that "ENDS 06:30" is genuinely ambiguous: it
/// could be this morning or tomorrow's.
pub fn format_ends(
    ends: chrono::DateTime<chrono::Local>,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    let days = (ends.date_naive() - now.date_naive()).num_days();
    if days > 0 {
        format!("ENDS {} +{days}D", ends.format("%H:%M"))
    } else {
        format!("ENDS {}", ends.format("%H:%M"))
    }
}

/// `MM:SS`, or `H:MM:SS` past an hour.
pub fn format_clock(secs: f32) -> String {
    let total = secs.max(0.0).round() as i64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))
    }

    #[test]
    fn ends_gains_a_day_marker_when_it_lands_tomorrow() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 22, 0, 0)
            .unwrap();

        // Same day.
        let soon = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 23, 30, 0)
            .unwrap();
        assert_eq!(format_ends(soon, now), "ENDS 23:30");

        // Over midnight — "ENDS 06:30" alone would be genuinely ambiguous.
        let tomorrow = chrono::Local
            .with_ymd_and_hms(2026, 7, 26, 6, 30, 0)
            .unwrap();
        assert_eq!(format_ends(tomorrow, now), "ENDS 06:30 +1D");

        // Just past midnight is still a day later, even minutes away.
        let midnight = chrono::Local
            .with_ymd_and_hms(2026, 7, 26, 0, 5, 0)
            .unwrap();
        assert_eq!(format_ends(midnight, now), "ENDS 00:05 +1D");
    }

    #[test]
    fn ends_counts_whole_calendar_days_not_elapsed_hours() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 23, 59, 0)
            .unwrap();
        // Two minutes away, but a different date.
        let just_over = chrono::Local
            .with_ymd_and_hms(2026, 7, 26, 0, 1, 0)
            .unwrap();
        assert_eq!(format_ends(just_over, now), "ENDS 00:01 +1D");

        // Nearly a full day away but still today.
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 0, 1, 0)
            .unwrap();
        let late = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 23, 59, 0)
            .unwrap();
        assert_eq!(format_ends(late, now), "ENDS 23:59");
    }

    #[test]
    fn clock_formatting() {
        assert_eq!(format_clock(0.0), "00:00");
        assert_eq!(format_clock(59.0), "00:59");
        assert_eq!(format_clock(60.0), "01:00");
        assert_eq!(format_clock(1500.0), "25:00");
        assert_eq!(format_clock(3599.0), "59:59");
        assert_eq!(format_clock(3600.0), "1:00:00");
        assert_eq!(format_clock(5400.0), "1:30:00");
        // Two-digit hours, now that the dial reaches a full day.
        assert_eq!(format_clock(86400.0), "24:00:00");
        assert_eq!(format_clock(45296.0), "12:34:56");
        // Negative remaining must never render as garbage.
        assert_eq!(format_clock(-5.0), "00:00");
    }

    #[test]
    fn metrics_scale_purely_with_the_short_side() {
        // Doubling u must double every derived measurement — this is the
        // property that makes one layout work from 260 px to 1600 px.
        let a = Metrics::new(rect(400.0, 400.0));
        let b = Metrics::new(rect(800.0, 800.0));
        assert!((b.r_card / a.r_card - 2.0).abs() < 1e-4);
        assert!((b.r_label / a.r_label - 2.0).abs() < 1e-4);
        assert!((b.digit_size() / a.digit_size() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn a_wide_window_uses_the_short_side_so_the_dial_still_fits() {
        let m = Metrics::new(rect(1600.0, 450.0));
        assert_eq!(m.u, 450.0);
        assert!(m.r_card * 2.0 <= 450.0, "the card must fit vertically");
    }

    #[test]
    fn the_ten_centimetre_window_is_not_wide() {
        // 444x450 is the design target; it must take the stacked branch.
        assert!(!Metrics::is_wide(rect(444.0, 450.0)));
        assert!(Metrics::is_wide(rect(1600.0, 450.0)));
        assert!(Metrics::is_wide(rect(600.0, 450.0)));
    }

    #[test]
    fn the_readout_budget_leaves_room_inside_the_progress_arc() {
        for size in [260.0f32, 444.0, 1600.0] {
            let m = Metrics::new(rect(size, size.min(450.0)));
            assert!(m.digit_max_width() > 0.0);
            assert!(
                m.digit_max_width() < (m.r_progress - m.progress_w) * 2.0,
                "the readout must stay clear of the arc"
            );
        }
    }

    #[test]
    fn a_long_readout_is_scaled_down_and_a_short_one_is_not() {
        // Width is linear in size for a monospaced face, so the ratio is exact.
        // "1:30:00" is 7 glyphs against "25:00"'s 5.
        let ideal = 100.0;
        let short_w = 5.0 * 60.0; // stand-ins: any linear measure works
        let long_w = 7.0 * 60.0;
        let budget = 320.0;
        assert_eq!(
            scaled(ideal, short_w, budget),
            ideal,
            "a readout that already fits must keep its ideal size"
        );
        assert!(scaled(ideal, long_w, budget) < ideal);
        // And the scaled result exactly fills the budget.
        assert!((scaled(ideal, long_w, budget) * long_w / ideal - budget).abs() < 1e-3);
    }

    /// Mirror of the arithmetic in [`size_to_fit`], testable without a painter.
    fn scaled(ideal: f32, measured: f32, max_width: f32) -> f32 {
        if measured <= max_width || measured <= 0.0 {
            ideal
        } else {
            ideal * max_width / measured
        }
    }

    #[test]
    fn the_hold_arc_clears_the_digits_it_would_otherwise_cut_through() {
        // It used to sit at 0.92 * r_hub, inside the readout's own half-width,
        // so the reset arc drew straight across the numerals.
        for size in [260.0f32, 300.0, 444.0, 800.0, 1600.0] {
            let m = Metrics::new(rect(size, size.min(450.0)));
            let digits_half_width = m.digit_max_width() / 2.0;
            assert!(
                m.r_hold > digits_half_width,
                "at {size}px the hold arc is at {} but the digits reach {}",
                m.r_hold,
                digits_half_width
            );
            // It rides the progress ring rather than claiming a radius of its
            // own — the clear bands either side of that ring are only a few
            // pixels wide, so anything else clipped either the digits or the
            // graduation labels.
            assert!(
                (m.r_hold - m.r_progress).abs() < 1e-3,
                "the hold arc rides the progress arc"
            );
            assert!(
                m.r_hold + m.progress_w * 2.0 < m.r_label,
                "and must not reach the graduation labels"
            );
        }
    }

    #[test]
    fn ring_layout_is_ordered_outside_in_and_never_overlaps() {
        for size in [260.0f32, 300.0, 444.0, 800.0, 1600.0] {
            let m = Metrics::new(rect(size, size));
            assert!(m.r_card > m.r_label, "labels must sit inside the card edge");
            assert!(m.r_label > m.r_progress, "progress arc inside the labels");
            assert!(
                m.r_card - m.major_len > m.r_label,
                "at {size}px majors reach r={} but labels start at {}",
                m.r_card - m.major_len,
                m.r_label
            );
            assert!(m.r_progress > 0.0);
            assert!(m.hair >= 1.0, "hairlines must stay at least a pixel");
        }
    }

    #[test]
    fn the_card_always_fits_inside_the_window() {
        for (w, h) in [
            (260.0, 260.0),
            (444.0, 450.0),
            (1600.0, 450.0),
            (300.0, 900.0),
        ] {
            let m = Metrics::new(rect(w, h));
            assert!(m.r_card * 2.0 <= w.min(h) + 1e-3);
        }
    }

    #[test]
    fn terse_mode_engages_only_on_small_windows() {
        assert!(Metrics::new(rect(240.0, 240.0)).terse);
        assert!(!Metrics::new(rect(444.0, 450.0)).terse);
    }

    #[test]
    fn fonts_never_collapse_to_nothing_on_tiny_windows() {
        let m = Metrics::new(rect(100.0, 100.0));
        assert!(m.label_size() >= 7.0);
        assert!(m.status_size() >= 7.0);
        assert!(m.caption_size() >= 6.0);
    }

    #[test]
    fn arc_segment_count_tracks_arc_length() {
        let c = Pos2::ZERO;
        let short = arc_points(c, 100.0, 0.0, 0.1);
        let long = arc_points(c, 100.0, 0.0, 6.0);
        assert!(long.len() > short.len());
        // A big radius needs more segments than a small one for the same sweep.
        assert!(arc_points(c, 800.0, 0.0, 1.0).len() > arc_points(c, 20.0, 0.0, 1.0).len());
        assert!(short.len() >= 3, "even a tiny arc needs endpoints plus one");
    }

    #[test]
    fn arc_points_start_and_end_on_the_requested_angles() {
        let c = Pos2::new(10.0, 20.0);
        let pts = arc_points(c, 50.0, 0.3, 2.1);
        let first = pts.first().unwrap();
        let last = pts.last().unwrap();
        assert!((*first - (c + Vec2::angled(0.3) * 50.0)).length() < 1e-3);
        assert!((*last - (c + Vec2::angled(2.1) * 50.0)).length() < 1e-3);
        for p in &pts {
            assert!(
                ((*p - c).length() - 50.0).abs() < 1e-2,
                "points must stay on the circle"
            );
        }
    }

    #[test]
    fn arc_segment_count_is_bounded() {
        // A pathological radius must not allocate an unbounded polyline.
        let full = std::f32::consts::TAU;
        assert!(arc_points(Pos2::ZERO, 100_000.0, 0.0, full).len() <= 721);
    }

    #[test]
    fn smoothstep_endpoints_and_clamping() {
        assert_eq!(smoothstep(0.0), 0.0);
        assert_eq!(smoothstep(1.0), 1.0);
        assert_eq!(smoothstep(-3.0), 0.0);
        assert_eq!(smoothstep(3.0), 1.0);
        assert!((smoothstep(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn at_places_points_on_the_card() {
        let m = Metrics::new(rect(400.0, 400.0));
        let p = m.at(crate::scale::INDEX_ANGLE, m.r_card);
        assert!(
            (p.x - m.center.x).abs() < 1e-3,
            "the index must be straight up"
        );
        assert!(p.y < m.center.y, "and above the centre");
    }
}
