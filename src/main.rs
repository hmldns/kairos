//! kairos — a touch focus timer with a rotating graduated dial.
//!
//! Built for a small always-on touchscreen. See `README.md` for the design,
//! and `src/scale.rs` for the part that matters.

mod app;
mod audio;
mod cli;
mod config;
mod pages;
mod paint;
mod scale;
mod theme;
mod timer;

use cli::Parsed;

fn main() -> anyhow::Result<()> {
    let args = match cli::parse(std::env::args())? {
        Parsed::Print(text) => {
            print!("{text}");
            return Ok(());
        }
        Parsed::Run(a) => *a,
    };

    let mut cfg = config::Config::load(args.config.as_deref());
    args.merge_into(&mut cfg);

    if args.print_config {
        print!("{}", cfg.to_toml());
        return Ok(());
    }

    if let Some(name) = &args.test_sound {
        return audio::audition(name, &cfg.sound);
    }

    let viewport = egui::ViewportBuilder::default()
        // Hyprland matches window rules on this.
        .with_app_id("kairos")
        .with_title("kairos")
        .with_inner_size([cfg.window.width, cfg.window.height])
        // The dial stops being dialable much below this.
        .with_min_inner_size([220.0, 220.0]);

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "kairos",
        options,
        Box::new(move |cc| Ok(Box::new(app::KairosApp::new(cc, cfg, &args)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
