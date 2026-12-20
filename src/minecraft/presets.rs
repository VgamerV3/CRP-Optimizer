use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backup::BackupState;
use crate::paths::AppPaths;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("Eroare la aplicarea preseturilor Minecraft: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresetTier {
    LowEnd,
    Balanced,
    HighEnd,
}

impl PresetTier {
    pub const ALL: &'static [PresetTier] = &[
        PresetTier::LowEnd,
        PresetTier::Balanced,
        PresetTier::HighEnd,
    ];

    pub fn label_ro(&self) -> &'static str {
        match self {
            PresetTier::LowEnd => "Performanta (8 chunks, laptop / PC slab)",
            PresetTier::Balanced => "Echilibrat (10 chunks, recomandat)",
            PresetTier::HighEnd => "Calitate & FPS (12 chunks, PC performant)",
        }
    }

    pub fn render_distance(&self) -> u32 {
        match self {
            PresetTier::LowEnd => 8,
            PresetTier::Balanced => 10,
            PresetTier::HighEnd => 12,
        }
    }

    pub fn simulation_distance(&self) -> u32 {
        match self {
            PresetTier::LowEnd => 6,
            PresetTier::Balanced => 8,
            PresetTier::HighEnd => 10,
        }
    }

    pub fn entity_distance_scaling(&self) -> &'static str {
        match self {
            PresetTier::LowEnd => "0.75",
            PresetTier::Balanced => "1.0",
            PresetTier::HighEnd => "1.25",
        }
    }
}

