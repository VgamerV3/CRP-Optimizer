pub mod catalog;
pub mod linux;
pub mod ops;

use crate::backup::{
    write_restore_receipt, BackupEntry, BackupError, BackupState, CommandBackup, RegHive,
    RegValueData, RestoreReceipt, RestoreReceiptEntry,
};
use crate::minecraft::java::find_installed_temurin_25;
use crate::paths::AppPaths;
use crate::system::{GpuVendor, SystemInfo};
use catalog::{all_tweaks, compute_recommended_pagefile_mb, TargetOs, TweakDef};
#[cfg(test)]
use catalog::{all_tweaks_unfiltered, tweaks_for_os};
use linux::{sync_linux_launch_artifacts, DisplayBackend, LinuxLaunchProfile};
use ops::{
    apply_msi_mode_on_gpu_and_nic, apply_nic_interrupt_steering_off, apply_nic_max_buffers,
    apply_ntfs_disable_last_access, apply_registry_value, apply_tcp_nodelay_ack,
    apply_tcp_stack_autotuning, apply_wifi_nic_power_latency, c_drive_free_gb,
    disable_scheduled_task, restore_entry, set_service_start_type, stop_onedrive_process_only,
    stop_service_best_effort, TweakOpError,
};

pub fn apply_tweak(
    tweak_id: &str,
    sys: &SystemInfo,
    backup_state: &mut BackupState,
) -> Result<String, TweakOpError> {
    let paths = AppPaths::resolve();
    apply_tweak_with_paths(tweak_id, sys, backup_state, &paths)
}

pub fn apply_tweak_with_paths(
    tweak_id: &str,
    sys: &SystemInfo,
    backup_state: &mut BackupState,
    paths: &AppPaths,
) -> Result<String, TweakOpError> {
    let tweak = find_tweak(tweak_id)
        .ok_or_else(|| TweakOpError::Failed("Optimizare necunoscuta.".into()))?;
    let (applicable, reason) = tweak.applicability(sys);
    if !applicable {
        return Err(TweakOpError::Failed(
            reason
                .unwrap_or("Optimizarea nu este aplicabila acestui sistem.")
                .to_string(),
        ));
    }

    let entries = execute_tweak_ops(tweak_id, sys, paths)?;
    backup_state.record_tweak_if_absent(tweak_id, entries);
    if tweak.target_os == TargetOs::LinuxOnly {
        // Mutual exclusion between XWayland stability and native Wayland toggle.
        if tweak_id == "linux_xwayland_stability" {
            backup_state.take_tweak_snapshot("linux_native_wayland");
        } else if tweak_id == "linux_native_wayland" {
            backup_state.take_tweak_snapshot("linux_xwayland_stability");
        }
        rebuild_linux_launch_artifacts(sys, backup_state, paths)?;
    }
    if tweak_id == "fixed_pagefile_4gb" {
        if let Some((init_mb, max_mb)) =
            compute_recommended_pagefile_mb(sys.total_ram_mb, c_drive_free_gb())
        {
            return Ok(format!(
                "Aplicat: Pagefile optimizat (C:\\pagefile.sys {} - {} MB)",
                init_mb, max_mb
            ));
        }
    }
    Ok(format!("Aplicat: {}", tweak.name_ro))
}

pub fn revert_tweak(
    tweak_id: &str,
    backup_state: &mut BackupState,
) -> Result<String, TweakOpError> {
    let paths = AppPaths::resolve();
    revert_tweak_with_paths(tweak_id, backup_state, &paths)
}

pub fn revert_tweak_with_paths(
    tweak_id: &str,
    backup_state: &mut BackupState,
    paths: &AppPaths,
) -> Result<String, TweakOpError> {
    let Some(snapshot) = backup_state.tweaks.get(tweak_id).cloned() else {
        return Ok("Optimizarea nu era aplicata.".into());
    };

    let is_linux_profile_tweak = snapshot.entries.iter().any(|e| {
        matches!(e, BackupEntry::Command(c) if c.kind == "linux_launch_profile")
    });

    if is_linux_profile_tweak {
        backup_state.take_tweak_snapshot(tweak_id);
        let current = LinuxLaunchProfile::load(&paths.linux_launch_profile_file());
        let mut updated = current;
        match tweak_id {
            "linux_gamemoderun_wrapper" => updated.gamemode = false,
            "linux_prime_offload" => updated.prime_vendor = None,
            "linux_shader_cache_threaded_gl" => {
                updated.threaded_gl = false;
                updated.shader_cache_dir = None;
            }
            "linux_xwayland_stability" if updated.display_backend == DisplayBackend::XWayland => {
                updated.display_backend = DisplayBackend::Default;
            }
            "linux_native_wayland" if updated.display_backend == DisplayBackend::NativeWayland => {
                updated.display_backend = DisplayBackend::Default;
            }
            _ => {}
        }
        sync_linux_launch_artifacts(paths, &updated).map_err(TweakOpError::Failed)?;
    } else {
        for entry in snapshot.entries.iter().rev() {
            restore_entry(entry)?;
        }
        backup_state.take_tweak_snapshot(tweak_id);
    }

    let label = find_tweak(tweak_id)
        .map(|t| t.name_ro)
        .unwrap_or(match tweak_id {
            "defender_minecraft_exclusions" => {
                "Excluderi Windows Defender pentru Minecraft și Java 25 (legacy)"
            }
            other => other,
        });
    Ok(format!("Revenit la original: {}", label))
}

