#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod file_dialog;
mod i18n;
mod logging;
mod mcp;
mod mongo;
mod ui;
mod uri_util;

use std::path::Path;
use std::sync::Arc;

use app::RumoApp;
use ui::logo::{build_rumo_app_icon, export_logo_png};
use ui::theme::configure_fonts;

fn main() -> eframe::Result<()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--export-icon") {
        let out_path = args.next().unwrap_or_else(|| "Rumo-1024.png".to_string());
        if let Err(e) = export_logo_png(Path::new(&out_path), 1024) {
            eprintln!("Export icon failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    logging::init_logging();
    tracing::info!("Starting Rumo");

    let system_lang = i18n::detect_system_language();
    let title = system_lang.t("Rumo - MongoDB 客户端", "Rumo - MongoDB Client");
    let app_icon = Arc::new(build_rumo_app_icon());

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id("Rumo")
            .with_icon(Arc::clone(&app_icon))
            .with_inner_size([1320.0, 840.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Rumo",
        native_options,
        Box::new(move |cc| {
            configure_fonts(&cc.egui_ctx);
            Ok(Box::new(RumoApp::new(cc, system_lang, app_icon)))
        }),
    )
}
