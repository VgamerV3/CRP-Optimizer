use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use egui::{Align, Color32, Layout, Margin, RichText, Rounding, Stroke, TextureHandle, Ui, Vec2};
use serde::{Deserialize, Serialize};

use crate::auth::{DeviceAuthStart, StoredSession, MANUAL_AUTH_URL};
use crate::minecraft::mods::{TARGET_FABRIC_LOADER, TARGET_MC_VERSION};
use crate::ui::theme::{
    badge_pill, display_text, paint_night_field, pixel_button, pixel_button_sized, slot_tile,
    tip_card, warning_tip_card, BadgeTone, PixelBtnKind, CYAN, EDGE_TOP, GROUND_2, INK,
    INK_2, INK_3, LINE, LINE_STRONG, PANEL, PANEL_2, SUCCESS, VIOLET, VIOLET_2, WARNING,
};
use crate::updater::UpdateInfo;

pub const CURRENT_TERMS_VERSION: &str = "1.0";
pub const TOTAL_ONBOARDING_STEPS: usize = 6;

pub const TERMS_CHECKBOX_LABEL_RO: &str = "Am citit și accept Termenii de Utilizare și Exonerarea de Răspundere. Înțeleg că folosesc CRP-Optimizer pe propria răspundere și că Cartier RP / VgamerV3 nu își asumă răspunderea pentru eventuale daune, pierderi de date sau probleme ale sistemului.";

pub const TERMS_AND_LIABILITY_TEXT: &str = "\
TERMENI DE UTILIZARE ȘI EXONERARE DE RĂSPUNDERE (AS IS)
CRP-Optimizer (Cartier RP / VgamerV3) - Versiunea 1.0

1. Furnizare „ca atare” (AS IS) fără garanții
Aplicația CRP-Optimizer este oferită strict „ca atare” (AS IS) și „în funcție de disponibilitate”, fără nicio garanție expresă sau implicită, incluzând fără limitare garanții de funcționare neîntreruptă, compatibilitate universală, vandabilitate, adecvare pentru un anumit scop sau lipsă de erori.

2. Lipsa asumării răspunderii (Zero Liability)
În limita maximă permisă de legea aplicabilă, Cartier RP, VgamerV3 și contribuitorii nu își asumă nicio responsabilitate și nu pot fi trași la răspundere pentru niciun fel de daune directe, indirecte, incidentale, speciale sau consecutive, inclusiv pierderi de date, erori ale sistemului de operare Windows, modificări de regiștri, probleme cu drivere, launcher-e, jocuri, defecțiuni hardware sau incompatibilități rezultate din instalarea, configurarea sau utilizarea CRP-Optimizer.

3. Utilizare pe propria răspundere și diferențe de hardware
Folosești CRP-Optimizer strict pe propria răspundere. Fiecare calculator sau laptop are o combinație diferită de procesor, placă video, memorie RAM, drivere, stare a sistemului Windows și aplicații de fundal; din acest motiv, optimizările nu pot garanta rezolvarea 100% a problemelor de FPS, lag sau crash pe orice sistem.

4. Responsabilitatea backup-ului personal
Deși CRP-Optimizer salvează automat valori originale de backup și poate crea Puncte de Restaurare Windows, ești singurul responsabil să îți faci copii de siguranță pentru fișierele personale importante înainte de a efectua modificări asupra sistemului.

5. Licență View-Only (Source-Available)
Codul sursă este public exclusiv pentru transparență și verificare de securitate. Copierea, modificarea, redistribuirea sau reutilizarea în alte proiecte sau servere sunt interzise fără acord scris prealabil.

6. Clauză de salvgardare (UE / România)
Nimic din acești termeni nu exclude și nu limitează drepturile obligatorii care nu pot fi excluse legal conform legislației aplicabile în Uniunea Europeană și România. Dacă o clauză este declarată inaplicabilă, celelalte prevederi rămân pe deplin valabile.

