use thiserror::Error;

use crate::backup::{
    BackupEntry, CommandBackup, RegHive, RegValueData, RegistryBackup, ScheduledTaskBackup,
    ServiceBackup,
};

#[derive(Debug, Error)]
pub enum TweakOpError {
    #[error("Acces respins (ruleaza CRP-Optimizer ca Administrator).")]
    AccessDenied,
    #[error("Operatiunea Windows a esuat: {0}")]
    Failed(String),
}

/// Applies a registry write and returns the exact backup record needed to undo it.
pub fn apply_registry_value(
    hive: RegHive,
    subkey: &str,
    value_name: &str,
    new_value: &RegValueData,
) -> Result<BackupEntry, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let root = match hive {
            RegHive::Hkcu => RegKey::predef(HKEY_CURRENT_USER),
            RegHive::Hklm => RegKey::predef(HKEY_LOCAL_MACHINE),
        };

        let original = read_reg_value(&root, subkey, value_name);
        let existed = original.is_some();

        let (key, _) = root
            .create_subkey(subkey)
            .map_err(|e| map_io_err(e, "deschidere cheie registru"))?;

        let raw_val = to_winreg_value(new_value);
        key.set_raw_value(value_name, &raw_val)
            .map_err(|e| map_io_err(e, "scriere valoare registru"))?;

        Ok(BackupEntry::Registry(RegistryBackup {
            hive,
            subkey: subkey.to_string(),
            value_name: value_name.to_string(),
            existed,
            original,
        }))
    }

    #[cfg(not(windows))]
    {
        let _ = new_value;
        Ok(BackupEntry::Registry(RegistryBackup {
            hive,
            subkey: subkey.to_string(),
            value_name: value_name.to_string(),
            existed: false,
            original: None,
        }))
    }
}

/// Restores a single registry backup entry to its exact prior value and type,
/// or deletes the value if it did not exist previously.
pub fn restore_registry_value(backup: &RegistryBackup) -> Result<(), TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let root = match backup.hive {
            RegHive::Hkcu => RegKey::predef(HKEY_CURRENT_USER),
            RegHive::Hklm => RegKey::predef(HKEY_LOCAL_MACHINE),
        };

        if backup.existed {
            if let Some(orig) = &backup.original {
                let (key, _) = root
                    .create_subkey(&backup.subkey)
                    .map_err(|e| map_io_err(e, "restaurare cheie registru"))?;
                let raw = to_winreg_value(orig);
                key.set_raw_value(&backup.value_name, &raw)
                    .map_err(|e| map_io_err(e, "restaurare valoare registru"))?;
            }
        } else if let Ok(key) = root.open_subkey_with_flags(&backup.subkey, KEY_SET_VALUE) {
            let _ = key.delete_value(&backup.value_name);
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(())
    }
}

/// Changes a Windows service startup type (`Start` DWORD under HKLM\SYSTEM\CurrentControlSet\Services\<name>).
/// Only touches services that already exist on the machine.
/// Standard Windows values: 2 = Automatic, 3 = Manual, 4 = Disabled.
pub fn set_service_start_type(
    service_name: &str,
    new_start: u32,
) -> Result<Option<BackupEntry>, TweakOpError> {
    if !is_safe_service_name(service_name) {
        return Err(TweakOpError::Failed("Nume de serviciu invalid.".into()));
    }

    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let subkey = format!("SYSTEM\\CurrentControlSet\\Services\\{}", service_name);
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let Ok(key) = hklm.open_subkey_with_flags(&subkey, KEY_READ | KEY_SET_VALUE) else {
            // Service not installed on this Windows edition; skip cleanly.
            return Ok(None);
        };

        let original_start: Option<u32> = key.get_value("Start").ok();
        key.set_value("Start", &new_start)
            .map_err(|e| map_io_err(e, "actualizare pornire serviciu"))?;

        Ok(Some(BackupEntry::Service(ServiceBackup {
            service_name: service_name.to_string(),
            existed: true,
            original_start,
        })))
    }

    #[cfg(not(windows))]
    {
        let _ = new_start;
        Ok(Some(BackupEntry::Service(ServiceBackup {
            service_name: service_name.to_string(),
            existed: true,
            original_start: Some(3),
        })))
    }
}

