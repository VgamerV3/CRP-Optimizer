use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::backup::BackupState;
use crate::paths::AppPaths;
use crate::system::{GpuVendor, SystemInfo};

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("Eroare la aplicarea preseturilor Minecraft: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresetTier {
    UltraLow,
    LowEnd,
    Balanced,
    HighEnd,
}

impl PresetTier {
    pub const ALL: &'static [PresetTier] = &[
        PresetTier::UltraLow,
        PresetTier::LowEnd,
        PresetTier::Balanced,
        PresetTier::HighEnd,
    ];

    pub fn label_ro(&self) -> &'static str {
        match self {
            PresetTier::UltraLow => "Ultra-Low (4 chunks, PC 4 GB RAM / iGPU foarte slab)",
            PresetTier::LowEnd => "Performanță (8 chunks, laptop / PC slab)",
            PresetTier::Balanced => "Echilibrat (10 chunks, recomandat)",
            PresetTier::HighEnd => "Calitate & FPS (12 chunks, PC performant)",
        }
    }

    pub fn render_distance(&self) -> u32 {
        match self {
            PresetTier::UltraLow => 4,
            PresetTier::LowEnd => 8,
            PresetTier::Balanced => 10,
            PresetTier::HighEnd => 12,
        }
    }

    pub fn simulation_distance(&self) -> u32 {
        match self {
            PresetTier::UltraLow => 4,
            PresetTier::LowEnd => 6,
            PresetTier::Balanced => 8,
            PresetTier::HighEnd => 10,
        }
    }

    pub fn entity_distance_scaling(&self) -> &'static str {
        match self {
            PresetTier::UltraLow => "0.5",
            PresetTier::LowEnd => "0.75",
            PresetTier::Balanced => "1.0",
            PresetTier::HighEnd => "1.25",
        }
    }
}

/// Detects ultra-weak integrated GPUs (such as Intel Bay Trail / Braswell / Cherry Trail
/// or legacy Intel HD Graphics without a numeric model suffix) when no discrete GPU is present.
pub fn is_ultra_weak_igpu(sys: &SystemInfo) -> bool {
    let primary = sys.gpus.first();
    let has_discrete = sys
        .gpus
        .iter()
        .any(|g| !g.is_integrated && g.vendor != GpuVendor::Unknown);
    if has_discrete {
        return false;
    }

    let gpu_lower = primary
        .map(|g| g.name.as_str())
        .unwrap_or(&sys.gpu_model)
        .trim()
        .to_ascii_lowercase();
    let cpu_lower = sys.cpu_model.trim().to_ascii_lowercase();

    // Known Bay Trail / Sandy Bridge ultra-weak Intel PCI device IDs
    if let Some(dev_id) = primary.and_then(|g| g.pci_device_id.as_deref()) {
        let up = dev_id.to_ascii_uppercase();
        if matches!(
            up.as_str(),
            "0F30" | "0F31" | "0F32" | "0F33" | "0102" | "0106" | "0112" | "0116" | "0122" | "0126"
        ) {
            return true;
        }
    }

    // Legacy Intel HD Graphics with no model number (Bay Trail, Celeron/Pentium N-series, Atom)
    let is_plain_intel_hd = matches!(
        gpu_lower.as_str(),
        "intel(r) hd graphics"
            | "intel hd graphics"
            | "intel(r) hd graphics family"
            | "intel hd graphics family"
    );
    if is_plain_intel_hd {
        return true;
    }

    let is_intel_gpu = primary
        .map(|g| g.vendor == GpuVendor::Intel)
        .unwrap_or(sys.gpu_vendor == GpuVendor::Intel);
    if is_intel_gpu {
        const BAY_TRAIL_MARKERS: &[&str] = &[
            "n280", "n281", "n283", "n284", "n292", "n293", "n294", "n305", "n306", "n315",
            "n316", "n351", "n352", "n353", "n354", "n370", "n371", "j180", "j190", "j285",
            "j290", "z373", "z374", "z377", "z379", "x5-z8",
        ];
        if (cpu_lower.contains("celeron")
            || cpu_lower.contains("pentium")
            || cpu_lower.contains("atom"))
            && BAY_TRAIL_MARKERS.iter().any(|m| cpu_lower.contains(m))
        {
            return true;
        }
    }

    false
}

/// Detects 4 GB class mobile/entry discrete GPUs (such as GTX 1650 / 1650 Ti / RTX 2050 /
/// RTX 3050 4 GB) that perform best on Balanced (TIER_MEDIUM / "mediu") instead of HighEnd.
pub fn is_4gb_mobile_dgpu(sys: &SystemInfo) -> bool {
    let primary = sys.gpus.first();
    let gpu_name = primary
        .map(|g| g.name.as_str())
        .unwrap_or(&sys.gpu_model)
        .trim()
        .to_ascii_lowercase();
    let vram_mb = primary.map(|g| g.vram_mb).unwrap_or(sys.gpu_vram_mb);
    let is_discrete = primary
        .map(|g| !g.is_integrated && g.vendor != GpuVendor::Unknown)
        .unwrap_or(sys.gpu_vendor != GpuVendor::Unknown && !is_ultra_weak_igpu(sys));

    if !is_discrete {
        return false;
    }

    const MARKERS_4GB: &[&str] = &[
        "gtx 1650",
        "gtx 1050",
        "gtx 1630",
        "rtx 2050",
        "mx1",
        "mx2",
        "mx3",
        "mx4",
        "mx5",
        "rx 5500m",
        "rx 5300m",
        "rx 550",
        "rx 560",
    ];
    if MARKERS_4GB.iter().any(|m| gpu_name.contains(m)) {
        return true;
    }
    if gpu_name.contains("rtx 3050") && (sys.is_laptop || (vram_mb > 0 && vram_mb <= 4_608)) {
        return true;
    }
    vram_mb > 0 && vram_mb <= 4_608
}

/// Automatically selects the best graphics preset tier for the detected hardware.
pub fn recommended_preset_for_system(sys: &SystemInfo) -> PresetTier {
    if sys.total_ram_mb <= 4_608 || is_ultra_weak_igpu(sys) {
        PresetTier::UltraLow
    } else if sys.total_ram_mb <= 8_192 {
        PresetTier::LowEnd
    } else if sys.total_ram_mb <= 16_384 || is_4gb_mobile_dgpu(sys) {
        PresetTier::Balanced
    } else {
        PresetTier::HighEnd
    }
}

/// Checks supported Windows display modes to pick `1024x576` for Ultra-Low fullscreen,
/// falling back safely to `1280x720` or native resolution (`""`) if unsupported.
#[cfg(windows)]
pub fn detect_ultralow_fullscreen_resolution() -> String {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW};

    let mut has_1024x576 = false;
    let mut has_1280x720 = false;
    let mut mode_num: u32 = 0;

    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        while EnumDisplaySettingsW(std::ptr::null(), mode_num, &mut dm) != 0 {
            if dm.dmPelsWidth == 1024 && dm.dmPelsHeight == 576 {
                has_1024x576 = true;
                break;
            }
            if dm.dmPelsWidth == 1280 && dm.dmPelsHeight == 720 {
                has_1280x720 = true;
            }
            mode_num = mode_num.saturating_add(1);
            if mode_num > 4096 {
                break;
            }
        }
    }

    if has_1024x576 {
        "1024x576".into()
    } else if has_1280x720 {
        "1280x720".into()
    } else {
        String::new()
    }
}

