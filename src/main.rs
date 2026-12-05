#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod git_sync;
mod installer;
mod models;
mod storage;
mod version;

use app::KammalHubApp;
use eframe::egui;

fn main() -> eframe::Result<()> {
    installer::cleanup_old_exe();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kammal Entertainment")
            .with_inner_size([960.0, 660.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Kammal Entertainment",
        options,
        Box::new(|cc| Ok(Box::new(KammalHubApp::new(cc)))),
    )
}