pub fn restore_service_start_type(backup: &ServiceBackup) -> Result<(), TweakOpError> {
    if !backup.existed || !is_safe_service_name(&backup.service_name) {
        return Ok(());
    }

    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        if let Some(orig) = backup.original_start {
            let subkey = format!(
                "SYSTEM\\CurrentControlSet\\Services\\{}",
                backup.service_name
            );
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            if let Ok(key) = hklm.open_subkey_with_flags(&subkey, KEY_SET_VALUE) {
                key.set_value("Start", &orig)
                    .map_err(|e| map_io_err(e, "restaurare serviciu"))?;
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(())
    }
}

pub fn disable_scheduled_task(task_path: &str) -> Result<Option<BackupEntry>, TweakOpError> {
    if !is_safe_task_path(task_path) {
        return Err(TweakOpError::Failed("Cale task programat invalida.".into()));
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let query = Command::new("schtasks.exe")
            .args(["/Query", "/TN", task_path, "/FO", "LIST"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| TweakOpError::Failed(e.to_string()))?;

        if !query.status.success() {
            return Ok(None);
        }

        let out = String::from_utf8_lossy(&query.stdout);
        let was_enabled = !out.contains("Disabled");

        let _ = Command::new("schtasks.exe")
            .args(["/Change", "/TN", task_path, "/DISABLE"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        Ok(Some(BackupEntry::ScheduledTask(ScheduledTaskBackup {
            task_path: task_path.to_string(),
            was_enabled,
        })))
    }

    #[cfg(not(windows))]
    {
        Ok(Some(BackupEntry::ScheduledTask(ScheduledTaskBackup {
            task_path: task_path.to_string(),
            was_enabled: true,
        })))
    }
}

pub fn restore_scheduled_task(backup: &ScheduledTaskBackup) -> Result<(), TweakOpError> {
    if !is_safe_task_path(&backup.task_path) {
        return Ok(());
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let flag = if backup.was_enabled {
            "/ENABLE"
        } else {
            "/DISABLE"
        };
        let _ = Command::new("schtasks.exe")
            .args(["/Change", "/TN", &backup.task_path, flag])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(())
    }
}

/// Applies safe NTFS `disablelastaccess` setting and captures prior value.
pub fn apply_ntfs_disable_last_access() -> Result<Option<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let query = Command::new("fsutil.exe")
            .args(["behavior", "query", "disablelastaccess"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| TweakOpError::Failed(e.to_string()))?;

        let text = String::from_utf8_lossy(&query.stdout);
        let prev = text
            .split('=')
            .nth(1)
            .and_then(|rhs| rhs.split_whitespace().next())
            .filter(|v| matches!(*v, "0" | "1" | "2" | "3"))
            .unwrap_or("2")
            .to_string();

        let status = Command::new("fsutil.exe")
            .args(["behavior", "set", "disablelastaccess", "1"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| TweakOpError::Failed(e.to_string()))?;

        if !status.success() {
            return Err(TweakOpError::AccessDenied);
        }

        Ok(Some(BackupEntry::Command(CommandBackup {
            kind: "fsutil_disablelastaccess".into(),
            target: "disablelastaccess".into(),
            original_value: prev,
        })))
    }

    #[cfg(not(windows))]
    {
        Ok(Some(BackupEntry::Command(CommandBackup {
            kind: "fsutil_disablelastaccess".into(),
            target: "disablelastaccess".into(),
            original_value: "2".into(),
        })))
    }
}

/// Restores a recorded safe command-based backup.
pub fn restore_command_backup(backup: &CommandBackup) -> Result<(), TweakOpError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if backup.kind == "fsutil_disablelastaccess"
            && matches!(backup.original_value.as_str(), "0" | "1" | "2" | "3")
        {
            let _ = Command::new("fsutil.exe")
                .args([
                    "behavior",
                    "set",
                    "disablelastaccess",
                    &backup.original_value,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        } else if backup.kind == "defender_exclusion_path" {
            let escaped = escape_ps_single_quoted(&backup.target);
            let script = format!(
                "Remove-MpPreference -ExclusionPath '{}' -ErrorAction SilentlyContinue",
                escaped
            );
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    &script,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        } else if backup.kind == "defender_exclusion_process" {
            let escaped = escape_ps_single_quoted(&backup.target);
            let script = format!(
                "Remove-MpPreference -ExclusionProcess '{}' -ErrorAction SilentlyContinue",
                escaped
            );
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    &script,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        } else if backup.kind == "defender_scan_cpu_load" {
            if let Ok(val) = backup.original_value.trim().parse::<u32>() {
                if (5..=100).contains(&val) {
                    let script = format!(
                        "Set-MpPreference -ScanAvgCPULoadFactor {} -ErrorAction SilentlyContinue",
                        val
                    );
                    let _ = Command::new("powershell.exe")
                        .args([
                            "-NoProfile",
                            "-NonInteractive",
                            "-ExecutionPolicy",
                            "Bypass",
                            "-Command",
                            &script,
                        ])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output();
                }
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(())
    }
}

/// Enables MSI mode (`MSISupported = 1`) on PCI GPU and network adapter devices
/// that expose `Interrupt Management\MessageSignaledInterruptProperties`, backing up every entry.
pub fn apply_msi_mode_on_gpu_and_nic() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let mut backups = Vec::new();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let pci_root = "SYSTEM\\CurrentControlSet\\Enum\\PCI";

        let Ok(pci_key) = hklm.open_subkey(pci_root) else {
            return Ok(backups);
        };

        for dev_id in pci_key.enum_keys().flatten() {
            let Ok(dev_key) = pci_key.open_subkey(&dev_id) else {
                continue;
            };
            for inst_id in dev_key.enum_keys().flatten() {
                let Ok(inst_key) = dev_key.open_subkey(&inst_id) else {
                    continue;
                };
                let class_name: String = inst_key.get_value("Class").unwrap_or_default();
                let is_target = class_name.eq_ignore_ascii_case("Display")
                    || class_name.eq_ignore_ascii_case("Net");
                if !is_target {
                    continue;
                }

                let msi_subkey = format!(
                    "{}\\{}\\{}\\Device Parameters\\Interrupt Management\\MessageSignaledInterruptProperties",
                    pci_root, dev_id, inst_id
                );
                if hklm.open_subkey(&msi_subkey).is_ok() {
                    if let Ok(entry) = apply_registry_value(
                        RegHive::Hklm,
                        &msi_subkey,
                        "MSISupported",
                        &RegValueData::Dword(1),
                    ) {
                        backups.push(entry);
                    }
                }
            }
        }
        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        Ok(vec![BackupEntry::Registry(RegistryBackup {
            hive: RegHive::Hklm,
            subkey: "SYSTEM\\CurrentControlSet\\Enum\\PCI\\SIMULATED\\Device Parameters\\Interrupt Management\\MessageSignaledInterruptProperties".into(),
            value_name: "MSISupported".into(),
            existed: true,
            original: Some(RegValueData::Dword(0)),
        })])
    }
}

/// Maximizes `*ReceiveBuffers` and `*TransmitBuffers` on installed physical network adapters
/// by reading each adapter's own `Ndi\params\*ReceiveBuffers\max` limit.
pub fn apply_nic_max_buffers() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let mut backups = Vec::new();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let net_class =
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}";

        let Ok(class_key) = hklm.open_subkey(net_class) else {
            return Ok(backups);
        };

        for sub_name in class_key.enum_keys().flatten() {
            if !sub_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let adapter_path = format!("{}\\{}", net_class, sub_name);
            let Ok(adapter_key) = hklm.open_subkey(&adapter_path) else {
                continue;
            };
            for param in ["*ReceiveBuffers", "*TransmitBuffers"] {
                let ndi_path = format!("Ndi\\params\\{}", param);
                if let Ok(ndi_key) = adapter_key.open_subkey(&ndi_path) {
                    if let Ok(max_str) = ndi_key.get_value::<String, _>("max") {
                        if max_str.chars().all(|c| c.is_ascii_digit()) && !max_str.is_empty() {
                            if let Ok(entry) = apply_registry_value(
                                RegHive::Hklm,
                                &adapter_path,
                                param,
                                &RegValueData::Sz(max_str),
                            ) {
                                backups.push(entry);
                            }
                        }
                    }
                }
            }
        }
        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        Ok(vec![
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}\\0001".into(),
                value_name: "*ReceiveBuffers".into(),
                existed: true,
                original: Some(RegValueData::Sz("256".into())),
            }),
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}\\0001".into(),
                value_name: "*TransmitBuffers".into(),
                existed: true,
                original: Some(RegValueData::Sz("256".into())),
            }),
        ])
    }
}

