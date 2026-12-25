use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::minecraft::launchers::{LauncherKind, CRP_VERSION_ID};
use crate::security::{
    build_strict_client, is_allowed_https_url, verify_sha256_bytes, verify_sha512_bytes,
    DOWNLOAD_ALLOWED_HOSTS,
};

pub const TARGET_MC_VERSION: &str = "26.3";
pub const TARGET_FABRIC_LOADER: &str = "0.20.1";

/// Mods explicitly forbidden from installation due to known rendering/stability conflicts.
pub const BLOCKED_MOD_SLUGS: &[&str] = &[
    "crppackoptimizer",
    "crpengine",
    "immediatelyfast",
    "immediately-fast",
    "entityculling",
    "entity-culling",
    "c2me",
    "c2me-fabric",
    "placeholder-api",
    "ixeris",
];

#[derive(Debug, Error)]
pub enum ModInstallError {
    #[error("Mod exclus din lista de compatibilitate: {0}")]
    BlockedMod(String),
    #[error("Nu s-a putut contacta serverul oficial de descărcare.")]
    Network,
    #[error("Verificarea integrității (SHA-256/SHA-512) a eșuat pentru {0}.")]
    ChecksumFailed(String),
    #[error("Eroare la scrierea fișierelor Minecraft: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CuratedMod {
    pub slug: String,
    pub display_name: String,
    pub version_label: String,
    pub description_ro: String,
    pub filename: String,
    pub download_url: String,
    pub sha256: String,
    pub sha512: String,
    pub optional_low_ram: bool,
    pub enabled: bool,
}

pub fn is_mod_blocked(slug_or_name: &str) -> bool {
    let lower = slug_or_name.trim().to_ascii_lowercase();
    BLOCKED_MOD_SLUGS
        .iter()
        .any(|blocked| lower == *blocked || lower.contains(blocked))
}

/// Returns the 20 verified Fabric 26.3 performance mods with pinned official URLs and
/// SHA-256 / SHA-512 checksums. On Ultra-Low systems (<= 4.5 GB RAM), non-essential UI/helper
/// mods (`debugify`, `modmenu`, `reeses-sodium-options`, `language-reload`) are unchecked by
/// default to save RAM while staying freely toggleable.
pub fn curated_mods_for_system(total_ram_mb: u64) -> Vec<CuratedMod> {
    let ultra_low = total_ram_mb <= 4_608;
    let mut mods = default_curated_mods();
    if ultra_low {
        for m in &mut mods {
            if m.optional_low_ram {
                m.enabled = false;
            }
        }
    }
    mods
}

pub fn curated_mods_for_ultra_low(ultra_low: bool) -> Vec<CuratedMod> {
    let mut mods = default_curated_mods();
    if ultra_low {
        for m in &mut mods {
            if m.optional_low_ram {
                m.enabled = false;
            }
        }
    }
    mods
}

