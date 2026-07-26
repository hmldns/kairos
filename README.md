# kairos

A focus timer you set by spinning a dial, built for a small always-on
touchscreen. [Hyprland](https://hypr.land) places the window; the colours come
from your [Omarchy](https://omarchy.org) theme. The rules that land it on the
touchscreen at launch ship with it — `make install-hypr`.

![kairos](demo/kairos.gif)

- **Spin to set.** Drag the ring and the scale turns under a fixed pointer;
  whatever sits under it is the time.
- **Built for a touchscreen.** Each region owns one gesture — the ring spins,
  the centre taps to start and holds to reset, everywhere else swipes between
  pages. Targets are finger-sized, and the layout is derived from a single
  measurement so it reads the same at 10 cm as across a full strip.
- **Seconds to days.** 999 hours by default, with no hard ceiling. The card
  coarsens as you wind — minutes, then five minutes, then hours — so the whole
  range is a handful of turns while short timers keep second-level precision.
- **Start, pause, adjust, reset.** Tap the centre to run or hold; a paused
  timer can be re-dialled without losing the time already spent. Holding the
  centre resets, with an arc that shows it coming.
- **Repeats if you want one.** `--repeat 25m/5m --rounds 4` alternates work and
  rest and stops after four. `--start` and `--until` are one-shot.
- **Hard to miss when it ends.** A chime that repeats until you dismiss it, and
  a full-window flash meant to be read from across a room.
- **Sound is synthesised, not sampled.** A detent click per graduation while
  you dial, a deeper one on the labelled ones, and the chime — all generated at
  startup, so there are no audio files.
- **Themed by Omarchy.** It reads the active theme's palette and reloads on
  `omarchy-theme-set`, with no restart. Without Omarchy there is a built-in
  fallback, and any colour can be pinned in the config.
- **One binary.** Fonts are embedded too, so there is nothing else to install.
  Where the window *lands* is a Hyprland window rule rather than something the
  app decides — the rule is shipped, in Omarchy's own per-app layout.

![kairos on the XENEON EDGE](demo/on_edge.jpg)

*Tiled on the strip alongside everything else there, armed at 39 minutes.*

```
make          # or: cargo build --release
make install  # ~/.local/bin, plus a seeded config
make install-hypr   # the window rule
```

Developed against a Corsair XENEON EDGE strip on Hyprland; it is an ordinary
resizable window and runs anywhere.

---

## How the dial works

**The index never moves. The card does.** Drag anywhere inside the circle and
the graduated scale rotates beneath the chevron at twelve o'clock. Whatever sits
under the index is the reading, and the digits in the middle echo it.

### Angular pitch, not "duration = one turn"

The obvious design — map the selected duration onto exactly 360° — makes a full
revolution ambiguous: 0 and *span* land on the same angle, and the card cannot
tell you which one you are looking at.

So kairos uses **a constant angular pitch per density level**, the way real
instrument tape does:

| Reading | minor graduation | major (labelled) | one revolution |
|---|---|---|---|
| > 5 days | 6 h | 1 day | 15 days |
| 24 h – 5 days | 1 h | 6 h | 60 h |
| 6 – 24 h | 15 min | 1 h | 15 h |
| 90 min – 6 h | 5 min | 1 h | 5 h |
| 30 min – 90 min | 1 min | 5 min | 60 min |
| 10–30 min | 30 s | 5 min | 30 min |
| 2–10 min | 10 s | 1 min | 10 min |
| < 2 min | 1 s | 10 s | 60 s |

A running timer therefore keeps moving at a readable rate all the way down
instead of crawling, and the labels stay short: the coarse levels count hours,
so a fourteen-hour run reads `14 HR` rather than `840 MIN`.

The **dial** uses the same ladder but never goes finer than 1 minute — the fine
levels exist so the last minute reads in seconds, and dialling there would need
25 revolutions to set 25 minutes. So everything up to 90 minutes has a flat
1-minute pitch (90 min is 1.5 turns of the finger), and the whole 999-hour
range is under eight.

Every level has exactly **60 minor graduations per revolution** (6° apiece), so
across a density change the tick *spacing* never moves — only what a tick means.
That is what keeps the transition calm.

### The fade window

Wrap-around is hidden because graduation contrast is a function of **screen**
angle, not card angle: full within ±70° of the index, gone by ±150°. The bottom
of the ring is always empty, so the scale reads as tape running past a window
rather than a snake eating its tail. The unit the numbers are in (`MIN` / `SEC`)
is printed in that dead zone, where an instrument would put it.

### Continuous adaptive rescale — but only once it is running

While you are **setting** the duration the card holds the coarsest pitch: one
minute per graduation, one revolution per hour, so 90 minutes is exactly 1.5
turns. That matters because a card that rescales under your finger changes how
many minutes a degree is worth partway through the gesture — and the snap
granularity with it, so the reading stops landing on whole minutes.

The moment you **start** it, the adaptive behaviour takes over. As the remaining
time crosses each threshold the card **crossfades**: outgoing graduations fade
out while incoming ones fade in, and the angular pitch interpolates
geometrically over 600 ms. The scale is always at a readable resolution — the
last minute reads in seconds — and it never snaps.

Starting the timer is itself the first of those transitions, so arming a
25-minute session visibly rescales the card from the hour-per-turn dialling
pitch down to the one that suits 25 minutes.

### Layers

1. **The rotating card** — graduations and their labels, which ride on the disc
   and are upright exactly when they reach the index.
2. **A screen-fixed progress arc** just inside it — plain elapsed/total for the
   whole session, monotonic and unaffected by any rescaling. The card is the
   precision read; this is the glance.
3. **The reading**, as digits, auto-sized to stay clear of the arc.
4. **Status**, and the index marker on top.

---

## Using it

| Gesture | Effect |
|---|---|
| Drag anywhere inside the circle | Rotate the card. One click per graduation. |
| Tap the centre | Start · pause · resume |
| **Hold the centre (0.6 s)** | **Reset.** An arc closes around the hub as you hold, and the status reads `RESET`, so you can see it coming and let go to cancel. |
| Tap anywhere while it is ringing | Dismiss the alarm |
| Swipe left / right | Change page |
| Tap a preset | Winds the dial to that value, clicks and all |

Dragging is capped at `max_minutes` (999 h by default, and there is no hard
ceiling); the index flares when you hit either end. Past the first hour the readout switches to `H:MM:SS`, and if a
run lands on a later date the caption says so — `ENDS 01:19 +1D`.

### Adjusting a session in progress

A **running** timer ignores the ring, so a palm brush cannot rewind a live
countdown. **Pause it** — tap the centre — and the ring goes live again: the
progress arc drops its colour and glow to say it is held, and you can spin the
card to add or remove time, or hold the centre to clear it entirely. Tap the
centre again to resume.

Adjusting a paused session keeps the time you have already **spent**. Take a
25-minute run that is 10 minutes in and slide it from 15 minutes remaining up
to 20, and it becomes a 30-minute session that is 10 minutes done — the
progress arc does not jump backwards as though the work had been undone.

Keyboard equivalents (`←` `→` `space` `esc`) exist so it is testable without
touching the panel.

### Pages

- **Clock** — the idle home. Time, date, and a silent seconds ring using the
  same card renderer at one revolution per minute. A running timer stays
  visible here.
- **Dial** — everything above.
- **Presets** — 5 / 10 / 15 / 25 / 45 / 60 / 90, two columns narrow, four wide.

---

## Sound

Everything is generated procedurally — no samples.

| Sound | What it is |
|---|---|
| Detent | 2 ms filtered noise transient + a 2.2 kHz resonant sine, 8 ms total. **Two detuned variants alternate** so a fast drag stays discrete instead of fusing into a buzz. |
| Major detent | Same shape at 1.2 kHz, 14 ms, a touch louder — the notch on a labelled graduation. |
| Tick | Soft 1.1 kHz, 12 ms, once a second while running. **Off by default** — set `tick_while_running = true` to enable. |
| Alarm | Three rising tones (880 / 1174 / 1568 Hz), repeating every 2 s until dismissed. |

Playback lives on its own thread that owns the device. If there is no audio
output, or the queue backs up, kairos runs silent rather than stalling a frame.

On finish it also **flashes the whole window** — an accent pulse plus an
expanding shockwave ring, sized to be read across a room.

---

## Configuration

Three layers, each overriding the one before, **deep-merged as TOML** so a file
that sets one key keeps everything underneath it:

| | |
|---|---|
| built-in defaults | compiled in, so it runs with no files at all |
| `/etc/kairos/config.toml` | machine-wide — what `make install-system` writes |
| `~/.config/kairos/config.toml` | yours; seeded on first run, never overwritten |
| command-line flags | last word |

`kairos --print-config` prints the result of the merge, and `--config PATH`
substitutes a different user layer. Every key is optional.

```toml
[window]
# The only window property kairos sets for itself. WHERE it lands is a window
# rule — see below.
width  = 444          # logical px; ~100 mm on a 180 DPI panel at scale 1.6
height = 450

[sound]
mute   = false
volume = 0.8          # master; each sound has its own gain on top
tick_while_running = false

[theme]
follow_omarchy = true # and hot-reloads on omarchy-theme-set
# accent = "#8FECD5"  # any explicit colour wins over the theme

[dial]
max_minutes = 59940                            # 999 h; no hard ceiling
presets     = [5, 10, 15, 25, 45, 60, 90, 120]
idle_fps    = 10.0                             # frame rate when nothing runs
```

The shipped file at `install/config.toml` is both the commented template you
get on first run *and* the one compiled into the binary, so the documented
defaults and the real ones cannot drift.

### Theming

If `~/.config/omarchy/current/theme/colors.toml` exists, kairos reads its
palette and **hot-reloads when you switch themes** — no restart. Any explicit
colour in `[theme]` overrides it, and there is a built-in fallback so it looks
right with no Omarchy install.

### Window placement

**kairos does not place itself.** It asks for an initial surface size and
nothing more — no monitor, no workspace, no position, and it never invokes
`hyprctl`. Where the window lands belongs to the compositor:

```
~/.config/hypr/apps/kairos.conf      # make install-hypr
```

That file follows Omarchy's own per-app layout and is sourced from your
`windows.conf`. It ships with the tiled rule active and the floating variant
commented out. Rules there apply when the window is mapped, so there is no race
and no polling — an earlier version did this from inside the app and needed a
3-second retry loop to fight the same race twice.

One limit worth knowing: Hyprland can pin a *floating* window exactly, but has
no rule for where a **tiled** window sits in the row — the dwindle layout splits
whichever window has focus. If you want a position you can predict, use the
floating block in that file.

---

## Command line

```
TIMER    --start <25m|90s|1h>    one-shot countdown
         --hold  <25m>           armed and waiting; tap the centre to run
         --until <HH:MM>         one-shot, ending at a wall-clock time
         --repeat <25m|25m/5m>   goes round again
         --rounds <N>            ...this many times, then stops
         --page <clock|dial|presets>

WINDOW   --size <WxH>            initial size only; placement is a window rule

CONFIG   --config <PATH>         use this file as the user layer
         --print-config          print the effective merged config and exit

DEBUG    --time-scale <N>        --test-sound <click|major|tick|chime>
```

### One-shot or repeating

`--start 25m` and `--until 14:30` are ordinary countdowns — they run once and
stop. Only `--repeat` loops:

```bash
kairos --start 25m                    # a normal timer
kairos --hold 25m                     # armed; tap the centre when ready
kairos --until 14:30                  # ...ending at a wall-clock time
kairos --repeat 25m                   # round and round until you tap it
kairos --repeat 25m/5m --rounds 4     # four pomodoros, then stop
```

A **round** is one work segment plus the break after it, so `BREAK ·2/4` means
you are in the break belonging to the second of four. The trailing break is
skipped — it exists to separate work sessions, and there is nothing after the
last one. Each segment starts itself three seconds after the alarm; tapping
during that handover gets you off the treadmill.

`--time-scale 60` is the useful one: it walks **every graduation density and
its crossfade in about 90 seconds** instead of an hour and a half. Ticks are
suppressed above 4× so the speed-up does not become a machine gun.

A running timer is persisted to `~/.local/state/kairos/state.json` and resumed
on restart. If it expired while kairos was down it only rings if that happened
in the last minute — resurrecting an hours-old alarm is just noise. An explicit
`--start` always overrides whatever was saved.

---

## Layout

One rule: `u = min(width, height)`, and every radius, stroke and font size is a
fraction of it. The same code renders from ~230 px up to the full 1600×450
strip.

- Below a 1.25 aspect ratio (the 444×450 case) everything is one centred stack.
- Past it the dial takes a square and a readout column appears beside it, with
  the pair centred so a very wide window does not strand the text.
- Labels are culled by available arc length before they can collide.
- Under 260 px the secondary text drops away and the dial carries on alone.

Frame rate follows what is happening: continuous while anything moves,
`idle_fps` (default 10) on the clock page otherwise.

---

## Layout of the source

| File | |
|---|---|
| `scale.rs` | The card: density levels, angle↔value mapping, crossfade, drag accumulation. **The part that matters.** |
| `paint.rs` | Vector primitives and the `Metrics` sizing rule. |
| `pages/dial.rs` | The dial page and all its interaction. |
| `pages/clock.rs`, `pages/presets.rs` | The other two pages. |
| `timer.rs` | State machine and the background driver thread. |
| `audio.rs` | Procedural synthesis and the audio thread. |
| `theme.rs` | Palette and Omarchy hot-reload. |
| `app.rs` | Carousel, gesture routing, repaint policy. |

`cargo test` covers the scale geometry, the timer state machine, sound buffer
shape, layout invariants, argument parsing and window matching.
