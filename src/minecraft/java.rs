use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backup::{BackupState, RegHive, RegValueData};
use crate::minecraft::instances::register_crpoptimizer_instance;
use crate::minecraft::launchers::{EnvRoots, LauncherKind};
use crate::paths::AppPaths;
use crate::security::{
    build_strict_client, is_allowed_https_url, verify_sha256_bytes, DOWNLOAD_ALLOWED_HOSTS,
};
use crate::system::StorageKind;
use crate::tweaks::ops::apply_registry_value;

#[derive(Debug, Error)]
pub enum JavaError {
    #[error("Nu s-a putut contacta API-ul Adoptium pentru descarcarea Java 25.")]
    Network,
    #[error("Nu a fost gasit un pachet Temurin Java 25 compatibil cu acest sistem (x64).")]
    NotFound,
    #[error("Verificarea SHA-256 pentru arhiva Temurin Java 25 a esuat.")]
    ChecksumFailed,
    #[error("Eroare la extragerea sau configurarea Java 25: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    if total_system_ram_mb <= 4_608 {
        1280
    } else if total_system_ram_mb <= 6_144 {
        1536
    } else if total_system_ram_mb <= 10_240 {
        4096
    } else if total_system_ram_mb <= 20_480 {
        6144
    } else {
        8192
    }
}

/// Builds safe, tuned Java 25 JVM arguments for Minecraft Fabric 26.3,
/// adapting heap sizing, pre-touching, GC pause targets, and JIT compiler threads
/// to host RAM (`4 GB`, `6 GB`, `8 GB`, `12-16 GB`, `24+ GB`) and CPU cores.
pub fn build_jvm_args_for_system(
    ram_mb: u64,
    gc_mode: GcMode,
    total_ram_mb: u64,
    logical_cores: usize,
) -> String {
    build_jvm_args_for_profile(ram_mb, gc_mode, total_ram_mb, logical_cores, StorageKind::Unknown)
}