pub fn default_curated_mods() -> Vec<CuratedMod> {
    vec![
        CuratedMod {
            slug: "crpoptimizerengine".into(),
            display_name: "CRP Optimizer Engine".into(),
            version_label: "1.0.3+mc26.3".into(),
            description_ro: "Motor clean-room oficial Cartier RP (crpoptimizerengine): citire ZIP zero-copy, cache SHA-256, atlas streaming, internare modele, compilator shader adaptiv, Streamer Mode si keepalive Netty. Inlocuieste vechiul crppackoptimizer.".into(),
            filename: "crpoptimizerengine-1.0.3+mc26.3.jar".into(),
            download_url: "https://github.com/VgamerV3/crpoptimizerengine/releases/download/v1.0.3/crpoptimizerengine-1.0.3+mc26.3.jar".into(),
            sha256: "067912004ec19021c84d7f83ae49317cd6c735a5316f75c276b2e93360910d34".into(),
            sha512: "4d1300a12f90a85e969e19140d5202ff62b68cd7b54cb6c88229134246974cc21267f0b108682875517b7e1f8390c94518192e035fbb0a77bce6408c5b091f51".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "fastboot26".into(),
            display_name: "FastBoot26".into(),
            version_label: "1.0.4".into(),
            description_ro: "Accelerare pornire Minecraft 26.3 și inițializare rapidă DataFixerUpper pe toate sistemele.".into(),
            filename: "fastboot26-1.0.4.jar".into(),
            download_url: "https://github.com/VgamerV3/fastboot26/releases/download/v1.0.4/fastboot26-1.0.4.jar".into(),
            sha256: "a201d9f7b5628167afee88f6f9659d86b7c8f7ea6b07de38071e1fc253e7a9c3".into(),
            sha512: "2b7bfe0ff132235b2e8f06f48547e36299d28e0a63debba3f7f7b460d256a8b4895a2ab99100ef4ffe96e88feefbed43e81871f08e60bfd84e62647ca6780533".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "fabric-api".into(),
            display_name: "Fabric API".into(),
            version_label: "0.170.0+26.3".into(),
            description_ro: "Librăria de bază necesară pentru toate modurile Fabric 26.3.".into(),
            filename: "fabric-api-0.170.0+26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/P7dR8mSH/versions/uim1dISX/fabric-api-0.170.0%2B26.3.jar".into(),
            sha256: "b09d2387498d66f1abaf68a88ad7d26e9f59d2a3eb75e6f7c4cd25b4972ce63b".into(),
            sha512: "a6788f663f7ab3744611952a1515d61373beb09d8db2f2646003c0260773da8300f6081eb8b67d485a2a7472b42093b85fb8fade63c4cd0284e24c755c49e854".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "sodium".into(),
            display_name: "Sodium".into(),
            version_label: "mc26.3-0.9.4-fabric".into(),
            description_ro: "Motor de randare modern pentru creșteri majore de FPS și frame-time stabil.".into(),
            filename: "sodium-fabric-0.9.4+mc26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/AANobbMI/versions/WpLMZKBh/sodium-fabric-0.9.4%2Bmc26.3.jar".into(),
            sha256: "eaabe835d00c45d27fecdaeb41f4a1d8b2152882619f8732b0f4a8c79667462f".into(),
            sha512: "d606baea4b347afd1b210e0d27a465946e0ca0a78af61dd25b620c54637e68bdb5bd2075ad9d58b14f859e7ed837babffd746ee3b51fe4e02c00aa09650d0c3b".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "sodium-extra".into(),
            display_name: "Sodium Extra".into(),
            version_label: "mc26.3-0.9.7+fabric".into(),
            description_ro: "Opțiuni grafice suplimentare pentru control fin asupra particulelor și animațiilor.".into(),
            filename: "sodium-extra-fabric-0.9.7+mc26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/PtjYWJkn/versions/x7dhlTg5/sodium-extra-fabric-0.9.7%2Bmc26.3.jar".into(),
            sha256: "c36a08cc9a5b1cab3c0063236e422491c4948ecfd70694eebc504a456dc49488".into(),
            sha512: "2cd810b93308e3bf9e52276131315d2a887c1c7bf4767581c58e37863171794e67a48d4eb097b21a310ecd93ab544b32ecda1ac5438b0fc1c33ffa2a40fbb0fc".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "reeses-sodium-options".into(),
            display_name: "Reese's Sodium Options".into(),
            version_label: "mc26.3-2.2.9+fabric".into(),
            description_ro: "Interfață video mai curată și rapidă pentru setările Sodium (debifat pe Ultra-Low <= 4.5 GB RAM).".into(),
            filename: "reeses-sodium-options-fabric-2.2.9+mc26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/Bh37bMuy/versions/4J9doNaF/reeses-sodium-options-fabric-2.2.9%2Bmc26.3.jar".into(),
            sha256: "cd4fee8282aedcd0b290913515df91e66abfe44b522719bc04bded1a4e5d7158".into(),
            sha512: "06b52e1227c9ba98c99675aa499a74e327017283a5dbac2a45fe3c38b603dac24aa3593902181c5fd86f26c4c83733db740a7b616d13bcfb40ba7226366d60c6".into(),
            optional_low_ram: true,
            enabled: true,
        },
        CuratedMod {
            slug: "lithium".into(),
            display_name: "Lithium".into(),
            version_label: "mc26.3-0.26.6-fabric".into(),
            description_ro: "Optimizează logica internă, fizica și chunk-urile fără a schimba comportamentul jocului.".into(),
            filename: "lithium-fabric-0.26.6+mc26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/gvQqBUqZ/versions/W9og9eYF/lithium-fabric-0.26.6%2Bmc26.3.jar".into(),
            sha256: "1105ac94bed633f32e5d79de00139dd2425dca322ba6da74550aceaa889695af".into(),
            sha512: "4c607a6088867b424d3b1ada329dc073090c617f85ca4eb8311bf415e57a499d4c0b02d6fbe3a54cadbe57b36cca6e16871371982dc4316bf37075fa95558403".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "ferrite-core".into(),
            display_name: "FerriteCore".into(),
            version_label: "9.0.0-fabric".into(),
            description_ro: "Reduce semnificativ consumul de memorie RAM al clientului Minecraft (esențial pe 4-8 GB).".into(),
            filename: "ferritecore-9.0.0-fabric.jar".into(),
            download_url: "https://cdn.modrinth.com/data/uXXizFIs/versions/d5ddUdiB/ferritecore-9.0.0-fabric.jar".into(),
            sha256: "213966c72ed967acc7392beb28a866fba301ff56b9976c2e7801c2db7de6bf22".into(),
            sha512: "d81fa97e11784c19d42f89c2f433831d007603dd7193cee45fa177e4a6a9c52b384b198586e04a0f7f63cd996fed713322578bde9a8db57e1188854ae5cbe584".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "modernfix-mvus".into(),
            display_name: "ModernFix-mVUS".into(),
            version_label: "5.27.21-build.2".into(),
            description_ro: "Îmbunătățește timpul de pornire și managementul memoriei (versiune verificată 26.3).".into(),
            filename: "modernfix-5.27.21-build.2.jar".into(),
            download_url: "https://cdn.modrinth.com/data/TjSm1wrD/versions/SNAb2xVu/modernfix-5.27.21-build.2.jar".into(),
            sha256: "9b87dbcbed2a0daae939b82613648c2fc498b7fb73ac88534057bcb29cee2486".into(),
            sha512: "d2d2513014bf923e659424e79dceda83c34d1a5e0e113c19d6e40e614a0e62ea390b81c30d849d4fa56c892f85aa630674cf2f9ac4754193ce4d10c5e53bcc95".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "moreculling".into(),
            display_name: "More Culling".into(),
            version_label: "1.9.2".into(),
            description_ro: "Optimizează randarea fețelor blocurilor ascunse (frunze, rame, decorațiuni) fără să afecteze modelele 3D.".into(),
            filename: "moreculling-fabric-26.3-1.9.2.jar".into(),
            download_url: "https://cdn.modrinth.com/data/51shyZVL/versions/loquqFkT/moreculling-fabric-26.3-1.9.2.jar".into(),
            sha256: "6e5cd977c5c588e26535bc03d898c5d2ebd3c204c8b45e2677ffd40b98d8eb3b".into(),
            sha512: "af1671ac30eee64bed3ef5eb874e71944ad6c41a084119d8416954bfedd969cfc2a10ae5760054e2f99ff3ad0fd57751f5248b046a20c3d71e49c7edcc03ca8a".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "badoptimizations".into(),
            display_name: "BadOptimizations".into(),
            version_label: "3.0.2".into(),
            description_ro: "Micro-optimizări sigure pe CPU pentru HUD, particule și iluminare.".into(),
            filename: "BadOptimizations-3.0.2-26.1-4.jar".into(),
            download_url: "https://cdn.modrinth.com/data/g96Z4WVZ/versions/Yvs8Kmgr/BadOptimizations-3.0.2-26.1-4.jar".into(),
            sha256: "ffa2f5e68a189edd301a5f924b3f66d683a79bf590af06ba51ffb079f57ddf64".into(),
            sha512: "717e0f5c2ff2cad37a796c08e3907e47ffb0ee936570bab5999a8b24e12c44323d00281c6070c0f363ebcdebd71627549fe80cf148e803669c78626409a30dc0".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "krypton".into(),
            display_name: "Krypton".into(),
            version_label: "0.3.2".into(),
            description_ro: "Optimizează stiva de rețea Netty și compresia pachetelor către server.".into(),
            filename: "krypton-0.3.2.jar".into(),
            download_url: "https://cdn.modrinth.com/data/fQEb0iXm/versions/UugdIYJw/krypton-0.3.2.jar".into(),
            sha256: "0b4a648b9c2f048247f849712aff58b2bac5b27b60c0072bb6bf493ad8b79fef".into(),
            sha512: "d1d57ebd41395b75b01f130cd9503eb8d208212424a399ff9f367f50be8fbc1c6472442b33c686e777c3148f6a609520e8fb732c755157c358cb207fd4d1123a".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "packet-fixer".into(),
            display_name: "Packet Fixer".into(),
            version_label: "3.3.6".into(),
            description_ro: "Mărește limitele de decodare pachete pentru a preveni deconectările pe servere complexe.".into(),
            filename: "PacketFixer-fabric-3.3.6.jar".into(),
            download_url: "https://cdn.modrinth.com/data/c7m1mi73/versions/dTKbGYbb/PacketFixer-fabric-3.3.6.jar".into(),
            sha256: "719eef9de881151ea2619c0a3099dc85117a312f44f144b141e157a8b41f17be".into(),
            sha512: "8d3139b150ef591c62b086f553be212bc72eb4a32b0b1f8bb5cc069a9b79a85046d31b1147e5aaff23e4b69bb92c76445d41884657a7b652def25e2b73d61613".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "debugify".into(),
            display_name: "Debugify".into(),
            version_label: "26.3.0.0".into(),
            description_ro: "Corectează bug-uri cunoscute de performanță și stabilitate din clientul Minecraft 26.3 (debifat pe Ultra-Low <= 4.5 GB RAM).".into(),
            filename: "debugify-26.3.0.0.jar".into(),
            download_url: "https://cdn.modrinth.com/data/QwxR6Gcd/versions/FMaS2nZn/debugify-26.3.0.0.jar".into(),
            sha256: "88c86804997207a6438782fe4d42467cc797bec7de6e6a051cf8e2026a828f63".into(),
            sha512: "921a2f31531990df93af4099cd7bece26886b7fc38021642ae32032e435b8686a0ee208dba4eb1ed0057e6e0b3332f990fb77778781afccfe0e52d28dfb07c26".into(),
            optional_low_ram: true,
            enabled: true,
        },
        CuratedMod {
            slug: "scalablelux".into(),
            display_name: "ScalableLux".into(),
            version_label: "0.3.0-alpha.0.7+26.3".into(),
            description_ro: "Motor rapid de iluminare a chunk-urilor, elimină blocajele la actualizările de lumină.".into(),
            filename: "ScalableLux-fabric-mc26.3-0.3.0-alpha.0.7-all.jar".into(),
            download_url: "https://cdn.modrinth.com/data/Ps1zyz6x/versions/Rk0njkTn/ScalableLux-fabric-mc26.3-0.3.0-alpha.0.7-all.jar".into(),
            sha256: "d9f1f3d07fb6b62203e2105a33da9624776e88d50864dc6c43dcc1cac1e0f0ab".into(),
            sha512: "22a176c9ef8b939b5692fb820e7b2f051fe8d35be3799aa27f352ffb24e3320db1463bcf5dce970d0e8a0d3cf09b7cf200b78476fb81556cb6c35f157bc616af".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "rsls".into(),
            display_name: "Raise Sound Limit Simplified".into(),
            version_label: "1.4.1".into(),
            description_ro: "Previne tăierea sunetelor și blocajele motorului audio OpenAL în zone aglomerate pe server.".into(),
            filename: "rsls-1.4.1.jar".into(),
            download_url: "https://cdn.modrinth.com/data/SKW62Pht/versions/J12JO5WB/rsls-1.4.1.jar".into(),
            sha256: "1bfcc44cb14189e74f193b34cfc8fbcb2b4962f2e7a17b1237f5bbcd599582fc".into(),
            sha512: "52b1ad222773f5b95389aa26975517f699333e341ca7982be938e5fca215a9ad69dc1a9cf01b60afb69afe45485734e7d524caa813bbf0ed966c59c6655c81be".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "dynamic-fps".into(),
            display_name: "Dynamic FPS".into(),
            version_label: "3.11.11".into(),
            description_ro: "Reduce încărcarea GPU/CPU când jocul este minimizat sau în fundal (laptopuri mai reci și mai silențioase).".into(),
            filename: "dynamic-fps-3.11.11+minecraft-26.3.0-fabric.jar".into(),
            download_url: "https://cdn.modrinth.com/data/LQ3K71Q1/versions/czyFT0J7/dynamic-fps-3.11.11%2Bminecraft-26.3.0-fabric.jar".into(),
            sha256: "fc1926f38bae5ef3342993670bec440344634023273635dd964ab292c1481a2a".into(),
            sha512: "5f4c2ad222475af55b0607c866b0f71bb9cb5d6a1f374245f068b7e35ba29296ca4a78e45c885472e7d598144e01d673475d3aa1e297ad675f22f7235172a43b".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "language-reload".into(),
            display_name: "Language Reload".into(),
            version_label: "1.7.8+26.3".into(),
            description_ro: "Schimbă limba jocului instantaneu fără să reîncarce tot pachetul de texturi (debifat pe Ultra-Low <= 4.5 GB RAM).".into(),
            filename: "language-reload-1.7.8+26.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/uLbm7CG6/versions/QVn4cccd/language-reload-1.7.8%2B26.3.jar".into(),
            sha256: "b40ae2cc0e06f222ef30ef3d3d9fb54d31c6ab137d650c3734609c4317b98986".into(),
            sha512: "6366596875e9fa33b6b8119d08e5c18f3514662e319a735cedc8addb00bff4cf3179f3a33533b2070c1ddd776f23e6a5f22b69d0da0589f3091f0db9eead1d43".into(),
            optional_low_ram: true,
            enabled: true,
        },
        CuratedMod {
            slug: "cloth-config".into(),
            display_name: "Cloth Config API".into(),
            version_label: "26.3.172+fabric".into(),
            description_ro: "Dependință necesară pentru More Culling și meniurile de configurare ale modurilor.".into(),
            filename: "cloth-config-fabric-26.3.172.jar".into(),
            download_url: "https://cdn.modrinth.com/data/9s6osm5g/versions/vlfDgGDj/cloth-config-fabric-26.3.172.jar".into(),
            sha256: "2e992b7e2311c4c652b64798924f24e021b4207314bc80e3e7a6ee99a0143529".into(),
            sha512: "cc6b872837c1c9080a506293cc14dfc9144fa6bc1d0c28ad4cd8ecc88449e71353f30276f7b76078cf06f29cb4b63027c0062955f2ecefc80302f694aad421fc".into(),
            optional_low_ram: false,
            enabled: true,
        },
        CuratedMod {
            slug: "modmenu".into(),
            display_name: "Mod Menu".into(),
            version_label: "21.0.3".into(),
            description_ro: "Adaugă meniul de vizualizare și configurare a modurilor instalate (debifat pe Ultra-Low <= 4.5 GB RAM).".into(),
            filename: "modmenu-21.0.3.jar".into(),
            download_url: "https://cdn.modrinth.com/data/mOgUt4GM/versions/l3vdx2pJ/modmenu-21.0.3.jar".into(),
            sha256: "159ed0af8af08a012d01c2308ce4de4db084afdb19a585c2f0c704d29bce2b60".into(),
            sha512: "571e6426c5b1c1ef948a7d98d42a57c24db115ac95ee9da9cab6a48cd153687fd51d248565ab501b6b042a6fbb436ee362b647a1adac887313f0c36492b6005b".into(),
            optional_low_ram: true,
            enabled: true,
        },
    ]
}

