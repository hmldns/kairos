//! Timer state machine, driven by a background thread.
//!
//! The clock deliberately does *not* live in the render loop. Per-second ticks
//! and the alarm have to fire on time even when the window is occluded, the
//! compositor has throttled us, or a frame took too long — so a dedicated
//! thread owns the countdown and the UI only ever reads a [`Snapshot`].
//!
//! Elapsed time is measured with [`Instant`] (monotonic, immune to NTP steps).
//! A parallel [`SystemTime`] deadline exists only for things that need wall
//! clock: the "ENDS 14:57" readout and resuming across a restart.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::audio::{Audio, Sound};
use crate::config::SoundConfig;

/// How often the alarm repeats until dismissed.
const ALARM_PERIOD: Duration = Duration::from_secs(2);

/// Above this speed-up, per-second ticks would be a machine gun rather than a
/// clock, so `--time-scale` suppresses them.
const MAX_TICK_SCALE: f32 = 4.0;

/// A run that expired longer ago than this while kairos was not running is not
/// worth an alarm — it resumes as a fresh selection instead.
const STALE_FINISH: Duration = Duration::from_secs(60);

/// How long a finished segment sits on DONE before the next one starts.
///
/// Long enough to hear the alarm and see the flash, short enough that you do
/// not have to watch for it — the whole point of a repeating timer is that it
/// carries on without you.
const HANDOVER: Duration = Duration::from_secs(3);

/// A repeating work/rest cycle.
///
/// Named for what it does. "Interval" described the shape and hid the point —
/// that it goes round again — when the one-shot forms are just `--start` and
/// `--until`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Repeat {
    pub work: f32,
    /// Alternating rest segment, if any. Without it every segment is work.
    pub rest: Option<f32>,
    /// How many work segments to run. `None` goes round until you stop it.
    pub rounds: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Nothing selected yet.
    Idle,
    /// A duration is dialled in but the countdown has not started.
    Armed,
    Running,
    Paused,
    /// Hit zero; the alarm repeats until dismissed.
    Finished,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "DIAL",
            Self::Armed => "ARMED",
            Self::Running => "FOCUS",
            Self::Paused => "HOLD",
            Self::Finished => "DONE",
        }
    }

    pub fn is_live(self) -> bool {
        matches!(self, Self::Running | Self::Finished)
    }
}

/// Immutable view of the timer for one frame. The UI never holds the lock.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot {
    pub phase: Phase,
    /// The selected duration, in seconds.
    pub duration: f32,
    /// What the index should read, in seconds.
    pub remaining: f32,
    /// The deadline of a *running* timer. `None` in every other phase — see
    /// [`Snapshot::wall_end`] for the reading the caption actually draws.
    pub ends_at: Option<SystemTime>,
    /// Seconds of countdown per real second; 1.0 outside `--time-scale`.
    pub time_scale: f32,
    /// Seconds since the timer hit zero, for the flash animation.
    pub since_finish: f32,
    /// True while the rest half of a repeat is running.
    pub resting: bool,
    /// 1-based round number, 0 when not repeating.
    pub round: u32,
    /// Total rounds requested, if the cycle is finite.
    pub rounds: Option<u32>,
    pub repeating: bool,
}

impl Snapshot {
    /// Status caption. A repeat's rest half reads BREAK rather than FOCUS.
    pub fn label(&self) -> &'static str {
        if self.resting && matches!(self.phase, Phase::Running | Phase::Paused) {
            "BREAK"
        } else {
            self.phase.label()
        }
    }
}

impl Snapshot {
    /// Where the current reading lands on the wall clock.
    ///
    /// A running timer has a real deadline, fixed when it started. Anything
    /// still on the dial — armed, or paused with the card live to the touch —
    /// gets a *projection* from now instead, so winding the card moves the
    /// answer to "if I start this, when am I free?" as you wind it. That is
    /// recomputed on every read rather than stored, because it also has to
    /// creep forward with the clock while nobody is touching anything.
    pub fn wall_end(&self) -> Option<SystemTime> {
        match self.phase {
            Phase::Running => self.ends_at,
            Phase::Armed | Phase::Paused if self.remaining > 0.0 => SystemTime::now().checked_add(
                Duration::from_secs_f32(self.remaining / self.time_scale.max(0.01)),
            ),
            _ => None,
        }
    }

    /// 0.0 at the start of a run, 1.0 at the end. Monotonic, and unaffected by
    /// the card's rescaling — this is what the progress arc draws.
    pub fn progress(&self) -> f32 {
        if self.duration <= 0.0 {
            return 0.0;
        }
        (1.0 - self.remaining / self.duration).clamp(0.0, 1.0)
    }
}

