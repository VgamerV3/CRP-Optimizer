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

pub fn detect_linux_install_kind_from(
    appimage_env: Option<&Path>,
    current_exe: Option<&Path>,
) -> LinuxInstallKind {
    if let Some(appimage) = appimage_env {
        if appimage.is_file() {
            return LinuxInstallKind::AppImage(appimage.to_path_buf());
        }
    }
    if let Some(exe) = current_exe {
        let s = exe.to_string_lossy();
        if s.starts_with("/usr/bin/") || s.starts_with("/usr/local/bin/") {
            return LinuxInstallKind::Deb;
        }
    }
    LinuxInstallKind::Tarball
}

pub fn detect_linux_install_kind() -> LinuxInstallKind {
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    detect_linux_install_kind_from(appimage.as_deref(), exe.as_deref())
}

pub fn install_kind_label() -> &'static str {
    if cfg!(windows) {
        "Windows Setup (.exe)"
    } else if cfg!(target_os = "linux") {
        match detect_linux_install_kind() {
            LinuxInstallKind::AppImage(_) => "Linux AppImage",
            LinuxInstallKind::Deb => "Linux .deb",
            LinuxInstallKind::Tarball => "Linux .tar.gz",
        }
    } else {
        "Desktop"
    }
}

#[derive(Debug, Clone)]
pub enum UpdateApplyResult {
    Relaunching,
    AppliedManualRestart(String),
    ManualActionRequired {
        message: String,
        open_dir: Option<PathBuf>,
    },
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

#[cfg(target_os = "linux")]
const MAX_TARBALL_BIN_BYTES: u64 = 128 * 1024 * 1024;

/// Extracts the `crp-optimizer` ELF binary from a SHA-256 verified `.tar.gz` archive
/// and atomically replaces `target_exe` with mode `0755`.
#[cfg(target_os = "linux")]
pub fn apply_tarball_atomic_update(
    staged_tarball: &Path,
    target_exe: &Path,
) -> Result<(), UpdateError> {
    use std::ffi::OsStr;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Component;

    let file = fs::File::open(staged_tarball).map_err(|e| UpdateError::Io(e.to_string()))?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);

    let mut extracted_bytes: Option<Vec<u8>> = None;
    let entries = archive
        .entries()
        .map_err(|e| UpdateError::Io(e.to_string()))?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| UpdateError::Io(e.to_string()))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| UpdateError::Io(e.to_string()))?;
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(UpdateError::Io(
                "Arhiva contine o cale nesigura si a fost respinsa.".into(),
            ));
        }
        if path.file_name() == Some(OsStr::new("crp-optimizer")) {
            let entry_size = entry.size();
            if entry_size == 0 || entry_size > MAX_TARBALL_BIN_BYTES {
                return Err(UpdateError::Io(
                    "Dimensiunea binarului din arhiva este invalida.".into(),
                ));
            }
            let mut buf = Vec::with_capacity(entry_size.min(MAX_TARBALL_BIN_BYTES) as usize);
            entry
                .by_ref()
                .take(MAX_TARBALL_BIN_BYTES + 1)
                .read_to_end(&mut buf)
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            if buf.len() as u64 > MAX_TARBALL_BIN_BYTES {
                return Err(UpdateError::Io(
                    "Binarul extras depaseste limita maxima admisa.".into(),
                ));
            }
            extracted_bytes = Some(buf);
            break;
        }
    }

    let bin_bytes = extracted_bytes.ok_or_else(|| {
        UpdateError::Io("Arhiva .tar.gz nu contine executabilul crp-optimizer.".into())
    })?;
    if bin_bytes.len() < 4 || &bin_bytes[..4] != b"\x7fELF" {
        return Err(UpdateError::Io(
            "Fisierul crp-optimizer din arhiva nu este un executabil ELF valid.".into(),
        ));
    }

    let parent = target_exe
        .parent()
        .ok_or_else(|| UpdateError::Io("Cale executabil invalida.".into()))?;
    let tmp_next = parent.join(".crp-optimizer.crp.new");

    if let Err(e) = fs::write(&tmp_next, &bin_bytes) {
        let _ = fs::remove_file(&tmp_next);
        return Err(UpdateError::Io(e.to_string()));
    }
    if let Err(e) = fs::set_permissions(&tmp_next, fs::Permissions::from_mode(0o755)) {
        let _ = fs::remove_file(&tmp_next);
        return Err(UpdateError::Io(e.to_string()));
    }
    if let Err(e) = fs::rename(&tmp_next, target_exe) {
        let _ = fs::remove_file(&tmp_next);
        return Err(UpdateError::Io(e.to_string()));
    }
    let _ = fs::remove_file(staged_tarball);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn apply_tarball_atomic_update(
    _staged_tarball: &Path,
    _target_exe: &Path,
) -> Result<(), UpdateError> {
    Err(UpdateError::Io(
        "Actualizarea .tar.gz este disponibila doar pe Linux.".into(),
    ))
}