#[cfg(not(windows))]
pub fn detect_ultralow_fullscreen_resolution() -> String {
    "1024x576".into()
}

/// Merges preset keys into existing `options.txt` content without deleting user keybinds,
/// mouse sensitivity, language, or resource packs.
pub fn merge_options_txt(existing: &str, tier: PresetTier) -> String {
    merge_options_txt_with_resolution(existing, tier, "1024x576")
}

pub fn merge_options_txt_with_resolution(
    existing: &str,
    tier: PresetTier,
    ultralow_fullscreen_res: &str,
) -> String {
    let mut updates: BTreeMap<&str, String> = BTreeMap::new();
    // Always pin data version 5023 (MC 26.3) so DataFixerUpper does not wake up on startup.
    updates.insert("version", "5023".into());
    updates.insert("tutorialStep", "none".into());
    updates.insert("renderDistance", tier.render_distance().to_string());
    updates.insert("simulationDistance", tier.simulation_distance().to_string());
    updates.insert(
        "entityDistanceScaling",
        tier.entity_distance_scaling().to_string(),
    );
    updates.insert("graphicsMode", "0".into());
    updates.insert("improvedTransparency", "false".into());
    updates.insert("enableVsync", "false".into());
    updates.insert("prioritizeChunkUpdates", "2".into());

    if tier == PresetTier::UltraLow {
        updates.insert("ao", "false".into());
        updates.insert("mipmapLevels", "0".into());
        updates.insert("textureFiltering", "0".into());
        updates.insert("maxAnisotropyBit", "0".into());
        updates.insert("improvedTransparency", "false".into());
        updates.insert("renderClouds", "\"false\"".into());
        updates.insert("particles", "2".into());
        updates.insert("biomeBlendRadius", "0".into());
        updates.insert("entityShadows", "false".into());
        updates.insert("menuBackgroundBlurriness", "0".into());
        updates.insert("glintStrength", "0.0".into());
        updates.insert("maxFps", "60".into());
        updates.insert("fullscreen", "true".into());
        if !ultralow_fullscreen_res.is_empty() {
            updates.insert(
                "fullscreenResolution",
                format!("\"{}\"", ultralow_fullscreen_res),
            );
        }
    } else {
        updates.insert(
            "ao",
            if tier == PresetTier::LowEnd {
                "false"
            } else {
                "true"
            }
            .into(),
        );
        updates.insert("glintStrength", "0.75".into());
        updates.insert(
            "particles",
            if tier == PresetTier::LowEnd { "1" } else { "0" }.into(),
        );
        updates.insert("renderClouds", "\"fast\"".into());
        updates.insert(
            "entityShadows",
            if tier == PresetTier::LowEnd {
                "false"
            } else {
                "true"
            }
            .into(),
        );
        updates.insert(
            "biomeBlendRadius",
            if tier == PresetTier::LowEnd { "1" } else { "2" }.into(),
        );
        updates.insert("mipmapLevels", "2".into());
        updates.insert("maxFps", "260".into());
        // If user switched upward from UltraLow's 1024x576 override, clear it back to native.
        if existing.contains("fullscreenResolution:\"1024x576\"") {
            updates.insert("fullscreenResolution", "\"\"".into());
        }
    }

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

/// Builds `config/sodium-options.json` using the exact Sodium 0.9.4+mc26.3 schema.
pub fn build_sodium_options_json(tier: PresetTier, logical_cores: usize) -> String {
    let chunk_builder_threads = if logical_cores <= 4 { 1 } else { 0 };
    let use_spherical_render_fog = matches!(tier, PresetTier::UltraLow | PresetTier::LowEnd);
    let quad_splitting_mode = match tier {
        PresetTier::UltraLow | PresetTier::LowEnd => "OFF",
        PresetTier::Balanced | PresetTier::HighEnd => "SAFE",
    };

    let json = serde_json::json!({
        "quality": {
            "hidden_fluid_culling": true,
            "improved_fluid_shaping": false,
            "use_closest_point_entity_sort": false,
            "pixel_filtering_mode": "NEAREST"
        },
        "performance": {
            "chunk_builder_threads": chunk_builder_threads,
            "chunk_build_defer_mode": "ALWAYS",
            "animate_only_visible_textures": true,
            "use_entity_culling": true,
            "use_fog_occlusion": true,
            "use_spherical_render_fog": use_spherical_render_fog,
            "use_block_face_culling": true,
            "use_no_error_g_l_context": true,
            "quad_splitting_mode": quad_splitting_mode
        },
        "advanced": {
            "enable_memory_tracing": false
        },
        "debug": {
            "terrain_sorting_enabled": true
        }
    });

    serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into())
}

/// Builds `config/sodium-extra-options.json` preserving custom CRP animations/particles
/// and fog while disabling costly vanilla animated sprites, ambient spores, moon/stars, and toasts.
pub fn build_sodium_extra_options_json() -> String {
    let json = serde_json::json!({
        "animation_settings": {
            "animation": true,
            "water": false,
            "lava": false,
            "fire": false,
            "portal": false,
            "block_animations": false,
            "sculk_sensor": false
        },
        "particle_settings": {
            "particles": true,
            "rain_splash": false,
            "block_break": false,
            "block_breaking": false,
            "other_map": {
                "minecraft:crimson_spore": false,
                "minecraft:warped_spore": false,
                "minecraft:white_ash": false,
                "minecraft:ash": false,
                "minecraft:spore_blossom_air": false,
                "minecraft:falling_spore_blossom": false
            }
        },
        "detail_settings": {
            "moon": false,
            "stars": false
        },
        "extra_settings": {
            "advancement_toast": false,
            "recipe_toast": false,
            "tutorial_toast": false,
            "prevent_shaders": false
        }
    });

    serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into())
}

/// Builds `config/moreculling.toml` (TOML format).
pub fn build_moreculling_toml(tier: PresetTier) -> String {
    let leaves_mode = match tier {
        PresetTier::UltraLow => "FAST",
        PresetTier::LowEnd | PresetTier::Balanced => "CHECK",
        PresetTier::HighEnd => "DEFAULT",
    };
    let item_frame_lod_range = match tier {
        PresetTier::UltraLow => 32,
        PresetTier::LowEnd => 48,
        PresetTier::Balanced | PresetTier::HighEnd => 96,
    };

    format!(
        "version = 1\n\
         useBlockStateCulling = true\n\
         useCustomItemFrameRenderer = true\n\
         itemFrameMapCulling = true\n\
         useItemFrameLOD = true\n\
         itemFrameLODRange = {item_frame_lod_range}\n\
         useItemFrame3FaceCulling = true\n\
         itemFrame3FaceCullingRange = 4.0\n\
         paintingCulling = true\n\
         leavesCullingMode = \"{leaves_mode}\"\n\
         includeMangroveRoots = true\n\
         endGatewayCulling = true\n\
         signTextCulling = true\n\
         rainCulling = true\n\
         useOnModdedBlocksByDefault = true\n"
    )
}

