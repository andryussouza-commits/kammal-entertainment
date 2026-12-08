use crate::audio::MusicPlayer;
use crate::git_sync::{normalize_git_raw_url, sync_from_git, SyncOutput};
use crate::installer::{
    install_or_update_app, launch_app, open_folder, open_url, perform_hub_self_update,
    uninstall_app,
};
use crate::models::{
    HubConfig, HubState, InstalledApp, ResolvedApp, ResolvedHubUpdate, APP_VERSION,
};
use crate::storage::{exe_dir, load_state, save_state, write_sample_catalog};
use crate::version::is_newer_version;
use eframe::egui::{self, Color32, RichText, Rounding, Stroke, TextureHandle, Vec2};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const HERO_ART_BYTES: &[u8] = include_bytes!("../assets/kammal_art.jpg");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterTab {
    All,
    Installed,
    UpdatesAvailable,
}

#[derive(Debug)]
enum BgEvent {
    SyncFinished(Result<SyncOutput, String>),
    Progress {
        label: String,
        downloaded: u64,
        total: Option<u64>,
    },
    InstallFinished {
        app_id: String,
        app_name: String,
        result: Result<InstalledApp, String>,
    },
    BatchUpdateFinished {
        updated: Vec<InstalledApp>,
        errors: Vec<String>,
    },
    HubUpdateFailed(String),
}

#[derive(Debug, Clone)]
struct ActiveTransfer {
    label: String,
    downloaded: u64,
    total: Option<u64>,
}

pub fn load_window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(HERO_ART_BYTES).ok()?;
    let side = img.width().min(img.height());
    let x = (img.width().saturating_sub(side)) / 2;
    let cropped = img
        .crop_imm(x, 0, side, side)
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    Some(egui::IconData {
        rgba: cropped.into_raw(),
        width: 64,
        height: 64,
    })
}

fn load_hero_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let img = image::load_from_memory(HERO_ART_BYTES).ok()?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture("kammal_hero_art", color_image, egui::TextureOptions::LINEAR))
}

pub struct KammalHubApp {
    state: HubState,
    hub_title: String,
    catalog_apps: Vec<ResolvedApp>,
    hub_update: Option<ResolvedHubUpdate>,
    warnings: Vec<String>,
    hero_texture: Option<TextureHandle>,

    syncing: bool,
    busy_transfer: Option<ActiveTransfer>,
    status_message: Option<(String, bool)>,

    search_query: String,
    active_tab: FilterTab,
    selected_category: String,
    selected_author: String,
    expanded_changelogs: HashSet<String>,

    show_settings: bool,
    draft_config: HubConfig,

    music_player: Option<MusicPlayer>,
    audio_error: Option<String>,

    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
}

