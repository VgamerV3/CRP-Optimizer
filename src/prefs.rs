use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::minecraft::java::GcMode;
use crate::minecraft::launchers::LauncherKind;
use crate::minecraft::presets::{PresetTier, WorldResolutionMode};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPrefs {
    pub selected_launcher: Option<LauncherKind>,
    pub custom_mc_dir: Option<String>,
    pub preset_tier: Option<PresetTier>,
    pub ram_mb: Option<u64>,
    pub gc_mode: Option<GcMode>,
    pub world_res_mode: Option<WorldResolutionMode>,
    pub world_res_target_fps: Option<u32>,
    pub world_res_user_customized: bool,
    #[serde(default = "default_true")]
    pub include_gpu_drivers_in_auto: bool,
    #[serde(default)]
    pub last_known_hwid: Option<String>,
    #[serde(default)]
    pub last_hardware_signature: Option<String>,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            selected_launcher: None,
            custom_mc_dir: None,
            preset_tier: None,
            ram_mb: None,
            gc_mode: None,
            world_res_mode: None,
            world_res_target_fps: None,
            world_res_user_customized: false,
            include_gpu_drivers_in_auto: true,
            last_known_hwid: None,
            last_hardware_signature: None,
        }
    }
}

impl UserPrefs {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn user_prefs_roundtrip_persists_all_choices() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("settings.json");

        // Missing file returns sensible defaults
        let missing = UserPrefs::load(&file);
        assert_eq!(missing, UserPrefs::default());
        assert!(missing.include_gpu_drivers_in_auto);
        assert!(!missing.world_res_user_customized);

        let prefs = UserPrefs {
            selected_launcher: Some(LauncherKind::PrismLauncher),
            custom_mc_dir: Some("C:\\Games\\Prism\\instances\\crpoptimizer\\.minecraft".into()),
            preset_tier: Some(PresetTier::LowEnd),
            ram_mb: Some(4096),
            gc_mode: Some(GcMode::G1Gc),
            world_res_mode: Some(WorldResolutionMode::Manual(75)),
            world_res_target_fps: Some(45),
            world_res_user_customized: true,
            include_gpu_drivers_in_auto: false,
            last_known_hwid: Some("abc123def456".into()),
            last_hardware_signature: Some("sig987654".into()),
        };
        prefs.save(&file).unwrap();

        let loaded = UserPrefs::load(&file);
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.selected_launcher, Some(LauncherKind::PrismLauncher));
        assert_eq!(
            loaded.custom_mc_dir.as_deref(),
            Some("C:\\Games\\Prism\\instances\\crpoptimizer\\.minecraft")
        );
        assert_eq!(loaded.world_res_mode, Some(WorldResolutionMode::Manual(75)));
        assert_eq!(loaded.world_res_target_fps, Some(45));
        assert_eq!(loaded.preset_tier, Some(PresetTier::LowEnd));
        assert_eq!(loaded.ram_mb, Some(4096));
        assert_eq!(loaded.gc_mode, Some(GcMode::G1Gc));
        assert!(loaded.world_res_user_customized);
        assert!(!loaded.include_gpu_drivers_in_auto);
        assert_eq!(loaded.last_known_hwid.as_deref(), Some("abc123def456"));
        assert_eq!(loaded.last_hardware_signature.as_deref(), Some("sig987654"));

        // Partial JSON keeps include_gpu_drivers_in_auto defaulting to true and HW fields as None
        fs::write(&file, r#"{"preset_tier": "UltraLow"}"#).unwrap();
        let partial = UserPrefs::load(&file);
        assert_eq!(partial.preset_tier, Some(PresetTier::UltraLow));
        assert!(partial.include_gpu_drivers_in_auto);
        assert!(!partial.world_res_user_customized);
        assert_eq!(partial.last_known_hwid, None);
        assert_eq!(partial.last_hardware_signature, None);

        // Corrupt JSON falls back cleanly to defaults
        fs::write(&file, "{broken json").unwrap();
        let corrupt = UserPrefs::load(&file);
        assert_eq!(corrupt, UserPrefs::default());
    }
}
