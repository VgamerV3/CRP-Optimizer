use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sysinfo::System;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Unknown,
}

impl GpuVendor {
    pub fn from_model_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("rtx") || lower.contains("gtx") || lower.contains("quadro") {
            GpuVendor::Nvidia
        } else if lower.contains("amd") || lower.contains("radeon") || lower.contains("rx ") {
            GpuVendor::Amd
        } else if lower.contains("intel") || lower.contains("iris") || lower.contains("uhd") || lower.contains("arc ") {
            GpuVendor::Intel
        } else {
            GpuVendor::Unknown
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Amd => "AMD",
            GpuVendor::Intel => "Intel",
            GpuVendor::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridCpuLayout {
    pub is_hybrid: bool,
    pub p_core_cpu_set_ids: Vec<u32>,
    pub e_core_cpu_set_ids: Vec<u32>,
    pub p_core_logical_count: usize,
    pub e_core_logical_count: usize,
}

impl HybridCpuLayout {
    /// Classifies `(cpu_set_id, efficiency_class)` tuples returned by Windows
    /// `GetSystemCpuSetInformation`.
    /// On Windows 10/11 hybrid processors (such as Intel 12th/13th/14th gen Core),
    /// a higher `EfficiencyClass` indicates Performance cores (P-cores) and a lower
    /// `EfficiencyClass` indicates Efficiency cores (E-cores).
    pub fn from_cpu_sets(entries: &[(u32, u8)]) -> Self {
        if entries.is_empty() {
            return Self {
                is_hybrid: false,
                p_core_cpu_set_ids: Vec::new(),
                e_core_cpu_set_ids: Vec::new(),
                p_core_logical_count: 0,
                e_core_logical_count: 0,
            };
        }

        let min_class = entries.iter().map(|(_, c)| *c).min().unwrap_or(0);
        let max_class = entries.iter().map(|(_, c)| *c).max().unwrap_or(0);

        if min_class == max_class {
            let all: Vec<u32> = entries.iter().map(|(id, _)| *id).collect();
            let count = all.len();
            return Self {
                is_hybrid: false,
                p_core_cpu_set_ids: all,
                e_core_cpu_set_ids: Vec::new(),
                p_core_logical_count: count,
                e_core_logical_count: 0,
            };
        }

        let mut p_ids = Vec::new();
        let mut e_ids = Vec::new();
        for (id, eff) in entries {
            if *eff == max_class {
                p_ids.push(*id);
            } else {
                e_ids.push(*id);
            }
        }
        let p_len = p_ids.len();
        let e_len = e_ids.len();

        Self {
            is_hybrid: !p_ids.is_empty() && !e_ids.is_empty(),
            p_core_cpu_set_ids: p_ids,
            e_core_cpu_set_ids: e_ids,
            p_core_logical_count: p_len,
            e_core_logical_count: e_len,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemInfo {
    pub os_name: String,
    pub os_build: String,
    pub cpu_model: String,
    pub logical_cores: usize,
    pub physical_cores: usize,
    pub hybrid_cpu: HybridCpuLayout,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub gpu_model: String,
    pub gpu_vendor: GpuVendor,
    pub gpu_vram_mb: u64,
    pub has_touchscreen: bool,
    pub is_admin: bool,
    pub hwid: String,
}

impl SystemInfo {
    pub fn detect() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();

        let os_name = System::long_os_version()
            .or_else(System::name)
            .unwrap_or_else(|| "Unknown OS".into());
        let os_build = detect_os_build().unwrap_or_else(|| {
            System::os_version().unwrap_or_else(|| "unknown".into())
        });

        let cpu_model = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown CPU".into());

        let logical_cores = sys.cpus().len().max(1);
        let physical_cores = sys.physical_core_count().unwrap_or(logical_cores);

        let hybrid_cpu = detect_hybrid_cpu_layout(logical_cores);

        let total_ram_mb = sys.total_memory() / (1024 * 1024);
        let available_ram_mb = sys.available_memory() / (1024 * 1024);

        let (gpu_model, gpu_vram_mb) = detect_primary_gpu();
        let gpu_vendor = GpuVendor::from_model_name(&gpu_model);

        let has_touchscreen = detect_touchscreen();
        let is_admin = detect_is_admin();
        let hwid = compute_hwid(&cpu_model);

        Self {
            os_name,
            os_build,
            cpu_model,
            logical_cores,
            physical_cores,
            hybrid_cpu,
            total_ram_mb,
            available_ram_mb,
            gpu_model,
            gpu_vendor,
            gpu_vram_mb,
            has_touchscreen,
            is_admin,
            hwid,
        }
    }

    pub fn cpu_topology_summary(&self) -> String {
        if self.hybrid_cpu.is_hybrid {
            format!(
                "{} fire de executie ({} P-core / {} E-core)",
                self.logical_cores,
                self.hybrid_cpu.p_core_logical_count,
                self.hybrid_cpu.e_core_logical_count
            )
        } else {
            format!(
                "{} nuclee / {} fire de executie (uniform)",
                self.physical_cores, self.logical_cores
            )
        }
    }
}

pub fn hash_hwid_parts(machine_guid: &str, cpu_model: &str, board_or_disk: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"crp-optimizer-hwid-v1|");
    hasher.update(machine_guid.trim().as_bytes());
    hasher.update(b"|");
    hasher.update(cpu_model.trim().as_bytes());
    hasher.update(b"|");
    hasher.update(board_or_disk.trim().as_bytes());
    hex::encode(hasher.finalize())
}

fn compute_hwid(cpu_model: &str) -> String {
    let machine_guid = read_machine_guid().unwrap_or_else(|| "unknown-machine".into());
    let board_id = read_baseboard_fingerprint().unwrap_or_else(|| "unknown-board".into());
    hash_hwid_parts(&machine_guid, cpu_model, &board_id)
}

#[cfg(windows)]
fn detect_os_build() -> Option<String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let cv = hklm
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
        .ok()?;
    let build: String = cv.get_value("CurrentBuildNumber").ok()?;
    let ubr: u32 = cv.get_value("UBR").unwrap_or(0);
    if ubr > 0 {
        Some(format!("{}.{}", build, ubr))
    } else {
        Some(build)
    }
}

#[cfg(not(windows))]
fn detect_os_build() -> Option<String> {
    System::kernel_version()
}

#[cfg(windows)]
fn read_machine_guid() -> Option<String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let crypto = hklm.open_subkey("SOFTWARE\\Microsoft\\Cryptography").ok()?;
    crypto.get_value("MachineGuid").ok()
}

#[cfg(not(windows))]
fn read_machine_guid() -> Option<String> {
    std::fs::read_to_string("/etc/machine-id")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(windows)]
fn read_baseboard_fingerprint() -> Option<String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let bios = hklm.open_subkey("HARDWARE\\DESCRIPTION\\System\\BIOS").ok()?;
    let vendor: String = bios.get_value("BaseBoardManufacturer").unwrap_or_default();
    let product: String = bios.get_value("BaseBoardProduct").unwrap_or_default();
    let combined = format!("{}:{}", vendor.trim(), product.trim());
    if combined == ":" {
        None
    } else {
        Some(combined)
    }
}