struct Core {
    phase: Phase,
    duration: f32,
    remaining: f32,
    /// Set while Running: when `remaining` will reach zero.
    started: Option<Instant>,
    /// Value of `remaining` at `started`.
    remaining_at_start: f32,
    ends_at: Option<SystemTime>,
    finished_at: Option<Instant>,
    last_alarm: Option<Instant>,
    /// Whole seconds already ticked, so each boundary fires exactly once.
    ticked_to: i64,
    /// Set when the timer repeats; see [`Repeat`].
    repeat: Option<Repeat>,
    /// Which half of the cycle is running.
    resting: bool,
    /// 1-based round number; 0 when not repeating. A round is one work
    /// segment plus the rest that follows it, so the break after work 2 is
    /// still round 2 — counting raw segments made every work session an odd
    /// number and read as though the breaks were rounds of their own.
    round: u32,
    time_scale: f32,
    sound: SoundConfig,
    audio: Audio,
    ctx: Option<egui::Context>,
    dirty: bool,
}

impl Core {
    /// Recompute `remaining` from the monotonic clock and fire whatever the
    /// crossing implies. Called from the driver thread and on every read that
    /// wants sub-poll accuracy.
    fn advance(&mut self) {
        if self.phase == Phase::Running {
            if let Some(started) = self.started {
                let elapsed = started.elapsed().as_secs_f32() * self.time_scale;
                let next = (self.remaining_at_start - elapsed).max(0.0);

                // Tick on each whole-second boundary we crossed, but only fire
                // once however many boundaries a slow poll spanned.
                if self.sound.tick_while_running && self.time_scale <= MAX_TICK_SCALE {
                    let now_secs = next.ceil() as i64;
                    if now_secs < self.ticked_to && next > 0.0 {
                        self.audio.play(Sound::Tick);
                    }
                    self.ticked_to = now_secs;
                }

                self.remaining = next;
                if next <= 0.0 {
                    self.finish();
                }
            }
        }

        if self.phase == Phase::Finished {
            let due = self.last_alarm.is_none_or(|t| t.elapsed() >= ALARM_PERIOD);
            if due {
                self.audio.play(Sound::Chime);
                self.last_alarm = Some(Instant::now());
            }

            // A finite cycle stops after its last *work* segment: the rest
            // exists to separate work sessions, so a trailing one is pointless.
            let all_done = self
                .repeat
                .is_some_and(|r| !self.resting && r.rounds.is_some_and(|n| self.round >= n));
            if all_done {
                self.repeat = None;
            }

            // Otherwise it carries on by itself once the alarm has been heard.
            if self.repeat.is_some() && self.finished_at.is_some_and(|t| t.elapsed() >= HANDOVER) {
                self.next_segment();
            }
        }
    }

    /// Begin the next half of a repeating cycle.
    fn next_segment(&mut self) {
        let Some(iv) = self.repeat else { return };

        // `resting` still describes the segment that just ended. Coming off a
        // rest means a new round; coming off work means the break within it.
        match iv.rest {
            Some(_) => {
                if self.resting {
                    self.round = self.round.saturating_add(1);
                }
                self.resting = !self.resting;
            }
            None => {
                self.round = self.round.saturating_add(1);
                self.resting = false;
            }
        }
        let secs = if self.resting {
            iv.rest.unwrap_or(iv.work)
        } else {
            iv.work
        };

        self.phase = Phase::Running;
        self.duration = secs;
        self.remaining = secs;
        self.started = Some(Instant::now());
        self.remaining_at_start = secs;
        self.ticked_to = secs.ceil() as i64;
        self.finished_at = None;
        self.last_alarm = None;
        self.ends_at =
            SystemTime::now().checked_add(Duration::from_secs_f32(secs / self.time_scale));
        self.dirty = true;
        self.wake();
    }

    fn finish(&mut self) {
        self.phase = Phase::Finished;
        self.remaining = 0.0;
        self.started = None;
        self.finished_at = Some(Instant::now());
        self.last_alarm = None;
        self.dirty = true;
        self.wake();
    }

    fn wake(&self) {
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase,
            duration: self.duration,
            remaining: self.remaining,
            ends_at: self.ends_at,
            time_scale: self.time_scale,
            since_finish: self
                .finished_at
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0),
            resting: self.resting,
            round: self.round,
            rounds: self.repeat.and_then(|r| r.rounds),
            repeating: self.repeat.is_some(),
        }
    }
}

/// Shared handle. Cheap to clone; the driver thread holds one too.
#[derive(Clone)]
pub struct Timer {
    core: Arc<Mutex<Core>>,
}

