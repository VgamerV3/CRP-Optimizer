use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use egui::{
    Align, Color32, FontId, Layout, Margin, Pos2, Rect, RichText, Rounding, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::auth::{
    clear_session, fetch_account_devices, has_different_hardware, is_local_device, load_session,
    poll_device_auth, revoke_auth, save_session, send_telemetry, start_device_auth, AccountDevice,
    AuthError, DeviceAuthStart, LoopbackAuthListener, LoopbackOutcome, PollResult, StoredSession,
    TelemetryPayload, MANUAL_AUTH_URL,
};
use crate::backup::{create_system_restore_point, BackupState};
use crate::gamemode::{CloseCandidate, GameModeController, GameModeReport};
use crate::minecraft::cleaner::{
    execute_clean, format_bytes_human, scan_cleanable, CleanCategory, CleanPreview,
};
use crate::minecraft::instances::register_crpoptimizer_instance;
use crate::minecraft::java::{
    build_jvm_args_for_profile, compute_recommended_ram_mb, download_and_install_temurin_25,
    enable_high_perf_gpu_for_java, find_installed_temurin_25, GcMode,
};
use crate::minecraft::launchers::{detect_launchers, DetectedLauncher, EnvRoots, CRP_INSTANCE_NAME};
use crate::minecraft::mods::{
    curated_mods_for_ultra_low, fetch_fabric_loader_profile_json, inspect_instance_mod_sync,
    install_curated_mods, sync_curated_mods, CuratedMod, ModSyncStatus, TARGET_FABRIC_LOADER,
    TARGET_MC_VERSION,
};
use crate::minecraft::presets::{
    apply_minecraft_presets_for_system_with_resolution, apply_world_resolution_config,
    format_world_resolution_scale, read_world_resolution_from_mc_dir,
    recommended_preset_for_system, restore_minecraft_presets, PresetTier, WorldResolutionConfig,
    WorldResolutionMode,
};
use crate::paths::AppPaths;
use crate::prefs::UserPrefs;
use crate::security::{
    is_allowed_https_url, CARTIER_ALLOWED_HOSTS, DOWNLOAD_ALLOWED_HOSTS, DRIVER_ALLOWED_HOSTS,
};
use crate::system::drivers::{
    check_all_gpu_drivers, consume_driver_batch_result, download_driver_package,
    driver_result_file, is_intel_sodium_incompatible, manual_portal_for_vendor,
    spawn_detached_driver_job, DriverBatchJob, DriverBatchOutcome, DriverCheckStatus,
    DriverInstallTask, DriverPackage, GpuDriverReport,
};
use crate::system::SystemInfo;
use crate::tweaks::catalog::{all_tweaks, compute_recommended_pagefile_mb, RiskLevel, TweakCategory};
use crate::tweaks::ops::c_drive_free_gb;
use crate::tweaks::{
    apply_all_applicable, apply_all_recommended, apply_tweak, full_revert_with_receipt,
    revert_tweak,
};
use crate::ui::onboarding::{
    can_perform_modifications, render_login_gate, render_onboarding_presentation, LoginGateAction,
    LoginGateView, OnboardingAction, OnboardingState, OnboardingView, TERMS_AND_LIABILITY_TEXT,
};
use crate::ui::theme::{
    apply_cartier_theme, badge_pill, display_text, load_brand_texture, paint_night_field,
    pixel_button, pixel_button_sized, slot_tile, tip_card, warning_tip_card, BadgeTone,
    PixelBtnKind, CYAN, EDGE_TOP, GROUND, GROUND_2, INK, INK_2, INK_3, LINE, LINE_STRONG,
    PANEL, PANEL_2, SUCCESS, VIOLET, VIOLET_2, WARNING,
};
use crate::ui::world_preview::{
    decode_preview_source, fillrate_savings_info_ro, generate_scaled_preview_color_image,
    PreviewSource,
};
use crate::updater::{
    check_for_updates, download_verify_and_stage_update, UpdateInfo,
};
#[cfg(not(target_os = "linux"))]
use crate::updater::launch_windows_installer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Home,
    WindowsTweaks,
    Minecraft,
    GameMode,
    Cleaner,
    Settings,
}

impl NavTab {
    const ALL: &'static [NavTab] = &[
        NavTab::Home,
        NavTab::WindowsTweaks,
        NavTab::Minecraft,
        NavTab::GameMode,
        NavTab::Cleaner,
        NavTab::Settings,
    ];

    fn label_ro(&self) -> &'static str {
        match self {
            NavTab::Home => "1. Acasă & Pași",
            NavTab::WindowsTweaks => {
                if cfg!(target_os = "linux") {
                    "2. Optimizări Linux"
                } else {
                    "2. Optimizări Windows"
                }
            }
            NavTab::Minecraft => "3. Minecraft & Moduri",
            NavTab::GameMode => "4. Game Mode",
            NavTab::Cleaner => "5. Curățare Sigură",
            NavTab::Settings => "6. Cont & Setări",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadinessState {
    Unconfigured,
    Partial,
    Ready,
}

impl ReadinessState {
    fn label_ro(&self) -> &'static str {
        match self {
            ReadinessState::Unconfigured => "Neconfigurat",
            ReadinessState::Partial => "Parțial optimizat",
            ReadinessState::Ready => "Gata de Cartier RP",
        }
    }

    fn badge_tone(&self) -> BadgeTone {
        match self {
            ReadinessState::Unconfigured => BadgeTone::Muted,
            ReadinessState::Partial => BadgeTone::Warning,
            ReadinessState::Ready => BadgeTone::Success,
        }
    }
}

struct AutoSetupResult {
    backup_state: BackupState,
    installed_javaw: Option<PathBuf>,
    java_release_label: String,
    ram_mb: u64,
    gc_mode: GcMode,
    preset_tier: PresetTier,
    summary_lines: Vec<String>,
    warnings: Vec<String>,
}

struct SingleLauncherInstallResult {
    backup_state: BackupState,
    installed_javaw: Option<PathBuf>,
    java_release_label: String,
    summary_lines: Vec<String>,
    warnings: Vec<String>,
    world_res_saved: bool,
}

enum BgEvent {
    AuthStarted {
        generation: u64,
        result: Result<DeviceAuthStart, String>,
    },
    AuthPolled {
        generation: u64,
        manual: bool,
        result: Result<PollResult, String>,
    },
    AuthLoopbackCallback {
        generation: u64,
        outcome: LoopbackOutcome,
    },
    SessionRevoked(String),
    TelemetrySent,
    AccountDevicesLoaded(Result<Vec<AccountDevice>, String>),
    AutoSetupProgress {
        step: u8,
        total: u8,
        label: String,
    },
    AutoSetupFinished(AutoSetupResult),
    DriversChecked(Vec<GpuDriverReport>),
    DriverInstallProgress {
        adapter_name: String,
        message: String,
        fraction: f32,
    },
    DriverHandoffReady {
        job: DriverBatchJob,
        backup_state: Option<BackupState>,
        installed_javaw: Option<PathBuf>,
        java_release_label: Option<String>,
        ram_mb: Option<u64>,
        gc_mode: Option<GcMode>,
        preset_tier: Option<PresetTier>,
    },
    DriverInstallFailed {
        adapter_name: String,
        error: String,
    },
    RestorePointDone(Result<String, String>),
    JavaInstalled(Result<(PathBuf, String), String>),
    FabricInstalled {
        backup_state: BackupState,
        result: Result<String, String>,
    },
    ModsInstalled(Result<String, String>),
    ModsSynced(Result<String, String>),
    SingleLauncherInstallFinished(SingleLauncherInstallResult),
    UpdateChecked {
        result: Result<Option<UpdateInfo>, String>,
        manual: bool,
    },
    UpdateReadyToInstall(Result<PathBuf, String>),
}

pub struct OptimizerApp {
    paths: AppPaths,
    sys_info: SystemInfo,
    backup_state: BackupState,
    active_tab: NavTab,
    brand_texture: Option<TextureHandle>,

    // Auth, terms & onboarding gates
    session: Option<StoredSession>,
    session_notice: Option<String>,
    onboarding_state: OnboardingState,
    terms_checkbox: bool,
    onboarding_step: usize,
    onboarding_hw_ack: bool,
    pending_auth: Option<DeviceAuthStart>,
    auth_listener: Option<LoopbackAuthListener>,
    auth_generation: u64,
    last_poll_at: Option<Instant>,
    poll_in_flight: bool,
    consent_checkbox: bool,

    // Multi-device & hardware-change tracking
    account_devices: Vec<AccountDevice>,
    devices_loading: bool,
    devices_error: Option<String>,
    hardware_change_notice: Option<String>,

    // One-click full auto-setup state
    include_gpu_drivers_in_auto: bool,
    auto_setup_progress: Option<(u8, u8, String)>,
    auto_setup_summary: Option<Vec<String>>,
    auto_setup_warnings: Vec<String>,

    // GPU Driver updater state
    gpu_driver_reports: Vec<GpuDriverReport>,
    drivers_checking: bool,
    driver_install_progress: Option<(String, String, f32)>,
    last_driver_outcomes: Vec<DriverBatchOutcome>,

    // Tweaks view state
    selected_category: Option<TweakCategory>,
    search_query: String,

    // Game Mode
    game_mode: GameModeController,
    close_candidates: Vec<CloseCandidate>,
    last_gamemode_report: Option<GameModeReport>,

    // Minecraft & Mods
    launchers: Vec<DetectedLauncher>,
    selected_launcher_idx: usize,
    custom_mc_dir: String,
    installed_javaw: Option<PathBuf>,
    java_release_label: String,
    ram_mb: u64,
    gc_mode: GcMode,
    curated_mods: Vec<CuratedMod>,
    preset_tier: PresetTier,
    streamer_mode: bool,
    world_res_config: WorldResolutionConfig,
    world_res_user_customized: bool,
    world_res_loaded_from_disk: bool,
    world_res_feedback: Option<String>,
    launcher_install_summary: Option<Vec<String>>,
    launcher_install_warnings: Vec<String>,
    mod_sync_status: ModSyncStatus,
    preview_source: Option<PreviewSource>,
    preview_textures: HashMap<u8, TextureHandle>,

    // Cleaner
    clean_preview: Option<CleanPreview>,
    clean_old_logs: bool,
    clean_crash_reports: bool,
    clean_fabric_cache: bool,
    clean_web_cache: bool,

    // Updater
    available_update: Option<UpdateInfo>,

    // Background worker messaging
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    busy_label: Option<String>,
    status_log: Vec<String>,
}