#[cfg(not(windows))]
fn read_baseboard_fingerprint() -> Option<String> {
    let host = System::host_name().unwrap_or_default();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

#[cfg(windows)]
fn detect_hybrid_cpu_layout(logical_cores: usize) -> HybridCpuLayout {
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
    };

    let mut returned_len: u32 = 0;
    unsafe {
        GetSystemCpuSetInformation(
            std::ptr::null_mut(),
            0,
            &mut returned_len,
            std::ptr::null_mut(),
            0,
        );
    }
    if returned_len == 0 {
        return HybridCpuLayout::from_cpu_sets(
            &(0..logical_cores as u32).map(|i| (i, 0u8)).collect::<Vec<_>>(),
        );
    }

    let mut buffer = vec![0u8; returned_len as usize];
    let ok = unsafe {
        GetSystemCpuSetInformation(
            buffer.as_mut_ptr() as *mut SYSTEM_CPU_SET_INFORMATION,
            returned_len,
            &mut returned_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        return HybridCpuLayout::from_cpu_sets(
            &(0..logical_cores as u32).map(|i| (i, 0u8)).collect::<Vec<_>>(),
        );
    }

    let mut entries = Vec::new();
    let mut offset = 0usize;
    while offset + std::mem::size_of::<u32>() <= returned_len as usize {
        let ptr = unsafe { buffer.as_ptr().add(offset) as *const SYSTEM_CPU_SET_INFORMATION };
        let info = unsafe { &*ptr };
        let entry_size = info.Size as usize;
        if entry_size == 0 || offset + entry_size > returned_len as usize {
            break;
        }
        // CpuSetInformation == 0
        if info.Type == 0 {
            let cpu = unsafe { info.Anonymous.CpuSet };
            entries.push((cpu.Id, cpu.EfficiencyClass));
        }
        offset += entry_size;
    }

    HybridCpuLayout::from_cpu_sets(&entries)
}

#[cfg(not(windows))]
fn detect_hybrid_cpu_layout(logical_cores: usize) -> HybridCpuLayout {
    let entries: Vec<(u32, u8)> = (0..logical_cores as u32).map(|i| (i, 0u8)).collect();
    HybridCpuLayout::from_cpu_sets(&entries)
}

#[cfg(windows)]
fn detect_primary_gpu() -> (String, u64) {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let class_path =
        "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";

    let mut candidates: Vec<(String, u64, u8)> = Vec::new();
    if let Ok(class_key) = hklm.open_subkey(class_path) {
        for sub_name in class_key.enum_keys().flatten() {
            if !sub_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Ok(sub) = class_key.open_subkey(&sub_name) {
                let name: String = sub
                    .get_value("DriverDesc")
                    .or_else(|_| sub.get_value("HardwareInformation.AdapterString"))
                    .unwrap_or_default();
                if name.trim().is_empty() {
                    continue;
                }
                let vram_bytes: u64 = sub
                    .get_value::<u64, _>("HardwareInformation.qwMemorySize")
                    .or_else(|_| {
                        sub.get_value::<u32, _>("HardwareInformation.MemorySize")
                            .map(|v| v as u64)
                    })
                    .unwrap_or(0);
                let vram_mb = vram_bytes / (1024 * 1024);
                let vendor = GpuVendor::from_model_name(&name);
                // Prefer discrete NVIDIA/AMD GPUs over integrated graphics when both exist
                let priority = match vendor {
                    GpuVendor::Nvidia => 3,
                    GpuVendor::Amd => 2,
                    GpuVendor::Intel => 1,
                    GpuVendor::Unknown => 0,
                };
                candidates.push((name.trim().to_string(), vram_mb, priority));
            }
        }
    }

    candidates.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)));
    candidates
        .into_iter()
        .next()
        .map(|(name, vram, _)| (name, vram))
        .unwrap_or_else(|| ("Unknown GPU".into(), 0))
}