/// Disables interrupt moderation / dynamic interrupt steering on network adapters that expose the parameter.
pub fn apply_nic_interrupt_steering_off() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let mut backups = Vec::new();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let net_class =
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}";

        let Ok(class_key) = hklm.open_subkey(net_class) else {
            return Ok(backups);
        };

        for sub_name in class_key.enum_keys().flatten() {
            if !sub_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let adapter_path = format!("{}\\{}", net_class, sub_name);
            let Ok(adapter_key) = hklm.open_subkey(&adapter_path) else {
                continue;
            };
            if adapter_key
                .open_subkey("Ndi\\params\\*InterruptModeration")
                .is_ok()
            {
                if let Ok(entry) = apply_registry_value(
                    RegHive::Hklm,
                    &adapter_path,
                    "*InterruptModeration",
                    &RegValueData::Sz("0".into()),
                ) {
                    backups.push(entry);
                }
            }
        }

        // Also tune NDIS dynamic interrupt steering policy in registry
        if let Ok(entry) = apply_registry_value(
            RegHive::Hklm,
            "SYSTEM\\CurrentControlSet\\Services\\NDIS\\Parameters",
            "MaxNumRssCpus",
            &RegValueData::Dword(4),
        ) {
            backups.push(entry);
        }

        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        Ok(vec![BackupEntry::Registry(RegistryBackup {
            hive: RegHive::Hklm,
            subkey: "SYSTEM\\CurrentControlSet\\Services\\NDIS\\Parameters".into(),
            value_name: "MaxNumRssCpus".into(),
            existed: false,
            original: None,
        })])
    }
}

