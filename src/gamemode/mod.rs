use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessesToUpdate, System};

use crate::backup::BackupState;
use crate::system::{GpuVendor, SystemInfo};

pub const ULTIMATE_PERF_GUID: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
pub const HIGH_PERF_GUID: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// Intel Graphics Settings subgroup and Power Plan setting GUIDs.
/// Setting index `2` = Maximum Performance (locks Bay Trail / Intel iGPU at max clock).
pub const INTEL_GFX_SUBGROUP_GUID: &str = "44f3beca-a7c0-460e-9df2-bb8b99e0cba6";
pub const INTEL_GFX_POWER_PLAN_GUID: &str = "3619c3f2-afb2-4afc-b0e9-e7fef372de36";

/// System-critical and Minecraft process names that Game Mode will NEVER terminate.
pub const PROTECTED_PROCESSES: &[&str] = &[
    "javaw.exe",
    "java.exe",
    "java",
    "minecraft.exe",
    "explorer.exe",
    "dwm.exe",
    "csrss.exe",
    "lsass.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "smss.exe",
    "svchost.exe",
    "system",
    "registry",
    "audiodg.exe",
    "sihost.exe",
    "taskhostw.exe",
    "crp-optimizer.exe",
    "crp-optimizer",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseCandidate {
    pub process_name: String,
    pub label_ro: String,
    pub enabled: bool,
}

impl CloseCandidate {
    pub fn default_list() -> Vec<Self> {
        if cfg!(target_os = "linux") {
            // Never expose Windows .exe process lists on Linux.
            return Vec::new();
        }
        Self::windows_default_list()
    }

    pub fn windows_default_list() -> Vec<Self> {
        vec![
            Self {
                process_name: "OneDrive.exe".into(),
                label_ro: "Microsoft OneDrive (sincronizare fundal)".into(),
                enabled: true,
            },
            Self {
                process_name: "Widgets.exe".into(),
                label_ro: "Windows Widgets (WebView2)".into(),
                enabled: true,
            },
            Self {
                process_name: "WidgetService.exe".into(),
                label_ro: "Windows Widget Service".into(),
                enabled: true,
            },
            Self {
                process_name: "PhoneExperienceHost.exe".into(),
                label_ro: "Phone Link (PhoneExperienceHost)".into(),
                enabled: true,
            },
            Self {
                process_name: "YourPhone.exe".into(),
                label_ro: "Your Phone".into(),
                enabled: true,
            },
            Self {
                process_name: "GameBarPresenceWriter.exe".into(),
                label_ro: "Xbox Game Bar Presence Writer".into(),
                enabled: true,
            },
            Self {
                process_name: "Copilot.exe".into(),
                label_ro: "Windows Copilot (fundal)".into(),
                enabled: true,
            },
            Self {
                process_name: "SearchHost.exe".into(),
                label_ro: "Windows Search Host (fundal)".into(),
                enabled: false,
            },
            Self {
                process_name: "Teams.exe".into(),
                label_ro: "Microsoft Teams".into(),
                enabled: true,
            },
            Self {
                process_name: "ms-teams.exe".into(),
                label_ro: "Microsoft Teams (nou)".into(),
                enabled: true,
            },
            Self {
                process_name: "msedge.exe".into(),
                label_ro: "Microsoft Edge".into(),
                enabled: false,
            },
            Self {
                process_name: "chrome.exe".into(),
                label_ro: "Google Chrome".into(),
                enabled: false,
            },
            Self {
                process_name: "brave.exe".into(),
                label_ro: "Brave Browser".into(),
                enabled: false,
            },
            Self {
                process_name: "EpicGamesLauncher.exe".into(),
                label_ro: "Epic Games Launcher".into(),
                enabled: true,
            },
            Self {
                process_name: "Battle.net.exe".into(),
                label_ro: "Battle.net".into(),
                enabled: true,
            },
            Self {
                process_name: "Spotify.exe".into(),
                label_ro: "Spotify".into(),
                enabled: false,
            },
            Self {
                process_name: "Discord.exe".into(),
                label_ro: "Discord (nebifat implicit)".into(),
                enabled: false,
            },
            Self {
                process_name: "steam.exe".into(),
                label_ro: "Steam (nebifat implicit)".into(),
                enabled: false,
            },
        ]
    }
}

#[derive(Debug, Clone, Default)]
pub struct GameModeReport {
    pub active: bool,
    pub closed_processes: usize,
    pub trimmed_processes: usize,
    pub pinned_mc_pids: Vec<u32>,
    pub ecore_background_pids: Vec<u32>,
    pub power_plan_switched: bool,
    pub intel_gfx_boosted: bool,
    pub standby_purged: bool,
    pub wsearch_paused: bool,
    pub timer_boosted: bool,
    pub summary_ro: String,
}

#[derive(Default)]
pub struct GameModeController {
    pub active: bool,
    pub previous_power_guid: Option<String>,
    pub pinned_mc_pids: Vec<u32>,
    pub ecore_pids: Vec<u32>,
    pub timer_boosted: bool,
    pub wsearch_paused: bool,
    pub intel_gfx_boosted: bool,
}

impl Drop for GameModeController {
    fn drop(&mut self) {
        if self.active {
            let mut dummy = BackupState::default();
            let _ = self.deactivate(&mut dummy);
        }
    }
}

pub fn is_protected_process(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    PROTECTED_PROCESSES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&lower))
}