/// Fetches the official Fabric Loader 0.20.1 profile JSON for Minecraft 26.3.
pub fn fetch_fabric_loader_profile_json() -> Result<Value, ModInstallError> {
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
        TARGET_MC_VERSION, TARGET_FABRIC_LOADER
    );
    let client =
        build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 30).map_err(|_| ModInstallError::Network)?;

    let resp = client
        .get(&url)
        .send()
        .map_err(|_| ModInstallError::Network)?;
    if !resp.status().is_success() {
        return Err(ModInstallError::Network);
    }

    let profile_text = resp.text().map_err(|_| ModInstallError::Network)?;
    let parsed: Value =
        serde_json::from_str(&profile_text).map_err(|_| ModInstallError::Network)?;
    Ok(parsed)
}

/// Writes a Fabric profile JSON named `crpoptimizer` to
/// `<mc_dir>/versions/crpoptimizer/crpoptimizer.json`.
pub fn write_fabric_version_json_named(
    mc_dir: &Path,
    profile_json: &Value,
) -> Result<std::path::PathBuf, ModInstallError> {
    let mut cloned = profile_json.clone();
    let obj = cloned
        .as_object_mut()
        .ok_or_else(|| ModInstallError::Io("Format JSON invalid pentru profilul Fabric.".into()))?;
    obj.insert("id".into(), Value::String(CRP_VERSION_ID.to_string()));

    let version_dir = mc_dir.join("versions").join(CRP_VERSION_ID);
    fs::create_dir_all(&version_dir).map_err(|e| ModInstallError::Io(e.to_string()))?;

    let json_path = version_dir.join(format!("{}.json", CRP_VERSION_ID));
    let formatted =
        serde_json::to_string_pretty(&cloned).map_err(|e| ModInstallError::Io(e.to_string()))?;
    fs::write(&json_path, formatted).map_err(|e| ModInstallError::Io(e.to_string()))?;
    Ok(json_path)
}

