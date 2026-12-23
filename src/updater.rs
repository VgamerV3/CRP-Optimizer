use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::Deserialize;
use thiserror::Error;

use crate::paths::AppPaths;
use crate::security::{
    build_strict_client, is_allowed_https_url, verify_sha256_bytes, DOWNLOAD_ALLOWED_HOSTS,
};

pub const RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/VgamerV3/CRP-Optimizer/releases/latest";
pub const RELEASES_FALLBACK_HTML_URL: &str =
    "https://github.com/VgamerV3/CRP-Optimizer/releases/latest";
pub const EXPECTED_INSTALLER_ASSET: &str = "CRP-Optimizer-Setup-windows-x64.exe";
pub const EXPECTED_LINUX_APPIMAGE_ASSET: &str = "CRP-Optimizer-linux-x64.AppImage";
pub const EXPECTED_LINUX_DEB_ASSET: &str = "CRP-Optimizer-linux-x64.deb";
pub const EXPECTED_LINUX_TARBALL_ASSET: &str = "CRP-Optimizer-linux-x64.tar.gz";
pub const EXPECTED_SUMS_ASSET: &str = "SHA256SUMS.txt";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxInstallKind {
    AppImage(PathBuf),
    Deb,
    Tarball,
}

pub fn detect_linux_install_kind() -> LinuxInstallKind {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let path = PathBuf::from(appimage);
        if path.is_file() {
            return LinuxInstallKind::AppImage(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let s = exe.to_string_lossy();
        if s.starts_with("/usr/bin/") || s.starts_with("/usr/local/bin/") {
            return LinuxInstallKind::Deb;
        }
    }
    LinuxInstallKind::Tarball
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("Nu s-a putut verifica ultima versiune pe GitHub.")]
    Network,
    #[error("Release-ul găsit nu conține pachetul pentru sistemul tău de operare sau fișierul SHA256SUMS.txt.")]
    MissingAssets,
    #[error("Verificarea SHA-256 a actualizării a eșuat. Actualizarea a fost anulată.")]
    ChecksumMismatch,
    #[error("Eroare la aplicarea actualizării: {0}")]
    Io(String),
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub latest_version: String,
    pub release_url: String,
    pub asset_name: String,
    pub installer_download_url: String,
    pub sums_download_url: String,
    pub notes: String,
}

#[derive(Debug, Deserialize)]
struct ReleaseApi {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    assets: Vec<ReleaseAssetApi>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAssetApi {
    name: String,
    browser_download_url: String,
}

pub fn parse_sha256sums_for(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(hash), Some(raw_name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let name = raw_name.trim_start_matches('*');
        if name.eq_ignore_ascii_case(filename)
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn is_newer_version(current: &str, candidate_tag: &str) -> bool {
    let cur = Version::parse(current.trim_start_matches('v'));
    let cand = Version::parse(candidate_tag.trim_start_matches('v'));
    match (cur, cand) {
        (Ok(c), Ok(n)) => n > c,
        _ => false,
    }
}

pub fn check_for_updates() -> Result<Option<UpdateInfo>, UpdateError> {
    let client =
        build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 15).map_err(|_| UpdateError::Network)?;

    let resp = client
        .get(RELEASES_LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| UpdateError::Network)?;

    if !resp.status().is_success() {
        return Err(UpdateError::Network);
    }

    let release: ReleaseApi = resp.json().map_err(|_| UpdateError::Network)?;
    if !is_newer_version(env!("CARGO_PKG_VERSION"), &release.tag_name) {
        return Ok(None);
    }

    let preferred_assets: &[&str] = if cfg!(target_os = "linux") {
        match detect_linux_install_kind() {
            LinuxInstallKind::AppImage(_) => &[
                EXPECTED_LINUX_APPIMAGE_ASSET,
                EXPECTED_LINUX_TARBALL_ASSET,
                EXPECTED_LINUX_DEB_ASSET,
            ],
            LinuxInstallKind::Deb => &[
                EXPECTED_LINUX_DEB_ASSET,
                EXPECTED_LINUX_APPIMAGE_ASSET,
                EXPECTED_LINUX_TARBALL_ASSET,
            ],
            LinuxInstallKind::Tarball => &[
                EXPECTED_LINUX_TARBALL_ASSET,
                EXPECTED_LINUX_APPIMAGE_ASSET,
                EXPECTED_LINUX_DEB_ASSET,
            ],
        }
    } else {
        &[EXPECTED_INSTALLER_ASSET]
    };

    let installer_asset = preferred_assets
        .iter()
        .find_map(|wanted| {
            release
                .assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(wanted))
        })
        .ok_or(UpdateError::MissingAssets)?;
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(EXPECTED_SUMS_ASSET))
        .ok_or(UpdateError::MissingAssets)?;

    if !is_allowed_https_url(&installer_asset.browser_download_url, DOWNLOAD_ALLOWED_HOSTS)
        || !is_allowed_https_url(&sums_asset.browser_download_url, DOWNLOAD_ALLOWED_HOSTS)
    {
        return Err(UpdateError::Network);
    }