/// Hardware-profiled Java 25 JVM arguments adapting heap, GC pause targets, JIT threads,
/// and page pre-touching to host RAM, logical CPU cores, and SSD vs HDD storage.
pub fn build_jvm_args_for_profile(
    ram_mb: u64,
    gc_mode: GcMode,
    total_ram_mb: u64,
    logical_cores: usize,
    storage_kind: StorageKind,
) -> String {
    if total_ram_mb <= 4_608 {
        let xmx = ram_mb.clamp(768, 1536);
        let soft = if xmx == 1280 {
            960
        } else {
            (xmx * 3 / 4).max(512)
        };
        return format!(
            "-Dfile.encoding=UTF-8 -Xms256M -Xmx{}M -XX:SoftMaxHeapSize={}M -XX:+UseG1GC \
             -XX:+UseCompactObjectHeaders -XX:+UseStringDeduplication -XX:G1HeapRegionSize=4M \
             -XX:MaxGCPauseMillis=75 -XX:InitiatingHeapOccupancyPercent=35 \
             -XX:MinHeapFreeRatio=15 -XX:MaxHeapFreeRatio=30 \
             -XX:G1PeriodicGCInterval=30000 -XX:+G1PeriodicGCInvokesConcurrent \
             -XX:+ExplicitGCInvokesConcurrent -XX:CICompilerCount=2 -XX:ReservedCodeCacheSize=96M \
             -XX:CompileThresholdScaling=1.5 -Xss512k -XX:MaxDirectMemorySize=256M \
             -Dio.netty.allocator.numDirectArenas=1 -Dio.netty.allocator.maxOrder=3 \
             -Dio.netty.allocator.useCacheForAllThreads=false",
            xmx, soft
        );
    }

    if total_ram_mb <= 6_144 {
        let xmx = ram_mb.clamp(1024, 2048);
        let soft = if xmx == 1536 {
            1200
        } else {
            (xmx * 3 / 4).max(768)
        };
        return format!(
            "-Dfile.encoding=UTF-8 -Xms384M -Xmx{}M -XX:SoftMaxHeapSize={}M -XX:+UseG1GC \
             -XX:+UseCompactObjectHeaders -XX:+UseStringDeduplication -XX:G1HeapRegionSize=4M \
             -XX:MaxGCPauseMillis=75 -XX:InitiatingHeapOccupancyPercent=35 \
             -XX:MinHeapFreeRatio=15 -XX:MaxHeapFreeRatio=30 \
             -XX:G1PeriodicGCInterval=30000 -XX:+G1PeriodicGCInvokesConcurrent \
             -XX:+ExplicitGCInvokesConcurrent -XX:CICompilerCount=2 -XX:ReservedCodeCacheSize=96M \
             -XX:CompileThresholdScaling=1.5 -Xss512k -XX:MaxDirectMemorySize=256M \
             -Dio.netty.allocator.numDirectArenas=1 -Dio.netty.allocator.maxOrder=3 \
             -Dio.netty.allocator.useCacheForAllThreads=false",
            xmx, soft
        );
    }

    let ci_flag = if logical_cores <= 4 {
        " -XX:CICompilerCount=2"
    } else {
        ""
    };

    // 8 GB laptops/desktops: avoid AlwaysPreTouch paging spikes while keeping low GC pauses.
    if total_ram_mb <= 10_240 {
        let clamped = ram_mb.clamp(1536, 4096);
        let xms = (clamped / 4).clamp(512, 1024);
        return match gc_mode {
            GcMode::G1Gc => format!(
                "-Dfile.encoding=UTF-8 -Xms{}M -Xmx{}M -XX:+UseG1GC -XX:+UseCompactObjectHeaders \
                 -XX:+UseStringDeduplication -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=75 \
                 -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC \
                 -XX:G1NewSizePercent=25 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M \
                 -XX:G1ReservePercent=15 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 \
                 -XX:InitiatingHeapOccupancyPercent=20 -XX:G1MixedGCLiveThresholdPercent=90 \
                 -XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 \
                 -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1{}",
                xms, clamped, ci_flag
            ),
            GcMode::GenerationalZgc => format!(
                "-Dfile.encoding=UTF-8 -Xms{}M -Xmx{}M -XX:+UseZGC -XX:+UseCompactObjectHeaders \
                 -XX:+DisableExplicitGC -XX:+ZUncommit -XX:ZUncommitDelay=30 \
                 -XX:+PerfDisableSharedMem{}",
                xms, clamped, ci_flag
            ),
        };
    }

    // 12-16 GB and 24+ GB systems: full real-time pause targets; avoid AlwaysPreTouch on HDD to prevent paging stalls.
    let clamped = ram_mb.clamp(2048, 12288);
    let xms = if storage_kind == StorageKind::Hdd {
        (clamped / 4).max(1024)
    } else {
        (clamped / 2).max(1024)
    };
    let region_mb = if clamped >= 10_240 { 16 } else { 8 };
    let pretouch_flag = if storage_kind == StorageKind::Hdd {
        ""
    } else {
        " -XX:+AlwaysPreTouch"
    };

    match gc_mode {
        GcMode::G1Gc => format!(
            "-Dfile.encoding=UTF-8 -Xmx{}M -Xms{}M -XX:+UseG1GC -XX:+UseCompactObjectHeaders \
             -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=50 -XX:+UnlockExperimentalVMOptions \
             -XX:+DisableExplicitGC{} -XX:G1NewSizePercent=30 \
             -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize={}M -XX:G1ReservePercent=20 \
             -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 \
             -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 \
             -XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 \
             -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1{}",
            clamped, xms, pretouch_flag, region_mb, ci_flag
        ),
        GcMode::GenerationalZgc => format!(
            "-Dfile.encoding=UTF-8 -Xmx{}M -Xms{}M -XX:+UseZGC -XX:+UseCompactObjectHeaders \
             -XX:+DisableExplicitGC{} -XX:+ZUncommit -XX:ZUncommitDelay=30 \
             -XX:+PerfDisableSharedMem{}",
            clamped, xms, pretouch_flag, ci_flag
        ),
    }
}