impl Timer {
    pub fn new(audio: Audio, sound: SoundConfig, time_scale: f32) -> Self {
        let core = Arc::new(Mutex::new(Core {
            phase: Phase::Idle,
            duration: 0.0,
            remaining: 0.0,
            started: None,
            remaining_at_start: 0.0,
            ends_at: None,
            finished_at: None,
            last_alarm: None,
            ticked_to: 0,
            repeat: None,
            resting: false,
            round: 0,
            time_scale: time_scale.max(0.01),
            sound,
            audio,
            ctx: None,
            dirty: false,
        }));

        {
            let weak = Arc::downgrade(&core);
            let _ = std::thread::Builder::new()
                .name("kairos-timer".into())
                .spawn(move || drive(weak));
        }

        Self { core }
    }

    /// Give the driver a way to wake the UI when it is idling at a low frame
    /// rate — without this the alarm could fire up to 100 ms before the flash.
    pub fn attach_ctx(&self, ctx: egui::Context) {
        self.core.lock().unwrap().ctx = Some(ctx);
    }

    /// Turn repeating on or off. Setting one does not start it; call `start`.
    pub fn set_repeat(&self, repeat: Option<Repeat>) {
        let mut c = self.core.lock().unwrap();
        c.repeat = repeat;
        c.resting = false;
        // Rounds are 1-based: the first work segment is round 1, not round 0.
        c.round = u32::from(repeat.is_some());
        if let Some(iv) = repeat {
            if matches!(c.phase, Phase::Idle | Phase::Armed) {
                c.duration = iv.work;
                c.remaining = iv.work;
                c.phase = Phase::Armed;
            }
        }
        c.dirty = true;
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut c = self.core.lock().unwrap();
        c.advance();
        c.snapshot()
    }

    /// Set the reading from the dial.
    ///
    /// Allowed while setting up *and while paused* — pausing is how you get at
    /// the dial mid-session to add or take away time. Still ignored while
    /// actually running, so a stray touch cannot rewrite a live countdown.
    ///
    /// Adjusting a paused session preserves the time already **spent**: the
    /// total grows or shrinks with the change rather than the progress arc
    /// jumping backwards. Slide a 25-minute run with 10 minutes done from 15
    /// remaining up to 20, and it becomes a 30-minute session that is 10
    /// minutes in — not a 25-minute one that has somehow un-worked itself.
    pub fn select(&self, secs: f32) {
        let mut c = self.core.lock().unwrap();
        match c.phase {
            Phase::Idle | Phase::Armed => {
                c.duration = secs;
                c.remaining = secs;
                c.phase = if secs > 0.0 {
                    Phase::Armed
                } else {
                    Phase::Idle
                };
                c.dirty = true;
            }
            Phase::Paused => {
                let spent = (c.duration - c.remaining).max(0.0);
                c.remaining = secs;
                c.duration = spent + secs;
                c.dirty = true;
            }
            Phase::Running | Phase::Finished => {}
        }
    }

    pub fn start(&self) {
        let mut c = self.core.lock().unwrap();
        if c.remaining <= 0.0 {
            return;
        }
        if c.duration <= 0.0 {
            c.duration = c.remaining;
        }
        c.phase = Phase::Running;
        c.started = Some(Instant::now());
        c.remaining_at_start = c.remaining;
        c.ticked_to = c.remaining.ceil() as i64;
        c.ends_at =
            SystemTime::now().checked_add(Duration::from_secs_f32(c.remaining / c.time_scale));
        c.dirty = true;
        c.wake();
    }

    pub fn pause(&self) {
        let mut c = self.core.lock().unwrap();
        if c.phase != Phase::Running {
            return;
        }
        c.advance();
        c.phase = Phase::Paused;
        c.started = None;
        c.ends_at = None;
        c.dirty = true;
    }

    /// The centre-tap action: whatever makes sense for the current phase.
    pub fn toggle(&self) {
        let phase = self.core.lock().unwrap().phase;
        match phase {
            Phase::Armed | Phase::Paused => self.start(),
            Phase::Running => self.pause(),
            Phase::Finished => self.dismiss(),
            Phase::Idle => {}
        }
    }

    /// Silence the alarm and return to a fresh selection of the same length,
    /// so tapping DONE and going again is one more tap.
    pub fn dismiss(&self) {
        let mut c = self.core.lock().unwrap();
        if c.phase != Phase::Finished {
            return;
        }
        // Tapping a repeating timer during its handover is how you get off the
        // treadmill, so dismissing stops the cycle rather than queuing another.
        c.repeat = None;
        c.resting = false;
        c.round = 0;
        c.phase = if c.duration > 0.0 {
            Phase::Armed
        } else {
            Phase::Idle
        };
        c.remaining = c.duration;
        c.finished_at = None;
        c.last_alarm = None;
        c.dirty = true;
    }

