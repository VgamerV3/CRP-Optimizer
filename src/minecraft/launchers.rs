use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const CRP_INSTANCE_NAME: &str = "crpoptimizer";
pub const CRP_VERSION_ID: &str = "crpoptimizer";

/// Platform Java executable filename (`javaw.exe` on Windows, `java` on Linux/Unix).
pub fn java_bin_name() -> &'static str {
    if cfg!(windows) {
        "javaw.exe"
    } else {
        "java"
    }
}

/// Relative path from a JDK/JRE home directory to the Java binary.
pub fn java_relative_bin_path() -> &'static str {
    if cfg!(windows) {
        "bin/javaw.exe"
    } else {
        "bin/java"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LauncherKind {
    Official,
    TLauncher,
    SKLauncher,
    LunarClient,
    BadlionClient,
    FastClient,
    FeatherClient,
    PrismLauncher,
    MultiMc,
    ModrinthApp,
    ATLauncher,
    CurseForge,
    MohistOrCustom,
}

impl LauncherKind {
    pub const ALL: &'static [LauncherKind] = &[
        LauncherKind::Official,
        LauncherKind::TLauncher,
        LauncherKind::SKLauncher,
        LauncherKind::LunarClient,
        LauncherKind::BadlionClient,
        LauncherKind::FastClient,
        LauncherKind::FeatherClient,
        LauncherKind::PrismLauncher,
        LauncherKind::MultiMc,
        LauncherKind::ModrinthApp,
        LauncherKind::ATLauncher,
        LauncherKind::CurseForge,
        LauncherKind::MohistOrCustom,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            LauncherKind::Official => "Official Minecraft Launcher",
            LauncherKind::TLauncher => "TLauncher",
            LauncherKind::SKLauncher => "SKLauncher",
            LauncherKind::LunarClient => "Lunar Client",
            LauncherKind::BadlionClient => "Badlion Client",
            LauncherKind::FastClient => "FastClient",
            LauncherKind::FeatherClient => "Feather Client",
            LauncherKind::PrismLauncher => "Prism Launcher",
            LauncherKind::MultiMc => "MultiMC",
            LauncherKind::ModrinthApp => "Modrinth App",
            LauncherKind::ATLauncher => "ATLauncher",
            LauncherKind::CurseForge => "CurseForge",
            LauncherKind::MohistOrCustom => "Mohist Launcher / Folder personalizat",
        }
    }

    pub fn supports_auto_profile_config(&self) -> bool {
        matches!(
            self,
            LauncherKind::Official
                | LauncherKind::TLauncher
                | LauncherKind::SKLauncher
                | LauncherKind::ModrinthApp
                | LauncherKind::PrismLauncher
                | LauncherKind::MultiMc
                | LauncherKind::ATLauncher
                | LauncherKind::CurseForge
                | LauncherKind::MohistOrCustom
        )
    }

    pub fn is_locked_client(&self) -> bool {
        matches!(
            self,
            LauncherKind::LunarClient
                | LauncherKind::BadlionClient
                | LauncherKind::FastClient
                | LauncherKind::FeatherClient
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedLauncher {
    pub kind: LauncherKind,
    pub game_dir: PathBuf,
    pub detected_on_disk: bool,
    pub note_ro: String,
    #[serde(default)]
    pub is_flatpak: bool,
}

#[derive(Debug, Clone)]
pub struct EnvRoots {
    pub appdata: PathBuf,
    pub localappdata: PathBuf,
    pub userprofile: PathBuf,
}

impl EnvRoots {
    pub fn from_env() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        if cfg!(target_os = "linux") {
            let appdata = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(dirs::config_dir)
                .unwrap_or_else(|| home.join(".config"));
            let localappdata = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(dirs::data_local_dir)
                .unwrap_or_else(|| home.join(".local").join("share"));
            return Self {
                appdata,
                localappdata,
                userprofile: home,
            };
        }

        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(dirs::config_dir)
            .unwrap_or_else(|| home.clone());
        let localappdata = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| home.clone());
        let userprofile = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or(home);
        Self {
            appdata,
            localappdata,
            userprofile,
        }
    }

    pub fn flatpak_app_dir(&self, app_id: &str) -> PathBuf {
        self.userprofile.join(".var").join("app").join(app_id)
    }
}

pub fn detect_launchers(roots: &EnvRoots) -> Vec<DetectedLauncher> {
    if cfg!(target_os = "linux") {
        detect_launchers_linux(roots)
    } else {
        detect_launchers_windows(roots)
    }
}