/// Builds tuned Java 25 JVM arguments for Minecraft Fabric 26.3 using default host profile.
pub fn build_jvm_args(ram_mb: u64, gc_mode: GcMode) -> String {
    if ram_mb <= 1_536 {
        let inferred_host = if ram_mb <= 1_280 { 4_096 } else { 6_144 };
        build_jvm_args_for_system(ram_mb, gc_mode, inferred_host, 4)
    } else {
        build_jvm_args_for_system(ram_mb, gc_mode, 16_384, 8)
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

/// Locates an already-installed Java binary (`javaw.exe` on Windows, `java` on Linux/Unix)
/// inside the app's `java/temurin-25/` directory.
pub fn find_installed_temurin_25(paths: &AppPaths) -> Option<PathBuf> {
    let base = paths.temurin_25_dir();
    if !base.exists() {
        return None;
    }
    find_java_bin_in_dir(&base)
}

/// Downloads, SHA-256 verifies, and extracts Eclipse Adoptium Temurin Java 25
/// (Windows x64 `.zip` or Linux x64 `.tar.gz`) into `java/temurin-25/`.
pub fn download_and_install_temurin_25(paths: &AppPaths) -> Result<(PathBuf, String), JavaError> {
    let client = build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 180).map_err(|_| JavaError::Network)?;

    let os_param = if cfg!(target_os = "linux") {
        "linux"
    } else {
        "windows"
    };

    // Try JRE first, fall back to JDK if JRE isn't published for a point release
    let urls = [
        format!("https://api.adoptium.net/v3/assets/latest/25/hotspot?architecture=x64&image_type=jre&os={os_param}&vendor=eclipse"),
        format!("https://api.adoptium.net/v3/assets/latest/25/hotspot?architecture=x64&image_type=jdk&os={os_param}&vendor=eclipse"),
    ];

    let mut chosen: Option<AdoptiumAsset> = None;
    for url in &urls {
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
    let staging_dir = paths.java_dir.join("temurin-25.staging");
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir).map_err(|e| JavaError::Io(e.to_string()))?;

    let extract_res = if cfg!(target_os = "linux") {
        extract_targz_safely(&bytes, &staging_dir)
    } else {
        extract_zip_safely(&bytes, &staging_dir)
    };
    if let Err(e) = extract_res {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    // Verify extracted runtime actually contains bin/javaw.exe (Windows) or bin/java (Linux)
    let Some(staging_java) = find_java_bin_in_dir(&staging_dir) else {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(JavaError::NotFound);
    };

    #[cfg(unix)]
    ensure_executable(&staging_java).map_err(|e| JavaError::Io(e.to_string()))?;

    if target_dir.exists() {
        if let Err(e) = fs::remove_dir_all(&target_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(JavaError::Io(e.to_string()));
        }
    }
    if let Err(e) = fs::rename(&staging_dir, &target_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(JavaError::Io(e.to_string()));
    }

    let java_bin = find_installed_temurin_25(paths).ok_or(JavaError::NotFound)?;
    #[cfg(unix)]
    ensure_executable(&java_bin).map_err(|e| JavaError::Io(e.to_string()))?;

    Ok((java_bin, asset.release_name))
}

#[cfg(unix)]
fn ensure_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
}

fn find_java_bin_in_dir(base: &Path) -> Option<PathBuf> {
    let rel_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    let direct = base.join("bin").join(rel_name);
    if direct.exists() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(base) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("bin").join(rel_name);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn extract_targz_safely(targz_bytes: &[u8], dest: &Path) -> Result<(), JavaError> {
    use flate2::read::GzDecoder;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Component;
    use tar::{Archive, EntryType};

    const MAX_TAR_ENTRIES: usize = 25_000;
    const MAX_EXTRACTED_BYTES: u64 = 1_536 * 1024 * 1024; // 1.5 GiB tar-bomb ceiling

    let gz = GzDecoder::new(io::Cursor::new(targz_bytes));
    let mut archive = Archive::new(gz);
    archive.set_preserve_permissions(true);
    archive.set_unpack_xattrs(false);

    let canon_dest = fs::canonicalize(dest).map_err(|e| JavaError::Io(e.to_string()))?;
    let mut entry_count: usize = 0;
    let mut total_written: u64 = 0;

    let entries = archive.entries().map_err(|e| JavaError::Io(e.to_string()))?;
    for entry_res in entries {
        entry_count += 1;
        if entry_count > MAX_TAR_ENTRIES {
            return Err(JavaError::Io(
                "Arhiva Java 25 contine prea multe fisiere.".into(),
            ));
        }

        let mut entry = entry_res.map_err(|e| JavaError::Io(e.to_string()))?;
        let entry_type = entry.header().entry_type();

        // Reject absolute paths and path traversal (tar-slip)
        let rel_path = entry
            .path()
            .map_err(|e| JavaError::Io(e.to_string()))?
            .into_owned();
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(JavaError::Io(
                "Arhiva Java 25 contine o cale nesigura (tar-slip blocat).".into(),
            ));
        }
        if rel_path.as_os_str().is_empty() {
            continue;
        }

        let out_path = canon_dest.join(&rel_path);
        match entry_type {
            EntryType::Directory => {
                fs::create_dir_all(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
            }
            EntryType::Regular | EntryType::Continuous => {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent).map_err(|e| JavaError::Io(e.to_string()))?;
                    let canon_parent =
                        fs::canonicalize(parent).map_err(|e| JavaError::Io(e.to_string()))?;
                    if !canon_parent.starts_with(&canon_dest) {
                        return Err(JavaError::Io(
                            "Extragere in afara directorului tinta blocata.".into(),
                        ));
                    }
                }
                let mode = entry.header().mode().unwrap_or(0o644);
                let remaining = MAX_EXTRACTED_BYTES.saturating_sub(total_written);
                let mut limited = io::Read::take(&mut entry, remaining.saturating_add(1));
                let mut outfile =
                    fs::File::create(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
                let written =
                    io::copy(&mut limited, &mut outfile).map_err(|e| JavaError::Io(e.to_string()))?;
                total_written = total_written.saturating_add(written);
                if total_written > MAX_EXTRACTED_BYTES {
                    return Err(JavaError::Io(
                        "Arhiva Java 25 depaseste limita maxima de extragere (1.5 GB).".into(),
                    ));
                }
                // Preserve execute bit cleanly (and never set setuid/setgid)
                let safe_mode = mode & 0o0755;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(safe_mode));
            }
            EntryType::Symlink | EntryType::Link => {
                // Skip symlinks/hardlinks inside tarballs to eliminate link-escape risks;
                // Adoptium JRE/JDK archives on Linux contain real files for bin/java.
                continue;
            }
            _ => continue,
        }
    }

    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn extract_targz_safely(_targz_bytes: &[u8], _dest: &Path) -> Result<(), JavaError> {
    Err(JavaError::Io("Extragerea .tar.gz este suportata doar pe Linux.".into()))
}

fn extract_zip_safely(zip_bytes: &[u8], dest: &Path) -> Result<(), JavaError> {
    const MAX_ZIP_ENTRIES: usize = 25_000;
    const MAX_EXTRACTED_BYTES: u64 = 1_536 * 1024 * 1024; // 1.5 GiB zip-bomb ceiling

    let reader = io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| JavaError::Io(e.to_string()))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(JavaError::Io(
            "Arhiva Java 25 contine prea multe fisiere.".into(),
        ));
    }

    let canon_dest = fs::canonicalize(dest).map_err(|e| JavaError::Io(e.to_string()))?;
    let mut total_written: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| JavaError::Io(e.to_string()))?;
        // Reject symbolic link entries inside archives
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                continue;
            }
        }
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err(JavaError::Io(
                "Arhiva Java 25 contine o cale nesigura (zip-slip blocat).".into(),
            ));
        };
        let out_path = canon_dest.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| JavaError::Io(e.to_string()))?;
                let canon_parent =
                    fs::canonicalize(parent).map_err(|e| JavaError::Io(e.to_string()))?;
                if !canon_parent.starts_with(&canon_dest) {
                    return Err(JavaError::Io(
                        "Extragere in afara directorului tinta blocata.".into(),
                    ));
                }
            }
            let remaining = MAX_EXTRACTED_BYTES.saturating_sub(total_written);
            let mut limited = io::Read::take(&mut entry, remaining.saturating_add(1));
            let mut outfile =
                fs::File::create(&out_path).map_err(|e| JavaError::Io(e.to_string()))?;
            let written =
                io::copy(&mut limited, &mut outfile).map_err(|e| JavaError::Io(e.to_string()))?;
            total_written = total_written.saturating_add(written);
            if total_written > MAX_EXTRACTED_BYTES {
                return Err(JavaError::Io(
                    "Arhiva Java 25 depaseste limita maxima de extragere (1.5 GB).".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Recursively collects Java executables (`javaw.exe`/`java.exe` on Windows, `java` on Linux)
/// up to `max_depth` below `root`.
fn collect_java_exes_recursive(root: &Path, max_depth: usize, out: &mut Vec<PathBuf>) {
    if max_depth == 0 || !root.exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_java_exes_recursive(&path, max_depth - 1, out);
        } else if meta.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower == "javaw.exe" || lower == "java.exe" || (cfg!(unix) && lower == "java") {
                    out.push(path);
                }
            }
        }
    }
}

