use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessesToUpdate, System};

use crate::backup::BackupState;
use crate::system::SystemInfo;

pub const ULTIMATE_PERF_GUID: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
pub const HIGH_PERF_GUID: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// System-critical and Minecraft process names that Game Mode will NEVER terminate.
pub const PROTECTED_PROCESSES: &[&str] = &[
    "javaw.exe",
    "java.exe",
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
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseCandidate {
    pub process_name: String,
    pub label_ro: String,
    pub enabled: bool,
}

impl CloseCandidate {
    pub fn default_list() -> Vec<Self> {
        vec![
            Self {
                process_name: "OneDrive.exe".into(),
                label_ro: "Microsoft OneDrive (sincronizare fundal)".into(),
                enabled: true,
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
    pub timer_boosted: bool,
    pub summary_ro: String,
}

pub struct GameModeController {
    pub active: bool,
    pub previous_power_guid: Option<String>,
    pub pinned_mc_pids: Vec<u32>,
    pub ecore_pids: Vec<u32>,
    pub timer_boosted: bool,
}

impl Default for GameModeController {
    fn default() -> Self {
        Self {
            active: false,
            previous_power_guid: None,
            pinned_mc_pids: Vec::new(),
            ecore_pids: Vec::new(),
            timer_boosted: false,
        }
    }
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
    lower == "javaw.exe" || lower == "java.exe"
}

impl GameModeController {
    pub fn activate(
        &mut self,
        sys_info: &SystemInfo,
        candidates: &[CloseCandidate],
        backup_state: &mut BackupState,
    ) -> GameModeReport {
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

        // 2. Enable 1ms timer resolution while Game Mode is active
        if !self.timer_boosted {
            self.timer_boosted = set_timer_resolution_1ms(true);
        }
        report.timer_boosted = self.timer_boosted;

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

        // 4. Trim idle working sets on background apps
        report.trimmed_processes = trim_background_working_sets(&bg_pids);

        // 5. Hybrid CPU affinity & priority boost for Minecraft (`javaw.exe`)
        for pid in &mc_pids {
            boost_minecraft_process(*pid, sys_info);
        }
        if sys_info.hybrid_cpu.is_hybrid && !sys_info.hybrid_cpu.e_core_cpu_set_ids.is_empty() {
            for pid in &bg_pids {
                assign_process_cpu_sets(*pid, &sys_info.hybrid_cpu.e_core_cpu_set_ids);
            }
            self.ecore_pids = bg_pids.clone();
            report.ecore_background_pids = bg_pids;
        }

        self.pinned_mc_pids = mc_pids.clone();
        report.pinned_mc_pids = mc_pids;
        self.active = true;
        report.active = true;

        let cpu_note = if sys_info.hybrid_cpu.is_hybrid {
            format!(
                "afinitate hibrida activa ({} P-core pt. Minecraft, {} E-core pt. fundal)",
                sys_info.hybrid_cpu.p_core_logical_count,
                sys_info.hybrid_cpu.e_core_logical_count
            )
        } else {
            "prioritate ridicata pentru Minecraft".into()
        };

        report.summary_ro = format!(
            "Game Mode activ: {} aplicatii inchise, {} procese curatate in RAM, {} procese Minecraft optimizate ({}).",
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
        // Restore Minecraft process priority & clear CPU set pinning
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
        "Game Mode oprit. Planul de alimentare, prioritatea si afinitatea CPU au fost restaurate.".into()
    }
}

fn is_background_ecore_candidate(lower_name: &str) -> bool {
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

#[cfg(windows)]
fn switch_to_performance_power_plan() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if set_power_plan_guid(ULTIMATE_PERF_GUID) {
        return true;
    }
    // Attempt to create Ultimate Performance scheme cleanly if missing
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
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SetPriorityClass, SetProcessDefaultCpuSets, HIGH_PRIORITY_CLASS,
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
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SetPriorityClass, SetProcessDefaultCpuSets, NORMAL_PRIORITY_CLASS,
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
        SetPriorityClass(handle, NORMAL_PRIORITY_CLASS);
        SetProcessDefaultCpuSets(handle, std::ptr::null(), 0);
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn reset_process_priority_and_affinity(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_process_list_never_allows_killing_minecraft_or_system() {
        assert!(is_protected_process("javaw.exe"));
        assert!(is_protected_process("JAVA.EXE"));
        assert!(is_protected_process("explorer.exe"));
        assert!(is_protected_process("csrss.exe"));
        assert!(is_protected_process("dwm.exe"));
        assert!(!is_protected_process("OneDrive.exe"));
    }

    #[test]
    fn discord_and_steam_are_unchecked_by_default() {
        let list = CloseCandidate::default_list();
        let discord = list.iter().find(|c| c.process_name == "Discord.exe").unwrap();
        let steam = list.iter().find(|c| c.process_name == "steam.exe").unwrap();
        assert!(!discord.enabled);
        assert!(!steam.enabled);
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
}