--- ENGLISH SUMMARY ---
CRP-Optimizer is provided strictly \"AS IS\" without warranty of any kind (express or implied, including merchantability, fitness for a particular purpose, or non-infringement). To the maximum extent permitted by applicable law, Cartier RP, VgamerV3, and contributors accept zero liability and no responsibility for any direct, indirect, incidental, special, or consequential damages, data loss, OS/registry/driver/launcher/game issues, hardware malfunction, or incompatibility arising from installing or using this software. You use CRP-Optimizer strictly at your own risk, acknowledge that results depend on individual hardware, and remain responsible for backing up important personal files. Mandatory statutory rights that cannot be excluded under applicable law remain unaffected.";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OnboardingState {
    #[serde(default)]
    pub terms_accepted: bool,
    #[serde(default)]
    pub terms_version: String,
    #[serde(default)]
    pub terms_accepted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub completed_version: String,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
}

impl OnboardingState {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn is_terms_valid(&self) -> bool {
        self.terms_accepted && self.terms_version == CURRENT_TERMS_VERSION
    }

    pub fn is_onboarding_completed(&self) -> bool {
        self.completed
    }

    pub fn record_terms_accepted(&mut self) {
        self.terms_accepted = true;
        self.terms_version = CURRENT_TERMS_VERSION.to_string();
        self.terms_accepted_at = Some(Utc::now());
    }

    pub fn record_onboarding_completed(&mut self) {
        self.completed = true;
        self.completed_version = env!("CARGO_PKG_VERSION").to_string();
        self.completed_at = Some(Utc::now());
    }
}

/// Pure defense-in-depth gate: every system/Minecraft mutation requires
/// an active website account session, accepted AS-IS terms, AND completed first-run onboarding.
pub fn can_perform_modifications(
    session: Option<&StoredSession>,
    terms_accepted: bool,
    onboarding_completed: bool,
) -> bool {
    session.is_some() && terms_accepted && onboarding_completed
}

pub enum LoginGateAction {
    None,
    TermsAccepted,
    StartLogin,
    ReopenBrowser(String),
    CancelPending,
    CopyCode(String),
    OpenManualUrl,
    PollNow,
    OpenReleaseUrl(String),
}

pub struct LoginGateView<'a> {
    pub brand_texture: Option<&'a TextureHandle>,
    pub pending_auth: Option<&'a DeviceAuthStart>,
    pub busy_label: Option<&'a str>,
    pub latest_status: Option<&'a str>,
    pub session_notice: Option<&'a str>,
    pub available_update: Option<&'a UpdateInfo>,
    pub terms_checked: &'a mut bool,
    pub consent_checkbox: &'a mut bool,
}