/// Returns launcher and runtime Java root directories to discover installed Java binaries
/// (Modrinth bundled Java, Adoptium/Temurin, Official Launcher, or Linux JVM roots).
pub fn discover_java_runtime_dirs(paths: &AppPaths, roots: &EnvRoots) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let temurin_dir = paths.temurin_25_dir();
    if temurin_dir.exists() {
        dirs.push(temurin_dir);
    }

    if cfg!(target_os = "linux") {
        let modrinth_native = roots.localappdata.join("ModrinthApp").join("meta").join("java_versions");
        if modrinth_native.exists() {
            dirs.push(modrinth_native);
        }
        let modrinth_flatpak = roots
            .flatpak_app_dir("com.modrinth.ModrinthApp")
            .join("data")
            .join("ModrinthApp")
            .join("meta")
            .join("java_versions");
        if modrinth_flatpak.exists() {
            dirs.push(modrinth_flatpak);
        }
        let sdkman = roots.userprofile.join(".sdkman").join("candidates").join("java");
        if sdkman.exists() {
            dirs.push(sdkman);
        }
        let usr_jvm = PathBuf::from("/usr/lib/jvm");
        if usr_jvm.exists() {
            dirs.push(usr_jvm);
        }
        return dirs;
    }

    let modrinth_java = roots.appdata.join("ModrinthApp").join("meta").join("java_versions");
    if modrinth_java.exists() {
        dirs.push(modrinth_java);
    }

    let official_uwp = roots
        .localappdata
        .join("Packages")
        .join("Microsoft.4297127D64EC6_8wekyb3d8bbwe")
        .join("LocalCache")
        .join("Local")
        .join("runtime");
    if official_uwp.exists() {
        dirs.push(official_uwp);
    }

    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(env_key).map(PathBuf::from) {
            let adoptium = pf.join("Eclipse Adoptium");
            if adoptium.exists() {
                dirs.push(adoptium);
            }
            let mc_runtime = pf.join("Minecraft Launcher").join("runtime");
            if mc_runtime.exists() {
                dirs.push(mc_runtime);
            }
        }
    }

    dirs
}

