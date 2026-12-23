use thiserror::Error;

use crate::backup::{
    BackupEntry, CommandBackup, RegHive, RegValueData, RegistryBackup, ScheduledTaskBackup,
    ServiceBackup,
};

#[derive(Debug, Error)]
pub enum TweakOpError {
    #[error("Acces respins (ruleaza CRP-Optimizer ca Administrator).")]
    AccessDenied,
    #[error("Operatiunea de optimizare a esuat: {0}")]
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
            if !is_safe_defender_target(&backup.target) {
                return Err(TweakOpError::Failed(
                    "Cale invalida pentru eliminarea excluderii Windows Defender.".into(),
                ));
            }
            let out = Command::new("powershell.exe")
                .env("CRP_MP_TARGET", &backup.target)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; Remove-MpPreference -ExclusionPath $env:CRP_MP_TARGET",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(format!("Eliminare excludere Defender (path) esuata: {}", e)))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Remove-MpPreference -ExclusionPath a esuat (exit {:?}): {}",
                    out.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let verify = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; (Get-MpPreference).ExclusionPath | ForEach-Object { $_ }",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(format!("Verificare Get-MpPreference esuata: {}", e)))?;
            if !verify.status.success() {
                let stderr = String::from_utf8_lossy(&verify.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Verificarea eliminarii excluderii Defender a esuat (exit {:?}): {}",
                    verify.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let stdout = String::from_utf8_lossy(&verify.stdout);
            if is_mp_preference_target_present(&stdout, &backup.target) {
                return Err(TweakOpError::Failed(format!(
                    "Excluderea Windows Defender '{}' este inca prezenta dupa eliminare (Get-MpPreference).",
                    backup.target
                )));
            }
        } else if backup.kind == "defender_exclusion_process" {
            if !is_safe_defender_target(&backup.target) {
                return Err(TweakOpError::Failed(
                    "Proces invalid pentru eliminarea excluderii Windows Defender.".into(),
                ));
            }
            let out = Command::new("powershell.exe")
                .env("CRP_MP_TARGET", &backup.target)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; Remove-MpPreference -ExclusionProcess $env:CRP_MP_TARGET",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(format!("Eliminare excludere Defender (process) esuata: {}", e)))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Remove-MpPreference -ExclusionProcess a esuat (exit {:?}): {}",
                    out.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let verify = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; (Get-MpPreference).ExclusionProcess | ForEach-Object { $_ }",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(format!("Verificare Get-MpPreference esuata: {}", e)))?;
            if !verify.status.success() {
                let stderr = String::from_utf8_lossy(&verify.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Verificarea eliminarii excluderii procesului Defender a esuat (exit {:?}): {}",
                    verify.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let stdout = String::from_utf8_lossy(&verify.stdout);
            if is_mp_preference_target_present(&stdout, &backup.target) {
                return Err(TweakOpError::Failed(format!(
                    "Excluderea de proces Windows Defender '{}' este inca prezenta dupa eliminare (Get-MpPreference).",
                    backup.target
                )));
            }
        } else if backup.kind == "defender_scan_cpu_load" {
            let val = backup.original_value.trim().parse::<u32>().map_err(|_| {
                TweakOpError::Failed(format!(
                    "Valoare invalida pentru ScanAvgCPULoadFactor: '{}'.",
                    backup.original_value
                ))
            })?;
            if !(5..=100).contains(&val) {
                return Err(TweakOpError::Failed(format!(
                    "Valoarea ScanAvgCPULoadFactor ({}) este in afara intervalului sigur 5..=100.",
                    val
                )));
            }
            let script = format!(
                "$ErrorActionPreference = 'Stop'; Set-MpPreference -ScanAvgCPULoadFactor {}",
                val
            );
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
                .map_err(|e| TweakOpError::Failed(format!("Restaurare ScanAvgCPULoadFactor esuata: {}", e)))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Set-MpPreference -ScanAvgCPULoadFactor {} a esuat (exit {:?}): {}",
                    val,
                    out.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let verify = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; (Get-MpPreference).ScanAvgCPULoadFactor",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| TweakOpError::Failed(format!("Verificare ScanAvgCPULoadFactor esuata: {}", e)))?;
            if !verify.status.success() {
                let stderr = String::from_utf8_lossy(&verify.stderr).trim().to_string();
                return Err(TweakOpError::Failed(format!(
                    "Verificarea ScanAvgCPULoadFactor a esuat (exit {:?}): {}",
                    verify.status.code(),
                    if stderr.is_empty() { "eroare necunoscuta" } else { &stderr }
                )));
            }
            let actual = String::from_utf8_lossy(&verify.stdout).trim().to_string();
            if actual != val.to_string() {
                return Err(TweakOpError::Failed(format!(
                    "ScanAvgCPULoadFactor nu a revenit la {} (valoare raportata de Get-MpPreference: '{}').",
                    val, actual
                )));
            }
        } else if backup.kind == "netsh_tcp_global"
            && is_valid_netsh_tcp_setting(&backup.target, &backup.original_value)
        {
            let setting = format!("{}={}", backup.target, backup.original_value);
            let _ = Command::new("netsh.exe")
                .args(["int", "tcp", "set", "global", &setting])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        if backup.kind == "linux_launch_profile" {
            let paths = crate::paths::AppPaths::resolve();
            let profile: crate::tweaks::linux::LinuxLaunchProfile =
                if backup.original_value.trim().is_empty() {
                    crate::tweaks::linux::LinuxLaunchProfile::default()
                } else {
                    serde_json::from_str(&backup.original_value).unwrap_or_default()
                };
            crate::tweaks::linux::sync_linux_launch_artifacts(&paths, &profile)
                .map_err(TweakOpError::Failed)?;
        }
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

/// Caps NIC `*ReceiveBuffers` to `min(driver_max, 1024)` to prevent excessive ring buffering.
pub fn cap_nic_receive_buffers(driver_max: u32) -> u32 {
    driver_max.min(1024)
}

/// Sets `*ReceiveBuffers` on installed physical network adapters to `min(driver_max, 1024)`
/// by reading each adapter's own `Ndi\params\*ReceiveBuffers\max` limit.
/// Intentionally leaves `*TransmitBuffers` untouched to prevent local TX bufferbloat (+5-35 ms).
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
            if let Ok(ndi_key) = adapter_key.open_subkey("Ndi\\params\\*ReceiveBuffers") {
                if let Ok(max_str) = ndi_key.get_value::<String, _>("max") {
                    if let Ok(driver_max) = max_str.trim().parse::<u32>() {
                        if driver_max > 0 {
                            let target = cap_nic_receive_buffers(driver_max);
                            if let Ok(entry) = apply_registry_value(
                                RegHive::Hklm,
                                &adapter_path,
                                "*ReceiveBuffers",
                                &RegValueData::Sz(target.to_string()),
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
        Ok(vec![BackupEntry::Registry(RegistryBackup {
            hive: RegHive::Hklm,
            subkey: "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}\\0001".into(),
            value_name: "*ReceiveBuffers".into(),
            existed: true,
            original: Some(RegValueData::Sz("256".into())),
        })])
    }
}

/// Checks whether a Tcpip interface has an active IPv4 address (non-empty and not `0.0.0.0`).
pub fn has_active_ipv4(dhcp_ip: Option<&str>, static_ips: &[String]) -> bool {
    let is_valid = |s: &str| {
        let t = s.trim();
        !t.is_empty() && t != "0.0.0.0"
    };
    if dhcp_ip.map(is_valid).unwrap_or(false) {
        return true;
    }
    static_ips.iter().any(|ip| is_valid(ip))
}

/// Disables Nagle's algorithm and TCP Delayed ACK on active IPv4 interfaces under
/// `HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{GUID}`.
pub fn apply_tcp_nodelay_ack() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        use winreg::RegKey;

        let mut backups = Vec::new();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let ifaces_root = "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces";

        let Ok(ifaces_key) = hklm.open_subkey(ifaces_root) else {
            return Ok(backups);
        };

        for guid in ifaces_key.enum_keys().flatten() {
            let iface_path = format!("{}\\{}", ifaces_root, guid);
            let Ok(iface_key) = hklm.open_subkey(&iface_path) else {
                continue;
            };

            let dhcp_ip: Option<String> = iface_key.get_value("DhcpIPAddress").ok();
            let static_ips: Vec<String> = match read_reg_value(&hklm, &iface_path, "IPAddress") {
                Some(RegValueData::MultiSz(list)) => list,
                Some(RegValueData::Sz(single)) => vec![single],
                _ => Vec::new(),
            };

            if !has_active_ipv4(dhcp_ip.as_deref(), &static_ips) {
                continue;
            }

            for (name, val) in [
                ("TcpAckFrequency", 1u32),
                ("TCPNoDelay", 1u32),
                ("TcpDelAckTicks", 0u32),
            ] {
                if let Ok(entry) = apply_registry_value(
                    RegHive::Hklm,
                    &iface_path,
                    name,
                    &RegValueData::Dword(val),
                ) {
                    backups.push(entry);
                }
            }
        }
        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        let iface = "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\{00000000-0000-0000-0000-000000000001}";
        Ok(vec![
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: iface.into(),
                value_name: "TcpAckFrequency".into(),
                existed: false,
                original: None,
            }),
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: iface.into(),
                value_name: "TCPNoDelay".into(),
                existed: false,
                original: None,
            }),
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: iface.into(),
                value_name: "TcpDelAckTicks".into(),
                existed: false,
                original: None,
            }),
        ])
    }
}