pub fn render_login_gate(ui: &mut Ui, view: LoginGateView<'_>) -> LoginGateAction {
    paint_night_field(ui);
    let mut action = LoginGateAction::None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(16.0);
            ui.set_max_width(660.0);

            if let Some(upd) = view.available_update {
                tip_card(ui, false, |ui| {
                    ui.horizontal(|ui| {
                        badge_pill(ui, "ACTUALIZARE", BadgeTone::Cyan);
                        ui.label(
                            RichText::new(format!(
                                "Versiunea {} este disponibilă pe GitHub Releases.",
                                upd.latest_version
                            ))
                            .color(INK),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if pixel_button(ui, "Vezi Release", PixelBtnKind::Stone).clicked() {
                                action = LoginGateAction::OpenReleaseUrl(upd.release_url.clone());
                            }
                        });
                    });
                });
                ui.add_space(10.0);
            }

            tip_card(ui, true, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(tex) = view.brand_texture {
                        ui.image((tex.id(), Vec2::splat(64.0)));
                        ui.add_space(8.0);
                    }
                    ui.label(display_text("CRP-Optimizer", 28.0).color(INK));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let width = ui.available_width();
                        let pad = ((width - 190.0) * 0.5).max(0.0);
                        ui.add_space(pad);
                        badge_pill(
                            ui,
                            &format!("v{}", env!("CARGO_PKG_VERSION")),
                            BadgeTone::Violet,
                        );
                        badge_pill(ui, "CARTIER RP", BadgeTone::Cyan);
                    });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "Conectează-te cu contul tău Cartier RP pentru a folosi optimizările",
                        )
                        .size(14.0)
                        .color(INK_2),
                    );
                });

                ui.add_space(10.0);

                if let Some(notice) = view.session_notice {
                    warning_tip_card(ui, |ui| {
                        ui.label(RichText::new(notice).size(12.5).color(WARNING));
                    });
                    ui.add_space(8.0);
                }

                // Mandatory Terms & Liability Acceptance Box BEFORE Login
                ui.label(
                    display_text("Termeni de Utilizare și Exonerare de Răspundere (AS IS)", 14.0)
                        .color(VIOLET_2),
                );
                ui.add_space(4.0);

                egui::Frame::none()
                    .fill(GROUND_2)
                    .stroke(Stroke::new(1.0_f32, LINE_STRONG))
                    .rounding(Rounding::ZERO)
                    .inner_margin(Margin::same(10.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("login_terms_scroll")
                            .max_height(140.0)
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(TERMS_AND_LIABILITY_TEXT)
                                        .size(11.5)
                                        .color(INK_2),
                                );
                            });
                    });

                ui.add_space(8.0);
                let prev_terms = *view.terms_checked;
                ui.checkbox(
                    view.terms_checked,
                    RichText::new(TERMS_CHECKBOX_LABEL_RO).size(12.0).color(INK),
                );
                if *view.terms_checked && !prev_terms {
                    action = LoginGateAction::TermsAccepted;
                }

                ui.add_space(10.0);

                if let Some(pending) = view.pending_auth {
                    egui::Frame::none()
                        .fill(PANEL_2)
                        .stroke(Stroke::new(1.0_f32, EDGE_TOP))
                        .rounding(Rounding::ZERO)
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(
                                        "Se așteaptă confirmarea în browser pe web.cartier-rp.com...",
                                    )
                                    .strong()
                                    .color(INK),
                                );
                            });
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "După aprobare în browser, aplicația se conectează automat și revine în prim-plan.",
                                )
                                .size(12.0)
                                .color(INK_2),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if pixel_button(
                                    ui,
                                    "Deschide din nou în browser",
                                    PixelBtnKind::Primary,
                                )
                                .clicked()
                                {
                                    action = LoginGateAction::ReopenBrowser(
                                        pending.authorize_url.clone(),
                                    );
                                }
                                if pixel_button(ui, "Anulează", PixelBtnKind::Stone).clicked() {
                                    action = LoginGateAction::CancelPending;
                                }
                            });

                            ui.add_space(8.0);
                            ui.collapsing(
                                "Nu a mers redirectul? Folosește codul manual",
                                |ui| {
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Cod manual:").color(INK_2));
                                        ui.label(
                                            RichText::new(&pending.code)
                                                .size(16.0)
                                                .monospace()
                                                .strong()
                                                .color(CYAN),
                                        );
                                        if pixel_button(ui, "Copiază codul", PixelBtnKind::Stone)
                                            .clicked()
                                        {
                                            action =
                                                LoginGateAction::CopyCode(pending.code.clone());
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("Introdu codul pe:")
                                                .size(12.0)
                                                .color(INK_3),
                                        );
                                        if ui.link(MANUAL_AUTH_URL).clicked() {
                                            action = LoginGateAction::OpenManualUrl;
                                        }
                                    });
                                    ui.add_space(4.0);
                                    if pixel_button(ui, "Verifică conectarea", PixelBtnKind::Stone)
                                        .clicked()
                                    {
                                        action = LoginGateAction::PollNow;
                                    }
                                },
                            );
                        });
                } else {
                    let can_start = *view.terms_checked && view.busy_label.is_none();
                    ui.vertical_centered(|ui| {
                        let resp = ui.add_enabled_ui(can_start, |ui| {
                            pixel_button_sized(
                                ui,
                                "Conectează-te cu contul Cartier RP",
                                PixelBtnKind::Primary,
                                Vec2::new(340.0, 44.0),
                                15.0,
                            )
                        });
                        if resp.inner.clicked() {
                            action = LoginGateAction::StartLogin;
                        }

                        if !*view.terms_checked {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Bifează acceptarea Termenilor de Utilizare de mai sus pentru a debloca conectarea.",
                                )
                                .size(11.5)
                                .color(WARNING),
                            );
                        } else if let Some(busy) = view.busy_label {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(busy).size(12.0).color(VIOLET_2));
                            });
                        }
                    });
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);

                ui.checkbox(
                    view.consent_checkbox,
                    RichText::new(
                        "Sunt de acord cu trimiterea datelor tehnice de diagnostic (CPU, GPU, RAM, versiune Windows, launcher și hash HWID ireversibil) către web.cartier-rp.com.",
                    )
                    .size(11.5)
                    .color(INK_3),
                );

                if let Some(status) = view.latest_status {
                    ui.add_space(6.0);
                    ui.label(RichText::new(status).size(11.5).color(INK_3));
                }
            });

            ui.add_space(10.0);
            ui.label(
                RichText::new(
                    "Conectare securizată prin browser (fără parolă în aplicație) | Cartier RP - 2026",
                )
                .size(11.0)
                .color(INK_3),
            );
            ui.add_space(16.0);
        });
    });

    action
}