pub fn is_minecraft_java_process(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "javaw.exe" || lower == "java.exe" || (cfg!(unix) && lower == "java")
}

/// Identifies low-TDP mobile/budget CPUs where forcing a 1ms system timer interrupt
/// wastes CPU cycles and thermal headroom without frame-time benefit.
pub fn is_low_tdp_cpu(cpu_model: &str) -> bool {
    let lower = cpu_model.trim().to_ascii_lowercase();
    const LOW_TDP_MARKERS: &[&str] = &[
        "celeron",
        "pentium",
        "atom",
        "athlon",
        "silver",
        "n100",
        "n95",
        "n200",
        "n300",
        "e1-",
        "e2-",
        "a4-",
        "a6-",
        "a9-",
    ];
    if LOW_TDP_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    // Mobile ultra-low-voltage suffixes (e.g. i3-7020U, i5-8250U, m3-7Y30)
    for token in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        if token.len() >= 4
            && token.chars().any(|c| c.is_ascii_digit())
            && (token.ends_with('u') || token.ends_with('y'))
        {
            return true;
        }
    }
    false
}

/// Gates `timeBeginPeriod(1)` off on `<= 4`-core low-TDP CPUs (and dual-core CPUs).
pub fn should_boost_timer_resolution(sys_info: &SystemInfo) -> bool {
    if sys_info.logical_cores <= 2 {
        return false;
    }
    if sys_info.logical_cores <= 4 && is_low_tdp_cpu(&sys_info.cpu_model) {
        return false;
    }
    true
}