impl KammalHubApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_gta6_purple_theme(&cc.egui_ctx);
        let hero_texture = load_hero_texture(&cc.egui_ctx);

        let state = load_state();
        let draft_config = state.config.clone();
        let (music_player, audio_error) = match MusicPlayer::start_default() {
            Ok(player) => (Some(player), None),
            Err(err) => (None, Some(err)),
        };
        let (tx, rx) = mpsc::channel();

        let mut app = Self {
            state,
            hub_title: "Kammal Entertainment".to_string(),
            catalog_apps: Vec::new(),
            hub_update: None,
            warnings: Vec::new(),
            hero_texture,
            syncing: false,
            busy_transfer: None,
            status_message: None,
            search_query: String::new(),
            active_tab: FilterTab::All,
            selected_category: "Todas".to_string(),
            selected_author: "Todos".to_string(),
            expanded_changelogs: HashSet::new(),
            show_settings: false,
            draft_config,
            music_player,
            audio_error,
            tx,
            rx,
        };

        if app.state.config.auto_check_on_startup && !app.state.config.catalog_url.trim().is_empty()
        {
            app.start_sync(cc.egui_ctx.clone());
        } else if app.state.config.catalog_url.trim().is_empty() {
            app.status_message = Some((
                "Configure a URL do catalog.json no Git (ou crie um catálogo de exemplo)."
                    .to_string(),
                false,
            ));
        }

        app
    }

    fn start_sync(&mut self, ctx: egui::Context) {
        if self.syncing {
            return;
        }
        self.syncing = true;
        self.warnings.clear();
        self.status_message = Some(("Sincronizando catálogo no Git...".to_string(), false));

        let config = self.state.config.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = sync_from_git(&config);
            let _ = tx.send(BgEvent::SyncFinished(res));
            ctx.request_repaint();
        });
    }

    fn start_install_or_update(&mut self, app: ResolvedApp, ctx: egui::Context) {
        if self.busy_transfer.is_some() {
            return;
        }
        let label = format!("Baixando {}...", app.raw.name);
        self.busy_transfer = Some(ActiveTransfer {
            label: label.clone(),
            downloaded: 0,
            total: None,
        });

        let install_root = self.state.config.install_root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let progress_label = label.clone();
            let cb = move |downloaded: u64, total: Option<u64>| {
                let _ = progress_tx.send(BgEvent::Progress {
                    label: progress_label.clone(),
                    downloaded,
                    total,
                });
                progress_ctx.request_repaint();
            };

            let app_id = app.raw.id.clone();
            let app_name = app.raw.name.clone();
            let result = install_or_update_app(&app, &install_root, &cb);
            let _ = tx.send(BgEvent::InstallFinished {
                app_id,
                app_name,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn start_update_all(&mut self, apps_to_update: Vec<ResolvedApp>, ctx: egui::Context) {
        if self.busy_transfer.is_some() || apps_to_update.is_empty() {
            return;
        }
        let total_count = apps_to_update.len();
        self.busy_transfer = Some(ActiveTransfer {
            label: format!("Atualizando 1/{total_count}..."),
            downloaded: 0,
            total: None,
        });

        let install_root = self.state.config.install_root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut updated = Vec::new();
            let mut errors = Vec::new();

            for (idx, app) in apps_to_update.into_iter().enumerate() {
                let step_label =
                    format!("Atualizando ({}/{}): {}", idx + 1, total_count, app.raw.name);
                let progress_tx = tx.clone();
                let progress_ctx = ctx.clone();
                let cb = move |downloaded: u64, total: Option<u64>| {
                    let _ = progress_tx.send(BgEvent::Progress {
                        label: step_label.clone(),
                        downloaded,
                        total,
                    });
                    progress_ctx.request_repaint();
                };

                match install_or_update_app(&app, &install_root, &cb) {
                    Ok(inst) => updated.push(inst),
                    Err(e) => errors.push(format!("{}: {e}", app.raw.name)),
                }
            }

            let _ = tx.send(BgEvent::BatchUpdateFinished { updated, errors });
            ctx.request_repaint();
        });
    }

    fn start_hub_self_update(&mut self, update: ResolvedHubUpdate, ctx: egui::Context) {
        if self.busy_transfer.is_some() {
            return;
        }
        let label = format!("Atualizando Hub para v{}...", update.latest_version);
        self.busy_transfer = Some(ActiveTransfer {
            label: label.clone(),
            downloaded: 0,
            total: None,
        });

        let tx = self.tx.clone();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let progress_label = label.clone();
            let cb = move |downloaded: u64, total: Option<u64>| {
                let _ = progress_tx.send(BgEvent::Progress {
                    label: progress_label.clone(),
                    downloaded,
                    total,
                });
                progress_ctx.request_repaint();
            };

            if let Err(err) =
                perform_hub_self_update(&update.download_url, update.asset_name.as_deref(), &cb)
            {
                let _ = tx.send(BgEvent::HubUpdateFailed(err));
                ctx.request_repaint();
            }
        });
    }

    fn process_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::SyncFinished(res) => {
                    self.syncing = false;
                    match res {
                        Ok(out) => {
                            if let Some(name) = out.hub_name.filter(|s| !s.trim().is_empty()) {
                                self.hub_title = name;
                            }
                            let count = out.apps.len();
                            self.catalog_apps = out.apps;
                            self.hub_update = out.hub_update;
                            self.warnings = out.warnings;
                            self.state.last_sync_label =
                                Some(format!("{count} programa(s) no catálogo"));
                            let _ = save_state(&self.state);
                            self.status_message = Some((
                                format!("Catálogo sincronizado ({count} programa(s))."),
                                false,
                            ));
                        }
                        Err(err) => {
                            self.status_message = Some((err, true));
                        }
                    }
                }
                BgEvent::Progress {
                    label,
                    downloaded,
                    total,
                } => {
                    self.busy_transfer = Some(ActiveTransfer {
                        label,
                        downloaded,
                        total,
                    });
                }
                BgEvent::InstallFinished {
                    app_id,
                    app_name,
                    result,
                } => {
                    self.busy_transfer = None;
                    match result {
                        Ok(installed) => {
                            let ver = installed.version.clone();
                            self.state.installed.insert(app_id, installed);
                            if let Err(e) = save_state(&self.state) {
                                self.status_message = Some((e, true));
                            } else {
                                self.status_message = Some((
                                    format!("{app_name} v{ver} pronto para uso!"),
                                    false,
                                ));
                            }
                        }
                        Err(err) => {
                            self.status_message = Some((err, true));
                        }
                    }
                }
                BgEvent::BatchUpdateFinished { updated, errors } => {
                    self.busy_transfer = None;
                    let ok_count = updated.len();
                    for inst in updated {
                        self.state.installed.insert(inst.id.clone(), inst);
                    }
                    let _ = save_state(&self.state);
                    if errors.is_empty() {
                        self.status_message = Some((
                            format!("{ok_count} programa(s) atualizado(s) com sucesso!"),
                            false,
                        ));
                    } else {
                        self.status_message = Some((
                            format!(
                                "{ok_count} atualizado(s), {} erro(s): {}",
                                errors.len(),
                                errors.join(" | ")
                            ),
                            true,
                        ));
                    }
                }
                BgEvent::HubUpdateFailed(err) => {
                    self.busy_transfer = None;
                    self.status_message = Some((format!("Erro ao atualizar o Hub: {err}"), true));
                }
            }
        }
    }

    fn installed_count(&self) -> usize {
        self.catalog_apps
            .iter()
            .filter(|a| {
                self.state
                    .installed
                    .get(&a.raw.id)
                    .map(|i| i.executable_path.exists())
                    .unwrap_or(false)
            })
            .count()
    }

    fn apps_with_updates(&self) -> Vec<ResolvedApp> {
        self.catalog_apps
            .iter()
            .filter(|app| {
                if let (Some(inst), Some(latest)) = (
                    self.state.installed.get(&app.raw.id),
                    app.latest_version.as_deref(),
                ) {
                    inst.executable_path.exists()
                        && is_newer_version(latest, &inst.version)
                        && app.download_url.is_some()
                } else {
                    false
                }
            })
            .cloned()
            .collect()
    }

    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let updates = self.apps_with_updates();
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(19, 11, 35))
                    .inner_margin(egui::Margin::symmetric(20.0, 13.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Emblema [KE] GTA 6 roxo neon
                    egui::Frame::none()
                        .fill(Color32::from_rgb(124, 58, 237))
                        .stroke(Stroke::new(1.5_f32, Color32::from_rgb(232, 121, 249)))
                        .rounding(Rounding::same(9.0))
                        .inner_margin(egui::Margin::symmetric(11.0, 7.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("KE")
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                        });

                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&self.hub_title)
                                    .size(20.0)
                                    .strong()
                                    .color(Color32::from_rgb(250, 245, 255)),
                            );
                            ui.add_space(4.0);
                            badge(
                                ui,
                                &format!("v{APP_VERSION}"),
                                Color32::from_rgb(65, 31, 118),
                                Color32::from_rgb(240, 171, 252),
                            );
                        });

                        ui.horizontal(|ui| {
                            let (dot_color, subtitle) = if self.syncing {
                                (
                                    Color32::from_rgb(245, 158, 11),
                                    "Sincronizando catálogo no GitHub...".to_string(),
                                )
                            } else if self.state.config.catalog_url.trim().is_empty() {
                                (
                                    Color32::from_rgb(167, 139, 250),
                                    "Nenhum repositório Git configurado".to_string(),
                                )
                            } else {
                                (
                                    Color32::from_rgb(52, 211, 153),
                                    format!(
                                        "Conectado: {}",
                                        shorten_text(&self.state.config.catalog_url, 58)
                                    ),
                                )
                            };
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 3.8, dot_color);
                            ui.label(
                                RichText::new(subtitle)
                                    .size(12.0)
                                    .color(Color32::from_rgb(196, 181, 253)),
                            );
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("⚙ Configurações")
                                        .size(13.0)
                                        .color(Color32::from_rgb(245, 243, 255)),
                                )
                                .fill(Color32::from_rgb(45, 27, 78)),
                            )
                            .clicked()
                        {
                            self.draft_config = self.state.config.clone();
                            self.show_settings = true;
                        }

                        ui.add_space(6.0);
                        let sync_btn = ui.add_enabled(
                            !self.syncing && !self.state.config.catalog_url.trim().is_empty(),
                            egui::Button::new(
                                RichText::new(if self.syncing {
                                    "↻ Sincronizando..."
                                } else {
                                    "↻ Sincronizar"
                                })
                                .size(13.0)
                                .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(59, 33, 107)),
                        );
                        if sync_btn.clicked() {
                            self.start_sync(ctx.clone());
                        }

                        if !updates.is_empty() {
                            ui.add_space(6.0);
                            let upd_btn = ui.add_enabled(
                                self.busy_transfer.is_none(),
                                egui::Button::new(
                                    RichText::new(format!("⬆ Atualizar Tudo ({})", updates.len()))
                                        .size(13.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(219, 39, 119)),
                            );
                            if upd_btn.clicked() {
                                self.start_update_all(updates, ctx.clone());
                            }
                        }
                    });
                });
            });
    }

    fn render_right_hero_panel(&mut self, ctx: &egui::Context) {
        let total_apps = self.catalog_apps.len();
        let installed_apps = self.installed_count();
        let updates_count = self.apps_with_updates().len();

        egui::SidePanel::right("hero_art_panel")
            .resizable(false)
            .exact_width(296.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(19, 11, 35))
                    .inner_margin(egui::Margin::same(14.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137))),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    // Moldura neon estilo GTA 6 (magenta + roxo)
                    egui::Frame::none()
                        .fill(Color32::from_rgb(27, 15, 50))
                        .stroke(Stroke::new(1.5_f32, Color32::from_rgb(217, 70, 239)))
                        .rounding(Rounding::same(12.0))
                        .inner_margin(egui::Margin::same(4.0))
                        .show(ui, |ui| {
                            if let Some(tex) = &self.hero_texture {
                                let avail_w = ui.available_width();
                                let tex_size = tex.size_vec2();
                                let aspect = if tex_size.x > 0.0 {
                                    tex_size.y / tex_size.x
                                } else {
                                    1.35
                                };
                                let max_h = (ui.available_height() - 275.0).max(160.0);
                                let mut w = avail_w;
                                let mut h = w * aspect;
                                if h > max_h {
                                    h = max_h;
                                    w = h / aspect;
                                }
                                ui.add(
                                    egui::Image::new((tex.id(), Vec2::new(w, h)))
                                        .rounding(Rounding::same(9.0)),
                                );
                            } else {
                                ui.allocate_space(Vec2::new(250.0, 320.0));
                            }
                        });
                });

                ui.add_space(12.0);

                // Card de identidade & estatísticas em roxo Vice City
                egui::Frame::none()
                    .fill(Color32::from_rgb(27, 17, 48))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(91, 44, 165)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("KAMMAL ENTERTAINMENT")
                                .size(13.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            RichText::new("HUB DE PROGRAMAS & FERRAMENTAS")
                                .size(10.5)
                                .strong()
                                .color(Color32::from_rgb(240, 171, 252)),
                        );

                        ui.add_space(10.0);
                        ui.columns(3, |cols| {
                            stat_tile(
                                &mut cols[0],
                                &total_apps.to_string(),
                                "Programas",
                                Color32::from_rgb(216, 180, 254),
                            );
                            stat_tile(
                                &mut cols[1],
                                &installed_apps.to_string(),
                                "Instalados",
                                Color32::from_rgb(110, 231, 183),
                            );
                            stat_tile(
                                &mut cols[2],
                                &updates_count.to_string(),
                                "Updates",
                                if updates_count > 0 {
                                    Color32::from_rgb(251, 191, 36)
                                } else {
                                    Color32::from_rgb(244, 114, 182)
                                },
                            );
                        });

                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(
                                "Baixe, abra e mantenha os executáveis da equipe sempre atualizados.",
                            )
                            .size(11.5)
                            .color(Color32::from_rgb(196, 181, 253)),
                        );
                    });

                ui.add_space(10.0);

                // Player da música do Hub (inicia em 10% + botão de mudo)
                egui::Frame::none()
                    .fill(Color32::from_rgb(27, 17, 48))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(91, 44, 165)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("🎵 MÚSICA DO HUB")
                                    .size(11.5)
                                    .strong()
                                    .color(Color32::from_rgb(240, 171, 252)),
                            );
                        });
                        ui.label(
                            RichText::new("Flower In A Hurricane")
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.add_space(6.0);

                        if let Some(player) = &mut self.music_player {
                            let mut vol_pct = if player.is_muted() {
                                0
                            } else {
                                (player.volume() * 100.0).round() as u32
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().slider_width = 104.0;
                                let slider = ui.add(
                                    egui::Slider::new(&mut vol_pct, 0..=100).show_value(false),
                                );
                                if slider.changed() {
                                    player.set_volume(vol_pct as f32 / 100.0);
                                }

                                ui.label(
                                    RichText::new(format!("{vol_pct:>3}%"))
                                        .size(11.5)
                                        .monospace()
                                        .color(Color32::from_rgb(233, 213, 255)),
                                );

                                let (mute_label, mute_fill, mute_tip) = if player.is_muted() {
                                    (
                                        "🔇 Mudo",
                                        Color32::from_rgb(190, 24, 93),
                                        "Ativar som",
                                    )
                                } else {
                                    (
                                        "🔊 Som",
                                        Color32::from_rgb(59, 33, 107),
                                        "Tirar o som",
                                    )
                                };
                                ui.scope(|ui| {
                                    ui.spacing_mut().button_padding = Vec2::new(7.0, 4.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(mute_label)
                                                    .size(11.5)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(mute_fill),
                                        )
                                        .on_hover_text(mute_tip)
                                        .clicked()
                                    {
                                        player.toggle_mute();
                                    }
                                });
                            });
                        } else if let Some(err) = &self.audio_error {
                            ui.label(
                                RichText::new(shorten_text(err, 42))
                                    .size(11.0)
                                    .color(Color32::from_rgb(251, 113, 133)),
                            );
                        }
                    });
            });
    }

    fn render_bottom_bar(&self, ctx: &egui::Context) {
        if self.busy_transfer.is_none() && self.status_message.is_none() {
            return;
        }
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(19, 11, 35))
                    .inner_margin(egui::Margin::symmetric(20.0, 9.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137))),
            )
            .show(ctx, |ui| {
                if let Some(transfer) = &self.busy_transfer {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(&transfer.label)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        if let Some(total) = transfer.total.filter(|t| *t > 0) {
                            let frac = (transfer.downloaded as f32 / total as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(240.0)
                                    .fill(Color32::from_rgb(147, 51, 234))
                                    .text(format!(
                                        "{:.0}% • {:.1} / {:.1} MB",
                                        frac * 100.0,
                                        transfer.downloaded as f64 / 1_048_576.0,
                                        total as f64 / 1_048_576.0
                                    )),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "{:.1} MB baixados",
                                    transfer.downloaded as f64 / 1_048_576.0
                                ))
                                .color(Color32::from_rgb(216, 180, 254)),
                            );
                        }
                    });
                } else if let Some((msg, is_err)) = &self.status_message {
                    let color = if *is_err {
                        Color32::from_rgb(251, 113, 133)
                    } else {
                        Color32::from_rgb(196, 181, 253)
                    };
                    ui.label(RichText::new(msg).size(12.5).color(color));
                }
            });
    }

    fn render_hub_update_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(update) = self.hub_update.clone() else {
            return;
        };

        egui::Frame::none()
            .fill(Color32::from_rgb(68, 24, 108))
            .stroke(Stroke::new(1.5_f32, Color32::from_rgb(232, 121, 249)))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::same(14.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "✨ Nova versão do Hub disponível: v{} (atual: v{})",
                                update.latest_version, APP_VERSION
                            ))
                            .strong()
                            .size(14.5)
                            .color(Color32::WHITE),
                        );
                        if let Some(notes) = &update.changelog {
                            ui.label(
                                RichText::new(shorten_text(notes.trim(), 130))
                                    .size(12.0)
                                    .color(Color32::from_rgb(245, 208, 254)),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = ui.add_enabled(
                            self.busy_transfer.is_none(),
                            egui::Button::new(
                                RichText::new("⬇ Atualizar Hub")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(219, 39, 119)),
                        );
                        if btn.clicked() {
                            self.start_hub_self_update(update, ctx.clone());
                        }
                    });
                });
            });
        ui.add_space(12.0);
    }

    fn render_filters(&mut self, ui: &mut egui::Ui) {
        let mut categories: Vec<String> = vec!["Todas".to_string()];
        let mut authors: Vec<String> = vec!["Todos".to_string()];
        for app in &self.catalog_apps {
            if !categories.contains(&app.raw.category) {
                categories.push(app.raw.category.clone());
            }
            if !authors.contains(&app.raw.author) {
                authors.push(app.raw.author.clone());
            }
        }
        if !categories.contains(&self.selected_category) {
            self.selected_category = "Todas".to_string();
        }
        if !authors.contains(&self.selected_author) {
            self.selected_author = "Todos".to_string();
        }

        let updates_count = self.apps_with_updates().len();
        let installed_count = self.installed_count();

        egui::Frame::none()
            .fill(Color32::from_rgb(23, 14, 42))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137)))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tab_pill(
                        ui,
                        &mut self.active_tab,
                        FilterTab::All,
                        &format!("Todos ({})", self.catalog_apps.len()),
                    );
                    tab_pill(
                        ui,
                        &mut self.active_tab,
                        FilterTab::Installed,
                        &format!("Instalados ({installed_count})"),
                    );
                    tab_pill(
                        ui,
                        &mut self.active_tab,
                        FilterTab::UpdatesAvailable,
                        &format!("Atualizações ({updates_count})"),
                    );

                    ui.separator();

                    ui.label(
                        RichText::new("🔍")
                            .size(13.0)
                            .color(Color32::from_rgb(216, 180, 254)),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search_query)
                            .desired_width(175.0)
                            .text_color(Color32::from_rgb(245, 243, 255))
                            .hint_text("Buscar programa ou tag..."),
                    );
                    if !self.search_query.is_empty()
                        && ui
                            .add(
                                egui::Button::new(RichText::new("✕").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(59, 33, 107)),
                            )
                            .clicked()
                    {
                        self.search_query.clear();
                    }

                    egui::ComboBox::from_id_salt("cat_filter")
                        .selected_text(format!("Categoria: {}", self.selected_category))
                        .show_ui(ui, |ui| {
                            for cat in &categories {
                                ui.selectable_value(&mut self.selected_category, cat.clone(), cat);
                            }
                        });

                    egui::ComboBox::from_id_salt("author_filter")
                        .selected_text(format!("Autor: {}", self.selected_author))
                        .show_ui(ui, |ui| {
                            for auth in &authors {
                                ui.selectable_value(&mut self.selected_author, auth.clone(), auth);
                            }
                        });
                });
            });
        ui.add_space(12.0);
    }

    fn render_onboarding(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::none()
            .fill(Color32::from_rgb(27, 17, 48))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(91, 44, 165)))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::same(20.0))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Bem-vindo à Kammal Entertainment!")
                        .size(18.0)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.add_space(6.0);
                ui.label(
                    "Para começar, aponte o Hub para o arquivo catalog.json no repositório Git de vocês (GitHub, GitLab, etc.).",
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("⚙ Configurar URL do Git")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(124, 58, 237)),
                        )
                        .clicked()
                    {
                        self.draft_config = self.state.config.clone();
                        self.show_settings = true;
                    }
                    if ui
                        .add(
                            egui::Button::new("📄 Gerar catalog.json de exemplo aqui")
                                .fill(Color32::from_rgb(45, 27, 78)),
                        )
                        .clicked()
                    {
                        let sample_path = exe_dir().join("catalog.json");
                        match write_sample_catalog(&sample_path) {
                            Ok(()) => {
                                self.state.config.catalog_url =
                                    sample_path.to_string_lossy().to_string();
                                let _ = save_state(&self.state);
                                self.start_sync(ctx.clone());
                            }
                            Err(e) => {
                                self.status_message = Some((e, true));
                            }
                        }
                    }
                });
            });
    }

    fn render_app_card(&mut self, ui: &mut egui::Ui, app: &ResolvedApp, ctx: &egui::Context) {
        let installed = self
            .state
            .installed
            .get(&app.raw.id)
            .filter(|i| i.executable_path.exists())
            .cloned();

        let has_update = match (&installed, &app.latest_version) {
            (Some(inst), Some(latest)) => is_newer_version(latest, &inst.version),
            _ => false,
        };

        let (accent_color, border_color) = if has_update {
            (
                Color32::from_rgb(245, 158, 11),
                Color32::from_rgb(217, 119, 6),
            )
        } else if installed.is_some() {
            (
                Color32::from_rgb(52, 211, 153),
                Color32::from_rgb(16, 185, 129),
            )
        } else {
            (
                Color32::from_rgb(192, 38, 211),
                Color32::from_rgb(91, 44, 165),
            )
        };

        let card_resp = egui::Frame::none()
            .fill(Color32::from_rgb(27, 17, 48))
            .stroke(Stroke::new(1.0_f32, border_color))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin {
                left: 18.0,
                right: 16.0,
                top: 14.0,
                bottom: 14.0,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(&app.raw.name)
                            .size(16.5)
                            .strong()
                            .color(Color32::from_rgb(250, 245, 255)),
                    );
                    badge(
                        ui,
                        &app.raw.category,
                        Color32::from_rgb(47, 29, 84),
                        Color32::from_rgb(233, 213, 255),
                    );
                    if let Some(ver) = &app.latest_version {
                        badge(
                            ui,
                            &format!("v{ver}"),
                            Color32::from_rgb(88, 28, 135),
                            Color32::from_rgb(245, 208, 254),
                        );
                    }
                    if has_update {
                        if let Some(inst) = &installed {
                            badge(
                                ui,
                                &format!("Update disponível (v{})", inst.version),
                                Color32::from_rgb(120, 53, 15),
                                Color32::from_rgb(253, 230, 138),
                            );
                        }
                    } else if let Some(inst) = &installed {
                        badge(
                            ui,
                            &format!("✓ Instalado v{}", inst.version),
                            Color32::from_rgb(20, 83, 45),
                            Color32::from_rgb(187, 247, 208),
                        );
                    }
                });

                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!("por {}", app.raw.author))
                        .size(11.5)
                        .color(Color32::from_rgb(196, 181, 253)),
                );

                if !app.raw.description.trim().is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&app.raw.description)
                            .size(13.0)
                            .color(Color32::from_rgb(237, 233, 254)),
                    );
                }

                if let Some(err) = &app.resolve_error {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("⚠ {err}"))
                            .size(12.0)
                            .color(Color32::from_rgb(251, 191, 36)),
                    );
                }

                if !app.raw.tags.is_empty() {
                    ui.add_space(7.0);
                    ui.horizontal_wrapped(|ui| {
                        for tag in &app.raw.tags {
                            badge(
                                ui,
                                &format!("#{tag}"),
                                Color32::from_rgb(39, 23, 70),
                                Color32::from_rgb(240, 171, 252),
                            );
                        }
                    });
                }

                if let Some(notes) = &app.changelog {
                    if !notes.trim().is_empty() {
                        ui.add_space(6.0);
                        let is_open = self.expanded_changelogs.contains(&app.raw.id);
                        let toggle_label = if is_open {
                            "▾ Ocultar notas da versão"
                        } else {
                            "▸ Ver notas da versão"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(toggle_label)
                                        .size(11.5)
                                        .color(Color32::from_rgb(216, 180, 254)),
                                )
                                .fill(Color32::from_rgb(36, 21, 64)),
                            )
                            .clicked()
                        {
                            if is_open {
                                self.expanded_changelogs.remove(&app.raw.id);
                            } else {
                                self.expanded_changelogs.insert(app.raw.id.clone());
                            }
                        }
                        if is_open {
                            egui::Frame::none()
                                .fill(Color32::from_rgb(17, 10, 31))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137)))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(egui::Margin::same(9.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(notes.trim())
                                            .size(12.0)
                                            .color(Color32::from_rgb(221, 214, 254)),
                                    );
                                });
                        }
                    }
                }

                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    let can_download = app.download_url.is_some() && self.busy_transfer.is_none();

                    if let Some(inst) = &installed {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("▶ Abrir").strong().color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(16, 185, 129)),
                            )
                            .clicked()
                        {
                            match launch_app(inst) {
                                Ok(()) => {
                                    self.status_message =
                                        Some((format!("Abrindo {}...", app.raw.name), false));
                                }
                                Err(e) => {
                                    self.status_message = Some((e, true));
                                }
                            }
                        }

                        if has_update {
                            if ui
                                .add_enabled(
                                    can_download,
                                    egui::Button::new(
                                        RichText::new("⬆ Atualizar")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(219, 39, 119)),
                                )
                                .clicked()
                            {
                                self.start_install_or_update(app.clone(), ctx.clone());
                            }
                        } else if app.download_url.is_some()
                            && ui
                                .add_enabled(
                                    can_download,
                                    egui::Button::new(
                                        RichText::new("↻ Reinstalar").color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(45, 27, 78)),
                                )
                                .clicked()
                        {
                            self.start_install_or_update(app.clone(), ctx.clone());
                        }

                        if ui
                            .add(
                                egui::Button::new(RichText::new("📁 Pasta").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(45, 27, 78)),
                            )
                            .clicked()
                        {
                            if let Err(e) = open_folder(&inst.install_dir) {
                                self.status_message = Some((e, true));
                            }
                        }

                        if ui
                            .add_enabled(
                                self.busy_transfer.is_none(),
                                egui::Button::new(
                                    RichText::new("🗑 Desinstalar")
                                        .color(Color32::from_rgb(253, 164, 175)),
                                )
                                .fill(Color32::from_rgb(63, 22, 45)),
                            )
                            .clicked()
                        {
                            match uninstall_app(inst) {
                                Ok(()) => {
                                    self.state.installed.remove(&app.raw.id);
                                    let _ = save_state(&self.state);
                                    self.status_message =
                                        Some((format!("{} removido.", app.raw.name), false));
                                }
                                Err(e) => {
                                    self.status_message = Some((e, true));
                                }
                            }
                        }
                    } else if ui
                        .add_enabled(
                            can_download,
                            egui::Button::new(
                                RichText::new("⬇ Instalar").strong().color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(124, 58, 237)),
                        )
                        .clicked()
                    {
                        self.start_install_or_update(app.clone(), ctx.clone());
                    }

                    if let Some(repo_url) = app
                        .raw
                        .repo_url
                        .as_deref()
                        .filter(|u| !u.trim().is_empty())
                    {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("🌐 GitHub").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(45, 27, 78)),
                            )
                            .clicked()
                        {
                            if let Err(e) = open_url(repo_url) {
                                self.status_message = Some((e, true));
                            }
                        }
                    }
                });
            });

        // Barra lateral colorida de destaque à esquerda do cartão
        let card_rect = card_resp.response.rect;
        let stripe_rect = egui::Rect::from_min_max(
            card_rect.min + Vec2::new(1.0, 6.0),
            egui::pos2(card_rect.min.x + 5.0, card_rect.max.y - 6.0),
        );
        ui.painter()
            .rect_filled(stripe_rect, Rounding::same(3.0), accent_color);

        ui.add_space(10.0);
    }

    fn render_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        egui::Window::new("Configurações do Hub")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("URL do catalog.json no Git (ou caminho local):").strong());
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft_config.catalog_url)
                        .desired_width(f32::INFINITY)
                        .hint_text(
                            "https://raw.githubusercontent.com/usuario/repo/main/catalog.json",
                        ),
                );
                ui.label(
                    RichText::new(
                        "Dica: links github.com/.../blob/... são convertidos automaticamente para raw.",
                    )
                    .size(11.5)
                    .color(Color32::from_rgb(196, 181, 253)),
                );

                ui.add_space(10.0);
                ui.label(
                    RichText::new("Repositório GitHub do próprio Hub (auto-update opcional):")
                        .strong(),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft_config.hub_github_repo)
                        .desired_width(f32::INFINITY)
                        .hint_text("usuario/kammal-entertainment"),
                );

                ui.add_space(10.0);
                ui.label(RichText::new("Pasta onde os programas são instalados:").strong());
                let mut install_root_str =
                    self.draft_config.install_root.to_string_lossy().to_string();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut install_root_str)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.draft_config.install_root = PathBuf::from(install_root_str);
                }

                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.draft_config.auto_check_on_startup,
                    "Verificar atualizações no Git automaticamente ao abrir o Hub",
                );

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("💾 Salvar e Sincronizar")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(124, 58, 237)),
                        )
                        .clicked()
                    {
                        self.draft_config.catalog_url =
                            normalize_git_raw_url(&self.draft_config.catalog_url);
                        self.state.config = self.draft_config.clone();
                        match save_state(&self.state) {
                            Ok(()) => {
                                self.show_settings = false;
                                if !self.state.config.catalog_url.trim().is_empty() {
                                    self.start_sync(ctx.clone());
                                }
                            }
                            Err(e) => {
                                self.status_message = Some((e, true));
                            }
                        }
                    }

                    if ui
                        .add(
                            egui::Button::new("Exportar hub_config.json para distribuir")
                                .fill(Color32::from_rgb(45, 27, 78)),
                        )
                        .clicked()
                    {
                        let out_path = exe_dir().join("hub_config.json");
                        let mut cfg = self.draft_config.clone();
                        cfg.catalog_url = normalize_git_raw_url(&cfg.catalog_url);
                        match serde_json::to_string_pretty(&cfg)
                            .map_err(|e| e.to_string())
                            .and_then(|json| {
                                std::fs::write(&out_path, json).map_err(|e| e.to_string())
                            }) {
                            Ok(()) => {
                                self.status_message = Some((
                                    format!(
                                        "hub_config.json salvo em {}.",
                                        out_path.display()
                                    ),
                                    false,
                                ));
                            }
                            Err(e) => {
                                self.status_message =
                                    Some((format!("Erro ao exportar: {e}"), true));
                            }
                        }
                    }
                });
            });
        self.show_settings = open;
    }
}