/// Installs the official Fabric Loader 0.20.1 profile JSON for Minecraft 26.3 as the
/// named version `crpoptimizer` into `<mc_dir>/versions/crpoptimizer/crpoptimizer.json`.
pub fn install_fabric_loader_profile(mc_dir: &Path) -> Result<String, ModInstallError> {
    let profile = fetch_fabric_loader_profile_json()?;
    let json_path = write_fabric_version_json_named(mc_dir, &profile)?;
    Ok(format!(
        "Versiunea '{}' (Fabric {} / MC {}) a fost instalată în {}.",
        CRP_VERSION_ID,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        json_path.display()
    ))
}

/// Prepares Fabric Loader metadata for the chosen launcher kind.
pub fn install_fabric_for_launcher(
    kind: LauncherKind,
    game_dir: &Path,
) -> Result<String, ModInstallError> {
    match kind {
        LauncherKind::Official
        | LauncherKind::TLauncher
        | LauncherKind::SKLauncher
        | LauncherKind::MohistOrCustom => install_fabric_loader_profile(game_dir),
        LauncherKind::ModrinthApp
        | LauncherKind::PrismLauncher
        | LauncherKind::MultiMc
        | LauncherKind::ATLauncher
        | LauncherKind::CurseForge => {
            fs::create_dir_all(game_dir.join("mods"))
                .map_err(|e| ModInstallError::Io(e.to_string()))?;
            Ok(format!(
                "Folderul instanței '{}' pentru {} a fost pregătit (Fabric {} / MC {}).",
                CRP_VERSION_ID,
                kind.display_name(),
                TARGET_FABRIC_LOADER,
                TARGET_MC_VERSION
            ))
        }
        _ => install_fabric_loader_profile(game_dir),
    }
}

pub const MANAGED_MODS_MANIFEST: &str = ".crp-managed-mods.json";