pub enum OnboardingAction {
    None,
    Complete,
    SignOut,
    TermsAccepted,
}

pub struct OnboardingView<'a> {
    pub brand_texture: Option<&'a TextureHandle>,
    pub user_label: &'a str,
    pub step: &'a mut usize,
    pub hw_ack: &'a mut bool,
    pub terms_accepted: &'a mut bool,
}

/// Full-window, unskippable 6-step guided first-run presentation.
/// There is intentionally NO Skip button and NO unlocked sidebar behind it.
pub fn render_onboarding_presentation(ui: &mut Ui, view: OnboardingView<'_>) -> OnboardingAction {
    paint_night_field(ui);
    let mut action = OnboardingAction::None;
    let current_step = (*view.step).min(TOTAL_ONBOARDING_STEPS - 1);
    *view.step = current_step;

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(14.0);
            ui.set_max_width(780.0);

            // Top onboarding banner with brand logo, step counter, and user identity
            tip_card(ui, false, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = view.brand_texture {
                        ui.image((tex.id(), Vec2::splat(34.0)));
                    }
                    ui.vertical(|ui| {
                        ui.label(
                            display_text("Ghid rapid de pornire CRP-Optimizer", 18.0).color(INK),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Pasul {} / {} - prezentare obligatorie la prima utilizare",
                                current_step + 1,
                                TOTAL_ONBOARDING_STEPS
                            ))
                            .size(12.0)
                            .color(INK_2),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if pixel_button(ui, "Schimbă contul", PixelBtnKind::Stone).clicked() {
                            action = OnboardingAction::SignOut;
                        }
                        badge_pill(
                            ui,
                            &format!("Cont: {}", view.user_label),
                            BadgeTone::Cyan,
                        );
                    });
                });

                ui.add_space(10.0);
                render_step_progress_bar(ui, current_step);
            });

            ui.add_space(12.0);

            // Main step content card
            tip_card(ui, true, |ui| {
                match current_step {
                    0 => render_step_1_welcome(ui, view.hw_ack, view.terms_accepted, &mut action),
                    1 => render_step_2_windows(ui),
                    2 => render_step_3_minecraft(ui),
                    3 => render_step_4_gamemode(ui),
                    4 => render_step_5_cleaner_updates(ui),
                    _ => render_step_6_summary(ui),
                }

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    if current_step > 0
                        && pixel_button(ui, "Înapoi", PixelBtnKind::Stone).clicked()
                    {
                        *view.step = current_step.saturating_sub(1);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if current_step + 1 < TOTAL_ONBOARDING_STEPS {
                            let can_advance = if current_step == 0 {
                                *view.hw_ack && *view.terms_accepted
                            } else {
                                true
                            };
                            let btn = ui.add_enabled_ui(can_advance, |ui| {
                                pixel_button_sized(
                                    ui,
                                    "Continuă",
                                    PixelBtnKind::Primary,
                                    Vec2::new(160.0, 38.0),
                                    14.0,
                                )
                            });
                            if btn.inner.clicked() {
                                *view.step = (current_step + 1).min(TOTAL_ONBOARDING_STEPS - 1);
                            }
                            if current_step == 0 && !can_advance {
                                ui.label(
                                    RichText::new("Bifează confirmarea de mai sus pentru a continua.")
                                        .size(12.0)
                                        .color(WARNING),
                                );
                            }
                        } else if pixel_button_sized(
                            ui,
                            "Am înțeles - intră în CRP-Optimizer",
                            PixelBtnKind::Primary,
                            Vec2::new(300.0, 42.0),
                            14.5,
                        )
                        .clicked()
                        {
                            action = OnboardingAction::Complete;
                        }
                    });
                });
            });

            ui.add_space(16.0);
        });
    });

    action
}