    let safe_release_url = if is_allowed_https_url(&release.html_url, DOWNLOAD_ALLOWED_HOSTS) {
        release.html_url
    } else {
        RELEASES_FALLBACK_HTML_URL.to_string()
    };

    Ok(Some(UpdateInfo {
        latest_version: release.tag_name,
        release_url: safe_release_url,
        asset_name: installer_asset.name.clone(),
        installer_download_url: installer_asset.browser_download_url.clone(),
        sums_download_url: sums_asset.browser_download_url.clone(),
        notes: release.body,
    }))
}

fn validate_asset_magic(asset_name: &str, bytes: &[u8]) -> bool {
    let lower = asset_name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        bytes.len() >= 2 && &bytes[..2] == b"MZ"
    } else if lower.ends_with(".appimage") {
        bytes.len() >= 4 && &bytes[..4] == b"\x7fELF"
    } else if lower.ends_with(".deb") {
        bytes.len() >= 8 && &bytes[..8] == b"!<arch>\n"
    } else if lower.ends_with(".tar.gz") {
        bytes.len() >= 2 && &bytes[..2] == b"\x1f\x8b"
    } else {
        false
    }
}

/// Downloads the verified release asset (`.exe` on Windows; `.AppImage`/`.deb`/`.tar.gz` on Linux)
/// and `SHA256SUMS.txt` over HTTPS, verifies SHA-256 strictly, and stages it inside the local cache.
pub fn download_verify_and_stage_update(
    info: &UpdateInfo,
    paths: &AppPaths,
) -> Result<PathBuf, UpdateError> {
    if !is_allowed_https_url(&info.sums_download_url, DOWNLOAD_ALLOWED_HOSTS)
        || !is_allowed_https_url(&info.installer_download_url, DOWNLOAD_ALLOWED_HOSTS)
    {
        return Err(UpdateError::Network);
    }

    let safe_asset_name = match info.asset_name.as_str() {
        EXPECTED_INSTALLER_ASSET
        | EXPECTED_LINUX_APPIMAGE_ASSET
        | EXPECTED_LINUX_DEB_ASSET
        | EXPECTED_LINUX_TARBALL_ASSET => info.asset_name.as_str(),
        _ => return Err(UpdateError::MissingAssets),
    };

    let client =
        build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 180).map_err(|_| UpdateError::Network)?;

    let sums_resp = client
        .get(&info.sums_download_url)
        .send()
        .map_err(|_| UpdateError::Network)?;
    if !sums_resp.status().is_success() {
        return Err(UpdateError::Network);
    }
    let sums_text = sums_resp.text().map_err(|_| UpdateError::Network)?;

    let expected_hash =
        parse_sha256sums_for(&sums_text, safe_asset_name).ok_or(UpdateError::ChecksumMismatch)?;

    let installer_resp = client
        .get(&info.installer_download_url)
        .send()
        .map_err(|_| UpdateError::Network)?;
    if !installer_resp.status().is_success() {
        return Err(UpdateError::Network);
    }
    let installer_bytes = installer_resp.bytes().map_err(|_| UpdateError::Network)?;

    verify_sha256_bytes(&installer_bytes, &expected_hash)
        .map_err(|_| UpdateError::ChecksumMismatch)?;
    if !validate_asset_magic(safe_asset_name, &installer_bytes) {
        return Err(UpdateError::ChecksumMismatch);
    }

    fs::create_dir_all(&paths.cache_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    let staged_installer = paths.cache_dir.join(safe_asset_name);
    let part_installer = paths.cache_dir.join(format!("{}.part", safe_asset_name));
    if let Err(e) = fs::write(&part_installer, &installer_bytes) {
        let _ = fs::remove_file(&part_installer);
        return Err(UpdateError::Io(e.to_string()));
    }
    if staged_installer.exists() {
        let _ = fs::remove_file(&staged_installer);
    }
    if let Err(e) = fs::rename(&part_installer, &staged_installer) {
        let _ = fs::remove_file(&part_installer);
        return Err(UpdateError::Io(e.to_string()));
    }

    #[cfg(unix)]
    if safe_asset_name.ends_with(".AppImage") {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged_installer, fs::Permissions::from_mode(0o755));
    }

    Ok(staged_installer)
}

/// Atomically replaces the currently running Linux AppImage with a SHA-256 verified staged file.
#[cfg(target_os = "linux")]
pub fn apply_appimage_atomic_update(
    staged_path: &Path,
    target_appimage: &Path,
) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt;

    let parent = target_appimage
        .parent()
        .ok_or_else(|| UpdateError::Io("Cale AppImage invalida.".into()))?;
    let file_name = target_appimage
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| UpdateError::Io("Nume fisier AppImage invalid.".into()))?;
    let tmp_next = parent.join(format!("{}.crp.new", file_name));

    fs::copy(staged_path, &tmp_next).map_err(|e| UpdateError::Io(e.to_string()))?;
    if let Err(e) = fs::set_permissions(&tmp_next, fs::Permissions::from_mode(0o755)) {
        let _ = fs::remove_file(&tmp_next);
        return Err(UpdateError::Io(e.to_string()));
    }
    if let Err(e) = fs::rename(&tmp_next, target_appimage) {
        let _ = fs::remove_file(&tmp_next);
        return Err(UpdateError::Io(e.to_string()));
    }
    let _ = fs::remove_file(staged_path);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn apply_appimage_atomic_update(
    _staged_path: &Path,
    _target_appimage: &Path,
) -> Result<(), UpdateError> {
    Err(UpdateError::Io("Actualizarea AppImage este disponibila doar pe Linux.".into()))
}