pub fn detect_launchers_linux(roots: &EnvRoots) -> Vec<DetectedLauncher> {
    let home = &roots.userprofile;
    let data_home = &roots.localappdata;
    let config_home = &roots.appdata;
    let native_dot_mc = home.join(".minecraft");
    let flatpak_official_mc = roots.flatpak_app_dir("com.mojang.Minecraft").join(".minecraft");

    let mut results = Vec::new();

    // 1. Official Minecraft Launcher (native ~/.minecraft + Flatpak com.mojang.Minecraft)
    let official_native = native_dot_mc.join("launcher_profiles.json").exists();
    let official_flatpak = flatpak_official_mc.join("launcher_profiles.json").exists()
        || roots.flatpak_app_dir("com.mojang.Minecraft").exists();
    let (official_dir, official_is_flatpak, official_detected) =
        if !official_native && official_flatpak {
            (flatpak_official_mc.clone(), true, true)
        } else {
            (native_dot_mc.clone(), false, official_native)
        };
    results.push(DetectedLauncher {
        kind: LauncherKind::Official,
        game_dir: official_dir,
        detected_on_disk: official_detected,
        is_flatpak: official_is_flatpak,
        note_ro: if official_is_flatpak {
            "Flatpak detectat: creează automat versiunea și profilul 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri).".into()
        } else {
            "Creează automat versiunea și profilul 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri).".into()
        },
    });

    // 2. TLauncher (~/.minecraft + ~/.tlauncher)
    let tlauncher_detected = native_dot_mc.join("TLauncherProfiles.json").exists()
        || home.join(".tlauncher").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::TLauncher,
        game_dir: native_dot_mc.clone(),
        detected_on_disk: tlauncher_detected,
        is_flatpak: false,
        note_ro: "Creează automat versiunea 'crpoptimizer' în ~/.minecraft/versions (Fabric 26.3, moduri și Java 25).".into(),
    });

    // 3. SKLauncher (~/.sklauncher + ~/.minecraft)
    let sk_detected =
        home.join(".sklauncher").exists() || native_dot_mc.join("launcher_profiles.json").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::SKLauncher,
        game_dir: native_dot_mc.clone(),
        detected_on_disk: sk_detected,
        is_flatpak: false,
        note_ro: "Creează automat versiunea și profilul 'crpoptimizer' (Fabric 26.3, Java 25 și moduri).".into(),
    });

    // 4. Lunar Client (~/.lunarclient)
    let lunar_dir = home.join(".lunarclient");
    results.push(DetectedLauncher {
        kind: LauncherKind::LunarClient,
        game_dir: if lunar_dir.join("offline/multiver").exists() {
            lunar_dir.join("offline/multiver")
        } else {
            native_dot_mc.clone()
        },
        detected_on_disk: lunar_dir.exists(),
        is_flatpak: false,
        note_ro: "Client cu profil blocat: aplică calea Java 25 (bin/java) și RAM-ul din setările Lunar Client.".into(),
    });

    // 5. Badlion Client (~/.config/Badlion Client)
    let badlion_dir = config_home.join("Badlion Client");
    results.push(DetectedLauncher {
        kind: LauncherKind::BadlionClient,
        game_dir: native_dot_mc.clone(),
        detected_on_disk: badlion_dir.exists(),
        is_flatpak: false,
        note_ro: "Client cu profil blocat: setează RAM-ul recomandat direct în Badlion Client.".into(),
    });

    // 6. FastClient
    let fast_dir = home.join(".fastclient");
    results.push(DetectedLauncher {
        kind: LauncherKind::FastClient,
        game_dir: fast_dir.clone(),
        detected_on_disk: fast_dir.exists(),
        is_flatpak: false,
        note_ro: "Copiază calea Java 25 (bin/java) și argumentele JVM în setările FastClient.".into(),
    });

    // 7. Feather Client (~/.feather)
    let feather_dir = home.join(".feather");
    results.push(DetectedLauncher {
        kind: LauncherKind::FeatherClient,
        game_dir: if feather_dir.exists() {
            feather_dir.clone()
        } else {
            native_dot_mc.clone()
        },
        detected_on_disk: feather_dir.exists(),
        is_flatpak: false,
        note_ro: "Instalează modurile Fabric în folderul Feather și copiază argumentele Java 25.".into(),
    });

    // 8. Prism Launcher (native ~/.local/share/PrismLauncher + Flatpak org.prismlauncher.PrismLauncher)
    let prism_native = data_home.join("PrismLauncher");
    let prism_flatpak = roots
        .flatpak_app_dir("org.prismlauncher.PrismLauncher")
        .join("data")
        .join("PrismLauncher");
    let prism_native_ok = prism_native.join("instances").exists() || prism_native.exists();
    let prism_flatpak_ok = prism_flatpak.join("instances").exists() || prism_flatpak.exists();
    let (prism_root, prism_is_flatpak, prism_detected) = if !prism_native_ok && prism_flatpak_ok {
        (prism_flatpak, true, true)
    } else {
        (prism_native, false, prism_native_ok)
    };
    results.push(DetectedLauncher {
        kind: LauncherKind::PrismLauncher,
        game_dir: prism_root
            .join("instances")
            .join(CRP_INSTANCE_NAME)
            .join(".minecraft"),
        detected_on_disk: prism_detected,
        is_flatpak: prism_is_flatpak,
        note_ro: if prism_is_flatpak {
            "Flatpak detectat: creează și înregistrează automat instanța 'crpoptimizer' în Prism Launcher.".into()
        } else {
            "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în Prism Launcher.".into()
        },
    });

    // 9. MultiMC (~/.local/share/multimc, ~/MultiMC, ~/.local/share/MultiMC)
    let mmc_candidates = [
        data_home.join("multimc"),
        home.join("MultiMC"),
        data_home.join("MultiMC"),
    ];
    let mmc_root = mmc_candidates
        .iter()
        .find(|p| p.join("instances").exists() || p.exists())
        .cloned()
        .unwrap_or_else(|| data_home.join("multimc"));
    let mmc_detected = mmc_root.join("instances").exists() || mmc_root.exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::MultiMc,
        game_dir: mmc_root
            .join("instances")
            .join(CRP_INSTANCE_NAME)
            .join(".minecraft"),
        detected_on_disk: mmc_detected,
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în MultiMC.".into(),
    });

    // 10. Modrinth App (native ~/.local/share/ModrinthApp or ~/.config/ModrinthApp + Flatpak com.modrinth.ModrinthApp)
    let modrinth_native_data = data_home.join("ModrinthApp");
    let modrinth_native_cfg = config_home.join("ModrinthApp");
    let modrinth_flatpak_data = roots
        .flatpak_app_dir("com.modrinth.ModrinthApp")
        .join("data")
        .join("ModrinthApp");
    let modrinth_flatpak_cfg = roots
        .flatpak_app_dir("com.modrinth.ModrinthApp")
        .join("config")
        .join("ModrinthApp");
    let modrinth_has = |p: &Path| p.join("app.db").exists() || p.join("profiles").exists() || p.exists();
    let (modrinth_root, modrinth_is_flatpak, modrinth_detected) =
        if modrinth_has(&modrinth_native_data) {
            (modrinth_native_data, false, true)
        } else if modrinth_has(&modrinth_native_cfg) {
            (modrinth_native_cfg, false, true)
        } else if modrinth_has(&modrinth_flatpak_data) {
            (modrinth_flatpak_data, true, true)
        } else if modrinth_has(&modrinth_flatpak_cfg) {
            (modrinth_flatpak_cfg, true, true)
        } else {
            (modrinth_native_data, false, false)
        };
    results.push(DetectedLauncher {
        kind: LauncherKind::ModrinthApp,
        game_dir: modrinth_root.join("profiles").join(CRP_INSTANCE_NAME),
        detected_on_disk: modrinth_detected,
        is_flatpak: modrinth_is_flatpak,
        note_ro: if modrinth_is_flatpak {
            "Flatpak detectat: creează și înregistrează automat instanța 'crpoptimizer' în Modrinth App.".into()
        } else {
            "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) direct în Modrinth App.".into()
        },
    });

    // 11. ATLauncher (native ~/.local/share/ATLauncher + Flatpak com.atlauncher.ATLauncher)
    let at_native = data_home.join("ATLauncher");
    let at_flatpak = roots
        .flatpak_app_dir("com.atlauncher.ATLauncher")
        .join("data")
        .join("ATLauncher");
    let at_native_ok = at_native.join("instances").exists() || at_native.exists();
    let at_flatpak_ok = at_flatpak.join("instances").exists() || at_flatpak.exists();
    let (at_root, at_is_flatpak, at_detected) = if !at_native_ok && at_flatpak_ok {
        (at_flatpak, true, true)
    } else {
        (at_native, false, at_native_ok)
    };
    results.push(DetectedLauncher {
        kind: LauncherKind::ATLauncher,
        game_dir: at_root.join("instances").join(CRP_INSTANCE_NAME),
        detected_on_disk: at_detected,
        is_flatpak: at_is_flatpak,
        note_ro: if at_is_flatpak {
            "Flatpak detectat: creează și înregistrează automat instanța 'crpoptimizer' în ATLauncher.".into()
        } else {
            "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în ATLauncher.".into()
        },
    });

    // 12. CurseForge (rare on Linux, kept for consistency)
    let cf_instances = home.join("curseforge").join("minecraft").join("Instances");
    results.push(DetectedLauncher {
        kind: LauncherKind::CurseForge,
        game_dir: cf_instances.join(CRP_INSTANCE_NAME),
        detected_on_disk: cf_instances.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în CurseForge.".into(),
    });

    // 13. Custom folder via XDG portal
    results.push(DetectedLauncher {
        kind: LauncherKind::MohistOrCustom,
        game_dir: native_dot_mc,
        detected_on_disk: false,
        is_flatpak: false,
        note_ro: "Alege orice folder Minecraft sau instanță personalizată (XDG Portal).".into(),
    });

    results
}

