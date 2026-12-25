use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Restore point failed: {0}")]
    RestorePoint(String),
    #[error("Fișierul de backup lipsește: {0}")]
    MissingBackupFile(String),
    #[error("Verificare SHA-256 eșuată la restaurare pentru {path} (așteptat {expected}, obținut {actual})")]
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("Restaurare eșuată: {0}")]
    RestoreFailed(String),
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
    #[serde(default)]
    pub original_sha256: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReceiptEntry {
    pub kind: String,
    pub target: String,
    pub ok: bool,
    pub detail: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReceipt {
    pub schema_version: u32,
    pub receipt_id: String,
    pub created_at: DateTime<Utc>,
    pub restored_tweaks: usize,
    pub restored_files: usize,
    pub error_count: usize,
    pub entries: Vec<RestoreReceiptEntry>,
    pub receipt_sha256: String,
}

impl RestoreReceipt {
    pub fn build(
        restored_tweaks: usize,
        restored_files: usize,
        entries: Vec<RestoreReceiptEntry>,
    ) -> Self {
        let created_at = Utc::now();
        let receipt_id = format!("restore-{}", created_at.format("%Y%m%dT%H%M%SZ"));
        let error_count = entries.iter().filter(|e| !e.ok).count();
        let receipt_sha256 = Self::compute_digest(
            &receipt_id,
            &created_at,
            restored_tweaks,
            restored_files,
            error_count,
            &entries,
        );
        Self {
            schema_version: 1,
            receipt_id,
            created_at,
            restored_tweaks,
            restored_files,
            error_count,
            entries,
            receipt_sha256,
        }
    }

    pub fn verify_digest(&self) -> bool {
        let expected = Self::compute_digest(
            &self.receipt_id,
            &self.created_at,
            self.restored_tweaks,
            self.restored_files,
            self.error_count,
            &self.entries,
        );
        self.receipt_sha256 == expected
    }

    fn compute_digest(
        receipt_id: &str,
        created_at: &DateTime<Utc>,
        restored_tweaks: usize,
        restored_files: usize,
        error_count: usize,
        entries: &[RestoreReceiptEntry],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"crp-restore-receipt-v1|");
        hasher.update(receipt_id.as_bytes());
        hasher.update(b"|");
        hasher.update(created_at.to_rfc3339().as_bytes());
        hasher.update(b"|");
        hasher.update(restored_tweaks.to_string().as_bytes());
        hasher.update(b"|");
        hasher.update(restored_files.to_string().as_bytes());
        hasher.update(b"|");
        hasher.update(error_count.to_string().as_bytes());
        for e in entries {
            hasher.update(b"|");
            hasher.update(e.kind.as_bytes());
            hasher.update(b":");
            hasher.update(e.target.as_bytes());
            hasher.update(b":");
            hasher.update(if e.ok { b"OK".as_slice() } else { b"ERR".as_slice() });
            hasher.update(b":");
            hasher.update(e.sha256.as_deref().unwrap_or("").as_bytes());
        }
        hex::encode(hasher.finalize())
    }
}

pub fn write_restore_receipt(
    backups_dir: &Path,
    receipt: &RestoreReceipt,
) -> Result<PathBuf, BackupError> {
    let receipts_dir = backups_dir.join("receipts");
    fs::create_dir_all(&receipts_dir)?;
    let path = receipts_dir.join(format!("{}.json", receipt.receipt_id));
    let tmp = receipts_dir.join(format!("{}.json.tmp", receipt.receipt_id));
    let json = serde_json::to_string_pretty(receipt)?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &path)?;
    Ok(path)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupState {
    pub schema_version: u32,
    pub last_restore_point: Option<DateTime<Utc>>,
    pub saved_power_plan_guid: Option<String>,
    pub tweaks: BTreeMap<String, TweakSnapshot>,
    pub file_backups: BTreeMap<String, FileBackup>,
}

