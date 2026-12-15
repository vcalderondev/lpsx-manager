#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio_decode;
mod autofill;
mod backup;
mod disc_audio;
mod eris;
mod health;
mod images;
mod library;
mod migrate;
mod music;
mod ops;
mod seq;
mod services;
mod synth;
mod theme;
mod thumbs;
mod ui;
mod update;
mod xa_audio;

fn main() -> eframe::Result {
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_app_id("dev.lpsx.manager")
        .with_inner_size([1160.0, 780.0])
        .with_min_inner_size([660.0, 480.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        viewport = viewport.with_icon(icon);
    }
    let initial = std::env::args().nth(1).map(std::path::PathBuf::from);

    eframe::run_native(
        "LPSX Manager",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |context| {
            let mut manager = app::Manager::new(&context.egui_ctx);
            if let Some(path) = initial {
                manager.open_path(&context.egui_ctx, path);
            } else {
                manager.open_last_library(&context.egui_ctx);
            }
            Ok(Box::new(manager))
        }),
    )
}