/// Builds `config/modernfix-mixins.properties` with safe memory/startup mixins only.
pub fn build_modernfix_properties() -> String {
    "mixin.perf.clear_mixin_classinfo=true\n\
     mixin.perf.compact_entity_models=true\n\
     mixin.perf.dynamic_languages=true\n"
        .to_string()
}

/// 3D internal world resolution mode for `crppackoptimizer` (`worldResolutionScale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorldResolutionMode {
    Auto,
    /// Percentage from 50 to 100 (typically in 5% increments).
    Manual(u8),
}

/// Complete 3D internal resolution configuration written to `config/crppackoptimizer.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldResolutionConfig {
    pub mode: WorldResolutionMode,
    pub target_fps: u32,
}

impl WorldResolutionConfig {
    pub fn default_for_tier(tier: PresetTier) -> Self {
        Self {
            mode: if tier == PresetTier::UltraLow {
                WorldResolutionMode::Auto
            } else {
                WorldResolutionMode::Manual(100)
            },
            target_fps: 30,
        }
    }

    pub fn normalized(self) -> Self {
        let mode = match self.mode {
            WorldResolutionMode::Auto => WorldResolutionMode::Auto,
            WorldResolutionMode::Manual(pct) => WorldResolutionMode::Manual(pct.clamp(50, 100)),
        };
        Self {
            mode,
            target_fps: self.target_fps.clamp(15, 120),
        }
    }
}

/// Formats `WorldResolutionMode` for `config/crppackoptimizer.json` (`"auto"` or `"0.50"`..`"1.00"`).
pub fn format_world_resolution_scale(mode: WorldResolutionMode) -> String {
    match mode {
        WorldResolutionMode::Auto => "auto".to_string(),
        WorldResolutionMode::Manual(pct) => {
            let clamped = pct.clamp(50, 100);
            format!("{:.2}", clamped as f32 / 100.0)
        }
    }
}

/// Parses a `worldResolutionScale` string value from `config/crppackoptimizer.json`.
pub fn parse_world_resolution_scale(raw: &str) -> WorldResolutionMode {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed == "auto" || trimmed == "dynamic" {
        return WorldResolutionMode::Auto;
    }
    if let Ok(mut parsed) = trimmed.parse::<f32>() {
        if parsed.is_finite() {
            if parsed > 1.0 && parsed <= 100.0 {
                parsed /= 100.0;
            }
            let pct = (parsed.clamp(0.50, 1.00) * 100.0).round() as u8;
            return WorldResolutionMode::Manual(pct.clamp(50, 100));
        }
    }
    WorldResolutionMode::Manual(100)
}

/// Parses `worldResolutionScale` and `worldResolutionTargetFps` from a `crppackoptimizer.json` payload.
pub fn parse_world_resolution_from_json(raw: &str) -> Option<WorldResolutionConfig> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let obj = parsed.as_object()?;
    let scale_val = obj.get("worldResolutionScale")?;

    let mode = if let Some(s) = scale_val.as_str() {
        parse_world_resolution_scale(s)
    } else {
        let n = scale_val.as_f64()?;
        parse_world_resolution_scale(&n.to_string())
    };

    let target_fps = obj
        .get("worldResolutionTargetFps")
        .and_then(|v| v.as_u64())
        .map(|v| (v as u32).clamp(15, 120))
        .unwrap_or(30);

    Some(WorldResolutionConfig { mode, target_fps }.normalized())
}

/// Reads the current 3D resolution settings from `<mc_dir>/config/crppackoptimizer.json`, if present.
pub fn read_world_resolution_from_mc_dir(mc_dir: &Path) -> Option<WorldResolutionConfig> {
    let path = mc_dir.join("config").join("crppackoptimizer.json");
    let raw = fs::read_to_string(path).ok()?;
    parse_world_resolution_from_json(&raw)
}

/// Builds `config/crppackoptimizer.json` tuned to host RAM, tier, logical core count,
/// and an optional custom 3D internal resolution override.
pub fn build_crppackoptimizer_json_with_resolution(
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
    world_res: Option<WorldResolutionConfig>,
) -> String {
    build_crppackoptimizer_json_with_options(tier, total_ram_mb, logical_cores, world_res, false)
}

/// Builds `config/crppackoptimizer.json` with an explicit `streamerMode` boolean.
pub fn build_crppackoptimizer_json_with_options(
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
    world_res: Option<WorldResolutionConfig>,
    streamer_mode: bool,
) -> String {
    let opt_mem_mib = if tier == PresetTier::UltraLow || total_ram_mb < 8_192 {
        64
    } else {
        128
    };
    let startup_worker_threads = if logical_cores <= 4 { 1 } else { 0 };
    let (world_resolution_scale, world_resolution_target_fps) = match world_res {
        Some(cfg) => {
            let norm = cfg.normalized();
            (format_world_resolution_scale(norm.mode), norm.target_fps)
        }
        None => {
            let scale = if tier == PresetTier::UltraLow {
                "auto".to_string()
            } else {
                "1.0".to_string()
            };
            (scale, 30)
        }
    };
    let hud_frame_cache_enabled = tier == PresetTier::UltraLow;

    let json = serde_json::json!({
        "configVersion": 15,
        "reloadOptimizerEnabled": true,
        "optimizationMemoryMiB": opt_mem_mib,
        "largeAtlasFixerEnabled": true,
        "loaderIndexEnabled": true,
        "loadingStatusOverlayEnabled": true,
        "loadingScreenFadeOutDisabled": true,
        "modelUvTransparencyClampEnabled": true,
        "fontPrepareProviderSelectionEnabled": true,
        "cpuMipPreparationEnabled": true,
        "atlasDecodeBatchingEnabled": true,
        "modelParseBatchingEnabled": true,
        "modelAdaptiveBatchingEnabled": true,
        "modelDuplicateParseCacheEnabled": true,
        "atlasRetryEnabled": true,
        "startupOptimizerEnabled": true,
        "startupStatusOverlayEnabled": true,
        "startupExecutorTuningEnabled": true,
        "startupWorkerThreads": startup_worker_threads,
        "startupThreadPriority": 4,
        "startupAsyncDataParsingEnabled": true,
        "startupAsyncFontAtlasEnabled": true,
        "startupAsyncClassScanEnabled": false,
        "worldResolutionScale": world_resolution_scale,
        "worldResolutionTargetFps": world_resolution_target_fps,
        "hudFrameCacheEnabled": hud_frame_cache_enabled,
        "hudFrameCacheInterval": 4,
        "renderPearlGl4OptimizationsEnabled": true,
        "streamerMode": streamer_mode
    });

    serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into())
}

