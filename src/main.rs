#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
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
mod services;
mod synth;
mod theme;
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

    eframe::run_native(
        "LPSX Manager",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|context| Ok(Box::new(app::Manager::new(&context.egui_ctx)))),
    )
}
