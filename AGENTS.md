# Working on kairos

A touch focus timer. Single Rust binary, egui/eframe, no runtime assets.

## Ground rules

**The app never talks to the compositor.** No `hyprctl`, no window manipulation,
no placement logic in Rust. Where the window lands is decided entirely by
`install/apps/kairos.conf`. This is not a preference — an app that moves its own
window is broken by design. The only exception is `demo/record.py`, which forces
floating and opacity for the duration of a recording.

**Defaults live in `install/config.toml`, not in source.** `config.rs` includes
that file with `include_str!` and it is also what `make install` seeds. One
source of truth; adding a setting means editing the TOML, not a `Default` impl.

**`scale.rs` is the model, pages only draw it.** Every density level has exactly
60 minor graduations per revolution — that invariant is asserted in tests, and
breaking it makes the card change speed when it rescales. Value↔angle geometry,
level selection and crossfade all belong there.

**Gestures are latched, not re-classified.** `Gesture` in `app.rs` decides once
on press whether a touch is a dial, a swipe or a tap. Deciding per frame is what
made spins turn into page swipes.

## Before calling it done

```
cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test
```

All three must be clean. Tests are headless — they drive egui through
`begin_pass`/`end_pass`, so interaction is testable without a display.

For anything touching the dial, also run it: `cargo run --release -- --hold 90m
--time-scale 60` walks every density threshold in about a minute.

## Notes

- Prefer precise edits over regex/string-replacement scripts; `cargo fmt`
  reflows code and silently breaks pattern-matching edits.
- Keep commit messages about the change, not the tooling that made it.