impl OptimizerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_cartier_theme(&cc.egui_ctx);
        let brand_texture = load_brand_texture(&cc.egui_ctx);

        let paths = AppPaths::resolve();
        let _ = paths.ensure_dirs();

        let sys_info = SystemInfo::detect();
        let backup_state = BackupState::load(&paths.backup_state_file).unwrap_or_default();
        let prefs = UserPrefs::load(&paths.settings_file);
        let session = load_session(&paths.session_file).ok().flatten();
        let onboarding_state = OnboardingState::load(&paths.onboarding_file);
        let terms_checkbox = onboarding_state.is_terms_valid();
        let consent_checkbox = session.as_ref().map(|s| s.consent_accepted).unwrap_or(false);

        let roots = EnvRoots::from_env();
        let launchers = detect_launchers(&roots);
        let selected_launcher_idx = prefs
            .selected_launcher
            .and_then(|saved| launchers.iter().position(|l| l.kind == saved))
            .or_else(|| launchers.iter().position(|l| l.detected_on_disk))
            .unwrap_or(0);
        let custom_mc_dir = prefs
            .custom_mc_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                launchers
                    .get(selected_launcher_idx)
                    .map(|l| l.game_dir.to_string_lossy().to_string())
                    .unwrap_or_default()
            });

        let installed_javaw = find_installed_temurin_25(&paths);
        let java_release_label = if installed_javaw.is_some() {
            "Temurin Java 25 (instalat)".into()
        } else {
            "Neinstalat încă".into()
        };

        let ram_mb = prefs
            .ram_mb
            .map(|r| r.clamp(768, 12288))
            .unwrap_or_else(|| compute_recommended_ram_mb(sys_info.total_ram_mb));
        let gc_mode = prefs
            .gc_mode
            .unwrap_or_else(|| recommended_gc_for_system(sys_info.total_ram_mb, sys_info.is_laptop));
        let preset_tier = prefs
            .preset_tier
            .unwrap_or_else(|| recommended_preset_for_system(&sys_info));
        let include_gpu_drivers_in_auto = prefs.include_gpu_drivers_in_auto;

        let disk_world_res = read_world_resolution_from_mc_dir(std::path::Path::new(&custom_mc_dir));
        let (world_res_config, world_res_user_customized, world_res_loaded_from_disk) =
            if prefs.world_res_user_customized {
                let mode = prefs
                    .world_res_mode
                    .unwrap_or_else(|| WorldResolutionConfig::default_for_tier(preset_tier).mode);
                let target_fps = prefs.world_res_target_fps.unwrap_or(30);
                (
                    WorldResolutionConfig { mode, target_fps }.normalized(),
                    true,
                    disk_world_res.is_some(),
                )
            } else if let Some(cfg) = disk_world_res {
                (cfg, false, true)
            } else {
                (
                    WorldResolutionConfig::default_for_tier(preset_tier),
                    false,
                    false,
                )
            };
        let preview_source = decode_preview_source().ok();

        let (tx, rx) = mpsc::channel();

        // Silent update check in background
        let tx_upd = tx.clone();
        let ctx_upd = cc.egui_ctx.clone();
        thread::spawn(move || {
            let res = check_for_updates().map_err(|e| e.to_string());
            let _ = tx_upd.send(BgEvent::UpdateChecked {
                result: res,
                manual: false,
            });
            ctx_upd.request_repaint();
        });

        // Non-blocking GPU driver check in background (Windows only; Linux uses distro Mesa/NVIDIA packages)
        let tx_drv = tx.clone();
        let ctx_drv = cc.egui_ctx.clone();
        let gpus_init = sys_info.gpus.clone();
        let drivers_checking = cfg!(windows) && !gpus_init.is_empty();
        if drivers_checking {
            thread::spawn(move || {
                let reports = check_all_gpu_drivers(&gpus_init);
                let _ = tx_drv.send(BgEvent::DriversChecked(reports));
                ctx_drv.request_repaint();
            });
        }

        let mut status_log = vec![
            "CRP-Optimizer pornit. Toate modificările sunt salvate cu backup automat înainte de aplicare.".into(),
        ];
        let mut auto_setup_summary = None;
        let mut auto_setup_warnings = Vec::new();
        let mut last_driver_outcomes = Vec::new();
        if let Some(driver_res) = consume_driver_batch_result(&paths) {
            for out in &driver_res.outcomes {
                let prefix = if out.ok { "OK" } else { "Eroare" };
                status_log.insert(
                    0,
                    format!("Driver GPU [{}] ({}): {}", prefix, out.adapter_name, out.message),
                );
            }
            last_driver_outcomes = driver_res.outcomes;
            if driver_res.from_auto_setup {
                auto_setup_summary = Some(driver_res.auto_setup_summary);
                auto_setup_warnings = driver_res.auto_setup_warnings;
            }
        }

        let streamer_mode = crate::minecraft::presets::read_existing_streamer_mode_for_mc_dir(
            std::path::Path::new(&custom_mc_dir),
        );
        let curated_mods = curated_mods_for_ultra_low(preset_tier == PresetTier::UltraLow);
        let mod_sync_status = inspect_instance_mod_sync(std::path::Path::new(&custom_mc_dir), &curated_mods);

        let current_hw_sig = sys_info.hardware_signature();
        let hardware_change_notice = match (&prefs.last_known_hwid, &prefs.last_hardware_signature) {
            (Some(prev_hwid), _) if prev_hwid != &sys_info.hwid => {
                let msg = "Dispozitiv nou detectat! Profilul hardware a fost actualizat automat pentru acest PC.".to_string();
                status_log.insert(0, msg.clone());
                Some(msg)
            }
            (_, Some(prev_sig)) if prev_sig != &current_hw_sig => {
                let msg = "Modificare hardware detectată (CPU / GPU / RAM). Specificațiile vor fi sincronizate automat.".to_string();
                status_log.insert(0, msg.clone());
                Some(msg)
            }
            _ => None,
        };

        let mut app = Self {
            paths,
            sys_info,
            backup_state,
            active_tab: NavTab::Home,
            brand_texture,
            session,
            session_notice: None,
            onboarding_state,
            terms_checkbox,
            onboarding_step: 0,
            onboarding_hw_ack: false,
            pending_auth: None,
            auth_listener: None,
            auth_generation: 0,
            last_poll_at: None,
            poll_in_flight: false,
            consent_checkbox,
            account_devices: Vec::new(),
            devices_loading: false,
            devices_error: None,
            hardware_change_notice,
            include_gpu_drivers_in_auto,
            auto_setup_progress: None,
            auto_setup_summary,
            auto_setup_warnings,
            gpu_driver_reports: Vec::new(),
            drivers_checking,
            driver_install_progress: None,
            last_driver_outcomes,
            selected_category: None,
            search_query: String::new(),
            game_mode: GameModeController::default(),
            close_candidates: CloseCandidate::default_list(),
            last_gamemode_report: None,
            launchers,
            selected_launcher_idx,
            custom_mc_dir,
            installed_javaw,
            java_release_label,
            ram_mb,
            gc_mode,
            curated_mods,
            preset_tier,
            streamer_mode,
            world_res_config,
            world_res_user_customized,
            world_res_loaded_from_disk,
            world_res_feedback: None,
            launcher_install_summary: None,
            launcher_install_warnings: Vec::new(),
            mod_sync_status,
            preview_source,
            preview_textures: HashMap::new(),
            clean_preview: None,
            clean_old_logs: true,
            clean_crash_reports: true,
            clean_fabric_cache: true,
            clean_web_cache: true,
            available_update: None,
            tx,
            rx,
            busy_label: None,
            status_log,
        };
        if prefs.last_known_hwid.as_deref() != Some(app.sys_info.hwid.as_str())
            || prefs.last_hardware_signature.as_deref() != Some(current_hw_sig.as_str())
        {
            app.save_user_prefs();
        }
        app.send_telemetry_if_consented();
        app.refresh_account_devices();
        app
    }

    fn guard_can_modify(&mut self) -> bool {
        let allowed = can_perform_modifications(
            self.session.as_ref(),
            self.onboarding_state.is_terms_valid(),
            self.onboarding_state.is_onboarding_completed(),
        );
        if !allowed {
            self.push_status(
                "Acțiune blocată: trebuie să fii autentificat cu contul Cartier RP, să accepți termenii și să finalizezi prezentarea inițială.",
            );
        }
        allowed
    }

    fn readiness_state(&self) -> ReadinessState {
        let tweaks_applied = !self.backup_state.applied_tweak_ids().is_empty();
        let has_java = self.installed_javaw.is_some();
        let has_restore = self.backup_state.last_restore_point.is_some();

        if tweaks_applied && has_java {
            ReadinessState::Ready
        } else if tweaks_applied || has_java || has_restore {
            ReadinessState::Partial
        } else {
            ReadinessState::Unconfigured
        }
    }

    fn persist_onboarding(&mut self) {
        if let Err(e) = self.onboarding_state.save(&self.paths.onboarding_file) {
            self.push_status(format!(
                "Atenție: nu s-a putut salva starea de pornire ({}).",
                e
            ));
        }
    }

    fn push_status(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.status_log.insert(0, m);
        if self.status_log.len() > 30 {
            self.status_log.truncate(30);
        }
    }

    fn save_backups(&mut self) {
        if let Err(e) = self.backup_state.save(&self.paths.backup_state_file) {
            self.push_status(format!(
                "Atenție: nu s-a putut salva fișierul de backup ({}).",
                e
            ));
        }
    }

    fn save_user_prefs(&mut self) {
        let custom_dir = self.custom_mc_dir.trim();
        let prefs = UserPrefs {
            selected_launcher: self
                .launchers
                .get(self.selected_launcher_idx)
                .map(|l| l.kind),
            custom_mc_dir: if custom_dir.is_empty() {
                None
            } else {
                Some(custom_dir.to_string())
            },
            preset_tier: Some(self.preset_tier),
            ram_mb: Some(self.ram_mb),
            gc_mode: Some(self.gc_mode),
            world_res_mode: Some(self.world_res_config.mode),
            world_res_target_fps: Some(self.world_res_config.target_fps),
            world_res_user_customized: self.world_res_user_customized,
            include_gpu_drivers_in_auto: self.include_gpu_drivers_in_auto,
            last_known_hwid: Some(self.sys_info.hwid.clone()),
            last_hardware_signature: Some(self.sys_info.hardware_signature()),
        };
        if let Err(e) = prefs.save(&self.paths.settings_file) {
            self.push_status(format!(
                "Atenție: nu s-au putut salva preferințele ({}).",
                e
            ));
        }
    }

    fn selected_launcher(&self) -> &DetectedLauncher {
        &self.launchers[self.selected_launcher_idx.min(self.launchers.len().saturating_sub(1))]
    }

    fn current_mc_dir(&self) -> PathBuf {
        PathBuf::from(self.custom_mc_dir.trim())
    }

    fn refresh_mod_sync_status(&mut self) {
        let mc_dir = self.current_mc_dir();
        self.mod_sync_status = inspect_instance_mod_sync(&mc_dir, &self.curated_mods);
    }

    fn sync_world_resolution_from_disk(&mut self) {
        let mc_dir = self.current_mc_dir();
        self.mod_sync_status = inspect_instance_mod_sync(&mc_dir, &self.curated_mods);
        let disk_cfg = read_world_resolution_from_mc_dir(&mc_dir);
        self.world_res_loaded_from_disk = disk_cfg.is_some();
        if self.world_res_user_customized {
            // Keep the user's saved 3D resolution choice across launcher switches.
            return;
        }
        if let Some(cfg) = disk_cfg {
            self.world_res_config = cfg;
            self.world_res_feedback = None;
        } else {
            self.world_res_config = WorldResolutionConfig::default_for_tier(self.preset_tier);
        }
    }

    fn apply_world_resolution_only(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        self.world_res_user_customized = true;
        self.save_user_prefs();
        let mc_dir = self.current_mc_dir();
        match apply_world_resolution_config(
            &mc_dir,
            self.world_res_config,
            self.preset_tier,
            self.sys_info.total_ram_mb,
            self.sys_info.logical_cores,
            &self.paths,
            &mut self.backup_state,
        ) {
            Ok(msg) => {
                self.save_backups();
                self.world_res_loaded_from_disk = true;
                let full_msg = format!("{} Salvat și în preferințele aplicației.", msg);
                self.world_res_feedback = Some(full_msg.clone());
                self.push_status(full_msg);
            }
            Err(e) => {
                let err_msg = format!("Eroare rezoluție internă 3D: {}", e);
                self.world_res_feedback = Some(err_msg.clone());
                self.push_status(err_msg);
            }
        }
    }

    fn send_telemetry_if_consented(&self) {
        let Some(sess) = &self.session else {
            return;
        };
        if !sess.consent_accepted {
            return;
        }
        let token = sess.token.clone();
        let launcher_name = self.selected_launcher().kind.display_name().to_string();
        let payload = TelemetryPayload::from_system(
            &self.sys_info,
            &launcher_name,
            &self.java_release_label,
            self.backup_state.applied_tweak_ids(),
            self.game_mode.active,
        );
        let tx = self.tx.clone();
        thread::spawn(move || {
            match send_telemetry(&token, &payload, true) {
                Ok(()) => {
                    let _ = tx.send(BgEvent::TelemetrySent);
                }
                Err(AuthError::Unauthorized) => {
                    let _ = tx.send(BgEvent::SessionRevoked(
                        "Sesiunea ta Cartier RP a expirat sau a fost revocată. Conectează-te din nou pentru a continua.".into(),
                    ));
                }
                Err(_) => {}
            }
        });
    }

    fn refresh_account_devices(&mut self) {
        let Some(sess) = &self.session else {
            self.account_devices.clear();
            self.devices_error = None;
            self.devices_loading = false;
            return;
        };
        if self.devices_loading {
            return;
        }
        self.devices_loading = true;
        self.devices_error = None;
        let token = sess.token.clone();
        let tx = self.tx.clone();
        thread::spawn(move || match fetch_account_devices(&token) {
            Ok(devices) => {
                let _ = tx.send(BgEvent::AccountDevicesLoaded(Ok(devices)));
            }
            Err(AuthError::Unauthorized) => {
                let _ = tx.send(BgEvent::SessionRevoked(
                    "Sesiunea ta Cartier RP a expirat sau a fost revocată. Conectează-te din nou pentru a continua.".into(),
                ));
            }
            Err(err) => {
                let _ = tx.send(BgEvent::AccountDevicesLoaded(Err(err.to_string())));
            }
        });
    }

    fn process_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::SessionRevoked(msg) => {
                    clear_session(&self.paths.session_file);
                    self.session = None;
                    self.account_devices.clear();
                    self.devices_loading = false;
                    self.devices_error = None;
                    self.cancel_pending_auth();
                    self.auto_setup_progress = None;
                    self.busy_label = None;
                    self.session_notice = Some(msg.clone());
                    self.push_status(msg);
                }
                BgEvent::TelemetrySent => {
                    self.refresh_account_devices();
                }
                BgEvent::AccountDevicesLoaded(result) => {
                    self.devices_loading = false;
                    match result {
                        Ok(devices) => {
                            self.account_devices = devices;
                            self.devices_error = None;
                        }
                        Err(err) => {
                            self.devices_error = Some(err);
                        }
                    }
                }
                BgEvent::AuthStarted { generation, result } => {
                    if generation != self.auth_generation {
                        continue;
                    }
                    self.busy_label = None;
                    match result {
                        Ok(started) => {
                            let url = started.authorize_url.clone();
                            self.pending_auth = Some(started);
                            self.last_poll_at = Some(Instant::now());
                            self.poll_in_flight = false;
                            let _ = open::that(&url);
                            self.push_status(
                                "Browser-ul a fost deschis pentru conectarea cu contul Cartier RP.",
                            );
                        }
                        Err(err) => {
                            self.auth_listener = None;
                            self.push_status(format!("Conectare eșuată: {}", err));
                        }
                    }
                }
                BgEvent::AuthLoopbackCallback {
                    generation,
                    outcome,
                } => {
                    if generation != self.auth_generation {
                        continue;
                    }
                    self.auth_listener = None;
                    Self::bring_window_to_foreground(ctx);
                    match outcome {
                        LoopbackOutcome::Approved => {
                            if self.pending_auth.is_some() && self.session.is_none() {
                                self.push_status(
                                    "Conectare confirmată în browser. Se finalizează autentificarea...",
                                );
                                self.trigger_poll_now(false, ctx);
                            }
                        }
                        LoopbackOutcome::Denied => {
                            if self.pending_auth.is_some() {
                                self.cancel_pending_auth();
                                self.push_status("Conectarea a fost anulată din browser.");
                            }
                        }
                    }
                }
                BgEvent::AuthPolled {
                    generation,
                    manual,
                    result,
                } => {
                    if generation != self.auth_generation
                        || self.pending_auth.is_none()
                        || self.session.is_some()
                    {
                        continue;
                    }
                    self.poll_in_flight = false;
                    match result {
                        Ok(PollResult::Pending) => {
                            if manual {
                                self.push_status(
                                    "Cererea este încă în așteptare pe web.cartier-rp.com.",
                                );
                            }
                        }
                        Ok(PollResult::Approved {
                            token,
                            user,
                            consent_accepted_at,
                        }) => {
                            let consented =
                                self.consent_checkbox || consent_accepted_at.is_some();
                            self.consent_checkbox = consented;
                            let sess = StoredSession {
                                token,
                                user: user.clone(),
                                consent_accepted: consented,
                                consent_accepted_at: if consented {
                                    Some(Utc::now())
                                } else {
                                    None
                                },
                                logged_in_at: Utc::now(),
                            };
                            let _ = save_session(&self.paths.session_file, &sess);
                            self.session = Some(sess);
                            self.session_notice = None;
                            self.pending_auth = None;
                            self.auth_listener = None;
                            self.poll_in_flight = false;
                            Self::bring_window_to_foreground(ctx);
                            self.push_status(format!(
                                "Conectat cu succes ca {}.",
                                user.display_label()
                            ));
                            self.send_telemetry_if_consented();
                            self.refresh_account_devices();
                        }
                        Ok(PollResult::Denied) => {
                            self.cancel_pending_auth();
                            self.push_status("Conectarea a fost anulată pe site.");
                        }
                        Ok(PollResult::Expired) => {
                            self.cancel_pending_auth();
                            self.push_status(
                                "Sesiunea de conectare a expirat. Poți începe o conectare nouă.",
                            );
                        }
                        Err(err) => {
                            self.push_status(format!("Verificare conectare: {}", err));
                        }
                    }
                }
                BgEvent::AutoSetupProgress { step, total, label } => {
                    self.busy_label = Some(format!("Pasul {}/{}: {}", step, total, label));
                    self.auto_setup_progress = Some((step, total, label));
                }
                BgEvent::AutoSetupFinished(res) => {
                    self.busy_label = None;
                    self.auto_setup_progress = None;
                    self.backup_state = res.backup_state;
                    self.installed_javaw = res.installed_javaw;
                    self.java_release_label = res.java_release_label;
                    self.ram_mb = res.ram_mb;
                    self.gc_mode = res.gc_mode;
                    self.preset_tier = res.preset_tier;
                    self.auto_setup_summary = Some(res.summary_lines);
                    self.auto_setup_warnings = res.warnings;
                    self.save_backups();
                    self.push_status(
                        "Configurarea automată completă s-a încheiat. PC-ul este pregătit pentru Cartier RP.",
                    );
                    self.send_telemetry_if_consented();
                }
                BgEvent::DriversChecked(reports) => {
                    self.drivers_checking = false;
                    let outdated_sodium = reports.iter().any(|r| r.sodium_incompatible);
                    self.gpu_driver_reports = reports;
                    if outdated_sodium {
                        self.push_status(
                            "Atenție: driverul Intel instalat este incompatibil cu Sodium (este necesar 10.18.10.5161 sau mai nou). Actualizează-l din pagina Acasă.",
                        );
                    }
                }
                BgEvent::DriverInstallProgress {
                    adapter_name,
                    message,
                    fraction,
                } => {
                    self.busy_label = Some(format!("Driver GPU ({}): {}", adapter_name, message));
                    self.driver_install_progress = Some((adapter_name, message, fraction));
                }
                BgEvent::DriverHandoffReady {
                    job,
                    backup_state,
                    installed_javaw,
                    java_release_label,
                    ram_mb,
                    gc_mode,
                    preset_tier,
                } => {
                    if let Some(bs) = backup_state {
                        self.backup_state = bs;
                    }
                    if let Some(j) = installed_javaw {
                        self.installed_javaw = Some(j);
                    }
                    if let Some(lbl) = java_release_label {
                        self.java_release_label = lbl;
                    }
                    if let Some(r) = ram_mb {
                        self.ram_mb = r;
                    }
                    if let Some(g) = gc_mode {
                        self.gc_mode = g;
                    }
                    if let Some(p) = preset_tier {
                        self.preset_tier = p;
                    }
                    self.save_backups();
                    match spawn_detached_driver_job(&self.paths, &job) {
                        Ok(()) => {
                            self.busy_label = None;
                            self.auto_setup_progress = None;
                            self.driver_install_progress = None;
                            self.push_status(
                                "Aplicația se închide scurt pentru instalarea sigură a driverului video și va reporni automat după finalizare.",
                            );
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            // Guard against a hung wglDeleteContext keeping the OpenGL context alive during WDDM reset.
                            thread::spawn(|| {
                                thread::sleep(Duration::from_secs(2));
                                std::process::exit(0);
                            });
                        }
                        Err(err) => {
                            self.busy_label = None;
                            self.auto_setup_progress = None;
                            self.driver_install_progress = None;
                            if job.from_auto_setup {
                                self.auto_setup_summary = Some(job.auto_setup_summary);
                                let mut w = job.auto_setup_warnings;
                                w.push(format!("Instalare driver GPU: {}", err));
                                self.auto_setup_warnings = w;
                            }
                            self.push_status(format!("Instalare driver GPU: {}", err));
                        }
                    }
                }
                BgEvent::DriverInstallFailed {
                    adapter_name,
                    error,
                } => {
                    self.busy_label = None;
                    self.driver_install_progress = None;
                    self.push_status(format!("Driver GPU ({}): {}", adapter_name, error));
                }
                BgEvent::RestorePointDone(res) => {
                    self.busy_label = None;
                    match res {
                        Ok(msg) => {
                            self.backup_state.last_restore_point = Some(Utc::now());
                            self.save_backups();
                            self.push_status(msg);
                        }
                        Err(err) => self.push_status(format!("Punct de restaurare: {}", err)),
                    }
                }
                BgEvent::JavaInstalled(res) => {
                    self.busy_label = None;
                    match res {
                        Ok((javaw, rel)) => {
                            self.installed_javaw = Some(javaw.clone());
                            self.java_release_label = format!("Temurin {}", rel);
                            let gpu_res =
                                enable_high_perf_gpu_for_java(&javaw, &mut self.backup_state);
                            let args = build_jvm_args_for_profile(
                                self.ram_mb,
                                self.gc_mode,
                                self.sys_info.total_ram_mb,
                                self.sys_info.logical_cores,
                                self.sys_info.storage_kind,
                            );
                            let mc_dir = self.current_mc_dir();
                            let kind = self.selected_launcher().kind;
                            let prof_res = register_crpoptimizer_instance(
                                kind,
                                &mc_dir,
                                &javaw,
                                self.ram_mb,
                                &args,
                                None,
                                &self.paths,
                                &mut self.backup_state,
                            );
                            self.save_backups();
                            self.push_status(format!(
                                "Temurin Java 25 ({}) instalat și verificat SHA-256.",
                                rel
                            ));
                            if let Ok(g) = gpu_res {
                                self.push_status(g);
                            }
                            match prof_res {
                                Ok(p) => self.push_status(p),
                                Err(e) => self.push_status(format!("Profil launcher: {}", e)),
                            }
                            self.send_telemetry_if_consented();
                        }
                        Err(err) => self.push_status(format!("Instalare Java 25 eșuată: {}", err)),
                    }
                }
                BgEvent::FabricInstalled {
                    backup_state,
                    result,
                } => {
                    self.busy_label = None;
                    self.backup_state = backup_state;
                    self.save_backups();
                    match result {
                        Ok(msg) => self.push_status(msg),
                        Err(err) => self.push_status(format!("Instalare Fabric: {}", err)),
                    }
                }
                BgEvent::ModsInstalled(res) => {
                    self.busy_label = None;
                    self.refresh_mod_sync_status();
                    match res {
                        Ok(msg) => self.push_status(msg),
                        Err(err) => self.push_status(format!("Instalare moduri: {}", err)),
                    }
                }
                BgEvent::ModsSynced(res) => {
                    self.busy_label = None;
                    self.refresh_mod_sync_status();
                    match res {
                        Ok(msg) => self.push_status(msg),
                        Err(err) => self.push_status(format!("Actualizare moduri: {}", err)),
                    }
                }
                BgEvent::SingleLauncherInstallFinished(res) => {
                    self.busy_label = None;
                    self.backup_state = res.backup_state;
                    self.installed_javaw = res.installed_javaw;
                    self.java_release_label = res.java_release_label;
                    if res.world_res_saved {
                        self.world_res_loaded_from_disk = true;
                    }
                    self.launcher_install_summary = Some(res.summary_lines);
                    self.launcher_install_warnings = res.warnings;
                    self.save_backups();
                    self.refresh_mod_sync_status();
                    self.push_status(format!(
                        "Gata! Apoi deschide launcher-ul și pornește '{}'.",
                        CRP_INSTANCE_NAME
                    ));
                    self.send_telemetry_if_consented();
                }
                BgEvent::UpdateChecked { result, manual } => {
                    self.busy_label = None;
                    match result {
                        Ok(Some(info)) => {
                            self.push_status(format!(
                                "Actualizare disponibilă: {} (versiunea curentă: v{}).",
                                info.latest_version,
                                env!("CARGO_PKG_VERSION")
                            ));
                            self.available_update = Some(info);
                        }
                        Ok(None) => {
                            if manual {
                                self.push_status(format!(
                                    "Ești deja pe cea mai recentă versiune (v{}).",
                                    env!("CARGO_PKG_VERSION")
                                ));
                            }
                        }
                        Err(err) => {
                            if manual {
                                self.push_status(format!(
                                    "Verificarea actualizărilor a eșuat: {}",
                                    err
                                ));
                            }
                        }
                    }
                }
                BgEvent::UpdateReadyToInstall(res) => {
                    self.busy_label = None;
                    match res {
                        Ok(staged_installer) => {
                            #[cfg(windows)]
                            {
                                match launch_windows_installer(&staged_installer) {
                                    Ok(()) => {
                                        self.push_status(
                                            "Actualizarea a fost verificată SHA-256. Installer-ul pornește...",
                                        );
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                    Err(e) => {
                                        self.push_status(format!(
                                            "Eroare la pornirea actualizării: {}",
                                            e
                                        ))
                                    }
                                }
                            }
                            #[cfg(target_os = "linux")]
                            {
                                use crate::updater::{
                                    apply_appimage_atomic_update, detect_linux_install_kind,
                                    LinuxInstallKind,
                                };
                                match detect_linux_install_kind() {
                                    LinuxInstallKind::AppImage(target_path) => {
                                        match apply_appimage_atomic_update(
                                            &staged_installer,
                                            &target_path,
                                        ) {
                                            Ok(()) => {
                                                self.push_status(
                                                    "Actualizarea AppImage a fost verificată SHA-256 și aplicată atomic! Repornește aplicația pentru noua versiune.",
                                                );
                                                self.available_update = None;
                                            }
                                            Err(e) => self.push_status(format!(
                                                "Eroare la înlocuirea AppImage: {}",
                                                e
                                            )),
                                        }
                                    }
                                    LinuxInstallKind::Deb => {
                                        let _ = open::that(
                                            self.available_update
                                                .as_ref()
                                                .map(|u| u.release_url.as_str())
                                                .unwrap_or(crate::updater::RELEASES_FALLBACK_HTML_URL),
                                        );
                                        self.push_status(format!(
                                            "Pachetul .deb verificat SHA-256 a fost salvat în: {}. Instalează-l cu 'sudo apt install ./{}' (nu rulăm sudo automat).",
                                            staged_installer.display(),
                                            staged_installer
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("CRP-Optimizer-linux-x64.deb")
                                        ));
                                    }
                                    LinuxInstallKind::Tarball => {
                                        self.push_status(format!(
                                            "Arhiva .tar.gz verificată SHA-256 a fost salvată în: {}",
                                            staged_installer.display()
                                        ));
                                        if let Some(parent) = staged_installer.parent() {
                                            let _ = open::that(parent);
                                        }
                                    }
                                }
                            }
                            #[cfg(not(any(windows, target_os = "linux")))]
                            {
                                let _ = launch_windows_installer(&staged_installer);
                            }
                        }
                        Err(err) => self.push_status(format!("Actualizare eșuată: {}", err)),
                    }
                }
            }
        }

        if let Some(pending) = self.pending_auth.clone() {
            let interval = Duration::from_secs(pending.interval);
            let should_poll = !self.poll_in_flight
                && self
                    .last_poll_at
                    .map(|t| t.elapsed() >= interval)
                    .unwrap_or(true);
            if should_poll {
                self.trigger_poll_now(false, ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn bring_window_to_foreground(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        bring_app_window_to_foreground_os();
    }

    fn cancel_pending_auth(&mut self) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.pending_auth = None;
        self.auth_listener = None;
        self.last_poll_at = None;
        self.poll_in_flight = false;
    }

    fn trigger_poll_now(&mut self, manual: bool, ctx: &egui::Context) {
        let Some(pending) = self.pending_auth.clone() else {
            return;
        };
        self.last_poll_at = Some(Instant::now());
        self.poll_in_flight = true;
        let generation = self.auth_generation;
        let tx = self.tx.clone();
        let poll_token = pending.poll_token;
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let result = poll_device_auth(&poll_token).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::AuthPolled {
                generation,
                manual,
                result,
            });
            egui_ctx.request_repaint();
        });
    }

    fn trigger_device_login(&mut self, ctx: &egui::Context) {
        if self.busy_label.is_some() || !self.terms_checkbox {
            return;
        }
        if !self.onboarding_state.is_terms_valid() {
            self.onboarding_state.record_terms_accepted();
            self.persist_onboarding();
        }
        self.cancel_pending_auth();
        let generation = self.auth_generation;
        self.busy_label = Some("Se pregătește conectarea cu web.cartier-rp.com...".into());

        let tx_cb = self.tx.clone();
        let ctx_cb = ctx.clone();
        let callback_params = match LoopbackAuthListener::bind_and_spawn(move |outcome| {
            let _ = tx_cb.send(BgEvent::AuthLoopbackCallback {
                generation,
                outcome,
            });
            ctx_cb.request_repaint();
        }) {
            Ok(listener) => {
                let params = (listener.port(), listener.state().to_string());
                self.auth_listener = Some(listener);
                Some(params)
            }
            Err(_) => {
                self.auth_listener = None;
                None
            }
        };

        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let cb_ref = callback_params
                .as_ref()
                .map(|(port, state)| (*port, state.as_str()));
            let result = start_device_auth(cb_ref).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::AuthStarted { generation, result });
            egui_ctx.request_repaint();
        });
    }

    fn sign_out(&mut self) {
        if self.game_mode.active {
            let _ = self.game_mode.deactivate(&mut self.backup_state);
            self.save_backups();
        }
        if let Some(sess) = self.session.take() {
            let token = sess.token;
            thread::spawn(move || {
                let _ = revoke_auth(&token);
            });
        }
        clear_session(&self.paths.session_file);
        self.account_devices.clear();
        self.devices_loading = false;
        self.devices_error = None;
        self.cancel_pending_auth();
        self.session_notice = None;
        self.push_status(
            "Te-ai deconectat din contul Cartier RP și sesiunea locală a fost ștearsă.",
        );
    }

    fn trigger_restore_point(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Se creează punctul de restaurare Windows...".into());
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let res = create_system_restore_point("CRP-Optimizer Backup")
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::RestorePointDone(res));
            egui_ctx.request_repaint();
        });
    }

    fn apply_recommended_tweaks(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        let (applied, errs) = apply_all_recommended(&self.sys_info, &mut self.backup_state);
        self.save_backups();
        self.push_status(format!(
            "Au fost aplicate {} optimizări Windows recomandate (backup salvat automat).",
            applied
        ));
        for e in errs {
            self.push_status(format!("Eroare: {}", e));
        }
        self.send_telemetry_if_consented();
    }

    fn apply_all_applicable_tweaks(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        let (applied, errs) = apply_all_applicable(&self.sys_info, &mut self.backup_state);
        self.save_backups();
        self.push_status(format!(
            "Au fost aplicate {} optimizări aplicabile (inclusiv opțiunile avansate).",
            applied
        ));
        for e in errs {
            self.push_status(format!("Eroare: {}", e));
        }
        self.send_telemetry_if_consented();
    }

    fn revert_everything_to_original(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        if self.game_mode.active {
            let gm_msg = self.game_mode.deactivate(&mut self.backup_state);
            self.push_status(gm_msg);
        }
        match full_revert_with_receipt(&mut self.backup_state, &self.paths) {
            Ok((receipt, receipt_path)) => {
                self.auto_setup_summary = None;
                self.auto_setup_warnings.clear();
                self.push_status(format!(
                    "Revenire totală verificată SHA-256: {} optimizări și {} fișiere restaurate (chitanță: {}, sha256: {}...).",
                    receipt.restored_tweaks,
                    receipt.restored_files,
                    receipt_path.display(),
                    &receipt.receipt_sha256[..12.min(receipt.receipt_sha256.len())]
                ));
            }
            Err(e) => {
                self.save_backups();
                self.push_status(format!("EROARE REVENIRE TOTALĂ (nimic nu a fost ascuns): {}", e));
            }
        }
        self.send_telemetry_if_consented();
    }

    fn toggle_game_mode(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        if self.game_mode.active {
            let msg = self.game_mode.deactivate(&mut self.backup_state);
            self.save_backups();
            self.push_status(msg);
            self.send_telemetry_if_consented();
        } else {
            let report = self.game_mode.activate(
                &self.sys_info,
                &self.close_candidates,
                &mut self.backup_state,
            );
            self.save_backups();
            self.push_status(report.summary_ro.clone());
            self.last_gamemode_report = Some(report);
            self.send_telemetry_if_consented();
        }
    }

    fn refresh_game_mode_pinning(&mut self) {
        if !self.guard_can_modify() || !self.game_mode.active {
            return;
        }
        let n = self.game_mode.refresh_minecraft_pinning(&self.sys_info);
        self.push_status(format!(
            "Afinitate P-core și prioritate ridicată aplicate pe {} procese Minecraft.",
            n
        ));
    }

    fn trigger_install_java(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Se descarcă și verifică SHA-256 Temurin Java 25...".into());
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let res = download_and_install_temurin_25(&paths).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::JavaInstalled(res));
            egui_ctx.request_repaint();
        });
    }

    fn apply_launcher_java_profile(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        self.save_user_prefs();
        let Some(javaw) = self.installed_javaw.clone() else {
            return;
        };
        let args = build_jvm_args_for_profile(
            self.ram_mb,
            self.gc_mode,
            self.sys_info.total_ram_mb,
            self.sys_info.logical_cores,
            self.sys_info.storage_kind,
        );
        let mc_dir = self.current_mc_dir();
        let kind = self.selected_launcher().kind;
        if let Ok(g) = enable_high_perf_gpu_for_java(&javaw, &mut self.backup_state) {
            self.push_status(g);
        }
        match register_crpoptimizer_instance(
            kind,
            &mc_dir,
            &javaw,
            self.ram_mb,
            &args,
            None,
            &self.paths,
            &mut self.backup_state,
        ) {
            Ok(msg) => {
                self.save_backups();
                self.push_status(msg);
            }
            Err(e) => self.push_status(format!("Eroare profil launcher: {}", e)),
        }
    }

    fn trigger_install_fabric(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some(format!(
            "Se pregătește instanța '{}' (Fabric {} / MC {})...",
            CRP_INSTANCE_NAME, TARGET_FABRIC_LOADER, TARGET_MC_VERSION
        ));
        let kind = self.selected_launcher().kind;
        let mc_dir = self.current_mc_dir();
        let javaw = self.installed_javaw.clone().unwrap_or_default();
        let ram_mb = self.ram_mb;
        let args = build_jvm_args_for_profile(
            self.ram_mb,
            self.gc_mode,
            self.sys_info.total_ram_mb,
            self.sys_info.logical_cores,
            self.sys_info.storage_kind,
        );
        let paths = self.paths.clone();
        let mut backup_state = self.backup_state.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let fabric_profile = fetch_fabric_loader_profile_json();
            let result = match fabric_profile {
                Ok(profile) => register_crpoptimizer_instance(
                    kind,
                    &mc_dir,
                    &javaw,
                    ram_mb,
                    &args,
                    Some(&profile),
                    &paths,
                    &mut backup_state,
                ),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(BgEvent::FabricInstalled {
                backup_state,
                result,
            });
            egui_ctx.request_repaint();
        });
    }

    fn trigger_install_mods(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Se descarcă și verifică modurile Fabric 26.3...".into());
        let mc_dir = self.current_mc_dir();
        let selected = self.curated_mods.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let res = install_curated_mods(&mc_dir, &selected)
                .map(|rep| {
                    if rep.errors.is_empty() {
                        format!(
                            "Moduri instalate: {} | Sărite: {} | Erori: 0",
                            rep.installed.len(),
                            rep.skipped.len()
                        )
                    } else {
                        format!(
                            "Moduri instalate: {} | Erori ({}): {}",
                            rep.installed.len(),
                            rep.errors.len(),
                            rep.errors.join("; ")
                        )
                    }
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ModsInstalled(res));
            egui_ctx.request_repaint();
        });
    }

    fn trigger_sync_instance_mods(&mut self, ctx: &egui::Context, sync_all_detected: bool) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        let selected = self.curated_mods.clone();
        let mut target_dirs: Vec<PathBuf> = Vec::new();
        let current = self.current_mc_dir();
        if current.join("mods").exists() || !sync_all_detected {
            target_dirs.push(current);
        }
        if sync_all_detected {
            for l in &self.launchers {
                if l.detected_on_disk && !l.kind.is_locked_client() && l.game_dir.join("mods").exists() {
                    let key = l.game_dir.to_string_lossy().to_ascii_lowercase();
                    let exists = target_dirs
                        .iter()
                        .any(|d| d.to_string_lossy().to_ascii_lowercase() == key);
                    if !exists {
                        target_dirs.push(l.game_dir.clone());
                    }
                }
            }
        }
        if target_dirs.is_empty() {
            self.push_status("Nu există încă o instanță 'crpoptimizer' de actualizat.");
            return;
        }
        self.busy_label = Some("Se actualizează modurile instanței 'crpoptimizer'...".into());
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let mut summaries = Vec::new();
            let mut first_err: Option<String> = None;
            for dir in target_dirs {
                match sync_curated_mods(&dir, &selected) {
                    Ok(rep) => {
                        crate::minecraft::presets::ensure_badoptimizations_compat(&dir);
                        summaries.push(format!("{}: {}", dir.display(), rep.summary_ro()));
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e.to_string());
                        }
                    }
                }
            }
            let outcome = if !summaries.is_empty() {
                Ok(summaries.join(" | "))
            } else {
                Err(first_err.unwrap_or_else(|| "Eroare necunoscută la sincronizare.".into()))
            };
            let _ = tx.send(BgEvent::ModsSynced(outcome));
            egui_ctx.request_repaint();
        });
    }

    fn trigger_install_single_launcher(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.save_user_prefs();
        self.launcher_install_summary = None;
        self.launcher_install_warnings.clear();

        let kind = self.selected_launcher().kind;
        let launcher_name = kind.display_name().to_string();
        let mc_dir = self.current_mc_dir();
        let paths = self.paths.clone();
        let sys_info = self.sys_info.clone();
        let mut backup_state = self.backup_state.clone();
        let mut installed_javaw = self.installed_javaw.clone();
        let mut java_release_label = self.java_release_label.clone();
        let ram_mb = self.ram_mb;
        let gc_mode = self.gc_mode;
        let preset_tier = self.preset_tier;
        let streamer_mode = self.streamer_mode;
        let world_res_config = self.world_res_config;
        let curated_mods = self.curated_mods.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();

        self.busy_label = Some(format!(
            "Se pregătește '{}' pe {}...",
            CRP_INSTANCE_NAME, launcher_name
        ));

        thread::spawn(move || {
            let mut summary = Vec::new();
            let mut warnings = Vec::new();
            let mut world_res_saved = false;

            // 1. Ensure Temurin Java 25 is installed + GPU High-Performance
            if installed_javaw.is_none() {
                match download_and_install_temurin_25(&paths) {
                    Ok((javaw, rel)) => {
                        installed_javaw = Some(javaw);
                        java_release_label = format!("Temurin {}", rel);
                        summary.push(format!("Java 25 instalat ({}).", rel));
                    }
                    Err(e) => warnings.push(format!("Java 25: {}", e)),
                }
            } else {
                summary.push("Java 25 era deja instalat.".into());
            }

            if let Some(ref javaw) = installed_javaw {
                match enable_high_perf_gpu_for_java(javaw, &mut backup_state) {
                    Ok(msg) => summary.push(msg),
                    Err(e) => warnings.push(format!("GPU High-Performance: {}", e)),
                }
            }

            // 2. Fetch Fabric 26.3 metadata and register/update 'crpoptimizer' instance
            let args = build_jvm_args_for_profile(
                ram_mb,
                gc_mode,
                sys_info.total_ram_mb,
                sys_info.logical_cores,
                sys_info.storage_kind,
            );
            let fabric_profile = match fetch_fabric_loader_profile_json() {
                Ok(p) => Some(p),
                Err(e) => {
                    warnings.push(format!("Fabric {}: {}", TARGET_MC_VERSION, e));
                    None
                }
            };
            let javaw_arg = installed_javaw
                .as_deref()
                .unwrap_or_else(|| std::path::Path::new(""));
            match register_crpoptimizer_instance(
                kind,
                &mc_dir,
                javaw_arg,
                ram_mb,
                &args,
                fabric_profile.as_ref(),
                &paths,
                &mut backup_state,
            ) {
                Ok(_) => summary.push(format!(
                    "Profilul '{}' (Fabric {} / MC {}) a fost pregătit pe {}.",
                    CRP_INSTANCE_NAME, TARGET_FABRIC_LOADER, TARGET_MC_VERSION, launcher_name
                )),
                Err(e) => warnings.push(format!(
                    "Profil '{}' pe {}: {}",
                    CRP_INSTANCE_NAME, launcher_name, e
                )),
            }

            // 3. Install verified performance mods
            match install_curated_mods(&mc_dir, &curated_mods) {
                Ok(rep) => {
                    summary.push(format!(
                        "Moduri de performanță: {} instalate, {} deja prezente.",
                        rep.installed.len(),
                        rep.skipped.len()
                    ));
                    for err in rep.errors {
                        warnings.push(format!("Mod: {}", err));
                    }
                }
                Err(e) => warnings.push(format!("Moduri: {}", e)),
            }

            // 4. Apply saved graphics level + saved 3D resolution
            match apply_minecraft_presets_for_system_with_resolution(
                &mc_dir,
                preset_tier,
                sys_info.total_ram_mb,
                sys_info.logical_cores,
                Some(world_res_config),
                &paths,
                &mut backup_state,
            ) {
                Ok(msg) => {
                    world_res_saved = true;
                    summary.push(msg);
                }
                Err(e) => warnings.push(format!("Setări grafice: {}", e)),
            }
            let _ = crate::minecraft::presets::set_streamer_mode_for_mc_dir(&mc_dir, streamer_mode);

            let _ = backup_state.save(&paths.backup_state_file);
            let _ = tx.send(BgEvent::SingleLauncherInstallFinished(
                SingleLauncherInstallResult {
                    backup_state,
                    installed_javaw,
                    java_release_label,
                    summary_lines: summary,
                    warnings,
                    world_res_saved,
                },
            ));
            egui_ctx.request_repaint();
        });
    }

    fn apply_mc_preset(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        self.save_user_prefs();
        let mc_dir = self.current_mc_dir();
        match apply_minecraft_presets_for_system_with_resolution(
            &mc_dir,
            self.preset_tier,
            self.sys_info.total_ram_mb,
            self.sys_info.logical_cores,
            Some(self.world_res_config),
            &self.paths,
            &mut self.backup_state,
        ) {
            Ok(msg) => {
                let _ = crate::minecraft::presets::set_streamer_mode_for_mc_dir(
                    &mc_dir,
                    self.streamer_mode,
                );
                self.save_backups();
                self.world_res_loaded_from_disk = true;
                self.push_status(msg);
            }
            Err(e) => self.push_status(format!("Eroare preseturi: {}", e)),
        }
    }

    fn restore_mc_preset(&mut self) {
        if !self.guard_can_modify() {
            return;
        }
        match restore_minecraft_presets(&mut self.backup_state) {
            Ok(msg) => {
                self.save_backups();
                self.sync_world_resolution_from_disk();
                self.push_status(msg);
            }
            Err(e) => self.push_status(format!("Eroare restaurare: {}", e)),
        }
    }

    fn execute_safe_clean(&mut self, preview: &CleanPreview) {
        if !self.guard_can_modify() {
            return;
        }
        let mut cats = Vec::new();
        if self.clean_old_logs {
            cats.push(CleanCategory::OldLogs);
        }
        if self.clean_crash_reports {
            cats.push(CleanCategory::CrashReports);
        }
        if self.clean_fabric_cache {
            cats.push(CleanCategory::FabricRemapCache);
        }
        if self.clean_web_cache {
            cats.push(CleanCategory::LauncherWebCache);
        }
        let mc_dir = self.current_mc_dir();
        let res = execute_clean(&mc_dir, preview, &cats);
        self.push_status(format!(
            "Curățare finalizată: {} fișiere șterse ({} eliberați, {} ignorate deoarece erau folosite).",
            res.files_removed,
            format_bytes_human(res.bytes_freed),
            res.skipped_locked
        ));
        self.clean_preview = Some(scan_cleanable(&mc_dir));
    }

    fn trigger_driver_check(&mut self, ctx: &egui::Context) {
        if self.drivers_checking || self.sys_info.gpus.is_empty() {
            return;
        }
        self.drivers_checking = true;
        let gpus = self.sys_info.gpus.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let reports = check_all_gpu_drivers(&gpus);
            let _ = tx.send(BgEvent::DriversChecked(reports));
            egui_ctx.request_repaint();
        });
    }

    fn trigger_driver_install(
        &mut self,
        ctx: &egui::Context,
        adapter_name: String,
        package: DriverPackage,
    ) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();
        self.driver_install_progress = Some((
            adapter_name.clone(),
            format!("Se pregătește descărcarea {}...", package.title),
            0.02,
        ));
        self.busy_label = Some(format!("Driver GPU ({}): descărcare...", adapter_name));

        thread::spawn(move || {
            let mut last_pct: i32 = -1;
            let adapter_dl = adapter_name.clone();
            let tx_dl = tx.clone();
            let ctx_dl = egui_ctx.clone();
            let dl_res = download_driver_package(&package, &paths, |done, total| {
                let (frac, label) = match total {
                    Some(t) if t > 0 => {
                        let f = (done as f32 / t as f32).clamp(0.0, 1.0);
                        let mb_done = done as f64 / (1024.0 * 1024.0);
                        let mb_tot = t as f64 / (1024.0 * 1024.0);
                        (
                            f * 0.85,
                            format!("Se descarcă: {:.1} / {:.1} MB", mb_done, mb_tot),
                        )
                    }
                    _ => {
                        let mb_done = done as f64 / (1024.0 * 1024.0);
                        (0.45, format!("Se descarcă: {:.1} MB", mb_done))
                    }
                };
                let pct = (frac * 100.0) as i32;
                if pct != last_pct {
                    last_pct = pct;
                    let _ = tx_dl.send(BgEvent::DriverInstallProgress {
                        adapter_name: adapter_dl.clone(),
                        message: label,
                        fraction: frac,
                    });
                    ctx_dl.request_repaint();
                }
            });

            match dl_res {
                Ok(exe_path) => {
                    let relaunch_exe = match std::env::current_exe() {
                        Ok(p) => p,
                        Err(e) => {
                            let _ = tx.send(BgEvent::DriverInstallFailed {
                                adapter_name,
                                error: format!(
                                    "Nu s-a putut identifica executabilul aplicației: {}",
                                    e
                                ),
                            });
                            egui_ctx.request_repaint();
                            return;
                        }
                    };
                    let _ = tx.send(BgEvent::DriverInstallProgress {
                        adapter_name: adapter_name.clone(),
                        message: "Pregătire repornire sigură pentru instalarea driverului...".into(),
                        fraction: 0.96,
                    });
                    let job = DriverBatchJob {
                        parent_pid: std::process::id(),
                        relaunch_exe,
                        result_path: driver_result_file(&paths),
                        from_auto_setup: false,
                        auto_setup_summary: Vec::new(),
                        auto_setup_warnings: Vec::new(),
                        tasks: vec![DriverInstallTask {
                            adapter_name,
                            exe_path,
                            package,
                        }],
                    };
                    let _ = tx.send(BgEvent::DriverHandoffReady {
                        job,
                        backup_state: None,
                        installed_javaw: None,
                        java_release_label: None,
                        ram_mb: None,
                        gc_mode: None,
                        preset_tier: None,
                    });
                }
                Err(error) => {
                    let _ = tx.send(BgEvent::DriverInstallFailed {
                        adapter_name,
                        error,
                    });
                }
            }
            egui_ctx.request_repaint();
        });
    }

    /// One-Click Full Automatic Setup running all 6 steps in a background worker thread.
    fn trigger_auto_setup(&mut self, ctx: &egui::Context) {
        if !self.guard_can_modify() || self.busy_label.is_some() {
            return;
        }
        self.save_user_prefs();

        self.auto_setup_summary = None;
        self.auto_setup_warnings.clear();
        self.auto_setup_progress = Some((
            1,
            6,
            "Se pregătește punctul de restaurare Windows...".into(),
        ));
        self.busy_label = Some("Pasul 1/6: Se pregătește punctul de restaurare Windows...".into());

        let paths = self.paths.clone();
        let sys_info = self.sys_info.clone();
        let mut backup_state = self.backup_state.clone();
        let selected_launcher = self.selected_launcher().clone();
        let all_launchers = self.launchers.clone();
        let mc_dir = self.current_mc_dir();
        let any_launcher_detected = self.launchers.iter().any(|l| l.detected_on_disk);
        let mut installed_javaw = self.installed_javaw.clone();
        let mut java_release_label = self.java_release_label.clone();
        let include_gpu_drivers = self.include_gpu_drivers_in_auto;
        let ram_mb = self.ram_mb;
        let gc_mode = self.gc_mode;
        let preset_tier = self.preset_tier;
        let streamer_mode = self.streamer_mode;
        let world_res_config = self.world_res_config;
        let curated_mods = self.curated_mods.clone();
        let tx = self.tx.clone();
        let egui_ctx = ctx.clone();

        thread::spawn(move || {
            let mut summary = Vec::new();
            let mut warnings = Vec::new();

            let report_step = |step: u8, label: &str| {
                let _ = tx.send(BgEvent::AutoSetupProgress {
                    step,
                    total: 6,
                    label: label.to_string(),
                });
                egui_ctx.request_repaint();
            };

            // Step 1/6: Windows System Restore Point (skipped cleanly on Linux)
            if cfg!(windows) {
                report_step(1, "Se creează Punctul de Restaurare Windows...");
                if backup_state.last_restore_point.is_some() {
                    summary.push(
                        "Punct de Restaurare Windows: deja existent (păstrat intact).".into(),
                    );
                } else {
                    match create_system_restore_point("CRP-Optimizer Backup") {
                        Ok(msg) => {
                            backup_state.last_restore_point = Some(Utc::now());
                            let _ = backup_state.save(&paths.backup_state_file);
                            summary.push(format!("Punct de Restaurare Windows: {}", msg));
                        }
                        Err(e) => {
                            warnings.push(format!(
                                "Punct de restaurare Windows sărit ({}). Backup-ul intern rămâne activ.",
                                e
                            ));
                        }
                    }
                }
            } else {
                report_step(1, "Se pregătește backup-ul local user-space (zero-root)...");
                summary.push(
                    "Backup Linux: toate modificările sunt strict user-space și reversibile din state.json (fără root).".into(),
                );
            }

            // Step 2/6: Safe & Recommended OS optimizations tailored to hardware
            let step2_label = if cfg!(target_os = "linux") {
                "Se aplică optimizările Linux recomandate (zero-root)..."
            } else {
                "Se aplică optimizările Windows recomandate..."
            };
            report_step(2, step2_label);
            let (applied, tweak_errs) = apply_all_recommended(&sys_info, &mut backup_state);
            let _ = backup_state.save(&paths.backup_state_file);
            summary.push(format!(
                "Optimizări {}: {} aplicate nou ({} active în total, cu backup automat).",
                if cfg!(target_os = "linux") { "Linux" } else { "Windows" },
                applied,
                backup_state.applied_tweak_ids().len()
            ));
            for err in tweak_errs {
                warnings.push(format!("Optimizare: {}", err));
            }

            // Step 3/6: Java 25 + High-Performance GPU + Launcher profile
            report_step(
                3,
                "Se instalează Adoptium Temurin Java 25 și accelerarea GPU...",
            );
            if installed_javaw.is_none() {
                match download_and_install_temurin_25(&paths) {
                    Ok((javaw, rel)) => {
                        installed_javaw = Some(javaw);
                        java_release_label = format!("Temurin {}", rel);
                        summary.push(format!(
                            "Java 25: Temurin {} instalat și verificat SHA-256.",
                            rel
                        ));
                    }
                    Err(e) => {
                        warnings.push(format!("Instalare Java 25: {}", e));
                    }
                }
            } else {
                summary.push("Java 25: Adoptium Temurin 25 era deja instalat.".into());
            }

            let mc_available = any_launcher_detected || mc_dir.exists();
            let args = build_jvm_args_for_profile(
                ram_mb,
                gc_mode,
                sys_info.total_ram_mb,
                sys_info.logical_cores,
                sys_info.storage_kind,
            );
            let mut target_launchers: Vec<(crate::minecraft::launchers::LauncherKind, PathBuf)> =
                Vec::new();
            if mc_available {
                target_launchers.push((selected_launcher.kind, mc_dir.clone()));
            }
            for l in &all_launchers {
                if l.detected_on_disk && !l.kind.is_locked_client() {
                    let already_listed = target_launchers
                        .iter()
                        .any(|(k, d)| *k == l.kind && *d == l.game_dir);
                    if !already_listed {
                        target_launchers.push((l.kind, l.game_dir.clone()));
                    }
                }
            }

            if let Some(ref javaw) = installed_javaw {
                match enable_high_perf_gpu_for_java(javaw, &mut backup_state) {
                    Ok(g) => summary.push(format!("GPU Java: {}", g)),
                    Err(e) => warnings.push(format!("GPU High-Performance Java: {}", e)),
                }
                let _ = backup_state.save(&paths.backup_state_file);
            }

            // Step 4/6: Register 'crpoptimizer' instance/version across all detected launchers,
            // install verified Fabric 26.3 performance mods & balanced presets
            report_step(
                4,
                "Se creează instanțele 'crpoptimizer' (Fabric 26.3), modurile și preseturile...",
            );
            if !target_launchers.is_empty() {
                let fabric_profile = match fetch_fabric_loader_profile_json() {
                    Ok(p) => Some(p),
                    Err(e) => {
                        warnings.push(format!("Fabric 26.3 metadata: {}", e));
                        None
                    }
                };
                let javaw_arg = installed_javaw.as_deref().unwrap_or_else(|| std::path::Path::new(""));
                let mut registered_names: Vec<String> = Vec::new();
                let mut processed_dirs: std::collections::HashSet<String> =
                    std::collections::HashSet::new();

                for (kind, dir) in &target_launchers {
                    match register_crpoptimizer_instance(
                        *kind,
                        dir,
                        javaw_arg,
                        ram_mb,
                        &args,
                        fabric_profile.as_ref(),
                        &paths,
                        &mut backup_state,
                    ) {
                        Ok(_) => {
                            let label = kind.display_name().to_string();
                            if !registered_names.contains(&label) {
                                registered_names.push(label);
                            }
                        }
                        Err(e) => warnings.push(format!(
                            "Instanță '{}' ({}): {}",
                            CRP_INSTANCE_NAME,
                            kind.display_name(),
                            e
                        )),
                    }

                    let dir_key = dir.to_string_lossy().to_ascii_lowercase();
                    if processed_dirs.insert(dir_key) {
                        match install_curated_mods(dir, &curated_mods) {
                            Ok(rep) => {
                                summary.push(format!(
                                    "Moduri Fabric 26.3 ({}): {} instalate, {} deja prezente.",
                                    dir.display(),
                                    rep.installed.len(),
                                    rep.skipped.len()
                                ));
                                for err in rep.errors {
                                    warnings.push(format!("Mod ({}): {}", kind.display_name(), err));
                                }
                            }
                            Err(e) => warnings.push(format!(
                                "Instalare moduri ({}): {}",
                                kind.display_name(),
                                e
                            )),
                        }

                        match apply_minecraft_presets_for_system_with_resolution(
                            dir,
                            preset_tier,
                            sys_info.total_ram_mb,
                            sys_info.logical_cores,
                            Some(world_res_config),
                            &paths,
                            &mut backup_state,
                        ) {
                            Ok(msg) => summary.push(format!(
                                "Preset grafic ({}): {}",
                                kind.display_name(),
                                msg
                            )),
                            Err(e) => warnings.push(format!(
                                "Preset grafic ({}): {}",
                                kind.display_name(),
                                e
                            )),
                        }
                        let _ = crate::minecraft::presets::set_streamer_mode_for_mc_dir(
                            dir,
                            streamer_mode,
                        );
                    }
                }

                if !registered_names.is_empty() {
                    summary.push(format!(
                        "Instanța/Versiunea '{}' (Fabric {} / MC {}) a fost creată pentru: {}.",
                        CRP_INSTANCE_NAME,
                        TARGET_FABRIC_LOADER,
                        TARGET_MC_VERSION,
                        registered_names.join(", ")
                    ));
                }
                let _ = backup_state.save(&paths.backup_state_file);
            } else {
                warnings.push(
                    "Nu a fost detectat încă un launcher Minecraft pe disc. Poți alege folderul jocului din tab-ul 3. Minecraft & Moduri.".into(),
                );
                summary.push(
                    "Minecraft & Moduri: sărit temporar până selectezi launcher-ul în 3. Minecraft & Moduri.".into(),
                );
            }

            // Step 5/6: Safe Clean of stale logs, crash reports & caches
            report_step(5, "Se curăță fișierele temporare vechi (Safe Clean)...");
            if mc_available {
                let preview = scan_cleanable(&mc_dir);
                let res = execute_clean(
                    &mc_dir,
                    &preview,
                    &[
                        CleanCategory::OldLogs,
                        CleanCategory::CrashReports,
                        CleanCategory::FabricRemapCache,
                        CleanCategory::LauncherWebCache,
                    ],
                );
                summary.push(format!(
                    "Curățare sigură: {} fișiere temporare șterse ({} eliberați). Lumile și tastele au rămas intacte.",
                    res.files_removed,
                    format_bytes_human(res.bytes_freed)
                ));
            } else {
                summary.push("Curățare sigură: nimic de curățat momentan.".into());
            }

            // Step 6/6: Check & download official GPU drivers LAST (Windows only; Linux uses distro Mesa/NVIDIA packages)
            let mut driver_tasks: Vec<DriverInstallTask> = Vec::new();
            if !cfg!(windows) {
                report_step(6, "Finalizat! Driverele GPU pe Linux sunt gestionate de distribuție.");
                summary.push(
                    "Drivere GPU Linux: gestionate de distribuția ta (pacman / apt / dnf).".into(),
                );
            } else if include_gpu_drivers {
                report_step(6, "Se verifică driverele plăcii video (GPU)...");
                let reports = check_all_gpu_drivers(&sys_info.gpus);
                let _ = tx.send(BgEvent::DriversChecked(reports.clone()));
                egui_ctx.request_repaint();

                if reports.is_empty() {
                    summary.push("Driver GPU: nu s-a detectat nicio placă video compatibilă.".into());
                } else {
                    for rep in reports {
                        match rep.status {
                            DriverCheckStatus::AlreadyUpToDate { latest_version, .. } => {
                                summary.push(format!(
                                    "Driver GPU ({}): deja la zi ({}).",
                                    rep.adapter.name, latest_version
                                ));
                            }
                            DriverCheckStatus::UpdateAvailable { package, .. } => {
                                let adapter_label = rep.adapter.name.clone();
                                let pkg_title = package.title.clone();
                                let mut last_pct: i32 = -1;
                                let dl_res = download_driver_package(&package, &paths, |done, total| {
                                    let msg = match total {
                                        Some(t) if t > 0 => {
                                            let pct = ((done as f64 / t as f64) * 100.0) as i32;
                                            if pct == last_pct {
                                                return;
                                            }
                                            last_pct = pct;
                                            format!(
                                                "Se descarcă {} ({}% - {:.1}/{:.1} MB)...",
                                                pkg_title,
                                                pct,
                                                done as f64 / (1024.0 * 1024.0),
                                                t as f64 / (1024.0 * 1024.0)
                                            )
                                        }
                                        _ => format!(
                                            "Se descarcă {} ({:.1} MB)...",
                                            pkg_title,
                                            done as f64 / (1024.0 * 1024.0)
                                        ),
                                    };
                                    report_step(6, &msg);
                                });
                                match dl_res {
                                    Ok(exe_path) => {
                                        driver_tasks.push(DriverInstallTask {
                                            adapter_name: adapter_label,
                                            exe_path,
                                            package,
                                        });
                                    }
                                    Err(e) => warnings.push(format!(
                                        "Driver GPU ({}): descărcare eșuată ({}).",
                                        adapter_label, e
                                    )),
                                }
                            }
                            DriverCheckStatus::ManualSearchRequired { reason, .. } => {
                                warnings.push(format!(
                                    "Driver GPU ({}): {} Caută manual dacă există o versiune mai nouă.",
                                    rep.adapter.name, reason
                                ));
                            }
                            DriverCheckStatus::CheckFailed { error, .. } => {
                                warnings.push(format!(
                                    "Driver GPU ({}): verificarea nu a reușit ({}).",
                                    rep.adapter.name, error
                                ));
                            }
                        }
                    }
                }
            } else {
                report_step(6, "Verificare driver GPU sărită conform opțiunii...");
                summary.push("Driver GPU: sărit (debifat de utilizator).".into());
            }

            if !driver_tasks.is_empty() {
                if let Ok(relaunch_exe) = std::env::current_exe() {
                    let _ = backup_state.save(&paths.backup_state_file);
                    let job = DriverBatchJob {
                        parent_pid: std::process::id(),
                        relaunch_exe,
                        result_path: driver_result_file(&paths),
                        from_auto_setup: true,
                        auto_setup_summary: summary,
                        auto_setup_warnings: warnings,
                        tasks: driver_tasks,
                    };
                    let _ = tx.send(BgEvent::DriverHandoffReady {
                        job,
                        backup_state: Some(backup_state),
                        installed_javaw,
                        java_release_label: Some(java_release_label),
                        ram_mb: Some(ram_mb),
                        gc_mode: Some(gc_mode),
                        preset_tier: Some(preset_tier),
                    });
                    egui_ctx.request_repaint();
                    return;
                } else {
                    warnings.push(
                        "Nu s-a putut pregăti repornirea pentru instalarea driverului GPU.".into(),
                    );
                }
            }

            let _ = tx.send(BgEvent::AutoSetupFinished(AutoSetupResult {
                backup_state,
                installed_javaw,
                java_release_label,
                ram_mb,
                gc_mode,
                preset_tier,
                summary_lines: summary,
                warnings,
            }));
            egui_ctx.request_repaint();
        });
    }

    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let applied_cnt = self.backup_state.applied_tweak_ids().len();
        let has_anything_to_revert =
            applied_cnt > 0 || self.game_mode.active || !self.backup_state.file_backups.is_empty();
        let readiness = self.readiness_state();

        egui::TopBottomPanel::top("top_header")
            .frame(
                egui::Frame::none()
                    .fill(GROUND_2)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::symmetric(14.0, 9.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.brand_texture {
                        ui.image((tex.id(), Vec2::splat(28.0)));
                    }
                    ui.label(display_text("CRP-Optimizer", 19.0).color(INK));
                    badge_pill(
                        ui,
                        &format!("v{}", env!("CARGO_PKG_VERSION")),
                        BadgeTone::Violet,
                    );

                    ui.separator();
                    badge_pill(
                        ui,
                        &format!("Stare PC: {}", readiness.label_ro()),
                        readiness.badge_tone(),
                    );

                    badge_pill(
                        ui,
                        &format!("Optimizări: {}", applied_cnt),
                        if applied_cnt > 0 {
                            BadgeTone::Success
                        } else {
                            BadgeTone::Muted
                        },
                    );

                    if self.game_mode.active {
                        badge_pill(ui, "GAME MODE ACTIV", BadgeTone::Cyan);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(upd) = self.available_update.clone() {
                            if pixel_button(
                                ui,
                                &format!("Actualizare {}", upd.latest_version),
                                PixelBtnKind::Primary,
                            )
                            .clicked()
                            {
                                self.active_tab = NavTab::Settings;
                            }
                        }

                        if has_anything_to_revert
                            && pixel_button(
                                ui,
                                "Revenire totală la original",
                                PixelBtnKind::Danger,
                            )
                            .clicked()
                        {
                            self.revert_everything_to_original();
                        }

                        if !self.sys_info.is_admin && cfg!(windows) {
                            badge_pill(ui, "Fără Administrator", BadgeTone::Warning);
                        }
                    });
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav_sidebar")
            .resizable(false)
            .exact_width(220.0)
            .frame(
                egui::Frame::none()
                    .fill(GROUND_2)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("NAVIGARE")
                        .size(11.0)
                        .strong()
                        .color(INK_3),
                );
                ui.add_space(8.0);

                for tab in NavTab::ALL {
                    let selected = self.active_tab == *tab;
                    let fill = if selected { PANEL_2 } else { Color32::TRANSPARENT };
                    let stroke = if selected {
                        Stroke::new(1.0_f32, EDGE_TOP)
                    } else {
                        Stroke::new(1.0_f32, Color32::TRANSPARENT)
                    };
                    let text_color = if selected { INK } else { INK_2 };

                    let resp = egui::Frame::none()
                        .fill(fill)
                        .stroke(stroke)
                        .rounding(Rounding::ZERO)
                        .inner_margin(Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if selected {
                                    ui.label(RichText::new("▸").color(CYAN).strong());
                                }
                                ui.label(
                                    RichText::new(tab.label_ro())
                                        .size(13.5)
                                        .strong()
                                        .color(text_color),
                                );
                            });
                        })
                        .response
                        .interact(egui::Sense::click());

                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        self.active_tab = *tab;
                    }
                    ui.add_space(4.0);
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new("Cartier RP - 2026")
                            .size(11.0)
                            .color(INK_3),
                    );
                    if let Some(sess) = &self.session {
                        ui.add_space(4.0);
                        badge_pill(
                            ui,
                            &format!("Cont: {}", sess.user.display_label()),
                            BadgeTone::Muted,
                        );
                    }
                    if let Some(busy) = &self.busy_label {
                        ui.add_space(8.0);
                        egui::Frame::none()
                            .fill(PANEL)
                            .stroke(Stroke::new(1.0_f32, VIOLET))
                            .rounding(Rounding::ZERO)
                            .inner_margin(Margin::same(8.0))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new(busy).size(11.5).color(VIOLET_2));
                                });
                            });
                    }
                });
            });
    }

    fn render_status_bar(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::none()
                    .fill(GROUND_2)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(Margin::symmetric(14.0, 6.0)),
            )
            .show(ctx, |ui| {
                if let Some(latest) = self.status_log.first() {
                    ui.label(RichText::new(latest).size(12.0).color(INK_2));
                }
            });
    }

    fn render_home_tab(&mut self, ui: &mut egui::Ui) {
        let readiness = self.readiness_state();

        ui.horizontal_wrapped(|ui| {
            ui.label(display_text("1. Acasă & Pași", 22.0).color(INK));
            ui.add_space(8.0);
            badge_pill(
                ui,
                &format!("Stare PC: {}", readiness.label_ro()),
                readiness.badge_tone(),
            );
            badge_pill(ui, &self.sys_info.device_name, BadgeTone::Cyan);
            if self.account_devices.len() > 1 {
                badge_pill(
                    ui,
                    &format!("{} dispozitive pe cont", self.account_devices.len()),
                    BadgeTone::Violet,
                );
                if pixel_button(ui, "Vezi dispozitivele", PixelBtnKind::Stone).clicked() {
                    self.active_tab = NavTab::Settings;
                }
            }
        });
        if let Some(notice) = self.hardware_change_notice.clone() {
            ui.add_space(6.0);
            egui::Frame::none()
                .fill(Color32::from_rgb(18, 30, 48))
                .stroke(Stroke::new(1.0_f32, CYAN))
                .rounding(Rounding::ZERO)
                .inner_margin(Margin::same(8.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(notice).size(12.0).color(INK));
                        if pixel_button(ui, "Am înțeles", PixelBtnKind::Stone).clicked() {
                            self.hardware_change_notice = None;
                        }
                    });
                });
        }
        ui.add_space(8.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            // 1. HERO: One-Click Full Automatic Setup
            tip_card(ui, true, |ui| {
                ui.horizontal(|ui| {
                    badge_pill(ui, "RECOMANDAT - ZERO SETĂRI MANUALE", BadgeTone::Violet);
                    if self.installed_javaw.is_some()
                        && !self.backup_state.applied_tweak_ids().is_empty()
                    {
                        badge_pill(ui, "OPTIMIZAT", BadgeTone::Success);
                    }
                });
                ui.add_space(6.0);
                ui.label(display_text("Configurare Automată Completă - 1 Click", 20.0).color(INK));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Pregătește PC-ul și Minecraft dintr-un singur click: backup automat, drivere video oficiale (NVIDIA / AMD / Intel), setări Windows sigure, Java 25, profilul 'crpoptimizer' (Fabric 26.3 + 20 de moduri), nivel grafic recomandat și curățare sigură. Setările tale salvate (launcher-ul, rezoluția 3D și nivelul grafic) sunt păstrate automat.",
                    )
                    .size(13.0)
                    .color(INK_2),
                );
                ui.add_space(6.0);
                if cfg!(windows) {
                    if ui
                        .checkbox(
                            &mut self.include_gpu_drivers_in_auto,
                            RichText::new(
                                "Verifică și actualizează automat driverul plăcii video (NVIDIA / AMD / Intel)",
                            )
                            .size(12.5)
                            .color(INK),
                        )
                        .changed()
                    {
                        self.save_user_prefs();
                    }
                    ui.add_space(8.0);
                }

                if let Some((step, total, label)) = self.auto_setup_progress.clone() {
                    let progress = (step as f32 / total as f32).clamp(0.05, 1.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(format!("Pasul {}/{}: {}", step, total, label))
                                .strong()
                                .color(CYAN),
                        );
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .fill(VIOLET)
                            .show_percentage(),
                    );
                } else {
                    let enabled = self.busy_label.is_none();
                    ui.horizontal_wrapped(|ui| {
                        let resp = ui.add_enabled_ui(enabled, |ui| {
                            pixel_button_sized(
                                ui,
                                "Configurează tot automat (Recomandat)",
                                PixelBtnKind::Primary,
                                Vec2::new(330.0, 44.0),
                                15.0,
                            )
                        });
                        if resp.inner.clicked() {
                            self.trigger_auto_setup(ui.ctx());
                        }
                        if cfg!(windows)
                            && pixel_button(ui, "Punct de Restaurare", PixelBtnKind::Stone).clicked()
                        {
                            self.trigger_restore_point(ui.ctx());
                        }
                    });
                }

                if let Some(lines) = self.auto_setup_summary.clone() {
                    ui.add_space(10.0);
                    egui::Frame::none()
                        .fill(Color32::from_rgb(12, 34, 22))
                        .stroke(Stroke::new(1.0_f32, SUCCESS))
                        .rounding(Rounding::ZERO)
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Rezumat configurare automată:")
                                    .strong()
                                    .color(SUCCESS),
                            );
                            ui.add_space(4.0);
                            for line in lines {
                                ui.label(RichText::new(format!("• {}", line)).size(12.0).color(INK));
                            }
                            if !self.auto_setup_warnings.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Observații:")
                                        .strong()
                                        .size(12.0)
                                        .color(WARNING),
                                );
                                for w in &self.auto_setup_warnings {
                                    ui.label(
                                        RichText::new(format!("• {}", w))
                                            .size(11.5)
                                            .color(WARNING),
                                    );
                                }
                            }
                        });
                }
            });

            ui.add_space(10.0);

            // 2. One-Click Game Mode Quick Toggle right on Home
            tip_card(ui, false, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                display_text(
                                    "Mod de Joc Rapid (înainte să intri pe Cartier RP)",
                                    16.5,
                                )
                                .color(INK),
                            );
                            if self.game_mode.active {
                                badge_pill(ui, "ACTIV", BadgeTone::Cyan);
                            } else {
                                badge_pill(ui, "OPRIT", BadgeTone::Muted);
                            }
                        });
                        ui.add_space(3.0);
                        let cpu_hint = if self.sys_info.hybrid_cpu.is_hybrid {
                            format!(
                                "Oferă puterea maximă a procesorului pentru Minecraft ({} nuclee rapide) și ține aplicațiile de fundal separat ({} nuclee economice).",
                                self.sys_info.hybrid_cpu.p_core_logical_count,
                                self.sys_info.hybrid_cpu.e_core_logical_count
                            )
                        } else {
                            "Dă prioritate jocului Minecraft, activează performanță maximă și eliberează memoria RAM nefolosită.".into()
                        };
                        ui.label(RichText::new(cpu_hint).size(12.5).color(INK_2));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.game_mode.active {
                            if pixel_button_sized(
                                ui,
                                "Dezactivează Game Mode",
                                PixelBtnKind::Danger,
                                Vec2::new(220.0, 40.0),
                                14.0,
                            )
                            .clicked()
                            {
                                self.toggle_game_mode();
                            }
                        } else if pixel_button_sized(
                            ui,
                            "Activează Game Mode",
                            PixelBtnKind::Primary,
                            Vec2::new(220.0, 40.0),
                            14.0,
                        )
                        .clicked()
                        {
                            self.toggle_game_mode();
                        }
                    });
                });
            });

            ui.add_space(10.0);

            // 2.5 Official GPU Driver Updater Card (NVIDIA / AMD / Intel)
            if self.mod_sync_status.instance_exists && self.mod_sync_status.needs_sync() {
                let busy = self.busy_label.is_some();
                let sync_summary = self.mod_sync_status.summary_ro();
                tip_card(ui, true, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    display_text(
                                        format!("Actualizare moduri pentru '{}'", CRP_INSTANCE_NAME),
                                        15.5,
                                    )
                                    .color(CYAN),
                                );
                                badge_pill(ui, "Disponibilă", BadgeTone::Warning);
                            });
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} (modurile tale personalizate rămân intacte).",
                                    sync_summary
                                ))
                                .size(12.0)
                                .color(INK_2),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled_ui(!busy, |ui| {
                                    pixel_button_sized(
                                        ui,
                                        "Actualizează modurile acum",
                                        PixelBtnKind::Primary,
                                        Vec2::new(230.0, 38.0),
                                        13.5,
                                    )
                                })
                                .inner
                                .clicked()
                            {
                                self.trigger_sync_instance_mods(ui.ctx(), true);
                            }
                        });
                    });
                });
                ui.add_space(10.0);
            }

            if cfg!(target_os = "linux") {
                self.render_linux_diagnostics_card(ui);
            } else {
                self.render_gpu_drivers_card(ui);
            }

            ui.add_space(10.0);

            // 3. Clear numbered step cards with direct jump buttons
            tip_card(ui, false, |ui| {
                ui.label(display_text("Pașii esențiali pe scurt", 16.0).color(VIOLET_2));
                ui.add_space(6.0);

                let step1_ok = if cfg!(target_os = "linux") {
                    true
                } else {
                    self.backup_state.last_restore_point.is_some()
                };
                let step2_ok = !self.backup_state.applied_tweak_ids().is_empty();
                let step3_ok = self.installed_javaw.is_some();
                let step4_ok = self.game_mode.active;

                ui.columns(2, |cols| {
                    render_home_step_box(
                        &mut cols[0],
                        "Pasul 1",
                        if cfg!(target_os = "linux") {
                            "Mod User-Space (fără root)"
                        } else {
                            "Punct de Restaurare Windows"
                        },
                        step1_ok,
                        if cfg!(target_os = "linux") {
                            "Nu modifică /etc și este 100% reversibil."
                        } else if step1_ok {
                            "Creat și salvat."
                        } else {
                            "Recomandat înainte de modificări."
                        },
                    );
                    render_home_step_box(
                        &mut cols[1],
                        "Pasul 2",
                        if cfg!(target_os = "linux") {
                            "Optimizări Linux & GPU"
                        } else {
                            "Optimizări Windows"
                        },
                        step2_ok,
                        &format!(
                            "{} optimizări active (100% reversibile).",
                            self.backup_state.applied_tweak_ids().len()
                        ),
                    );
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let tweaks_btn = if cfg!(target_os = "linux") {
                        "Deschide 2. Optimizări Linux"
                    } else {
                        "Deschide 2. Optimizări Windows"
                    };
                    if pixel_button(ui, tweaks_btn, PixelBtnKind::Stone)
                        .clicked()
                    {
                        self.active_tab = NavTab::WindowsTweaks;
                    }
                    if pixel_button(ui, "Deschide 3. Minecraft & Moduri", PixelBtnKind::Stone)
                        .clicked()
                    {
                        self.active_tab = NavTab::Minecraft;
                    }
                    if pixel_button(ui, "Deschide 4. Game Mode", PixelBtnKind::Stone).clicked() {
                        self.active_tab = NavTab::GameMode;
                    }
                    if pixel_button(ui, "Deschide 5. Curățare Sigură", PixelBtnKind::Stone)
                        .clicked()
                    {
                        self.active_tab = NavTab::Cleaner;
                    }
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    badge_pill(
                        ui,
                        if cfg!(target_os = "linux") {
                            "1. Mod user-space: OK"
                        } else if step1_ok {
                            "1. Restore Point: OK"
                        } else {
                            "1. Restore Point: Neefectuat"
                        },
                        if step1_ok {
                            BadgeTone::Success
                        } else {
                            BadgeTone::Muted
                        },
                    );
                    badge_pill(
                        ui,
                        if cfg!(target_os = "linux") {
                            if step2_ok {
                                "2. Linux: Optimizat"
                            } else {
                                "2. Linux: Implicit"
                            }
                        } else if step2_ok {
                            "2. Windows: Optimizat"
                        } else {
                            "2. Windows: Implicit"
                        },
                        if step2_ok {
                            BadgeTone::Success
                        } else {
                            BadgeTone::Muted
                        },
                    );
                    badge_pill(
                        ui,
                        if step3_ok {
                            "3. Java 25: Instalat"
                        } else {
                            "3. Java 25: Neinstalat"
                        },
                        if step3_ok {
                            BadgeTone::Success
                        } else {
                            BadgeTone::Muted
                        },
                    );
                    badge_pill(
                        ui,
                        if step4_ok {
                            "4. Game Mode: Activ"
                        } else {
                            "4. Game Mode: Oprit"
                        },
                        if step4_ok {
                            BadgeTone::Cyan
                        } else {
                            BadgeTone::Muted
                        },
                    );
                });
            });

            ui.add_space(10.0);

            // 4. Hardware summary tiles
            tip_card(ui, false, |ui| {
                ui.label(display_text("Hardware detectat automat", 16.0).color(VIOLET_2));
                ui.add_space(6.0);

                let ram_gb = (self.sys_info.total_ram_mb as f64 / 1024.0).round() as u64;
                let rec_ram_mb = compute_recommended_ram_mb(self.sys_info.total_ram_mb);
                let rec_ram_label = if rec_ram_mb < 2048 {
                    format!("{} MB", rec_ram_mb)
                } else {
                    format!("{:.0} GB", rec_ram_mb as f64 / 1024.0)
                };
                let launcher_text = if self.selected_launcher().detected_on_disk {
                    format!("{} (Detectat)", self.selected_launcher().kind.display_name())
                } else {
                    "Selectează din tab-ul 3".into()
                };

                ui.columns(2, |cols| {
                    slot_tile(&mut cols[0], "PROCESOR (CPU)", &self.sys_info.cpu_model, INK);
                    slot_tile(&mut cols[1], "PLACĂ VIDEO (GPU)", &self.sys_info.gpu_model, CYAN);
                });
                ui.add_space(6.0);
                ui.columns(2, |cols| {
                    slot_tile(
                        &mut cols[0],
                        "MEMORIE RAM",
                        &format!("{} GB total (recomandat MC: {})", ram_gb, rec_ram_label),
                        SUCCESS,
                    );
                    slot_tile(&mut cols[1], "LAUNCHER MINECRAFT", &launcher_text, VIOLET_2);
                });

                ui.add_space(6.0);
                ui.collapsing("Detalii tehnice sistem", |ui| {
                    egui::Grid::new("hw_details_grid")
                        .num_columns(2)
                        .spacing([18.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Sistem de operare:").color(INK_3));
                            ui.label(format!(
                                "{} (build {})",
                                self.sys_info.os_name, self.sys_info.os_build
                            ));
                            ui.end_row();

                            ui.label(RichText::new("Topologie CPU:").color(INK_3));
                            ui.label(self.sys_info.cpu_topology_summary());
                            ui.end_row();

                            ui.label(RichText::new("RAM disponibil:").color(INK_3));
                            ui.label(format!(
                                "{} MB din {} MB",
                                self.sys_info.available_ram_mb, self.sys_info.total_ram_mb
                            ));
                            ui.end_row();

                            ui.label(RichText::new("GPU Vendor / VRAM:").color(INK_3));
                            let vram_str = if self.sys_info.gpu_vram_mb > 0 {
                                format!(" ({} MB VRAM)", self.sys_info.gpu_vram_mb)
                            } else {
                                String::new()
                            };
                            ui.label(format!(
                                "{}{}",
                                self.sys_info.gpu_vendor.label(),
                                vram_str
                            ));
                            ui.end_row();

                            for gpu in &self.sys_info.gpus {
                                ui.label(RichText::new(format!("Driver {}:", gpu.vendor.label())).color(INK_3));
                                let ver_text = if gpu.driver_version.is_empty() {
                                    "necunoscut".into()
                                } else if gpu.driver_date.is_empty() {
                                    gpu.driver_version.clone()
                                } else {
                                    format!("{} ({})", gpu.driver_version, gpu.driver_date)
                                };
                                ui.label(format!("{} - {}", gpu.name, ver_text));
                                ui.end_row();
                            }

                            ui.label(RichText::new("Stocare sistem:").color(INK_3));
                            ui.label(self.sys_info.storage_kind.label_ro());
                            ui.end_row();

                            ui.label(RichText::new("Ecran tactil:").color(INK_3));
                            ui.label(if self.sys_info.has_touchscreen {
                                "Da (optimizările touch sunt sărite automat)"
                            } else {
                                "Nu"
                            });
                            ui.end_row();
                        });
                });
            });

            ui.add_space(10.0);

            // 5. Hardware-variance transparency note
            warning_tip_card(ui, |ui| {
                ui.label(
                    RichText::new("Notă privind diferențele de hardware și reversibilitate")
                        .strong()
                        .color(WARNING),
                );
                ui.label(
                    RichText::new(
                        "Poți sări direct în 3. Minecraft & Moduri ca să alegi launcher-ul tău și să pornești 'crpoptimizer'. Rezultatele depind de hardware, iar orice modificare are backup automat și buton de revenire totală cu 1 click.",
                    )
                    .size(12.0)
                    .color(INK_2),
                );
            });
        });
    }

    fn render_linux_diagnostics_card(&self, ui: &mut egui::Ui) {
        let Some(diag) = &self.sys_info.linux_diag else {
            return;
        };

        tip_card(ui, false, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    display_text("Diagnostic Sistem Linux (doar citire)", 16.5).color(INK),
                );
                badge_pill(ui, "FĂRĂ ROOT", BadgeTone::Success);
                badge_pill(ui, &diag.session_type, BadgeTone::Cyan);
            });
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                cols[0].label(
                    RichText::new(format!("Distribuție: {}", diag.distro_name))
                        .size(12.5)
                        .color(INK),
                );
                cols[0].label(
                    RichText::new(format!("Sesiune grafică: {}", diag.session_type))
                        .size(12.5)
                        .color(INK_2),
                );
                let gov_txt = diag
                    .cpu_governor
                    .as_deref()
                    .unwrap_or("nespecificat / gestionat de kernel");
                cols[0].label(
                    RichText::new(format!("CPU Governor: {}", gov_txt))
                        .size(12.5)
                        .color(INK_2),
                );

                cols[1].label(
                    RichText::new(format!(
                        "Feral GameMode (gamemoderun): {}",
                        if diag.gamemode_available {
                            "Instalat ✓"
                        } else {
                            "Neinstalat"
                        }
                    ))
                    .size(12.5)
                    .color(if diag.gamemode_available {
                        SUCCESS
                    } else {
                        WARNING
                    }),
                );
                let map_txt = diag
                    .vm_max_map_count
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".into());
                cols[1].label(
                    RichText::new(format!("vm.max_map_count: {}", map_txt))
                        .size(12.5)
                        .color(INK_2),
                );
                let gpu_summary = if diag.is_hybrid_gpu {
                    format!(
                        "Hybrid GPU ({})",
                        diag.discrete_gpu_vendor
                            .map(|v| v.label())
                            .unwrap_or("Detectat")
                    )
                } else {
                    self.sys_info.gpu_model.clone()
                };
                cols[1].label(
                    RichText::new(format!("GPU: {}", gpu_summary))
                        .size(12.5)
                        .color(INK_2),
                );
            });

            if !self.sys_info.gpus.is_empty() {
                ui.add_space(4.0);
                for g in &self.sys_info.gpus {
                    let kind = if g.is_integrated { "iGPU" } else { "dGPU" };
                    ui.label(
                        RichText::new(format!("• [{}] {} ({})", kind, g.name, g.vendor.label()))
                            .size(11.5)
                            .color(INK_3),
                    );
                }
            }

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Card strict informativ (nu modifică /etc sau setările kernel). Toate optimizările Linux sunt per-instanță, user-space și reversibile din state.json.",
                )
                .size(11.5)
                .color(INK_3),
            );
        });
    }

    fn render_gpu_drivers_card(&mut self, ui: &mut egui::Ui) {
        let mut pending_install: Option<(String, DriverPackage)> = None;
        let mut trigger_check = false;
        let mut open_url: Option<String> = None;

        let any_sodium_bad = self.gpu_driver_reports.iter().any(|r| r.sodium_incompatible)
            || self.sys_info.gpus.iter().any(is_intel_sodium_incompatible);

        tip_card(ui, false, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    display_text("Driver Placă Video (NVIDIA / AMD / Intel)", 16.5).color(INK),
                );
                if any_sodium_bad {
                    badge_pill(ui, "INCOMPATIBIL SODIUM", BadgeTone::Danger);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let check_enabled = !self.drivers_checking && self.busy_label.is_none();
                    if ui
                        .add_enabled_ui(check_enabled, |ui| {
                            pixel_button(ui, "Verifică drivere GPU", PixelBtnKind::Stone)
                        })
                        .inner
                        .clicked()
                    {
                        trigger_check = true;
                    }
                    if self.drivers_checking {
                        ui.spinner();
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Descarcă și instalează automat ultimul driver oficial pentru placa ta video (integrată sau dedicată) exclusiv de pe serverele NVIDIA, AMD sau Intel. La instalare, aplicația se închide scurt și repornește automat pentru a evita blocajele OpenGL.",
                )
                .size(12.5)
                .color(INK_2),
            );

            if !self.last_driver_outcomes.is_empty() {
                ui.add_space(6.0);
                let all_ok = self.last_driver_outcomes.iter().all(|o| o.ok);
                let border = if all_ok { SUCCESS } else { WARNING };
                let bg = if all_ok {
                    Color32::from_rgb(12, 34, 22)
                } else {
                    Color32::from_rgb(42, 30, 12)
                };
                let mut clear_outcomes = false;
                egui::Frame::none()
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(Rounding::ZERO)
                    .inner_margin(Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Rezultatul ultimei instalări de drivere GPU:")
                                    .strong()
                                    .color(border),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if pixel_button(ui, "Închide", PixelBtnKind::Stone).clicked() {
                                    clear_outcomes = true;
                                }
                            });
                        });
                        for out in &self.last_driver_outcomes {
                            ui.label(
                                RichText::new(format!("• {} ({}): {}", out.title, out.adapter_name, out.message))
                                    .size(12.0)
                                    .color(INK),
                            );
                        }
                    });
                if clear_outcomes {
                    self.last_driver_outcomes.clear();
                }
            }

            if any_sodium_bad {
                ui.add_space(6.0);
                warning_tip_card(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "Atenție: driverul Intel instalat (10.18.10.xxxx) este prea vechi pentru Sodium (necesar minim 10.18.10.5161). Actualizează-l mai jos pentru a evita blocarea Minecraft la pornire.",
                        )
                        .size(12.0)
                        .color(WARNING),
                    );
                });
            }

            if let Some((ref adapter_name, ref msg, frac)) = self.driver_install_progress {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("{}: {}", adapter_name, msg))
                            .strong()
                            .color(CYAN),
                    );
                });
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new(frac.clamp(0.02, 1.0))
                        .fill(VIOLET)
                        .show_percentage(),
                );
            }

            ui.add_space(8.0);

            if self.sys_info.gpus.is_empty() {
                ui.label(
                    RichText::new(
                        "Nu a fost detectată nicio placă video fizică. Caută manual cel mai nou driver oficial de la producătorul sistemului.",
                    )
                    .size(12.0)
                    .color(INK_3),
                );
            } else {
                let busy = self.busy_label.is_some();
                for gpu in &self.sys_info.gpus {
                    let report = self
                        .gpu_driver_reports
                        .iter()
                        .find(|r| r.adapter.name == gpu.name && r.adapter.pci_device_id == gpu.pci_device_id);
                    let sodium_bad = report
                        .map(|r| r.sodium_incompatible)
                        .unwrap_or_else(|| is_intel_sodium_incompatible(gpu));

                    egui::Frame::none()
                        .fill(PANEL_2)
                        .stroke(Stroke::new(1.0_f32, if sodium_bad { WARNING } else { LINE_STRONG }))
                        .rounding(Rounding::ZERO)
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&gpu.name).strong().color(INK));
                                badge_pill(ui, gpu.vendor.label(), BadgeTone::Cyan);
                                if gpu.is_integrated {
                                    badge_pill(ui, "Integrată", BadgeTone::Muted);
                                }
                                let ver_label = if gpu.driver_version.is_empty() {
                                    "Versiune necunoscută".into()
                                } else {
                                    format!("Instalat: {}", gpu.driver_version)
                                };
                                ui.label(RichText::new(ver_label).size(12.0).color(INK_2));
                            });
                            ui.add_space(4.0);

                            match report.map(|r| &r.status) {
                                None => {
                                    if self.drivers_checking {
                                        ui.label(
                                            RichText::new("Se verifică ultima versiune oficială...")
                                                .size(12.0)
                                                .color(INK_3),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("Apasă „Verifică drivere GPU” pentru a verifica disponibilitatea unui driver oficial mai nou.")
                                                .size(12.0)
                                                .color(INK_3),
                                        );
                                    }
                                }
                                Some(DriverCheckStatus::AlreadyUpToDate { latest_version, note }) => {
                                    ui.horizontal_wrapped(|ui| {
                                        badge_pill(ui, &format!("La zi ({})", latest_version), BadgeTone::Success);
                                        ui.label(RichText::new(note).size(12.0).color(SUCCESS));
                                    });
                                }
                                Some(DriverCheckStatus::UpdateAvailable { package, reason }) => {
                                    ui.horizontal_wrapped(|ui| {
                                        badge_pill(
                                            ui,
                                            if sodium_bad { "Actualizare critică" } else { "Actualizare disponibilă" },
                                            if sodium_bad { BadgeTone::Danger } else { BadgeTone::Violet },
                                        );
                                        ui.label(RichText::new(reason).size(12.0).color(INK));
                                    });
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(&package.notes)
                                            .size(11.5)
                                            .color(INK_3),
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        let resp = ui.add_enabled_ui(!busy, |ui| {
                                            pixel_button_sized(
                                                ui,
                                                "Instalează / Actualizează driverul GPU",
                                                PixelBtnKind::Primary,
                                                Vec2::new(290.0, 36.0),
                                                13.5,
                                            )
                                        });
                                        if resp.inner.clicked() {
                                            pending_install = Some((gpu.name.clone(), package.clone()));
                                        }
                                        if pixel_button(ui, "Pagina oficială", PixelBtnKind::Stone).clicked() {
                                            open_url = Some(manual_portal_for_vendor(gpu.vendor).into());
                                        }
                                    });
                                }
                                Some(DriverCheckStatus::ManualSearchRequired { reason, manual_url }) => {
                                    ui.horizontal_wrapped(|ui| {
                                        badge_pill(ui, "Căutare manuală necesară", BadgeTone::Warning);
                                        ui.label(RichText::new(reason).size(12.0).color(WARNING));
                                    });
                                    ui.add_space(6.0);
                                    if pixel_button(ui, "Deschide pagina oficială", PixelBtnKind::Stone).clicked() {
                                        open_url = Some(manual_url.clone());
                                    }
                                }
                                Some(DriverCheckStatus::CheckFailed { error, manual_url }) => {
                                    ui.horizontal_wrapped(|ui| {
                                        badge_pill(ui, "Verificare eșuată", BadgeTone::Muted);
                                        ui.label(RichText::new(error).size(12.0).color(INK_2));
                                    });
                                    ui.add_space(6.0);
                                    if pixel_button(ui, "Deschide pagina oficială", PixelBtnKind::Stone).clicked() {
                                        open_url = Some(manual_url.clone());
                                    }
                                }
                            }
                        });
                    ui.add_space(6.0);
                }
            }
        });

        if trigger_check {
            self.trigger_driver_check(ui.ctx());
        }
        if let Some((adapter_name, pkg)) = pending_install {
            self.trigger_driver_install(ui.ctx(), adapter_name, pkg);
        }
        if let Some(url) = open_url {
            if is_allowed_https_url(&url, DRIVER_ALLOWED_HOSTS) {
                let _ = open::that(url);
            }
        }
    }

    fn render_tweaks_tab(&mut self, ui: &mut egui::Ui) {
        let title = if cfg!(target_os = "linux") {
            "2. Optimizări Linux (zero-root, user-space, reversibile)"
        } else {
            "2. Optimizări Windows 10/11 (reversibile)"
        };
        ui.label(display_text(title, 22.0).color(INK));
        ui.label(
            RichText::new(
                "Alege ce vrei să îmbunătățești. Fiecare opțiune salvează setarea originală și poate fi anulată oricând cu 1 click.",
            )
            .color(INK_2),
        );
        ui.add_space(8.0);

        if cfg!(target_os = "linux") {
            let wrapper_path = self.paths.linux_launch_wrapper_script();
            if wrapper_path.exists() {
                tip_card(ui, false, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        badge_pill(ui, "WRAPPER ACTIV", BadgeTone::Success);
                        ui.label(
                            RichText::new(format!(
                                "Wrapper comandă pentru Prism / MultiMC / Modrinth: {}",
                                wrapper_path.display()
                            ))
                            .size(12.0)
                            .color(INK),
                        );
                        if pixel_button(ui, "Copiază calea wrapper", PixelBtnKind::Stone).clicked() {
                            ui.ctx()
                                .copy_text(wrapper_path.to_string_lossy().to_string());
                            self.push_status("Calea scriptului crp-launch.sh a fost copiată.");
                        }
                    });
                });
                ui.add_space(8.0);
            }
        }

        ui.horizontal_wrapped(|ui| {
            if pixel_button(ui, "Aplică toate recomandările", PixelBtnKind::Primary).clicked() {
                self.apply_recommended_tweaks();
            }

            if pixel_button(
                ui,
                "Activează toate (inclusiv avansate)",
                PixelBtnKind::Stone,
            )
            .clicked()
            {
                self.apply_all_applicable_tweaks();
            }

            if pixel_button(ui, "Revenire totală la original", PixelBtnKind::Danger).clicked() {
                self.revert_everything_to_original();
            }

            ui.separator();
            ui.label(RichText::new("Caută:").color(INK_2));
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .desired_width(180.0)
                    .hint_text(if cfg!(target_os = "linux") {
                        "ex. gamemode, PRIME, Wayland..."
                    } else {
                        "ex. NVIDIA, FPS, OneDrive..."
                    }),
            );
        });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.selected_category.is_none(), "Toate")
                .clicked()
            {
                self.selected_category = None;
            }
            for cat in TweakCategory::for_current_os() {
                let is_sel = self.selected_category == Some(*cat);
                if ui.selectable_label(is_sel, cat.label_ro()).clicked() {
                    self.selected_category = Some(*cat);
                }
            }
        });

        ui.add_space(8.0);
        let query = self.search_query.trim().to_ascii_lowercase();
        let tweaks = all_tweaks();

        egui::ScrollArea::vertical().show(ui, |ui| {
            for tweak in tweaks {
                if let Some(cat) = self.selected_category {
                    if tweak.category != cat {
                        continue;
                    }
                }
                if !query.is_empty()
                    && !tweak.name_ro.to_ascii_lowercase().contains(&query)
                    && !tweak.description_ro.to_ascii_lowercase().contains(&query)
                {
                    continue;
                }

                let is_applied = self.backup_state.is_tweak_applied(tweak.id);
                let (applicable, skip_reason) = tweak.applicability(&self.sys_info);

                tip_card(ui, false, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tweak.name_ro).strong().size(14.0).color(INK));

                        let risk_tone = match tweak.risk {
                            RiskLevel::Safe => BadgeTone::Success,
                            RiskLevel::Moderate => BadgeTone::Warning,
                            RiskLevel::Caution => BadgeTone::Danger,
                        };
                        badge_pill(ui, tweak.risk.label_ro(), risk_tone);

                        if tweak.recommended {
                            badge_pill(ui, "Recomandat", BadgeTone::Violet);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if is_applied {
                                if pixel_button(ui, "Dezactivează (Revino)", PixelBtnKind::Stone)
                                    .clicked()
                                    && self.guard_can_modify()
                                {
                                    match revert_tweak(tweak.id, &mut self.backup_state) {
                                        Ok(msg) => {
                                            self.save_backups();
                                            self.push_status(msg);
                                            self.send_telemetry_if_consented();
                                        }
                                        Err(e) => self.push_status(format!("Eroare: {}", e)),
                                    }
                                }
                                badge_pill(ui, "Activ", BadgeTone::Success);
                            } else {
                                ui.add_enabled_ui(applicable, |ui| {
                                    if pixel_button(ui, "Aplică", PixelBtnKind::Primary).clicked()
                                        && self.guard_can_modify()
                                    {
                                        match apply_tweak(
                                            tweak.id,
                                            &self.sys_info,
                                            &mut self.backup_state,
                                        ) {
                                            Ok(msg) => {
                                                self.save_backups();
                                                self.push_status(msg);
                                                self.send_telemetry_if_consented();
                                            }
                                            Err(e) => self.push_status(format!("Eroare: {}", e)),
                                        }
                                    }
                                });
                            }
                        });
                    });

                    ui.add_space(3.0);
                    ui.label(RichText::new(tweak.description_ro).size(12.5).color(INK_2));

                    if tweak.id == "fixed_pagefile_4gb" {
                        if let Some((init_mb, max_mb)) = compute_recommended_pagefile_mb(
                            self.sys_info.total_ram_mb,
                            c_drive_free_gb(),
                        ) {
                            let ram_gb = (self.sys_info.total_ram_mb as f64 / 1024.0).round() as u64;
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(format!(
                                    "Configurație calculată automat pentru PC-ul tău ({} GB RAM): C:\\pagefile.sys {} MB -> {} MB",
                                    ram_gb, init_mb, max_mb
                                ))
                                .size(12.0)
                                .color(CYAN),
                            );
                        }
                    }

                    if let Some(warn) = tweak.warning_ro {
                        ui.add_space(2.0);
                        ui.label(RichText::new(warn).size(12.0).color(WARNING));
                    }
                    if let Some(reason) = skip_reason {
                        ui.add_space(2.0);
                        ui.label(RichText::new(reason).size(12.0).color(WARNING));
                    }
                });
                ui.add_space(6.0);
            }
        });
    }

    fn render_minecraft_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(display_text("3. Minecraft & Moduri", 22.0).color(INK));
        ui.label(
            RichText::new(
                "3 pași simpli: alegi launcher-ul și instalezi 'crpoptimizer', setezi rezoluția 3D pentru FPS mai mare și alegi nivelul grafic. Opțiunile tale rămân salvate automat.",
            )
            .color(INK_2),
        );
        ui.add_space(8.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Card 1: Launcher choice + ONE single primary button
            tip_card(ui, true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        display_text("Pasul 1. Alege launcher-ul și instalează 'crpoptimizer'", 16.5)
                            .color(VIOLET_2),
                    );
                    if self.selected_launcher().detected_on_disk {
                        badge_pill(ui, "Detectat", BadgeTone::Success);
                    } else {
                        badge_pill(ui, "Alege manual", BadgeTone::Warning);
                    }
                    if self.selected_launcher().is_flatpak {
                        badge_pill(ui, "FLATPAK", BadgeTone::Cyan);
                    }
                });
                ui.add_space(6.0);

                let current_name = self.selected_launcher().kind.display_name().to_string();
                let mut launcher_changed = false;
                egui::ComboBox::from_label("Launcher-ul tău")
                    .selected_text(&current_name)
                    .width(300.0)
                    .show_ui(ui, |ui| {
                        for (idx, item) in self.launchers.iter().enumerate() {
                            let tag = match (item.detected_on_disk, item.is_flatpak) {
                                (true, true) => {
                                    format!("{} [Detectat · Flatpak]", item.kind.display_name())
                                }
                                (true, false) => {
                                    format!("{} [Detectat]", item.kind.display_name())
                                }
                                (false, true) => {
                                    format!("{} [Flatpak]", item.kind.display_name())
                                }
                                (false, false) => item.kind.display_name().to_string(),
                            };
                            if ui
                                .selectable_value(&mut self.selected_launcher_idx, idx, tag)
                                .clicked()
                            {
                                self.custom_mc_dir =
                                    item.game_dir.to_string_lossy().to_string();
                                launcher_changed = true;
                            }
                        }
                    });
                if launcher_changed {
                    self.save_user_prefs();
                    self.sync_world_resolution_from_disk();
                }

                ui.add_space(4.0);
                ui.label(
                    RichText::new(&self.selected_launcher().note_ro)
                        .size(12.5)
                        .color(INK_2),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Un singur buton pregătește tot: Java 25, GPU la performanță maximă, profilul 'crpoptimizer', cele 20 de moduri verificate, nivelul grafic și rezoluția 3D salvată.",
                    )
                    .size(12.0)
                    .color(INK_3),
                );

                ui.add_space(10.0);
                let busy = self.busy_label.is_some();
                let is_ready = self.installed_javaw.is_some()
                    && self.launcher_install_summary.is_some();
                ui.horizontal_wrapped(|ui| {
                    let resp = ui.add_enabled_ui(!busy, |ui| {
                        pixel_button_sized(
                            ui,
                            &format!(
                                "Salvează și instalează '{}' pe acest launcher",
                                CRP_INSTANCE_NAME
                            ),
                            PixelBtnKind::Primary,
                            Vec2::new(380.0, 42.0),
                            14.0,
                        )
                    });
                    if resp.inner.clicked() {
                        self.trigger_install_single_launcher(ui.ctx());
                    }

                    let can_sync = !busy && self.mod_sync_status.instance_exists;
                    let sync_btn_kind = if self.mod_sync_status.needs_sync() {
                        PixelBtnKind::Primary
                    } else {
                        PixelBtnKind::Stone
                    };
                    if ui
                        .add_enabled_ui(can_sync, |ui| {
                            pixel_button_sized(
                                ui,
                                "Actualizează modurile instanței",
                                sync_btn_kind,
                                Vec2::new(250.0, 42.0),
                                13.5,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        self.trigger_sync_instance_mods(ui.ctx(), false);
                    }
                });

                ui.add_space(6.0);
                if self.mod_sync_status.instance_exists {
                    ui.horizontal_wrapped(|ui| {
                        if self.mod_sync_status.needs_sync() {
                            badge_pill(ui, "Actualizare moduri disponibilă", BadgeTone::Warning);
                            ui.label(
                                RichText::new(format!(
                                    "{} (modurile adăugate de tine nu sunt șterse).",
                                    self.mod_sync_status.summary_ro()
                                ))
                                .size(12.0)
                                .color(INK_2),
                            );
                        } else if self.mod_sync_status.up_to_date_count > 0 {
                            badge_pill(ui, "Moduri la zi", BadgeTone::Success);
                            ui.label(
                                RichText::new(format!(
                                    "Apoi deschide launcher-ul și pornește '{}'.",
                                    CRP_INSTANCE_NAME
                                ))
                                .size(12.0)
                                .color(SUCCESS),
                            );
                        }
                    });
                } else if is_ready || self.installed_javaw.is_some() {
                    badge_pill(
                        ui,
                        &format!(
                            "Apoi deschide launcher-ul și pornește '{}'.",
                            CRP_INSTANCE_NAME
                        ),
                        BadgeTone::Success,
                    );
                }

                if let Some(lines) = self.launcher_install_summary.clone() {
                    ui.add_space(8.0);
                    egui::Frame::none()
                        .fill(Color32::from_rgb(12, 34, 22))
                        .stroke(Stroke::new(1.0_f32, SUCCESS))
                        .rounding(Rounding::ZERO)
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Gata! Apoi deschide launcher-ul și pornește '{}'.",
                                    CRP_INSTANCE_NAME
                                ))
                                .strong()
                                .color(SUCCESS),
                            );
                            ui.add_space(3.0);
                            for line in lines {
                                ui.label(RichText::new(format!("• {}", line)).size(12.0).color(INK));
                            }
                            if !self.launcher_install_warnings.is_empty() {
                                ui.add_space(4.0);
                                for w in &self.launcher_install_warnings {
                                    ui.label(
                                        RichText::new(format!("• {}", w))
                                            .size(11.5)
                                            .color(WARNING),
                                    );
                                }
                            }
                        });
                }
            });

            ui.add_space(8.0);

            // Card 2: Interactive 3D Internal Resolution + Live Preview
            self.render_world_resolution_card(ui);

            ui.add_space(8.0);

            // Card 3: Simple 4-tier graphics level selector
            tip_card(ui, false, |ui| {
                let auto_tier = recommended_preset_for_system(&self.sys_info);
                ui.horizontal_wrapped(|ui| {
                    ui.label(display_text("Pasul 3. Nivel grafic", 16.5).color(VIOLET_2));
                    badge_pill(ui, "Salvat automat", BadgeTone::Violet);
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Alege cât de ușor să ruleze jocul. Tastele, sensibilitatea și limba ta rămân neschimbate.",
                    )
                    .size(12.5)
                    .color(INK_2),
                );
                ui.add_space(6.0);

                for tier in PresetTier::ALL {
                    let label = if *tier == auto_tier {
                        format!("{} [Recomandat pentru PC-ul tău]", tier.label_ro())
                    } else {
                        tier.label_ro().to_string()
                    };
                    if ui.radio_value(&mut self.preset_tier, *tier, label).clicked() {
                        if !self.world_res_user_customized {
                            self.world_res_config =
                                WorldResolutionConfig::default_for_tier(self.preset_tier);
                        }
                        self.save_user_prefs();
                    }
                }

                ui.add_space(8.0);
                if ui
                    .checkbox(
                        &mut self.streamer_mode,
                        "Streamer Mode (fără auto-pause la Alt+Tab și fără limitare FPS în fundal)",
                    )
                    .changed()
                {
                    let mc_dir = self.current_mc_dir();
                    if let Err(err) = crate::minecraft::presets::set_streamer_mode_for_mc_dir(
                        &mc_dir,
                        self.streamer_mode,
                    ) {
                        self.push_status(format!("Eroare Streamer Mode: {}", err));
                    } else {
                        self.push_status(format!(
                            "Streamer Mode: {} (salvat în config/crpoptimizerengine.json).",
                            if self.streamer_mode { "ACTIV" } else { "OPRIT" }
                        ));
                    }
                }

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if pixel_button(ui, "Aplică nivelul grafic", PixelBtnKind::Primary).clicked() {
                        self.apply_mc_preset();
                    }
                    if pixel_button(
                        ui,
                        "Restaurează setările originale",
                        PixelBtnKind::Stone,
                    )
                    .clicked()
                    {
                        self.restore_mc_preset();
                    }
                });
            });

            ui.add_space(8.0);

            // Collapsed Card 4: Optional Advanced Controls (closed by default)
            tip_card(ui, false, |ui| {
                ui.collapsing("Opțiuni avansate (opțional)", |ui| {
                    ui.add_space(4.0);

                    // Custom Minecraft folder picker
                    ui.label(
                        RichText::new("Folder Minecraft personalizat")
                            .strong()
                            .size(13.0)
                            .color(INK),
                    );
                    ui.horizontal(|ui| {
                        let dir_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.custom_mc_dir)
                                .desired_width(380.0),
                        );
                        if dir_resp.lost_focus() {
                            self.save_user_prefs();
                            self.sync_world_resolution_from_disk();
                        }
                        #[cfg(any(windows, target_os = "linux"))]
                        if pixel_button(ui, "Alege folder...", PixelBtnKind::Stone).clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                self.custom_mc_dir = folder.to_string_lossy().to_string();
                                self.save_user_prefs();
                                self.sync_world_resolution_from_disk();
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Manual RAM, GC & JVM preview
                    let rec_ram = compute_recommended_ram_mb(self.sys_info.total_ram_mb);
                    ui.label(
                        RichText::new("Memorie RAM și motor Java")
                            .strong()
                            .size(13.0)
                            .color(INK),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Status Java 25: {}",
                            self.java_release_label
                        ))
                        .size(12.0)
                        .color(INK_2),
                    );
                    if let Some(p) = &self.installed_javaw {
                        let bin_label = if cfg!(target_os = "linux") {
                            "Cale bin/java"
                        } else {
                            "Cale javaw.exe"
                        };
                        ui.label(
                            RichText::new(format!("{}: {}", bin_label, p.display()))
                                .size(11.5)
                                .color(SUCCESS),
                        );
                    }
                    let mut java_prefs_changed = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label("RAM alocat (-Xmx):");
                        if ui
                            .add(egui::Slider::new(&mut self.ram_mb, 768..=12288).suffix(" MB"))
                            .changed()
                        {
                            java_prefs_changed = true;
                        }
                        if pixel_button(
                            ui,
                            &format!("Recomandat ({} MB)", rec_ram),
                            PixelBtnKind::Stone,
                        )
                        .clicked()
                        {
                            self.ram_mb = rec_ram;
                            java_prefs_changed = true;
                        }
                    });
                    if ui
                        .radio_value(&mut self.gc_mode, GcMode::G1Gc, GcMode::G1Gc.label_ro())
                        .clicked()
                    {
                        java_prefs_changed = true;
                    }
                    if ui
                        .radio_value(
                            &mut self.gc_mode,
                            GcMode::GenerationalZgc,
                            GcMode::GenerationalZgc.label_ro(),
                        )
                        .clicked()
                    {
                        java_prefs_changed = true;
                    }
                    if java_prefs_changed {
                        self.save_user_prefs();
                    }

                    let mut jvm_preview = build_jvm_args_for_profile(
                        self.ram_mb,
                        self.gc_mode,
                        self.sys_info.total_ram_mb,
                        self.sys_info.logical_cores,
                        self.sys_info.storage_kind,
                    );
                    ui.label(
                        RichText::new(
                            "Argumente JVM (pentru clienți cu profil blocat):",
                        )
                        .size(11.5)
                        .color(INK_3),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut jvm_preview)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Manual re-download triggers (power users only)
                    ui.label(
                        RichText::new("Re-descărcare manuală componente")
                            .strong()
                            .size(13.0)
                            .color(INK),
                    );
                    let busy = self.busy_label.is_some();
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                pixel_button(ui, "Doar Java 25", PixelBtnKind::Stone)
                            })
                            .inner
                            .clicked()
                        {
                            self.trigger_install_java(ui.ctx());
                        }
                        if self.installed_javaw.is_some()
                            && pixel_button(
                                ui,
                                "Actualizează doar profilul Java",
                                PixelBtnKind::Stone,
                            )
                            .clicked()
                        {
                            self.apply_launcher_java_profile();
                        }
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                pixel_button(ui, "Doar Fabric", PixelBtnKind::Stone)
                            })
                            .inner
                            .clicked()
                        {
                            self.trigger_install_fabric(ui.ctx());
                        }
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                pixel_button(ui, "Doar modurile", PixelBtnKind::Stone)
                            })
                            .inner
                            .clicked()
                        {
                            self.trigger_install_mods(ui.ctx());
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Individual mod toggles
                    let enabled_mods = self.curated_mods.iter().filter(|m| m.enabled).count();
                    ui.label(
                        RichText::new(format!(
                            "Lista modurilor ({}/{} active, verificate SHA-256 / SHA-512):",
                            enabled_mods,
                            self.curated_mods.len()
                        ))
                        .strong()
                        .size(13.0)
                        .color(INK),
                    );
                    let mut mods_changed = false;
                    for m in &mut self.curated_mods {
                        if ui
                            .checkbox(
                                &mut m.enabled,
                                format!(
                                    "{} ({}) - {}",
                                    m.display_name, m.version_label, m.description_ro
                                ),
                            )
                            .changed()
                        {
                            mods_changed = true;
                        }
                    }
                    if mods_changed {
                        self.refresh_mod_sync_status();
                    }
                });
            });
        });
    }

    fn render_world_resolution_card(&mut self, ui: &mut egui::Ui) {
        let mut prefs_dirty = false;
        tip_card(ui, false, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    display_text("Pasul 2. Rezoluție 3D (pentru FPS mai mare)", 16.5)
                        .color(VIOLET_2),
                );
                match self.world_res_config.mode {
                    WorldResolutionMode::Auto => {
                        badge_pill(
                            ui,
                            &format!("Auto ({} FPS)", self.world_res_config.target_fps),
                            BadgeTone::Cyan,
                        );
                    }
                    WorldResolutionMode::Manual(pct) => {
                        let tone = if pct >= 100 {
                            BadgeTone::Muted
                        } else {
                            BadgeTone::Violet
                        };
                        badge_pill(ui, &format!("{}%", pct), tone);
                    }
                }
                if self.world_res_user_customized {
                    badge_pill(ui, "Salvat", BadgeTone::Success);
                } else if self.world_res_loaded_from_disk {
                    badge_pill(ui, "Detectat", BadgeTone::Success);
                }
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Redu doar claritatea lumii 3D pentru mai multe FPS pe plăci video slabe. Chat-ul, telefonul și meniurile Cartier RP rămân 100% clare.",
                )
                .size(12.5)
                .color(INK_2),
            );
            ui.add_space(8.0);

            let is_auto = matches!(self.world_res_config.mode, WorldResolutionMode::Auto);

            // Quick preset buttons (50%, 65%, 75%, 85%, 100%, Auto)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Rapid:").size(12.0).color(INK_3));
                for pct in [50u8, 65, 75, 85, 100] {
                    let selected = self.world_res_config.mode == WorldResolutionMode::Manual(pct);
                    if pixel_button(
                        ui,
                        &format!("{}%", pct),
                        if selected {
                            PixelBtnKind::Primary
                        } else {
                            PixelBtnKind::Stone
                        },
                    )
                    .clicked()
                    {
                        self.world_res_config.mode = WorldResolutionMode::Manual(pct);
                        self.world_res_user_customized = true;
                        self.world_res_feedback = None;
                        prefs_dirty = true;
                    }
                }
                if pixel_button(
                    ui,
                    "Auto",
                    if is_auto {
                        PixelBtnKind::Primary
                    } else {
                        PixelBtnKind::Stone
                    },
                )
                .clicked()
                {
                    self.world_res_config.mode = WorldResolutionMode::Auto;
                    self.world_res_user_customized = true;
                    self.world_res_feedback = None;
                    prefs_dirty = true;
                }
            });

            ui.add_space(6.0);

            // Slider (Manual) or Target FPS selector (Auto)
            match self.world_res_config.mode {
                WorldResolutionMode::Manual(mut pct) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Rezoluție 3D:").size(12.5).color(INK));
                        let slider = egui::Slider::new(&mut pct, 50..=100)
                            .step_by(5.0)
                            .suffix("%");
                        if ui.add(slider).changed() {
                            self.world_res_config.mode =
                                WorldResolutionMode::Manual(pct.clamp(50, 100));
                            self.world_res_user_customized = true;
                            self.world_res_feedback = None;
                            prefs_dirty = true;
                        }
                        ui.label(
                            RichText::new(format!(
                                "(valoare: {})",
                                format_world_resolution_scale(self.world_res_config.mode)
                            ))
                            .size(11.5)
                            .color(INK_3),
                        );
                    });
                }
                WorldResolutionMode::Auto => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Țintă FPS (Auto):").size(12.5).color(INK));
                        for fps in [30u32, 45, 60] {
                            let active = self.world_res_config.target_fps == fps;
                            if pixel_button(
                                ui,
                                &format!("{} FPS", fps),
                                if active {
                                    PixelBtnKind::Primary
                                } else {
                                    PixelBtnKind::Stone
                                },
                            )
                            .clicked()
                            {
                                self.world_res_config.target_fps = fps;
                                self.world_res_user_customized = true;
                                self.world_res_feedback = None;
                                prefs_dirty = true;
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Modul Auto reglează singur rezoluția 3D între 50% și 100% ca să păstreze FPS-ul dorit. Imaginea de mai jos arată un exemplu la 60%.",
                        )
                        .size(11.5)
                        .color(CYAN),
                    );
                }
            }

            ui.add_space(8.0);

            // Live Visual Preview Widget (cached per scale_pct)
            let preview_pct: u8 = match self.world_res_config.mode {
                WorldResolutionMode::Auto => 60,
                WorldResolutionMode::Manual(pct) => pct.clamp(50, 100),
            };

            if let Some(ref src) = self.preview_source {
                let ctx = ui.ctx().clone();
                let tex = self.preview_textures.entry(preview_pct).or_insert_with(|| {
                    let img = generate_scaled_preview_color_image(src, preview_pct);
                    ctx.load_texture(
                        format!("world_res_preview_{}", preview_pct),
                        img,
                        TextureOptions::LINEAR,
                    )
                });

                let preview_w = ui.available_width().clamp(320.0, 560.0);
                let preview_h = (preview_w * 9.0 / 16.0).round();
                let (rect, _resp) =
                    ui.allocate_exact_size(Vec2::new(preview_w, preview_h), Sense::hover());

                egui::Image::new((tex.id(), rect.size())).paint_at(ui, rect);

                let painter = ui.painter();
                painter.rect_stroke(rect, Rounding::ZERO, Stroke::new(1.5_f32, LINE_STRONG));

                // Top-left 100%-sharp Cartier RP HUD badge overlay
                let tl_text = "CARTIER RP | HUD 100% Clar";
                let tl_galley = painter.layout_no_wrap(
                    tl_text.to_string(),
                    FontId::proportional(11.5),
                    INK,
                );
                let dot_space = 12.0;
                let pad_x = 8.0;
                let pad_y = 5.0;
                let tl_min = rect.left_top() + Vec2::new(10.0, 10.0);
                let tl_size = Vec2::new(
                    tl_galley.size().x + pad_x * 2.0 + dot_space,
                    tl_galley.size().y + pad_y * 2.0,
                );
                let tl_rect = Rect::from_min_size(tl_min, tl_size);
                painter.rect_filled(
                    tl_rect,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(11, 7, 22, 228),
                );
                painter.rect_stroke(tl_rect, Rounding::ZERO, Stroke::new(1.0_f32, VIOLET));
                painter.circle_filled(
                    Pos2::new(tl_rect.left() + pad_x + 3.5, tl_rect.center().y),
                    3.5,
                    SUCCESS,
                );
                painter.galley(
                    Pos2::new(tl_rect.left() + pad_x + dot_space, tl_rect.top() + pad_y),
                    tl_galley,
                    INK,
                );

                // Bottom-right 100%-sharp HUD status badge overlay
                let br_text = match self.world_res_config.mode {
                    WorldResolutionMode::Auto => format!(
                        "3D: Auto (60% demo, {} FPS) | Meniuri & Telefon: 100%",
                        self.world_res_config.target_fps
                    ),
                    WorldResolutionMode::Manual(pct) => {
                        format!("3D: {}% | Meniuri & Telefon: 100%", pct.clamp(50, 100))
                    }
                };
                let br_galley = painter.layout_no_wrap(br_text, FontId::proportional(11.5), INK);
                let br_size = Vec2::new(
                    br_galley.size().x + pad_x * 2.0,
                    br_galley.size().y + pad_y * 2.0,
                );
                let br_max = rect.right_bottom() - Vec2::new(10.0, 10.0);
                let br_rect = Rect::from_min_max(br_max - br_size, br_max);
                painter.rect_filled(
                    br_rect,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(11, 7, 22, 234),
                );
                let br_stroke_col = if is_auto { CYAN } else { VIOLET_2 };
                painter.rect_stroke(br_rect, Rounding::ZERO, Stroke::new(1.0_f32, br_stroke_col));
                painter.galley(
                    Pos2::new(br_rect.left() + pad_x, br_rect.top() + pad_y),
                    br_galley,
                    INK,
                );
            }

            ui.add_space(8.0);

            // GPU fillrate savings estimate badge
            let (savings_label, savings_tone) = fillrate_savings_info_ro(
                self.world_res_config.mode,
                self.world_res_config.target_fps,
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Ajutor FPS estimat:").size(12.0).color(INK_3));
                badge_pill(ui, &savings_label, savings_tone);
            });

            ui.add_space(8.0);

            // Primary Save + Apply button
            ui.horizontal_wrapped(|ui| {
                if pixel_button(ui, "Salvează și aplică rezoluția 3D", PixelBtnKind::Primary)
                    .clicked()
                {
                    self.apply_world_resolution_only();
                }
                ui.label(
                    RichText::new(
                        "Se salvează în aplicație și în joc, și rămâne activă și când schimbi launcher-ul.",
                    )
                    .size(11.5)
                    .color(INK_3),
                );
            });

            if let Some(ref fb) = self.world_res_feedback {
                ui.add_space(4.0);
                let color = if fb.starts_with("Eroare") {
                    WARNING
                } else {
                    SUCCESS
                };
                ui.label(RichText::new(fb).size(12.0).color(color));
            }
        });
        if prefs_dirty {
            self.save_user_prefs();
        }
    }

    fn render_gamemode_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(display_text("4. Game Mode (înainte să intri în joc)", 21.0).color(INK));
        ui.add_space(8.0);

        tip_card(ui, true, |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.game_mode.active {
                    if pixel_button_sized(
                        ui,
                        "Oprește Game Mode și revino",
                        PixelBtnKind::Danger,
                        Vec2::new(260.0, 42.0),
                        14.5,
                    )
                    .clicked()
                    {
                        self.toggle_game_mode();
                    }

                    if pixel_button(ui, "Aplică din nou pe Minecraft pornit", PixelBtnKind::Stone)
                        .clicked()
                    {
                        self.refresh_game_mode_pinning();
                    }
                } else if pixel_button_sized(
                    ui,
                    "Activează Game Mode",
                    PixelBtnKind::Primary,
                    Vec2::new(240.0, 42.0),
                    15.0,
                )
                .clicked()
                {
                    self.toggle_game_mode();
                }
            });

            ui.add_space(8.0);
            if self.sys_info.hybrid_cpu.is_hybrid {
                ui.label(
                    RichText::new(format!(
                        "Minecraft primește cele {} fire rapide ale procesorului, iar aplicațiile din fundal sunt mutate pe cele {} fire economice.",
                        self.sys_info.hybrid_cpu.p_core_logical_count,
                        self.sys_info.hybrid_cpu.e_core_logical_count
                    ))
                    .color(SUCCESS),
                );
            } else {
                ui.label(
                    RichText::new(
                        "Game Mode dă prioritate jocului Minecraft, activează performanță maximă și eliberează memoria RAM nefolosită.",
                    )
                    .color(INK_2),
                );
            }

            ui.add_space(4.0);
            ui.label(
                RichText::new(if cfg!(target_os = "linux") {
                    "Pe Linux, optimizarea runtime se face sigur prin Feral GameMode (gamemoderun) fără drepturi root și fără închiderea forțată a proceselor."
                } else {
                    "Când oprești Game Mode sau închizi aplicația, Windows revine automat exact cum era înainte."
                })
                .size(12.0)
                .color(INK_3),
            );

            if let Some(rep) = &self.last_gamemode_report {
                ui.add_space(6.0);
                ui.label(RichText::new(&rep.summary_ro).size(12.5).color(CYAN));
            }
        });

        ui.add_space(10.0);

        if cfg!(target_os = "linux") {
            let gm_avail = self
                .sys_info
                .linux_diag
                .as_ref()
                .map(|d| d.gamemode_available)
                .unwrap_or(false);
            tip_card(ui, false, |ui| {
                ui.label(
                    display_text("Feral GameMode (gamemoderun) pe Linux", 15.5).color(VIOLET_2),
                );
                ui.add_space(4.0);
                badge_pill(
                    ui,
                    if gm_avail {
                        "gamemoderun detectat"
                    } else {
                        "gamemoderun lipsește"
                    },
                    if gm_avail {
                        BadgeTone::Success
                    } else {
                        BadgeTone::Warning
                    },
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Pe Linux nu folosim liste de procese Windows (.exe) și nu omorâm aplicații. Activează 'Wrapper Feral GameMode (gamemoderun)' din tab-ul 2. Optimizări Linux pentru optimizare automată a governor-ului CPU și I/O la lansarea Minecraft.",
                    )
                    .size(12.5)
                    .color(INK_2),
                );
            });
        } else {
            tip_card(ui, false, |ui| {
                ui.label(
                    display_text(
                        "Aplicații de fundal care pot fi închise la pornirea Game Mode",
                        15.5,
                    )
                    .color(VIOLET_2),
                );
                ui.label(
                    RichText::new(
                        "Procesele critice Windows și Minecraft (javaw.exe) sunt protejate permanent și nu vor fi închise niciodată. Discord și Steam sunt debifate implicit.",
                    )
                    .size(12.0)
                    .color(INK_2),
                );
                ui.add_space(6.0);

                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for cand in &mut self.close_candidates {
                        ui.checkbox(
                            &mut cand.enabled,
                            format!("{} ({})", cand.label_ro, cand.process_name),
                        );
                    }
                });
            });
        }
    }

    fn render_cleaner_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(display_text("5. Curățare Sigură Minecraft", 22.0).color(INK));
        ui.add_space(8.0);

        tip_card(ui, true, |ui| {
            badge_pill(ui, "GARANȚIE DE SIGURANȚĂ", BadgeTone::Success);
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Curățarea șterge doar fișiere vechi și temporare. NU atinge niciodată lumile tale, conturile, pozele, serverele, tastele, modurile sau resource pack-urile.",
                )
                .color(INK),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Folder analizat: {}", self.custom_mc_dir))
                    .size(12.0)
                    .color(INK_2),
            );
            ui.add_space(8.0);

            if pixel_button(
                ui,
                "Scanează fișierele temporare (fără ștergere)",
                PixelBtnKind::Primary,
            )
            .clicked()
            {
                let mc_dir = self.current_mc_dir();
                let preview = scan_cleanable(&mc_dir);
                self.push_status(format!(
                    "Scanare finalizată: {} fișiere temporare ({}).",
                    preview.candidates.len(),
                    format_bytes_human(preview.total_bytes)
                ));
                self.clean_preview = Some(preview);
            }
        });

        ui.add_space(10.0);

        if let Some(preview) = self.clean_preview.clone() {
            tip_card(ui, false, |ui| {
                ui.label(
                    display_text(
                        format!(
                            "Spațiu total care poate fi eliberat: {} ({} fișiere)",
                            format_bytes_human(preview.total_bytes),
                            preview.candidates.len()
                        ),
                        16.0,
                    )
                    .color(CYAN),
                );
                ui.add_space(6.0);

                ui.checkbox(
                    &mut self.clean_old_logs,
                    format!(
                        "{}: {} fișiere ({})",
                        CleanCategory::OldLogs.label_ro(),
                        preview.count_for(CleanCategory::OldLogs),
                        format_bytes_human(preview.bytes_for(CleanCategory::OldLogs))
                    ),
                );
                ui.checkbox(
                    &mut self.clean_crash_reports,
                    format!(
                        "{}: {} fișiere ({})",
                        CleanCategory::CrashReports.label_ro(),
                        preview.count_for(CleanCategory::CrashReports),
                        format_bytes_human(preview.bytes_for(CleanCategory::CrashReports))
                    ),
                );
                ui.checkbox(
                    &mut self.clean_fabric_cache,
                    format!(
                        "{}: {} fișiere ({})",
                        CleanCategory::FabricRemapCache.label_ro(),
                        preview.count_for(CleanCategory::FabricRemapCache),
                        format_bytes_human(preview.bytes_for(CleanCategory::FabricRemapCache))
                    ),
                );
                ui.checkbox(
                    &mut self.clean_web_cache,
                    format!(
                        "{}: {} fișiere ({})",
                        CleanCategory::LauncherWebCache.label_ro(),
                        preview.count_for(CleanCategory::LauncherWebCache),
                        format_bytes_human(preview.bytes_for(CleanCategory::LauncherWebCache))
                    ),
                );

                ui.add_space(10.0);
                if pixel_button(ui, "Curăță categoriile bifate", PixelBtnKind::Primary).clicked() {
                    self.execute_safe_clean(&preview);
                }
            });
        }
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(display_text("6. Cont, Backup-uri & Setări", 22.0).color(INK));
        ui.add_space(8.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Account & Telemetry Consent card
            tip_card(ui, true, |ui| {
                ui.label(display_text("Cont web Cartier RP (web.cartier-rp.com)", 16.0).color(VIOLET_2));
                ui.add_space(6.0);

                if let Some(sess) = self.session.clone() {
                    ui.horizontal_wrapped(|ui| {
                        badge_pill(
                            ui,
                            &format!("Conectat ca: {}", sess.user.display_label()),
                            BadgeTone::Success,
                        );
                        if pixel_button(ui, "Deconectare", PixelBtnKind::Danger).clicked() {
                            self.sign_out();
                        }
                        if pixel_button(ui, "Reia prezentarea de pornire", PixelBtnKind::Stone)
                            .clicked()
                        {
                            self.onboarding_state.completed = false;
                            self.onboarding_step = 0;
                            self.onboarding_hw_ack = false;
                            self.persist_onboarding();
                            self.push_status("Prezentarea de pornire a fost repornită.");
                        }
                    });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Consimțământ explicit pentru telemetrie și diagnostic")
                        .strong()
                        .size(13.0)
                        .color(INK),
                );
                ui.label(
                    RichText::new(
                        "Cu acordul tău explicit, aplicația trimite către web.cartier-rp.com (exclusiv HTTPS) doar informații tehnice de suport: versiunea Windows, modelul CPU/GPU, nuclee P/E, RAM total, launcher-ul selectat, versiunea Java, lista optimizărilor active și un hash SHA-256 hardware ireversibil. Nu colectăm fișiere personale sau parole.",
                    )
                    .size(12.0)
                    .color(INK_2),
                );

                let prev_consent = self.consent_checkbox;
                ui.checkbox(
                    &mut self.consent_checkbox,
                    "Sunt de acord cu trimiterea datelor tehnice de telemetrie și accept politica de confidențialitate Cartier RP.",
                );
                if self.consent_checkbox != prev_consent {
                    if let Some(sess) = &mut self.session {
                        sess.consent_accepted = self.consent_checkbox;
                        sess.consent_accepted_at = if self.consent_checkbox {
                            Some(Utc::now())
                        } else {
                            None
                        };
                        let _ = save_session(&self.paths.session_file, sess);
                    }
                    if self.consent_checkbox {
                        self.send_telemetry_if_consented();
                    }
                }
            });

            ui.add_space(8.0);

            // Connected Devices card
            tip_card(ui, false, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        display_text("Dispozitive conectate pe cont", 16.0).color(VIOLET_2),
                    );
                    let total_shown = self.account_devices.len().max(1);
                    badge_pill(
                        ui,
                        &format!(
                            "{} {}",
                            total_shown,
                            if total_shown == 1 {
                                "dispozitiv"
                            } else {
                                "dispozitive"
                            }
                        ),
                        if total_shown > 1 {
                            BadgeTone::Cyan
                        } else {
                            BadgeTone::Muted
                        },
                    );
                    if self.devices_loading {
                        ui.spinner();
                    } else if self.session.is_some()
                        && pixel_button(ui, "Reîmprospătează lista", PixelBtnKind::Stone).clicked()
                    {
                        self.refresh_account_devices();
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Dispozitiv curent: {} | {} | {} | {} GB RAM",
                        self.sys_info.device_name,
                        self.sys_info.cpu_model,
                        self.sys_info.gpu_model,
                        self.sys_info.total_ram_mb / 1024
                    ))
                    .size(12.0)
                    .color(INK_2),
                );
                if self.account_devices.len() > 1 {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Au fost detectate mai multe dispozitive cu configurații separate pe același cont Cartier RP. Fiecare dispozitiv își păstrează propriile specificații și poate fi verificat separat în panoul Owner.",
                        )
                        .size(11.5)
                        .color(CYAN),
                    );
                }
                if let Some(err) = &self.devices_error {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Lista dispozitivelor nu a putut fi actualizată: {}", err))
                            .size(11.5)
                            .color(WARNING),
                    );
                }
                if !self.account_devices.is_empty() {
                    ui.add_space(6.0);
                    for dev in &self.account_devices {
                        let is_here = is_local_device(dev, &self.sys_info.hwid);
                        let diff_hw = has_different_hardware(dev, &self.sys_info);
                        egui::Frame::none()
                            .fill(Color32::from_rgb(18, 22, 34))
                            .stroke(Stroke::new(
                                1.0_f32,
                                if is_here { SUCCESS } else { Color32::from_rgb(56, 68, 96) },
                            ))
                            .rounding(Rounding::ZERO)
                            .inner_margin(Margin::same(8.0))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(if dev.device_name.trim().is_empty() {
                                            "Dispozitiv necunoscut"
                                        } else {
                                            dev.device_name.as_str()
                                        })
                                        .strong()
                                        .size(12.5)
                                        .color(INK),
                                    );
                                    if is_here {
                                        badge_pill(ui, "Acest dispozitiv", BadgeTone::Success);
                                    } else {
                                        badge_pill(ui, "Alt dispozitiv", BadgeTone::Cyan);
                                    }
                                    if diff_hw {
                                        badge_pill(ui, "Hardware diferit", BadgeTone::Warning);
                                    }
                                    if dev.is_revoked {
                                        badge_pill(ui, "Revocat", BadgeTone::Danger);
                                    }
                                });
                                let cpu_txt = dev.cpu_model.as_deref().unwrap_or("-");
                                let gpu_txt = dev.gpu_model.as_deref().unwrap_or("-");
                                let ram_txt = dev
                                    .ram_total_mb
                                    .map(|m| format!("{} GB", m / 1024))
                                    .unwrap_or_else(|| "-".into());
                                let os_txt = dev.os_name.as_deref().unwrap_or("-");
                                ui.label(
                                    RichText::new(format!(
                                        "CPU: {} | GPU: {} | RAM: {} | OS: {}",
                                        cpu_txt, gpu_txt, ram_txt, os_txt
                                    ))
                                    .size(11.5)
                                    .color(INK_2),
                                );
                                let seen_txt = dev.last_seen_at.as_deref().unwrap_or("-");
                                let ver_txt = dev.app_version.as_deref().unwrap_or("-");
                                ui.label(
                                    RichText::new(format!(
                                        "Versiune: {} | Ultima activitate: {}",
                                        ver_txt, seen_txt
                                    ))
                                    .size(11.0)
                                    .color(INK_3),
                                );
                            });
                        ui.add_space(4.0);
                    }
                } else {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Nu sunt raportate încă alte dispozitive pe cont (sau serverul nu a răspuns momentan).",
                        )
                        .size(11.5)
                        .color(INK_3),
                    );
                }
            });

            ui.add_space(8.0);

            // Updates card
            tip_card(ui, false, |ui| {
                ui.label(
                    display_text("Actualizări aplicație (GitHub Releases)", 16.0).color(VIOLET_2),
                );
                ui.label(
                    RichText::new(format!("Versiune curentă: v{}", env!("CARGO_PKG_VERSION")))
                        .color(INK_2),
                );
                ui.add_space(6.0);

                if let Some(upd) = self.available_update.clone() {
                    ui.label(
                        RichText::new(format!(
                            "Este disponibilă versiunea {}!",
                            upd.latest_version
                        ))
                        .strong()
                        .color(SUCCESS),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        let busy = self.busy_label.is_some();
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                pixel_button(
                                    ui,
                                    "Descarcă, verifică SHA-256 și actualizează acum",
                                    PixelBtnKind::Primary,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            self.busy_label =
                                Some("Se descarcă și verifică SHA-256 actualizarea...".into());
                            let paths = self.paths.clone();
                            let tx = self.tx.clone();
                            let upd_dl = upd.clone();
                            let egui_ctx = ui.ctx().clone();
                            thread::spawn(move || {
                                let res = download_verify_and_stage_update(&upd_dl, &paths)
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(BgEvent::UpdateReadyToInstall(res));
                                egui_ctx.request_repaint();
                            });
                        }
                        if pixel_button(ui, "Deschide pagina Release", PixelBtnKind::Stone)
                            .clicked()
                            && is_allowed_https_url(&upd.release_url, DOWNLOAD_ALLOWED_HOSTS)
                        {
                            let _ = open::that(&upd.release_url);
                        }
                    });
                } else {
                    let busy = self.busy_label.is_some();
                    if ui
                        .add_enabled_ui(!busy, |ui| {
                            pixel_button(ui, "Verifică actualizări acum", PixelBtnKind::Stone)
                        })
                        .inner
                        .clicked()
                    {
                        self.busy_label =
                            Some("Se verifică ultimele versiuni pe GitHub...".into());
                        let tx = self.tx.clone();
                        let egui_ctx = ui.ctx().clone();
                        thread::spawn(move || {
                            let res = check_for_updates().map_err(|e| e.to_string());
                            let _ = tx.send(BgEvent::UpdateChecked {
                                result: res,
                                manual: true,
                            });
                            egui_ctx.request_repaint();
                        });
                    }
                }
            });

            ui.add_space(8.0);

            // Backups & System Restore card
            tip_card(ui, false, |ui| {
                ui.label(display_text("Backup-uri și Restaurare Sistem", 16.0).color(VIOLET_2));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Fișier stare backup: {}",
                        self.paths.backup_state_file.display()
                    ))
                    .size(12.0)
                    .color(INK_2),
                );
                ui.label(
                    RichText::new(format!(
                        "Optimizări salvate cu snapshot original: {} | Fișiere Minecraft salvate: {}",
                        self.backup_state.applied_tweak_ids().len(),
                        self.backup_state.file_backups.len()
                    ))
                    .size(12.0)
                    .color(INK_2),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if pixel_button(ui, "Deschide folderul de backup-uri", PixelBtnKind::Stone)
                        .clicked()
                    {
                        let _ = open::that(&self.paths.backups_dir);
                    }
                    if cfg!(windows)
                        && pixel_button(
                            ui,
                            "Creează Punct de Restaurare Windows",
                            PixelBtnKind::Stone,
                        )
                        .clicked()
                    {
                        self.trigger_restore_point(ui.ctx());
                    }
                    if pixel_button(ui, "Revenire totală la original", PixelBtnKind::Danger)
                        .clicked()
                    {
                        self.revert_everything_to_original();
                    }
                });
            });

            ui.add_space(8.0);

            // Full Terms & Liability notice reader
            tip_card(ui, false, |ui| {
                ui.label(
                    display_text(
                        "Termeni de Utilizare, Exonerare de Răspundere (AS IS) & Licență",
                        15.5,
                    )
                    .color(VIOLET_2),
                );
                ui.add_space(4.0);
                if let Some(ts) = self.onboarding_state.terms_accepted_at {
                    ui.label(
                        RichText::new(format!(
                            "Termeni versiunea {} acceptați la {} UTC.",
                            self.onboarding_state.terms_version,
                            ts.format("%Y-%m-%d %H:%M")
                        ))
                        .size(12.0)
                        .color(SUCCESS),
                    );
                }
                ui.add_space(4.0);
                ui.collapsing(
                    "Citește textul complet al Termenilor de Utilizare și Exonerării de Răspundere",
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("settings_terms_scroll")
                            .max_height(200.0)
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(TERMS_AND_LIABILITY_TEXT)
                                        .size(11.5)
                                        .color(INK_2),
                                );
                            });
                    },
                );
            });

            ui.add_space(8.0);

            // Recent activity log
            tip_card(ui, false, |ui| {
                ui.label(display_text("Jurnal recent de activitate", 15.5).color(VIOLET_2));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    for line in &self.status_log {
                        ui.label(RichText::new(line).size(12.0).color(INK_2));
                    }
                });
            });
        });
    }
}