fn render_step_progress_bar(ui: &mut Ui, current_step: usize) {
    let titles = [
        "1. Siguranță",
        if cfg!(target_os = "linux") {
            "2. Linux"
        } else {
            "2. Windows"
        },
        "3. Minecraft",
        "4. Game Mode",
        "5. Curățare",
        "6. Rezumat",
    ];
    ui.columns(TOTAL_ONBOARDING_STEPS, |cols| {
        for (idx, col) in cols.iter_mut().enumerate() {
            let (bg, border, text_col) = if idx < current_step {
                (Color32::from_rgb(16, 44, 28), SUCCESS, SUCCESS)
            } else if idx == current_step {
                (PANEL_2, EDGE_TOP, INK)
            } else {
                (GROUND_2, LINE, INK_3)
            };
            egui::Frame::none()
                .fill(bg)
                .stroke(Stroke::new(1.0_f32, border))
                .rounding(Rounding::ZERO)
                .inner_margin(Margin::symmetric(6.0, 5.0))
                .show(col, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(titles[idx]).size(11.0).strong().color(text_col));
                    });
                });
        }
    });
}

fn render_step_1_welcome(
    ui: &mut Ui,
    hw_ack: &mut bool,
    terms_accepted: &mut bool,
    action: &mut OnboardingAction,
) {
    badge_pill(ui, "PASUL 1 / 6", BadgeTone::Violet);
    ui.add_space(6.0);
    ui.label(display_text("Bine ai venit și reguli de siguranță", 21.0).color(INK));
    ui.add_space(8.0);

    ui.label(
        RichText::new(
            "CRP-Optimizer actualizează driverele video oficiale (NVIDIA, AMD, Intel), face PC-ul mai rapid și îți pregătește automat Minecraft cu profilul 'crpoptimizer' pentru Cartier RP.",
        )
        .size(13.5)
        .color(INK_2),
    );
    ui.add_space(8.0);

    ui.columns(2, |cols| {
        slot_tile(
            &mut cols[0],
            "BACKUP AUTOMAT",
            "100% reversibil oricând",
            SUCCESS,
        );
        slot_tile(
            &mut cols[1],
            "SIGURANȚĂ FIȘIERE",
            "Nu șterge lumi sau conturi",
            CYAN,
        );
    });

    ui.add_space(10.0);
    warning_tip_card(ui, |ui| {
        ui.label(
            RichText::new("Notă importantă privind diferențele de hardware și rezultate")
                .strong()
                .color(WARNING),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Fiecare calculator sau laptop este diferit (procesor, placă video, memorie RAM, drivere, starea Windows-ului și aplicațiile din fundal). Din acest motiv, nicio optimizare nu poate garanta 100% rezolvarea tuturor problemelor de FPS, lag sau crash pe orice sistem. Înainte de orice modificare, CRP-Optimizer salvează valorile originale ca să poți reveni complet cu un singur click.",
            )
            .size(12.5)
            .color(INK),
        );
    });

    ui.add_space(10.0);
    ui.checkbox(
        hw_ack,
        RichText::new(
            "Am înțeles că rezultatele depind de hardware și că toate modificările pot fi anulate",
        )
        .strong()
        .color(INK),
    );

    if !*terms_accepted {
        ui.add_space(8.0);
        let prev = *terms_accepted;
        ui.checkbox(
            terms_accepted,
            RichText::new(TERMS_CHECKBOX_LABEL_RO).size(12.0).color(WARNING),
        );
        if *terms_accepted && !prev {
            *action = OnboardingAction::TermsAccepted;
        }
    }
}