/// Discovers all relevant `javaw.exe` and `java.exe` binaries across CRP Temurin 25,
/// Modrinth bundled Java (`%AppData%\ModrinthApp\meta\java_versions`), Official Launcher
/// runtimes, and system Adoptium/Temurin installs, deduplicated case-insensitively.
pub fn discover_all_java_executables(
    primary_javaw: Option<&Path>,
    paths: &AppPaths,
    roots: &EnvRoots,
) -> Vec<PathBuf> {
    let mut raw: Vec<PathBuf> = Vec::new();

    if let Some(primary) = primary_javaw {
        if !primary.as_os_str().is_empty() {
            raw.push(primary.to_path_buf());
            if let Some(parent) = primary.parent() {
                let sibling_java = parent.join("java.exe");
                if sibling_java.exists() {
                    raw.push(sibling_java);
                }
            }
        }
    }

    if let Some(temurin_javaw) = find_installed_temurin_25(paths) {
        if let Some(parent) = temurin_javaw.parent() {
            let sibling_java = parent.join("java.exe");
            if sibling_java.exists() {
                raw.push(sibling_java);
            }
        }
        raw.push(temurin_javaw);
    }

    for dir in discover_java_runtime_dirs(paths, roots) {
        collect_java_exes_recursive(&dir, 5, &mut raw);
    }

    let mut seen = std::collections::HashSet::new();
    let mut unique = Vec::new();
    for path in raw {
        let key = path.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            unique.push(path);
        }
    }
    unique
}