/// Ethernet EEE / GreenEthernet / ULP and Wi-Fi PSM parameters disabled (set to `"0"`)
/// strictly when the exact `Ndi\params\<PARAM>` subkey exists on an adapter.
pub const NIC_POWER_DISABLE_PARAMS: &[&str] = &[
    "*EEE",
    "EEE",
    "AdvancedEEE",
    "EnableGreenEthernet",
    "GreenEthernet",
    "GigaLite",
    "ULPMode",
    "PowerSavingMode",
    "uAPSDSupport",
];

/// Disables latency-inducing Ethernet EEE/GreenEthernet/ULP and Wi-Fi PSM/SMPS power-saving
/// parameters on `{4d36e972-e325-11ce-bfc1-08002be10318}\00xx` adapters strictly when the
/// adapter driver exposes the exact `Ndi\params\<PARAM>` subkey.
pub fn apply_wifi_nic_power_latency() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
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

            for param in NIC_POWER_DISABLE_PARAMS {
                let ndi_path = format!("Ndi\\params\\{}", param);
                if adapter_key.open_subkey(&ndi_path).is_ok() {
                    if let Ok(entry) = apply_registry_value(
                        RegHive::Hklm,
                        &adapter_path,
                        param,
                        &RegValueData::Sz("0".into()),
                    ) {
                        backups.push(entry);
                    }
                }
            }

            // Wi-Fi MIMO Power Save Mode: set to "3" (No SMPS) ONLY if Ndi\params\MimoPowerSaveMode\enum contains "3".
            if adapter_key
                .open_subkey("Ndi\\params\\MimoPowerSaveMode")
                .is_ok()
            {
                if let Ok(enum_key) =
                    adapter_key.open_subkey("Ndi\\params\\MimoPowerSaveMode\\enum")
                {
                    if enum_key.get_raw_value("3").is_ok() {
                        if let Ok(entry) = apply_registry_value(
                            RegHive::Hklm,
                            &adapter_path,
                            "MimoPowerSaveMode",
                            &RegValueData::Sz("3".into()),
                        ) {
                            backups.push(entry);
                        }
                    }
                }
            }
        }
        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        let adapter = "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e972-e325-11ce-bfc1-08002be10318}\\0001";
        Ok(vec![
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: adapter.into(),
                value_name: "*EEE".into(),
                existed: true,
                original: Some(RegValueData::Sz("1".into())),
            }),
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: adapter.into(),
                value_name: "uAPSDSupport".into(),
                existed: true,
                original: Some(RegValueData::Sz("1".into())),
            }),
            BackupEntry::Registry(RegistryBackup {
                hive: RegHive::Hklm,
                subkey: adapter.into(),
                value_name: "MimoPowerSaveMode".into(),
                existed: true,
                original: Some(RegValueData::Sz("0".into())),
            }),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetshTcpGlobalState {
    pub autotuninglevel: String,
    pub rss: String,
    pub rsc: String,
}

