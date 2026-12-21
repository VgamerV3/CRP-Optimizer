use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Restore point failed: {0}")]
    RestorePoint(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegHive {
    Hkcu,
    Hklm,
}

impl RegHive {
    pub fn as_str(&self) -> &'static str {
        match self {
            RegHive::Hkcu => "HKCU",
            RegHive::Hklm => "HKLM",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum RegValueData {
    Sz(String),
    ExpandSz(String),
    Dword(u32),
    Qword(u64),
    Binary(Vec<u8>),
    MultiSz(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryBackup {
    pub hive: RegHive,
    pub subkey: String,
    pub value_name: String,
    pub existed: bool,
    pub original: Option<RegValueData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceBackup {
    pub service_name: String,
    pub existed: bool,
    pub original_start: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskBackup {
    pub task_path: String,
    pub was_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBackup {
    pub kind: String,
    pub target: String,
    pub original_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBackup {
    pub original_path: String,
    pub backup_path: String,
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "entry_type")]
pub enum BackupEntry {
    Registry(RegistryBackup),
    Service(ServiceBackup),
    ScheduledTask(ScheduledTaskBackup),
    Command(CommandBackup),
    File(FileBackup),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TweakSnapshot {
    pub tweak_id: String,
    pub applied_at: DateTime<Utc>,
    pub entries: Vec<BackupEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupState {
    pub schema_version: u32,
    pub last_restore_point: Option<DateTime<Utc>>,
    pub saved_power_plan_guid: Option<String>,
    pub tweaks: BTreeMap<String, TweakSnapshot>,
    pub file_backups: BTreeMap<String, FileBackup>,
}

impl BackupState {
    pub const CURRENT_SCHEMA: u32 = 1;

    pub fn load(path: &Path) -> Result<Self, BackupError> {
        if !path.exists() {
            return Ok(Self {
                schema_version: Self::CURRENT_SCHEMA,
                ..Default::default()
            });
        }
        let raw = fs::read_to_string(path)?;
        let mut parsed: Self = serde_json::from_str(&raw)?;
        if parsed.schema_version == 0 {
            parsed.schema_version = Self::CURRENT_SCHEMA;
        }
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> Result<(), BackupError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Records the original baseline for a tweak only if no snapshot already exists.
    /// This guarantees that re-applying a tweak never overwrites the user's true original values.
    pub fn record_tweak_if_absent(&mut self, tweak_id: &str, entries: Vec<BackupEntry>) -> bool {
        if self.tweaks.contains_key(tweak_id) {
            return false;
        }
        self.tweaks.insert(
            tweak_id.to_string(),
            TweakSnapshot {
                tweak_id: tweak_id.to_string(),
                applied_at: Utc::now(),
                entries,
            },
        );
        true
    }

    pub fn is_tweak_applied(&self, tweak_id: &str) -> bool {
        self.tweaks.contains_key(tweak_id)
    }

    pub fn take_tweak_snapshot(&mut self, tweak_id: &str) -> Option<TweakSnapshot> {
        self.tweaks.remove(tweak_id)
    }

    pub fn applied_tweak_ids(&self) -> Vec<String> {
        self.tweaks.keys().cloned().collect()
    }

    /// Saves a copy of a file into `backup_copy_path` if not already backed up under `key`.
    pub fn backup_file_once(
        &mut self,
        key: &str,
        original_path: &Path,
        backup_copy_path: &Path,
    ) -> Result<(), BackupError> {
        if self.file_backups.contains_key(key) {
            return Ok(());
        }
        let existed = original_path.exists();
        if existed {
            if let Some(parent) = backup_copy_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(original_path, backup_copy_path)?;
        }
        self.file_backups.insert(
            key.to_string(),
            FileBackup {
                original_path: original_path.to_string_lossy().to_string(),
                backup_path: backup_copy_path.to_string_lossy().to_string(),
                existed,
            },
        );
        Ok(())
    }

    /// Restores a previously backed-up file and removes its backup record only after success.
    pub fn restore_file(&mut self, key: &str) -> Result<bool, BackupError> {
        let Some(record) = self.file_backups.get(key).cloned() else {
            return Ok(false);
        };
        let orig = PathBuf::from(&record.original_path);
        let bak = PathBuf::from(&record.backup_path);
        if record.existed {
            if bak.exists() {
                if let Some(parent) = orig.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&bak, &orig)?;
                let _ = fs::remove_file(&bak);
            }
        } else if orig.exists() {
            fs::remove_file(&orig)?;
        }
        self.file_backups.remove(key);
        Ok(true)
    }
}

/// Creates a Windows System Restore Point before making system tweaks.
pub fn create_system_restore_point(_description: &str) -> Result<String, BackupError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const SCRIPT: &str = "$ErrorActionPreference='Stop'; \
            Enable-ComputerRestore -Drive $env:SystemDrive -ErrorAction SilentlyContinue; \
            Checkpoint-Computer -Description 'CRP-Optimizer Backup' -RestorePointType 'MODIFY_SETTINGS'";

        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                SCRIPT,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;

        if output.status.success() {
            Ok("Punctul de restaurare Windows a fost creat cu succes.".into())
        } else {
            Err(BackupError::RestorePoint(
                "Nu s-a putut crea punctul de restaurare (verifica daca System Restore este activ si aplicatia ruleaza ca Administrator).".into(),
            ))
        }
    }

    #[cfg(not(windows))]
    {
        Ok("Punct de restaurare simulat (mediu non-Windows).".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn backup_state_roundtrip_and_first_write_wins() {
        let dir = tempdir().unwrap();
        let state_path = dir.path().join("backups/state.json");

        let mut state = BackupState::load(&state_path).unwrap();
        assert!(state.tweaks.is_empty());

        let first = vec![BackupEntry::Registry(RegistryBackup {
            hive: RegHive::Hkcu,
            subkey: "Control Panel\\Desktop".into(),
            value_name: "MenuShowDelay".into(),
            existed: true,
            original: Some(RegValueData::Sz("400".into())),
        })];
        assert!(state.record_tweak_if_absent("optimize_explorer", first.clone()));

        // Attempting to record again must preserve the original baseline.
        let second = vec![BackupEntry::Registry(RegistryBackup {
            hive: RegHive::Hkcu,
            subkey: "Control Panel\\Desktop".into(),
            value_name: "MenuShowDelay".into(),
            existed: true,
            original: Some(RegValueData::Sz("20".into())),
        })];
        assert!(!state.record_tweak_if_absent("optimize_explorer", second));

        state.save(&state_path).unwrap();
        let loaded = BackupState::load(&state_path).unwrap();
        assert!(loaded.is_tweak_applied("optimize_explorer"));
        let snap = loaded.tweaks.get("optimize_explorer").unwrap();
        assert_eq!(snap.entries, first);
    }

    #[test]
    fn file_backup_and_restore_preserves_original_content() {
        let dir = tempdir().unwrap();
        let original = dir.path().join("options.txt");
        let backup_copy = dir.path().join("backups/files/options.txt");
        fs::write(&original, "renderDistance:12\n").unwrap();

        let mut state = BackupState::default();
        state
            .backup_file_once("mc_options", &original, &backup_copy)
            .unwrap();

        // Simulate modification
        fs::write(&original, "renderDistance:10\n").unwrap();
        // Second backup call must not overwrite original snapshot
        state
            .backup_file_once("mc_options", &original, &backup_copy)
            .unwrap();

        assert!(state.restore_file("mc_options").unwrap());
        assert_eq!(fs::read_to_string(&original).unwrap(), "renderDistance:12\n");
    }

    #[test]
    fn file_backup_removes_newly_created_file_on_restore() {
        let dir = tempdir().unwrap();
        let new_file = dir.path().join("config/sodium-options.json");
        let backup_copy = dir.path().join("backups/files/sodium-options.json");

        let mut state = BackupState::default();
        state
            .backup_file_once("mc_sodium", &new_file, &backup_copy)
            .unwrap();
        fs::create_dir_all(new_file.parent().unwrap()).unwrap();
        fs::write(&new_file, "{}").unwrap();

        assert!(state.restore_file("mc_sodium").unwrap());
        assert!(!new_file.exists());
    }
}