pub fn read_existing_streamer_mode_for_mc_dir(mc_dir: &Path) -> bool {
    let config_dir = mc_dir.join("config");
    read_existing_streamer_mode(&config_dir.join("crpoptimizerengine.json"))
        || read_existing_streamer_mode(&config_dir.join("crpengine.json"))
        || read_existing_streamer_mode(&config_dir.join("crppackoptimizer.json"))
}

pub fn set_streamer_mode_for_mc_dir(mc_dir: &Path, enabled: bool) -> Result<(), String> {
    let config_dir = mc_dir.join("config");
    std::fs::create_dir_all(&config_dir).map_err(|e| e.to_string())?;
    let engine_path = config_dir.join("crpoptimizerengine.json");
    let mut obj = if engine_path.is_file() {
        std::fs::read_to_string(&engine_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    if !obj.contains_key("configVersion") {
        obj.insert("configVersion".into(), Value::from(1));
    }
    obj.insert("streamerMode".into(), Value::from(enabled));
    let body = serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
    std::fs::write(&engine_path, body).map_err(|e| e.to_string())?;
    Ok(())
}

fn read_existing_streamer_mode(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|val| val.get("streamerMode").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Builds `config/crppackoptimizer.json` tuned to host RAM, tier, and logical core count.
pub fn build_crppackoptimizer_json(
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
) -> String {
    build_crppackoptimizer_json_with_resolution(tier, total_ram_mb, logical_cores, None)
}

/// Writes `worldResolutionScale` and `worldResolutionTargetFps` directly into
/// `<mc_dir>/config/crppackoptimizer.json` with automatic backup, preserving other keys if present.
pub fn apply_world_resolution_config(
    mc_dir: &Path,
    cfg: WorldResolutionConfig,
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, PresetError> {
    let norm = cfg.normalized();
    let config_dir = mc_dir.join("config");
    fs::create_dir_all(&config_dir).map_err(|e| PresetError::Io(e.to_string()))?;

    let path = config_dir.join("crppackoptimizer.json");
    let scale_str = format_world_resolution_scale(norm.mode);

    let content = if path.exists() {
        match fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        {
            Some(mut root) if root.is_object() => {
                if let Some(obj) = root.as_object_mut() {
                    obj.insert(
                        "worldResolutionScale".into(),
                        Value::String(scale_str.clone()),
                    );
                    obj.insert(
                        "worldResolutionTargetFps".into(),
                        Value::from(norm.target_fps),
                    );
                }
                serde_json::to_string_pretty(&root)
                    .map_err(|e| PresetError::Io(e.to_string()))?
            }
            _ => build_crppackoptimizer_json_with_resolution(
                tier,
                total_ram_mb,
                logical_cores,
                Some(norm),
            ),
        }
    } else {
        build_crppackoptimizer_json_with_resolution(tier, total_ram_mb, logical_cores, Some(norm))
    };

    write_backed_up_config(
        &path,
        "mc_crppackoptimizer_json",
        "mc_crppack",
        &content,
        paths,
        backup_state,
    )?;

    match norm.mode {
        WorldResolutionMode::Auto => Ok(format!(
            "Rezoluția internă 3D a fost aplicată în config/crppackoptimizer.json: Auto (Dinamic, țintă {} FPS).",
            norm.target_fps
        )),
        WorldResolutionMode::Manual(pct) => Ok(format!(
            "Rezoluția internă 3D a fost aplicată în config/crppackoptimizer.json: {}% (scale {}).",
            pct, scale_str
        )),
    }
}

/// Builds `config/dynamic_fps.json`.
pub fn build_dynamic_fps_json() -> String {
    let json = serde_json::json!({
        "enabled": true,
        "download_natives": false,
        "idle": {
            "timeout": 180
        },
        "states": {
            "hovered": {
                "frame_rate_target": 15
            },
            "unfocused": {
                "frame_rate_target": 1,
                "graphics_state": "minimal"
            },
            "invisible": {
                "frame_rate_target": 0,
                "graphics_state": "minimal"
            },
            "abandoned": {
                "frame_rate_target": 5,
                "graphics_state": "minimal"
            }
        }
    });

    serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into())
}

/// Builds `config/lithium.properties` disabling server-only mixins on multiplayer clients.
/// All keys are verified against Lithium 0.26.6+mc26.3 (`lithium-mixin-config-default.properties`).
pub fn build_lithium_properties() -> String {
    "mixin.ai=false\n\
     mixin.gen=false\n\
     mixin.block.hopper=false\n\
     mixin.block.redstone_wire=false\n\
     mixin.world.chunk_ticking=false\n\
     mixin.collections.mob_spawning=false\n"
        .to_string()
}

/// Builds `config/scalablelux.properties`.
pub fn build_scalablelux_properties() -> String {
    "parallelism=1\n".to_string()
}

/// Builds `config/debugify.json` (written on non-UltraLow tiers).
pub fn build_debugify_json() -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "opt_out_updater": true
    }))
    .unwrap_or_else(|_| "{\"opt_out_updater\": true}".into())
}

/// Builds `config/badoptimizations.txt` with `enable_entity_renderer_caching` disabled
/// so BadOptimizations does not overwrite `EntityRenderDispatcher.getRenderer` in a way
/// that conflicts with `fastboot26` or `ClientAvatarEntity` rendering.
pub fn build_badoptimizations_txt() -> String {
    "enable_lightmap_caching: true\n\
     lightmap_time_change_needed_for_update: 80\n\
     enable_sky_color_caching: true\n\
     skycolor_time_change_needed_for_update: 3\n\
     enable_debug_renderer_disable_if_not_needed: true\n\
     enable_particle_manager_optimization: true\n\
     enable_toast_optimizations: true\n\
     enable_sky_angle_caching_in_worldrenderer: true\n\
     enable_entity_renderer_caching: false\n\
     enable_block_entity_renderer_caching: true\n\
     enable_entity_flag_caching: true\n\
     enable_remove_redundant_fov_calculations: true\n\
     enable_remove_tutorial_if_not_demo: true\n\
     show_f3_text: true\n\
     ignore_mod_incompatibilities: false\n\
     ignore_mod_cache_hooks: false\n\
     log_config: true\n\
     config_version: 6\n"
        .to_string()
}

/// Ensures `config/badoptimizations.txt` disables `enable_entity_renderer_caching`
/// when updating mods on an existing instance, without touching unrelated user settings.
pub fn ensure_badoptimizations_compat(mc_dir: &Path) {
    let config_dir = mc_dir.join("config");
    if fs::create_dir_all(&config_dir).is_err() {
        return;
    }
    let path = config_dir.join("badoptimizations.txt");
    match fs::read_to_string(&path) {
        Ok(existing) => {
            if existing.contains("enable_entity_renderer_caching: true") {
                let updated = existing.replace(
                    "enable_entity_renderer_caching: true",
                    "enable_entity_renderer_caching: false",
                );
                let _ = fs::write(&path, updated);
            }
        }
        Err(_) => {
            let _ = fs::write(&path, build_badoptimizations_txt());
        }
    }
}