/// Stops background OneDrive.exe process safely without deleting any user files.
pub fn stop_onedrive_process_only() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill.exe")
            .args(["/F", "/IM", "OneDrive.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

/// Stops a validated Windows service via `sc stop` (best-effort, ignores already-stopped).
pub fn stop_service_best_effort(service_name: &str) {
    if !is_safe_service_name(service_name) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("sc.exe")
            .args(["stop", service_name])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

/// Returns free disk space on `C:\` in GiB.
pub fn c_drive_free_gb() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let path: Vec<u16> = "C:\\\0".encode_utf16().collect();
        let mut free_avail: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            )
        };
        if ok != 0 {
            free_avail / (1024 * 1024 * 1024)
        } else {
            0
        }
    }

    #[cfg(not(windows))]
    {
        64
    }
}

#[cfg(windows)]
fn escape_ps_single_quoted(input: &str) -> String {
    input.replace('\'', "''")
}

/// Adds reversible Windows Defender exclusions for `.minecraft`, Temurin 25 directory,
/// and exact `javaw.exe` path, and caps `ScanAvgCPULoadFactor` to 20.
pub fn apply_defender_minecraft_exclusions(
    mc_dir: &std::path::Path,
    temurin_dir: &std::path::Path,
    javaw_path: &std::path::Path,
) -> Result<Vec<BackupEntry>, TweakOpError> {
    let mc_str = mc_dir.to_string_lossy().to_string();
    let temurin_str = temurin_dir.to_string_lossy().to_string();
    let javaw_str = javaw_path.to_string_lossy().to_string();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut backups = Vec::new();

        for path_str in [&mc_str, &temurin_str] {
            let escaped = escape_ps_single_quoted(path_str);
            let script = format!("Add-MpPreference -ExclusionPath '{}'", escaped);
            let out = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    &script,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(e.to_string()))?;
            if out.status.success() {
                backups.push(BackupEntry::Command(CommandBackup {
                    kind: "defender_exclusion_path".into(),
                    target: path_str.clone(),
                    original_value: "removed".into(),
                }));
            }
        }

        let javaw_escaped = escape_ps_single_quoted(&javaw_str);
        let proc_script = format!("Add-MpPreference -ExclusionProcess '{}'", javaw_escaped);
        if let Ok(out) = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &proc_script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                backups.push(BackupEntry::Command(CommandBackup {
                    kind: "defender_exclusion_process".into(),
                    target: javaw_str,
                    original_value: "removed".into(),
                }));
            }
        }

        let prev_cpu = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                "(Get-MpPreference).ScanAvgCPULoadFactor",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .and_then(|o| {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                s.parse::<u32>().ok().map(|v| v.to_string())
            })
            .unwrap_or_else(|| "50".into());

        if let Ok(out) = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                "Set-MpPreference -ScanAvgCPULoadFactor 20",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                backups.push(BackupEntry::Command(CommandBackup {
                    kind: "defender_scan_cpu_load".into(),
                    target: "ScanAvgCPULoadFactor".into(),
                    original_value: prev_cpu,
                }));
            }
        }

        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        Ok(vec![
            BackupEntry::Command(CommandBackup {
                kind: "defender_exclusion_path".into(),
                target: mc_str,
                original_value: "removed".into(),
            }),
            BackupEntry::Command(CommandBackup {
                kind: "defender_exclusion_path".into(),
                target: temurin_str,
                original_value: "removed".into(),
            }),
            BackupEntry::Command(CommandBackup {
                kind: "defender_exclusion_process".into(),
                target: javaw_str,
                original_value: "removed".into(),
            }),
            BackupEntry::Command(CommandBackup {
                kind: "defender_scan_cpu_load".into(),
                target: "ScanAvgCPULoadFactor".into(),
                original_value: "50".into(),
            }),
        ])
    }
}