/// Filename prefixes for every mod currently or previously managed by CRP-Optimizer.
/// Unrelated user-installed jars are never touched during sync.
pub const KNOWN_MANAGED_JAR_PREFIXES: &[&str] = &[
    "crpoptimizerengine-",
    "crpengine-",
    "crppackoptimizer-",
    "fastboot26-",
    "fabric-api-",
    "sodium-fabric-",
    "sodium-extra-fabric-",
    "reeses-sodium-options-",
    "lithium-fabric-",
    "ferritecore-",
    "modernfix-",
    "moreculling-",
    "badoptimizations-",
    "krypton-",
    "packetfixer-",
    "debugify-",
    "scalablelux-",
    "ixeris-",
    "rsls-",
    "dynamic-fps-",
    "language-reload-",
    "cloth-config-",
    "modmenu-",
    "c2me-",
    "c2me-fabric-",
    "placeholder-api-",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedModEntry {
    pub slug: String,
    pub filename: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedModsManifest {
    pub schema_version: u32,
    pub optimizer_version: String,
    pub managed_files: Vec<ManagedModEntry>,
}

impl Default for ManagedModsManifest {
    fn default() -> Self {
        Self {
            schema_version: 1,
            optimizer_version: env!("CARGO_PKG_VERSION").to_string(),
            managed_files: Vec::new(),
        }
    }
}

impl ManagedModsManifest {
    pub fn load(mods_dir: &Path) -> Self {
        let path = mods_dir.join(MANAGED_MODS_MANIFEST);
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, mods_dir: &Path) -> Result<(), ModInstallError> {
        fs::create_dir_all(mods_dir).map_err(|e| ModInstallError::Io(e.to_string()))?;
        let path = mods_dir.join(MANAGED_MODS_MANIFEST);
        let tmp = mods_dir.join(format!("{}.tmp", MANAGED_MODS_MANIFEST));
        let json =
            serde_json::to_string_pretty(self).map_err(|e| ModInstallError::Io(e.to_string()))?;
        fs::write(&tmp, json).map_err(|e| ModInstallError::Io(e.to_string()))?;
        fs::rename(&tmp, &path).map_err(|e| ModInstallError::Io(e.to_string()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModSyncStatus {
    pub instance_exists: bool,
    pub to_add: Vec<String>,
    pub to_update: Vec<String>,
    pub to_remove: Vec<String>,
    pub up_to_date_count: usize,
}

impl ModSyncStatus {
    pub fn needs_sync(&self) -> bool {
        !self.to_add.is_empty() || !self.to_update.is_empty() || !self.to_remove.is_empty()
    }

    pub fn summary_ro(&self) -> String {
        if !self.instance_exists {
            return "Instanța nu a fost creată încă.".into();
        }
        if !self.needs_sync() {
            return format!(
                "Toate cele {} moduri din instanța '{}' sunt la zi.",
                self.up_to_date_count,
                crate::minecraft::launchers::CRP_INSTANCE_NAME
            );
        }
        let mut parts = Vec::new();
        if !self.to_add.is_empty() {
            parts.push(format!("+{} noi", self.to_add.len()));
        }
        if !self.to_update.is_empty() {
            parts.push(format!("{} actualizate", self.to_update.len()));
        }
        if !self.to_remove.is_empty() {
            parts.push(format!("{} vechi de șters", self.to_remove.len()));
        }
        format!("De sincronizat: {}", parts.join(", "))
    }
}

#[derive(Debug, Clone, Default)]
pub struct ModSyncReport {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: Vec<String>,
    pub errors: Vec<String>,
}

impl ModSyncReport {
    pub fn summary_ro(&self) -> String {
        let mut msg = format!(
            "Moduri sincronizate: {} actualizate, {} noi, {} eliminate, {} deja la zi.",
            self.updated.len(),
            self.added.len(),
            self.removed.len(),
            self.unchanged.len()
        );
        if !self.errors.is_empty() {
            msg.push_str(&format!(
                " Erori ({}): {}",
                self.errors.len(),
                self.errors.join("; ")
            ));
        }
        msg
    }
}

#[derive(Debug, Clone, Default)]
pub struct ModInstallReport {
    pub installed: Vec<String>,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
}

fn managed_prefixes_for_slug(slug: &str) -> &'static [&'static str] {
    match slug {
        "crpoptimizerengine" => &["crpoptimizerengine-", "crpengine-", "crppackoptimizer-"],
        "crpengine" => &["crpengine-", "crppackoptimizer-"],
        "crppackoptimizer" => &["crppackoptimizer-"],
        "fastboot26" => &["fastboot26-"],
        "fabric-api" => &["fabric-api-"],
        "sodium" => &["sodium-fabric-"],
        "sodium-extra" => &["sodium-extra-fabric-"],
        "reeses-sodium-options" => &["reeses-sodium-options-"],
        "lithium" => &["lithium-fabric-"],
        "ferrite-core" => &["ferritecore-"],
        "modernfix-mvus" => &["modernfix-"],
        "moreculling" => &["moreculling-"],
        "badoptimizations" => &["badoptimizations-"],
        "krypton" => &["krypton-"],
        "packet-fixer" => &["packetfixer-"],
        "debugify" => &["debugify-"],
        "scalablelux" => &["scalablelux-"],
        "ixeris" => &["ixeris-"],
        "rsls" => &["rsls-"],
        "dynamic-fps" => &["dynamic-fps-"],
        "language-reload" => &["language-reload-"],
        "cloth-config" => &["cloth-config-"],
        "modmenu" => &["modmenu-"],
        _ => &[],
    }
}

fn is_known_managed_jar_name(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    lower.ends_with(".jar")
        && KNOWN_MANAGED_JAR_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

fn sha256_file_hex(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Some(hex::encode(hasher.finalize()))
}

fn list_jar_filenames(mods_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(mods_dir) else {
        return Vec::new();
    };
    let mut jars = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.to_ascii_lowercase().ends_with(".jar") {
            jars.push(name.to_string());
        }
    }
    jars.sort_by_key(|n| n.to_ascii_lowercase());
    jars
}

/// Inspects an existing instance's `mods/` folder against the desired curated list and manifest.
/// Never flags unrelated user-installed custom mods for removal.
pub fn inspect_instance_mod_sync(mc_dir: &Path, desired_mods: &[CuratedMod]) -> ModSyncStatus {
    let mods_dir = mc_dir.join("mods");
    let instance_exists = mc_dir.exists() && mods_dir.exists();
    if !instance_exists {
        return ModSyncStatus {
            instance_exists: false,
            ..Default::default()
        };
    }

    let manifest = ManagedModsManifest::load(&mods_dir);
    let manifest_by_slug: HashMap<String, String> = manifest
        .managed_files
        .iter()
        .map(|e| (e.slug.to_ascii_lowercase(), e.filename.to_ascii_lowercase()))
        .collect();
    let manifest_files: HashSet<String> = manifest
        .managed_files
        .iter()
        .map(|e| e.filename.to_ascii_lowercase())
        .collect();

    let existing_jars = list_jar_filenames(&mods_dir);
    let existing_lower: HashSet<String> = existing_jars
        .iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();

    let mut desired_lower: HashSet<String> = HashSet::new();
    let mut to_add = Vec::new();
    let mut to_update = Vec::new();
    let mut up_to_date_count = 0usize;

    for m in desired_mods {
        if !m.enabled {
            continue;
        }
        let safe_name = match sanitize_jar_filename(&m.filename) {
            Ok(n) => n,
            Err(_) => continue,
        };
        let target_lower = safe_name.to_ascii_lowercase();
        desired_lower.insert(target_lower.clone());

        let target_path = mods_dir.join(&safe_name);
        if target_path.exists() {
            let matches_sha = sha256_file_hex(&target_path)
                .map(|h| h.eq_ignore_ascii_case(&m.sha256))
                .unwrap_or(false);
            if matches_sha {
                up_to_date_count += 1;
            } else {
                to_update.push(m.display_name.clone());
            }
            continue;
        }

        let slug_lower = m.slug.to_ascii_lowercase();
        let has_manifest_old = manifest_by_slug
            .get(&slug_lower)
            .map(|prev| existing_lower.contains(prev))
            .unwrap_or(false);
        let prefixes = managed_prefixes_for_slug(&m.slug);
        let has_prefix_old = existing_jars.iter().any(|jar| {
            let jl = jar.to_ascii_lowercase();
            jl != target_lower && prefixes.iter().any(|p| jl.starts_with(p))
        });

        if has_manifest_old || has_prefix_old {
            to_update.push(m.display_name.clone());
        } else {
            to_add.push(m.display_name.clone());
        }
    }

    let mut to_remove = Vec::new();
    for jar in &existing_jars {
        let jl = jar.to_ascii_lowercase();
        if desired_lower.contains(&jl) {
            continue;
        }
        if manifest_files.contains(&jl) || is_known_managed_jar_name(jar) || is_mod_blocked(jar) {
            to_remove.push(jar.clone());
        }
    }

    ModSyncStatus {
        instance_exists: true,
        to_add,
        to_update,
        to_remove,
        up_to_date_count,
    }
}

/// Synchronizes `<mc_dir>/mods/` with the desired curated mod list:
/// - Downloads and strictly SHA-256 + SHA-512 verifies missing or updated jars atomically FIRST,
///   so transient network errors never delete a user's existing working mod jar.
/// - Removes obsolete, superseded, removed-from-catalog, and blocked managed jars (leaving custom user jars intact).
/// - Writes `.crp-managed-mods.json` to track installed managed files across optimizer updates.
pub fn sync_curated_mods(
    mc_dir: &Path,
    mods: &[CuratedMod],
) -> Result<ModSyncReport, ModInstallError> {
    let mods_dir = mc_dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| ModInstallError::Io(e.to_string()))?;

    let prev_status = inspect_instance_mod_sync(mc_dir, mods);
    let update_names: HashSet<String> = prev_status.to_update.iter().cloned().collect();

    let mut report = ModSyncReport::default();
    let client =
        build_strict_client(DOWNLOAD_ALLOWED_HOSTS, 60).map_err(|_| ModInstallError::Network)?;
    let mut managed_entries: Vec<ManagedModEntry> = Vec::new();
    let mut failed_slugs: HashSet<String> = HashSet::new();

    for m in mods {
        if !m.enabled {
            continue;
        }
        if is_mod_blocked(&m.slug)
            || is_mod_blocked(&m.display_name)
            || is_mod_blocked(&m.filename)
        {
            return Err(ModInstallError::BlockedMod(m.display_name.clone()));
        }
        if !is_allowed_https_url(&m.download_url, DOWNLOAD_ALLOWED_HOSTS) {
            report
                .errors
                .push(format!("{}: URL neautorizat.", m.display_name));
            failed_slugs.insert(m.slug.to_ascii_lowercase());
            continue;
        }

        let safe_name = match sanitize_jar_filename(&m.filename) {
            Ok(n) => n,
            Err(e) => {
                report.errors.push(format!("{}: {}", m.display_name, e));
                failed_slugs.insert(m.slug.to_ascii_lowercase());
                continue;
            }
        };

        let target_path = mods_dir.join(&safe_name);
        if target_path.exists() {
            if let Ok(existing) = fs::read(&target_path) {
                if verify_sha256_bytes(&existing, &m.sha256).is_ok()
                    && verify_sha512_bytes(&existing, &m.sha512).is_ok()
                {
                    remove_superseded_managed_jars(&mods_dir, &m.slug, &safe_name);
                    report
                        .unchanged
                        .push(format!("{} ({})", m.display_name, safe_name));
                    managed_entries.push(ManagedModEntry {
                        slug: m.slug.clone(),
                        filename: safe_name,
                        sha256: m.sha256.clone(),
                    });
                    continue;
                }
            }
        }

        if let Some(local_bytes) = find_verified_local_mod_bytes(m) {
            let tmp_path = mods_dir.join(format!("{}.tmp", safe_name));
            let write_res = fs::write(&tmp_path, &local_bytes).and_then(|()| {
                if target_path.exists() {
                    fs::remove_file(&target_path)?;
                }
                fs::rename(&tmp_path, &target_path)
            });
            if let Err(e) = write_res {
                let _ = fs::remove_file(&tmp_path);
                report.errors.push(format!("{}: {}", m.display_name, e));
                failed_slugs.insert(m.slug.to_ascii_lowercase());
            } else {
                remove_superseded_managed_jars(&mods_dir, &m.slug, &safe_name);
                let label = format!("{} ({})", m.display_name, safe_name);
                if update_names.contains(&m.display_name) {
                    report.updated.push(label);
                } else {
                    report.added.push(label);
                }
                managed_entries.push(ManagedModEntry {
                    slug: m.slug.clone(),
                    filename: safe_name,
                    sha256: m.sha256.clone(),
                });
            }
            continue;
        }

        match client.get(&m.download_url).send() {
            Ok(resp) if resp.status().is_success() => match resp.bytes() {
                Ok(bytes) => {
                    if verify_sha256_bytes(&bytes, &m.sha256).is_err()
                        || verify_sha512_bytes(&bytes, &m.sha512).is_err()
                    {
                        report.errors.push(format!(
                            "{}: verificarea SHA-256/SHA-512 a eșuat.",
                            m.display_name
                        ));
                        failed_slugs.insert(m.slug.to_ascii_lowercase());
                        continue;
                    }
                    if bytes.len() < 4 || &bytes[..4] != b"PK\x03\x04" {
                        report
                            .errors
                            .push(format!("{}: fișier .jar invalid.", m.display_name));
                        failed_slugs.insert(m.slug.to_ascii_lowercase());
                        continue;
                    }
                    let tmp_path = mods_dir.join(format!("{}.tmp", safe_name));
                    let write_res = fs::write(&tmp_path, &bytes).and_then(|()| {
                        if target_path.exists() {
                            fs::remove_file(&target_path)?;
                        }
                        fs::rename(&tmp_path, &target_path)
                    });
                    if let Err(e) = write_res {
                        let _ = fs::remove_file(&tmp_path);
                        report.errors.push(format!("{}: {}", m.display_name, e));
                        failed_slugs.insert(m.slug.to_ascii_lowercase());
                    } else {
                        remove_superseded_managed_jars(&mods_dir, &m.slug, &safe_name);
                        let label = format!("{} ({})", m.display_name, safe_name);
                        if update_names.contains(&m.display_name) {
                            report.updated.push(label);
                        } else {
                            report.added.push(label);
                        }
                        managed_entries.push(ManagedModEntry {
                            slug: m.slug.clone(),
                            filename: safe_name,
                            sha256: m.sha256.clone(),
                        });
                    }
                }
                Err(_) => {
                    report
                        .errors
                        .push(format!("{}: eroare la descărcare.", m.display_name));
                    failed_slugs.insert(m.slug.to_ascii_lowercase());
                }
            },
            _ => {
                report
                    .errors
                    .push(format!("{}: serverul nu a răspuns.", m.display_name));
                failed_slugs.insert(m.slug.to_ascii_lowercase());
            }
        }
    }

    // Remove retired, disabled, and blocked managed jars after downloads finish,
    // preserving the old version of any enabled mod whose replacement failed to download.
    for obsolete_name in &prev_status.to_remove {
        let lower = obsolete_name.to_ascii_lowercase();
        let belongs_to_failed = failed_slugs.iter().any(|slug| {
            managed_prefixes_for_slug(slug)
                .iter()
                .any(|p| lower.starts_with(p))
        });
        if belongs_to_failed {
            continue;
        }
        let path = mods_dir.join(obsolete_name);
        let is_regular_file = fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
        if is_regular_file {
            match fs::remove_file(&path) {
                Ok(()) => report.removed.push(obsolete_name.clone()),
                Err(e) => report
                    .errors
                    .push(format!("Nu s-a putut șterge {}: {}", obsolete_name, e)),
            }
        }
    }

    let manifest = ManagedModsManifest {
        schema_version: 1,
        optimizer_version: env!("CARGO_PKG_VERSION").to_string(),
        managed_files: managed_entries,
    };
    manifest.save(&mods_dir)?;

    Ok(report)
}

/// Downloads and strictly SHA-256 + SHA-512 verifies every selected pinned mod into `<mc_dir>/mods/`.
pub fn install_curated_mods(
    mc_dir: &Path,
    mods: &[CuratedMod],
) -> Result<ModInstallReport, ModInstallError> {
    let sync = sync_curated_mods(mc_dir, mods)?;
    let mut installed = sync.added;
    installed.extend(sync.updated);
    Ok(ModInstallReport {
        installed,
        skipped: sync.unchanged,
        errors: sync.errors,
    })
}

fn remove_superseded_managed_jars(mods_dir: &Path, slug: &str, keep_filename: &str) {
    let prefixes = managed_prefixes_for_slug(slug);
    if prefixes.is_empty() {
        return;
    }
    let Ok(entries) = fs::read_dir(mods_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if prefixes.iter().any(|p| lower.starts_with(p))
            && lower.ends_with(".jar")
            && !name.eq_ignore_ascii_case(keep_filename)
        {
            let _ = fs::remove_file(&path);
        }
    }
}

fn find_verified_local_mod_bytes(m: &CuratedMod) -> Option<Vec<u8>> {
    if m.slug != "crpoptimizerengine" {
        return None;
    }
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(env_path) = std::env::var("CRP_ENGINE_LOCAL_JAR") {
        if !env_path.trim().is_empty() {
            candidates.push(std::path::PathBuf::from(env_path));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(&m.filename));
            candidates.push(dir.join("mods").join(&m.filename));
        }
    }
    candidates.push(std::path::PathBuf::from(format!(
        "/home/vgamerv/CartierWorkspaces/Sources/crpoptimizerengine/build/libs/{}",
        m.filename
    )));

    for candidate in candidates {
        if let Ok(bytes) = fs::read(&candidate) {
            if bytes.len() >= 4
                && &bytes[..4] == b"PK\x03\x04"
                && verify_sha256_bytes(&bytes, &m.sha256).is_ok()
                && verify_sha512_bytes(&bytes, &m.sha512).is_ok()
            {
                return Some(bytes);
            }
        }
    }
    None
}

fn sanitize_jar_filename(raw: &str) -> Result<String, ModInstallError> {
    if raw.is_empty()
        || raw.contains("..")
        || raw.contains('/')
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control())
    {
        return Err(ModInstallError::Io("Nume de fișier .jar nesigur.".into()));
    }
    let name = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ModInstallError::Io("Nume de fișier .jar invalid.".into()))?;
    if name != raw || !name.to_ascii_lowercase().ends_with(".jar") {
        return Err(ModInstallError::Io("Nume de fișier .jar nesigur.".into()));
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_mod_list_has_20_verified_mods_and_excludes_blocked() {
        let mods = default_curated_mods();
        assert_eq!(mods.len(), 20);
        assert!(mods.iter().all(|m| m.slug != "c2me-fabric"));
        assert!(mods.iter().all(|m| m.slug != "placeholder-api"));
        assert!(mods.iter().all(|m| m.slug != "ixeris"));
        let crp = mods.iter().find(|m| m.slug == "crpoptimizerengine").unwrap();
        assert_eq!(crp.version_label, "1.0.3+mc26.3");
        assert_eq!(crp.filename, "crpoptimizerengine-1.0.3+mc26.3.jar");
        assert_eq!(
            crp.sha256,
            "067912004ec19021c84d7f83ae49317cd6c735a5316f75c276b2e93360910d34"
        );
        let fb = mods.iter().find(|m| m.slug == "fastboot26").unwrap();
        assert_eq!(fb.version_label, "1.0.4");
        assert_eq!(fb.filename, "fastboot26-1.0.4.jar");
        assert_eq!(
            fb.sha256,
            "a201d9f7b5628167afee88f6f9659d86b7c8f7ea6b07de38071e1fc253e7a9c3"
        );
        assert!(mods.iter().any(|m| m.slug == "rsls"));
        assert!(mods.iter().any(|m| m.slug == "cloth-config"));
        assert!(mods.iter().any(|m| m.slug == "fabric-api"));
        assert!(mods.iter().any(|m| m.slug == "scalablelux"));
        for m in &mods {
            assert!(!is_mod_blocked(&m.slug), "Blocked mod present: {}", m.slug);
            assert!(
                !is_mod_blocked(&m.display_name),
                "Blocked mod present: {}",
                m.display_name
            );
            assert!(
                !is_mod_blocked(&m.filename),
                "Blocked mod present: {}",
                m.filename
            );
            assert!(
                is_allowed_https_url(&m.download_url, DOWNLOAD_ALLOWED_HOSTS),
                "Untrusted URL: {}",
                m.download_url
            );
            assert_eq!(m.sha256.len(), 64);
            assert_eq!(m.sha512.len(), 128);
        }
        assert!(is_mod_blocked("ImmediatelyFast"));
        assert!(is_mod_blocked("immediatelyfast-1.3.0.jar"));
        assert!(is_mod_blocked("entityculling"));
        assert!(is_mod_blocked("EntityCulling-fabric.jar"));
        assert!(is_mod_blocked("ixeris"));
        assert!(is_mod_blocked("Ixeris-4.7.1+26.3-fabric.jar"));
    }

    #[test]
    fn ultra_low_profile_disables_optional_ui_mods_and_keeps_core_deps() {
        let low_ram_mods = curated_mods_for_system(4096);
        for dropped in [
            "debugify",
            "modmenu",
            "reeses-sodium-options",
            "language-reload",
        ] {
            let m = low_ram_mods.iter().find(|m| m.slug == dropped).unwrap();
            assert!(!m.enabled, "{} should be disabled on <= 4.5 GB", dropped);
        }
        for kept in [
            "crpoptimizerengine",
            "fastboot26",
            "cloth-config",
            "fabric-api",
            "scalablelux",
            "rsls",
        ] {
            let m = low_ram_mods.iter().find(|m| m.slug == kept).unwrap();
            assert!(m.enabled, "{} must stay enabled on UltraLow", kept);
        }

        let high_ram_mods = curated_mods_for_system(16384);
        assert!(high_ram_mods.iter().all(|m| m.enabled));
    }

    #[test]
    fn remove_superseded_managed_jars_keeps_current_and_unrelated_mods() {
        let dir = tempfile::tempdir().unwrap();
        let old_crp = dir.path().join("crppackoptimizer-1.4.0.jar");
        let old_eng = dir.path().join("crpengine-1.0.0+mc26.3.jar");
        let new_crp = dir.path().join("crpoptimizerengine-1.0.3+mc26.3.jar");
        let old_fb = dir.path().join("fastboot26-1.0.0.jar");
        let new_fb = dir.path().join("fastboot26-1.0.4.jar");
        let other = dir.path().join("sodium-fabric.jar");
        fs::write(&old_crp, b"old").unwrap();
        fs::write(&old_eng, b"old_eng").unwrap();
        fs::write(&new_crp, b"new").unwrap();
        fs::write(&old_fb, b"old_fb").unwrap();
        fs::write(&new_fb, b"new_fb").unwrap();
        fs::write(&other, b"other").unwrap();

        remove_superseded_managed_jars(dir.path(), "crpoptimizerengine", "crpoptimizerengine-1.0.3+mc26.3.jar");
        remove_superseded_managed_jars(dir.path(), "fastboot26", "fastboot26-1.0.4.jar");
        assert!(!old_crp.exists());
        assert!(!old_eng.exists());
        assert!(new_crp.exists());
        assert!(!old_fb.exists());
        assert!(new_fb.exists());
        assert!(other.exists());
    }

    #[test]
    fn sanitize_jar_filename_rejects_non_jar() {
        assert!(sanitize_jar_filename("sodium-fabric-0.9.4+mc26.3.jar").is_ok());
        assert!(sanitize_jar_filename("not_a_jar.exe").is_err());
        assert!(sanitize_jar_filename("../escape.jar").is_err());
        assert!(sanitize_jar_filename("dir/nested.jar").is_err());
    }

    #[test]
    fn inspect_and_sync_detects_added_updated_removed_and_preserves_user_mods() {
        let dir = tempfile::tempdir().unwrap();
        let mods_dir = dir.path().join("mods");
        fs::create_dir_all(&mods_dir).unwrap();

        fs::write(mods_dir.join("crppackoptimizer-1.4.0.jar"), b"old_crp").unwrap();
        fs::write(mods_dir.join("c2me-fabric-0.3.0.jar"), b"old_c2me").unwrap();
        fs::write(mods_dir.join("immediatelyfast-1.3.0.jar"), b"blocked").unwrap();
        fs::write(mods_dir.join("Ixeris-4.7.1+26.3-fabric.jar"), b"old_ixeris").unwrap();
        fs::write(mods_dir.join("old-retired-mod.jar"), b"retired").unwrap();
        fs::write(mods_dir.join("my-custom-minimap.jar"), b"user_mod").unwrap();

        let manifest = ManagedModsManifest {
            schema_version: 1,
            optimizer_version: "1.0.7".into(),
            managed_files: vec![
                ManagedModEntry {
                    slug: "crppackoptimizer".into(),
                    filename: "crppackoptimizer-1.4.0.jar".into(),
                    sha256: "0".repeat(64),
                },
                ManagedModEntry {
                    slug: "retired-mod".into(),
                    filename: "old-retired-mod.jar".into(),
                    sha256: "1".repeat(64),
                },
            ],
        };
        manifest.save(&mods_dir).unwrap();

        let desired = default_curated_mods();
        let status = inspect_instance_mod_sync(dir.path(), &desired);
        assert!(status.instance_exists);
        assert!(status.needs_sync());
        assert!(status.to_update.iter().any(|n| n == "CRP Optimizer Engine"));
        assert!(status.to_add.iter().any(|n| n == "Sodium"));
        assert!(status.to_remove.iter().any(|n| n == "crppackoptimizer-1.4.0.jar"));
        assert!(status.to_remove.iter().any(|n| n == "c2me-fabric-0.3.0.jar"));
        assert!(status.to_remove.iter().any(|n| n == "immediatelyfast-1.3.0.jar"));
        assert!(status.to_remove.iter().any(|n| n == "Ixeris-4.7.1+26.3-fabric.jar"));
        assert!(status.to_remove.iter().any(|n| n == "old-retired-mod.jar"));
        assert!(!status.to_remove.iter().any(|n| n == "my-custom-minimap.jar"));
        assert!(status.summary_ro().contains("De sincronizat:"));
    }

    #[test]
    fn manifest_roundtrip_tracks_managed_files_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let mods_dir = dir.path().join("mods");
        let manifest = ManagedModsManifest {
            schema_version: 1,
            optimizer_version: "1.0.15".into(),
            managed_files: vec![ManagedModEntry {
                slug: "fastboot26".into(),
                filename: "fastboot26-1.0.3.jar".into(),
                sha256: "cd631a3427e33a9777c510ce1e38d4096f7b891cc910eeebf420f5a0c8b38162".into(),
            }],
        };
        manifest.save(&mods_dir).unwrap();
        let loaded = ManagedModsManifest::load(&mods_dir);
        assert_eq!(loaded, manifest);
    }

    #[test]
    fn sync_curated_mods_installs_verified_crpoptimizerengine_and_removes_legacy_mods() {
        let built = Path::new("/home/vgamerv/CartierWorkspaces/Sources/crpoptimizerengine/build/libs/crpoptimizerengine-1.0.3+mc26.3.jar");
        if !built.is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mods_dir = dir.path().join("mods");
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(mods_dir.join("crppackoptimizer-1.4.10.jar"), b"legacy").unwrap();
        fs::write(mods_dir.join("crpengine-1.0.0+mc26.3.jar"), b"legacy_engine").unwrap();

        let only_engine: Vec<CuratedMod> = default_curated_mods()
            .into_iter()
            .filter(|m| m.slug == "crpoptimizerengine")
            .collect();
        let report = sync_curated_mods(dir.path(), &only_engine).unwrap();
        assert!(report.errors.is_empty(), "Unexpected errors: {:?}", report.errors);
        assert!(mods_dir.join("crpoptimizerengine-1.0.3+mc26.3.jar").is_file());
        assert!(!mods_dir.join("crppackoptimizer-1.4.10.jar").exists());
        assert!(!mods_dir.join("crpengine-1.0.0+mc26.3.jar").exists());
    }
}