/// Sets `keepLauncherOpen: false` in the Official Minecraft Launcher `launcher_settings.json`
/// so the 250-350 MB Chromium/CEF launcher closes cleanly while Minecraft runs.
pub fn apply_launcher_settings_cef_fix(
    mc_dir: &Path,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<bool, PresetError> {
    let settings_path = mc_dir.join("launcher_settings.json");
    let has_official_profiles = mc_dir.join("launcher_profiles.json").exists();
    if !settings_path.exists() && !has_official_profiles {
        return Ok(false);
    }

    let settings_bak = paths.backup_file_slot("mc_launcher_settings", &settings_path);
    backup_state
        .backup_file_once("mc_launcher_settings_json", &settings_path, &settings_bak)
        .map_err(|e| PresetError::Io(e.to_string()))?;

    let mut root: Value = if settings_path.exists() {
        fs::read_to_string(&settings_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .filter(|v: &Value| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };

    if let Some(obj) = root.as_object_mut() {
        obj.insert("keepLauncherOpen".into(), Value::Bool(false));
    }

    let formatted =
        serde_json::to_string_pretty(&root).map_err(|e| PresetError::Io(e.to_string()))?;
    fs::write(&settings_path, formatted).map_err(|e| PresetError::Io(e.to_string()))?;
    Ok(true)
}

fn write_backed_up_config(
    path: &Path,
    backup_key: &str,
    backup_tag: &str,
    content: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<(), PresetError> {
    let bak = paths.backup_file_slot(backup_tag, path);
    backup_state
        .backup_file_once(backup_key, path, &bak)
        .map_err(|e| PresetError::Io(e.to_string()))?;
    fs::write(path, content).map_err(|e| PresetError::Io(e.to_string()))?;
    Ok(())
}

pub fn apply_minecraft_presets_for_system(
    mc_dir: &Path,
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, PresetError> {
    apply_minecraft_presets_for_system_with_resolution(
        mc_dir,
        tier,
        total_ram_mb,
        logical_cores,
        None,
        paths,
        backup_state,
    )
}

pub fn apply_minecraft_presets_for_system_with_resolution(
    mc_dir: &Path,
    tier: PresetTier,
    total_ram_mb: u64,
    logical_cores: usize,
    world_res: Option<WorldResolutionConfig>,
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
    let res = detect_ultralow_fullscreen_resolution();
    let merged = merge_options_txt_with_resolution(&existing_options, tier, &res);
    fs::write(&options_path, merged).map_err(|e| PresetError::Io(e.to_string()))?;

    let _ = apply_launcher_settings_cef_fix(mc_dir, paths, backup_state)?;

    let config_dir = mc_dir.join("config");
    fs::create_dir_all(&config_dir).map_err(|e| PresetError::Io(e.to_string()))?;

    write_backed_up_config(
        &config_dir.join("sodium-options.json"),
        "mc_sodium_options",
        "mc_sodium",
        &build_sodium_options_json(tier, logical_cores),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("sodium-extra-options.json"),
        "mc_sodium_extra_options",
        "mc_sodium_extra",
        &build_sodium_extra_options_json(),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("moreculling.toml"),
        "mc_moreculling_toml",
        "mc_moreculling",
        &build_moreculling_toml(tier),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("modernfix-mixins.properties"),
        "mc_modernfix_props",
        "mc_modernfix",
        &build_modernfix_properties(),
        paths,
        backup_state,
    )?;
    let crp_engine_path = config_dir.join("crpoptimizerengine.json");
    let legacy_engine_path = config_dir.join("crpengine.json");
    let crp_config_path = config_dir.join("crppackoptimizer.json");
    let existing_streamer_mode = read_existing_streamer_mode(&crp_engine_path)
        || read_existing_streamer_mode(&legacy_engine_path)
        || read_existing_streamer_mode(&crp_config_path);
    let engine_workers = if tier == PresetTier::UltraLow || total_ram_mb <= 4_608 {
        1
    } else if logical_cores <= 4 || total_ram_mb <= 6_144 {
        2
    } else {
        4.min((logical_cores / 2).max(2))
    };
    let crp_engine_json = serde_json::to_string_pretty(&serde_json::json!({
        "configVersion": 1,
        "mobileLowRamMode": false,
        "maxAtlasSize": 0,
        "workerThreads": engine_workers,
        "rendererBackend": "auto",
        "shaderCompileBudgetMs": 8,
        "keepaliveIntervalMs": 1500,
        "streamerMode": existing_streamer_mode,
        "attestationEnabled": true,
        "displayCullDistance": if tier == PresetTier::UltraLow { 48 } else { 80 },
        "entityAnimLodDistance": if tier == PresetTier::UltraLow { 24 } else { 36 },
        "sliceCacheMaxMb": if tier == PresetTier::UltraLow { 256 } else { 512 }
    }))
    .unwrap_or_else(|_| "{}".into());
    write_backed_up_config(
        &crp_engine_path,
        "mc_crpoptimizerengine_json",
        "mc_crpoptimizerengine",
        &crp_engine_json,
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &crp_config_path,
        "mc_crppackoptimizer_json",
        "mc_crppack",
        &build_crppackoptimizer_json_with_options(
            tier,
            total_ram_mb,
            logical_cores,
            world_res,
            existing_streamer_mode,
        ),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("dynamic_fps.json"),
        "mc_dynamic_fps_json",
        "mc_dynamic_fps",
        &build_dynamic_fps_json(),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("lithium.properties"),
        "mc_lithium_props",
        "mc_lithium",
        &build_lithium_properties(),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("scalablelux.properties"),
        "mc_scalablelux_props",
        "mc_scalablelux",
        &build_scalablelux_properties(),
        paths,
        backup_state,
    )?;
    write_backed_up_config(
        &config_dir.join("badoptimizations.txt"),
        "mc_badoptimizations_txt",
        "mc_bo",
        &build_badoptimizations_txt(),
        paths,
        backup_state,
    )?;

    if tier != PresetTier::UltraLow {
        write_backed_up_config(
            &config_dir.join("debugify.json"),
            "mc_debugify_json",
            "mc_debugify",
            &build_debugify_json(),
            paths,
            backup_state,
        )?;
    }

    Ok(format!(
        "Presetul '{}' ({} chunks) și configurările modurilor (Sodium, Sodium Extra, More Culling, ModernFix, CRP Pack Optimizer, Dynamic FPS, Lithium, ScalableLux) au fost aplicate cu backup automat.",
        tier.label_ro(),
        tier.render_distance()
    ))
}

pub fn apply_minecraft_presets(
    mc_dir: &Path,
    tier: PresetTier,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, PresetError> {
    let (default_ram, default_cores) = match tier {
        PresetTier::UltraLow => (4_096, 4),
        PresetTier::LowEnd => (8_192, 4),
        PresetTier::Balanced => (16_384, 8),
        PresetTier::HighEnd => (32_768, 12),
    };
    apply_minecraft_presets_for_system(mc_dir, tier, default_ram, default_cores, paths, backup_state)
}

const PRESET_BACKUP_KEYS: &[&str] = &[
    "mc_options_txt",
    "mc_launcher_settings_json",
    "mc_sodium_options",
    "mc_sodium_extra_options",
    "mc_moreculling_toml",
    "mc_modernfix_props",
    "mc_crpoptimizerengine_json",
    "mc_crpengine_json",
    "mc_crppackoptimizer_json",
    "mc_dynamic_fps_json",
    "mc_lithium_props",
    "mc_scalablelux_props",
    "mc_badoptimizations_txt",
    "mc_debugify_json",
];

pub fn restore_minecraft_presets(backup_state: &mut BackupState) -> Result<String, PresetError> {
    let mut restored_any = false;
    for key in PRESET_BACKUP_KEYS {
        if backup_state
            .restore_file(key)
            .map_err(|e| PresetError::Io(e.to_string()))?
        {
            restored_any = true;
        }
    }
    if restored_any {
        Ok("Fișierele options.txt, launcher_settings.json și configurările modurilor au fost restaurate la versiunea originală.".into())
    } else {
        Ok("Nu există backup-uri de preseturi Minecraft de restaurat.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{GpuAdapter, HybridCpuLayout};
    use tempfile::tempdir;

    fn mock_sys_for_preset(ram_mb: u64, cpu: &str, gpu: &str, dev_id: Option<&str>, is_igpu: bool) -> SystemInfo {
        let vendor = GpuVendor::from_model_name(gpu);
        SystemInfo {
            os_name: "Windows 10".into(),
            os_build: "19045".into(),
            cpu_model: cpu.into(),
            logical_cores: 4,
            physical_cores: 4,
            hybrid_cpu: HybridCpuLayout::from_cpu_sets(&[(0, 0), (1, 0), (2, 0), (3, 0)]),
            total_ram_mb: ram_mb,
            available_ram_mb: ram_mb / 2,
            gpu_model: gpu.into(),
            gpu_vendor: vendor,
            gpu_vram_mb: 512,
            gpu_driver_version: String::new(),
            gpus: vec![GpuAdapter {
                name: gpu.into(),
                vendor,
                vram_mb: 512,
                driver_version: String::new(),
                driver_date: String::new(),
                pci_vendor_id: Some("8086".into()),
                pci_device_id: dev_id.map(str::to_string),
                is_integrated: is_igpu,
            }],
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
    fn presets_render_distances_match_tiers() {
        assert_eq!(PresetTier::UltraLow.render_distance(), 4);
        assert_eq!(PresetTier::UltraLow.simulation_distance(), 4);
        for tier in [PresetTier::LowEnd, PresetTier::Balanced, PresetTier::HighEnd] {
            assert!(tier.render_distance() >= 8);
            assert!(tier.render_distance() <= 12);
        }
    }

    #[test]
    fn auto_selects_ultralow_on_4gb_or_bay_trail_igpu() {
        let ram4 = mock_sys_for_preset(4096, "Intel Core i3-8130U", "Intel(R) UHD Graphics 620", Some("5917"), true);
        assert_eq!(recommended_preset_for_system(&ram4), PresetTier::UltraLow);

        let bay_trail = mock_sys_for_preset(8192, "Intel(R) Pentium(R) CPU N3540", "Intel(R) HD Graphics", Some("0F31"), true);
        assert_eq!(recommended_preset_for_system(&bay_trail), PresetTier::UltraLow);

        let mid = mock_sys_for_preset(16384, "Intel Core i5-12450HX", "NVIDIA GeForce RTX 3050", Some("25A2"), false);
        assert_eq!(recommended_preset_for_system(&mid), PresetTier::Balanced);

        // GTX 1650 + Ryzen 5 5600H laptop with 32 GB RAM must still cap at Balanced (TIER_MEDIUM / mediu).
        let mut gtx1650_laptop = mock_sys_for_preset(32768, "AMD Ryzen 5 5600H", "NVIDIA GeForce GTX 1650", Some("1F99"), false);
        gtx1650_laptop.is_laptop = true;
        gtx1650_laptop.gpu_vram_mb = 4096;
        gtx1650_laptop.gpus[0].vram_mb = 4096;
        assert!(is_4gb_mobile_dgpu(&gtx1650_laptop));
        assert_eq!(recommended_preset_for_system(&gtx1650_laptop), PresetTier::Balanced);
        assert_eq!(PresetTier::Balanced.entity_distance_scaling(), "1.0");
        assert!(build_moreculling_toml(PresetTier::Balanced).contains("leavesCullingMode = \"CHECK\""));
        let balanced_opts = merge_options_txt("lang:ro_ro\n", PresetTier::Balanced);
        assert!(balanced_opts.contains("improvedTransparency:false\n"));
        assert!(balanced_opts.contains("entityDistanceScaling:1.0\n"));

        // RTX 4070 desktop with 32 GB RAM stays on HighEnd.
        let mut high_desktop = mock_sys_for_preset(32768, "AMD Ryzen 7 7800X3D", "NVIDIA GeForce RTX 4070", Some("2786"), false);
        high_desktop.gpu_vram_mb = 12288;
        high_desktop.gpus[0].vram_mb = 12288;
        assert!(!is_4gb_mobile_dgpu(&high_desktop));
        assert_eq!(recommended_preset_for_system(&high_desktop), PresetTier::HighEnd);
    }

    #[test]
    fn merge_options_txt_preserves_user_keybinds_and_writes_version_5023() {
        let original = "lang:ro_ro\nkey_key.jump:key.keyboard.space\nrenderDistance:20\n";
        let merged = merge_options_txt(original, PresetTier::Balanced);
        assert!(merged.contains("version:5023\n"));
        assert!(merged.contains("tutorialStep:none\n"));
        assert!(merged.contains("lang:ro_ro\n"));
        assert!(merged.contains("key_key.jump:key.keyboard.space\n"));
        assert!(merged.contains("renderDistance:10\n"));
        assert!(!merged.contains("renderDistance:20"));

        let ultra = merge_options_txt(original, PresetTier::UltraLow);
        assert!(ultra.contains("version:5023\n"));
        assert!(ultra.contains("renderDistance:4\n"));
        assert!(ultra.contains("simulationDistance:4\n"));
        assert!(ultra.contains("ao:false\n"));
        assert!(ultra.contains("mipmapLevels:0\n"));
        assert!(ultra.contains("textureFiltering:0\n"));
        assert!(ultra.contains("maxAnisotropyBit:0\n"));
        assert!(ultra.contains("improvedTransparency:false\n"));
        assert!(ultra.contains("renderClouds:\"false\"\n"));
        assert!(ultra.contains("particles:2\n"));
        assert!(ultra.contains("biomeBlendRadius:0\n"));
        assert!(ultra.contains("entityDistanceScaling:0.5\n"));
        assert!(ultra.contains("entityShadows:false\n"));
        assert!(ultra.contains("menuBackgroundBlurriness:0\n"));
        assert!(ultra.contains("glintStrength:0.0\n"));
        assert!(ultra.contains("maxFps:60\n"));
        assert!(ultra.contains("fullscreen:true\n"));
        assert!(ultra.contains("fullscreenResolution:\"1024x576\"\n"));
    }

    #[test]
    fn sodium_options_uses_verified_0_9_4_schema_without_dead_keys() {
        let raw = build_sodium_options_json(PresetTier::UltraLow, 4);
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["quality"]["hidden_fluid_culling"], true);
        assert_eq!(parsed["quality"]["improved_fluid_shaping"], false);
        assert_eq!(parsed["quality"]["use_closest_point_entity_sort"], false);
        assert_eq!(parsed["quality"]["pixel_filtering_mode"], "NEAREST");
        assert_eq!(parsed["performance"]["chunk_builder_threads"], 1);
        assert_eq!(parsed["performance"]["chunk_build_defer_mode"], "ALWAYS");
        assert_eq!(parsed["performance"]["use_spherical_render_fog"], true);
        assert_eq!(parsed["performance"]["quad_splitting_mode"], "OFF");
        assert_eq!(parsed["advanced"]["enable_memory_tracing"], false);
        assert_eq!(parsed["debug"]["terrain_sorting_enabled"], true);
        // Ensure dead Sodium 0.6 keys are gone
        assert!(parsed["quality"]["cloud_quality"].is_null());
        assert!(parsed["performance"]["always_defer_chunk_updates_v2"].is_null());

        let high: Value =
            serde_json::from_str(&build_sodium_options_json(PresetTier::HighEnd, 12)).unwrap();
        assert_eq!(high["performance"]["chunk_builder_threads"], 0);
        assert_eq!(high["performance"]["use_spherical_render_fog"], false);
        assert_eq!(high["performance"]["quad_splitting_mode"], "SAFE");
    }

    #[test]
    fn mod_configs_contain_expected_keys_and_safe_modernfix() {
        let mfix = build_modernfix_properties();
        assert!(mfix.contains("mixin.perf.clear_mixin_classinfo=true"));
        assert!(mfix.contains("mixin.perf.compact_entity_models=true"));
        assert!(mfix.contains("mixin.perf.dynamic_languages=true"));
        assert!(!mfix.contains("deduplicate_location"));
        assert!(!mfix.contains("dynamic_entity_renderers"));

        let mc_ultra = build_moreculling_toml(PresetTier::UltraLow);
        assert!(mc_ultra.contains("leavesCullingMode = \"FAST\""));
        assert!(mc_ultra.contains("itemFrameLODRange = 32"));
        assert!(mc_ultra.contains("signTextCulling = true"));
        assert!(mc_ultra.contains("rainCulling = true"));

        let crp_ultra: Value =
            serde_json::from_str(&build_crppackoptimizer_json(PresetTier::UltraLow, 4096, 4))
                .unwrap();
        assert_eq!(crp_ultra["configVersion"], 15);
        assert_eq!(crp_ultra["optimizationMemoryMiB"], 64);
        assert_eq!(crp_ultra["startupWorkerThreads"], 1);
        assert_eq!(crp_ultra["startupAsyncClassScanEnabled"], false);
        assert_eq!(crp_ultra["worldResolutionScale"], "auto");
        assert_eq!(crp_ultra["worldResolutionTargetFps"], 30);
        assert_eq!(crp_ultra["hudFrameCacheEnabled"], true);
        assert_eq!(crp_ultra["hudFrameCacheInterval"], 4);
        assert_eq!(crp_ultra["renderPearlGl4OptimizationsEnabled"], true);
        assert_eq!(crp_ultra["streamerMode"], false);

        let crp_low: Value =
            serde_json::from_str(&build_crppackoptimizer_json(PresetTier::LowEnd, 8192, 4))
                .unwrap();
        assert_eq!(crp_low["worldResolutionScale"], "1.0");
        assert_eq!(crp_low["hudFrameCacheEnabled"], false);
        assert_eq!(crp_low["renderPearlGl4OptimizationsEnabled"], true);

        let crp_high: Value =
            serde_json::from_str(&build_crppackoptimizer_json(PresetTier::Balanced, 16384, 8))
                .unwrap();
        assert_eq!(crp_high["optimizationMemoryMiB"], 128);
        assert_eq!(crp_high["startupWorkerThreads"], 0);
        assert_eq!(crp_high["worldResolutionScale"], "1.0");
        assert_eq!(crp_high["hudFrameCacheEnabled"], false);
        assert_eq!(crp_high["renderPearlGl4OptimizationsEnabled"], true);

        let dfps: Value = serde_json::from_str(&build_dynamic_fps_json()).unwrap();
        assert_eq!(dfps["download_natives"], false);
        assert_eq!(dfps["idle"]["timeout"], 180);
        assert_eq!(dfps["states"]["hovered"]["frame_rate_target"], 15);
        assert_eq!(dfps["states"]["unfocused"]["frame_rate_target"], 1);
        assert_eq!(dfps["states"]["invisible"]["frame_rate_target"], 0);
        assert_eq!(dfps["states"]["abandoned"]["frame_rate_target"], 5);

        let se: Value = serde_json::from_str(&build_sodium_extra_options_json()).unwrap();
        assert_eq!(se["animation_settings"]["animation"], true);
        assert_eq!(se["animation_settings"]["water"], false);
        assert_eq!(se["particle_settings"]["particles"], true);
        assert_eq!(se["particle_settings"]["rain_splash"], false);
        assert_eq!(se["extra_settings"]["prevent_shaders"], false);

        let lith = build_lithium_properties();
        assert!(lith.contains("mixin.ai=false"));
        assert!(lith.contains("mixin.collections.mob_spawning=false"));
        assert!(!lith.contains("mixin.world.mob_spawning"));
    }

    #[test]
    fn apply_and_restore_presets_roundtrip() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        fs::create_dir_all(&mc_dir).unwrap();
        fs::write(mc_dir.join("options.txt"), "lang:ro_ro\nrenderDistance:16\n").unwrap();
        fs::write(
            mc_dir.join("launcher_settings.json"),
            r#"{"keepLauncherOpen":true,"locale":"ro-ro"}"#,
        )
        .unwrap();

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();

        apply_minecraft_presets_for_system(&mc_dir, PresetTier::LowEnd, 8192, 4, &paths, &mut state)
            .unwrap();
        let after = fs::read_to_string(mc_dir.join("options.txt")).unwrap();
        assert!(after.contains("renderDistance:8"));
        assert!(after.contains("version:5023"));
        let ls: Value =
            serde_json::from_str(&fs::read_to_string(mc_dir.join("launcher_settings.json")).unwrap())
                .unwrap();
        assert_eq!(ls["keepLauncherOpen"], false);
        assert_eq!(ls["locale"], "ro-ro");

        for rel in [
            "config/sodium-options.json",
            "config/sodium-extra-options.json",
            "config/moreculling.toml",
            "config/modernfix-mixins.properties",
            "config/crppackoptimizer.json",
            "config/dynamic_fps.json",
            "config/lithium.properties",
            "config/scalablelux.properties",
            "config/debugify.json",
        ] {
            assert!(mc_dir.join(rel).exists(), "Missing {}", rel);
        }

        restore_minecraft_presets(&mut state).unwrap();
        let restored = fs::read_to_string(mc_dir.join("options.txt")).unwrap();
        assert_eq!(restored, "lang:ro_ro\nrenderDistance:16\n");
        let ls_restored: Value =
            serde_json::from_str(&fs::read_to_string(mc_dir.join("launcher_settings.json")).unwrap())
                .unwrap();
        assert_eq!(ls_restored["keepLauncherOpen"], true);
        assert!(!mc_dir.join("config/sodium-options.json").exists());
        assert!(!mc_dir.join("config/moreculling.toml").exists());
        assert!(!mc_dir.join("config/debugify.json").exists());
    }

    #[test]
    fn format_and_parse_world_resolution_scale_values() {
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Auto), "auto");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(50)), "0.50");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(65)), "0.65");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(75)), "0.75");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(85)), "0.85");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(100)), "1.00");
        // Clamping out-of-range values
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(10)), "0.50");
        assert_eq!(format_world_resolution_scale(WorldResolutionMode::Manual(150)), "1.00");

        assert_eq!(parse_world_resolution_scale("auto"), WorldResolutionMode::Auto);
        assert_eq!(parse_world_resolution_scale(" DYNAMIC "), WorldResolutionMode::Auto);
        assert_eq!(parse_world_resolution_scale("0.50"), WorldResolutionMode::Manual(50));
        assert_eq!(parse_world_resolution_scale("0.65"), WorldResolutionMode::Manual(65));
        assert_eq!(parse_world_resolution_scale("0.75"), WorldResolutionMode::Manual(75));
        assert_eq!(parse_world_resolution_scale("1.0"), WorldResolutionMode::Manual(100));
        assert_eq!(parse_world_resolution_scale("1.00"), WorldResolutionMode::Manual(100));
        assert_eq!(parse_world_resolution_scale("75"), WorldResolutionMode::Manual(75));
        assert_eq!(parse_world_resolution_scale("invalid"), WorldResolutionMode::Manual(100));
    }

    #[test]
    fn world_resolution_json_roundtrip_and_in_place_update() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();

        // Write initial config with custom extra key to verify in-place preservation
        let cfg_dir = mc_dir.join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("crppackoptimizer.json"),
            r#"{"configVersion":15,"worldResolutionScale":"0.85","worldResolutionTargetFps":45,"customFlag":true}"#,
        )
        .unwrap();

        let read_initial = read_world_resolution_from_mc_dir(&mc_dir).unwrap();
        assert_eq!(read_initial.mode, WorldResolutionMode::Manual(85));
        assert_eq!(read_initial.target_fps, 45);

        let next = WorldResolutionConfig {
            mode: WorldResolutionMode::Auto,
            target_fps: 60,
        };
        apply_world_resolution_config(&mc_dir, next, PresetTier::Balanced, 16384, 8, &paths, &mut state)
            .unwrap();

        let read_after = read_world_resolution_from_mc_dir(&mc_dir).unwrap();
        assert_eq!(read_after.mode, WorldResolutionMode::Auto);
        assert_eq!(read_after.target_fps, 60);

        let raw: Value = serde_json::from_str(
            &fs::read_to_string(cfg_dir.join("crppackoptimizer.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["worldResolutionScale"], "auto");
        assert_eq!(raw["worldResolutionTargetFps"], 60);
        assert_eq!(raw["customFlag"], true);

        // Apply manual 65% and verify parse back
        let manual = WorldResolutionConfig {
            mode: WorldResolutionMode::Manual(65),
            target_fps: 30,
        };
        apply_world_resolution_config(&mc_dir, manual, PresetTier::Balanced, 16384, 8, &paths, &mut state)
            .unwrap();
        let read_manual = read_world_resolution_from_mc_dir(&mc_dir).unwrap();
        assert_eq!(read_manual.mode, WorldResolutionMode::Manual(65));
        assert_eq!(read_manual.target_fps, 30);
    }

    #[test]
    fn apply_presets_preserves_existing_streamer_mode_flag() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        let cfg_dir = mc_dir.join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("crppackoptimizer.json"),
            r#"{"configVersion":15,"streamerMode":true}"#,
        )
        .unwrap();

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();

        apply_minecraft_presets_for_system(&mc_dir, PresetTier::Balanced, 16384, 8, &paths, &mut state)
            .unwrap();
        let written: Value = serde_json::from_str(
            &fs::read_to_string(cfg_dir.join("crppackoptimizer.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(written["streamerMode"], true);

        // Fresh directory without an existing crppackoptimizer.json defaults to false.
        let fresh_dir = tempdir().unwrap();
        let fresh_mc = fresh_dir.path().join(".minecraft");
        let fresh_paths = AppPaths::from_root(fresh_dir.path().join("app"));
        fresh_paths.ensure_dirs().unwrap();
        let mut fresh_state = BackupState::default();
        apply_minecraft_presets_for_system(
            &fresh_mc,
            PresetTier::Balanced,
            16384,
            8,
            &fresh_paths,
            &mut fresh_state,
        )
        .unwrap();
        let fresh_written: Value = serde_json::from_str(
            &fs::read_to_string(fresh_mc.join("config/crppackoptimizer.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(fresh_written["streamerMode"], false);
    }

    #[test]
    fn badoptimizations_config_disables_entity_renderer_caching() {
        let cfg = build_badoptimizations_txt();
        assert!(cfg.contains("enable_entity_renderer_caching: false"));
        assert!(cfg.contains("config_version: 6"));
    }

    #[test]
    fn ensure_badoptimizations_compat_creates_and_patches_existing() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config").join("badoptimizations.txt");

        ensure_badoptimizations_compat(dir.path());
        let created = fs::read_to_string(&cfg_path).unwrap();
        assert!(created.contains("enable_entity_renderer_caching: false"));

        fs::write(
            &cfg_path,
            "show_f3_text: false\nenable_entity_renderer_caching: true\nconfig_version: 6\n",
        )
        .unwrap();
        ensure_badoptimizations_compat(dir.path());
        let patched = fs::read_to_string(&cfg_path).unwrap();
        assert!(patched.contains("show_f3_text: false"));
        assert!(patched.contains("enable_entity_renderer_caching: false"));
        assert!(!patched.contains("enable_entity_renderer_caching: true"));
    }
}