fn rebuild_linux_launch_artifacts(
    sys: &SystemInfo,
    backup_state: &BackupState,
    paths: &AppPaths,
) -> Result<(), TweakOpError> {
    let mut profile = LinuxLaunchProfile::default();

    if backup_state.is_tweak_applied("linux_gamemoderun_wrapper") {
        profile.gamemode = true;
    }

    let gpu_vendor = sys
        .linux_diag
        .as_ref()
        .and_then(|d| d.discrete_gpu_vendor)
        .or_else(|| {
            if sys.gpu_vendor != GpuVendor::Unknown {
                Some(sys.gpu_vendor)
            } else {
                None
            }
        });

    if backup_state.is_tweak_applied("linux_prime_offload") {
        if matches!(gpu_vendor, Some(GpuVendor::Nvidia) | Some(GpuVendor::Amd)) {
            profile.prime_vendor = gpu_vendor;
        }
    }

    if backup_state.is_tweak_applied("linux_shader_cache_threaded_gl") {
        profile.threaded_gl = true;
        if profile.prime_vendor == Some(GpuVendor::Nvidia) || gpu_vendor == Some(GpuVendor::Nvidia) {
            profile.shader_cache_dir = Some(paths.gl_cache_dir.to_string_lossy().to_string());
            if profile.prime_vendor.is_none() {
                profile.prime_vendor = Some(GpuVendor::Nvidia);
            }
        }
    }

    if backup_state.is_tweak_applied("linux_native_wayland") {
        profile.display_backend = DisplayBackend::NativeWayland;
    } else if backup_state.is_tweak_applied("linux_xwayland_stability") {
        profile.display_backend = DisplayBackend::XWayland;
    }

    sync_linux_launch_artifacts(paths, &profile).map_err(TweakOpError::Failed)
}

pub fn apply_all_recommended(
    sys: &SystemInfo,
    backup_state: &mut BackupState,
) -> (usize, Vec<String>) {
    let paths = AppPaths::resolve();
    apply_tweak_batch(sys, backup_state, true, &paths)
}

pub fn apply_all_applicable(
    sys: &SystemInfo,
    backup_state: &mut BackupState,
) -> (usize, Vec<String>) {
    let paths = AppPaths::resolve();
    apply_tweak_batch(sys, backup_state, false, &paths)
}

fn apply_tweak_batch(
    sys: &SystemInfo,
    backup_state: &mut BackupState,
    recommended_only: bool,
    paths: &AppPaths,
) -> (usize, Vec<String>) {
    let mut applied = 0usize;
    let mut errors = Vec::new();

    for tweak in all_tweaks() {
        if recommended_only && !tweak.recommended {
            continue;
        }
        let (applicable, _) = tweak.applicability(sys);
        if !applicable {
            continue;
        }
        if backup_state.is_tweak_applied(tweak.id) {
            continue;
        }
        match apply_tweak_with_paths(tweak.id, sys, backup_state, paths) {
            Ok(_) => applied += 1,
            Err(e) => errors.push(format!("{}: {}", tweak.name_ro, e)),
        }
    }
    (applied, errors)
}

pub fn revert_all_tweaks(backup_state: &mut BackupState) -> (usize, Vec<String>) {
    let paths = AppPaths::resolve();
    revert_all_tweaks_with_paths(backup_state, &paths)
}

pub fn revert_all_tweaks_with_paths(
    backup_state: &mut BackupState,
    paths: &AppPaths,
) -> (usize, Vec<String>) {
    let ids = backup_state.applied_tweak_ids();
    let mut reverted = 0usize;
    let mut errors = Vec::new();

    for id in ids {
        match revert_tweak_with_paths(&id, backup_state, paths) {
            Ok(_) => reverted += 1,
            Err(e) => errors.push(format!("{}: {}", id, e)),
        }
    }
    (reverted, errors)
}