pub fn detect_launchers_windows(roots: &EnvRoots) -> Vec<DetectedLauncher> {
    let dot_mc = roots.appdata.join(".minecraft");
    let mut results = Vec::new();

    // 1. Official Minecraft Launcher
    let official_detected = dot_mc.join("launcher_profiles.json").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::Official,
        game_dir: dot_mc.clone(),
        detected_on_disk: official_detected,
        is_flatpak: false,
        note_ro: "Creează automat versiunea și profilul 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri).".into(),
    });

    // 2. TLauncher
    let tlauncher_detected = dot_mc.join("TLauncherProfiles.json").exists()
        || roots.appdata.join(".tlauncher").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::TLauncher,
        game_dir: dot_mc.clone(),
        detected_on_disk: tlauncher_detected,
        is_flatpak: false,
        note_ro: "Creează automat versiunea 'crpoptimizer' în .minecraft/versions (Fabric 26.3, moduri și Java 25).".into(),
    });

    // 3. SKLauncher
    let sk_dir = roots.appdata.join(".sklauncher");
    let sk_detected = sk_dir.exists() || dot_mc.join("launcher_profiles.json").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::SKLauncher,
        game_dir: dot_mc.clone(),
        detected_on_disk: sk_detected,
        is_flatpak: false,
        note_ro: "Creează automat versiunea și profilul 'crpoptimizer' (Fabric 26.3, Java 25 și moduri).".into(),
    });

    // 4. Lunar Client
    let lunar_dir = roots.userprofile.join(".lunarclient");
    results.push(DetectedLauncher {
        kind: LauncherKind::LunarClient,
        game_dir: if lunar_dir.join("offline/multiver").exists() {
            lunar_dir.join("offline/multiver")
        } else {
            dot_mc.clone()
        },
        detected_on_disk: lunar_dir.exists(),
        is_flatpak: false,
        note_ro: "Client cu profil blocat: aplica calea Java 25 si RAM-ul din setarile Lunar Client.".into(),
    });

    // 5. Badlion Client
    let badlion_dir = roots.appdata.join("Badlion Client");
    results.push(DetectedLauncher {
        kind: LauncherKind::BadlionClient,
        game_dir: dot_mc.clone(),
        detected_on_disk: badlion_dir.exists(),
        is_flatpak: false,
        note_ro: "Client cu profil blocat: seteaza RAM-ul recomandat direct in Badlion Client.".into(),
    });

    // 6. FastClient
    let fast_dir = if roots.appdata.join(".fastclient").exists() {
        roots.appdata.join(".fastclient")
    } else {
        roots.localappdata.join("FastClient")
    };
    results.push(DetectedLauncher {
        kind: LauncherKind::FastClient,
        game_dir: fast_dir.clone(),
        detected_on_disk: fast_dir.exists(),
        is_flatpak: false,
        note_ro: "Copiaza calea Java 25 si argumentele JVM in setarile FastClient.".into(),
    });

    // 7. Feather Client
    let feather_dir = roots.appdata.join(".feather");
    results.push(DetectedLauncher {
        kind: LauncherKind::FeatherClient,
        game_dir: if feather_dir.exists() {
            feather_dir.clone()
        } else {
            dot_mc.clone()
        },
        detected_on_disk: feather_dir.exists(),
        is_flatpak: false,
        note_ro: "Poti instala modurile Fabric in folderul de moduri Feather si copia argumentele Java 25.".into(),
    });

    // 8. Prism Launcher
    let prism_root = roots.appdata.join("PrismLauncher");
    let prism_instances = prism_root.join("instances");
    let prism_crp = prism_instances.join(CRP_INSTANCE_NAME).join(".minecraft");
    results.push(DetectedLauncher {
        kind: LauncherKind::PrismLauncher,
        game_dir: prism_crp,
        detected_on_disk: prism_instances.exists() || prism_root.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în Prism Launcher.".into(),
    });

    // 9. MultiMC
    let multimc_root = roots.appdata.join("MultiMC");
    let multimc_instances = multimc_root.join("instances");
    let multimc_crp = multimc_instances.join(CRP_INSTANCE_NAME).join(".minecraft");
    results.push(DetectedLauncher {
        kind: LauncherKind::MultiMc,
        game_dir: multimc_crp,
        detected_on_disk: multimc_instances.exists() || multimc_root.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în MultiMC.".into(),
    });

    // 10. Modrinth App
    let modrinth_root = roots.appdata.join("ModrinthApp");
    let modrinth_profiles = modrinth_root.join("profiles");
    let modrinth_crp = modrinth_profiles.join(CRP_INSTANCE_NAME);
    results.push(DetectedLauncher {
        kind: LauncherKind::ModrinthApp,
        game_dir: modrinth_crp,
        detected_on_disk: modrinth_root.join("app.db").exists() || modrinth_profiles.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) direct în Modrinth App.".into(),
    });

    // 11. ATLauncher
    let at_root = roots.appdata.join("ATLauncher");
    let at_instances = at_root.join("instances");
    let at_crp = at_instances.join(CRP_INSTANCE_NAME);
    results.push(DetectedLauncher {
        kind: LauncherKind::ATLauncher,
        game_dir: at_crp,
        detected_on_disk: at_instances.exists() || at_root.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în ATLauncher.".into(),
    });

    // 12. CurseForge
    let cf_instances = roots
        .userprofile
        .join("curseforge")
        .join("minecraft")
        .join("Instances");
    let cf_crp = cf_instances.join(CRP_INSTANCE_NAME);
    results.push(DetectedLauncher {
        kind: LauncherKind::CurseForge,
        game_dir: cf_crp,
        detected_on_disk: cf_instances.exists(),
        is_flatpak: false,
        note_ro: "Creează și înregistrează automat instanța 'crpoptimizer' (Fabric 26.3 + Java 25 + moduri) în CurseForge.".into(),
    });

    // 13. Mohist Launcher / Custom folder
    let mohist_dir = roots.appdata.join("MohistLauncher");
    results.push(DetectedLauncher {
        kind: LauncherKind::MohistOrCustom,
        game_dir: if mohist_dir.exists() {
            mohist_dir.clone()
        } else {
            dot_mc
        },
        detected_on_disk: mohist_dir.exists(),
        is_flatpak: false,
        note_ro: "Creează versiunea 'crpoptimizer' în orice folder Minecraft sau instanță personalizată.".into(),
    });

    results
}