fn render_step_2_windows(ui: &mut Ui) {
    badge_pill(ui, "PASUL 2 / 6", BadgeTone::Violet);
    ui.add_space(6.0);
    if cfg!(target_os = "linux") {
        ui.label(
            display_text(
                "Optimizări Linux user-space (2. Optimizări Linux)",
                20.0,
            )
            .color(INK),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Pe Linux, CRP-Optimizer nu cere privilegii root și nu modifică /etc. Configurează wrapper-ul Feral gamemoderun, PRIME offload NVIDIA/AMD, cache-ul shader/OpenGL și modul XWayland/Wayland, 100% reversibil din state.json.",
            )
            .size(13.0)
            .color(INK_2),
        );
        return;
    }
    ui.label(
        display_text(
            "Punct de Restaurare & Optimizări Windows (2. Optimizări Windows)",
            20.0,
        )
        .color(INK),
    );
    ui.add_space(8.0);

    ui.label(
        RichText::new(
            "Înainte de primele modificări, creează un Punct de Restaurare Windows. Aplicația salvează automat fiecare cheie de registru și serviciu modificat.",
        )
        .size(13.0)
        .color(INK_2),
    );
    ui.add_space(8.0);

    egui::Frame::none()
        .fill(PANEL_2)
        .stroke(Stroke::new(1.0_f32, LINE_STRONG))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new("Butoanele cheie pe care le vei vedea:").strong().color(INK));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "• Creează Punct de Restaurare Windows - salvează un punct oficial de restaurare în Windows.",
                )
                .color(INK_2),
            );
            ui.label(
                RichText::new(
                    "• Aplică toate recomandările - activează doar optimizările sigure și recomandate pentru hardware-ul tău.",
                )
                .color(INK_2),
            );
            ui.label(
                RichText::new(
                    "• Revenire totală la original (în bara de sus) - dezactivează Game Mode, restaurează toate optimizările Windows și presetul Minecraft printr-un singur click.",
                )
                .color(INK_2),
            );
        });

    ui.add_space(10.0);
    ui.label(
        RichText::new("Fiecare optimizare din tab-ul 2. Optimizări Windows are etichetă clară de risc:")
            .strong()
            .color(INK),
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        badge_pill(ui, "Sigur", BadgeTone::Success);
        ui.label(RichText::new("Fără impact negativ asupra funcțiilor zilnice.").color(INK_2));
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        badge_pill(ui, "Moderat", BadgeTone::Warning);
        ui.label(
            RichText::new("Modifică efecte vizuale sau servicii opționale (ex. OneDrive fundal).")
                .color(INK_2),
        );
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        badge_pill(ui, "Atenție", BadgeTone::Danger);
        ui.label(
            RichText::new("Doar opțional, cu avertizare clară (ex. imprimante, MSI mode).")
                .color(INK_2),
        );
    });
}