impl GameModeController {
    pub fn activate(
        &mut self,
        sys_info: &SystemInfo,
        candidates: &[CloseCandidate],
        backup_state: &mut BackupState,
    ) -> GameModeReport {
        if cfg!(target_os = "linux") {
            let gm_avail = sys_info
                .linux_diag
                .as_ref()
                .map(|d| d.gamemode_available)
                .unwrap_or(false);
            self.active = true;
            return GameModeReport {
                active: true,
                summary_ro: if gm_avail {
                    "Pe Linux, Feral GameMode (gamemoderun) este disponibil! Activează 'Wrapper Feral GameMode' în tab-ul 2. Optimizări Linux pentru aplicare automată per-instanță fără root.".into()
                } else {
                    "Pe Linux, instalează pachetul 'gamemode' (Feral GameMode) din pacman/apt/dnf pentru optimizare CPU/I/O automată la lansarea Minecraft.".into()
                },
                ..Default::default()
            };
        }

        let mut report = GameModeReport::default();

        // 1. Capture and switch power plan safely
        if self.previous_power_guid.is_none() {
            if let Some(prev) = get_active_power_plan_guid() {
                self.previous_power_guid = Some(prev.clone());
                if backup_state.saved_power_plan_guid.is_none() {
                    backup_state.saved_power_plan_guid = Some(prev);
                }
            }
        }
        report.power_plan_switched = switch_to_performance_power_plan();

        // 1b. Lock Intel iGPU power plan to Maximum Performance (index 2) when Intel GPU is present
        let has_intel_gpu = sys_info.gpu_vendor == GpuVendor::Intel
            || sys_info.gpus.iter().any(|g| g.vendor == GpuVendor::Intel);
        if has_intel_gpu {
            self.intel_gfx_boosted = set_intel_graphics_power_plan(2);
            report.intel_gfx_boosted = self.intel_gfx_boosted;
        }

        // 2. Enable 1ms timer resolution only when safe for the CPU TDP/core count
        if !self.timer_boosted && should_boost_timer_resolution(sys_info) {
            self.timer_boosted = set_timer_resolution_1ms(true);
        }
        report.timer_boosted = self.timer_boosted;

        // 2b. Pause Windows Search indexer (WSearch) while Game Mode is active
        if !self.wsearch_paused && pause_wsearch_if_running() {
            self.wsearch_paused = true;
            report.wsearch_paused = true;
        }

        // 3. Close user-approved non-protected background apps
        let approved_names: HashSet<String> = candidates
            .iter()
            .filter(|c| c.enabled && !is_protected_process(&c.process_name))
            .map(|c| c.process_name.to_ascii_lowercase())
            .collect();

        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All);

        let mut mc_pids = Vec::new();
        let mut bg_pids = Vec::new();

        for (pid, proc_info) in sys.processes() {
            let name = proc_info.name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            let raw_pid = pid.as_u32();

            if is_minecraft_java_process(&lower) {
                mc_pids.push(raw_pid);
                continue;
            }

            if is_protected_process(&lower) {
                continue;
            }

            if approved_names.contains(&lower) {
                if proc_info.kill() {
                    report.closed_processes += 1;
                }
                continue;
            }

            if is_background_ecore_candidate(&lower) {
                bg_pids.push(raw_pid);
            }
        }

        // 4. Trim idle working sets on background apps + one-shot Standby List purge
        report.trimmed_processes = trim_background_working_sets(&bg_pids);
        report.standby_purged = purge_standby_list_once();

        // 5. Hybrid CPU affinity, EcoQoS opt-out & priority boost for Minecraft (`javaw.exe`)
        for pid in &mc_pids {
            boost_minecraft_process(*pid, sys_info);
        }
        if sys_info.hybrid_cpu.is_hybrid && !sys_info.hybrid_cpu.e_core_cpu_set_ids.is_empty() {
            for pid in &bg_pids {
                assign_process_cpu_sets(*pid, &sys_info.hybrid_cpu.e_core_cpu_set_ids);
                if !self.ecore_pids.contains(pid) {
                    self.ecore_pids.push(*pid);
                }
            }
            report.ecore_background_pids = bg_pids;
        }

        for pid in &mc_pids {
            if !self.pinned_mc_pids.contains(pid) {
                self.pinned_mc_pids.push(*pid);
            }
        }
        report.pinned_mc_pids = mc_pids;
        self.active = true;
        report.active = true;

        let cpu_note = if sys_info.hybrid_cpu.is_hybrid {
            format!(
                "afinitate hibridă activă ({} P-core pt. Minecraft, {} E-core pt. fundal)",
                sys_info.hybrid_cpu.p_core_logical_count,
                sys_info.hybrid_cpu.e_core_logical_count
            )
        } else {
            "prioritate ridicată și EcoQoS dezactivat pentru Minecraft".into()
        };