/// Registers High-Performance GPU acceleration (`GpuPreference=2;`) and disables
/// fullscreen DWM optimizations (`DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE`) for the given
/// `javaw.exe` with full backup support.
pub fn enable_high_perf_gpu_for_java(
    javaw_path: &Path,
    backup_state: &mut BackupState,
) -> Result<String, JavaError> {
    let paths = AppPaths::resolve();
    let roots = EnvRoots::from_env();
    enable_high_perf_gpu_for_all_javas(Some(javaw_path), &paths, &roots, backup_state)
}

/// Registers High-Performance GPU acceleration (`GpuPreference=2;`) for the primary Java
/// runtime plus Modrinth bundled Java executables, Official Launcher runtimes, and system
/// Adoptium/Temurin Java binaries on Windows. On Linux, PRIME offload is configured per-instance
/// via the Linux optimizations tab instead of Windows registry keys.
pub fn enable_high_perf_gpu_for_all_javas(
    primary_javaw: Option<&Path>,
    paths: &AppPaths,
    roots: &EnvRoots,
    backup_state: &mut BackupState,
) -> Result<String, JavaError> {
    if cfg!(not(windows)) {
        let _ = (primary_javaw, paths, roots, backup_state);
        return Ok(
            "Pe Linux, selectarea GPU dedicat (PRIME offload) se configurează per-instanță din tab-ul 2. Optimizări Linux."
                .into(),
        );
    }

    let targets = discover_all_java_executables(primary_javaw, paths, roots);
    if targets.is_empty() {
        return Err(JavaError::NotFound);
    }

    let mut entries = Vec::new();
    for exe in &targets {
        let key_name = exe.to_string_lossy().to_string();
        let gpu_entry = apply_registry_value(
            RegHive::Hkcu,
            "Software\\Microsoft\\DirectX\\UserGpuPreferences",
            &key_name,
            &RegValueData::Sz("GpuPreference=2;".into()),
        )
        .map_err(|e| JavaError::Io(e.to_string()))?;
        entries.push(gpu_entry);

        let is_javaw = exe
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("javaw.exe"))
            .unwrap_or(false);
        if is_javaw {
            let compat_entry = apply_registry_value(
                RegHive::Hkcu,
                "Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Layers",
                &key_name,
                &RegValueData::Sz("DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE".into()),
            )
            .map_err(|e| JavaError::Io(e.to_string()))?;
            entries.push(compat_entry);
        }
    }

    backup_state.record_tweak_if_absent("mc_java_high_perf_gpu", entries);
    Ok(format!(
        "Accelerare GPU High-Performance (GpuPreference=2) activata pentru {} executabile Java (Temurin, Modrinth, Official).",
        targets.len()
    ))
}

