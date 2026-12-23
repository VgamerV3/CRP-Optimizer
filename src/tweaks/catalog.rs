use serde::{Deserialize, Serialize};

use crate::system::{GpuVendor, SystemInfo};
use crate::tweaks::ops::c_drive_free_gb;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetOs {
    WindowsOnly,
    LinuxOnly,
    CrossPlatform,
}

impl TargetOs {
    pub fn matches_os(self, is_windows: bool, is_linux: bool) -> bool {
        match self {
            TargetOs::WindowsOnly => is_windows,
            TargetOs::LinuxOnly => is_linux,
            TargetOs::CrossPlatform => true,
        }
    }

    pub fn matches_current_os(self) -> bool {
        self.matches_os(cfg!(windows), cfg!(target_os = "linux"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TweakCategory {
    MemoryAndStorage,
    GraphicsAndGaming,
    NetworkAndLatency,
    VisualsAndUi,
    PrivacyAndTracking,
    ServicesAndSystem,
    Nvidia,
    Linux,
}

impl TweakCategory {
    pub const ALL: &'static [TweakCategory] = &[
        TweakCategory::GraphicsAndGaming,
        TweakCategory::MemoryAndStorage,
        TweakCategory::NetworkAndLatency,
        TweakCategory::VisualsAndUi,
        TweakCategory::PrivacyAndTracking,
        TweakCategory::ServicesAndSystem,
        TweakCategory::Nvidia,
    ];

    pub const LINUX_ALL: &'static [TweakCategory] = &[TweakCategory::Linux];

    pub fn for_current_os() -> &'static [TweakCategory] {
        if cfg!(target_os = "linux") {
            Self::LINUX_ALL
        } else {
            Self::ALL
        }
    }

    pub fn label_ro(&self) -> &'static str {
        match self {
            TweakCategory::GraphicsAndGaming => "Grafica si Gaming",
            TweakCategory::MemoryAndStorage => "Memorie si Stocare",
            TweakCategory::NetworkAndLatency => "Retea si Latenta",
            TweakCategory::VisualsAndUi => "Interfata si Efecte",
            TweakCategory::PrivacyAndTracking => "Confidentialitate",
            TweakCategory::ServicesAndSystem => "Servicii si Sistem",
            TweakCategory::Nvidia => "NVIDIA",
            TweakCategory::Linux => "Linux si GPU",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Safe,
    Moderate,
    Caution,
}

impl RiskLevel {
    pub fn label_ro(&self) -> &'static str {
        match self {
            RiskLevel::Safe => "Sigur",
            RiskLevel::Moderate => "Moderat",
            RiskLevel::Caution => "Atentie",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TweakDef {
    pub id: &'static str,
    pub name_ro: &'static str,
    pub description_ro: &'static str,
    pub category: TweakCategory,
    pub risk: RiskLevel,
    pub recommended: bool,
    pub warning_ro: Option<&'static str>,
    pub target_os: TargetOs,
}

/// Calculates an adaptive C:\pagefile.sys (initial_mb, max_mb) sizing from host RAM
/// and free space on C:. Returns `None` when free space is below 12 GiB.
pub fn compute_recommended_pagefile_mb(total_ram_mb: u64, free_c_gb: u64) -> Option<(u64, u64)> {
    if free_c_gb < 12 {
        return None;
    }

    let (base_init, base_max) = if total_ram_mb <= 4_608 {
        (4096, 4096)
    } else if total_ram_mb <= 6_144 {
        (6144, 6144)
    } else if total_ram_mb <= 9_216 {
        (8192, 8192)
    } else if total_ram_mb <= 18_432 {
        (8192, 12288)
    } else if total_ram_mb <= 36_864 {
        (8192, 8192)
    } else {
        (4096, 8192)
    };

    // Cap pagefile growth at 25% of free C: space (rounded down to GiB), with a 4096 MB floor.
    let max_safe_mb = (free_c_gb / 4).saturating_mul(1024).max(4096);
    let max_mb = base_max.min(max_safe_mb).max(4096);
    let init_mb = base_init.min(max_mb).max(4096);
    Some((init_mb, max_mb))
}

impl TweakDef {
    /// Checks if this tweak is applicable to the detected machine hardware.
    pub fn applicability(&self, sys: &SystemInfo) -> (bool, Option<&'static str>) {
        match self.id {
            "defender_minecraft_exclusions" => (
                false,
                Some("Dezactivat din motive de securitate (disponibil doar pentru revenirea backup-urilor vechi)."),
            ),
            "linux_gamemoderun_wrapper" => {
                let avail = sys
                    .linux_diag
                    .as_ref()
                    .map(|d| d.gamemode_available)
                    .unwrap_or(false);
                if avail {
                    (true, None)
                } else {
                    (
                        false,
                        Some("Pachetul Feral GameMode (gamemoderun) nu este instalat. Instalează 'gamemode' din managerul de pachete (pacman / apt / dnf)."),
                    )
                }
            }
            "linux_prime_offload" => {
                let vendor = sys
                    .linux_diag
                    .as_ref()
                    .and_then(|d| d.discrete_gpu_vendor)
                    .or_else(|| {
                        if matches!(sys.gpu_vendor, GpuVendor::Nvidia | GpuVendor::Amd) {
                            Some(sys.gpu_vendor)
                        } else {
                            None
                        }
                    });
                if vendor.is_some() {
                    (true, None)
                } else {
                    (
                        false,
                        Some("Disponibil pentru sisteme Linux cu GPU dedicat NVIDIA sau AMD."),
                    )
                }
            }
            "linux_xwayland_stability" | "linux_native_wayland" => {
                let is_wayland = sys
                    .linux_diag
                    .as_ref()
                    .map(|d| d.session_type.eq_ignore_ascii_case("wayland"))
                    .unwrap_or(false);
                if is_wayland {
                    (true, None)
                } else {
                    (
                        false,
                        Some("Disponibil doar în sesiunile grafice Wayland (sesiunea curentă este X11)."),
                    )
                }
            }
            "disable_nvidia_telemetry" | "enhance_nvidia_privacy" => {
                if sys.gpu_vendor == GpuVendor::Nvidia {
                    (true, None)
                } else {
                    (
                        false,
                        Some("Disponibil doar pentru sisteme cu placa video NVIDIA."),
                    )
                }
            }
            "disable_touch_settings" => {
                if sys.has_touchscreen {
                    (
                        false,
                        Some("Ecran tactil detectat - optimizarea a fost sărită automat pentru a nu afecta touch-ul."),
                    )
                } else {
                    (true, None)
                }
            }
            "fixed_pagefile_4gb" => {
                if compute_recommended_pagefile_mb(sys.total_ram_mb, c_drive_free_gb()).is_some() {
                    (true, None)
                } else {
                    (
                        false,
                        Some("Necesită cel puțin 12 GB liberi pe discul C: pentru configurarea sigură a pagefile-ului."),
                    )
                }
            }
            _ => (true, None),
        }
    }
}

pub fn all_tweaks_unfiltered() -> Vec<TweakDef> {
    vec![
        // --- Memory & Storage ---
        TweakDef {
            id: "memory_paging",
            name_ro: "Optimizare paginare memorie RAM",
            description_ro: "Adapteaza managementul memoriei virtuale in functie de RAM-ul sistemului (nu dezactiveaza niciodata pagefile-ul; pe 16 GB+ pastreaza nucleul sistemului in RAM).",
            category: TweakCategory::MemoryAndStorage,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "modern_memory_mgmt",
            name_ro: "Management modern al memoriei Windows",
            description_ro: "Oprește serviciul SysMain (Superfetch) și preîncărcarea agresivă pe sisteme cu <= 6 GB RAM sau 16 GB+ RAM pentru a elibera memorie și I/O, păstrând activă compresia memoriei Windows (MMAgent).",
            category: TweakCategory::MemoryAndStorage,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "fixed_pagefile_4gb",
            name_ro: "Pagefile optimizat (calculat automat după hardware)",
            description_ro: "Configurează dimensiunea optimă a fișierului de paginare C:\\pagefile.sys în funcție de memoria RAM și spațiul liber pe C: pentru a elimina blocajele de redimensionare și crash-urile OOM pe orice sistem (4 GB - 64+ GB RAM).",
            category: TweakCategory::MemoryAndStorage,
            risk: RiskLevel::Moderate,
            recommended: true,
            warning_ro: Some("Moderat: necesită repornire PC. Dimensiunea este calculată automat și limitată la cel mult 25% din spațiul liber de pe C:. Complet reversibil la valorile originale."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "storage_memory_opt",
            name_ro: "Optimizare stocare si acces NTFS",
            description_ro: "Activeaza NTFS disablelastaccess si elimina scrierile inutile de tip prefetch pentru a reduce incarcarea SSD-ului in timpul jocului.",
            category: TweakCategory::MemoryAndStorage,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },

        // --- Graphics & Gaming ---
        TweakDef {
            id: "optimize_fps_input_lag",
            name_ro: "Optimizare FPS si reducere input lag",
            description_ro: "Activeaza Windows Game Mode, configureaza prioritatea MMCSS pentru jocuri (GPU Priority 8, Priority 6) si reduce limitarea de consum pentru procesele de gaming.",
            category: TweakCategory::GraphicsAndGaming,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_graphics_latency",
            name_ro: "Optimizare latenta prezentare grafica",
            description_ro: "Dezactiveaza inregistrarea in fundal GameDVR / Xbox Game Bar si optimizeaza modul fullscreen DXGI pentru frame-time mai stabil.",
            category: TweakCategory::GraphicsAndGaming,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "java_fullscreen_bypass",
            name_ro: "Bypass DWM Fullscreen & DPI pentru Java (javaw.exe)",
            description_ro: "Setează DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE în AppCompatFlags\\Layers pentru javaw.exe astfel încât Minecraft în fullscreen să ocolească compoziția DWM pentru FPS mai mare și input lag mai mic.",
            category: TweakCategory::GraphicsAndGaming,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_gamebar_presence_writer",
            name_ro: "Dezactivare GameBarPresenceWriter (activare COM)",
            description_ro: "Oprește activarea automată COM a GameBarPresenceWriter și panoul de pornire Game Bar pentru a elimina consumul ascuns de RAM și micro-blocajele.",
            category: TweakCategory::GraphicsAndGaming,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_msi_interrupts",
            name_ro: "Optimizare intreruperi MSI (GPU si placa de retea)",
            description_ro: "Activeaza Message Signaled Interrupts (MSI) pentru placa video si adaptoarele de retea PCI compatibile pentru latenta mai mica.",
            category: TweakCategory::GraphicsAndGaming,
            risk: RiskLevel::Caution,
            recommended: false,
            warning_ro: Some("Atentie: necesita repornire PC. Pe sisteme foarte vechi cu drivere neactualizate poate necesita revenire la setarile originale."),
            target_os: TargetOs::WindowsOnly,
        },

        // --- Network & Latency ---
        TweakDef {
            id: "optimize_tcp_nodelay_ack",
            name_ro: "Dezactivare Nagle și Delayed ACK (TCPNoDelay)",
            description_ro: "Configurează TcpAckFrequency=1, TCPNoDelay=1 și TcpDelAckTicks=0 pe interfețele IPv4 active pentru a elimina întârzierile de 40-200 ms la pachetele mici de joc și voice chat.",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_wifi_nic_power_latency",
            name_ro: "Dezactivare moduri economisire NIC / Wi-Fi (EEE, PSM, SMPS)",
            description_ro: "Dezactivează economisirea agresivă pe adaptoarele Ethernet și Wi-Fi compatibile (EEE, Green Ethernet, ULP, uAPSD, MIMO SMPS) strict unde driverul expune parametrul în Ndi\\params, eliminând vârfurile de latență.",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_tcp_stack_autotuning",
            name_ro: "Optimizare stivă TCP Windows (Auto-Tuning, RSS, RSC Off)",
            description_ro: "Configurează netsh int tcp (autotuninglevel=normal, rss=enabled, rsc=disabled) pentru a elimina vârfurile de 15-50 ms cauzate de RSC pe Wi-Fi, fără a modifica ECN (sigur pentru Digi PPPoE).",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_smb",
            name_ro: "Optimizare protocol SMB",
            description_ro: "Optimizeaza parametrii LanmanServer si LanmanWorkstation pentru transferuri de retea fara limitari artificiale de banda.",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_dynamic_interrupt_steering",
            name_ro: "Dezactivare Dynamic Interrupt Steering",
            description_ro: "Dezactiveaza moderarea intreruperilor pe adaptoarele de retea suportate pentru raspuns mai rapid al pachetelor de joc.",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Moderate,
            recommended: false,
            warning_ro: Some("Moderat: poate creste foarte usor utilizarea CPU pe conexiuni Gigabit la descarcari masive."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "maximize_nic_buffers",
            name_ro: "Optimizare buffer Receive (NIC, maxim 1024 fără TX bufferbloat)",
            description_ro: "Crește *ReceiveBuffers până la min(maxim driver, 1024) pentru a preveni pierderea pachetelor fără a mări *TransmitBuffers (evită bufferbloat-ul local +5-35 ms pe voice chat și joc).",
            category: TweakCategory::NetworkAndLatency,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },

        // --- Visuals & UI ---
        TweakDef {
            id: "visual_effects_performance",
            name_ro: "Efecte vizuale pentru performanta",
            description_ro: "Dezactiveaza animatiile lente ale ferestrelor si umbrele grele, pastrand fonturile clare (ClearType) si miniaturile imaginilor.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_transparency",
            name_ro: "Dezactivare transparenta Windows",
            description_ro: "Opreste efectele de transparenta Acrylic/Mica din bara de activitati si ferestre pentru a elibera resurse GPU.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_lock_screen_blur",
            name_ro: "Dezactivare blur pe ecranul de blocare",
            description_ro: "Elimina efectul de blur Acrylic de pe ecranul de autentificare Windows pentru pornire mai rapida.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_explorer",
            name_ro: "Optimizare Windows Explorer",
            description_ro: "Reduce intarzierea meniurilor (MenuShowDelay 20ms), deschide Explorer direct in This PC si ascunde reclamele furnizorilor cloud.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_shortcut_suffix",
            name_ro: "Eliminare sufix \"- Shortcut\" la scurtaturi",
            description_ro: "Elimina adaugarea automata a textului \"- Shortcut\" atunci cand creezi scurtaturi noi pe desktop sau in foldere.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_jpeg_wallpaper",
            name_ro: "Calitate maxima JPEG pentru fundal (100%)",
            description_ro: "Seteaza JPEGImportQuality la 100 astfel incat Windows sa nu mai comprime agresiv imaginile de fundal.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_live_tiles",
            name_ro: "Dezactivare Live Tiles",
            description_ro: "Opreste actualizarile in fundal ale placilor animate (Live Tiles) din meniul Start.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_my_people",
            name_ro: "Dezactivare bara My People",
            description_ro: "Ascunde si dezactiveaza modulul My People din bara de activitati Windows.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_widgets_news",
            name_ro: "Dezactivare Widgets și News & Interests (Windows 10/11)",
            description_ro: "Oprește panoul Windows Widgets / News & Interests (WebView2 în fundal) eliberând 150-300 MB RAM pe sistemele cu memorie limitată.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_focus_assist",
            name_ro: "Dezactivare Windows Focus Assist",
            description_ro: "Dezactiveaza regulile automate Focus Assist / Quiet Hours care pot intrerupe sau ascunde alerte in timpul jocului.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_sticky_keys",
            name_ro: "Dezactivare Sticky Keys",
            description_ro: "Opreste fereastra pop-up Sticky Keys atunci cand apesi rapid tasta Shift de 5 ori in Minecraft.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_ease_of_access",
            name_ro: "Dezactivare ferestre pop-up Taste Accesibilitate",
            description_ro: "Dezactiveaza doar declansarea accidentala din taste pentru Filter Keys, Toggle Keys si Mouse Keys, fara a afecta cititoarele de ecran.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_action_center",
            name_ro: "Dezactivare Action Center",
            description_ro: "Ascunde panoul Action Center din bara de activitati printr-o politica HKCU reversibila.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Caution,
            recommended: false,
            warning_ro: Some("Atentie: ascunde centrul de notificari si butoanele rapide din bara de jos pana la revenire."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_notifications",
            name_ro: "Dezactivare notificari Toast Windows",
            description_ro: "Opreste notificarile pop-up Windows in timpul sesiunilor de joc.",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Moderate,
            recommended: false,
            warning_ro: Some("Moderat: nu vei mai primi notificari desktop de la aplicatii Windows cat timp este activ."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_touch_settings",
            name_ro: "Dezactivare feedback si servicii Touch",
            description_ro: "Dezactiveaza feedback-ul tactil inutil pe desktop-uri si laptopuri fara touchscreen (se sare automat daca ai ecran tactil).",
            category: TweakCategory::VisualsAndUi,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },

        // --- Privacy & Tracking ---
        TweakDef {
            id: "reduce_ads_tracking",
            name_ro: "Reducere reclame si urmarire Windows",
            description_ro: "Dezactiveaza Advertising ID, sugestiile de aplicatii din ContentDeliveryManager si experientele personalizate bazate pe telemetrie.",
            category: TweakCategory::PrivacyAndTracking,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "reduce_device_tracking",
            name_ro: "Reducere telemetrie si diagnosticare dispozitiv",
            description_ro: "Dezactiveaza serviciile DiagTrack si dmwappushservice, seteaza telemetria Windows la minim si opreste cererile de feedback.",
            category: TweakCategory::PrivacyAndTracking,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "unlock_eu_privacy_mode",
            name_ro: "Activare mod confidentialitate UE (fara Bing/Web Search)",
            description_ro: "Dezactiveaza cautarea web Bing in meniul Start, sugestiile din caseta de cautare si functiile Cortana/Widget-uri promotionale.",
            category: TweakCategory::PrivacyAndTracking,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },

        // --- Services & System ---
        TweakDef {
            id: "disable_safe_services",
            name_ro: "Dezactivare servicii Windows neesentiale sigure",
            description_ro: "Dezactiveaza o lista stricta de servicii nefolosite in gaming (MapsBroker, WerSvc, RetailDemo, WalletService, RemoteRegistry, WMPNetworkSvc) cu backup complet.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_fax",
            name_ro: "Dezactivare serviciu Fax",
            description_ro: "Dezactiveaza serviciul Windows Fax neutilizat pe sistemele moderne.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_print_spooler",
            name_ro: "Dezactivare Print Spooler (Imprimante)",
            description_ro: "Opreste serviciul Print Spooler daca nu folosesti nicio imprimanta sau imprimanta PDF pe acest PC.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Caution,
            recommended: false,
            warning_ro: Some("Atentie: imprimantele fizice si Microsoft Print to PDF nu vor functiona cat timp aceasta optiune este activa."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_homegroup",
            name_ro: "Dezactivare servicii HomeGroup",
            description_ro: "Dezactiveaza serviciile vechi HomeGroupListener si HomeGroupProvider daca sunt prezente pe sistem.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_mobility_center",
            name_ro: "Dezactivare Windows Mobility Center",
            description_ro: "Dezactiveaza utilitarul vechi Windows Mobility Center prin politica de sistem reversibila.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: false,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_onedrive",
            name_ro: "Oprire OneDrive in fundal si la pornire",
            description_ro: "Opreste procesul OneDrive si dezactiveaza pornirea automata pentru a elimina lag-ul de retea si disc. NU sterge niciun fisier personal.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Moderate,
            recommended: false,
            warning_ro: Some("Moderat: sincronizarea automata OneDrive va fi oprita pana la revenire. Fisierele tale raman intacte."),
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "optimize_browser_background",
            name_ro: "Optimizare browsere in fundal (Chrome, Edge, Brave)",
            description_ro: "Dezactiveaza rularea in fundal si Startup Boost dupa inchiderea ferestrelor pentru Chrome, Edge si Brave.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_background_uwp_apps",
            name_ro: "Oprire aplicații UWP în fundal",
            description_ro: "Dezactivează rularea automată în fundal a aplicațiilor Microsoft Store (UWP) pentru a elibera RAM și CPU pe sisteme cu 4-8 GB RAM.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "disable_auto_updates",
            name_ro: "Dezactivare actualizari automate Windows",
            description_ro: "Seteaza Windows Update in modul manual pentru a preveni descarcarile si repornirile bruste in timpul jocului.",
            category: TweakCategory::ServicesAndSystem,
            risk: RiskLevel::Caution,
            recommended: false,
            warning_ro: Some("Atentie: actualizarile de securitate Windows nu se vor mai instala automat. Recomandam sa revii din cand in cand pentru update-uri de securitate."),
            target_os: TargetOs::WindowsOnly,
        },

        // --- NVIDIA ---
        TweakDef {
            id: "disable_nvidia_telemetry",
            name_ro: "Dezactivare componente telemetrie NVIDIA",
            description_ro: "Dezactiveaza serviciul NvTelemetryContainer si task-urile programate de raportare NVIDIA.",
            category: TweakCategory::Nvidia,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },
        TweakDef {
            id: "enhance_nvidia_privacy",
            name_ro: "Imbunatatire confidentialitate NVIDIA",
            description_ro: "Dezactiveaza colectarea de date de utilizare si consimtamantul de telemetrie din registrii driverului NVIDIA.",
            category: TweakCategory::Nvidia,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::WindowsOnly,
        },

        // --- Linux (zero-root, user-space, fully reversible) ---
        TweakDef {
            id: "linux_gamemoderun_wrapper",
            name_ro: "Wrapper Feral GameMode (gamemoderun) per-instanță",
            description_ro: "Activează lansarea instanței 'crpoptimizer' prin Feral gamemoderun (CPU governor, I/O și prioritate optimizate fără privilegii root). Detectat automat.",
            category: TweakCategory::Linux,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::LinuxOnly,
        },
        TweakDef {
            id: "linux_prime_offload",
            name_ro: "PRIME Offload pe GPU dedicat (NVIDIA / AMD)",
            description_ro: "Forțează randarea Minecraft pe placa video dedicată per-instanță (__NV_PRIME_RENDER_OFFLOAD=1 / __GLX_VENDOR_LIBRARY_NAME=nvidia / __VK_LAYER_NV_optimus=NVIDIA_only pentru NVIDIA sau DRI_PRIME=1 pentru AMD).",
            category: TweakCategory::Linux,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::LinuxOnly,
        },
        TweakDef {
            id: "linux_shader_cache_threaded_gl",
            name_ro: "Cache shader persistent și Threaded OpenGL",
            description_ro: "Activează optimizări multi-thread OpenGL și cache persistent de shadere per-instanță (__GL_THREADED_OPTIMIZATIONS=1 + ~/.cache/CRP-Optimizer/glcache pe NVIDIA; mesa_glthread=true + MESA_SHADER_CACHE_MAX_SIZE=4G pe AMD/Intel Mesa).",
            category: TweakCategory::Linux,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::LinuxOnly,
        },
        TweakDef {
            id: "linux_xwayland_stability",
            name_ro: "Stabilitate XWayland implicită (recomandat pentru LWJGL 3)",
            description_ro: "Rulează Minecraft prin XWayland (unset WAYLAND_DISPLAY / XDG_SESSION_TYPE=x11) pentru compatibilitate maximă cu LWJGL 3, cursor capture și fullscreen pe Wayland.",
            category: TweakCategory::Linux,
            risk: RiskLevel::Safe,
            recommended: true,
            warning_ro: None,
            target_os: TargetOs::LinuxOnly,
        },
        TweakDef {
            id: "linux_native_wayland",
            name_ro: "Mod nativ Wayland (opțional / experimental)",
            description_ro: "Încearcă rularea Minecraft nativ pe Wayland (XDG_SESSION_TYPE=wayland). Dezactivează opțiunea XWayland implicită dacă vrei scaling fracțional nativ.",
            category: TweakCategory::Linux,
            risk: RiskLevel::Moderate,
            recommended: false,
            warning_ro: Some("Opțional: unele versiuni GLFW/LWJGL pot avea probleme cu captura mouse-ului pe Wayland nativ. Revenire cu 1 click."),
            target_os: TargetOs::LinuxOnly,
        },
    ]
}

pub fn tweaks_for_os(is_windows: bool, is_linux: bool) -> Vec<TweakDef> {
    all_tweaks_unfiltered()
        .into_iter()
        .filter(|t| t.target_os.matches_os(is_windows, is_linux))
        .collect()
}

pub fn all_tweaks() -> Vec<TweakDef> {
    tweaks_for_os(cfg!(windows), cfg!(target_os = "linux"))
}
