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

    let (renderer, wgpu_options, startup_summary) = select_renderer_options(&args);
    write_startup_log(&startup_summary);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("CRP-Optimizer - Cartier RP")
        .with_inner_size([1120.0, 760.0])
        .with_min_inner_size([900.0, 620.0]);

    if let Some(icon) = load_brand_viewport_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer,
        wgpu_options,
        ..Default::default()
    };

    eframe::run_native(
        "CRP-Optimizer",
        options,
        Box::new(|cc| Ok(Box::new(OptimizerApp::new(cc)))),
    )
}

fn parse_renderer_override(args: &[String]) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--renderer=") {
            return Some(value.trim().to_ascii_lowercase());
        }
        if arg == "--renderer" {
            if let Some(value) = iter.next() {
                return Some(value.trim().to_ascii_lowercase());
            }
        }
    }
    std::env::var("CRP_OPTIMIZER_RENDERER")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

fn wgpu_config_for(backends: eframe::wgpu::Backends) -> eframe::egui_wgpu::WgpuConfiguration {
    eframe::egui_wgpu::WgpuConfiguration {
        supported_backends: backends,
        power_preference: eframe::wgpu::PowerPreference::LowPower,
        present_mode: eframe::wgpu::PresentMode::Fifo,
        ..Default::default()
    }
}

fn probe_hardware_adapters(backends: eframe::wgpu::Backends) -> Vec<String> {
    use eframe::wgpu::{DeviceType, Instance, InstanceDescriptor};

    let instance = Instance::new(InstanceDescriptor {
        backends,
        ..Default::default()
    });
    instance
        .enumerate_adapters(backends)
        .into_iter()
        .filter_map(|adapter| {
            let info = adapter.get_info();
            if matches!(
                info.device_type,
                DeviceType::IntegratedGpu | DeviceType::DiscreteGpu
            ) {
                Some(format!(
                    "{} ({:?}, {:?})",
                    info.name, info.device_type, info.backend
                ))
            } else {
                None
            }
        })
        .collect()
}

/// Probes native GPU backends before creating the winit EventLoop (winit allows only one
/// EventLoop per process). On Windows hybrid laptops (AMD/Intel iGPU + NVIDIA dGPU),
/// DX12 with LowPower selects the display-connected GPU using native DXGI Flip-Model,
/// avoiding black windows seen with WGL OpenGL ICD switching.
fn select_renderer_options(
    args: &[String],
) -> (eframe::Renderer, eframe::egui_wgpu::WgpuConfiguration, String) {
    use eframe::wgpu::Backends;

    let override_mode = parse_renderer_override(args);
    match override_mode.as_deref() {
        Some("glow") | Some("gl") | Some("opengl") => {
            return (
                eframe::Renderer::Glow,
                eframe::egui_wgpu::WgpuConfiguration::default(),
                "renderer=glow (override)".to_string(),
            );
        }
        Some("dx12") | Some("d3d12") if cfg!(windows) => {
            let adapters = probe_hardware_adapters(Backends::DX12);
            return (
                eframe::Renderer::Wgpu,
                wgpu_config_for(Backends::DX12),
                format!("renderer=wgpu-dx12 (override) adapters=[{}]", adapters.join("; ")),
            );
        }
        Some("vulkan") | Some("vk") => {
            let adapters = probe_hardware_adapters(Backends::VULKAN);
            return (
                eframe::Renderer::Wgpu,
                wgpu_config_for(Backends::VULKAN),
                format!(
                    "renderer=wgpu-vulkan (override) adapters=[{}]",
                    adapters.join("; ")
                ),
            );
        }
        _ => {}
    }

    #[cfg(windows)]
    {
        let dx12 = probe_hardware_adapters(Backends::DX12);
        if !dx12.is_empty() {
            return (
                eframe::Renderer::Wgpu,
                wgpu_config_for(Backends::DX12),
                format!("renderer=wgpu-dx12 (auto) adapters=[{}]", dx12.join("; ")),
            );
        }
        let vk = probe_hardware_adapters(Backends::VULKAN);
        if !vk.is_empty() {
            return (
                eframe::Renderer::Wgpu,
                wgpu_config_for(Backends::VULKAN),
                format!("renderer=wgpu-vulkan (auto) adapters=[{}]", vk.join("; ")),
            );
        }
        (
            eframe::Renderer::Glow,
            eframe::egui_wgpu::WgpuConfiguration::default(),
            "renderer=glow (auto fallback: no DX12/Vulkan hardware adapter found)".to_string(),
        )
    }

    #[cfg(not(windows))]
    {
        (
            eframe::Renderer::Glow,
            eframe::egui_wgpu::WgpuConfiguration::default(),
            "renderer=glow (non-windows default)".to_string(),
        )
    }
}

fn write_startup_log(summary: &str) {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    let dir = if cfg!(target_os = "linux") {
        crp_optimizer::paths::AppPaths::resolve().root
    } else {
        let Some(base) = dirs::data_local_dir() else {
            return;
        };
        base.join("CartierRP").join("Optimizer")
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("startup.log");
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{ts}] v{} {summary}", env!("CARGO_PKG_VERSION"));
    }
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
