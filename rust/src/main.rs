#![cfg_attr(windows, windows_subsystem = "windows")]

//! Music Tools на Rust: окно egui, общий config.json с Python-версией.

mod bundled;
mod covers;
mod download;
mod env;
mod gain;
mod gui;
mod i18n;
mod ipod;
mod job;
mod meta;
mod rename;
mod retag;
mod settings;
mod tags;
mod tools;
mod updates;
mod windows_eject;
mod workflows;

fn main() -> eframe::Result<()> {
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 740.0])
        .with_min_inner_size([980.0, 640.0])
        .with_title("Music Tools");
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Music Tools",
        options,
        Box::new(|cc| Ok(Box::new(gui::App::new(cc)))),
    )
}

fn load_icon() -> Option<eframe::egui::viewport::IconData> {
    let image = image::load_from_memory(include_bytes!("../../icon.ico")).ok()?;
    let rgba = image.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    Some(eframe::egui::viewport::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}