#[cfg(target_os = "linux")]
pub fn relaunch_linux_binary(binary_path: &Path) -> Result<(), UpdateError> {
    use std::process::Command;

    Command::new(binary_path)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("ARGV0")
        .env_remove("OWD")
        .spawn()
        .map_err(|e| UpdateError::Io(e.to_string()))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn command_exists_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file()
    })
}

#[cfg(target_os = "linux")]
pub enum DebApplyOutcome {
    InstalledAndRelaunched,
    InstalledRestartManual,
    StagedManual { staged_path: PathBuf, reason: String },
}

#[cfg(target_os = "linux")]
pub fn apply_deb_update(staged_deb: &Path) -> DebApplyOutcome {
    use std::process::Command;

    let abs_path = fs::canonicalize(staged_deb).unwrap_or_else(|_| staged_deb.to_path_buf());
    if command_exists_in_path("pkexec") && command_exists_in_path("apt-get") {
        let status = Command::new("pkexec")
            .args(["apt-get", "install", "-y"])
            .arg(&abs_path)
            .status();
        match status {
            Ok(st) if st.success() => {
                let _ = fs::remove_file(&abs_path);
                let relaunch_target = if Path::new("/usr/bin/crp-optimizer").is_file() {
                    Path::new("/usr/bin/crp-optimizer")
                } else {
                    Path::new("/usr/local/bin/crp-optimizer")
                };
                if relaunch_linux_binary(relaunch_target).is_ok() {
                    return DebApplyOutcome::InstalledAndRelaunched;
                }
                return DebApplyOutcome::InstalledRestartManual;
            }
            Ok(st) => {
                return DebApplyOutcome::StagedManual {
                    staged_path: abs_path,
                    reason: format!(
                        "Instalarea .deb a fost anulata sau a esuat (cod {}).",
                        st.code().map(|c| c.to_string()).unwrap_or_else(|| "necunoscut".into())
                    ),
                };
            }
            Err(e) => {
                return DebApplyOutcome::StagedManual {
                    staged_path: abs_path,
                    reason: format!("Nu s-a putut porni pkexec: {}", e),
                };
            }
        }
    }

    let _ = open::that(&abs_path);
    DebApplyOutcome::StagedManual {
        staged_path: abs_path,
        reason: "pkexec sau apt-get nu au fost gasite in PATH.".into(),
    }
}