        report.summary_ro = format!(
            "Game Mode activ: {} aplicații închise, {} procese curățate în RAM, {} procese Minecraft optimizate ({}).",
            report.closed_processes,
            report.trimmed_processes,
            report.pinned_mc_pids.len(),
            cpu_note
        );
        report
    }

    /// Re-scans for newly launched Minecraft `javaw.exe` instances while Game Mode is active.
    pub fn refresh_minecraft_pinning(&mut self, sys_info: &SystemInfo) -> usize {
        if !self.active {
            return 0;
        }
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All);
        let mut count = 0usize;
        for (pid, proc_info) in sys.processes() {
            let name = proc_info.name().to_string_lossy();
            if is_minecraft_java_process(&name) {
                let raw_pid = pid.as_u32();
                boost_minecraft_process(raw_pid, sys_info);
                if !self.pinned_mc_pids.contains(&raw_pid) {
                    self.pinned_mc_pids.push(raw_pid);
                }
                count += 1;
            }
        }
        count
    }

    pub fn deactivate(&mut self, backup_state: &mut BackupState) -> String {
        if cfg!(target_os = "linux") {
            self.active = false;
            return "Modul informativ Game Mode Linux a fost oprit (wrapper-ul per-instanță rămâne controlat din tab-ul 2. Optimizări Linux).".into();
        }

        // Restore Minecraft process priority, EcoQoS default & clear CPU set pinning
        for pid in self.pinned_mc_pids.drain(..) {
            reset_process_priority_and_affinity(pid);
        }
        // Clear E-core pinning on background processes
        for pid in self.ecore_pids.drain(..) {
            clear_process_cpu_sets(pid);
        }

        // Release timer resolution
        if self.timer_boosted {
            set_timer_resolution_1ms(false);
            self.timer_boosted = false;
        }

        // Resume Windows Search if we paused it
        if self.wsearch_paused {
            resume_wsearch();
            self.wsearch_paused = false;
        }

        // Restore Intel iGPU power plan to Balanced before switching power scheme back
        if self.intel_gfx_boosted {
            let _ = set_intel_graphics_power_plan(1);
            self.intel_gfx_boosted = false;
        }

        // Restore previous power plan
        let guid = self
            .previous_power_guid
            .take()
            .or_else(|| backup_state.saved_power_plan_guid.take());
        if let Some(prev_guid) = guid {
            let _ = set_power_plan_guid(&prev_guid);
            backup_state.saved_power_plan_guid = None;
        }

        self.active = false;
        "Game Mode oprit. Planul de alimentare, WSearch, prioritatea și afinitatea CPU au fost restaurate.".into()
    }
}

pub fn is_background_ecore_candidate(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "chrome.exe"
            | "msedge.exe"
            | "brave.exe"
            | "firefox.exe"
            | "opera.exe"
            | "discord.exe"
            | "spotify.exe"
            | "steam.exe"
            | "steamwebhelper.exe"
            | "onedrive.exe"
            | "teams.exe"
            | "ms-teams.exe"
            | "epicgameslauncher.exe"
            | "obs64.exe"
            | "widgets.exe"
            | "widgetservice.exe"
            | "phoneexperiencehost.exe"
            | "yourphone.exe"
            | "gamebarpresencewriter.exe"
            | "searchhost.exe"
            | "copilot.exe"
    )
}

#[cfg(windows)]
fn get_active_power_plan_guid() -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("powercfg.exe")
        .arg("/getactivescheme")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    extract_guid(&text)
}

#[cfg(not(windows))]
fn get_active_power_plan_guid() -> Option<String> {
    Some("381b4222-f694-41f0-9685-ff5bb260df2e".into())
}

