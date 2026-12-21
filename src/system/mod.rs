pub mod drivers;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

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

    pub fn from_pci_vendor_id(ven_id: &str) -> Self {
        match ven_id.trim().to_ascii_uppercase().as_str() {
            "10DE" => GpuVendor::Nvidia,
            "1002" | "1022" => GpuVendor::Amd,
            "8086" => GpuVendor::Intel,
            _ => GpuVendor::Unknown,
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
pub struct GpuAdapter {
    pub name: String,
    pub vendor: GpuVendor,
    pub vram_mb: u64,
    #[serde(default)]
    pub driver_version: String,
    #[serde(default)]
    pub driver_date: String,
    #[serde(default)]
    pub pci_vendor_id: Option<String>,
    #[serde(default)]
    pub pci_device_id: Option<String>,
    #[serde(default)]
    pub is_integrated: bool,
}

/// Extracts uppercase 4-hex PCI vendor and device IDs from a Windows `MatchingDeviceId`
/// string such as `pci\ven_8086&dev_0166&subsys_...`.
pub fn parse_pci_ids(matching_device_id: &str) -> (Option<String>, Option<String>) {
    let upper = matching_device_id.to_ascii_uppercase();
    let extract = |prefix: &str| -> Option<String> {
        let pos = upper.find(prefix)?;
        let rest = &upper[pos + prefix.len()..];
        if rest.len() < 4 {
            return None;
        }
        let code = &rest[..4];
        if code.chars().all(|c| c.is_ascii_hexdigit()) {
            Some(code.to_string())
        } else {
            None
        }
    };
    (extract("VEN_"), extract("DEV_"))
}

pub fn is_virtual_display_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const VIRTUAL_MARKERS: &[&str] = &[
        "microsoft basic display",
        "microsoft remote display",
        "parsec virtual",
        "virtualbox",
        "vmware",
        "citrix",
        "meta virtual",
        "luminoncore",
        "indirect display",
        "iddsampledriver",
    ];
    VIRTUAL_MARKERS.iter().any(|m| lower.contains(m))
}

pub fn is_likely_integrated_gpu(vendor: GpuVendor, name: &str, vram_mb: u64) -> bool {
    let lower = name.to_ascii_lowercase();
    match vendor {
        GpuVendor::Nvidia => false,
        GpuVendor::Intel => !lower.contains("arc ") && !lower.contains("arc("),
        GpuVendor::Amd => {
            lower.contains("vega 3")
                || lower.contains("vega 6")
                || lower.contains("vega 7")
                || lower.contains("vega 8")
                || lower.contains("vega 10")
                || lower.contains("vega 11")
                || lower.contains("610m")
                || lower.contains("660m")
                || lower.contains("680m")
                || lower.contains("740m")
                || lower.contains("760m")
                || lower.contains("780m")
                || lower.contains("880m")
                || lower.contains("890m")
                || lower == "amd radeon(tm) graphics"
                || lower == "amd radeon graphics"
                || (lower.contains("radeon(tm) r") && vram_mb <= 1024)
        }
        GpuVendor::Unknown => false,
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
    #[serde(default)]
    pub gpu_driver_version: String,
    #[serde(default)]
    pub gpus: Vec<GpuAdapter>,
    pub has_touchscreen: bool,
    pub is_admin: bool,
    pub hwid: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub is_laptop: bool,
}

impl SystemInfo {
    pub fn detect() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::new()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );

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

        let gpus = detect_gpu_adapters();
        let primary_gpu = gpus.first();
        let gpu_model = primary_gpu
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "Unknown GPU".into());
        let gpu_vendor = primary_gpu
            .map(|g| g.vendor)
            .unwrap_or_else(|| GpuVendor::from_model_name(&gpu_model));
        let gpu_vram_mb = primary_gpu.map(|g| g.vram_mb).unwrap_or(0);
        let gpu_driver_version = primary_gpu
            .map(|g| g.driver_version.clone())
            .unwrap_or_default();

        let has_touchscreen = detect_touchscreen();
        let is_admin = detect_is_admin();
        let hwid = compute_hwid(&cpu_model);
        let is_laptop = detect_is_laptop();
        let host = System::host_name();
        let device_name = build_device_name(host.as_deref(), is_laptop);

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
            gpu_driver_version,
            gpus,
            has_touchscreen,
            is_admin,
            hwid,
            device_name,
            is_laptop,
        }
    }

    pub fn hardware_signature(&self) -> String {
        compute_hardware_signature(
            &self.hwid,
            &self.cpu_model,
            &self.gpu_model,
            self.total_ram_mb,
            self.gpu_vram_mb,
        )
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

pub fn compute_hardware_signature(
    hwid: &str,
    cpu_model: &str,
    gpu_model: &str,
    total_ram_mb: u64,
    gpu_vram_mb: u64,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"crp-optimizer-hw-sig-v1|");
    hasher.update(hwid.trim().as_bytes());
    hasher.update(b"|");
    hasher.update(cpu_model.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(gpu_model.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(total_ram_mb.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(gpu_vram_mb.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

pub fn build_device_name(host: Option<&str>, is_laptop: bool) -> String {
    let suffix = if is_laptop { " (Laptop)" } else { " (Desktop)" };
    let cleaned_host: String = host
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string();
    let base = if cleaned_host.is_empty() {
        if is_laptop {
            "Laptop Windows".to_string()
        } else {
            "PC Windows".to_string()
        }
    } else {
        cleaned_host
    };
    let lower = base.to_ascii_lowercase();
    let full = if lower.ends_with("(laptop)") || lower.ends_with("(desktop)") {
        base
    } else {
        let max_base = 80usize.saturating_sub(suffix.len());
        let clipped: String = base.chars().take(max_base).collect();
        format!("{}{}", clipped.trim_end(), suffix)
    };
    full.chars().take(80).collect()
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
    if combined != ":" {
        return Some(combined);
    }
    let sys_vendor: String = bios.get_value("SystemManufacturer").unwrap_or_default();
    let sys_product: String = bios.get_value("SystemProductName").unwrap_or_default();
    let sys_combined = format!("{}:{}", sys_vendor.trim(), sys_product.trim());
    if sys_combined == ":" {
        None
    } else {
        Some(sys_combined)
    }
}

#[cfg(windows)]
fn detect_system_product_name() -> Option<String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let bios = hklm.open_subkey("HARDWARE\\DESCRIPTION\\System\\BIOS").ok()?;
    let sys_product: String = bios.get_value("SystemProductName").unwrap_or_default();
    let trimmed = sys_product.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(windows)]
fn detect_is_laptop() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS {
        ACLineStatus: 0,
        BatteryFlag: 255,
        BatteryLifePercent: 255,
        SystemStatusFlag: 0,
        BatteryLifeTime: u32::MAX,
        BatteryFullLifeTime: u32::MAX,
    };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    if ok != 0 && status.BatteryFlag != 255 {
        // Bit 7 (128) means no system battery is present.
        if (status.BatteryFlag & 128) == 0 {
            return true;
        }
    }
    if let Some(product) = detect_system_product_name() {
        let lower = product.to_ascii_lowercase();
        const LAPTOP_MARKERS: &[&str] = &[
            "laptop", "notebook", "book", "thinkpad", "ideapad", "legion", "loq", "rog",
            "tuf", "zenbook", "vivobook", "nitro", "predator", "pavilion", "victus", "omen",
            "inspiron", "xps", "latitude", "katana", "stealth", "raider", "blade",
        ];
        return LAPTOP_MARKERS.iter().any(|m| lower.contains(m));
    }
    false
}

#[cfg(not(windows))]
fn detect_is_laptop() -> bool {
    false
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
    let total_len = returned_len as usize;
    let struct_size = std::mem::size_of::<SYSTEM_CPU_SET_INFORMATION>();
    while offset.saturating_add(struct_size) <= total_len {
        let info = unsafe {
            let ptr = buffer.as_ptr().add(offset) as *const SYSTEM_CPU_SET_INFORMATION;
            std::ptr::read_unaligned(ptr)
        };
        let entry_size = info.Size as usize;
        if entry_size < std::mem::size_of::<u32>()
            || offset.checked_add(entry_size).map_or(true, |end| end > total_len)
        {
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
fn detect_gpu_adapters() -> Vec<GpuAdapter> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let class_path =
        "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";

    let mut adapters: Vec<GpuAdapter> = Vec::new();
    let mut seen: Vec<(String, Option<String>)> = Vec::new();

    if let Ok(class_key) = hklm.open_subkey(class_path) {
        for sub_name in class_key.enum_keys().flatten() {
            if !sub_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Ok(sub) = class_key.open_subkey(&sub_name) {
                let raw_name: String = sub
                    .get_value("DriverDesc")
                    .or_else(|_| sub.get_value("HardwareInformation.AdapterString"))
                    .unwrap_or_default();
                let name = raw_name.trim().to_string();
                if name.is_empty() || is_virtual_display_adapter(&name) {
                    continue;
                }

                let driver_version: String = sub
                    .get_value::<String, _>("DriverVersion")
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let driver_date: String = sub
                    .get_value::<String, _>("DriverDate")
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let matching_id: String = sub.get_value("MatchingDeviceId").unwrap_or_default();
                let (pci_vendor_id, pci_device_id) = parse_pci_ids(&matching_id);

                let vram_bytes: u64 = sub
                    .get_value::<u64, _>("HardwareInformation.qwMemorySize")
                    .or_else(|_| {
                        sub.get_value::<u32, _>("HardwareInformation.MemorySize")
                            .map(|v| v as u64)
                    })
                    .unwrap_or(0);
                let vram_mb = vram_bytes / (1024 * 1024);

                let vendor = pci_vendor_id
                    .as_deref()
                    .map(GpuVendor::from_pci_vendor_id)
                    .filter(|v| *v != GpuVendor::Unknown)
                    .unwrap_or_else(|| GpuVendor::from_model_name(&name));

                let dedup_key = (name.to_ascii_lowercase(), pci_device_id.clone());
                if seen.contains(&dedup_key) {
                    continue;
                }
                seen.push(dedup_key);

                let is_integrated = is_likely_integrated_gpu(vendor, &name, vram_mb);
                adapters.push(GpuAdapter {
                    name,
                    vendor,
                    vram_mb,
                    driver_version,
                    driver_date,
                    pci_vendor_id,
                    pci_device_id,
                    is_integrated,
                });
            }
        }
    }

    // Order discrete GPUs first (NVIDIA, AMD discrete, Intel Arc, AMD/Intel integrated), then by VRAM desc.
    adapters.sort_by(|a, b| {
        let rank = |g: &GpuAdapter| -> u8 {
            match (g.vendor, g.is_integrated) {
                (GpuVendor::Nvidia, _) => 4,
                (GpuVendor::Amd, false) => 3,
                (GpuVendor::Intel, false) => 2,
                (GpuVendor::Amd, true) | (GpuVendor::Intel, true) => 1,
                (GpuVendor::Unknown, _) => 0,
            }
        };
        rank(b).cmp(&rank(a)).then(b.vram_mb.cmp(&a.vram_mb))
    });

    adapters
}

#[cfg(not(windows))]
fn detect_gpu_adapters() -> Vec<GpuAdapter> {
    vec![GpuAdapter {
        name: "Generic Display Adapter".into(),
        vendor: GpuVendor::Unknown,
        vram_mb: 0,
        driver_version: String::new(),
        driver_date: String::new(),
        pci_vendor_id: None,
        pci_device_id: None,
        is_integrated: false,
    }]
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
    use std::mem::size_of;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut return_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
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

    #[test]
    fn parses_pci_vendor_and_device_ids() {
        let (ven, dev) = parse_pci_ids("pci\\ven_8086&dev_0166&subsys_21f317aa");
        assert_eq!(ven.as_deref(), Some("8086"));
        assert_eq!(dev.as_deref(), Some("0166"));

        let (ven2, dev2) = parse_pci_ids("PCI\\VEN_10DE&DEV_28A0&REV_A1");
        assert_eq!(ven2.as_deref(), Some("10DE"));
        assert_eq!(dev2.as_deref(), Some("28A0"));

        assert_eq!(parse_pci_ids("ROOT\\DISPLAY"), (None, None));
    }

    #[test]
    fn filters_virtual_display_adapters() {
        assert!(is_virtual_display_adapter("Microsoft Basic Display Adapter"));
        assert!(is_virtual_display_adapter("Parsec Virtual Display Adapter"));
        assert!(!is_virtual_display_adapter("Intel(R) HD Graphics 4000"));
        assert!(!is_virtual_display_adapter("NVIDIA GeForce RTX 4060 Laptop GPU"));
    }

    #[test]
    fn builds_clean_device_name_and_clamps_length() {
        assert_eq!(build_device_name(Some("DESKTOP-MAIN"), false), "DESKTOP-MAIN (Desktop)");
        assert_eq!(build_device_name(Some("LAPTOP-VLA"), true), "LAPTOP-VLA (Laptop)");
        assert_eq!(build_device_name(Some("  "), true), "Laptop Windows (Laptop)");
        assert_eq!(build_device_name(None, false), "PC Windows (Desktop)");
        assert_eq!(build_device_name(Some("MYBOX (Laptop)"), true), "MYBOX (Laptop)");
        assert_eq!(build_device_name(Some("BAD\nHOST\t01"), false), "BAD HOST 01 (Desktop)");
        let long_host = "A".repeat(120);
        let built = build_device_name(Some(&long_host), false);
        assert!(built.len() <= 80);
        assert!(built.ends_with(" (Desktop)"));
    }

    #[test]
    fn hardware_signature_detects_component_changes() {
        let base = compute_hardware_signature("hwid-1", "i5-12450HX", "RTX 4060", 16384, 8192);
        let same = compute_hardware_signature("hwid-1", "I5-12450HX", "rtx 4060", 16384, 8192);
        let new_gpu = compute_hardware_signature("hwid-1", "i5-12450HX", "RTX 4070", 16384, 12288);
        let new_ram = compute_hardware_signature("hwid-1", "i5-12450HX", "RTX 4060", 32768, 8192);
        let new_pc = compute_hardware_signature("hwid-2", "i5-12450HX", "RTX 4060", 16384, 8192);
        assert_eq!(base, same);
        assert_eq!(base.len(), 64);
        assert_ne!(base, new_gpu);
        assert_ne!(base, new_ram);
        assert_ne!(base, new_pc);
    }
}