fn sha256_path(path: &Path) -> Result<String, BackupError> {
    let bytes = fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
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

    /// Saves a copy of a file into `backup_copy_path` with its SHA-256 digest if not already backed up under `key`.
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
        let original_sha256 = if existed {
            if let Some(parent) = backup_copy_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(original_path, backup_copy_path)?;
            Some(sha256_path(backup_copy_path)?)
        } else {
            None
        };
        self.file_backups.insert(
            key.to_string(),
            FileBackup {
                original_path: original_path.to_string_lossy().to_string(),
                backup_path: backup_copy_path.to_string_lossy().to_string(),
                existed,
                original_sha256,
            },
        );
        Ok(())
    }

    /// Restores a previously backed-up file loudly (verifying backup presence, checksum, and
    /// propagating every copy/remove failure) and removes its backup record ONLY after success.
    pub fn restore_file(&mut self, key: &str) -> Result<bool, BackupError> {
        let Some(record) = self.file_backups.get(key).cloned() else {
            return Ok(false);
        };
        let orig = PathBuf::from(&record.original_path);
        let bak = PathBuf::from(&record.backup_path);
        if record.existed {
            if !bak.exists() {
                return Err(BackupError::MissingBackupFile(format!(
                    "{} (pentru {})",
                    bak.display(),
                    orig.display()
                )));
            }
            if let Some(expected) = &record.original_sha256 {
                let actual_bak = sha256_path(&bak)?;
                if &actual_bak != expected {
                    return Err(BackupError::ChecksumMismatch {
                        path: bak.display().to_string(),
                        expected: expected.clone(),
                        actual: actual_bak,
                    });
                }
            }
            if let Some(parent) = orig.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&bak, &orig)?;
            if let Some(expected) = &record.original_sha256 {
                let actual_orig = sha256_path(&orig)?;
                if &actual_orig != expected {
                    return Err(BackupError::ChecksumMismatch {
                        path: orig.display().to_string(),
                        expected: expected.clone(),
                        actual: actual_orig,
                    });
                }
            }
            fs::remove_file(&bak)?;
        } else if orig.exists() {
            fs::remove_file(&orig)?;
        }
        self.file_backups.remove(key);
        Ok(true)
    }

    pub fn file_backup_keys(&self) -> Vec<String> {
        self.file_backups.keys().cloned().collect()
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
    fn file_backup_and_restore_preserves_original_content_and_verifies_sha256() {
        let dir = tempdir().unwrap();
        let original = dir.path().join("options.txt");
        let backup_copy = dir.path().join("backups/files/options.txt");
        fs::write(&original, "renderDistance:12\n").unwrap();

        let mut state = BackupState::default();
        state
            .backup_file_once("mc_options", &original, &backup_copy)
            .unwrap();
        assert!(state.file_backups["mc_options"].original_sha256.is_some());

        fs::write(&original, "renderDistance:10\n").unwrap();
        state
            .backup_file_once("mc_options", &original, &backup_copy)
            .unwrap();

        assert!(state.restore_file("mc_options").unwrap());
        assert_eq!(fs::read_to_string(&original).unwrap(), "renderDistance:12\n");
        assert!(!backup_copy.exists());
    }

    #[test]
    fn restore_file_fails_loudly_when_backup_copy_is_missing_or_corrupt() {
        let dir = tempdir().unwrap();
        let original = dir.path().join("options.txt");
        let backup_copy = dir.path().join("backups/files/options.txt");
        fs::write(&original, "renderDistance:12\n").unwrap();

        let mut state = BackupState::default();
        state
            .backup_file_once("mc_options", &original, &backup_copy)
            .unwrap();

        // Corrupt backup copy -> loud ChecksumMismatch, record retained
        fs::write(&backup_copy, "corrupted").unwrap();
        let err = state.restore_file("mc_options").unwrap_err();
        assert!(matches!(err, BackupError::ChecksumMismatch { .. }));
        assert!(state.file_backups.contains_key("mc_options"));

        // Missing backup copy -> loud MissingBackupFile, record retained
        fs::remove_file(&backup_copy).unwrap();
        let err2 = state.restore_file("mc_options").unwrap_err();
        assert!(matches!(err2, BackupError::MissingBackupFile(_)));
        assert!(state.file_backups.contains_key("mc_options"));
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

    #[test]
    fn restore_receipt_writes_and_verifies_sha256() {
        let dir = tempdir().unwrap();
        let receipt = RestoreReceipt::build(
            2,
            1,
            vec![RestoreReceiptEntry {
                kind: "file".into(),
                target: "options.txt".into(),
                ok: true,
                detail: "restored".into(),
                sha256: Some("abc".into()),
            }],
        );
        assert!(receipt.verify_digest());
        let saved = write_restore_receipt(dir.path(), &receipt).unwrap();
        let loaded: RestoreReceipt =
            serde_json::from_str(&fs::read_to_string(saved).unwrap()).unwrap();
        assert!(loaded.verify_digest());
        assert_eq!(loaded.receipt_sha256, receipt.receipt_sha256);
    }
}