pub fn extract_guid(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '-');
        if trimmed.len() == 36
            && trimmed.chars().enumerate().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
        {
            return Some(trimmed.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(windows)]
fn set_power_plan_guid(guid: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if extract_guid(guid).is_none() {
        return false;
    }
    Command::new("powercfg.exe")
        .args(["/setactive", guid])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn set_power_plan_guid(guid: &str) -> bool {
    extract_guid(guid).is_some()
}

/// Finds an existing Ultimate Performance scheme GUID from `powercfg /list` output
/// so repeated Game Mode activations reuse it instead of duplicating schemes endlessly.
pub fn find_existing_ultimate_perf_guid(powercfg_list: &str) -> Option<String> {
    for line in powercfg_list.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("ultimate performance")
            || lower.contains("performanta suprema")
            || lower.contains("performanță supremă")
            || lower.contains(ULTIMATE_PERF_GUID)
        {
            if let Some(guid) = extract_guid(line) {
                return Some(guid);
            }
        }
    }
    None
}

#[cfg(windows)]
fn switch_to_performance_power_plan() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if set_power_plan_guid(ULTIMATE_PERF_GUID) {
        return true;
    }
    if let Ok(list_out) = Command::new("powercfg.exe")
        .arg("/list")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if list_out.status.success() {
            let text = String::from_utf8_lossy(&list_out.stdout);
            if let Some(existing_guid) = find_existing_ultimate_perf_guid(&text) {
                if set_power_plan_guid(&existing_guid) {
                    return true;
                }
            }
        }
    }
    if let Ok(out) = Command::new("powercfg.exe")
        .args(["/duplicatescheme", ULTIMATE_PERF_GUID])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(new_guid) = extract_guid(&text) {
                if set_power_plan_guid(&new_guid) {
                    return true;
                }
            }
        }
    }
    set_power_plan_guid(HIGH_PERF_GUID)
}

#[cfg(not(windows))]
fn switch_to_performance_power_plan() -> bool {
    true
}