fn render_step_3_minecraft(ui: &mut Ui) {
    badge_pill(ui, "PASUL 3 / 6", BadgeTone::Violet);
    ui.add_space(6.0);
    ui.label(display_text("Minecraft simplu în 3 pași (3. Minecraft & Moduri)", 20.0).color(INK));
    ui.add_space(8.0);

    ui.label(
        RichText::new(
            "Nu trebuie să instalezi nimic manual. În tab-ul 3. Minecraft & Moduri faci totul rapid, iar alegerile tale rămân salvate automat:",
        )
        .size(13.0)
        .color(INK_2),
    );
    ui.add_space(8.0);

    ui.columns(2, |cols| {
        slot_tile(
            &mut cols[0],
            "1. LAUNCHER & 'crpoptimizer'",
            "Alegi launcher-ul și apeși 1 buton",
            VIOLET_2,
        );
        slot_tile(
            &mut cols[1],
            "2. REZOLUȚIE 3D",
            "50%-100% sau Auto (HUD clar)",
            CYAN,
        );
    });
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        slot_tile(
            &mut cols[0],
            "3. NIVEL GRAFIC",
            "Pre-ales pentru PC-ul tău",
            SUCCESS,
        );
        slot_tile(
            &mut cols[1],
            "PORNIRE JOC",
            "Pornești profilul 'crpoptimizer'",
            WARNING,
        );
    });

    ui.add_space(10.0);
    ui.label(
        RichText::new(
            format!(
                "Instalarea pregătește Java 25, Fabric {} (MC {}) și 20 de moduri verificate pentru Cartier RP. Apoi deschizi launcher-ul tău și pornești 'crpoptimizer'. Tastele și limba ta rămân neschimbate.",
                TARGET_FABRIC_LOADER, TARGET_MC_VERSION
            ),
        )
        .size(12.5)
        .color(INK_2),
    );
}

fn render_step_4_gamemode(ui: &mut Ui) {
    badge_pill(ui, "PASUL 4 / 6", BadgeTone::Violet);
    ui.add_space(6.0);
    ui.label(display_text("Game Mode inteligent (4. Game Mode)", 20.0).color(INK));
    ui.add_space(8.0);

    ui.label(
        RichText::new(
            "Activează Game Mode chiar înainte să pornești Minecraft și dezactivează-l când termini de jucat. Îl poți porni cu 1 click direct de pe 1. Acasă & Pași sau din 4. Game Mode.",
        )
        .size(13.0)
        .color(INK_2),
    );
    ui.add_space(8.0);

    egui::Frame::none()
        .fill(PANEL_2)
        .stroke(Stroke::new(1.0_f32, LINE_STRONG))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "• Procesoare noi (P-core / E-core): dă puterea maximă pentru Minecraft și ține aplicațiile din fundal separat.",
                )
                .color(INK_2),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "• Performanță maximă și memorie: pornește modul de performanță Windows și eliberează memoria RAM nefolosită.",
                )
                .color(INK_2),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "• Siguranță procese: închide doar aplicațiile bifate de tine (Discord și Steam sunt debifate implicit; Windows și Minecraft nu sunt închise niciodată).",
                )
                .color(INK_2),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "• Revenire automată: când oprești Game Mode sau închizi aplicația, totul revine exact cum era înainte.",
                )
                .color(SUCCESS),
            );
        });
}

fn render_step_5_cleaner_updates(ui: &mut Ui) {
    badge_pill(ui, "PASUL 5 / 6", BadgeTone::Violet);
    ui.add_space(6.0);
    ui.label(
        display_text(
            "Curățare Sigură (5. Curățare Sigură) & Actualizări (6. Cont & Setări)",
            19.5,
        )
        .color(INK),
    );
    ui.add_space(8.0);

    egui::Frame::none()
        .fill(Color32::from_rgb(14, 34, 22))
        .stroke(Stroke::new(1.0_f32, SUCCESS))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new("Ce NU este șters NICIODATĂ de Curățarea Sigură:")
                    .strong()
                    .color(SUCCESS),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Lumile tale (saves/), conturile, tastele și setările (options.txt), pozele (screenshots/), lista de servere (servers.dat), folderul config/, modurile (mods/) și resource pack-urile (resourcepacks/).",
                )
                .color(INK),
            );
        });

    ui.add_space(8.0);
    ui.label(
        RichText::new(
            "• În 5. Curățare Sigură apeși întâi Scanează pentru a vedea exact câți MB se pot elibera din jurnale vechi, crash-uri și cache temporar, apoi apeși Curăță.",
        )
        .color(INK_2),
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "• În 6. Cont & Setări verifici actualizările oficiale semnate cu SHA-256, deschizi folderul de backup-uri și poți relua oricând acest ghid prin butonul „Reia prezentarea de pornire”.",
        )
        .color(INK_2),
    );
}