impl Default for NetshTcpGlobalState {
    fn default() -> Self {
        Self {
            autotuninglevel: "normal".into(),
            rss: "enabled".into(),
            rsc: "enabled".into(),
        }
    }
}

pub fn is_valid_netsh_tcp_setting(target: &str, value: &str) -> bool {
    match target {
        "autotuninglevel" => matches!(
            value,
            "disabled" | "highlyrestricted" | "restricted" | "normal" | "experimental"
        ),
        "rss" | "rsc" => matches!(value, "enabled" | "disabled"),
        _ => false,
    }
}

fn normalize_netsh_bool(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "enabled" | "activat" | "activată" | "activata" | "on" => Some("enabled"),
        "disabled" | "dezactivat" | "dezactivată" | "dezactivata" | "off" => Some("disabled"),
        _ => None,
    }
}

fn normalize_netsh_autotuning(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "disabled" | "dezactivat" | "dezactivată" | "dezactivata" => Some("disabled"),
        "highlyrestricted" => Some("highlyrestricted"),
        "restricted" | "restricționat" | "restrictionat" => Some("restricted"),
        "normal" => Some("normal"),
        "experimental" => Some("experimental"),
        _ => None,
    }
}

/// Parses `netsh int tcp show global` output into safe canonical tokens for `CommandBackup`.
pub fn parse_netsh_tcp_global(output: &str) -> NetshTcpGlobalState {
    let mut state = NetshTcpGlobalState::default();
    for line in output.lines() {
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        let key = lhs.trim().to_lowercase();
        let val = rhs.trim();
        if key.contains("auto-tuning") || key.contains("reglare automat") {
            if let Some(norm) = normalize_netsh_autotuning(val) {
                state.autotuninglevel = norm.into();
            }
        } else if key.contains("receive-side scaling") || key.contains("scalare") {
            if let Some(norm) = normalize_netsh_bool(val) {
                state.rss = norm.into();
            }
        } else if key.contains("receive segment coalescing") || key.contains("coalescen") {
            if let Some(norm) = normalize_netsh_bool(val) {
                state.rsc = norm.into();
            }
        }
    }
    state
}