/// Merges preset keys into existing `options.txt` content without deleting user keybinds,
/// mouse sensitivity, language, or resource packs.
pub fn merge_options_txt(existing: &str, tier: PresetTier) -> String {
    let mut updates: BTreeMap<&str, String> = BTreeMap::new();
    updates.insert("renderDistance", tier.render_distance().to_string());
    updates.insert("simulationDistance", tier.simulation_distance().to_string());
    updates.insert(
        "entityDistanceScaling",
        tier.entity_distance_scaling().to_string(),
    );
    updates.insert("graphicsMode", "0".into()); // Fast graphics
    updates.insert("particles", if tier == PresetTier::LowEnd { "1" } else { "0" }.into());
    updates.insert("renderClouds", "\"fast\"".into());
    updates.insert("entityShadows", if tier == PresetTier::LowEnd { "false" } else { "true" }.into());
    updates.insert("biomeBlendRadius", if tier == PresetTier::LowEnd { "1" } else { "2" }.into());
    updates.insert("mipmapLevels", "2".into());
    updates.insert("enableVsync", "false".into());
    updates.insert("maxFps", "260".into());
    updates.insert("prioritizeChunkUpdates", "2".into());

    let mut seen = BTreeMap::new();
    let mut lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        if let Some((key, _val)) = line.split_once(':') {
            if let Some(new_val) = updates.get(key) {
                lines.push(format!("{}:{}", key, new_val));
                seen.insert(key.to_string(), true);
                continue;
            }
        }
        lines.push(line.to_string());
    }

    for (key, new_val) in &updates {
        if !seen.contains_key(*key) {
            lines.push(format!("{}:{}", key, new_val));
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn build_sodium_options_json(tier: PresetTier) -> String {
    let quality = match tier {
        PresetTier::LowEnd => "FAST",
        PresetTier::Balanced => "FAST",
        PresetTier::HighEnd => "FANCY",
    };
    let weather = match tier {
        PresetTier::LowEnd => "FAST",
        _ => "DEFAULT",
    };

    let json = serde_json::json!({
        "quality": {
            "cloud_quality": "FAST",
            "weather_quality": weather,
            "leaves_quality": quality,
            "enable_vignette": false
        },
        "advanced": {
            "enable_memory_tracing": false,
            "use_persistent_mapping": true,
            "cpu_render_ahead_limit": 3
        },
        "performance": {
            "chunk_builder_threads": 0,
            "always_defer_chunk_updates_v2": true,
            "animate_only_visible_textures": true,
            "use_entity_culling": true,
            "use_fog_occlusion": true,
            "use_block_face_culling": true,
            "use_no_error_g_l_context": true
        }
    });

    serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into())
}

pub fn apply_minecraft_presets(
    mc_dir: &Path,
    tier: PresetTier,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, PresetError> {
    fs::create_dir_all(mc_dir).map_err(|e| PresetError::Io(e.to_string()))?;

    let options_path = mc_dir.join("options.txt");
    let options_bak = paths.backup_file_slot("mc_options", &options_path);
    backup_state
        .backup_file_once("mc_options_txt", &options_path, &options_bak)
        .map_err(|e| PresetError::Io(e.to_string()))?;

    let existing_options = fs::read_to_string(&options_path).unwrap_or_default();
    let merged = merge_options_txt(&existing_options, tier);
    fs::write(&options_path, merged).map_err(|e| PresetError::Io(e.to_string()))?;

    let config_dir = mc_dir.join("config");
    fs::create_dir_all(&config_dir).map_err(|e| PresetError::Io(e.to_string()))?;
    let sodium_path = config_dir.join("sodium-options.json");
    let sodium_bak = paths.backup_file_slot("mc_sodium", &sodium_path);
    backup_state
        .backup_file_once("mc_sodium_options", &sodium_path, &sodium_bak)
        .map_err(|e| PresetError::Io(e.to_string()))?;

    let sodium_json = build_sodium_options_json(tier);
    fs::write(&sodium_path, sodium_json).map_err(|e| PresetError::Io(e.to_string()))?;

    Ok(format!(
        "Preseturile '{}' ({} chunks) au fost aplicate in options.txt si config/sodium-options.json (backup salvat).",
        tier.label_ro(),
        tier.render_distance()
    ))
}

pub fn restore_minecraft_presets(backup_state: &mut BackupState) -> Result<String, PresetError> {
    let a = backup_state
        .restore_file("mc_options_txt")
        .map_err(|e| PresetError::Io(e.to_string()))?;
    let b = backup_state
        .restore_file("mc_sodium_options")
        .map_err(|e| PresetError::Io(e.to_string()))?;
    if a || b {
        Ok("Fisierele options.txt si sodium-options.json au fost restaurate la versiunea originala.".into())
    } else {
        Ok("Nu exista backup-uri de preseturi Minecraft de restaurat.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn presets_never_use_unplayable_render_distance() {
        for tier in PresetTier::ALL {
            assert!(tier.render_distance() >= 8);
            assert!(tier.render_distance() <= 12);
        }
    }

    #[test]
    fn merge_options_txt_preserves_user_keybinds_and_lang() {
        let original = "lang:ro_ro\nkey_key.jump:key.keyboard.space\nrenderDistance:20\n";
        let merged = merge_options_txt(original, PresetTier::Balanced);
        assert!(merged.contains("lang:ro_ro\n"));
        assert!(merged.contains("key_key.jump:key.keyboard.space\n"));
        assert!(merged.contains("renderDistance:10\n"));
        assert!(!merged.contains("renderDistance:20"));
    }

    #[test]
    fn apply_and_restore_presets_roundtrip() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        fs::create_dir_all(&mc_dir).unwrap();
        fs::write(mc_dir.join("options.txt"), "lang:ro_ro\nrenderDistance:16\n").unwrap();

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();

        apply_minecraft_presets(&mc_dir, PresetTier::LowEnd, &paths, &mut state).unwrap();
        let after = fs::read_to_string(mc_dir.join("options.txt")).unwrap();
        assert!(after.contains("renderDistance:8"));
        assert!(mc_dir.join("config/sodium-options.json").exists());

        restore_minecraft_presets(&mut state).unwrap();
        let restored = fs::read_to_string(mc_dir.join("options.txt")).unwrap();
        assert_eq!(restored, "lang:ro_ro\nrenderDistance:16\n");
        assert!(!mc_dir.join("config/sodium-options.json").exists());
    }
}
