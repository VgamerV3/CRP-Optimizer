use std::fs;
use std::path::{Component, Path, PathBuf};

/// Top-level Minecraft folders and files that the cleaner is strictly forbidden from touching.
pub const PROTECTED_MC_ENTRIES: &[&str] = &[
    "saves",
    "screenshots",
    "servers.dat",
    "servers.dat_old",
    "options.txt",
    "optionsof.txt",
    "config",
    "mods",
    "resourcepacks",
    "shaderpacks",
    "launcher_profiles.json",
    "launcher_accounts.json",
    "launcher_msa_credentials.bin",
    "tlauncherprofiles.json",
    "accounts.json",
    "usercache.json",
];

fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return true;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanCategory {
    OldLogs,
    CrashReports,
    FabricRemapCache,
    LauncherWebCache,
}

impl CleanCategory {
    pub fn label_ro(&self) -> &'static str {
        match self {
            CleanCategory::OldLogs => "Jurnale vechi (.log.gz / .log rotite)",
            CleanCategory::CrashReports => "Rapoarte de crash vechi (crash-reports)",
            CleanCategory::FabricRemapCache => "Cache temporar Fabric (.fabric/remappedJars)",
            CleanCategory::LauncherWebCache => "Cache web launcher (webcache / webcache2)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CleanCandidate {
    pub path: PathBuf,
    pub bytes: u64,
    pub category: CleanCategory,
}

#[derive(Debug, Clone, Default)]
pub struct CleanPreview {
    pub candidates: Vec<CleanCandidate>,
    pub total_bytes: u64,
}

impl CleanPreview {
    pub fn bytes_for(&self, cat: CleanCategory) -> u64 {
        self.candidates
            .iter()
            .filter(|c| c.category == cat)
            .map(|c| c.bytes)
            .sum()
    }

    pub fn count_for(&self, cat: CleanCategory) -> usize {
        self.candidates
            .iter()
            .filter(|c| c.category == cat)
            .count()
    }
}

/// Validates that `target` is strictly inside `mc_dir`, never escapes via `..`,
/// never touches any protected Minecraft directory/file, and matches the strict cleaner allowlist.
pub fn is_safe_to_delete(mc_dir: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(mc_dir) else {
        return false;
    };

    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => parts.push(os.to_string_lossy().to_ascii_lowercase()),
            _ => return false,
        }
    }

    if parts.is_empty() {
        return false;
    }

    // Hard denylist check on top-level component
    if PROTECTED_MC_ENTRIES.contains(&parts[0].as_str()) {
        return false;
    }

    // Strict allowlist check
    match parts[0].as_str() {
        "logs" if parts.len() == 2 => {
            let fname = &parts[1];
            (fname.ends_with(".log.gz") || fname.ends_with(".log")) && fname != "latest.log"
        }
        "crash-reports" if parts.len() >= 2 => true,
        ".fabric" if parts.len() >= 3 && parts[1] == "remappedjars" => true,
        "webcache" | "webcache2" if parts.len() >= 2 => true,
        _ => false,
    }
}

/// Scans `mc_dir` and returns exact candidate files and total reclaimable bytes without deleting anything.
pub fn scan_cleanable(mc_dir: &Path) -> CleanPreview {
    let mut preview = CleanPreview::default();
    if !mc_dir.exists() || is_symlink_or_reparse(mc_dir) {
        return preview;
    }

    // 1. Old logs (never follow symlinks or NTFS junctions)
    let logs_dir = mc_dir.join("logs");
    if logs_dir.exists() && !is_symlink_or_reparse(&logs_dir) {
        if let Ok(entries) = fs::read_dir(&logs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if is_symlink_or_reparse(&p) {
                    continue;
                }
                if p.is_file() && is_safe_to_delete(mc_dir, &p) {
                    let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    preview.total_bytes += bytes;
                    preview.candidates.push(CleanCandidate {
                        path: p,
                        bytes,
                        category: CleanCategory::OldLogs,
                    });
                }
            }
        }
    }

    // 2. Crash reports
    collect_files_recursive(
        mc_dir,
        &mc_dir.join("crash-reports"),
        CleanCategory::CrashReports,
        &mut preview,
    );

    // 3. Fabric remappedJars cache (verify .fabric itself is not a junction/symlink)
    let fabric_dir = mc_dir.join(".fabric");
    if fabric_dir.exists() && !is_symlink_or_reparse(&fabric_dir) {
        collect_files_recursive(
            mc_dir,
            &fabric_dir.join("remappedJars"),
            CleanCategory::FabricRemapCache,
            &mut preview,
        );
    }

    // 4. Launcher web caches
    for cache_name in ["webcache", "webcache2"] {
        collect_files_recursive(
            mc_dir,
            &mc_dir.join(cache_name),
            CleanCategory::LauncherWebCache,
            &mut preview,
        );
    }

    preview
}