#[cfg(windows)]
pub fn launch_windows_installer(installer_path: &Path) -> Result<(), UpdateError> {
    use std::process::Command;

    let meta = fs::symlink_metadata(installer_path).map_err(|e| UpdateError::Io(e.to_string()))?;
    if !meta.file_type().is_file() {
        return Err(UpdateError::Io("Calea installer-ului nu este un fisier valid.".into()));
    }
    let is_exe = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("exe"))
        .unwrap_or(false);
    if !is_exe {
        return Err(UpdateError::Io("Fisierul de actualizare nu este un executabil .exe.".into()));
    }

    Command::new(installer_path)
        .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
        .spawn()
        .map_err(|e| UpdateError::Io(e.to_string()))?;

    Ok(())
}

#[cfg(not(windows))]
pub fn launch_windows_installer(_installer_path: &Path) -> Result<(), UpdateError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sha256sums_correctly() {
        let hash = "a".repeat(64);
        let content = format!("{}  CRP-Optimizer-Setup-windows-x64.exe\n", hash);
        assert_eq!(
            parse_sha256sums_for(&content, EXPECTED_INSTALLER_ASSET),
            Some(hash.clone())
        );
        assert_eq!(
            parse_sha256sums_for("invalid line", EXPECTED_INSTALLER_ASSET),
            None
        );
        assert_eq!(
            parse_sha256sums_for(
                &format!("{}  CRP-Optimizer-windows-x64.exe\n", "b".repeat(64)),
                EXPECTED_INSTALLER_ASSET
            ),
            None
        );
        // Single-token or comment lines before target must not abort parsing
        let with_comment = format!(
            "#checksums\nsingleword\n{}  *CRP-Optimizer-Setup-windows-x64.exe\n",
            hash
        );
        assert_eq!(
            parse_sha256sums_for(&with_comment, EXPECTED_INSTALLER_ASSET),
            Some(hash)
        );
    }

    #[test]
    fn semver_comparison_detects_newer_versions() {
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("1.0.0", "v1.1.0"));
        assert!(!is_newer_version("1.0.0", "v1.0.0"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
    }

    #[test]
    fn validates_magic_headers_for_windows_and_linux_assets() {
        assert!(validate_asset_magic(EXPECTED_INSTALLER_ASSET, b"MZ\x90\x00"));
        assert!(validate_asset_magic(EXPECTED_LINUX_APPIMAGE_ASSET, b"\x7fELF\x02\x01"));
        assert!(validate_asset_magic(EXPECTED_LINUX_DEB_ASSET, b"!<arch>\ndebian-binary"));
        assert!(validate_asset_magic(EXPECTED_LINUX_TARBALL_ASSET, b"\x1f\x8b\x08\x00"));
        assert!(!validate_asset_magic(EXPECTED_LINUX_APPIMAGE_ASSET, b"MZ\x90\x00"));
        assert!(!validate_asset_magic(EXPECTED_INSTALLER_ASSET, b"not-an-exe"));
    }

    #[test]
    fn parses_unified_sha256sums_for_all_linux_and_windows_assets() {
        let h1 = "1".repeat(64);
        let h2 = "2".repeat(64);
        let h3 = "3".repeat(64);
        let h4 = "4".repeat(64);
        let sums = format!(
            "{h1}  {EXPECTED_INSTALLER_ASSET}\n\
             {h2}  {EXPECTED_LINUX_APPIMAGE_ASSET}\n\
             {h3}  {EXPECTED_LINUX_DEB_ASSET}\n\
             {h4}  {EXPECTED_LINUX_TARBALL_ASSET}\n"
        );
        assert_eq!(parse_sha256sums_for(&sums, EXPECTED_INSTALLER_ASSET), Some(h1));
        assert_eq!(parse_sha256sums_for(&sums, EXPECTED_LINUX_APPIMAGE_ASSET), Some(h2));
        assert_eq!(parse_sha256sums_for(&sums, EXPECTED_LINUX_DEB_ASSET), Some(h3));
        assert_eq!(parse_sha256sums_for(&sums, EXPECTED_LINUX_TARBALL_ASSET), Some(h4));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn appimage_atomic_update_replaces_file_with_0755() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged.AppImage");
        let target = dir.path().join("CRP-Optimizer.AppImage");
        fs::write(&target, b"\x7fELFold").unwrap();
        fs::write(&staged, b"\x7fELFnew").unwrap();
        apply_appimage_atomic_update(&staged, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"\x7fELFnew");
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!staged.exists());
    }
}
