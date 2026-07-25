//! Procedural sound. No assets — every sound is generated from arithmetic at
//! startup into a small PCM buffer and then mixed on demand.
//!
//! Playback lives on its own thread that owns the output device, fed by a
//! channel. Nothing here can block or stutter the render loop: if the audio
//! device is missing or the queue is full, sends fail silently and the UI
//! carries on.

use std::num::NonZero;
use std::sync::mpsc::{sync_channel, SyncSender};

use rodio::source::Source as _;

use crate::config::SoundConfig;

const RATE: u32 = 48_000;

/// Long enough that a fast drag never drops a detent, short enough that a
/// backlog can't build into an audible smear if the device stalls.
const QUEUE: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// Detent: one per minor graduation crossing the index while dialing.
    ClickMinor,
    /// The deeper notch on a labelled graduation.
    ClickMajor,
    /// Once per second while a timer runs.
    Tick,
    /// The alarm.
    Chime,
}

/// Handle held by the UI. Cloneable senders let the timer thread ring the
/// alarm directly without going through the render loop.
#[derive(Clone)]
pub struct Audio {
    tx: Option<SyncSender<Sound>>,
}

impl Audio {
    pub fn new(cfg: SoundConfig) -> Self {
        let (tx, rx) = sync_channel::<Sound>(QUEUE);

        let spawned = std::thread::Builder::new()
            .name("kairos-audio".into())
            .spawn(move || {
                let mut handle = match rodio::DeviceSinkBuilder::open_default_sink() {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("kairos: no audio output ({e}); running silent");
                        // Drain so senders never block on a full queue.
                        for _ in rx {}
                        return;
                    }
                };
                // rodio otherwise writes a notice to stderr when the sink is
                // dropped at exit, which is just noise for a GUI app.
                handle.log_on_drop(false);
                let mixer = handle.mixer();
                let bank = Bank::new();

                for sound in rx {
                    let gain = cfg.gain_for(sound);
                    if gain <= 0.0 {
                        continue;
                    }
                    mixer.add(bank.source(sound).amplify(gain));
                }
            });

        match spawned {
            Ok(_) => Self { tx: Some(tx) },
            Err(e) => {
                eprintln!("kairos: could not start audio thread ({e}); running silent");
                Self { tx: None }
            }
        }
    }

    /// A handle that never plays anything, for tests and headless paths.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn silent() -> Self {
        Self { tx: None }
    }

    /// Fire and forget. Dropping a click under load is better than stalling
    /// the frame that drew it.
    pub fn play(&self, sound: Sound) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(sound);
        }
    }
}

impl SoundConfig {
    fn gain_for(&self, sound: Sound) -> f32 {
        if self.mute {
            return 0.0;
        }
        let per = match sound {
            Sound::ClickMinor => self.click_minor,
            Sound::ClickMajor => self.click_major,
            Sound::Tick => self.tick,
            Sound::Chime => self.chime,
        };
        (self.volume * per).clamp(0.0, 4.0)
    }
}

/// Pre-rendered PCM for every sound, built once on the audio thread.
struct Bank {
    /// Two detents with slightly different pitch and decay. Alternating them
    /// stops a fast drag from sounding like a machine gun — identical repeats
    /// at short intervals fuse into a buzz, detuned ones stay discrete.
    click_minor: [Vec<f32>; 2],
    click_major: Vec<f32>,
    tick: Vec<f32>,
    chime: Vec<f32>,
    next_variant: std::cell::Cell<usize>,
}

impl Bank {
    fn new() -> Self {
        Self {
            click_minor: [
                click(0.008, 2200.0, 0.0025, 0.45, 0.9),
                click(0.008, 2320.0, 0.0022, 0.45, 0.9),
            ],
            click_major: click(0.014, 1200.0, 0.0045, 0.35, 1.35),
            tick: click(0.012, 1100.0, 0.0030, 0.18, 1.0),
            chime: chime(),
            next_variant: std::cell::Cell::new(0),
        }
    }

    fn source(&self, sound: Sound) -> rodio::buffer::SamplesBuffer {
        let data = match sound {
            Sound::ClickMinor => {
                let i = self.next_variant.get();
                self.next_variant.set(1 - i);
                self.click_minor[i].clone()
            }
            Sound::ClickMajor => self.click_major.clone(),
            Sound::Tick => self.tick.clone(),
            Sound::Chime => self.chime.clone(),
        };
        rodio::buffer::SamplesBuffer::new(
            NonZero::new(1u16).unwrap(),
            NonZero::new(RATE).unwrap(),
            data,
        )
    }
}