/// Captures `netsh int tcp show global` state into `CommandBackup` and enforces
/// `autotuninglevel=normal`, `rss=enabled`, `rsc=disabled` (leaving ECN untouched for PPPoE safety).
pub fn apply_tcp_stack_autotuning() -> Result<Vec<BackupEntry>, TweakOpError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let query = Command::new("netsh.exe")
            .args(["int", "tcp", "show", "global"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| TweakOpError::Failed(e.to_string()))?;

        let raw = String::from_utf8_lossy(&query.stdout);
        let orig = parse_netsh_tcp_global(&raw);

        let mut backups = Vec::new();
        for (target, desired, original) in [
            ("autotuninglevel", "normal", orig.autotuninglevel),
            ("rss", "enabled", orig.rss),
            ("rsc", "disabled", orig.rsc),
        ] {
            let arg = format!("{}={}", target, desired);
            let status = Command::new("netsh.exe")
                .args(["int", "tcp", "set", "global", &arg])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map_err(|e| TweakOpError::Failed(e.to_string()))?;

            if status.success() {
                backups.push(BackupEntry::Command(CommandBackup {
                    kind: "netsh_tcp_global".into(),
                    target: target.into(),
                    original_value: original,
                }));
            }
        }

        if backups.is_empty() {
            return Err(TweakOpError::AccessDenied);
        }

        Ok(backups)
    }

    #[cfg(not(windows))]
    {
        Ok(vec![
            BackupEntry::Command(CommandBackup {
                kind: "netsh_tcp_global".into(),
                target: "autotuninglevel".into(),
                original_value: "normal".into(),
            }),
            BackupEntry::Command(CommandBackup {
                kind: "netsh_tcp_global".into(),
                target: "rss".into(),
                original_value: "enabled".into(),
            }),
            BackupEntry::Command(CommandBackup {
                kind: "netsh_tcp_global".into(),
                target: "rsc".into(),
                original_value: "enabled".into(),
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
    if is_safe_service_name(service_name) {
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

pub fn is_safe_defender_target(input: &str) -> bool {
    let trimmed = input.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 320
        && !trimmed.chars().any(|c| c.is_control())
}

/// Checks whether a target path/process is still listed in `Get-MpPreference` line output.
pub fn is_mp_preference_target_present(get_mp_output: &str, target: &str) -> bool {
    let needle = target.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    get_mp_output
        .lines()
        .any(|line| line.trim().to_ascii_lowercase() == needle)
}

/// Adds reversible Windows Defender exclusions for `.minecraft`, Temurin 25 directory,
/// Modrinth bundled Java directories, Official Launcher runtime directories, and exact
/// `javaw.exe` / `java.exe` paths, and caps `ScanAvgCPULoadFactor` to 20.
pub fn apply_defender_minecraft_exclusions(
    mc_dir: &std::path::Path,
    temurin_dir: &std::path::Path,
    javaw_path: &std::path::Path,
) -> Result<Vec<BackupEntry>, TweakOpError> {
    apply_defender_minecraft_exclusions_multi(
        &[mc_dir.to_path_buf(), temurin_dir.to_path_buf()],
        &[javaw_path.to_path_buf()],
    )
}

/// Multi-path variant adding reversible Windows Defender exclusions for all provided
/// runtime/game folders and Java executables (Temurin/Adoptium, Modrinth, Official).
pub fn apply_defender_minecraft_exclusions_multi(
    exclusion_dirs: &[std::path::PathBuf],
    exclusion_procs: &[std::path::PathBuf],
) -> Result<Vec<BackupEntry>, TweakOpError> {
    let mut dirs_str: Vec<String> = Vec::new();
    let mut seen_dirs = std::collections::HashSet::new();
    for p in exclusion_dirs {
        let s = p.to_string_lossy().to_string();
        if !is_safe_defender_target(&s) {
            return Err(TweakOpError::Failed(
                "Cale invalida pentru excluderea Windows Defender.".into(),
            ));
        }
        if seen_dirs.insert(s.to_ascii_lowercase()) {
            dirs_str.push(s);
        }
    }

    let mut procs_str: Vec<String> = Vec::new();
    let mut seen_procs = std::collections::HashSet::new();
    for p in exclusion_procs {
        let s = p.to_string_lossy().to_string();
        if !is_safe_defender_target(&s) {
            return Err(TweakOpError::Failed(
                "Proces invalid pentru excluderea Windows Defender.".into(),
            ));
        }
        if seen_procs.insert(s.to_ascii_lowercase()) {
            procs_str.push(s);
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut backups = Vec::new();

        for path_str in &dirs_str {
            let out = Command::new("powershell.exe")
                .env("CRP_MP_TARGET", path_str)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "Add-MpPreference -ExclusionPath $env:CRP_MP_TARGET",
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

        for proc_str in &procs_str {
            if let Ok(out) = Command::new("powershell.exe")
                .env("CRP_MP_TARGET", proc_str)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "Add-MpPreference -ExclusionProcess $env:CRP_MP_TARGET",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if out.status.success() {
                    backups.push(BackupEntry::Command(CommandBackup {
                        kind: "defender_exclusion_process".into(),
                        target: proc_str.clone(),
                        original_value: "removed".into(),
                    }));
                }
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
        let mut backups = Vec::new();
        for d in dirs_str {
            backups.push(BackupEntry::Command(CommandBackup {
                kind: "defender_exclusion_path".into(),
                target: d,
                original_value: "removed".into(),
            }));
        }
        for p in procs_str {
            backups.push(BackupEntry::Command(CommandBackup {
                kind: "defender_exclusion_process".into(),
                target: p,
                original_value: "removed".into(),
            }));
        }
        backups.push(BackupEntry::Command(CommandBackup {
            kind: "defender_scan_cpu_load".into(),
            target: "ScanAvgCPULoadFactor".into(),
            original_value: "50".into(),
        }));
        Ok(backups)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_nic_receive_buffers_caps_at_1024_and_preserves_smaller_max() {
        assert_eq!(cap_nic_receive_buffers(4096), 1024);
        assert_eq!(cap_nic_receive_buffers(2048), 1024);
        assert_eq!(cap_nic_receive_buffers(1024), 1024);
        assert_eq!(cap_nic_receive_buffers(512), 512);
        assert_eq!(cap_nic_receive_buffers(256), 256);
    }

    #[test]
    fn has_active_ipv4_filters_inactive_and_zero_interfaces() {
        assert!(!has_active_ipv4(None, &[]));
        assert!(!has_active_ipv4(Some(""), &[]));
        assert!(!has_active_ipv4(Some("0.0.0.0"), &["0.0.0.0".into()]));
        assert!(has_active_ipv4(Some("192.168.1.42"), &[]));
        assert!(has_active_ipv4(
            Some("0.0.0.0"),
            &["0.0.0.0".into(), "10.0.0.5".into()]
        ));
    }

    #[test]
    fn parse_netsh_tcp_global_parses_english_and_localized_output() {
        let english = "\
Querying active state...\n\
\n\
TCP Global Parameters\n\
----------------------------------------------\n\
Receive-Side Scaling State          : disabled\n\
Receive Window Auto-Tuning Level    : restricted\n\
ECN Capability                      : disabled\n\
Receive Segment Coalescing State    : enabled\n";

        let parsed = parse_netsh_tcp_global(english);
        assert_eq!(parsed.rss, "disabled");
        assert_eq!(parsed.autotuninglevel, "restricted");
        assert_eq!(parsed.rsc, "enabled");

        let romanian = "\
Stare scalare la primire            : activat\n\
Nivel reglare automată fereastră    : dezactivat\n\
Stare coalescență segmente primire  : activat\n";

        let parsed_ro = parse_netsh_tcp_global(romanian);
        assert_eq!(parsed_ro.rss, "enabled");
        assert_eq!(parsed_ro.autotuninglevel, "disabled");
        assert_eq!(parsed_ro.rsc, "enabled");

        let fallback = parse_netsh_tcp_global("");
        assert_eq!(fallback, NetshTcpGlobalState::default());
    }

    #[test]
    fn netsh_tcp_setting_validator_whitelists_safe_values_only() {
        assert!(is_valid_netsh_tcp_setting("autotuninglevel", "normal"));
        assert!(is_valid_netsh_tcp_setting("autotuninglevel", "disabled"));
        assert!(is_valid_netsh_tcp_setting("rss", "enabled"));
        assert!(is_valid_netsh_tcp_setting("rsc", "disabled"));
        assert!(!is_valid_netsh_tcp_setting("ecncapability", "enabled"));
        assert!(!is_valid_netsh_tcp_setting("rsc", "disabled & calc"));
    }

    #[test]
    fn wifi_nic_power_params_cover_ethernet_eee_and_wifi_psm() {
        for param in [
            "*EEE",
            "EEE",
            "AdvancedEEE",
            "EnableGreenEthernet",
            "GreenEthernet",
            "GigaLite",
            "ULPMode",
            "PowerSavingMode",
            "uAPSDSupport",
        ] {
            assert!(
                NIC_POWER_DISABLE_PARAMS.contains(&param),
                "Missing {}",
                param
            );
        }
    }

    #[test]
    fn defender_target_validator_rejects_empty_and_control_chars() {
        assert!(is_safe_defender_target("C:\\Users\\Alex\\.minecraft"));
        assert!(!is_safe_defender_target(""));
        assert!(!is_safe_defender_target("C:\\Users\\Alex\n; calc.exe"));
        assert!(!is_safe_defender_target("C:\\Users\\Alex\0bad"));
    }

    #[test]
    fn mp_preference_presence_check_matches_case_insensitively() {
        let output = "C:\\Users\\Alex\\.minecraft\r\nC:\\Tools\\java\\bin\\javaw.exe\r\n";
        assert!(is_mp_preference_target_present(
            output,
            "c:\\users\\alex\\.minecraft"
        ));
        assert!(is_mp_preference_target_present(
            output,
            "C:\\Tools\\Java\\Bin\\javaw.exe"
        ));
        assert!(!is_mp_preference_target_present(
            output,
            "C:\\Users\\Alex\\other"
        ));
        assert!(!is_mp_preference_target_present("", "C:\\Users\\Alex\\.minecraft"));
    }
}