pub fn restore_entry(entry: &BackupEntry) -> Result<(), TweakOpError> {
    match entry {
        BackupEntry::Registry(r) => restore_registry_value(r),
        BackupEntry::Service(s) => restore_service_start_type(s),
        BackupEntry::ScheduledTask(t) => restore_scheduled_task(t),
        BackupEntry::Command(c) => restore_command_backup(c),
        BackupEntry::File(_) => Ok(()),
    }
}

fn is_safe_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_safe_task_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 160
        && path.starts_with('\\')
        && path.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '\\' | '_' | '-' | ' ' | '.' | '{' | '}')
        })
}

#[cfg(windows)]
fn map_io_err(err: std::io::Error, context: &str) -> TweakOpError {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        TweakOpError::AccessDenied
    } else {
        TweakOpError::Failed(format!("{} ({})", context, err.kind()))
    }
}

#[cfg(windows)]
fn read_reg_value(root: &winreg::RegKey, subkey: &str, value_name: &str) -> Option<RegValueData> {
    use winreg::enums::*;

    let key = root.open_subkey(subkey).ok()?;
    let raw = key.get_raw_value(value_name).ok()?;
    match raw.vtype {
        REG_SZ => {
            let s = decode_utf16_z(&raw.bytes);
            Some(RegValueData::Sz(s))
        }
        REG_EXPAND_SZ => {
            let s = decode_utf16_z(&raw.bytes);
            Some(RegValueData::ExpandSz(s))
        }
        REG_DWORD if raw.bytes.len() >= 4 => Some(RegValueData::Dword(u32::from_le_bytes([
            raw.bytes[0],
            raw.bytes[1],
            raw.bytes[2],
            raw.bytes[3],
        ]))),
        REG_QWORD if raw.bytes.len() >= 8 => Some(RegValueData::Qword(u64::from_le_bytes([
            raw.bytes[0],
            raw.bytes[1],
            raw.bytes[2],
            raw.bytes[3],
            raw.bytes[4],
            raw.bytes[5],
            raw.bytes[6],
            raw.bytes[7],
        ]))),
        REG_MULTI_SZ => {
            let words: Vec<u16> = raw
                .bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let list: Vec<String> = words
                .split(|&w| w == 0)
                .filter(|slice| !slice.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            Some(RegValueData::MultiSz(list))
        }
        _ => Some(RegValueData::Binary(raw.bytes)),
    }
}

#[cfg(windows)]
fn decode_utf16_z(bytes: &[u8]) -> String {
    let mut words: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    while words.last() == Some(&0) {
        words.pop();
    }
    String::from_utf16_lossy(&words)
}

#[cfg(windows)]
fn encode_utf16_z(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(windows)]
fn to_winreg_value(val: &RegValueData) -> winreg::RegValue {
    use winreg::enums::*;
    use winreg::RegValue;

    match val {
        RegValueData::Sz(s) => RegValue {
            bytes: encode_utf16_z(s),
            vtype: REG_SZ,
        },
        RegValueData::ExpandSz(s) => RegValue {
            bytes: encode_utf16_z(s),
            vtype: REG_EXPAND_SZ,
        },
        RegValueData::Dword(v) => RegValue {
            bytes: v.to_le_bytes().to_vec(),
            vtype: REG_DWORD,
        },
        RegValueData::Qword(v) => RegValue {
            bytes: v.to_le_bytes().to_vec(),
            vtype: REG_QWORD,
        },
        RegValueData::Binary(b) => RegValue {
            bytes: b.clone(),
            vtype: REG_BINARY,
        },
        RegValueData::MultiSz(list) => {
            let mut bytes = Vec::new();
            for item in list {
                for u in item.encode_utf16() {
                    bytes.extend_from_slice(&u.to_le_bytes());
                }
                bytes.extend_from_slice(&0u16.to_le_bytes());
            }
            bytes.extend_from_slice(&0u16.to_le_bytes());
            RegValue {
                bytes,
                vtype: REG_MULTI_SZ,
            }
        }
    }
}