impl eframe::App for KammalHubApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events();
        self.render_top_bar(ctx);
        self.render_bottom_bar(ctx);
        self.render_right_hero_panel(ctx);
        self.render_settings_window(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(13, 8, 24))
                    .inner_margin(egui::Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                self.render_hub_update_banner(ui, ctx);

                if !self.warnings.is_empty() {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(69, 26, 3))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(217, 119, 6)))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(egui::Margin::same(10.0))
                        .show(ui, |ui| {
                            for w in &self.warnings {
                                ui.label(
                                    RichText::new(format!("⚠ {w}"))
                                        .size(12.0)
                                        .color(Color32::from_rgb(253, 230, 138)),
                                );
                            }
                        });
                    ui.add_space(10.0);
                }

                if self.state.config.catalog_url.trim().is_empty() && self.catalog_apps.is_empty() {
                    self.render_onboarding(ui, ctx);
                    return;
                }

                self.render_filters(ui);

                let query = self.search_query.trim().to_lowercase();
                let filtered: Vec<ResolvedApp> = self
                    .catalog_apps
                    .iter()
                    .filter(|app| {
                        let inst = self
                            .state
                            .installed
                            .get(&app.raw.id)
                            .filter(|i| i.executable_path.exists());

                        let tab_ok = match self.active_tab {
                            FilterTab::All => true,
                            FilterTab::Installed => inst.is_some(),
                            FilterTab::UpdatesAvailable => match (inst, &app.latest_version) {
                                (Some(i), Some(latest)) => is_newer_version(latest, &i.version),
                                _ => false,
                            },
                        };
                        if !tab_ok {
                            return false;
                        }
                        if self.selected_category != "Todas"
                            && app.raw.category != self.selected_category
                        {
                            return false;
                        }
                        if self.selected_author != "Todos" && app.raw.author != self.selected_author {
                            return false;
                        }
                        if !query.is_empty() {
                            let haystack = format!(
                                "{} {} {} {} {}",
                                app.raw.name,
                                app.raw.author,
                                app.raw.category,
                                app.raw.description,
                                app.raw.tags.join(" ")
                            )
                            .to_lowercase();
                            if !haystack.contains(&query) {
                                return false;
                            }
                        }
                        true
                    })
                    .cloned()
                    .collect();

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if filtered.is_empty() {
                            if self.syncing {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label("Carregando programas do GitHub...");
                                });
                            } else {
                                ui.label(
                                    RichText::new("Nenhum programa encontrado com esses filtros.")
                                        .color(Color32::from_rgb(196, 181, 253)),
                                );
                            }
                        } else {
                            for app in &filtered {
                                self.render_app_card(ui, app, ctx);
                            }
                        }
                    });
            });
    }
}

