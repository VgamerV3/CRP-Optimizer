use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
            LauncherKind::Official | LauncherKind::TLauncher | LauncherKind::SKLauncher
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
}

pub fn detect_launchers(roots: &EnvRoots) -> Vec<DetectedLauncher> {
    let dot_mc = roots.appdata.join(".minecraft");
    let mut results = Vec::new();

    // 1. Official Minecraft Launcher
    let official_detected = dot_mc.join("launcher_profiles.json").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::Official,
        game_dir: dot_mc.clone(),
        detected_on_disk: official_detected,
        note_ro: "Suporta configurare automata Java 25, RAM, Fabric 26.3 si moduri.".into(),
    });

    // 2. TLauncher
    let tlauncher_detected = dot_mc.join("TLauncherProfiles.json").exists()
        || roots.appdata.join(".tlauncher").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::TLauncher,
        game_dir: dot_mc.clone(),
        detected_on_disk: tlauncher_detected,
        note_ro: "Foloseste folderul .minecraft; suporta Fabric 26.3, moduri si Java 25.".into(),
    });

    // 3. SKLauncher
    let sk_dir = roots.appdata.join(".sklauncher");
    let sk_detected = sk_dir.exists() || dot_mc.join("launcher_profiles.json").exists();
    results.push(DetectedLauncher {
        kind: LauncherKind::SKLauncher,
        game_dir: dot_mc.clone(),
        detected_on_disk: sk_detected,
        note_ro: "Suporta profil Fabric 26.3, argumente Java 25 si instalare moduri.".into(),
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
        note_ro: "Client cu profil blocat: aplica calea Java 25 si RAM-ul din setarile Lunar Client.".into(),
    });

    // 5. Badlion Client
    let badlion_dir = roots.appdata.join("Badlion Client");
    results.push(DetectedLauncher {
        kind: LauncherKind::BadlionClient,
        game_dir: dot_mc.clone(),
        detected_on_disk: badlion_dir.exists(),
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
        note_ro: "Poti instala modurile Fabric in folderul de moduri Feather si copia argumentele Java 25.".into(),
    });

    // 8. Prism Launcher
    let prism_dir = roots.appdata.join("PrismLauncher").join("instances");
    results.push(DetectedLauncher {
        kind: LauncherKind::PrismLauncher,
        game_dir: find_first_instance_mc_dir(&prism_dir).unwrap_or(prism_dir.clone()),
        detected_on_disk: prism_dir.exists(),
        note_ro: "Selecteaza folderul .minecraft al instantei dorite pentru moduri si preseturi.".into(),
    });

    // 9. MultiMC
    let multimc_dir = roots.appdata.join("MultiMC").join("instances");
    results.push(DetectedLauncher {
        kind: LauncherKind::MultiMc,
        game_dir: find_first_instance_mc_dir(&multimc_dir).unwrap_or(multimc_dir.clone()),
        detected_on_disk: multimc_dir.exists(),
        note_ro: "Selecteaza instanta MultiMC pentru instalarea modurilor si preseturilor.".into(),
    });

    // 10. Modrinth App
    let modrinth_dir = roots.appdata.join("ModrinthApp").join("profiles");
    results.push(DetectedLauncher {
        kind: LauncherKind::ModrinthApp,
        game_dir: find_first_subdir(&modrinth_dir).unwrap_or(modrinth_dir.clone()),
        detected_on_disk: modrinth_dir.exists(),
        note_ro: "Selecteaza profilul Modrinth (ex. Cartier RP) pentru moduri, Java 25 si preseturi.".into(),
    });

    // 11. ATLauncher
    let at_dir = roots.appdata.join("ATLauncher").join("instances");
    results.push(DetectedLauncher {
        kind: LauncherKind::ATLauncher,
        game_dir: find_first_subdir(&at_dir).unwrap_or(at_dir.clone()),
        detected_on_disk: at_dir.exists(),
        note_ro: "Selecteaza folderul instantei ATLauncher pentru optimizare.".into(),
    });

    // 12. CurseForge
    let cf_dir = roots
        .userprofile
        .join("curseforge")
        .join("minecraft")
        .join("Instances");
    results.push(DetectedLauncher {
        kind: LauncherKind::CurseForge,
        game_dir: find_first_subdir(&cf_dir).unwrap_or(cf_dir.clone()),
        detected_on_disk: cf_dir.exists(),
        note_ro: "Selecteaza folderul instantei CurseForge dorite.".into(),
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
        note_ro: "Alege manual orice folder Minecraft sau instanta personalizata.".into(),
    });

    results
}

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
        let detected = detect_launchers(&roots);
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
        assert!(prism.game_dir.ends_with(".minecraft"));

        let lunar = detected
            .iter()
            .find(|l| l.kind == LauncherKind::LunarClient)
            .unwrap();
        assert!(lunar.detected_on_disk);
        assert!(lunar.kind.is_locked_client());
    }
}
