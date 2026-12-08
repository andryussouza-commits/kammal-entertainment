#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod git_sync;
mod installer;
mod models;
mod storage;
mod version;

use app::{load_window_icon, KammalHubApp};
use eframe::egui;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    installer::cleanup_old_exe();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Kammal Entertainment")
        .with_inner_size([1120.0, 700.0])
        .with_min_inner_size([840.0, 520.0]);

    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Kammal Entertainment",
        options,
        Box::new(|cc| Ok(Box::new(KammalHubApp::new(cc)))),
    )
}