fn render_home_step_box(
    ui: &mut egui::Ui,
    step_badge: &str,
    title: &str,
    done: bool,
    desc: &str,
) {
    let border = if done { SUCCESS } else { LINE_STRONG };
    egui::Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, border))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                badge_pill(
                    ui,
                    step_badge,
                    if done {
                        BadgeTone::Success
                    } else {
                        BadgeTone::Violet
                    },
                );
                ui.label(RichText::new(title).strong().color(INK));
            });
            ui.add_space(4.0);
            ui.label(RichText::new(desc).size(12.0).color(INK_2));
        });
}

fn recommended_gc_for_system(total_ram_mb: u64, is_laptop: bool) -> GcMode {
    if is_laptop && total_ram_mb <= 24_576 {
        GcMode::G1Gc
    } else if total_ram_mb >= 16_384 {
        GcMode::GenerationalZgc
    } else {
        GcMode::G1Gc
    }
}

impl eframe::App for OptimizerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_bg_events(ctx);

        // GATE 1: Strict Website Account Login Gate (plus mandatory AS-IS Terms acceptance)
        if self.session.is_none() {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(GROUND).inner_margin(Margin::same(16.0)))
                .show(ctx, |ui| {
                    let latest = self.status_log.first().map(|s| s.as_str());
                    let action = render_login_gate(
                        ui,
                        LoginGateView {
                            brand_texture: self.brand_texture.as_ref(),
                            pending_auth: self.pending_auth.as_ref(),
                            busy_label: self.busy_label.as_deref(),
                            latest_status: latest,
                            session_notice: self.session_notice.as_deref(),
                            available_update: self.available_update.as_ref(),
                            terms_checked: &mut self.terms_checkbox,
                            consent_checkbox: &mut self.consent_checkbox,
                        },
                    );
                    match action {
                        LoginGateAction::None => {}
                        LoginGateAction::TermsAccepted => {
                            self.onboarding_state.record_terms_accepted();
                            self.persist_onboarding();
                        }
                        LoginGateAction::StartLogin => {
                            self.trigger_device_login(ctx);
                        }
                        LoginGateAction::ReopenBrowser(url) => {
                            if is_allowed_https_url(&url, CARTIER_ALLOWED_HOSTS) {
                                let _ = open::that(&url);
                            }
                        }
                        LoginGateAction::CancelPending => {
                            self.cancel_pending_auth();
                            self.push_status("Conectarea a fost anulată.");
                        }
                        LoginGateAction::CopyCode(code) => {
                            ui.output_mut(|o| o.copied_text = code);
                            self.push_status("Codul de verificare a fost copiat în clipboard.");
                        }
                        LoginGateAction::OpenManualUrl => {
                            let _ = open::that(MANUAL_AUTH_URL);
                        }
                        LoginGateAction::PollNow => {
                            self.trigger_poll_now(true, ctx);
                        }
                        LoginGateAction::OpenReleaseUrl(url) => {
                            if is_allowed_https_url(&url, DOWNLOAD_ALLOWED_HOSTS) {
                                let _ = open::that(&url);
                            }
                        }
                    }
                });
            return;
        }

        // GATE 2: Mandatory, Unskippable First-Time 6-Step Guided Presentation (and Terms check)
        if !self.onboarding_state.is_onboarding_completed()
            || !self.onboarding_state.is_terms_valid()
        {
            let user_label = self
                .session
                .as_ref()
                .map(|s| s.user.display_label().to_string())
                .unwrap_or_else(|| "Jucător Cartier RP".into());

            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(GROUND).inner_margin(Margin::same(16.0)))
                .show(ctx, |ui| {
                    let mut terms_ok = self.onboarding_state.is_terms_valid();
                    let action = render_onboarding_presentation(
                        ui,
                        OnboardingView {
                            brand_texture: self.brand_texture.as_ref(),
                            user_label: &user_label,
                            step: &mut self.onboarding_step,
                            hw_ack: &mut self.onboarding_hw_ack,
                            terms_accepted: &mut terms_ok,
                        },
                    );
                    match action {
                        OnboardingAction::None => {}
                        OnboardingAction::TermsAccepted => {
                            self.onboarding_state.record_terms_accepted();
                            self.terms_checkbox = true;
                            self.persist_onboarding();
                        }
                        OnboardingAction::Complete => {
                            if !self.onboarding_state.is_terms_valid() {
                                self.onboarding_state.record_terms_accepted();
                                self.terms_checkbox = true;
                            }
                            self.onboarding_state.record_onboarding_completed();
                            self.persist_onboarding();
                            self.active_tab = NavTab::Home;
                            self.push_status(
                                "Prezentarea inițială a fost finalizată. Bine ai venit în CRP-Optimizer!",
                            );
                        }
                        OnboardingAction::SignOut => {
                            self.sign_out();
                        }
                    }
                });
            return;
        }

        // UNLOCKED DASHBOARD (Session + Accepted Terms + Completed Onboarding)
        self.render_top_bar(ctx);
        self.render_sidebar(ctx);
        self.render_status_bar(ctx);

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(GROUND).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                paint_night_field(ui);
                match self.active_tab {
                    NavTab::Home => self.render_home_tab(ui),
                    NavTab::WindowsTweaks => self.render_tweaks_tab(ui),
                    NavTab::Minecraft => self.render_minecraft_tab(ui),
                    NavTab::GameMode => self.render_gamemode_tab(ui),
                    NavTab::Cleaner => self.render_cleaner_tab(ui),
                    NavTab::Settings => self.render_settings_tab(ui),
                }
            });
    }
}

