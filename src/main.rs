#![windows_subsystem = "windows"]
mod app;
mod carga;
mod foto;
mod marcas;
mod origen;

use eframe::egui::{IconData, ViewportBuilder};

fn main() -> eframe::Result {
    let op = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([820.0, 520.0])
            .with_decorations(false)
            .with_has_shadow(true)
            .with_drag_and_drop(true)
            .with_icon(icono()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("Criba", op, Box::new(|cc| Ok(Box::new(app::App::nueva(cc)))))
}

/// Tres fotogramas de la tira: normal, elegida y descartada.
fn icono() -> IconData {
    IconData { rgba: include_bytes!("../icono.rgba").to_vec(), width: 64, height: 64 }
}