    pub fn reset(&self) {
        let mut c = self.core.lock().unwrap();
        c.phase = Phase::Idle;
        c.duration = 0.0;
        c.remaining = 0.0;
        c.started = None;
        c.ends_at = None;
        c.finished_at = None;
        c.last_alarm = None;
        c.repeat = None;
        c.resting = false;
        c.round = 0;
        c.dirty = true;
    }

    /// Restore a timer interrupted by a restart.
    ///
    /// A run that expired while kairos was down only rings if it expired
    /// recently — resurrecting an alarm for something that ended hours ago is
    /// noise, so an old one comes back as a ready-to-go selection instead.
    pub fn restore(&self) {
        let Some(path) = crate::config::state_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(p) = serde_json::from_str::<Persisted>(&text) else {
            return;
        };

        self.select(p.duration);

        if p.phase == Phase::Running {
            if let Some(unix) = p.ends_at_unix {
                let ends = SystemTime::UNIX_EPOCH + Duration::from_secs_f64(unix);
                match ends.duration_since(SystemTime::now()) {
                    // Still in the future: pick the countdown back up.
                    Ok(left) => {
                        {
                            let mut c = self.core.lock().unwrap();
                            c.remaining = left.as_secs_f32();
                        }
                        self.start();
                    }
                    // Expired while we were away.
                    Err(e) if e.duration() <= STALE_FINISH => {
                        self.core.lock().unwrap().finish();
                    }
                    Err(_) => {}
                }
            }
        } else if p.phase == Phase::Paused {
            let mut c = self.core.lock().unwrap();
            c.phase = Phase::Paused;
            c.remaining = p.remaining;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Persisted {
    phase: Phase,
    duration: f32,
    remaining: f32,
    ends_at_unix: Option<f64>,
}

/// Write state if it changed since the last call. Cheap enough to run once a
/// second from the driver.
fn save_if_dirty(core: &Mutex<Core>) {
    let snapshot = {
        let mut c = core.lock().unwrap();
        if !std::mem::take(&mut c.dirty) {
            return;
        }
        match c.phase {
            Phase::Idle => None,
            _ => Some(Persisted {
                phase: c.phase,
                duration: c.duration,
                remaining: c.remaining,
                ends_at_unix: c.ends_at.and_then(|t| {
                    t.duration_since(SystemTime::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs_f64())
                }),
            }),
        }
    };

    let Some(path) = crate::config::state_path() else {
        return;
    };
    match snapshot {
        Some(p) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(json) = serde_json::to_string(&p) {
                let _ = std::fs::write(&path, json);
            }
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The driver holds only a [`Weak`], so it shuts itself down as soon as the
/// last [`Timer`] handle goes away — no stop flag to forget to set, and tests
/// don't leave threads spinning after the timer they were driving is dropped.
fn drive(core: Weak<Mutex<Core>>) {
    let mut last_save = Instant::now();

    loop {
        let Some(core) = core.upgrade() else {
            return;
        };

        let period = {
            let mut c = core.lock().unwrap();
            c.advance();
            if c.phase.is_live() {
                c.wake();
            }
            // Poll fast enough that no scaled second is skipped: at
            // --time-scale 60 a "second" is only 16 ms long.
            Duration::from_millis(20).min(Duration::from_secs_f32(
                (0.8 / c.time_scale).clamp(0.005, 0.1),
            ))
        };

        if last_save.elapsed() >= Duration::from_secs(1) {
            last_save = Instant::now();
            save_if_dirty(&core);
        }

        drop(core);
        std::thread::sleep(period);
    }
}

/// Parse a repeat pattern: `25m` repeats that stretch, `25m/5m` alternates
/// work and rest. The round count comes separately, from `--rounds`.
pub fn parse_repeat(s: &str) -> anyhow::Result<Repeat> {
    match s.split_once('/') {
        Some((w, r)) => Ok(Repeat {
            work: parse_duration(w)?,
            rest: Some(parse_duration(r)?),
            rounds: None,
        }),
        None => Ok(Repeat {
            work: parse_duration(s)?,
            rest: None,
            rounds: None,
        }),
    }
}

/// Seconds from `now` until the next occurrence of a wall-clock time.
///
/// `HH:MM` or `HH:MM:SS`. A time that has already passed today means tomorrow —
/// "until 07:00" typed at midnight is seven hours, not minus seventeen.
pub fn secs_until(spec: &str, now: chrono::DateTime<chrono::Local>) -> anyhow::Result<f32> {
    use chrono::{NaiveTime, TimeZone as _};

    let spec = spec.trim();
    let time = NaiveTime::parse_from_str(spec, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(spec, "%H:%M"))
        .map_err(|_| anyhow::anyhow!("cannot read {spec:?} as a time (try 14:30 or 14:30:00)"))?;

    for day in 0..=1 {
        let date = now.date_naive() + chrono::Duration::days(day);
        // A local time can be missing or doubled across a DST jump; skip a
        // candidate the timezone rejects rather than guessing.
        if let Some(target) = chrono::Local
            .from_local_datetime(&date.and_time(time))
            .single()
        {
            let delta = (target - now).num_milliseconds() as f32 / 1000.0;
            if delta > 0.0 {
                return Ok(delta);
            }
        }
    }
    anyhow::bail!("{spec:?} is not reachable in the next day")
}

/// Parse `--start` / preset durations: `25m`, `90s`, `1h`, `25` (minutes).
pub fn parse_duration(s: &str) -> anyhow::Result<f32> {
    let s = s.trim();
    let (num, mult) = match s.chars().last() {
        Some('s') | Some('S') => (&s[..s.len() - 1], 1.0),
        Some('m') | Some('M') => (&s[..s.len() - 1], 60.0),
        Some('h') | Some('H') => (&s[..s.len() - 1], 3600.0),
        _ => (s, 60.0),
    };
    let n: f32 = num
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("cannot read {s:?} as a duration (try 25m, 90s or 1h)"))?;
    if !(n.is_finite() && n > 0.0) {
        anyhow::bail!("duration must be positive, got {s:?}");
    }
    Ok(n * mult)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer() -> Timer {
        Timer::new(Audio::silent(), SoundConfig::default(), 1.0)
    }

    #[test]
    fn duration_parsing_accepts_the_shorthands() {
        assert_eq!(parse_duration("90s").unwrap(), 90.0);
        assert_eq!(parse_duration("25m").unwrap(), 1500.0);
        assert_eq!(parse_duration("1h").unwrap(), 3600.0);
        assert_eq!(
            parse_duration("25").unwrap(),
            1500.0,
            "bare number is minutes"
        );
        assert_eq!(parse_duration(" 5m ").unwrap(), 300.0);
        assert_eq!(parse_duration("1.5m").unwrap(), 90.0);
    }

    #[test]
    fn until_computes_the_time_remaining_to_a_wall_clock_time() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 9, 0, 0)
            .unwrap();
        assert_eq!(secs_until("14:30", now).unwrap(), 5.5 * 3600.0);
        assert_eq!(secs_until("09:00:30", now).unwrap(), 30.0);
        assert_eq!(secs_until(" 10:00 ", now).unwrap(), 3600.0);
    }

    #[test]
    fn until_rolls_to_tomorrow_when_the_time_has_passed() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 23, 0, 0)
            .unwrap();
        // 07:00 today is long gone; this must be eight hours, not minus sixteen.
        assert_eq!(secs_until("07:00", now).unwrap(), 8.0 * 3600.0);
        assert!(secs_until("07:00", now).unwrap() > 0.0);
    }

