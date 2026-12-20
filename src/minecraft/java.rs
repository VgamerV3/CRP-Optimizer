use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::backup::{BackupState, RegHive, RegValueData};
use crate::minecraft::launchers::LauncherKind;
use crate::paths::AppPaths;
use crate::security::{
    build_strict_client, is_allowed_https_url, verify_sha256_bytes, DOWNLOAD_ALLOWED_HOSTS,
};
use crate::tweaks::ops::apply_registry_value;

#[derive(Debug, Error)]
pub enum JavaError {
    #[error("Nu s-a putut contacta API-ul Adoptium pentru descarcarea Java 25.")]
    Network,
    #[error("Nu a fost gasit un pachet Temurin Java 25 compatibil Windows x64.")]
    NotFound,
    #[error("Verificarea SHA-256 pentru arhiva Temurin Java 25 a esuat.")]
    ChecksumFailed,
    #[error("Eroare la extragerea sau configurarea Java 25: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GcMode {
    G1Gc,
    GenerationalZgc,
}

impl GcMode {
    pub fn label_ro(&self) -> &'static str {
        match self {
            GcMode::G1Gc => "G1GC (Recomandat universal, stabil pe 4-32 GB RAM)",
            GcMode::GenerationalZgc => "Generational ZGC Java 25 (Recomandat pe 16 GB+ RAM, frame-time fin)",
        }
    }
}

/// Scales Minecraft `-Xmx` RAM safely based on host RAM (in MB).
pub fn compute_recommended_ram_mb(total_system_ram_mb: u64) -> u64 {
    if total_system_ram_mb <= 5_120 {
        2560
    } else if total_system_ram_mb <= 10_240 {
        4096
    } else if total_system_ram_mb <= 20_480 {
        6144
    } else {
        8192
    }
}

/// Builds safe, tuned Java 25 JVM arguments for Minecraft Fabric 26.3.
pub fn build_jvm_args(ram_mb: u64, gc_mode: GcMode) -> String {
    let clamped = ram_mb.clamp(2048, 12288);
    let xms = (clamped / 2).max(1024);

    match gc_mode {
        GcMode::G1Gc => format!(
            "-Xmx{}M -Xms{}M -XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 \
             -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:+AlwaysPreTouch \
             -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M \
             -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 \
             -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 \
             -XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem \
             -XX:MaxTenuringThreshold=1",
            clamped, xms
        ),
        GcMode::GenerationalZgc => format!(
            "-Xmx{}M -Xms{}M -XX:+UseZGC -XX:+UnlockExperimentalVMOptions \
             -XX:+DisableExplicitGC -XX:+AlwaysPreTouch -XX:+PerfDisableSharedMem",
            clamped, xms
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdoptiumAsset {
    binary: AdoptiumBinary,
    release_name: String,
}

#[derive(Debug, Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Debug, Deserialize)]
struct AdoptiumPackage {
    link: String,
    checksum: String,
}

/// Locates an already-installed `javaw.exe` inside `%LOCALAPPDATA%\CRP-Optimizer\java\temurin-25\`.
pub fn find_installed_temurin_25(paths: &AppPaths) -> Option<PathBuf> {
    let base = paths.temurin_25_dir();
    if !base.exists() {
        return None;
    }
    let direct = base.join("bin").join("javaw.exe");
    if direct.exists() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("bin").join("javaw.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Downloads, SHA-256 verifies, and extracts Eclipse Adoptium Temurin Java 25 (Windows x64)
/// into `%LOCALAPPDATA%\CRP-Optimizer\java\temurin-25\`.
pub fn download_and_install_temurin_25(paths: &AppPaths) -> Result<(PathBuf, String), JavaError> {
    let client = build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 180).map_err(|_| JavaError::Network)?;

    // Try JRE first, fall back to JDK if JRE isn't published for a point release
    let urls = [
        "https://api.adoptium.net/v3/assets/latest/25/hotspot?architecture=x64&image_type=jre&os=windows&vendor=eclipse",
        "https://api.adoptium.net/v3/assets/latest/25/hotspot?architecture=x64&image_type=jdk&os=windows&vendor=eclipse",
    ];

    let mut chosen: Option<AdoptiumAsset> = None;
    for url in urls {
        if let Ok(resp) = client.get(url).send() {
            if resp.status().is_success() {
                if let Ok(mut list) = resp.json::<Vec<AdoptiumAsset>>() {
                    if !list.is_empty() {
                        chosen = Some(list.remove(0));
                        break;
                    }
                }
            }
        }
    }

    let asset = chosen.ok_or(JavaError::NotFound)?;
    let dl_url = &asset.binary.package.link;
    if !is_allowed_https_url(dl_url, DOWNLOAD_ALLOWED_HOSTS) {
        return Err(JavaError::Network);
    }

    let resp = client.get(dl_url).send().map_err(|_| JavaError::Network)?;
    if !resp.status().is_success() {
        return Err(JavaError::Network);
    }
    let bytes = resp.bytes().map_err(|_| JavaError::Network)?;

    // Strict SHA-256 verification before extracting a single byte
    verify_sha256_bytes(&bytes, &asset.binary.package.checksum)
        .map_err(|_| JavaError::ChecksumFailed)?;

    let target_dir = paths.temurin_25_dir();
    if target_dir.exists() {
        fs::remove_dir_all(&target_dir).map_err(|e| JavaError::Io(e.to_string()))?;
    }
    fs::create_dir_all(&target_dir).map_err(|e| JavaError::Io(e.to_string()))?;

    extract_zip_safely(&bytes, &target_dir)?;

    let javaw = find_installed_temurin_25(paths).ok_or(JavaError::NotFound)?;
    Ok((javaw, asset.release_name))
}

fn extract_zip_safely(zip_bytes: &[u8], dest: &Path) -> Result<(), JavaError> {
    let reader = io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| JavaError::Io(e.to_string()))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| JavaError::Io(e.to_string()))?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = dest.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| JavaError::Io(e.to_string()))?;
            }
            let mut outfile =
                fs::File::create(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
            io::copy(&mut entry, &mut outfile).map_err(|e| JavaError::Io(e.to_string()))?;
        }
    }
    Ok(())
}