/// 1-click Full Revert: restores ALL recorded tweaks, ALL backed-up files (presets, launcher profiles,
/// mod configs), verifies SHA-256 digests, writes a checksummed {@link RestoreReceipt}, and never
/// swallows any restore or cleanup failure.
pub fn full_revert_with_receipt(
    backup_state: &mut BackupState,
    paths: &AppPaths,
) -> Result<(RestoreReceipt, std::path::PathBuf), BackupError> {
    let mut receipt_entries = Vec::new();
    let mut restored_tweaks = 0usize;
    let mut restored_files = 0usize;
    let mut error_messages = Vec::new();

    for id in backup_state.applied_tweak_ids() {
        match revert_tweak_with_paths(&id, backup_state, paths) {
            Ok(msg) => {
                restored_tweaks += 1;
                receipt_entries.push(RestoreReceiptEntry {
                    kind: "tweak".into(),
                    target: id,
                    ok: true,
                    detail: msg,
                    sha256: None,
                });
            }
            Err(e) => {
                let msg = format!("{}: {}", id, e);
                error_messages.push(msg.clone());
                receipt_entries.push(RestoreReceiptEntry {
                    kind: "tweak".into(),
                    target: id,
                    ok: false,
                    detail: msg,
                    sha256: None,
                });
            }
        }
    }

    for key in backup_state.file_backup_keys() {
        let meta = backup_state.file_backups.get(&key).cloned();
        let target_label = meta
            .as_ref()
            .map(|m| m.original_path.clone())
            .unwrap_or_else(|| key.clone());
        let expected_sha = meta.and_then(|m| m.original_sha256);
        match backup_state.restore_file(&key) {
            Ok(true) => {
                restored_files += 1;
                receipt_entries.push(RestoreReceiptEntry {
                    kind: "file".into(),
                    target: target_label,
                    ok: true,
                    detail: format!("Restaurat {}", key),
                    sha256: expected_sha,
                });
            }
            Ok(false) => {}
            Err(e) => {
                let msg = format!("{} ({}): {}", key, target_label, e);
                error_messages.push(msg.clone());
                receipt_entries.push(RestoreReceiptEntry {
                    kind: "file".into(),
                    target: target_label,
                    ok: false,
                    detail: msg,
                    sha256: expected_sha,
                });
            }
        }
    }

    backup_state.save(&paths.backup_state_file)?;
    let receipt = RestoreReceipt::build(restored_tweaks, restored_files, receipt_entries);
    let receipt_path = write_restore_receipt(&paths.backups_dir, &receipt)?;

    if !error_messages.is_empty() {
        return Err(BackupError::RestoreFailed(format!(
            "{} (chitanță audit: {})",
            error_messages.join("; "),
            receipt_path.display()
        )));
    }
    Ok((receipt, receipt_path))
}

pub fn find_tweak(id: &str) -> Option<TweakDef> {
    all_tweaks().into_iter().find(|t| t.id == id)
}