#[allow(dead_code)]
fn find_first_instance_mc_dir(instances_root: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(instances_root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let dot_mc = p.join(".minecraft");
            if dot_mc.exists() {
                return Some(dot_mc);
            }
            let mc = p.join("minecraft");
            if mc.exists() {
                return Some(mc);
            }
        }
    }
    None
}

#[allow(dead_code)]
fn find_first_subdir(root: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn detects_multiple_launchers_from_mock_roots() {
        let dir = tempdir().unwrap();
        let appdata = dir.path().join("AppData/Roaming");
        let localappdata = dir.path().join("AppData/Local");
        let userprofile = dir.path().join("Users/Player");

        std::fs::create_dir_all(appdata.join(".minecraft")).unwrap();
        std::fs::write(appdata.join(".minecraft/launcher_profiles.json"), "{}").unwrap();
        std::fs::create_dir_all(appdata.join("PrismLauncher/instances/CartierRP/.minecraft"))
            .unwrap();
        std::fs::create_dir_all(userprofile.join(".lunarclient")).unwrap();
        std::fs::create_dir_all(appdata.join("ModrinthApp/profiles/CartierRP")).unwrap();

        let roots = EnvRoots {
            appdata,
            localappdata,
            userprofile,
        };
        let detected = detect_launchers_windows(&roots);
        assert_eq!(detected.len(), 13);

        let official = detected
            .iter()
            .find(|l| l.kind == LauncherKind::Official)
            .unwrap();
        assert!(official.detected_on_disk);

        let prism = detected
            .iter()
            .find(|l| l.kind == LauncherKind::PrismLauncher)
            .unwrap();
        assert!(prism.detected_on_disk);
        assert!(prism.game_dir.ends_with("instances/crpoptimizer/.minecraft"));
        assert!(prism.kind.supports_auto_profile_config());

        let modrinth = detected
            .iter()
            .find(|l| l.kind == LauncherKind::ModrinthApp)
            .unwrap();
        assert!(modrinth.detected_on_disk);
        assert!(modrinth.game_dir.ends_with("profiles/crpoptimizer"));
        assert!(modrinth.kind.supports_auto_profile_config());

        let lunar = detected
            .iter()
            .find(|l| l.kind == LauncherKind::LunarClient)
            .unwrap();
        assert!(lunar.detected_on_disk);
        assert!(lunar.kind.is_locked_client());
        assert!(!lunar.kind.supports_auto_profile_config());
    }

    #[test]
    fn detects_linux_native_and_flatpak_launchers() {
        let dir = tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let config_home = home.join(".config");
        let data_home = home.join(".local/share");

        // Flatpak Prism & Modrinth + native Official + MultiMC + ATLauncher Flatpak + Lunar/Badlion/Feather
        std::fs::create_dir_all(home.join(".minecraft")).unwrap();
        std::fs::write(home.join(".minecraft/launcher_profiles.json"), "{}").unwrap();
        std::fs::create_dir_all(
            home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher/instances"),
        )
        .unwrap();
        std::fs::create_dir_all(
            home.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp/profiles"),
        )
        .unwrap();
        std::fs::create_dir_all(
            home.join(".var/app/com.atlauncher.ATLauncher/data/ATLauncher/instances"),
        )
        .unwrap();
        std::fs::create_dir_all(home.join("MultiMC/instances")).unwrap();
        std::fs::create_dir_all(home.join(".lunarclient")).unwrap();
        std::fs::create_dir_all(config_home.join("Badlion Client")).unwrap();
        std::fs::create_dir_all(home.join(".feather")).unwrap();

        let roots = EnvRoots {
            appdata: config_home,
            localappdata: data_home,
            userprofile: home,
        };
        let detected = detect_launchers_linux(&roots);
        assert_eq!(detected.len(), 13);

        let prism = detected
            .iter()
            .find(|l| l.kind == LauncherKind::PrismLauncher)
            .unwrap();
        assert!(prism.detected_on_disk);
        assert!(prism.is_flatpak);
        assert!(prism.game_dir.ends_with("instances/crpoptimizer/.minecraft"));

        let modrinth = detected
            .iter()
            .find(|l| l.kind == LauncherKind::ModrinthApp)
            .unwrap();
        assert!(modrinth.detected_on_disk);
        assert!(modrinth.is_flatpak);
        assert!(modrinth.game_dir.ends_with("profiles/crpoptimizer"));

        let at = detected
            .iter()
            .find(|l| l.kind == LauncherKind::ATLauncher)
            .unwrap();
        assert!(at.detected_on_disk);
        assert!(at.is_flatpak);

        let mmc = detected
            .iter()
            .find(|l| l.kind == LauncherKind::MultiMc)
            .unwrap();
        assert!(mmc.detected_on_disk);
        assert!(!mmc.is_flatpak);

        let official = detected
            .iter()
            .find(|l| l.kind == LauncherKind::Official)
            .unwrap();
        assert!(official.detected_on_disk);
        assert!(!official.is_flatpak);

        let badlion = detected
            .iter()
            .find(|l| l.kind == LauncherKind::BadlionClient)
            .unwrap();
        assert!(badlion.detected_on_disk);

        let feather = detected
            .iter()
            .find(|l| l.kind == LauncherKind::FeatherClient)
            .unwrap();
        assert!(feather.detected_on_disk);
    }
}