/// Sets the Intel Graphics Power Plan value (`0` = Max Battery, `1` = Balanced, `2` = Max Performance)
/// on both AC and DC for the active scheme.
#[cfg(windows)]
fn set_intel_graphics_power_plan(index: u32) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let idx_str = index.to_string();
    let ac = Command::new("powercfg.exe")
        .args([
            "/setacvalueindex",
            "SCHEME_CURRENT",
            INTEL_GFX_SUBGROUP_GUID,
            INTEL_GFX_POWER_PLAN_GUID,
            &idx_str,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let dc = Command::new("powercfg.exe")
        .args([
            "/setdcvalueindex",
            "SCHEME_CURRENT",
            INTEL_GFX_SUBGROUP_GUID,
            INTEL_GFX_POWER_PLAN_GUID,
            &idx_str,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ac || dc {
        let _ = Command::new("powercfg.exe")
            .args(["/setactive", "SCHEME_CURRENT"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        true
    } else {
        false
    }
}

#[cfg(not(windows))]
fn set_intel_graphics_power_plan(_index: u32) -> bool {
    true
}

#[cfg(windows)]
fn pause_wsearch_if_running() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let query = match Command::new("sc.exe")
        .args(["query", "WSearch"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(o) => o,
        Err(_) => return false,
    };
    let text = String::from_utf8_lossy(&query.stdout);
    if !text.contains("RUNNING") {
        return false;
    }
    Command::new("sc.exe")
        .args(["stop", "WSearch"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn pause_wsearch_if_running() -> bool {
    true
}

#[cfg(windows)]
fn resume_wsearch() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("sc.exe")
        .args(["start", "WSearch"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(not(windows))]
fn resume_wsearch() {}

/// Performs a one-shot Windows Standby List purge via `NtSetSystemInformation`
/// after enabling `SeProfileSingleProcessPrivilege` on the current process token.
#[cfg(windows)]
fn purge_standby_list_once() -> bool {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
    const MEMORY_PURGE_STANDBY_LIST: i32 = 4;

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            return false;
        }

        let priv_name: Vec<u16> = "SeProfileSingleProcessPrivilege\0"
            .encode_utf16()
            .collect();
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        let lookup_ok = LookupPrivilegeValueW(std::ptr::null(), priv_name.as_ptr(), &mut luid) != 0;
        if lookup_ok {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            AdjustTokenPrivileges(
                token,
                0,
                &tp,
                std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
        CloseHandle(token);
        if !lookup_ok {
            return false;
        }

        let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let hmod = GetModuleHandleW(ntdll_name.as_ptr());
        if hmod.is_null() {
            return false;
        }
        let proc = GetProcAddress(hmod, b"NtSetSystemInformation\0".as_ptr());
        let Some(func) = proc else {
            return false;
        };
        type NtSetSystemInformationFn =
            unsafe extern "system" fn(u32, *const c_void, u32) -> i32;
        let nt_set_sys_info: NtSetSystemInformationFn = std::mem::transmute(func);
        let cmd = MEMORY_PURGE_STANDBY_LIST;
        let status = nt_set_sys_info(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&cmd as *const i32).cast::<c_void>(),
            std::mem::size_of::<i32>() as u32,
        );
        status == 0
    }
}

#[cfg(not(windows))]
fn purge_standby_list_once() -> bool {
    true
}

#[cfg(windows)]
fn set_timer_resolution_1ms(enable: bool) -> bool {
    use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    unsafe {
        if enable {
            timeBeginPeriod(1) == 0
        } else {
            timeEndPeriod(1) == 0
        }
    }
}

#[cfg(not(windows))]
fn set_timer_resolution_1ms(enable: bool) -> bool {
    enable
}

#[cfg(windows)]
fn trim_background_working_sets(pids: &[u32]) -> usize {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    };

    let mut count = 0usize;
    for &pid in pids {
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
                0,
                pid,
            )
        };
        if !handle.is_null() {
            let ok = unsafe { EmptyWorkingSet(handle) };
            unsafe { CloseHandle(handle) };
            if ok != 0 {
                count += 1;
            }
        }
    }
    count
}

#[cfg(not(windows))]
fn trim_background_working_sets(pids: &[u32]) -> usize {
    pids.len()
}

#[cfg(windows)]
fn boost_minecraft_process(pid: u32, sys_info: &SystemInfo) {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessDefaultCpuSets,
        SetProcessInformation, HIGH_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        PROCESS_SET_INFORMATION, PROCESS_SET_LIMITED_INFORMATION,
    };

    let handle = unsafe {
        OpenProcess(
            PROCESS_SET_INFORMATION | PROCESS_SET_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return;
    }

    unsafe {
        SetPriorityClass(handle, HIGH_PRIORITY_CLASS);

        // Opt out of Windows EcoQoS power throttling for Minecraft javaw.exe
        let throttling = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&throttling as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );

        if sys_info.hybrid_cpu.is_hybrid && !sys_info.hybrid_cpu.p_core_cpu_set_ids.is_empty() {
            SetProcessDefaultCpuSets(
                handle,
                sys_info.hybrid_cpu.p_core_cpu_set_ids.as_ptr(),
                sys_info.hybrid_cpu.p_core_cpu_set_ids.len() as u32,
            );
        }
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn boost_minecraft_process(_pid: u32, _sys_info: &SystemInfo) {}

#[cfg(windows)]
fn assign_process_cpu_sets(pid: u32, cpu_set_ids: &[u32]) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SetProcessDefaultCpuSets, PROCESS_SET_LIMITED_INFORMATION,
    };

    if cpu_set_ids.is_empty() {
        return;
    }
    let handle = unsafe { OpenProcess(PROCESS_SET_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return;
    }
    unsafe {
        SetProcessDefaultCpuSets(handle, cpu_set_ids.as_ptr(), cpu_set_ids.len() as u32);
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn assign_process_cpu_sets(_pid: u32, _cpu_set_ids: &[u32]) {}

#[cfg(windows)]
fn clear_process_cpu_sets(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SetProcessDefaultCpuSets, PROCESS_SET_LIMITED_INFORMATION,
    };

    let handle = unsafe { OpenProcess(PROCESS_SET_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return;
    }
    unsafe {
        SetProcessDefaultCpuSets(handle, std::ptr::null(), 0);
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn clear_process_cpu_sets(_pid: u32) {}

#[cfg(windows)]
fn reset_process_priority_and_affinity(pid: u32) {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessDefaultCpuSets,
        SetProcessInformation, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION, PROCESS_SET_LIMITED_INFORMATION,
    };

    let handle = unsafe {
        OpenProcess(
            PROCESS_SET_INFORMATION | PROCESS_SET_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return;
    }
    unsafe {
        SetPriorityClass(handle, NORMAL_PRIORITY_CLASS);
        let reset_throttling = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        };
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&reset_throttling as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        SetProcessDefaultCpuSets(handle, std::ptr::null(), 0);
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn reset_process_priority_and_affinity(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::HybridCpuLayout;

    fn mock_sys_cpu(model: &str, logical_cores: usize) -> SystemInfo {
        SystemInfo {
            os_name: "Windows 10".into(),
            os_build: "19045".into(),
            cpu_model: model.into(),
            logical_cores,
            physical_cores: logical_cores,
            hybrid_cpu: HybridCpuLayout::from_cpu_sets(&[]),
            total_ram_mb: 4096,
            available_ram_mb: 2048,
            gpu_model: "Intel(R) HD Graphics".into(),
            gpu_vendor: GpuVendor::Intel,
            gpu_vram_mb: 512,
            gpu_driver_version: String::new(),
            gpus: Vec::new(),
            has_touchscreen: false,
            is_admin: true,
            hwid: "a".repeat(64),
            device_name: "TEST-PC (Desktop)".into(),
            is_laptop: false,
            storage_kind: crate::system::StorageKind::Ssd,
            linux_diag: None,
        }
    }

    #[test]
    fn protected_process_list_never_allows_killing_minecraft_or_system() {
        assert!(is_protected_process("javaw.exe"));
        assert!(is_protected_process("JAVA.EXE"));
        assert!(is_protected_process("java"));
        assert!(is_protected_process("explorer.exe"));
        assert!(is_protected_process("csrss.exe"));
        assert!(is_protected_process("dwm.exe"));
        assert!(is_protected_process("crp-optimizer"));
        assert!(!is_protected_process("OneDrive.exe"));
    }

    #[test]
    fn discord_and_steam_are_unchecked_by_default_and_bloat_candidates_exist() {
        #[cfg(target_os = "linux")]
        assert!(CloseCandidate::default_list().is_empty());

        let list = CloseCandidate::windows_default_list();
        let discord = list.iter().find(|c| c.process_name == "Discord.exe").unwrap();
        let steam = list.iter().find(|c| c.process_name == "steam.exe").unwrap();
        assert!(!discord.enabled);
        assert!(!steam.enabled);

        for proc_name in [
            "Widgets.exe",
            "WidgetService.exe",
            "PhoneExperienceHost.exe",
            "YourPhone.exe",
            "GameBarPresenceWriter.exe",
            "SearchHost.exe",
            "Copilot.exe",
        ] {
            assert!(
                list.iter().any(|c| c.process_name == proc_name),
                "Missing CloseCandidate: {}",
                proc_name
            );
            assert!(
                is_background_ecore_candidate(&proc_name.to_ascii_lowercase()),
                "Missing working-set trim candidate: {}",
                proc_name
            );
        }
    }

    #[test]
    fn timer_resolution_boost_is_gated_off_on_low_tdp_quad_core_cpus() {
        let bay_trail = mock_sys_cpu("Intel(R) Pentium(R) CPU N3540 @ 2.16GHz", 4);
        assert!(!should_boost_timer_resolution(&bay_trail));

        let mobile_u = mock_sys_cpu("Intel(R) Core(TM) i3-7020U CPU @ 2.30GHz", 4);
        assert!(!should_boost_timer_resolution(&mobile_u));

        let desktop_i5 = mock_sys_cpu("Intel(R) Core(TM) i5-12450HX", 12);
        assert!(should_boost_timer_resolution(&desktop_i5));
    }

    #[test]
    fn extracts_powercfg_guid_correctly() {
        let sample = "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)";
        assert_eq!(
            extract_guid(sample).as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        assert_eq!(extract_guid("not a guid"), None);
    }

    #[test]
    fn reuses_existing_ultimate_perf_guid_from_powercfg_list() {
        let list = "\
Existing Power Schemes (* Active)\n\
-----------------------------------\n\
Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *\n\
Power Scheme GUID: a1b2c3d4-1111-2222-3333-444455556666  (Ultimate Performance)\n";
        assert_eq!(
            find_existing_ultimate_perf_guid(list).as_deref(),
            Some("a1b2c3d4-1111-2222-3333-444455556666")
        );
        assert_eq!(
            find_existing_ultimate_perf_guid("Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *"),
            None
        );
    }
}
