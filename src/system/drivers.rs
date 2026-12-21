use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::AppPaths;
use crate::security::{build_driver_client, is_allowed_https_url, DRIVER_ALLOWED_HOSTS};
use crate::system::{GpuAdapter, GpuVendor};

pub const INTEL_DOWNLOAD_CENTER_URL: &str =
    "https://www.intel.com/content/www/us/en/download-center/home.html";
pub const NVIDIA_DRIVERS_URL: &str = "https://www.nvidia.com/en-us/drivers/";
pub const AMD_DRIVERS_URL: &str = "https://www.amd.com/en/support/download/drivers.html";

pub const INTEL_GEN7_DRIVER_VERSION: &str = "10.18.10.5161";
pub const INTEL_GEN7_DOWNLOAD_URL: &str =
    "https://downloadmirror.intel.com/29969/a08/win64_15.33.53.5161.exe";

pub const INTEL_GEN8_DRIVER_VERSION: &str = "20.19.15.5171";
pub const INTEL_GEN8_DOWNLOAD_URL: &str =
    "https://downloadmirror.intel.com/30196/a08/win64_15.40.5171.exe";

pub const INTEL_DSA_DOWNLOAD_URL: &str = "https://dsadata.intel.com/installer";

pub const AMD_GCN_LEGACY_VERSION: &str = "22.6.1";
pub const AMD_GCN_LEGACY_URL: &str =
    "https://drivers.amd.com/drivers/whql-amd-software-adrenalin-edition-22.6.1-win10-win11-june29.exe";

pub const AMD_VEGA_POLARIS_VERSION: &str = "25.8.1";
pub const AMD_VEGA_POLARIS_URL: &str =
    "https://drivers.amd.com/drivers/whql-amd-software-adrenalin-edition-25.8.1-win10-win11-aug-vega-polaris.exe";

const NVIDIA_PRODUCT_LIST_URL: &str =
    "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=3";
const NVIDIA_DRIVER_LOOKUP_BASE: &str =
    "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php";

const MIN_DRIVER_BYTES: u64 = 1024 * 1024;
const MAX_DRIVER_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;

const ALLOWED_DRIVER_SILENT_ARGS: &[&str] = &[
    "-s",
    "-overwrite",
    "/quiet",
    "/norestart",
    "-passive",
    "-noreboot",
    "-install",
];