fn render_step_6_summary(ui: &mut Ui) {
    badge_pill(ui, "PASUL 6 / 6 - GATA DE START", BadgeTone::Success);
    ui.add_space(6.0);
    ui.label(display_text("Rezumat rapid: cum începi în 10 secunde", 21.0).color(INK));
    ui.add_space(6.0);

    ui.label(
        RichText::new(
            "Nu trebuie să cunoști setări tehnice. Pe ecranul principal 1. Acasă & Pași vei găsi butonul „Configurează tot automat (Recomandat)” care face totul singur în 6 pași siguri:",
        )
        .size(13.0)
        .color(INK_2),
    );
    ui.add_space(10.0);

    ui.columns(2, |cols| {
        slot_tile(
            &mut cols[0],
            "1. CONFIGURARE 1-CLICK",
            "Apasă Configurează tot automat",
            VIOLET_2,
        );
        slot_tile(
            &mut cols[1],
            "2. ALEGE LAUNCHER-UL",
            "Setările tale rămân salvate",
            SUCCESS,
        );
    });
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        slot_tile(
            &mut cols[0],
            "3. PORNEȘTE JOCUL",
            "Selectează profilul 'crpoptimizer'",
            CYAN,
        );
        slot_tile(
            &mut cols[1],
            "4. ORICÂND REVINO",
            "Revenire totală cu 1 click",
            WARNING,
        );
    });

    ui.add_space(10.0);
    egui::Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, VIOLET))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Setările alese (launcher-ul, folderul, rezoluția 3D și nivelul grafic) sunt salvate automat în aplicație. Oricând poți anula tot din butonul „Revenire totală la original”.",
                )
                .size(12.5)
                .color(INK),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthUser;
    use tempfile::tempdir;

    fn dummy_session() -> StoredSession {
        StoredSession {
            token: "tok_test_12345".into(),
            user: AuthUser {
                id: "u1".into(),
                username: "Player".into(),
                mc_name: Some("PlayerMC".into()),
            },
            consent_accepted: false,
            consent_accepted_at: None,
            logged_in_at: Utc::now(),
        }
    }

    #[test]
    fn guard_blocks_modifications_unless_all_three_gates_pass() {
        let sess = dummy_session();

        // Unauthenticated always blocked
        assert!(!can_perform_modifications(None, false, false));
        assert!(!can_perform_modifications(None, true, true));

        // Terms not accepted always blocked even with session and completed onboarding
        assert!(!can_perform_modifications(Some(&sess), false, false));
        assert!(!can_perform_modifications(Some(&sess), false, true));

        // Incomplete onboarding blocked even with session and accepted terms
        assert!(!can_perform_modifications(Some(&sess), true, false));

        // Only allowed when all three are true
        assert!(can_perform_modifications(Some(&sess), true, true));
    }

    #[test]
    fn onboarding_and_terms_state_persists_and_reloads_cleanly() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("onboarding_v1.json");

        // Missing file -> defaults to both false
        let initial = OnboardingState::load(&file);
        assert!(!initial.is_terms_valid());
        assert!(!initial.is_onboarding_completed());

        // Accept terms before onboarding completes
        let mut st = initial;
        st.record_terms_accepted();
        st.save(&file).unwrap();

        let after_terms = OnboardingState::load(&file);
        assert!(after_terms.is_terms_valid());
        assert_eq!(after_terms.terms_version, CURRENT_TERMS_VERSION);
        assert!(after_terms.terms_accepted_at.is_some());
        assert!(!after_terms.is_onboarding_completed());

        // Complete onboarding
        let mut st2 = after_terms;
        st2.record_onboarding_completed();
        st2.save(&file).unwrap();

        let reloaded = OnboardingState::load(&file);
        assert!(reloaded.is_terms_valid());
        assert!(reloaded.is_onboarding_completed());
        assert_eq!(reloaded.completed_version, env!("CARGO_PKG_VERSION"));
        assert!(reloaded.completed_at.is_some());

        // Corrupt file degrades safely to locked state
        fs::write(&file, "{not valid json").unwrap();
        let corrupt = OnboardingState::load(&file);
        assert!(!corrupt.is_terms_valid());
        assert!(!corrupt.is_onboarding_completed());
    }
}