/// Deterministic white noise. A real RNG would be overkill for 96 samples,
/// and determinism means the click sounds identical every time.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        // xorshift32
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// A mechanical detent: a noise transient for the *impact*, a fast-decaying
/// resonant sine for the *body*, and a short fade so the buffer never ends on
/// a discontinuity (which would be an audible pop of its own).
///
/// * `dur` — total length in seconds
/// * `freq` — resonant frequency
/// * `tau` — exponential decay constant
/// * `noise_mix` — how much of the attack is broadband
/// * `gain` — pre-config amplitude
fn click(dur: f32, freq: f32, tau: f32, noise_mix: f32, gain: f32) -> Vec<f32> {
    let n = (dur * RATE as f32) as usize;
    let mut out = Vec::with_capacity(n);
    let mut noise = Noise(0x1234_5678);
    // One-pole lowpass on the noise, so the transient is a "tick" not a "tss".
    let mut lp = 0.0f32;
    let lp_a = 0.35;
    // The broadband part only covers the first couple of milliseconds.
    let noise_len = (0.002 * RATE as f32) as usize;
    // A 0.3 ms raised-cosine attack. Still perceptually instantaneous, but it
    // starts from true zero — otherwise the buffer opens on a DC step, which
    // is its own broadband transient stacked on top of the intended one.
    let attack_n = ((0.0003 * RATE as f32) as usize).max(1);

    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let env = (-t / tau).exp();

        let body = (t * freq * std::f32::consts::TAU).sin();

        let transient = if i < noise_len {
            let raw = noise.next();
            lp += lp_a * (raw - lp);
            // Its own much faster envelope: this is the strike, not the ring.
            lp * (1.0 - i as f32 / noise_len as f32)
        } else {
            0.0
        };

        let attack = if i < attack_n {
            0.5 - 0.5 * (std::f32::consts::PI * i as f32 / attack_n as f32).cos()
        } else {
            1.0
        };

        let mut s = ((1.0 - noise_mix) * body + noise_mix * transient) * env * attack * gain;

        // Taper the last 10% to zero so the buffer boundary is silent.
        let tail = n as f32 * 0.1;
        if (i as f32) > n as f32 - tail {
            s *= (n - i) as f32 / tail;
        }
        out.push(s * 0.5);
    }
    out
}

/// The alarm: three rising tones with a soft attack, each with a touch of
/// second harmonic for body. One pass of this is repeated by the caller until
/// the alarm is dismissed.
fn chime() -> Vec<f32> {
    const TONES: [f32; 3] = [880.0, 1174.0, 1568.0];
    const TONE: f32 = 0.12;
    const GAP: f32 = 0.06;

    let tone_n = (TONE * RATE as f32) as usize;
    let gap_n = (GAP * RATE as f32) as usize;
    let attack_n = (0.005 * RATE as f32) as usize;
    // The decay alone is still ~-31 dBFS when the tone's slot runs out, so
    // each tone gets a release ramp. Without it every tone ends on a step —
    // and since the alarm repeats until dismissed, that becomes a recurring
    // tick riding on top of the chime.
    let release_n = (0.010 * RATE as f32) as usize;

    let mut out = Vec::with_capacity((tone_n + gap_n) * TONES.len());
    for (k, freq) in TONES.iter().enumerate() {
        for i in 0..tone_n {
            let t = i as f32 / RATE as f32;
            // Raised-cosine attack, exponential decay, cosine release.
            let attack = if i < attack_n {
                0.5 - 0.5 * (std::f32::consts::PI * i as f32 / attack_n as f32).cos()
            } else {
                1.0
            };
            let release = if i >= tone_n - release_n {
                let r = (tone_n - i) as f32 / release_n as f32;
                0.5 - 0.5 * (std::f32::consts::PI * r).cos()
            } else {
                1.0
            };
            let env = attack * release * (-t / 0.05).exp();
            let s = (t * freq * std::f32::consts::TAU).sin()
                + 0.22 * (t * freq * 2.0 * std::f32::consts::TAU).sin();
            out.push(s * env * 0.32);
        }
        // No gap after the last tone; the repeat interval provides the rest.
        if k + 1 < TONES.len() {
            out.extend(std::iter::repeat_n(0.0, gap_n));
        }
    }
    out
}

/// Total length of the chime, so the caller knows how long a pass lasts.
pub fn chime_duration() -> std::time::Duration {
    std::time::Duration::from_secs_f32(0.12 * 3.0 + 0.06 * 2.0)
}