/// Configures the selected launcher's `crpoptimizer` instance/profile with Temurin Java 25
/// and optimized JVM arguments. Backs up launcher configs before editing.
pub fn configure_launcher_java_profile(
    kind: LauncherKind,
    game_dir: &Path,
    javaw_path: &Path,
    jvm_args: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, JavaError> {
    let ram_mb = jvm_args
        .split_whitespace()
        .find_map(|tok| {
            tok.strip_prefix("-Xmx")
                .and_then(|s| s.strip_suffix('M').or_else(|| s.strip_suffix('m')))
                .and_then(|n| n.parse::<u64>().ok())
        })
        .unwrap_or(4096);
    register_crpoptimizer_instance(
        kind,
        game_dir,
        javaw_path,
        ram_mb,
        jvm_args,
        None,
        paths,
        backup_state,
    )
    .map_err(JavaError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tempfile::tempdir;

    #[test]
    fn ram_scaling_matches_host_memory_tiers() {
        assert_eq!(compute_recommended_ram_mb(4096), 1280);
        assert_eq!(compute_recommended_ram_mb(4608), 1280);
        assert_eq!(compute_recommended_ram_mb(6144), 1536);
        assert_eq!(compute_recommended_ram_mb(8192), 4096);
        assert_eq!(compute_recommended_ram_mb(16384), 6144);
        assert_eq!(compute_recommended_ram_mb(32768), 8192);
    }

    #[test]
    fn jvm_args_include_expected_gc_flags_and_clamped_ram() {
        let low4 = build_jvm_args_for_system(1280, GcMode::G1Gc, 4096, 4);
        assert!(low4.contains("-Dfile.encoding=UTF-8"));
        assert!(low4.contains("-Xms256M -Xmx1280M -XX:SoftMaxHeapSize=960M"));
        assert!(!low4.contains("AlwaysPreTouch"));
        assert!(low4.contains("-XX:+UseCompactObjectHeaders"));
        assert!(low4.contains("-XX:+UseStringDeduplication"));
        assert!(low4.contains("-XX:G1HeapRegionSize=4M"));
        assert!(low4.contains("-XX:MaxGCPauseMillis=75"));
        assert!(low4.contains("-XX:CICompilerCount=2"));
        assert!(low4.contains("-XX:ReservedCodeCacheSize=96M"));
        assert!(low4.contains("-XX:CompileThresholdScaling=1.5"));
        assert!(low4.contains("-Xss512k"));
        assert!(low4.contains("-XX:MaxDirectMemorySize=256M"));
        assert!(low4.contains("-Dio.netty.allocator.numDirectArenas=1"));
        assert!(low4.contains("-Dio.netty.allocator.maxOrder=3"));
        assert!(low4.contains("-Dio.netty.allocator.useCacheForAllThreads=false"));

        let low6 = build_jvm_args_for_system(1536, GcMode::G1Gc, 6144, 4);
        assert!(low6.contains("-Dfile.encoding=UTF-8"));
        assert!(low6.contains("-Xms384M -Xmx1536M -XX:SoftMaxHeapSize=1200M"));
        assert!(!low6.contains("AlwaysPreTouch"));

        let mid8 = build_jvm_args_for_system(4096, GcMode::G1Gc, 8192, 4);
        assert!(mid8.contains("-Dfile.encoding=UTF-8"));
        assert!(mid8.contains("-Xms1024M -Xmx4096M"));
        assert!(mid8.contains("-XX:+UseCompactObjectHeaders"));
        assert!(mid8.contains("-XX:MaxGCPauseMillis=75"));
        assert!(mid8.contains("-XX:CICompilerCount=2"));
        assert!(!mid8.contains("AlwaysPreTouch"));

        let g1 = build_jvm_args_for_system(6144, GcMode::G1Gc, 16384, 8);
        assert!(g1.contains("-Dfile.encoding=UTF-8"));
        assert!(g1.contains("-Xmx6144M"));
        assert!(g1.contains("-XX:+UseG1GC"));
        assert!(g1.contains("-XX:+UseCompactObjectHeaders"));
        assert!(g1.contains("-XX:MaxGCPauseMillis=50"));
        assert!(g1.contains("-XX:+AlwaysPreTouch"));
        assert!(!g1.contains("-XX:CICompilerCount=2"));

        let zgc = build_jvm_args_for_system(8192, GcMode::GenerationalZgc, 32768, 12);
        assert!(zgc.contains("-Dfile.encoding=UTF-8"));
        assert!(zgc.contains("-Xmx8192M"));
        assert!(zgc.contains("-XX:+UseZGC"));
        assert!(zgc.contains("-XX:+UseCompactObjectHeaders"));
        assert!(zgc.contains("-XX:+ZUncommit"));
        assert!(zgc.contains("-XX:ZUncommitDelay=30"));
        assert!(zgc.contains("-XX:+AlwaysPreTouch"));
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
        assert!(msg.contains("crpoptimizer"));

        let updated: Value =
            serde_json::from_str(&fs::read_to_string(&profiles).unwrap()).unwrap();
        assert!(updated["profiles"]["crpoptimizer"].is_object());
        assert_eq!(updated["profiles"]["crpoptimizer"]["name"], "crpoptimizer");
        assert_eq!(
            updated["profiles"]["crpoptimizer"]["lastVersionId"],
            "crpoptimizer"
        );
        assert!(updated["profiles"]["latest-release"].is_object());

        // Restore must bring back exact original file
        assert!(state.restore_file("launcher_profiles_json").unwrap());
        let restored: Value =
            serde_json::from_str(&fs::read_to_string(&profiles).unwrap()).unwrap();
        assert!(restored["profiles"]["crpoptimizer"].is_null());
    }

    #[test]
    fn discovers_modrinth_and_adoptium_java_executables() {
        let dir = tempdir().unwrap();
        let appdata = dir.path().join("Roaming");
        let localappdata = dir.path().join("Local");
        let userprofile = dir.path().join("User");

        let paths = AppPaths::from_root(localappdata.join("CRP-Optimizer"));
        let adoptium_bin = paths.temurin_25_dir().join("jdk-25/bin");
        fs::create_dir_all(&adoptium_bin).unwrap();
        let adoptium_javaw = adoptium_bin.join("javaw.exe");
        let adoptium_java = adoptium_bin.join("java.exe");
        fs::write(&adoptium_javaw, b"mz").unwrap();
        fs::write(&adoptium_java, b"mz").unwrap();

        let modrinth_bin = appdata.join("ModrinthApp/meta/java_versions/zulu25/bin");
        fs::create_dir_all(&modrinth_bin).unwrap();
        let modrinth_javaw = modrinth_bin.join("javaw.exe");
        let modrinth_java = modrinth_bin.join("java.exe");
        fs::write(&modrinth_javaw, b"mz").unwrap();
        fs::write(&modrinth_java, b"mz").unwrap();

        let official_bin = localappdata
            .join("Packages/Microsoft.4297127D64EC6_8wekyb3d8bbwe/LocalCache/Local/runtime/java-runtime-delta/bin");
        fs::create_dir_all(&official_bin).unwrap();
        let official_javaw = official_bin.join("javaw.exe");
        fs::write(&official_javaw, b"mz").unwrap();

        let roots = EnvRoots {
            appdata,
            localappdata,
            userprofile,
        };

        let found = discover_all_java_executables(Some(&adoptium_javaw), &paths, &roots);
        assert!(found.contains(&adoptium_javaw));
        assert!(found.contains(&adoptium_java));
        #[cfg(not(target_os = "linux"))]
        {
            assert!(found.contains(&modrinth_javaw));
            assert!(found.contains(&modrinth_java));
            assert!(found.contains(&official_javaw));
        }

        let dirs = discover_java_runtime_dirs(&paths, &roots);
        assert!(dirs.iter().any(|d| d.ends_with("temurin-25")));
        #[cfg(not(target_os = "linux"))]
        assert!(dirs.iter().any(|d| d.ends_with("ModrinthApp/meta/java_versions")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_targz_extraction_installs_executable_java_and_blocks_traversal() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let dest = dir.path().join("temurin-25");
        fs::create_dir_all(&dest).unwrap();

        let mut tar_buf = Vec::new();
        {
            let gz = GzEncoder::new(&mut tar_buf, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let payload = b"#!/bin/sh\necho java-25\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "jdk-25/bin/java", &payload[..])
                .unwrap();
            builder.finish().unwrap();
        }

        extract_targz_safely(&tar_buf, &dest).unwrap();
        let java_bin = find_java_bin_in_dir(&dest).unwrap();
        assert!(java_bin.ends_with("jdk-25/bin/java"));
        let mode = fs::metadata(&java_bin).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);

        // Traversal entry must be rejected
        let mut bad_tar = Vec::new();
        {
            let gz = GzEncoder::new(&mut bad_tar, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let payload = b"evil";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            // Craft raw path with ..
            header.set_path("safe.txt").unwrap();
            let raw = header.as_mut_bytes();
            let evil_path = b"../escape.txt";
            raw[..100].fill(0);
            raw[..evil_path.len()].copy_from_slice(evil_path);
            header.set_cksum();
            builder.append(&header, &payload[..]).unwrap();
            builder.finish().unwrap();
        }
        assert!(extract_targz_safely(&bad_tar, &dest).is_err());
    }

    #[test]
    fn jvm_profile_adapts_pretouch_to_ssd_vs_hdd() {
        let ssd = build_jvm_args_for_profile(6144, GcMode::G1Gc, 16384, 8, StorageKind::Ssd);
        let hdd = build_jvm_args_for_profile(6144, GcMode::G1Gc, 16384, 8, StorageKind::Hdd);
        assert!(ssd.contains("-XX:+AlwaysPreTouch"));
        assert!(!hdd.contains("-XX:+AlwaysPreTouch"));
        assert!(ssd.contains("-Xms3072M"));
        assert!(hdd.contains("-Xms1536M"));
    }
}