#[cfg(windows)]
fn bring_app_window_to_foreground_os() {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    struct FindState {
        target_pid: u32,
        found_hwnd: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut FindState);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == state.target_pid && IsWindowVisible(hwnd) != 0 {
            state.found_hwnd = hwnd;
            return 0;
        }
        1
    }

    unsafe {
        let mut state = FindState {
            target_pid: GetCurrentProcessId(),
            found_hwnd: std::ptr::null_mut(),
        };
        EnumWindows(Some(enum_proc), (&mut state as *mut FindState) as LPARAM);
        if !state.found_hwnd.is_null() {
            if IsIconic(state.found_hwnd) != 0 {
                ShowWindow(state.found_hwnd, SW_RESTORE);
            }
            BringWindowToTop(state.found_hwnd);
            SetForegroundWindow(state.found_hwnd);
        }
    }
}

#[cfg(not(windows))]
fn bring_app_window_to_foreground_os() {}

#[cfg(test)]
mod gc_tests {
    use super::*;

    #[test]
    fn defaults_to_g1gc_on_laptops_up_to_24gb() {
        assert_eq!(recommended_gc_for_system(16_384, true), GcMode::G1Gc);
        assert_eq!(recommended_gc_for_system(24_576, true), GcMode::G1Gc);
        assert_eq!(recommended_gc_for_system(32_768, true), GcMode::GenerationalZgc);
        assert_eq!(recommended_gc_for_system(16_384, false), GcMode::GenerationalZgc);
        assert_eq!(recommended_gc_for_system(8_192, false), GcMode::G1Gc);
    }
}