/// `--test-sound`: play one sound on its own and wait for it to finish.
pub fn audition(name: &str, cfg: &SoundConfig) -> anyhow::Result<()> {
    let sound = match name {
        "click" | "minor" => Sound::ClickMinor,
        "major" => Sound::ClickMajor,
        "tick" => Sound::Tick,
        "chime" | "alarm" => Sound::Chime,
        other => anyhow::bail!("unknown sound {other:?}; try click, major, tick or chime"),
    };

    let audio = Audio::new(cfg.clone());
    // A run of detents is the only way to judge whether the alternating
    // variants actually work, so audition clicks as a burst.
    match sound {
        Sound::ClickMinor | Sound::ClickMajor | Sound::Tick => {
            for _ in 0..12 {
                audio.play(sound);
                std::thread::sleep(std::time::Duration::from_millis(90));
            }
        }
        Sound::Chime => {
            audio.play(sound);
            std::thread::sleep(chime_duration());
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(buf: &[f32]) -> f32 {
        buf.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn buffers_are_the_requested_length() {
        let c = click(0.008, 2200.0, 0.0025, 0.45, 0.9);
        assert_eq!(c.len(), (0.008 * RATE as f32) as usize);

        // Three tones and the two gaps between them.
        let tone = (0.12 * RATE as f32) as usize;
        let gap = (0.06 * RATE as f32) as usize;
        assert_eq!(chime().len(), tone * 3 + gap * 2);
        assert_eq!(
            chime().len(),
            (chime_duration().as_secs_f32() * RATE as f32).round() as usize
        );
    }

    #[test]
    fn nothing_clips() {
        // Clipping in a click reads as a crunch, and these are played dozens
        // of times a second while dialing.
        for b in [
            click(0.008, 2200.0, 0.0025, 0.45, 0.9),
            click(0.014, 1200.0, 0.0045, 0.35, 1.35),
            click(0.012, 1100.0, 0.0030, 0.18, 1.0),
            chime(),
        ] {
            assert!(peak(&b) <= 1.0, "peak {} exceeds full scale", peak(&b));
        }
    }

    #[test]
    fn buffers_start_and_end_at_silence() {
        // A non-zero first or last sample is a click on top of the click.
        for b in [click(0.008, 2200.0, 0.0025, 0.45, 0.9), chime()] {
            assert!(b[0].abs() < 1e-3, "starts at {}", b[0]);
            assert!(b[b.len() - 1].abs() < 1e-3, "ends at {}", b[b.len() - 1]);
        }
    }

    #[test]
    fn click_decays_monotonically_in_energy() {
        let b = click(0.014, 1200.0, 0.0045, 0.35, 1.35);
        let third = b.len() / 3;
        let e = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>();
        assert!(e(&b[..third]) > e(&b[third..2 * third]));
        assert!(e(&b[third..2 * third]) > e(&b[2 * third..]));
    }

    #[test]
    fn detent_variants_are_actually_different() {
        let bank = Bank::new();
        assert_ne!(bank.click_minor[0], bank.click_minor[1]);
    }

    #[test]
    fn variants_alternate_across_plays() {
        let bank = Bank::new();
        assert_eq!(bank.next_variant.get(), 0);
        let _ = bank.source(Sound::ClickMinor);
        assert_eq!(bank.next_variant.get(), 1);
        let _ = bank.source(Sound::ClickMinor);
        assert_eq!(bank.next_variant.get(), 0);
    }

    #[test]
    fn mute_silences_everything() {
        let cfg = SoundConfig {
            mute: true,
            ..Default::default()
        };
        for s in [
            Sound::ClickMinor,
            Sound::ClickMajor,
            Sound::Tick,
            Sound::Chime,
        ] {
            assert_eq!(cfg.gain_for(s), 0.0);
        }
    }

    #[test]
    fn master_volume_scales_each_sound() {
        let cfg = SoundConfig {
            volume: 0.5,
            tick: 0.2,
            ..Default::default()
        };
        assert!((cfg.gain_for(Sound::Tick) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_silent_handle_never_panics() {
        let a = Audio::silent();
        a.play(Sound::Chime);
    }

    #[test]
    fn noise_is_bounded_and_not_constant() {
        let mut n = Noise(1);
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for _ in 0..1000 {
            let v = n.next();
            assert!((-1.0..=1.0).contains(&v));
            min = min.min(v);
            max = max.max(v);
        }
        assert!(max - min > 1.0, "noise barely moved");
    }
}