/// Registers High-Performance GPU acceleration (`GpuPreference=2;`) for the given `javaw.exe`
/// under `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` with full backup support.
pub fn enable_high_perf_gpu_for_java(
    javaw_path: &Path,
    backup_state: &mut BackupState,
) -> Result<String, JavaError> {
    let key_name = javaw_path.to_string_lossy().to_string();
    let entry = apply_registry_value(
        RegHive::Hkcu,
        "Software\\Microsoft\\DirectX\\UserGpuPreferences",
        &key_name,
        &RegValueData::Sz("GpuPreference=2;".into()),
    )
    .map_err(|e| JavaError::Io(e.to_string()))?;

    backup_state.record_tweak_if_absent("mc_java_high_perf_gpu", vec![entry]);
    Ok(format!(
        "Accelerare GPU High-Performance activata pentru {}",
        key_name
    ))
}

/// Configures the selected launcher's profile with Temurin Java 25 and optimized JVM arguments.
/// Backs up `launcher_profiles.json` before editing. For locked launchers, returns clear instructions.
pub fn configure_launcher_java_profile(
    kind: LauncherKind,
    game_dir: &Path,
    javaw_path: &Path,
    jvm_args: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, JavaError> {
    if !kind.supports_auto_profile_config() {
        return Ok(format!(
            "{} foloseste profil gestionat propriu. Copiaza calea Java ({}) si argumentele JVM in setarile launcher-ului.",
            kind.display_name(),
            javaw_path.display()
        ));
    }

    let profiles_file = game_dir.join("launcher_profiles.json");
    if !profiles_file.exists() {
        return Ok(format!(
            "Nu a fost gasit launcher_profiles.json in {}. Deschide launcher-ul o data sau copiaza manual calea Java 25.",
            game_dir.display()
        ));
    }

    let backup_slot = paths.backup_file_slot("launcher_profiles", &profiles_file);
    backup_state
        .backup_file_once("launcher_profiles_json", &profiles_file, &backup_slot)
        .map_err(|e| JavaError::Io(e.to_string()))?;

    let raw = fs::read_to_string(&profiles_file).map_err(|e| JavaError::Io(e.to_string()))?;
    let mut root: Value =
        serde_json::from_str(&raw).map_err(|e| JavaError::Io(e.to_string()))?;

    let profiles = root
        .as_object_mut()
        .ok_or_else(|| JavaError::Io("Format JSON invalid in launcher_profiles.json".into()))?
        .entry("profiles")
        .or_insert_with(|| serde_json::json!({}));

    if let Some(map) = profiles.as_object_mut() {
        let profile = map
            .entry("cartier-rp-26.3".to_string())
            .or_insert_with(|| {
                serde_json::json!({
                    "name": "Cartier RP (Fabric 26.3 - Optimizat)",
                    "type": "custom",
                    "lastVersionId": "fabric-loader-0.20.1-26.3",
                    "icon": "Furnace"
                })
            });

        if let Some(obj) = profile.as_object_mut() {
            obj.insert(
                "javaDir".into(),
                Value::String(javaw_path.to_string_lossy().to_string()),
            );
            obj.insert("javaArgs".into(), Value::String(jvm_args.to_string()));
            obj.insert(
                "lastVersionId".into(),
                Value::String("fabric-loader-0.20.1-26.3".into()),
            );
        }
    }

    let formatted =
        serde_json::to_string_pretty(&root).map_err(|e| JavaError::Io(e.to_string()))?;
    fs::write(&profiles_file, formatted).map_err(|e| JavaError::Io(e.to_string()))?;

    Ok(format!(
        "Profilul 'Cartier RP (Fabric 26.3 - Optimizat)' a fost configurat in {} (backup original salvat).",
        profiles_file.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn ram_scaling_matches_host_memory_tiers() {
        assert_eq!(compute_recommended_ram_mb(4096), 2560);
        assert_eq!(compute_recommended_ram_mb(8192), 4096);
        assert_eq!(compute_recommended_ram_mb(16384), 6144);
        assert_eq!(compute_recommended_ram_mb(32768), 8192);
    }

    #[test]
    fn jvm_args_include_expected_gc_flags_and_clamped_ram() {
        let g1 = build_jvm_args(6144, GcMode::G1Gc);
        assert!(g1.contains("-Xmx6144M"));
        assert!(g1.contains("-XX:+UseG1GC"));
        assert!(g1.contains("-XX:MaxGCPauseMillis=200"));

        let zgc = build_jvm_args(8192, GcMode::GenerationalZgc);
        assert!(zgc.contains("-Xmx8192M"));
        assert!(zgc.contains("-XX:+UseZGC"));
    }

    #[test]
    fn launcher_profile_config_backs_up_and_writes_cleanly() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        fs::create_dir_all(&mc_dir).unwrap();
        let profiles = mc_dir.join("launcher_profiles.json");
        fs::write(&profiles, r#"{"profiles":{"latest-release":{"name":"Latest"}}}"#).unwrap();

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();

        let javaw = paths.temurin_25_dir().join("bin/javaw.exe");
        let msg = configure_launcher_java_profile(
            LauncherKind::Official,
            &mc_dir,
            &javaw,
            "-Xmx6144M -XX:+UseG1GC",
            &paths,
            &mut state,
        )
        .unwrap();
        assert!(msg.contains("Cartier RP"));

        let updated: Value =
            serde_json::from_str(&fs::read_to_string(&profiles).unwrap()).unwrap();
        assert!(updated["profiles"]["cartier-rp-26.3"].is_object());
        assert!(updated["profiles"]["latest-release"].is_object());

        // Restore must bring back exact original file
        assert!(state.restore_file("launcher_profiles_json").unwrap());
        let restored: Value =
            serde_json::from_str(&fs::read_to_string(&profiles).unwrap()).unwrap();
        assert!(restored["profiles"]["cartier-rp-26.3"].is_null());
    }
}