#[cfg(not(windows))]
fn detect_primary_gpu() -> (String, u64) {
    ("Generic Display Adapter".into(), 0)
}

#[cfg(windows)]
fn detect_touchscreen() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_DIGITIZER};

    const NID_INTEGRATED_TOUCH: u32 = 0x01;
    const NID_EXTERNAL_TOUCH: u32 = 0x02;
    let flags = unsafe { GetSystemMetrics(SM_DIGITIZER) } as u32;
    (flags & (NID_INTEGRATED_TOUCH | NID_EXTERNAL_TOUCH)) != 0
}

#[cfg(not(windows))]
fn detect_touchscreen() -> bool {
    false
}

#[cfg(windows)]
fn detect_is_admin() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("net")
        .arg("session")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn detect_is_admin() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_cpu_classifies_i5_12450hx_layout() {
        // Intel i5-12450HX: 4 P-cores (8 threads, EfficiencyClass 1) + 4 E-cores (4 threads, EfficiencyClass 0)
        let mut entries = Vec::new();
        for id in 256..264 {
            entries.push((id, 1u8));
        }
        for id in 264..268 {
            entries.push((id, 0u8));
        }

        let layout = HybridCpuLayout::from_cpu_sets(&entries);
        assert!(layout.is_hybrid);
        assert_eq!(layout.p_core_logical_count, 8);
        assert_eq!(layout.e_core_logical_count, 4);
        assert_eq!(layout.p_core_cpu_set_ids, (256..264).collect::<Vec<u32>>());
        assert_eq!(layout.e_core_cpu_set_ids, (264..268).collect::<Vec<u32>>());
    }

    #[test]
    fn uniform_cpu_is_not_hybrid() {
        let entries: Vec<(u32, u8)> = (0..16).map(|id| (256 + id, 0u8)).collect();
        let layout = HybridCpuLayout::from_cpu_sets(&entries);
        assert!(!layout.is_hybrid);
        assert_eq!(layout.p_core_logical_count, 16);
        assert_eq!(layout.e_core_logical_count, 0);
    }

    #[test]
    fn gpu_vendor_detection_works() {
        assert_eq!(
            GpuVendor::from_model_name("NVIDIA GeForce RTX 3050 Laptop GPU"),
            GpuVendor::Nvidia
        );
        assert_eq!(
            GpuVendor::from_model_name("AMD Radeon RX 6700 XT"),
            GpuVendor::Amd
        );
        assert_eq!(
            GpuVendor::from_model_name("Intel(R) UHD Graphics"),
            GpuVendor::Intel
        );
    }

    #[test]
    fn hwid_is_deterministic_sha256() {
        let a = hash_hwid_parts("guid-123", "Intel i5-12450HX", "LENOVO:LNVNB");
        let b = hash_hwid_parts("guid-123", "Intel i5-12450HX", "LENOVO:LNVNB");
        let c = hash_hwid_parts("guid-999", "Intel i5-12450HX", "LENOVO:LNVNB");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
    }
}