fn collect_files_recursive(
    mc_dir: &Path,
    dir: &Path,
    category: CleanCategory,
    preview: &mut CleanPreview,
) {
    if !dir.exists() || is_symlink_or_reparse(dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if is_symlink_or_reparse(&p) {
            continue;
        }
        if p.is_dir() {
            collect_files_recursive(mc_dir, &p, category, preview);
        } else if p.is_file() && is_safe_to_delete(mc_dir, &p) {
            let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            preview.total_bytes += bytes;
            preview.candidates.push(CleanCandidate {
                path: p,
                bytes,
                category,
            });
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CleanResult {
    pub files_removed: usize,
    pub bytes_freed: u64,
    pub skipped_locked: usize,
}

/// Deletes only files in `preview` belonging to `selected_categories` that pass `is_safe_to_delete`
/// and canonicalized containment checks (blocking symlink/junction escapes).
pub fn execute_clean(
    mc_dir: &Path,
    preview: &CleanPreview,
    selected_categories: &[CleanCategory],
) -> CleanResult {
    let mut res = CleanResult::default();
    if is_symlink_or_reparse(mc_dir) {
        return res;
    }
    let Ok(canon_mc) = fs::canonicalize(mc_dir) else {
        return res;
    };

    for item in &preview.candidates {
        if !selected_categories.contains(&item.category) {
            continue;
        }
        if !is_safe_to_delete(mc_dir, &item.path) || is_symlink_or_reparse(&item.path) {
            continue;
        }
        let parent_inside = item
            .path
            .parent()
            .and_then(|p| fs::canonicalize(p).ok())
            .map(|cp| cp.starts_with(&canon_mc))
            .unwrap_or(false);
        if !parent_inside {
            continue;
        }
        match fs::remove_file(&item.path) {
            Ok(()) => {
                res.files_removed += 1;
                res.bytes_freed += item.bytes;
            }
            Err(_) => {
                res.skipped_locked += 1;
            }
        }
    }
    res
}

pub fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cleaner_strictly_protects_saves_screenshots_servers_and_configs() {
        let dir = tempdir().unwrap();
        let mc = dir.path();

        // Create protected files
        fs::create_dir_all(mc.join("saves/World1")).unwrap();
        fs::write(mc.join("saves/World1/level.dat"), b"world-data").unwrap();
        fs::create_dir_all(mc.join("screenshots")).unwrap();
        fs::write(mc.join("screenshots/2026.png"), b"png-data").unwrap();
        fs::write(mc.join("servers.dat"), b"servers").unwrap();
        fs::write(mc.join("options.txt"), b"renderDistance:10").unwrap();
        fs::create_dir_all(mc.join("config")).unwrap();
        fs::write(mc.join("config/sodium-options.json"), b"{}").unwrap();
        fs::create_dir_all(mc.join("logs")).unwrap();
        fs::write(mc.join("logs/latest.log"), b"active-log").unwrap();

        // Create cleanable files
        fs::write(mc.join("logs/2026-12-01-1.log.gz"), vec![1u8; 2048]).unwrap();
        fs::create_dir_all(mc.join("crash-reports")).unwrap();
        fs::write(mc.join("crash-reports/crash-1.txt"), vec![2u8; 1024]).unwrap();
        fs::create_dir_all(mc.join(".fabric/remappedJars/mc-26.3")).unwrap();
        fs::write(
            mc.join(".fabric/remappedJars/mc-26.3/intermediary.jar"),
            vec![3u8; 4096],
        )
        .unwrap();
        fs::create_dir_all(mc.join("webcache2/Cache")).unwrap();
        fs::write(mc.join("webcache2/Cache/data_0"), vec![4u8; 512]).unwrap();

        // Safety checks on protected paths
        assert!(!is_safe_to_delete(mc, &mc.join("saves/World1/level.dat")));
        assert!(!is_safe_to_delete(mc, &mc.join("screenshots/2026.png")));
        assert!(!is_safe_to_delete(mc, &mc.join("servers.dat")));
        assert!(!is_safe_to_delete(mc, &mc.join("options.txt")));
        assert!(!is_safe_to_delete(mc, &mc.join("config/sodium-options.json")));
        assert!(!is_safe_to_delete(mc, &mc.join("logs/latest.log")));

        let preview = scan_cleanable(mc);
        assert_eq!(preview.candidates.len(), 4);
        assert_eq!(preview.total_bytes, 2048 + 1024 + 4096 + 512);

        let res = execute_clean(
            mc,
            &preview,
            &[
                CleanCategory::OldLogs,
                CleanCategory::CrashReports,
                CleanCategory::FabricRemapCache,
                CleanCategory::LauncherWebCache,
            ],
        );
        assert_eq!(res.files_removed, 4);
        assert_eq!(res.bytes_freed, preview.total_bytes);

        // Verify protected files are 100% untouched
        assert!(mc.join("saves/World1/level.dat").exists());
        assert!(mc.join("screenshots/2026.png").exists());
        assert!(mc.join("servers.dat").exists());
        assert!(mc.join("options.txt").exists());
        assert!(mc.join("config/sodium-options.json").exists());
        assert!(mc.join("logs/latest.log").exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleaner_refuses_symlinks_inside_logs_and_crash_reports() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let secret = outside.path().join("important.log");
        fs::write(&secret, b"keep-me").unwrap();

        let mc = dir.path();
        fs::create_dir_all(mc.join("logs")).unwrap();
        symlink(&secret, mc.join("logs/escape.log")).unwrap();
        symlink(outside.path(), mc.join("crash-reports")).unwrap();

        let preview = scan_cleanable(mc);
        assert!(preview.candidates.is_empty());
        assert!(secret.exists());
    }
}
