use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub backups_dir: PathBuf,
    pub backup_files_dir: PathBuf,
    pub backup_state_file: PathBuf,
    pub java_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub drivers_dir: PathBuf,
    pub session_file: PathBuf,
    pub settings_file: PathBuf,
    pub onboarding_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let base = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(dirs::data_local_dir)
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        Self::from_root(base.join("CRP-Optimizer"))
    }

    pub fn from_root(root: PathBuf) -> Self {
        let backups_dir = root.join("backups");
        let backup_files_dir = backups_dir.join("files");
        let backup_state_file = backups_dir.join("state.json");
        let java_dir = root.join("java");
        let cache_dir = root.join("cache");
        let drivers_dir = cache_dir.join("drivers");
        let session_file = root.join("session.dat");
        let settings_file = root.join("settings.json");
        let onboarding_file = root.join("onboarding_v1.json");

        Self {
            root,
            backups_dir,
            backup_files_dir,
            backup_state_file,
            java_dir,
            cache_dir,
            drivers_dir,
            session_file,
            settings_file,
            onboarding_file,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.root,
            &self.backups_dir,
            &self.backup_files_dir,
            &self.java_dir,
            &self.cache_dir,
            &self.drivers_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn temurin_25_dir(&self) -> PathBuf {
        self.java_dir.join("temurin-25")
    }

    pub fn backup_file_slot(&self, tag: &str, original: &Path) -> PathBuf {
        let raw_name = original
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file.bak");
        let safe_name: String = raw_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let clean_name = if safe_name.is_empty() || safe_name == "." || safe_name == ".." {
            "file.bak".to_string()
        } else {
            safe_name.replace("..", "_")
        };
        let safe_tag: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.backup_files_dir
            .join(format!("{}_{}", safe_tag, clean_name))
    }
}
