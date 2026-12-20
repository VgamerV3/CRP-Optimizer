#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use crp_optimizer::ui::app::OptimizerApp;
use crp_optimizer::ui::theme::load_brand_viewport_icon;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == crp_optimizer::system::drivers::DRIVER_HELPER_FLAG {
        crp_optimizer::system::drivers::run_detached_driver_job(std::path::Path::new(&args[2]));
        return Ok(());
    }

    env_logger::init();
    acquire_single_instance_mutex();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("CRP-Optimizer - Cartier RP")
        .with_inner_size([1120.0, 760.0])
        .with_min_inner_size([900.0, 620.0]);

    if let Some(icon) = load_brand_viewport_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "CRP-Optimizer",
        options,
        Box::new(|cc| Ok(Box::new(OptimizerApp::new(cc)))),
    )
}

/// Acquires a named Windows mutex (`Global\CartierRP_Optimizer_Mutex`) so the Inno Setup 6
/// installer detects running instances cleanly during upgrades or uninstalls.
#[cfg(windows)]
fn acquire_single_instance_mutex() {
    use std::ptr;
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = "Global\\CartierRP_Optimizer_Mutex\0"
        .encode_utf16()
        .collect();
    unsafe {
        // Intentionally held for the entire lifetime of the process; Windows closes the handle on exit.
        let _handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
    }
}

#[cfg(not(windows))]
fn acquire_single_instance_mutex() {}