fn tab_pill(ui: &mut egui::Ui, current: &mut FilterTab, target: FilterTab, label: &str) {
    let selected = *current == target;
    let fill = if selected {
        Color32::from_rgb(124, 58, 237)
    } else {
        Color32::from_rgb(39, 23, 70)
    };
    let text_color = if selected {
        Color32::WHITE
    } else {
        Color32::from_rgb(221, 214, 254)
    };
    if ui
        .add(egui::Button::new(RichText::new(label).size(12.5).color(text_color)).fill(fill))
        .clicked()
    {
        *current = target;
    }
}

fn stat_tile(ui: &mut egui::Ui, value: &str, label: &str, value_color: Color32) {
    egui::Frame::none()
        .fill(Color32::from_rgb(19, 11, 35))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(76, 40, 137)))
        .rounding(Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(6.0, 8.0))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(value)
                        .size(17.0)
                        .strong()
                        .color(value_color),
                );
                ui.label(
                    RichText::new(label)
                        .size(10.5)
                        .color(Color32::from_rgb(196, 181, 253)),
                );
            });
        });
}

fn badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::none()
        .fill(bg)
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(fg));
        });
}

fn shorten_text(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn apply_gta6_purple_theme(ctx: &egui::Context) {
    // Impede que o Windows em modo claro sobrescreva os widgets do egui para branco.
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();

    visuals.dark_mode = true;
    visuals.panel_fill = Color32::from_rgb(13, 8, 24);
    visuals.window_fill = Color32::from_rgb(23, 14, 42);
    visuals.extreme_bg_color = Color32::from_rgb(15, 9, 28);
    visuals.faint_bg_color = Color32::from_rgb(30, 18, 54);
    visuals.override_text_color = Some(Color32::from_rgb(245, 243, 255));
    visuals.selection.bg_fill = Color32::from_rgb(124, 58, 237);
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(232, 121, 249));
    visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(91, 44, 165));
    visuals.window_rounding = Rounding::same(10.0);

    // Noninteractive (labels, separadores, botões desabilitados)
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(27, 17, 48);
    visuals.widgets.noninteractive.weak_bg_fill = Color32::from_rgb(27, 17, 48);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(65, 35, 118));
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(196, 181, 253));
    visuals.widgets.noninteractive.rounding = Rounding::same(7.0);

    // Inactive (botões, dropdowns e inputs em repouso)
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(45, 27, 78);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(45, 27, 78);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(91, 44, 165));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(245, 243, 255));
    visuals.widgets.inactive.rounding = Rounding::same(7.0);

    // Hovered
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(76, 40, 137);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(76, 40, 137);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(232, 121, 249));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(7.0);

    // Active / Open
    visuals.widgets.active.bg_fill = Color32::from_rgb(124, 58, 237);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(124, 58, 237);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(240, 171, 252));
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(7.0);

    visuals.widgets.open.bg_fill = Color32::from_rgb(59, 33, 107);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(59, 33, 107);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(232, 121, 249));
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.rounding = Rounding::same(7.0);

    style.visuals = visuals;
    style.spacing.button_padding = Vec2::new(11.0, 6.5);
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);

    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style(style);
}