    #[test]
    fn until_treats_the_current_minute_as_tomorrow() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 9, 0, 0)
            .unwrap();
        // Exactly now is zero seconds away, which is not a timer — roll over.
        let secs = secs_until("09:00", now).unwrap();
        assert!((secs - 24.0 * 3600.0).abs() < 1.0, "got {secs}");
    }

    #[test]
    fn until_rejects_nonsense() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 7, 25, 9, 0, 0)
            .unwrap();
        for bad in ["", "half past", "25:00", "14:70", "1430"] {
            assert!(secs_until(bad, now).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn duration_parsing_rejects_nonsense() {
        for bad in ["", "abc", "-5m", "0", "0s", "m", "NaN"] {
            assert!(parse_duration(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn starts_idle_with_nothing_selected() {
        let t = timer();
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.remaining, 0.0);
        assert_eq!(s.progress(), 0.0);
    }

    #[test]
    fn selecting_arms_and_zero_disarms() {
        let t = timer();
        t.select(1500.0);
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Armed);
        assert_eq!(s.remaining, 1500.0);
        assert_eq!(s.duration, 1500.0);

        t.select(0.0);
        assert_eq!(t.snapshot().phase, Phase::Idle);
    }

    #[test]
    fn resetting_first_lets_a_new_duration_take_hold() {
        // The --start bug: a restored session leaves the timer Running, and
        // `select` is a no-op while running, so the requested duration was
        // dropped and the old one kept counting. reset() is what makes an
        // explicit request win.
        let t = timer();
        t.select(600.0);
        t.start();
        assert_eq!(t.snapshot().phase, Phase::Running);

        t.reset();
        t.select(5400.0);
        t.start();

        let s = t.snapshot();
        assert_eq!(s.duration, 5400.0);
        assert!(s.remaining > 5390.0, "remaining was {}", s.remaining);
    }

    #[test]
    fn a_paused_session_can_be_adjusted_and_keeps_the_time_already_spent() {
        let t = timer();
        t.select(1500.0); // 25 min
        t.start();
        t.pause();
        // Pretend 10 minutes went by.
        {
            let mut c = t.core.lock().unwrap();
            c.remaining = 900.0;
        }
        assert!((t.snapshot().progress() - 0.4).abs() < 1e-3);

        // Slide from 15 minutes remaining up to 20.
        t.select(1200.0);

        let s = t.snapshot();
        assert_eq!(s.remaining, 1200.0);
        assert_eq!(
            s.duration, 1800.0,
            "10 min spent + 20 min left = a 30 min session"
        );
        assert!(
            (s.progress() - 10.0 / 30.0).abs() < 1e-3,
            "progress must still reflect the 10 minutes actually worked, got {}",
            s.progress()
        );
        assert_eq!(s.phase, Phase::Paused, "adjusting must not resume it");
    }

    #[test]
    fn shrinking_a_paused_session_also_keeps_the_spent_time() {
        let t = timer();
        t.select(1200.0);
        t.start();
        t.pause();
        {
            let mut c = t.core.lock().unwrap();
            c.remaining = 900.0; // 5 min spent
        }
        t.select(60.0);
        let s = t.snapshot();
        assert_eq!(s.duration, 360.0, "5 min spent + 1 min left");
        assert!(s.progress() > 0.8);
    }

    #[test]
    fn resuming_after_an_adjustment_counts_down_from_the_new_value() {
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 100.0);
        t.select(600.0);
        t.start();
        t.pause();
        t.select(120.0);
        t.start();
        assert_eq!(t.snapshot().phase, Phase::Running);
        std::thread::sleep(Duration::from_millis(30));
        let r = t.snapshot().remaining;
        assert!(
            r < 120.0 && r > 100.0,
            "expected to be counting from 120, got {r}"
        );
    }

    #[test]
    fn a_paused_session_can_be_reset_outright() {
        let t = timer();
        t.select(1500.0);
        t.start();
        t.pause();
        t.reset();
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.remaining, 0.0);
        assert_eq!(s.duration, 0.0);
    }

    #[test]
    fn selection_is_ignored_once_running() {
        // A palm brush on the dial mid-session must not rewrite the target.
        let t = timer();
        t.select(600.0);
        t.start();
        t.select(60.0);
        let s = t.snapshot();
        assert_eq!(s.duration, 600.0);
        assert!(s.remaining > 590.0);
    }

    #[test]
    fn toggle_walks_the_phases() {
        let t = timer();
        t.select(600.0);
        assert_eq!(t.snapshot().phase, Phase::Armed);
        t.toggle();
        assert_eq!(t.snapshot().phase, Phase::Running);
        t.toggle();
        assert_eq!(t.snapshot().phase, Phase::Paused);
        t.toggle();
        assert_eq!(t.snapshot().phase, Phase::Running);
    }

    #[test]
    fn toggle_does_nothing_when_idle() {
        let t = timer();
        t.toggle();
        assert_eq!(t.snapshot().phase, Phase::Idle);
    }

    #[test]
    fn pausing_holds_the_remaining_time() {
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 100.0);
        t.select(600.0);
        t.start();
        std::thread::sleep(Duration::from_millis(30));
        t.pause();
        let a = t.snapshot().remaining;
        std::thread::sleep(Duration::from_millis(40));
        let b = t.snapshot().remaining;
        assert_eq!(a, b, "a paused timer must not drift");
        assert!(a < 600.0, "it should have counted down before pausing");
    }

    #[test]
    fn a_run_reaches_finished_and_clamps_at_zero() {
        // 200x speed: a 10 s timer completes in 50 ms.
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 200.0);
        t.select(10.0);
        t.start();
        std::thread::sleep(Duration::from_millis(150));
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Finished);
        assert_eq!(s.remaining, 0.0);
        assert!(s.remaining >= 0.0, "remaining must never go negative");
        assert_eq!(s.progress(), 1.0);
    }

    #[test]
    fn dismiss_returns_to_armed_with_the_same_duration() {
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 200.0);
        t.select(10.0);
        t.start();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(t.snapshot().phase, Phase::Finished);
        t.dismiss();
        let s = t.snapshot();
        assert_eq!(
            s.phase,
            Phase::Armed,
            "one tap should re-arm the same length"
        );
        assert_eq!(s.remaining, 10.0);
    }

    #[test]
    fn dismiss_is_a_no_op_unless_finished() {
        let t = timer();
        t.select(600.0);
        t.dismiss();
        assert_eq!(t.snapshot().phase, Phase::Armed);
    }

    #[test]
    fn reset_clears_everything() {
        let t = timer();
        t.select(600.0);
        t.start();
        t.reset();
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.duration, 0.0);
        assert_eq!(s.remaining, 0.0);
    }

    #[test]
    fn progress_runs_zero_to_one() {
        let t = timer();
        t.select(100.0);
        assert_eq!(t.snapshot().progress(), 0.0);
        {
            let mut c = t.core.lock().unwrap();
            c.remaining = 25.0;
        }
        assert!((t.snapshot().progress() - 0.75).abs() < 1e-3);
    }

    #[test]
    fn progress_is_safe_with_no_duration() {
        let s = Snapshot {
            phase: Phase::Idle,
            duration: 0.0,
            remaining: 0.0,
            ends_at: None,
            time_scale: 1.0,
            since_finish: 0.0,
            resting: false,
            round: 0,
            rounds: None,
            repeating: false,
        };
        assert_eq!(s.progress(), 0.0, "must not divide by zero");
    }

    #[test]
    fn a_selection_projects_an_end_time_before_it_starts() {
        let t = timer();
        assert_eq!(
            t.snapshot().wall_end(),
            None,
            "nothing selected, nothing to land"
        );

        t.select(600.0);
        let armed = t.snapshot();
        assert_eq!(armed.phase, Phase::Armed);
        let ten_min = armed.wall_end().expect("armed projects from now");
        assert!(
            (ten_min
                .duration_since(SystemTime::now())
                .unwrap()
                .as_secs_f32()
                - 600.0)
                .abs()
                < 2.0
        );

        // Winding the card moves the projection with it.
        t.select(1800.0);
        let half_hour = t.snapshot().wall_end().unwrap();
        assert!(half_hour > ten_min, "a longer selection ends later");

        // Running hands back the real deadline, not a fresh projection.
        t.start();
        let snap = t.snapshot();
        assert_eq!(snap.wall_end(), snap.ends_at);

        // Pausing drops the deadline but keeps answering the question.
        t.pause();
        let held = t.snapshot();
        assert_eq!(held.ends_at, None);
        assert!(held.wall_end().is_some(), "a held timer still projects");
    }

    #[test]
    fn a_scaled_countdown_projects_in_real_time_not_dial_time() {
        // --time-scale 60 burns an hour of dial in a minute of wall clock, and
        // the caption is a wall clock reading.
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 60.0);
        t.select(3600.0);
        let secs = t
            .snapshot()
            .wall_end()
            .unwrap()
            .duration_since(SystemTime::now())
            .unwrap()
            .as_secs_f32();
        assert!((secs - 60.0).abs() < 2.0, "expected ~60 s, got {secs}");
    }

    #[test]
    fn starting_with_nothing_selected_does_nothing() {
        let t = timer();
        t.start();
        assert_eq!(t.snapshot().phase, Phase::Idle);
    }

    #[test]
    fn a_finite_repeat_stops_after_its_last_round() {
        // --rounds is the answer to "I want it to go round, but not forever".
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 60.0);
        t.set_repeat(Some(Repeat {
            work: 60.0,
            rest: None,
            rounds: Some(2),
        }));
        t.start();
        assert_eq!(t.snapshot().round, 1, "rounds are 1-based");

        // Round 2 starts by itself...
        wait_for(&t, HANDOVER.as_secs_f32() + 6.0, |s| {
            s.phase == Phase::Running && s.round == 2
        });
        // ...and then it stops rather than queuing a third.
        let s = wait_for(&t, HANDOVER.as_secs_f32() + 6.0, |s| !s.repeating);
        assert_eq!(s.phase, Phase::Finished);
        assert_eq!(s.round, 2);
    }

    #[test]
    fn a_round_counts_work_plus_its_break_not_each_half() {
        // Counting raw segments made every work session an odd number and read
        // as though the breaks were rounds of their own.
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 60.0);
        t.set_repeat(Some(Repeat {
            work: 60.0,
            rest: Some(60.0),
            rounds: None,
        }));
        t.start();
        assert_eq!(t.snapshot().round, 1);

        // The break belongs to round 1, not round 2.
        let s = wait_for(&t, HANDOVER.as_secs_f32() + 6.0, |s| s.resting);
        assert_eq!(s.round, 1, "the break after work 1 is still round 1");

        // Only the next work segment starts round 2.
        let s = wait_for(&t, HANDOVER.as_secs_f32() + 6.0, |s| {
            !s.resting && s.phase == Phase::Running
        });
        assert_eq!(s.round, 2);
    }

    #[test]
    fn interval_parsing_covers_repeat_and_work_rest() {
        let plain = parse_repeat("25m").unwrap();
        assert_eq!(plain.work, 1500.0);
        assert_eq!(plain.rest, None);

        let pomodoro = parse_repeat("25m/5m").unwrap();
        assert_eq!(pomodoro.work, 1500.0);
        assert_eq!(pomodoro.rest, Some(300.0));

        assert!(parse_repeat("25m/").is_err());
        assert!(parse_repeat("/5m").is_err());
        assert!(parse_repeat("nonsense").is_err());
    }

    /// Poll until `cond` holds, or give up. Interval tests race a real-time
    /// handover against scaled-down segments; fixed sleeps are flaky.
    fn wait_for(t: &Timer, secs: f32, cond: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs_f32(secs);
        loop {
            let s = t.snapshot();
            if cond(&s) {
                return s;
            }
            if Instant::now() > deadline {
                panic!("condition never held; last snapshot {s:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn an_interval_starts_the_next_segment_by_itself() {
        // The point of an interval is that it carries on without you.
        // 60 s at 60x is one real second, comfortably longer than a poll but
        // short next to the real-time handover.
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 60.0);
        t.set_repeat(Some(Repeat {
            work: 60.0,
            rest: None,
            rounds: None,
        }));
        t.start();
        assert_eq!(t.snapshot().phase, Phase::Running);

        wait_for(&t, 4.0, |s| s.phase == Phase::Finished);
        let s = wait_for(&t, HANDOVER.as_secs_f32() + 4.0, |s| {
            s.phase == Phase::Running && s.round >= 2
        });
        assert!(s.repeating);
    }

    #[test]
    fn a_work_rest_interval_alternates_and_is_labelled() {
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 60.0);
        t.set_repeat(Some(Repeat {
            work: 60.0,
            rest: Some(120.0),
            rounds: None,
        }));
        t.start();
        assert!(!t.snapshot().resting);
        assert_eq!(t.snapshot().label(), "FOCUS");

        let s = wait_for(&t, HANDOVER.as_secs_f32() + 6.0, |s| s.resting);
        assert_eq!(s.label(), "BREAK");
        assert_eq!(s.duration, 120.0, "the rest half runs for its own length");
    }

    #[test]
    fn dismissing_a_repeating_timer_gets_you_off_the_treadmill() {
        let t = Timer::new(Audio::silent(), SoundConfig::default(), 400.0);
        t.set_repeat(Some(Repeat {
            work: 10.0,
            rest: None,
            rounds: None,
        }));
        t.start();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(t.snapshot().phase, Phase::Finished);

        t.dismiss();
        let s = t.snapshot();
        assert!(!s.repeating, "dismissing must stop the cycle");
        assert_eq!(s.phase, Phase::Armed);

        // And it must stay stopped rather than restarting after the handover.
        std::thread::sleep(HANDOVER + Duration::from_millis(150));
        assert_eq!(t.snapshot().phase, Phase::Armed);
    }

    #[test]
    fn resetting_also_clears_a_repeat() {
        let t = timer();
        t.set_repeat(Some(Repeat {
            work: 600.0,
            rest: Some(120.0),
            rounds: None,
        }));
        t.reset();
        assert!(!t.snapshot().repeating);
    }

    #[test]
    fn setting_an_interval_arms_it_at_the_work_length() {
        let t = timer();
        t.set_repeat(Some(Repeat {
            work: 1500.0,
            rest: Some(300.0),
            rounds: None,
        }));
        let s = t.snapshot();
        assert_eq!(s.phase, Phase::Armed);
        assert_eq!(s.remaining, 1500.0);
        assert!(s.repeating);
    }

    #[test]
    fn phase_labels_are_distinct() {
        let all = [
            Phase::Idle,
            Phase::Armed,
            Phase::Running,
            Phase::Paused,
            Phase::Finished,
        ];
        let mut seen = std::collections::HashSet::new();
        for p in all {
            assert!(seen.insert(p.label()), "duplicate label {}", p.label());
        }
    }
}