type NvidiaLookupEntries = Vec<(String, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriverInstallKind {
    StandaloneExe,
    VendorAutoUpdater,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverPackage {
    pub title: String,
    pub version: String,
    pub release_date: String,
    pub download_url: String,
    pub referer: Option<String>,
    pub filename: String,
    pub install_kind: DriverInstallKind,
    pub silent_args: Vec<String>,
    pub notes: String,
}

pub const DRIVER_HELPER_FLAG: &str = "--apply-drivers";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverInstallTask {
    pub adapter_name: String,
    pub exe_path: PathBuf,
    pub package: DriverPackage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverBatchJob {
    pub parent_pid: u32,
    pub relaunch_exe: PathBuf,
    pub result_path: PathBuf,
    pub from_auto_setup: bool,
    pub auto_setup_summary: Vec<String>,
    pub auto_setup_warnings: Vec<String>,
    pub tasks: Vec<DriverInstallTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverBatchOutcome {
    pub adapter_name: String,
    pub title: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverBatchResult {
    pub from_auto_setup: bool,
    pub auto_setup_summary: Vec<String>,
    pub auto_setup_warnings: Vec<String>,
    pub outcomes: Vec<DriverBatchOutcome>,
}

pub fn driver_job_file(paths: &AppPaths) -> PathBuf {
    paths.drivers_dir.join("pending_driver_job.json")
}

pub fn driver_result_file(paths: &AppPaths) -> PathBuf {
    paths.drivers_dir.join("last_driver_result.json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverCheckStatus {
    AlreadyUpToDate {
        latest_version: String,
        note: String,
    },
    UpdateAvailable {
        package: DriverPackage,
        reason: String,
    },
    ManualSearchRequired {
        reason: String,
        manual_url: String,
    },
    CheckFailed {
        error: String,
        manual_url: String,
    },
}

#[derive(Debug, Clone)]
pub struct GpuDriverReport {
    pub adapter: GpuAdapter,
    pub sodium_incompatible: bool,
    pub status: DriverCheckStatus,
}

pub fn manual_portal_for_vendor(vendor: GpuVendor) -> &'static str {
    match vendor {
        GpuVendor::Nvidia => NVIDIA_DRIVERS_URL,
        GpuVendor::Amd => AMD_DRIVERS_URL,
        GpuVendor::Intel => INTEL_DOWNLOAD_CENTER_URL,
        GpuVendor::Unknown => INTEL_DOWNLOAD_CENTER_URL,
    }
}

/// Compares dotted numeric versions such as `"10.18.10.4252"` vs `"10.18.10.5161"`.
pub fn compare_dotted_versions(a: &str, b: &str) -> Ordering {
    let parse_parts = |s: &str| -> Vec<u64> {
        s.trim()
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };

    let pa = parse_parts(a);
    let pb = parse_parts(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        match va.cmp(&vb) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    Ordering::Equal
}

/// Converts a Windows registry NVIDIA driver version (e.g. `"32.0.15.6636"`)
/// into the GeForce marketing version (e.g. `"566.36"`).
pub fn parse_nvidia_windows_driver_version(win_ver: &str) -> Option<String> {
    let parts: Vec<&str> = win_ver.trim().split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let first_num = parts[0].trim().parse::<u32>().ok()?;
    let third = parts[2].trim();
    let third_num = third.parse::<u32>().ok()?;
    let fourth = parts[3].trim();
    if first_num < 21 || third_num < 13 || fourth.len() < 4 {
        return None;
    }
    if !third.chars().all(|c| c.is_ascii_digit()) || !fourth.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let branch_digit = third.chars().last()?;
    let major = format!("{}{}", branch_digit, &fourth[..2]);
    let minor = &fourth[2..4];
    Some(format!("{}.{}", major.trim_start_matches('0').max("0"), minor))
}

/// Returns true for legacy Intel 3rd-gen/Bay Trail drivers that trigger Sodium's
/// `"Unsupported Driver"` startup block (`10.18.10.xxxx` older than `10.18.10.5161`).
pub fn is_intel_sodium_incompatible(adapter: &GpuAdapter) -> bool {
    if adapter.vendor != GpuVendor::Intel {
        return false;
    }
    let ver = adapter.driver_version.trim();
    ver.starts_with("10.18.10.")
        && compare_dotted_versions(ver, INTEL_GEN7_DRIVER_VERSION) == Ordering::Less
}

/// Parses Windows `DriverDate` values such as `"8-12-2025"` or `"2025-08-12"` into `(year, month)`.
fn parse_driver_date_ym(raw: &str) -> Option<(u32, u32)> {
    let nums: Vec<u32> = raw
        .trim()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse::<u32>().ok())
        .collect();
    if nums.len() < 2 {
        return None;
    }
    if nums[0] >= 1990 && nums.len() >= 2 {
        Some((nums[0], nums[1]))
    } else if nums.len() >= 3 && nums[2] >= 1990 {
        Some((nums[2], nums[0]))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntelGeneration {
    PreGen7Unsupported,
    Gen7IvyBridge,
    Gen75Or8HaswellBroadwell,
    ModernDch,
    Unknown,
}

pub fn classify_intel_gpu(adapter: &GpuAdapter) -> IntelGeneration {
    let dev = adapter
        .pci_device_id
        .as_deref()
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_default();
    let name = adapter.name.to_ascii_lowercase();
    let ver = adapter.driver_version.trim();

    const PRE_GEN7_DEVS: &[&str] = &[
        "0042", "0046", "0102", "0106", "010A", "0112", "0116", "0122", "0126",
    ];
    if PRE_GEN7_DEVS.contains(&dev.as_str())
        || ver.starts_with("9.17.10.")
        || name.contains("hd graphics 2000")
        || name.contains("hd graphics 3000")
    {
        return IntelGeneration::PreGen7Unsupported;
    }

    const GEN7_DEVS: &[&str] = &[
        "0152", "0156", "015A", "0162", "0166", "016A", "0F30", "0F31", "0F32", "0F33",
    ];
    if GEN7_DEVS.contains(&dev.as_str())
        || ver.starts_with("10.18.10.")
        || name.contains("hd graphics 4000")
        || name.contains("hd graphics 2500")
    {
        return IntelGeneration::Gen7IvyBridge;
    }

    let is_gen8_dev = (dev.starts_with("04") && dev.len() == 4)
        || (dev.starts_with("0A") && dev.len() == 4)
        || (dev.starts_with("0D1") || dev.starts_with("0D2"))
        || (dev.starts_with("16") && dev.len() == 4)
        || matches!(dev.as_str(), "22B0" | "22B1" | "22B2" | "22B3");
    if is_gen8_dev
        || ver.starts_with("20.19.15.")
        || ver.starts_with("10.18.14.")
        || ver.starts_with("10.18.15.")
        || name.contains("hd graphics 4200")
        || name.contains("hd graphics 4400")
        || name.contains("hd graphics 4600")
        || name.contains("hd graphics 5000")
        || name.contains("hd graphics 5300")
        || name.contains("hd graphics 5500")
        || name.contains("hd graphics 6000")
        || name.contains("iris graphics 5100")
        || name.contains("iris pro graphics 5200")
        || name.contains("iris graphics 6100")
        || name.contains("iris pro graphics 6200")
        || name.contains("hd graphics p4600")
        || name.contains("hd graphics p4700")
    {
        return IntelGeneration::Gen75Or8HaswellBroadwell;
    }

    let ver_major = ver
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    if ver_major >= 21
        || name.contains("uhd")
        || name.contains("iris xe")
        || name.contains("iris plus")
        || name.contains("arc ")
        || name.contains("arc(")
        || name.contains("hd graphics 510")
        || name.contains("hd graphics 515")
        || name.contains("hd graphics 520")
        || name.contains("hd graphics 530")
        || name.contains("hd graphics 540")
        || name.contains("hd graphics 550")
        || name.contains("hd graphics 610")
        || name.contains("hd graphics 615")
        || name.contains("hd graphics 620")
        || name.contains("hd graphics 630")
    {
        return IntelGeneration::ModernDch;
    }

    IntelGeneration::Unknown
}

pub fn resolve_intel_driver(adapter: &GpuAdapter) -> DriverCheckStatus {
    let installed = adapter.driver_version.trim();
    match classify_intel_gpu(adapter) {
        IntelGeneration::PreGen7Unsupported => DriverCheckStatus::ManualSearchRequired {
            reason: "Intel nu mai oferă drivere oficiale de gaming pentru această generație veche pe Windows 10/11. Caută manual dacă există o versiune mai nouă de la producătorul laptopului/plăcii de bază.".into(),
            manual_url: INTEL_DOWNLOAD_CENTER_URL.into(),
        },
        IntelGeneration::Gen7IvyBridge => {
            if !installed.is_empty()
                && compare_dotted_versions(installed, INTEL_GEN7_DRIVER_VERSION) != Ordering::Less
            {
                DriverCheckStatus::AlreadyUpToDate {
                    latest_version: INTEL_GEN7_DRIVER_VERSION.into(),
                    note: "Ai deja ultima versiune oficială Intel pentru această placă video (15.33.53.5161).".into(),
                }
            } else {
                let reason = if is_intel_sodium_incompatible(adapter) {
                    format!(
                        "Driverul actual ({}) este incompatibil cu Sodium (este necesar {} sau mai nou). Instalează pachetul oficial Intel 15.33.53.5161.",
                        installed, INTEL_GEN7_DRIVER_VERSION
                    )
                } else {
                    "Este disponibil ultimul driver oficial Intel 15.33.53.5161 (10.18.10.5161).".into()
                };
                DriverCheckStatus::UpdateAvailable {
                    package: DriverPackage {
                        title: "Intel Graphics Driver 15.33.53.5161 (Oficial)".into(),
                        version: INTEL_GEN7_DRIVER_VERSION.into(),
                        release_date: "11/2020".into(),
                        download_url: INTEL_GEN7_DOWNLOAD_URL.into(),
                        referer: None,
                        filename: "win64_15.33.53.5161.exe".into(),
                        install_kind: DriverInstallKind::StandaloneExe,
                        silent_args: vec!["-s".into(), "-overwrite".into()],
                        notes: "Pachet oficial Intel pentru generația 3 (HD 4000/2500) și Bay Trail. Rezolvă eroarea Sodium Unsupported Driver.".into(),
                    },
                    reason,
                }
            }
        }
        IntelGeneration::Gen75Or8HaswellBroadwell => {
            if !installed.is_empty()
                && compare_dotted_versions(installed, INTEL_GEN8_DRIVER_VERSION) != Ordering::Less
            {
                DriverCheckStatus::AlreadyUpToDate {
                    latest_version: INTEL_GEN8_DRIVER_VERSION.into(),
                    note: "Ai deja ultima versiune oficială Intel pentru această placă video (15.40.48.5171).".into(),
                }
            } else {
                DriverCheckStatus::UpdateAvailable {
                    package: DriverPackage {
                        title: "Intel Graphics Driver 15.40.48.5171 (Oficial)".into(),
                        version: INTEL_GEN8_DRIVER_VERSION.into(),
                        release_date: "11/2020".into(),
                        download_url: INTEL_GEN8_DOWNLOAD_URL.into(),
                        referer: None,
                        filename: "win64_15.40.5171.exe".into(),
                        install_kind: DriverInstallKind::StandaloneExe,
                        silent_args: vec!["-s".into(), "-overwrite".into()],
                        notes: "Ultimul pachet oficial Intel pentru generațiile 4-5 (Haswell / Broadwell / Cherry Trail).".into(),
                    },
                    reason: format!(
                        "Actualizare oficială Intel disponibilă: {} (instalat: {}).",
                        INTEL_GEN8_DRIVER_VERSION,
                        if installed.is_empty() { "necunoscut" } else { installed }
                    ),
                }
            }
        }
        IntelGeneration::ModernDch => DriverCheckStatus::UpdateAvailable {
            package: DriverPackage {
                title: "Intel Driver & Support Assistant (Oficial Intel)".into(),
                version: "Ultima versiune".into(),
                release_date: "Actualizat continuu".into(),
                download_url: INTEL_DSA_DOWNLOAD_URL.into(),
                referer: None,
                filename: "Intel-Driver-and-Support-Assistant-Installer.exe".into(),
                install_kind: DriverInstallKind::VendorAutoUpdater,
                silent_args: vec!["/quiet".into(), "/norestart".into()],
                notes: "Instalează utilitarul oficial Intel care detectează exact modelul tău (UHD / Iris Xe / Arc) și aduce cel mai nou driver WHQL.".into(),
            },
            reason: "Pentru Intel UHD / Iris Xe / Arc se instalează utilitarul oficial Intel care actualizează automat la ultimul driver WHQL.".into(),
        },
        IntelGeneration::Unknown => DriverCheckStatus::ManualSearchRequired {
            reason: "Modelul Intel nu a putut fi încadrat automat la un pachet oficial. Caută manual pe pagina oficială Intel dacă există un driver mai nou decât cel instalat.".into(),
            manual_url: INTEL_DOWNLOAD_CENTER_URL.into(),
        },
    }
}

pub fn parse_nvidia_lookup_xml(xml: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<LookupValue") {
        let after_start = &rest[start..];
        let Some(end) = after_start.find("</LookupValue>") else {
            break;
        };
        let block = &after_start[..end];
        let name = extract_xml_tag(block, "Name");
        let value = extract_xml_tag(block, "Value");
        if let (Some(n), Some(v)) = (name, value) {
            if !n.is_empty() && !v.is_empty() {
                entries.push((n, v));
            }
        }
        rest = &after_start[end + "</LookupValue>".len()..];
    }
    entries
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let s = block.find(&open)? + open.len();
    let e = block[s..].find(&close)? + s;
    Some(block[s..e].trim().replace("&amp;", "&"))
}

fn normalize_nvidia_name(raw: &str) -> String {
    raw.to_ascii_lowercase()
        .replace("(r)", "")
        .replace("(tm)", "")
        .replace("nvidia", "")
        .replace("with max-q design", "")
        .replace("max-q design", "")
        .replace("max-q", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_mobile_nvidia_name(norm: &str) -> bool {
    if norm.contains("laptop") || norm.contains("notebook") || norm.contains("mobile") {
        return true;
    }
    norm.split_whitespace().any(|tok| {
        tok.ends_with('m')
            && tok.len() >= 4
            && tok[..tok.len() - 1].chars().all(|c| c.is_ascii_digit())
    }) || norm.split_whitespace().any(|tok| {
        tok.ends_with("mx")
            && tok.len() >= 5
            && tok[..tok.len() - 2].chars().all(|c| c.is_ascii_digit())
    })
}

fn extract_model_number_token(norm: &str) -> Option<String> {
    norm.split_whitespace()
        .find(|tok| {
            let digits: String = tok.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.len() >= 3
        })
        .map(|s| s.to_string())
}

pub fn match_nvidia_pfid(adapter_name: &str, entries: &[(String, String)]) -> Option<(String, String)> {
    let target = normalize_nvidia_name(adapter_name);
    if target.is_empty() {
        return None;
    }

    // 1. Exact normalized match
    if let Some((name, val)) = entries
        .iter()
        .find(|(n, _)| normalize_nvidia_name(n) == target)
    {
        return Some((name.clone(), val.clone()));
    }

    // 2. Token overlap keeping desktop vs laptop strictly separated and matching exact model number
    let target_mobile = is_mobile_nvidia_name(&target);
    let target_model = extract_model_number_token(&target)?;
    let target_tokens: Vec<&str> = target.split_whitespace().collect();

    let mut best: Option<(i32, &str, &str)> = None;
    for (name, val) in entries {
        let cand = normalize_nvidia_name(name);
        if is_mobile_nvidia_name(&cand) != target_mobile {
            continue;
        }
        if extract_model_number_token(&cand).as_deref() != Some(target_model.as_str()) {
            continue;
        }
        let cand_tokens: Vec<&str> = cand.split_whitespace().collect();
        let common = target_tokens
            .iter()
            .filter(|t| cand_tokens.contains(t))
            .count() as i32;
        let penalty = (cand_tokens.len() as i32 - common).abs();
        let score = common * 10 - penalty;
        if best.map(|(s, _, _)| score > s).unwrap_or(true) {
            best = Some((score, name.as_str(), val.as_str()));
        }
    }

    best.filter(|(score, _, _)| *score >= 15)
        .map(|(_, n, v)| (n.to_string(), v.to_string()))
}

fn cached_nvidia_entries() -> Result<NvidiaLookupEntries, String> {
    static CACHE: OnceLock<Mutex<Option<NvidiaLookupEntries>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some(ref entries) = *guard {
            return Ok(entries.clone());
        }
    }

    let client = build_driver_client(20, false).map_err(|e| e.to_string())?;
    let xml = client
        .get(NVIDIA_PRODUCT_LIST_URL)
        .send()
        .map_err(|e| format!("Nu s-a putut contacta serverul NVIDIA: {}", e))?
        .error_for_status()
        .map_err(|e| format!("Răspuns invalid de la NVIDIA: {}", e))?
        .text()
        .map_err(|e| format!("Nu s-a putut citi lista NVIDIA: {}", e))?;

    let entries = parse_nvidia_lookup_xml(&xml);
    if entries.is_empty() {
        return Err("Lista de modele NVIDIA a fost goală.".into());
    }
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(entries.clone());
    }
    Ok(entries)
}

fn fetch_nvidia_driver_json(pfid: &str, dch: u8) -> Result<Option<(String, String, String)>, String> {
    let clean_pfid = pfid.trim();
    if clean_pfid.is_empty()
        || clean_pfid.len() > 16
        || !clean_pfid.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(None);
    }
    let url = format!(
        "{}?func=DriverManualLookup&pfid={}&osID=57&languageCode=1033&isWHQL=1&dch={}&upCRD=0&sort1=0&numberOfResults=1",
        NVIDIA_DRIVER_LOOKUP_BASE, clean_pfid, dch
    );
    let client = build_driver_client(20, false).map_err(|e| e.to_string())?;
    let val: Value = client
        .get(&url)
        .send()
        .map_err(|e| format!("Nu s-a putut interoga NVIDIA: {}", e))?
        .error_for_status()
        .map_err(|e| format!("Eroare API NVIDIA: {}", e))?
        .json()
        .map_err(|e| format!("Răspuns JSON NVIDIA invalid: {}", e))?;

    let Some(info) = val
        .get("IDS")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("downloadInfo"))
    else {
        return Ok(None);
    };

    let version = info
        .get("Version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let dl_url = info
        .get("DownloadURL")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let date = info
        .get("ReleaseDateTime")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if version.is_empty() || dl_url.is_empty() {
        return Ok(None);
    }
    if !is_allowed_https_url(&dl_url, DRIVER_ALLOWED_HOSTS) {
        return Ok(None);
    }
    Ok(Some((version, dl_url, date)))
}

pub fn resolve_nvidia_driver(adapter: &GpuAdapter) -> DriverCheckStatus {
    let entries = match cached_nvidia_entries() {
        Ok(e) => e,
        Err(err) => {
            return DriverCheckStatus::CheckFailed {
                error: err,
                manual_url: NVIDIA_DRIVERS_URL.into(),
            }
        }
    };

    let Some((matched_name, pfid)) = match_nvidia_pfid(&adapter.name, &entries) else {
        return DriverCheckStatus::ManualSearchRequired {
            reason: "Modelul NVIDIA nu a putut fi asociat automat cu un pachet oficial GeForce Game Ready. Caută manual pe pagina oficială NVIDIA dacă există un driver mai nou decât cel instalat.".into(),
            manual_url: NVIDIA_DRIVERS_URL.into(),
        };
    };

    let fetched = match fetch_nvidia_driver_json(&pfid, 1) {
        Ok(Some(d)) => Ok(Some(d)),
        Ok(None) => fetch_nvidia_driver_json(&pfid, 0),
        Err(err) => Err(err),
    };

    match fetched {
        Err(err) => DriverCheckStatus::CheckFailed {
            error: err,
            manual_url: NVIDIA_DRIVERS_URL.into(),
        },
        Ok(None) => DriverCheckStatus::ManualSearchRequired {
            reason: format!(
                "NVIDIA nu oferă un driver Game Ready oficial actualizat pentru {}. Caută manual pe site-ul NVIDIA dacă există o versiune mai nouă decât cea instalată.",
                matched_name
            ),
            manual_url: NVIDIA_DRIVERS_URL.into(),
        },
        Ok(Some((latest_ver, dl_url, release_date))) => {
            let installed_geforce = parse_nvidia_windows_driver_version(&adapter.driver_version);
            if let Some(ref inst) = installed_geforce {
                if compare_dotted_versions(inst, &latest_ver) != Ordering::Less {
                    return DriverCheckStatus::AlreadyUpToDate {
                        latest_version: latest_ver,
                        note: format!(
                            "Ai deja ultimul driver oficial NVIDIA GeForce Game Ready ({}).",
                            inst
                        ),
                    };
                }
            }

            let filename = dl_url
                .rsplit('/')
                .next()
                .filter(|s| s.ends_with(".exe"))
                .unwrap_or("nvidia-game-ready.exe")
                .to_string();

            let reason = match installed_geforce {
                Some(inst) => format!(
                    "Actualizare oficială NVIDIA disponibilă: {} -> {} ({}).",
                    inst, latest_ver, matched_name
                ),
                None => format!(
                    "Driver oficial NVIDIA GeForce Game Ready disponibil: {} ({}).",
                    latest_ver, matched_name
                ),
            };

            DriverCheckStatus::UpdateAvailable {
                package: DriverPackage {
                    title: format!("NVIDIA GeForce Game Ready {}", latest_ver),
                    version: latest_ver,
                    release_date,
                    download_url: dl_url,
                    referer: None,
                    filename,
                    install_kind: DriverInstallKind::StandaloneExe,
                    silent_args: vec!["-passive".into(), "-noreboot".into()],
                    notes: "Instalare oficială NVIDIA WHQL în mod pasiv (nu forțează restartul PC-ului).".into(),
                },
                reason,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmdBranch {
    UnsupportedLegacy,
    GcnLegacy2261,
    PolarisVega2581,
    ModernRdna,
}

pub fn classify_amd_gpu(name: &str) -> AmdBranch {
    let lower = name.to_ascii_lowercase();

    // Modern RDNA / RX 5000+ / RDNA iGPUs
    for marker in [
        "rx 50", "rx 53", "rx 5500", "rx 5600", "rx 5700", "rx 6", "rx 7", "rx 8", "rx 9",
        "610m", "660m", "680m", "740m", "760m", "780m", "880m", "890m",
    ] {
        if lower.contains(marker) {
            return AmdBranch::ModernRdna;
        }
    }

    // Polaris & Vega gaming/APU branch
    for marker in [
        "rx 460", "rx 470", "rx 480", "rx 540", "rx 550", "rx 560", "rx 570", "rx 580", "rx 590",
        "vega 56", "vega 64", "vega 3", "vega 6", "vega 7", "vega 8", "vega 10", "vega 11",
        "radeon vii",
    ] {
        if lower.contains(marker) {
            return AmdBranch::PolarisVega2581;
        }
    }

    // GCN 1-3 Legacy (22.6.1 final WHQL)
    for marker in [
        "hd 77", "hd 78", "hd 79", "hd 85", "hd 86", "hd 87", "hd 88", "hd 89",
        "r5 230", "r5 240", "r5 330", "r5 340",
        "r7 240", "r7 250", "r7 260", "r7 265", "r7 360", "r7 370",
        "r9 270", "r9 280", "r9 290", "r9 370", "r9 380", "r9 390",
        "r9 fury", "r9 nano",
    ] {
        if lower.contains(marker) {
            return AmdBranch::GcnLegacy2261;
        }
    }

    // Pre-GCN Terascale / old APUs without official modern gaming drivers
    for marker in [
        "hd 2", "hd 3", "hd 4", "hd 5", "hd 6", "hd 70", "hd 71", "hd 72", "hd 73", "hd 74",
        "hd 75", "hd 76", "mobility radeon", "radeon r2", "radeon r3", "radeon r4",
    ] {
        if lower.contains(marker) {
            return AmdBranch::UnsupportedLegacy;
        }
    }

    // Generic Ryzen integrated label "AMD Radeon(TM) Graphics" uses Adrenalin auto-detect
    if lower.contains("radeon") {
        return AmdBranch::ModernRdna;
    }

    AmdBranch::UnsupportedLegacy
}

pub fn extract_amd_minimalsetup_url(html: &str) -> Option<(String, String)> {
    const PREFIX: &str = "https://drivers.amd.com/drivers/installer/";
    let mut search = html;
    while let Some(pos) = search.find(PREFIX) {
        let rest = &search[pos..];
        let end = rest
            .find(['"', '\'', ' ', '<', '>', '\n', '\r'])
            .unwrap_or(rest.len());
        let url = &rest[..end];
        if url.contains("minimalsetup") && url.ends_with(".exe") {
            let version = extract_amd_version_from_url(url).unwrap_or_else(|| "Ultima versiune".into());
            return Some((url.to_string(), version));
        }
        search = &rest[PREFIX.len()..];
    }
    None
}

fn extract_amd_version_from_url(url: &str) -> Option<String> {
    let fname = url.rsplit('/').next()?;
    let tag = "adrenalin-edition-";
    let start = fname.find(tag)? + tag.len();
    let rest = &fname[start..];
    let ver = rest.split("-minimalsetup").next()?;
    if ver.is_empty() {
        None
    } else {
        Some(ver.to_string())
    }
}

pub fn resolve_amd_driver(adapter: &GpuAdapter) -> DriverCheckStatus {
    let installed_ym = parse_driver_date_ym(&adapter.driver_date);
    match classify_amd_gpu(&adapter.name) {
        AmdBranch::UnsupportedLegacy => DriverCheckStatus::ManualSearchRequired {
            reason: "AMD nu mai oferă drivere oficiale de gaming actualizate pentru această placă video pe Windows 10/11. Caută manual dacă există o versiune mai nouă decât cea instalată.".into(),
            manual_url: AMD_DRIVERS_URL.into(),
        },
        AmdBranch::GcnLegacy2261 => {
            let up_to_date = installed_ym.map(|(y, _)| y >= 2022).unwrap_or(false)
                && compare_dotted_versions(&adapter.driver_version, "30.0.21023") != Ordering::Less;
            if up_to_date {
                DriverCheckStatus::AlreadyUpToDate {
                    latest_version: AMD_GCN_LEGACY_VERSION.into(),
                    note: "Ai deja ultima versiune oficială AMD Legacy WHQL (22.6.1).".into(),
                }
            } else {
                DriverCheckStatus::UpdateAvailable {
                    package: DriverPackage {
                        title: format!("AMD Adrenalin {} (Legacy WHQL)", AMD_GCN_LEGACY_VERSION),
                        version: AMD_GCN_LEGACY_VERSION.into(),
                        release_date: "06/2022".into(),
                        download_url: AMD_GCN_LEGACY_URL.into(),
                        referer: Some("https://www.amd.com/".into()),
                        filename: "amd-adrenalin-22.6.1-legacy.exe".into(),
                        install_kind: DriverInstallKind::StandaloneExe,
                        silent_args: vec!["-install".into()],
                        notes: "Ultimul pachet oficial AMD pentru seria GCN 1-3 (HD 7700-7900, R7/R9).".into(),
                    },
                    reason: "Este disponibil ultimul driver oficial AMD Adrenalin 22.6.1 Legacy WHQL.".into(),
                }
            }
        }
        AmdBranch::PolarisVega2581 => {
            let up_to_date = installed_ym
                .map(|(y, m)| y > 2025 || (y == 2025 && m >= 8))
                .unwrap_or(false);
            if up_to_date {
                DriverCheckStatus::AlreadyUpToDate {
                    latest_version: AMD_VEGA_POLARIS_VERSION.into(),
                    note: "Ai deja ultima versiune oficială AMD Polaris/Vega WHQL (25.8.1).".into(),
                }
            } else {
                DriverCheckStatus::UpdateAvailable {
                    package: DriverPackage {
                        title: format!(
                            "AMD Adrenalin {} (Polaris/Vega WHQL)",
                            AMD_VEGA_POLARIS_VERSION
                        ),
                        version: AMD_VEGA_POLARIS_VERSION.into(),
                        release_date: "08/2025".into(),
                        download_url: AMD_VEGA_POLARIS_URL.into(),
                        referer: Some("https://www.amd.com/".into()),
                        filename: "amd-adrenalin-25.8.1-vega-polaris.exe".into(),
                        install_kind: DriverInstallKind::StandaloneExe,
                        silent_args: vec!["-install".into()],
                        notes: "Pachet oficial AMD pentru RX 400/500, RX Vega și grafica integrată Vega.".into(),
                    },
                    reason: "Este disponibil driverul oficial AMD Adrenalin 25.8.1 pentru Polaris / Vega.".into(),
                }
            }
        }
        AmdBranch::ModernRdna => {
            let client = match build_driver_client(20, true) {
                Ok(c) => c,
                Err(e) => {
                    return DriverCheckStatus::CheckFailed {
                        error: e.to_string(),
                        manual_url: AMD_DRIVERS_URL.into(),
                    }
                }
            };
            let html = match client.get(AMD_DRIVERS_URL).send().and_then(|r| r.error_for_status()) {
                Ok(resp) => match resp.text() {
                    Ok(t) => t,
                    Err(e) => {
                        return DriverCheckStatus::CheckFailed {
                            error: format!("Nu s-a putut citi pagina oficială AMD: {}", e),
                            manual_url: AMD_DRIVERS_URL.into(),
                        }
                    }
                },
                Err(e) => {
                    return DriverCheckStatus::CheckFailed {
                        error: format!("Nu s-a putut contacta AMD: {}", e),
                        manual_url: AMD_DRIVERS_URL.into(),
                    }
                }
            };

            let Some((url, version)) = extract_amd_minimalsetup_url(&html) else {
                return DriverCheckStatus::ManualSearchRequired {
                    reason: "Nu s-a putut găsi automat installer-ul AMD curent. Caută manual pe pagina oficială AMD dacă există un driver mai nou decât cel instalat.".into(),
                    manual_url: AMD_DRIVERS_URL.into(),
                };
            };
            if !is_allowed_https_url(&url, DRIVER_ALLOWED_HOSTS) {
                return DriverCheckStatus::ManualSearchRequired {
                    reason: "Adresa AMD returnată nu este pe domeniul oficial de încredere. Deschide manual pagina AMD.".into(),
                    manual_url: AMD_DRIVERS_URL.into(),
                };
            }
            let filename = url
                .rsplit('/')
                .next()
                .filter(|s| s.ends_with(".exe"))
                .unwrap_or("amd-adrenalin-autodetect.exe")
                .to_string();

            DriverCheckStatus::UpdateAvailable {
                package: DriverPackage {
                    title: format!("AMD Software: Adrenalin Edition {} (Auto-Detect)", version),
                    version: version.clone(),
                    release_date: "Actualizat oficial AMD".into(),
                    download_url: url,
                    referer: Some("https://www.amd.com/".into()),
                    filename,
                    install_kind: DriverInstallKind::VendorAutoUpdater,
                    silent_args: vec!["-install".into()],
                    notes: "Installer oficial AMD Auto-Detect care instalează cel mai nou driver Adrenalin pentru placa ta video Radeon.".into(),
                },
                reason: format!("Este disponibil pachetul oficial AMD Adrenalin {}.", version),
            }
        }
    }
}

pub fn check_gpu_driver(adapter: &GpuAdapter) -> GpuDriverReport {
    let sodium_incompatible = is_intel_sodium_incompatible(adapter);
    let status = match adapter.vendor {
        GpuVendor::Intel => resolve_intel_driver(adapter),
        GpuVendor::Nvidia => resolve_nvidia_driver(adapter),
        GpuVendor::Amd => resolve_amd_driver(adapter),
        GpuVendor::Unknown => DriverCheckStatus::ManualSearchRequired {
            reason: "Producătorul plăcii video nu a putut fi recunoscut automat. Caută manual un driver oficial mai nou decât cel instalat.".into(),
            manual_url: INTEL_DOWNLOAD_CENTER_URL.into(),
        },
    };
    GpuDriverReport {
        adapter: adapter.clone(),
        sodium_incompatible,
        status,
    }
}

pub fn check_all_gpu_drivers(adapters: &[GpuAdapter]) -> Vec<GpuDriverReport> {
    adapters.iter().map(check_gpu_driver).collect()
}

pub fn sanitize_driver_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("driver-installer.exe");
    let mut safe: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    safe = safe.replace("..", "_");
    let trimmed = safe.trim_matches('.');
    if trimmed.is_empty() || !trimmed.to_ascii_lowercase().ends_with(".exe") {
        "driver-installer.exe".into()
    } else {
        trimmed.to_string()
    }
}

pub fn are_driver_silent_args_safe(args: &[String]) -> bool {
    args.len() <= 4
        && args
            .iter()
            .all(|a| ALLOWED_DRIVER_SILENT_ARGS.contains(&a.as_str()))
}

fn is_valid_staged_driver_exe(exe_path: &Path, drivers_dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(exe_path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() < MIN_DRIVER_BYTES || meta.len() > MAX_DRIVER_BYTES
    {
        return false;
    }
    let is_exe = exe_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("exe"))
        .unwrap_or(false);
    if !is_exe {
        return false;
    }
    let (Ok(canon_dir), Ok(canon_exe)) = (fs::canonicalize(drivers_dir), fs::canonicalize(exe_path))
    else {
        return false;
    };
    if !canon_exe.starts_with(&canon_dir) {
        return false;
    }
    let mut magic = [0u8; 2];
    let Ok(mut f) = File::open(&canon_exe) else {
        return false;
    };
    f.read_exact(&mut magic).is_ok() && magic == *b"MZ"
}

/// Streams an official driver installer to disk in 64 KB chunks and verifies
/// minimum size and Windows PE `MZ` magic bytes before returning the final path.
pub fn download_driver_package<F>(
    pkg: &DriverPackage,
    paths: &AppPaths,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, Option<u64>),
{
    if !is_allowed_https_url(&pkg.download_url, DRIVER_ALLOWED_HOSTS) {
        return Err("URL-ul driverului nu aparține unui server oficial autorizat.".into());
    }
    if let Some(ref referer) = pkg.referer {
        if !is_allowed_https_url(referer, DRIVER_ALLOWED_HOSTS) {
            return Err("Antetul Referer al driverului nu este pe un domeniu oficial autorizat.".into());
        }
    }

    fs::create_dir_all(&paths.drivers_dir)
        .map_err(|e| format!("Nu s-a putut crea folderul pentru drivere: {}", e))?;

    let safe_name = sanitize_driver_filename(&pkg.filename);
    let final_path = paths.drivers_dir.join(&safe_name);
    let part_path = paths.drivers_dir.join(format!("{}.part", safe_name));

    let client = build_driver_client(600, true).map_err(|e| e.to_string())?;
    let mut req = client.get(&pkg.download_url);
    if let Some(ref referer) = pkg.referer {
        req = req.header(reqwest::header::REFERER, referer);
    }

    let mut resp = req
        .send()
        .map_err(|e| format!("Descărcarea driverului a eșuat: {}", e))?
        .error_for_status()
        .map_err(|e| format!("Serverul oficial a refuzat descărcarea: {}", e))?;

    let total = resp.content_length();
    if let Some(t) = total {
        if t > MAX_DRIVER_BYTES {
            return Err("Fișierul driverului depășește limita maximă de siguranță (2 GB).".into());
        }
    }
    let mut file = File::create(&part_path)
        .map_err(|e| format!("Nu s-a putut crea fișierul temporar: {}", e))?;

    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded: u64 = 0;
    let mut magic = [0u8; 2];
    let mut magic_len: usize = 0;

    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("Eroare la citirea descărcării: {}", e))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_DRIVER_BYTES {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err("Descărcarea driverului a depășit limita maximă de siguranță (2 GB).".into());
        }
        if magic_len < 2 {
            let take = (2 - magic_len).min(n);
            magic[magic_len..magic_len + take].copy_from_slice(&buf[..take]);
            magic_len += take;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("Eroare la scrierea fișierului pe disc: {}", e))?;
        on_progress(downloaded, total);
    }
    file.flush()
        .map_err(|e| format!("Nu s-a putut finaliza scrierea fișierului: {}", e))?;
    drop(file);

    if downloaded < MIN_DRIVER_BYTES || magic != *b"MZ" {
        let _ = fs::remove_file(&part_path);
        return Err(
            "Fișierul descărcat nu este un installer Windows valid (verificarea MZ/dimensiune a eșuat)."
                .into(),
        );
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Nu s-a putut finaliza fișierul driverului: {}", e))?;

    Ok(final_path)
}

#[cfg(windows)]
pub fn run_driver_installer(exe_path: &Path, pkg: &DriverPackage) -> Result<String, String> {
    use std::process::Command;

    if !are_driver_silent_args_safe(&pkg.silent_args) {
        return Err("Argumente neautorizate pentru installer-ul driverului.".into());
    }
    if !is_allowed_https_url(&pkg.download_url, DRIVER_ALLOWED_HOSTS) {
        return Err("Sursa driverului nu este pe un domeniu oficial autorizat.".into());
    }
    let paths = AppPaths::resolve();
    if !is_valid_staged_driver_exe(exe_path, &paths.drivers_dir) {
        return Err("Executabilul driverului nu trece verificarea de integritate și locație.".into());
    }

    match pkg.install_kind {
        DriverInstallKind::StandaloneExe => {
            let status = Command::new(exe_path)
                .args(&pkg.silent_args)
                .status()
                .map_err(|e| format!("Nu s-a putut porni installer-ul driverului: {}", e))?;
            match status.code() {
                Some(0) => Ok(format!(
                    "{} a fost instalat cu succes.",
                    pkg.title
                )),
                Some(3010) => Ok(format!(
                    "{} a fost instalat. Repornește PC-ul pentru finalizare.",
                    pkg.title
                )),
                Some(code) => Err(format!(
                    "Installer-ul {} s-a încheiat cu codul {}.",
                    pkg.title, code
                )),
                None => Err(format!(
                    "Installer-ul {} a fost oprit înainte de finalizare.",
                    pkg.title
                )),
            }
        }
        DriverInstallKind::VendorAutoUpdater => {
            let status = Command::new(exe_path)
                .args(&pkg.silent_args)
                .status()
                .map_err(|e| format!("Nu s-a putut porni utilitarul oficial: {}", e))?;
            match status.code() {
                Some(0) | Some(3010) => {
                    if pkg.download_url == INTEL_DSA_DOWNLOAD_URL {
                        let _ = open::that("https://www.intel.com/content/www/us/en/support/intel-driver-support-assistant.html");
                        Ok("Intel Driver & Support Assistant a fost instalat. Pagina oficială de scanare a fost deschisă pentru a instala ultimul driver WHQL.".into())
                    } else {
                        Ok(format!(
                            "{} a fost pornit și procesat cu succes.",
                            pkg.title
                        ))
                    }
                }
                Some(code) => Err(format!(
                    "Utilitarul {} s-a încheiat cu codul {}.",
                    pkg.title, code
                )),
                None => Err(format!(
                    "Utilitarul {} a fost întrerupt.",
                    pkg.title
                )),
            }
        }
    }
}

#[cfg(not(windows))]
pub fn run_driver_installer(_exe_path: &Path, pkg: &DriverPackage) -> Result<String, String> {
    Err(format!(
        "Instalarea automată pentru {} este disponibilă doar pe Windows 10/11.",
        pkg.title
    ))
}

#[cfg(windows)]
pub fn spawn_detached_driver_job(paths: &AppPaths, job: &DriverBatchJob) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fs::create_dir_all(&paths.drivers_dir)
        .map_err(|e| format!("Nu s-a putut crea folderul pentru drivere: {}", e))?;
    let job_path = driver_job_file(paths);
    let json = serde_json::to_string_pretty(job)
        .map_err(|e| format!("Nu s-a putut serializa sarcina driverului: {}", e))?;
    fs::write(&job_path, json)
        .map_err(|e| format!("Nu s-a putut salva sarcina driverului: {}", e))?;

    Command::new(&job.relaunch_exe)
        .arg(DRIVER_HELPER_FLAG)
        .arg(&job_path)
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Nu s-a putut porni procesul de instalare a driverului: {}", e))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn spawn_detached_driver_job(_paths: &AppPaths, _job: &DriverBatchJob) -> Result<(), String> {
    Err("Instalarea automată a driverelor este disponibilă doar pe Windows 10/11.".into())
}

#[cfg(windows)]
fn wait_for_parent_exit(parent_pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid);
        if !handle.is_null() {
            let wait_res = WaitForSingleObject(handle, 30_000);
            CloseHandle(handle);
            if wait_res != WAIT_OBJECT_0 {
                return false;
            }
        }
    }
    // Let Windows finish unloading OpenGL ICD DLLs before the display driver swaps.
    std::thread::sleep(std::time::Duration::from_millis(800));
    true
}

#[cfg(not(windows))]
fn wait_for_parent_exit(_parent_pid: u32) -> bool {
    true
}

fn write_driver_batch_result(result_path: &Path, result: &DriverBatchResult) {
    if let Some(parent) = result_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(result) {
        let tmp = result_path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, result_path);
        }
    }
}

/// Runs queued GPU driver installers in a clean process with no OpenGL context,
/// writes the results for the next GUI launch, and relaunches the main app.
pub fn run_detached_driver_job(job_path: &Path) {
    let paths = AppPaths::resolve();
    let expected_job_path = driver_job_file(&paths);
    let expected_result_path = driver_result_file(&paths);

    // Strictly restrict job files to our own AppData drivers_dir/pending_driver_job.json
    // and refuse symlinks so untrusted CLI arguments can never execute arbitrary commands.
    let Ok(job_meta) = fs::symlink_metadata(job_path) else {
        return;
    };
    if !job_meta.file_type().is_file() {
        return;
    }
    let (Ok(canon_job), Ok(canon_expected)) = (
        fs::canonicalize(job_path),
        fs::canonicalize(&expected_job_path),
    ) else {
        return;
    };
    if canon_job != canon_expected {
        return;
    }

    let raw = match fs::read_to_string(&canon_job) {
        Ok(s) => s,
        Err(_) => {
            let _ = fs::remove_file(&canon_job);
            return;
        }
    };
    let job: DriverBatchJob = match serde_json::from_str(&raw) {
        Ok(j) => j,
        Err(_) => {
            let _ = fs::remove_file(&canon_job);
            return;
        }
    };

    let mut summary = job.auto_setup_summary;
    let mut warnings = job.auto_setup_warnings;
    let mut outcomes = Vec::new();

    if !wait_for_parent_exit(job.parent_pid) {
        let timeout_msg = "Fereastra principală nu s-a închis în 30 de secunde; instalarea driverului a fost oprită în siguranță pentru a evita un blocaj OpenGL.".to_string();
        for task in &job.tasks {
            if job.from_auto_setup {
                warnings.push(format!("Driver GPU ({}): {}", task.adapter_name, timeout_msg));
            }
            outcomes.push(DriverBatchOutcome {
                adapter_name: task.adapter_name.clone(),
                title: task.package.title.clone(),
                ok: false,
                message: timeout_msg.clone(),
            });
        }
        let result = DriverBatchResult {
            from_auto_setup: job.from_auto_setup,
            auto_setup_summary: summary,
            auto_setup_warnings: warnings,
            outcomes,
        };
        write_driver_batch_result(&expected_result_path, &result);
        let _ = fs::remove_file(&canon_job);
        return;
    }

    for task in &job.tasks {
        let task_res = if !are_driver_silent_args_safe(&task.package.silent_args)
            || !is_allowed_https_url(&task.package.download_url, DRIVER_ALLOWED_HOSTS)
            || !is_valid_staged_driver_exe(&task.exe_path, &paths.drivers_dir)
        {
            Err("Pachetul driverului a fost respins de verificarea de securitate.".into())
        } else {
            run_driver_installer(&task.exe_path, &task.package)
        };
        match task_res {
            Ok(msg) => {
                if job.from_auto_setup {
                    summary.push(format!("Driver GPU ({}): {}", task.adapter_name, msg));
                }
                outcomes.push(DriverBatchOutcome {
                    adapter_name: task.adapter_name.clone(),
                    title: task.package.title.clone(),
                    ok: true,
                    message: msg,
                });
            }
            Err(err) => {
                if job.from_auto_setup {
                    warnings.push(format!("Driver GPU ({}): {}", task.adapter_name, err));
                }
                outcomes.push(DriverBatchOutcome {
                    adapter_name: task.adapter_name.clone(),
                    title: task.package.title.clone(),
                    ok: false,
                    message: err,
                });
            }
        }
    }

    let result = DriverBatchResult {
        from_auto_setup: job.from_auto_setup,
        auto_setup_summary: summary,
        auto_setup_warnings: warnings,
        outcomes,
    };

    write_driver_batch_result(&expected_result_path, &result);
    let _ = fs::remove_file(&canon_job);

    #[cfg(windows)]
    {
        // Always relaunch our own verified executable, never an arbitrary path from JSON.
        if let Ok(self_exe) = std::env::current_exe() {
            let _ = std::process::Command::new(self_exe).spawn();
        }
    }
}

pub fn consume_driver_batch_result(paths: &AppPaths) -> Option<DriverBatchResult> {
    let path = driver_result_file(paths);
    let raw = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_str(&raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_adapter(name: &str, vendor: GpuVendor, ver: &str, date: &str, dev: Option<&str>) -> GpuAdapter {
        GpuAdapter {
            name: name.into(),
            vendor,
            vram_mb: 1024,
            driver_version: ver.into(),
            driver_date: date.into(),
            pci_vendor_id: None,
            pci_device_id: dev.map(|s| s.to_string()),
            is_integrated: vendor == GpuVendor::Intel,
        }
    }

    #[test]
    fn compares_dotted_versions_numerically() {
        assert_eq!(
            compare_dotted_versions("10.18.10.4252", "10.18.10.5161"),
            Ordering::Less
        );
        assert_eq!(
            compare_dotted_versions("10.18.10.5161", "10.18.10.5161"),
            Ordering::Equal
        );
        assert_eq!(
            compare_dotted_versions("566.36", "560.94"),
            Ordering::Greater
        );
        assert_eq!(
            compare_dotted_versions("10.18.10.999", "10.18.10.1000"),
            Ordering::Less
        );
    }

    #[test]
    fn detects_sodium_incompatible_intel_4252() {
        let old = mk_adapter(
            "Intel(R) HD Graphics 4000",
            GpuVendor::Intel,
            "10.18.10.4252",
            "8-4-2015",
            Some("0166"),
        );
        let fixed = mk_adapter(
            "Intel(R) HD Graphics 4000",
            GpuVendor::Intel,
            "10.18.10.5161",
            "8-6-2020",
            Some("0166"),
        );
        assert!(is_intel_sodium_incompatible(&old));
        assert!(!is_intel_sodium_incompatible(&fixed));

        match resolve_intel_driver(&old) {
            DriverCheckStatus::UpdateAvailable { package, reason } => {
                assert_eq!(package.version, INTEL_GEN7_DRIVER_VERSION);
                assert_eq!(package.download_url, INTEL_GEN7_DOWNLOAD_URL);
                assert!(reason.contains("Sodium"));
            }
            other => panic!("expected UpdateAvailable, got {:?}", other),
        }

        assert!(matches!(
            resolve_intel_driver(&fixed),
            DriverCheckStatus::AlreadyUpToDate { .. }
        ));
    }

    #[test]
    fn classifies_intel_generations_correctly() {
        let sandy = mk_adapter("Intel(R) HD Graphics 3000", GpuVendor::Intel, "9.17.10.4459", "", Some("0116"));
        assert_eq!(classify_intel_gpu(&sandy), IntelGeneration::PreGen7Unsupported);
        assert!(matches!(
            resolve_intel_driver(&sandy),
            DriverCheckStatus::ManualSearchRequired { .. }
        ));

        let haswell = mk_adapter("Intel(R) HD Graphics 4600", GpuVendor::Intel, "20.19.15.4531", "", Some("0412"));
        assert_eq!(classify_intel_gpu(&haswell), IntelGeneration::Gen75Or8HaswellBroadwell);

        let iris = mk_adapter("Intel(R) Iris(R) Xe Graphics", GpuVendor::Intel, "31.0.101.4502", "", None);
        assert_eq!(classify_intel_gpu(&iris), IntelGeneration::ModernDch);
    }

    #[test]
    fn converts_nvidia_registry_version() {
        assert_eq!(
            parse_nvidia_windows_driver_version("32.0.15.6636").as_deref(),
            Some("566.36")
        );
        assert_eq!(
            parse_nvidia_windows_driver_version("31.0.15.3623").as_deref(),
            Some("536.23")
        );
        assert_eq!(parse_nvidia_windows_driver_version("10.18.10.4252"), None);
    }

    #[test]
    fn parses_nvidia_xml_and_separates_laptop_vs_desktop() {
        let xml = r#"
<LookupValueSearch>
<LookupValues>
<LookupValue ParentID="127"><Name>NVIDIA GeForce RTX 4060</Name><Value>1023</Value></LookupValue>
<LookupValue ParentID="129"><Name>GeForce RTX 4060 Laptop GPU</Name><Value>1007</Value></LookupValue>
<LookupValue ParentID="107"><Name>GeForce GTX 1060</Name><Value>816</Value></LookupValue>
</LookupValues>
</LookupValueSearch>"#;

        let entries = parse_nvidia_lookup_xml(xml);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            match_nvidia_pfid("NVIDIA GeForce RTX 4060", &entries).map(|x| x.1),
            Some("1023".into())
        );
        assert_eq!(
            match_nvidia_pfid("NVIDIA GeForce RTX 4060 Laptop GPU", &entries).map(|x| x.1),
            Some("1007".into())
        );
        assert_eq!(
            match_nvidia_pfid("NVIDIA GeForce GTX 1060 6GB", &entries).map(|x| x.1),
            Some("816".into())
        );
        assert_eq!(match_nvidia_pfid("NVIDIA GeForce GTX 1060 Laptop GPU", &entries), None);
    }

    #[test]
    fn classifies_amd_branches_and_extracts_minimalsetup() {
        assert_eq!(classify_amd_gpu("AMD Radeon RX 6700 XT"), AmdBranch::ModernRdna);
        assert_eq!(classify_amd_gpu("AMD Radeon(TM) Graphics"), AmdBranch::ModernRdna);
        assert_eq!(classify_amd_gpu("Radeon RX 580 Series"), AmdBranch::PolarisVega2581);
        assert_eq!(classify_amd_gpu("AMD Radeon(TM) Vega 8 Graphics"), AmdBranch::PolarisVega2581);
        assert_eq!(classify_amd_gpu("AMD Radeon R9 380 Series"), AmdBranch::GcnLegacy2261);
        assert_eq!(classify_amd_gpu("AMD Radeon HD 6450"), AmdBranch::UnsupportedLegacy);

        let html = r#"<a href="https://drivers.amd.com/drivers/installer/26.20/whql/amd-software-adrenalin-edition-26.12.1-minimalsetup-261214_web.exe">Download</a>"#;
        let extracted = extract_amd_minimalsetup_url(html).expect("must extract minimalsetup");
        assert_eq!(extracted.1, "26.12.1");
        assert!(is_allowed_https_url(&extracted.0, DRIVER_ALLOWED_HOSTS));
    }

    #[test]
    fn all_hardcoded_driver_urls_are_trusted_https() {
        for url in [
            INTEL_GEN7_DOWNLOAD_URL,
            INTEL_GEN8_DOWNLOAD_URL,
            INTEL_DSA_DOWNLOAD_URL,
            AMD_GCN_LEGACY_URL,
            AMD_VEGA_POLARIS_URL,
        ] {
            assert!(
                is_allowed_https_url(url, DRIVER_ALLOWED_HOSTS),
                "untrusted driver URL: {}",
                url
            );
        }
    }

    #[test]
    fn driver_batch_job_and_result_roundtrip_and_consume() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().to_path_buf());
        fs::create_dir_all(&paths.drivers_dir).unwrap();

        let job = DriverBatchJob {
            parent_pid: 4242,
            relaunch_exe: dir.path().join("crp-optimizer.exe"),
            result_path: driver_result_file(&paths),
            from_auto_setup: true,
            auto_setup_summary: vec!["Step 1 ok".into()],
            auto_setup_warnings: vec![],
            tasks: vec![DriverInstallTask {
                adapter_name: "Intel(R) HD Graphics 4000".into(),
                exe_path: dir.path().join("win64_15.33.53.5161.exe"),
                package: DriverPackage {
                    title: "Intel Graphics Driver 15.33.53.5161".into(),
                    version: INTEL_GEN7_DRIVER_VERSION.into(),
                    release_date: "11/2020".into(),
                    download_url: INTEL_GEN7_DOWNLOAD_URL.into(),
                    referer: None,
                    filename: "win64_15.33.53.5161.exe".into(),
                    install_kind: DriverInstallKind::StandaloneExe,
                    silent_args: vec!["-s".into(), "-overwrite".into()],
                    notes: "test".into(),
                },
            }],
        };

        let job_json = serde_json::to_string(&job).unwrap();
        let parsed_job: DriverBatchJob = serde_json::from_str(&job_json).unwrap();
        assert_eq!(parsed_job.parent_pid, 4242);
        assert!(parsed_job.from_auto_setup);
        assert_eq!(parsed_job.tasks.len(), 1);
        assert_eq!(parsed_job.tasks[0].package.version, INTEL_GEN7_DRIVER_VERSION);

        let res = DriverBatchResult {
            from_auto_setup: true,
            auto_setup_summary: vec!["Step 1 ok".into(), "Driver ok".into()],
            auto_setup_warnings: vec!["Notice".into()],
            outcomes: vec![DriverBatchOutcome {
                adapter_name: "Intel(R) HD Graphics 4000".into(),
                title: "Intel Graphics Driver 15.33.53.5161".into(),
                ok: true,
                message: "Instalat cu succes.".into(),
            }],
        };
        let res_path = driver_result_file(&paths);
        fs::write(&res_path, serde_json::to_string(&res).unwrap()).unwrap();

        let consumed = consume_driver_batch_result(&paths).expect("must consume result");
        assert!(consumed.from_auto_setup);
        assert_eq!(consumed.outcomes.len(), 1);
        assert!(consumed.outcomes[0].ok);
        assert!(!res_path.exists(), "result file must be deleted after reading");
        assert!(consume_driver_batch_result(&paths).is_none());
    }

    #[test]
    fn driver_filename_and_args_validation_blocks_unsafe_inputs() {
        assert_eq!(
            sanitize_driver_filename("../../evil.exe"),
            "evil.exe"
        );
        assert_eq!(
            sanitize_driver_filename(".."),
            "driver-installer.exe"
        );
        assert_eq!(
            sanitize_driver_filename("not_exe.bat"),
            "driver-installer.exe"
        );
        assert!(are_driver_silent_args_safe(&[
            "-s".into(),
            "-overwrite".into()
        ]));
        assert!(are_driver_silent_args_safe(&[
            "-passive".into(),
            "-noreboot".into()
        ]));
        assert!(!are_driver_silent_args_safe(&["/c".into(), "calc.exe".into()]));
    }
}