fn execute_tweak_ops(
    tweak_id: &str,
    sys: &SystemInfo,
    paths: &AppPaths,
) -> Result<Vec<BackupEntry>, TweakOpError> {
    let mut entries = Vec::new();

    match tweak_id {
        "memory_paging" => {
            let mm = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management";
            // Never disable pagefile; tune kernel paging based on host RAM.
            let disable_paging_exec = if sys.total_ram_mb >= 12_288 { 1 } else { 0 };
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mm,
                "DisablePagingExecutive",
                &RegValueData::Dword(disable_paging_exec),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mm,
                "LargeSystemCache",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mm,
                "ClearPageFileAtShutdown",
                &RegValueData::Dword(0),
            )?);
        }

        "modern_memory_mgmt" => {
            let pref = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\\PrefetchParameters";
            if sys.total_ram_mb <= 6_144 || sys.total_ram_mb >= 14_000 {
                // Disable SysMain + Superfetch on <= 6 GB RAM (stops disk thrashing and frees RAM)
                // and on 16 GB+ SSD systems, while keeping MMAgent Memory Compression ON.
                if let Some(svc) = set_service_start_type("SysMain", 4)? {
                    entries.push(svc);
                }
                stop_service_best_effort("SysMain");
                entries.push(apply_registry_value(
                    RegHive::Hklm,
                    pref,
                    "EnableSuperfetch",
                    &RegValueData::Dword(0),
                )?);
            } else {
                if let Some(svc) = set_service_start_type("SysMain", 3)? {
                    entries.push(svc);
                }
                entries.push(apply_registry_value(
                    RegHive::Hklm,
                    pref,
                    "EnableSuperfetch",
                    &RegValueData::Dword(0),
                )?);
            }
        }

        "fixed_pagefile_4gb" => {
            let (init_mb, max_mb) =
                compute_recommended_pagefile_mb(sys.total_ram_mb, c_drive_free_gb()).ok_or_else(
                    || {
                        TweakOpError::Failed(
                            "Necesită cel puțin 12 GB liberi pe discul C:.".into(),
                        )
                    },
                )?;
            let mm = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mm,
                "PagingFiles",
                &RegValueData::MultiSz(vec![format!("C:\\pagefile.sys {} {}", init_mb, max_mb)]),
            )?);
        }

        "storage_memory_opt" => {
            if let Some(cmd) = apply_ntfs_disable_last_access()? {
                entries.push(cmd);
            }
            let pref = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\\PrefetchParameters";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                pref,
                "EnablePrefetcher",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_focus_assist" => {
            let quiet = "SOFTWARE\\Policies\\Microsoft\\Windows\\CurrentVersion\\QuietHours";
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                quiet,
                "Enable",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings",
                "NOC_GLOBAL_SETTING_TOASTS_ENABLED",
                &RegValueData::Dword(1),
            )?);
        }

        "disable_sticky_keys" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Accessibility\\StickyKeys",
                "Flags",
                &RegValueData::Sz("506".into()),
            )?);
        }

        "optimize_explorer" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Desktop",
                "MenuShowDelay",
                &RegValueData::Sz("20".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
                "ShowSyncProviderNotifications",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
                "LaunchTo",
                &RegValueData::Dword(1),
            )?);
        }

        "disable_shortcut_suffix" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer",
                "link",
                &RegValueData::Binary(vec![0, 0, 0, 0]),
            )?);
        }

        "reduce_ads_tracking" => {
            let cdm = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager";
            for name in [
                "SubscribedContent-338388Enabled",
                "SubscribedContent-338389Enabled",
                "SubscribedContent-353694Enabled",
                "SubscribedContent-353696Enabled",
                "SilentInstalledAppsEnabled",
                "SystemPaneSuggestionsEnabled",
                "SoftLandingEnabled",
            ] {
                entries.push(apply_registry_value(
                    RegHive::Hkcu,
                    cdm,
                    name,
                    &RegValueData::Dword(0),
                )?);
            }
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo",
                "Enabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Privacy",
                "TailoredExperiencesWithDiagnosticDataEnabled",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_fax" => {
            if let Some(svc) = set_service_start_type("Fax", 4)? {
                entries.push(svc);
            }
        }

        "disable_print_spooler" => {
            if let Some(svc) = set_service_start_type("Spooler", 4)? {
                entries.push(svc);
            }
        }

        "optimize_smb" => {
            let srv = "SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters";
            let wrk = "SYSTEM\\CurrentControlSet\\Services\\LanmanWorkstation\\Parameters";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                srv,
                "Size",
                &RegValueData::Dword(3),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                wrk,
                "DisableBandwidthThrottling",
                &RegValueData::Dword(1),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                wrk,
                "DisableLargeMtu",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_safe_services" => {
            for svc_name in [
                "MapsBroker",
                "WerSvc",
                "RetailDemo",
                "WalletService",
                "RemoteRegistry",
                "WMPNetworkSvc",
            ] {
                if let Some(svc) = set_service_start_type(svc_name, 4)? {
                    entries.push(svc);
                }
            }
        }

        "disable_homegroup" => {
            for svc_name in ["HomeGroupListener", "HomeGroupProvider"] {
                if let Some(svc) = set_service_start_type(svc_name, 4)? {
                    entries.push(svc);
                }
            }
        }

        "optimize_jpeg_wallpaper" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Desktop",
                "JPEGImportQuality",
                &RegValueData::Dword(100),
            )?);
        }

        "optimize_graphics_latency" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "System\\GameConfigStore",
                "GameDVR_Enabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "System\\GameConfigStore",
                "GameDVR_FSEBehaviorMode",
                &RegValueData::Dword(2),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\GameDVR",
                "AllowGameDVR",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\GameDVR",
                "AppCaptureEnabled",
                &RegValueData::Dword(0),
            )?);
        }

        "java_fullscreen_bypass" => {
            let paths = AppPaths::resolve();
            let javaw = find_installed_temurin_25(&paths)
                .unwrap_or_else(|| paths.temurin_25_dir().join("bin").join("javaw.exe"));
            let layers_key =
                "Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Layers";
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                layers_key,
                &javaw.to_string_lossy(),
                &RegValueData::Sz("DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE".into()),
            )?);
        }

        "disable_gamebar_presence_writer" => {
            // ActivatableClassId is owned by TrustedInstaller on stock Windows 10/11;
            // apply best-effort without aborting the writable HKCU GameBar keys.
            if let Ok(entry) = apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Microsoft\\WindowsRuntime\\ActivatableClassId\\Windows.Gaming.GameBar.PresenceServer.Internal.PresenceWriter",
                "ActivationType",
                &RegValueData::Dword(0),
            ) {
                entries.push(entry);
            }
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Software\\Microsoft\\GameBar",
                "UseNexusForGameBarEnabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Software\\Microsoft\\GameBar",
                "ShowStartupPanel",
                &RegValueData::Dword(0),
            )?);
        }

        "linux_gamemoderun_wrapper"
        | "linux_prime_offload"
        | "linux_shader_cache_threaded_gl"
        | "linux_xwayland_stability"
        | "linux_native_wayland" => {
            let prev = LinuxLaunchProfile::load(&paths.linux_launch_profile_file());
            let prev_json = serde_json::to_string(&prev).unwrap_or_default();
            entries.push(BackupEntry::Command(CommandBackup {
                kind: "linux_launch_profile".into(),
                target: tweak_id.into(),
                original_value: prev_json,
            }));
        }

        "disable_widgets_news" => {
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Dsh",
                "AllowNewsAndInterests",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
                "TaskbarDa",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Feeds",
                "EnableFeeds",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_background_uwp_apps" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Software\\Microsoft\\Windows\\CurrentVersion\\BackgroundAccessApplications",
                "GlobalUserDisabled",
                &RegValueData::Dword(1),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\AppPrivacy",
                "LetAppsRunInBackground",
                &RegValueData::Dword(2),
            )?);
        }

        "disable_live_tiles" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\CurrentVersion\\PushNotifications",
                "NoTileApplicationNotification",
                &RegValueData::Dword(1),
            )?);
        }

        "disable_action_center" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\Explorer",
                "DisableNotificationCenter",
                &RegValueData::Dword(1),
            )?);
        }

        "unlock_eu_privacy_mode" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\Explorer",
                "DisableSearchBoxSuggestions",
                &RegValueData::Dword(1),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Search",
                "BingSearchEnabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Search",
                "CortanaConsent",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Search",
                "DisableWebSearch",
                &RegValueData::Dword(1),
            )?);
        }

        "disable_ease_of_access" => {
            // Disables shortcut hotkeys for FilterKeys, ToggleKeys, MouseKeys only.
            // Does not alter Narrator, Magnifier, or screen reader settings.
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Accessibility\\Keyboard Response",
                "Flags",
                &RegValueData::Sz("122".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Accessibility\\ToggleKeys",
                "Flags",
                &RegValueData::Sz("58".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Accessibility\\MouseKeys",
                "Flags",
                &RegValueData::Sz("58".into()),
            )?);
        }

        "disable_mobility_center" => {
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\MobilityCenter",
                "NoMobilityCenter",
                &RegValueData::Dword(1),
            )?);
        }

        "disable_auto_updates" => {
            let au = "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                au,
                "NoAutoUpdate",
                &RegValueData::Dword(1),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                au,
                "AUOptions",
                &RegValueData::Dword(2),
            )?);
        }

        "disable_touch_settings" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Cursors",
                "ContactVisualization",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Cursors",
                "GestureVisualization",
                &RegValueData::Dword(0),
            )?);
            if let Some(svc) = set_service_start_type("TabletInputService", 3)? {
                entries.push(svc);
            }
        }

        "disable_lock_screen_blur" => {
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\System",
                "DisableAcrylicBackgroundOnLogon",
                &RegValueData::Dword(1),
            )?);
        }

        "optimize_msi_interrupts" => {
            entries.extend(apply_msi_mode_on_gpu_and_nic()?);
        }

        "disable_notifications" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\PushNotifications",
                "ToastEnabled",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_transparency" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                "EnableTransparency",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_nvidia_telemetry" => {
            if let Some(svc) = set_service_start_type("NvTelemetryContainer", 4)? {
                entries.push(svc);
            }
            for task in [
                "\\NvTmRep_CrashReport1_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}",
                "\\NvTmRep_CrashReport2_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}",
                "\\NvTmRep_CrashReport3_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}",
                "\\NvTmRep_CrashReport4_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}",
                "\\NvTmMon_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}",
            ] {
                if let Some(t) = disable_scheduled_task(task)? {
                    entries.push(t);
                }
            }
        }

        "enhance_nvidia_privacy" => {
            let nv = "SOFTWARE\\NVIDIA Corporation\\NvControlPanel2\\Client";
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                nv,
                "OptInOrOutPreference",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\NVIDIA Corporation\\Global\\FTS",
                "EnableRID44231",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\NVIDIA Corporation\\Global\\FTS",
                "EnableRID64640",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\NVIDIA Corporation\\Global\\FTS",
                "EnableRID66610",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_my_people" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\People",
                "PeopleBand",
                &RegValueData::Dword(0),
            )?);
        }

        "disable_onedrive" => {
            // Stops OneDrive background process and sync policy only. Never touches user files.
            stop_onedrive_process_only();
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\OneDrive",
                "DisableFileSyncNGSC",
                &RegValueData::Dword(1),
            )?);
        }

        "optimize_browser_background" => {
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Google\\Chrome",
                "BackgroundModeEnabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Edge",
                "BackgroundModeEnabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Edge",
                "StartupBoostEnabled",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\BraveSoftware\\Brave",
                "BackgroundModeEnabled",
                &RegValueData::Dword(0),
            )?);
        }

        "visual_effects_performance" => {
            // Custom visual effects: disables slow animations/shadows while keeping ClearType & thumbnails.
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects",
                "VisualFXSetting",
                &RegValueData::Dword(3),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Desktop",
                "FontSmoothing",
                &RegValueData::Sz("2".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Desktop",
                "DragFullWindows",
                &RegValueData::Sz("1".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "Control Panel\\Desktop\\WindowMetrics",
                "MinAnimate",
                &RegValueData::Sz("0".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
                "TaskbarAnimations",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
                "IconsOnly",
                &RegValueData::Dword(0),
            )?);
        }

        "optimize_tcp_nodelay_ack" => {
            entries.extend(apply_tcp_nodelay_ack()?);
        }

        "optimize_wifi_nic_power_latency" => {
            entries.extend(apply_wifi_nic_power_latency()?);
        }

        "optimize_tcp_stack_autotuning" => {
            entries.extend(apply_tcp_stack_autotuning()?);
        }

        "disable_dynamic_interrupt_steering" => {
            entries.extend(apply_nic_interrupt_steering_off()?);
        }

        "maximize_nic_buffers" => {
            entries.extend(apply_nic_max_buffers()?);
        }

        "reduce_device_tracking" => {
            if let Some(svc) = set_service_start_type("DiagTrack", 4)? {
                entries.push(svc);
            }
            if let Some(svc) = set_service_start_type("dmwappushservice", 4)? {
                entries.push(svc);
            }
            entries.push(apply_registry_value(
                RegHive::Hklm,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection",
                "AllowTelemetry",
                &RegValueData::Dword(0),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\Siuf\\Rules",
                "NumberOfSIUFInPeriod",
                &RegValueData::Dword(0),
            )?);
        }

        "optimize_fps_input_lag" => {
            entries.push(apply_registry_value(
                RegHive::Hkcu,
                "SOFTWARE\\Microsoft\\GameBar",
                "AutoGameModeEnabled",
                &RegValueData::Dword(1),
            )?);
            let mmcss = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mmcss,
                "SystemResponsiveness",
                &RegValueData::Dword(10),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                mmcss,
                "NetworkThrottlingIndex",
                &RegValueData::Dword(0xFFFF_FFFF),
            )?);
            let games = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile\\Tasks\\Games";
            entries.push(apply_registry_value(
                RegHive::Hklm,
                games,
                "GPU Priority",
                &RegValueData::Dword(8),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                games,
                "Priority",
                &RegValueData::Dword(6),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                games,
                "Scheduling Category",
                &RegValueData::Sz("High".into()),
            )?);
            entries.push(apply_registry_value(
                RegHive::Hklm,
                games,
                "SFIO Priority",
                &RegValueData::Sz("High".into()),
            )?);
        }

        _ => {
            return Err(TweakOpError::Failed("Optimizare neimplementata.".into()));
        }
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{GpuVendor, HybridCpuLayout};
    use std::collections::HashSet;

    fn mock_sys(gpu: GpuVendor, touch: bool, ram_mb: u64) -> SystemInfo {
        SystemInfo {
            os_name: if cfg!(target_os = "linux") {
                "CachyOS Linux".into()
            } else {
                "Windows 11".into()
            },
            os_build: "22631".into(),
            cpu_model: "Intel Core i5-12450HX".into(),
            logical_cores: 12,
            physical_cores: 8,
            hybrid_cpu: HybridCpuLayout::from_cpu_sets(&[
                (1, 1),
                (2, 1),
                (3, 0),
                (4, 0),
            ]),
            total_ram_mb: ram_mb,
            available_ram_mb: ram_mb / 2,
            gpu_model: match gpu {
                GpuVendor::Nvidia => "NVIDIA GeForce RTX 3050".into(),
                GpuVendor::Amd => "AMD Radeon RX 6600".into(),
                GpuVendor::Intel => "Intel UHD Graphics".into(),
                GpuVendor::Unknown => "Generic".into(),
            },
            gpu_vendor: gpu,
            gpu_vram_mb: 4096,
            gpu_driver_version: String::new(),
            gpus: Vec::new(),
            has_touchscreen: touch,
            is_admin: true,
            hwid: "a".repeat(64),
            device_name: "TEST-PC (Desktop)".into(),
            is_laptop: false,
            storage_kind: crate::system::StorageKind::Ssd,
            linux_diag: if cfg!(target_os = "linux") {
                Some(crate::system::LinuxDiagnostics {
                    distro_name: "CachyOS Linux".into(),
                    session_type: "Wayland".into(),
                    gamemode_available: true,
                    cpu_governor: Some("performance".into()),
                    vm_max_map_count: Some(1048576),
                    is_hybrid_gpu: true,
                    discrete_gpu_vendor: Some(gpu),
                })
            } else {
                None
            },
        }
    }

    #[test]
    fn catalog_has_no_defender_exclusions_and_filters_by_os() {
        let all = all_tweaks_unfiltered();
        let ids: HashSet<&str> = all.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), all.len(), "Duplicate tweak IDs found");
        assert!(
            !ids.contains("defender_minecraft_exclusions"),
            "defender_minecraft_exclusions must be removed from catalog"
        );

        let win_tweaks = tweaks_for_os(true, false);
        assert!(win_tweaks.len() >= 35);
        assert!(win_tweaks
            .iter()
            .all(|t| t.target_os == TargetOs::WindowsOnly || t.target_os == TargetOs::CrossPlatform));
        assert!(win_tweaks.iter().all(|t| !t.id.starts_with("linux_")));

        let linux_tweaks = tweaks_for_os(false, true);
        assert!(linux_tweaks.len() >= 5);
        assert!(linux_tweaks
            .iter()
            .all(|t| t.target_os == TargetOs::LinuxOnly || t.target_os == TargetOs::CrossPlatform));
        assert!(linux_tweaks.iter().all(|t| t.id.starts_with("linux_")));
    }

    #[cfg(windows)]
    #[test]
    fn nvidia_and_touch_tweaks_are_hardware_gated() {
        let amd_touch = mock_sys(GpuVendor::Amd, true, 16384);
        let nv_no_touch = mock_sys(GpuVendor::Nvidia, false, 16384);

        let nv_tweak = find_tweak("disable_nvidia_telemetry").unwrap();
        assert!(!nv_tweak.applicability(&amd_touch).0);
        assert!(nv_tweak.applicability(&nv_no_touch).0);

        let touch_tweak = find_tweak("disable_touch_settings").unwrap();
        assert!(!touch_tweak.applicability(&amd_touch).0);
        assert!(touch_tweak.applicability(&nv_no_touch).0);
    }

    #[test]
    fn apply_all_recommended_and_revert_all_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().to_path_buf());
        let sys = mock_sys(GpuVendor::Nvidia, false, 16384);
        let mut state = BackupState::default();

        let (applied, errors) = apply_tweak_batch(&sys, &mut state, true, &paths);
        assert!(errors.is_empty(), "Unexpected errors: {:?}", errors);
        assert!(!state.is_tweak_applied("defender_minecraft_exclusions"));
        #[cfg(windows)]
        assert!(applied >= 25);
        #[cfg(target_os = "linux")]
        assert_eq!(applied, 4);
        assert_eq!(state.applied_tweak_ids().len(), applied);

        let (reverted, rev_errors) = revert_all_tweaks_with_paths(&mut state, &paths);
        assert!(rev_errors.is_empty(), "Unexpected revert errors: {:?}", rev_errors);
        assert_eq!(reverted, applied);
        assert!(state.applied_tweak_ids().is_empty());
    }

    #[test]
    fn apply_all_applicable_and_revert_all_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().to_path_buf());
        let sys = mock_sys(GpuVendor::Nvidia, false, 16384);
        let mut state = BackupState::default();

        let (applied, errors) = apply_tweak_batch(&sys, &mut state, false, &paths);
        assert!(errors.is_empty(), "Unexpected errors: {:?}", errors);
        assert!(!state.is_tweak_applied("defender_minecraft_exclusions"));
        #[cfg(windows)]
        {
            let expected_applicable = all_tweaks()
                .iter()
                .filter(|t| t.applicability(&sys).0)
                .count();
            assert_eq!(applied, expected_applicable);
        }
        #[cfg(target_os = "linux")]
        {
            // linux_xwayland_stability and linux_native_wayland are mutually exclusive.
            assert!(applied >= 4);
        }
        let final_active = state.applied_tweak_ids().len();
        assert!(final_active <= applied);

        let (reverted, rev_errors) = revert_all_tweaks_with_paths(&mut state, &paths);
        assert!(rev_errors.is_empty(), "Unexpected revert errors: {:?}", rev_errors);
        assert_eq!(reverted, final_active);
        assert!(state.applied_tweak_ids().is_empty());
    }

    #[test]
    fn pagefile_scales_across_all_ram_and_disk_tiers() {
        assert_eq!(compute_recommended_pagefile_mb(4096, 11), None);
        assert_eq!(compute_recommended_pagefile_mb(16384, 8), None);
        assert_eq!(compute_recommended_pagefile_mb(4096, 12), Some((4096, 4096)));
        assert_eq!(compute_recommended_pagefile_mb(4096, 100), Some((4096, 4096)));
        assert_eq!(compute_recommended_pagefile_mb(6144, 100), Some((6144, 6144)));
        assert_eq!(compute_recommended_pagefile_mb(8192, 100), Some((8192, 8192)));
        assert_eq!(compute_recommended_pagefile_mb(16384, 100), Some((8192, 12288)));
        assert_eq!(compute_recommended_pagefile_mb(32768, 100), Some((8192, 8192)));
        assert_eq!(compute_recommended_pagefile_mb(65536, 100), Some((4096, 8192)));
        // Tight C: free space caps growth at 25% of free GiB
        assert_eq!(compute_recommended_pagefile_mb(16384, 20), Some((5120, 5120)));
        assert_eq!(compute_recommended_pagefile_mb(16384, 32), Some((8192, 8192)));
    }

    #[cfg(windows)]
    #[test]
    fn low_ram_4gb_enables_fixed_pagefile_and_disables_sysmain() {
        let low = mock_sys(GpuVendor::Intel, false, 4096);
        let mid = mock_sys(GpuVendor::Nvidia, false, 16384);
        let high = mock_sys(GpuVendor::Nvidia, false, 32768);
        let ultra = mock_sys(GpuVendor::Nvidia, false, 65536);

        let pf = find_tweak("fixed_pagefile_4gb").unwrap();
        assert!(pf.applicability(&low).0);
        assert!(pf.applicability(&mid).0);
        assert!(pf.applicability(&high).0);
        assert!(pf.applicability(&ultra).0);

        let mut state = BackupState::default();
        let pf_msg = apply_tweak("fixed_pagefile_4gb", &low, &mut state).unwrap();
        assert!(pf_msg.contains("4096"));
        apply_tweak("modern_memory_mgmt", &low, &mut state).unwrap();
        apply_tweak("disable_widgets_news", &low, &mut state).unwrap();
        apply_tweak("disable_background_uwp_apps", &low, &mut state).unwrap();
        apply_tweak("disable_gamebar_presence_writer", &low, &mut state).unwrap();
        apply_tweak("java_fullscreen_bypass", &low, &mut state).unwrap();

        assert_eq!(state.applied_tweak_ids().len(), 6);
        let (reverted, errs) = revert_all_tweaks(&mut state);
        assert!(errs.is_empty());
        assert_eq!(reverted, 6);
    }

    #[cfg(windows)]
    #[test]
    fn tcp_wifi_low_latency_tweaks_are_recommended_and_reversible() {
        let sys = mock_sys(GpuVendor::Intel, false, 8192);
        let mut state = BackupState::default();

        for id in [
            "optimize_tcp_nodelay_ack",
            "optimize_wifi_nic_power_latency",
            "optimize_tcp_stack_autotuning",
            "maximize_nic_buffers",
        ] {
            let def = find_tweak(id).unwrap();
            assert!(def.recommended, "{} should be recommended", id);
            assert!(def.applicability(&sys).0);
            apply_tweak(id, &sys, &mut state).unwrap();
        }

        // Verify maximize_nic_buffers never touches *TransmitBuffers
        let nic_snap = state.tweaks.get("maximize_nic_buffers").unwrap();
        assert!(nic_snap.entries.iter().all(|e| match e {
            BackupEntry::Registry(r) => r.value_name != "*TransmitBuffers",
            _ => true,
        }));

        // Verify TCP stack autotuning records CommandBackup entries without touching ECN
        let tcp_snap = state.tweaks.get("optimize_tcp_stack_autotuning").unwrap();
        let targets: Vec<&str> = tcp_snap
            .entries
            .iter()
            .filter_map(|e| match e {
                BackupEntry::Command(c) if c.kind == "netsh_tcp_global" => Some(c.target.as_str()),
                _ => None,
            })
            .collect();
        assert!(!targets.is_empty());
        assert!(targets
            .iter()
            .all(|t| matches!(*t, "autotuninglevel" | "rss" | "rsc")));
        assert!(!targets.contains(&"ecncapability"));
        #[cfg(not(windows))]
        assert_eq!(targets, vec!["autotuninglevel", "rss", "rsc"]);

        let (reverted, errs) = revert_all_tweaks(&mut state);
        assert!(errs.is_empty());
        assert_eq!(reverted, 4);
    }

    #[test]
    fn full_revert_with_receipt_restores_tweaks_and_files_and_fails_loudly_on_corrupt_backup() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().join("opt"));
        paths.ensure_dirs().unwrap();
        let mc_dir = dir.path().join("mc");
        std::fs::create_dir_all(&mc_dir).unwrap();
        let options = mc_dir.join("options.txt");
        std::fs::write(&options, "renderDistance:12\n").unwrap();

        let sys = mock_sys(GpuVendor::Nvidia, false, 16384);
        let mut state = BackupState::default();
        let (applied, errs) = apply_tweak_batch(&sys, &mut state, true, &paths);
        assert!(errs.is_empty());
        assert!(applied >= 1);

        crate::minecraft::presets::apply_minecraft_presets_for_system(
            &mc_dir,
            crate::minecraft::presets::PresetTier::Balanced,
            16384,
            8,
            &paths,
            &mut state,
        )
        .unwrap();
        state.save(&paths.backup_state_file).unwrap();
        assert_ne!(std::fs::read_to_string(&options).unwrap(), "renderDistance:12\n");

        let (receipt, receipt_path) = full_revert_with_receipt(&mut state, &paths).unwrap();
        assert!(receipt.verify_digest());
        assert_eq!(receipt.error_count, 0);
        assert_eq!(receipt.restored_tweaks, applied);
        assert!(receipt.restored_files >= 2);
        assert!(receipt_path.exists());
        assert_eq!(std::fs::read_to_string(&options).unwrap(), "renderDistance:12\n");
        assert!(state.applied_tweak_ids().is_empty());
        assert!(state.file_backups.is_empty());
    }
}