pub fn download_verify_and_apply_update(
    info: &UpdateInfo,
    paths: &AppPaths,
) -> Result<UpdateApplyResult, UpdateError> {
    let staged = download_verify_and_stage_update(info, paths)?;

    #[cfg(windows)]
    {
        launch_windows_installer(&staged)?;
        return Ok(UpdateApplyResult::Relaunching);
    }

    #[cfg(target_os = "linux")]
    {
        match detect_linux_install_kind() {
            LinuxInstallKind::AppImage(target_path) => {
                apply_appimage_atomic_update(&staged, &target_path)?;
                if relaunch_linux_binary(&target_path).is_ok() {
                    return Ok(UpdateApplyResult::Relaunching);
                }
                return Ok(UpdateApplyResult::AppliedManualRestart(
                    "Actualizarea AppImage a fost verificata SHA-256 si aplicata atomic! Reporneste aplicatia pentru noua versiune.".into(),
                ));
            }
            LinuxInstallKind::Tarball => {
                let exe_opt = std::env::current_exe().ok();
                if let Some(exe) = exe_opt {
                    match apply_tarball_atomic_update(&staged, &exe) {
                        Ok(()) => {
                            if relaunch_linux_binary(&exe).is_ok() {
                                return Ok(UpdateApplyResult::Relaunching);
                            }
                            return Ok(UpdateApplyResult::AppliedManualRestart(
                                "Actualizarea .tar.gz a fost verificata SHA-256 si aplicata atomic! Reporneste aplicatia pentru noua versiune.".into(),
                            ));
                        }
                        Err(e) => {
                            let open_dir = staged.parent().map(Path::to_path_buf);
                            return Ok(UpdateApplyResult::ManualActionRequired {
                                message: format!(
                                    "Arhiva .tar.gz verificata SHA-256 este salvata in {} (nu s-a putut inlocui binarul curent: {}).",
                                    staged.display(),
                                    e
                                ),
                                open_dir,
                            });
                        }
                    }
                }
                let open_dir = staged.parent().map(Path::to_path_buf);
                return Ok(UpdateApplyResult::ManualActionRequired {
                    message: format!(
                        "Arhiva .tar.gz verificata SHA-256 a fost salvata in: {}",
                        staged.display()
                    ),
                    open_dir,
                });
            }
            LinuxInstallKind::Deb => {
                match apply_deb_update(&staged) {
                    DebApplyOutcome::InstalledAndRelaunched => {
                        return Ok(UpdateApplyResult::Relaunching);
                    }
                    DebApplyOutcome::InstalledRestartManual => {
                        return Ok(UpdateApplyResult::AppliedManualRestart(
                            "Pachetul .deb verificat SHA-256 a fost instalat! Reporneste aplicatia pentru noua versiune.".into(),
                        ));
                    }
                    DebApplyOutcome::StagedManual { staged_path, reason } => {
                        let open_dir = staged_path.parent().map(Path::to_path_buf);
                        return Ok(UpdateApplyResult::ManualActionRequired {
                            message: format!(
                                "{} Pachetul .deb verificat SHA-256 este salvat in {}. Instaleaza manual cu: sudo apt install \"{}\"",
                                reason,
                                staged_path.display(),
                                staged_path.display()
                            ),
                            open_dir,
                        });
                    }
                }
            }
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let open_dir = staged.parent().map(Path::to_path_buf);
        Ok(UpdateApplyResult::ManualActionRequired {
            message: format!(
                "Fisierul verificat SHA-256 a fost salvat in: {}",
                staged.display()
            ),
            open_dir,
        })
    }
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

    #[test]
    fn detects_linux_install_kinds_deterministically() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("CRP-Optimizer-linux-x64.AppImage");
        fs::write(&appimage, b"\x7fELF").unwrap();

        assert_eq!(
            detect_linux_install_kind_from(Some(&appimage), Some(Path::new("/usr/bin/crp-optimizer"))),
            LinuxInstallKind::AppImage(appimage.clone())
        );
        assert_eq!(
            detect_linux_install_kind_from(None, Some(Path::new("/usr/bin/crp-optimizer"))),
            LinuxInstallKind::Deb
        );
        assert_eq!(
            detect_linux_install_kind_from(None, Some(Path::new("/usr/local/bin/crp-optimizer"))),
            LinuxInstallKind::Deb
        );
        assert_eq!(
            detect_linux_install_kind_from(None, Some(Path::new("/home/user/bin/crp-optimizer"))),
            LinuxInstallKind::Tarball
        );
        assert_eq!(
            detect_linux_install_kind_from(Some(Path::new("/nonexistent/app.AppImage")), Some(Path::new("/home/user/bin/crp-optimizer"))),
            LinuxInstallKind::Tarball
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tarball_atomic_update_extracts_elf_and_replaces_with_0755() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let staged_tar = dir.path().join("CRP-Optimizer-linux-x64.tar.gz");
        let target_exe = dir.path().join("crp-optimizer");
        fs::write(&target_exe, b"\x7fELFold-bin").unwrap();

        let tar_file = fs::File::create(&staged_tar).unwrap();
        let enc = flate2::write::GzEncoder::new(tar_file, flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        let payload = b"\x7fELFnew-bin-payload";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "CRP-Optimizer-linux-x64/crp-optimizer", &payload[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        apply_tarball_atomic_update(&staged_tar, &target_exe).unwrap();
        assert_eq!(fs::read(&target_exe).unwrap(), payload);
        let mode = fs::metadata(&target_exe).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!staged_tar.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tarball_atomic_update_rejects_non_elf_payload() {
        let dir = tempfile::tempdir().unwrap();
        let staged_tar = dir.path().join("CRP-Optimizer-linux-x64.tar.gz");
        let target_exe = dir.path().join("crp-optimizer");
        fs::write(&target_exe, b"\x7fELFold-keep").unwrap();

        let tar_file = fs::File::create(&staged_tar).unwrap();
        let enc = flate2::write::GzEncoder::new(tar_file, flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        let payload = b"not-an-elf-binary";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "CRP-Optimizer-linux-x64/crp-optimizer", &payload[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        assert!(apply_tarball_atomic_update(&staged_tar, &target_exe).is_err());
        assert_eq!(fs::read(&target_exe).unwrap(), b"\x7fELFold-keep");
    }
}
