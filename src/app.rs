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
use eframe::egui::{self, Color32, RichText, Rounding, Stroke, Vec2};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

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

pub struct KammalHubApp {
    state: HubState,
    hub_title: String,
    catalog_apps: Vec<ResolvedApp>,
    hub_update: Option<ResolvedHubUpdate>,
    warnings: Vec<String>,

    syncing: bool,
    busy_transfer: Option<ActiveTransfer>,
    status_message: Option<(String, bool)>, // (texto, is_error)

    search_query: String,
    active_tab: FilterTab,
    selected_category: String,
    selected_author: String,
    expanded_changelogs: HashSet<String>,

    show_settings: bool,
    draft_config: HubConfig,

    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
}

impl KammalHubApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_dark_theme(&cc.egui_ctx);

        let state = load_state();
        let draft_config = state.config.clone();
        let (tx, rx) = mpsc::channel();

        let mut app = Self {
            state,
            hub_title: "Kammal Entertainment".to_string(),
            catalog_apps: Vec::new(),
            hub_update: None,
            warnings: Vec::new(),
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
            tx,
            rx,
        };

        // Logo que abrir o Hub, sincroniza automaticamente com o Git se configurado.
        if app.state.config.auto_check_on_startup && !app.state.config.catalog_url.trim().is_empty()
        {
            app.start_sync(cc.egui_ctx.clone());
        } else if app.state.config.catalog_url.trim().is_empty() {
            app.status_message = Some((
                "Configure a URL do catalog.json no Git (ou crie um catálogo de exemplo).".to_string(),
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
                let step_label = format!("Atualizando ({}/{}): {}", idx + 1, total_count, app.raw.name);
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

            if let Err(err) = perform_hub_self_update(
                &update.download_url,
                update.asset_name.as_deref(),
                &cb,
            ) {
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
                            self.state.last_sync_label = Some(format!("{count} programa(s) no catálogo"));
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

    fn apps_with_updates(&self) -> Vec<ResolvedApp> {
        self.catalog_apps
            .iter()
            .filter(|app| {
                if let (Some(inst), Some(latest)) =
                    (self.state.installed.get(&app.raw.id), app.latest_version.as_deref())
                {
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
                    .fill(Color32::from_rgb(20, 24, 33))
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 45, 61))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&self.hub_title)
                                    .size(20.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            ui.add_space(6.0);
                            badge(
                                ui,
                                &format!("v{APP_VERSION}"),
                                Color32::from_rgb(45, 55, 78),
                                Color32::from_rgb(190, 208, 245),
                            );
                        });
                        let subtitle = if self.syncing {
                            "Verificando atualizações no Git...".to_string()
                        } else if self.state.config.catalog_url.trim().is_empty() {
                            "Nenhum repositório Git configurado".to_string()
                        } else {
                            format!("Fonte Git: {}", shorten_text(&self.state.config.catalog_url, 62))
                        };
                        ui.label(
                            RichText::new(subtitle)
                                .size(12.0)
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("⚙ Configurações").size(13.0))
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
                                    "↻ Atualizar do Git"
                                })
                                .size(13.0),
                            ),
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
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(217, 119, 6)),
                            );
                            if upd_btn.clicked() {
                                self.start_update_all(updates, ctx.clone());
                            }
                        }
                    });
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
                    .fill(Color32::from_rgb(18, 21, 29))
                    .inner_margin(egui::Margin::symmetric(18.0, 8.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 45, 61))),
            )
            .show(ctx, |ui| {
                if let Some(transfer) = &self.busy_transfer {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&transfer.label).color(Color32::WHITE));
                        if let Some(total) = transfer.total.filter(|t| *t > 0) {
                            let frac = (transfer.downloaded as f32 / total as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(220.0)
                                    .text(format!(
                                        "{:.1} / {:.1} MB",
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
                                .color(Color32::from_rgb(148, 163, 184)),
                            );
                        }
                    });
                } else if let Some((msg, is_err)) = &self.status_message {
                    let color = if *is_err {
                        Color32::from_rgb(248, 113, 113)
                    } else {
                        Color32::from_rgb(148, 163, 184)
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
            .fill(Color32::from_rgb(30, 58, 138))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(59, 130, 246)))
            .rounding(Rounding::same(8.0))
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Nova versão do Hub disponível: v{} (atual: v{})",
                                update.latest_version, APP_VERSION
                            ))
                            .strong()
                            .size(14.0)
                            .color(Color32::WHITE),
                        );
                        if let Some(notes) = &update.changelog {
                            ui.label(
                                RichText::new(shorten_text(notes.trim(), 140))
                                    .size(12.0)
                                    .color(Color32::from_rgb(219, 234, 254)),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = ui.add_enabled(
                            self.busy_transfer.is_none(),
                            egui::Button::new(
                                RichText::new("⬇ Atualizar Hub e Reiniciar")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(37, 99, 235)),
                        );
                        if btn.clicked() {
                            self.start_hub_self_update(update, ctx.clone());
                        }
                    });
                });
            });
        ui.add_space(10.0);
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
        let installed_count = self
            .catalog_apps
            .iter()
            .filter(|a| {
                self.state
                    .installed
                    .get(&a.raw.id)
                    .map(|i| i.executable_path.exists())
                    .unwrap_or(false)
            })
            .count();

        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.active_tab,
                FilterTab::All,
                format!("Todos ({})", self.catalog_apps.len()),
            );
            ui.selectable_value(
                &mut self.active_tab,
                FilterTab::Installed,
                format!("Instalados ({installed_count})"),
            );
            ui.selectable_value(
                &mut self.active_tab,
                FilterTab::UpdatesAvailable,
                format!("Atualizações ({updates_count})"),
            );

            ui.separator();

            ui.label("Buscar:");
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .desired_width(200.0)
                    .hint_text("Nome, autor ou tag..."),
            );

            ui.label("Categoria:");
            egui::ComboBox::from_id_salt("cat_filter")
                .selected_text(&self.selected_category)
                .show_ui(ui, |ui| {
                    for cat in &categories {
                        ui.selectable_value(&mut self.selected_category, cat.clone(), cat);
                    }
                });

            ui.label("Autor:");
            egui::ComboBox::from_id_salt("author_filter")
                .selected_text(&self.selected_author)
                .show_ui(ui, |ui| {
                    for auth in &authors {
                        ui.selectable_value(&mut self.selected_author, auth.clone(), auth);
                    }
                });
        });
        ui.add_space(10.0);
    }

    fn render_onboarding(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::none()
            .fill(Color32::from_rgb(26, 32, 44))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(55, 65, 81)))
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
                    "Para começar, aponte o Hub para o arquivo catalog.json no repositório Git de vocês (GitHub, GitLab, etc.).\n\
                     Quando for distribuir o .exe para seus amigos, basta mandar junto um hub_config.json com a URL do catálogo!",
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new("⚙ Configurar URL do Git").strong())
                        .clicked()
                    {
                        self.draft_config = self.state.config.clone();
                        self.show_settings = true;
                    }
                    if ui.button("📄 Gerar catalog.json de exemplo aqui").clicked() {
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

        let border_color = if has_update {
            Color32::from_rgb(217, 119, 6)
        } else if installed.is_some() {
            Color32::from_rgb(34, 197, 94)
        } else {
            Color32::from_rgb(45, 54, 72)
        };

        egui::Frame::none()
            .fill(Color32::from_rgb(24, 29, 40))
            .stroke(Stroke::new(1.0_f32, border_color))
            .rounding(Rounding::same(8.0))
            .inner_margin(egui::Margin::same(14.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(&app.raw.name)
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            badge(
                                ui,
                                &format!("por {}", app.raw.author),
                                Color32::from_rgb(38, 46, 63),
                                Color32::from_rgb(191, 219, 254),
                            );
                            badge(
                                ui,
                                &app.raw.category,
                                Color32::from_rgb(42, 48, 60),
                                Color32::from_rgb(203, 213, 225),
                            );
                            if let Some(ver) = &app.latest_version {
                                badge(
                                    ui,
                                    &format!("v{ver}"),
                                    Color32::from_rgb(30, 58, 138),
                                    Color32::from_rgb(219, 234, 254),
                                );
                            }
                            if has_update {
                                if let Some(inst) = &installed {
                                    badge(
                                        ui,
                                        &format!("Atualização disponível (instalado v{})", inst.version),
                                        Color32::from_rgb(120, 53, 15),
                                        Color32::from_rgb(253, 230, 138),
                                    );
                                }
                            } else if let Some(inst) = &installed {
                                badge(
                                    ui,
                                    &format!("Instalado v{}", inst.version),
                                    Color32::from_rgb(20, 83, 45),
                                    Color32::from_rgb(187, 247, 208),
                                );
                            }
                        });
                    });
                });

                if !app.raw.description.trim().is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&app.raw.description)
                            .size(13.0)
                            .color(Color32::from_rgb(203, 213, 225)),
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
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for tag in &app.raw.tags {
                            badge(
                                ui,
                                &format!("#{tag}"),
                                Color32::from_rgb(30, 35, 48),
                                Color32::from_rgb(148, 163, 184),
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
                        if ui.small_button(toggle_label).clicked() {
                            if is_open {
                                self.expanded_changelogs.remove(&app.raw.id);
                            } else {
                                self.expanded_changelogs.insert(app.raw.id.clone());
                            }
                        }
                        if is_open {
                            egui::Frame::none()
                                .fill(Color32::from_rgb(17, 21, 30))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(egui::Margin::same(8.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(notes.trim())
                                            .size(12.0)
                                            .color(Color32::from_rgb(186, 198, 214)),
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
                                .fill(Color32::from_rgb(22, 163, 74)),
                            )
                            .clicked()
                        {
                            match launch_app(inst) {
                                Ok(()) => {
                                    self.status_message = Some((
                                        format!("Abrindo {}...", app.raw.name),
                                        false,
                                    ));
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
                                    .fill(Color32::from_rgb(217, 119, 6)),
                                )
                                .clicked()
                            {
                                self.start_install_or_update(app.clone(), ctx.clone());
                            }
                        } else if app.download_url.is_some() {
                            if ui
                                .add_enabled(can_download, egui::Button::new("↻ Reinstalar"))
                                .clicked()
                            {
                                self.start_install_or_update(app.clone(), ctx.clone());
                            }
                        }

                        if ui.button("📁 Pasta").clicked() {
                            if let Err(e) = open_folder(&inst.install_dir) {
                                self.status_message = Some((e, true));
                            }
                        }

                        if ui
                            .add_enabled(
                                self.busy_transfer.is_none(),
                                egui::Button::new(
                                    RichText::new("🗑 Desinstalar")
                                        .color(Color32::from_rgb(252, 165, 165)),
                                ),
                            )
                            .clicked()
                        {
                            match uninstall_app(inst) {
                                Ok(()) => {
                                    self.state.installed.remove(&app.raw.id);
                                    let _ = save_state(&self.state);
                                    self.status_message = Some((
                                        format!("{} removido.", app.raw.name),
                                        false,
                                    ));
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
                            .fill(Color32::from_rgb(37, 99, 235)),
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
                        if ui.button("🌐 Git").clicked() {
                            if let Err(e) = open_url(repo_url) {
                                self.status_message = Some((e, true));
                            }
                        }
                    }
                });
            });
        ui.add_space(8.0);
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
                        .hint_text("https://raw.githubusercontent.com/usuario/repo/main/catalog.json"),
                );
                ui.label(
                    RichText::new("Dica: links github.com/.../blob/... são convertidos automaticamente para raw.")
                        .size(11.5)
                        .color(Color32::from_rgb(148, 163, 184)),
                );

                ui.add_space(10.0);
                ui.label(RichText::new("Repositório GitHub do próprio Hub (auto-update opcional):").strong());
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft_config.hub_github_repo)
                        .desired_width(f32::INFINITY)
                        .hint_text("usuario/kammal-entertainment"),
                );

                ui.add_space(10.0);
                ui.label(RichText::new("Pasta onde os programas são instalados:").strong());
                let mut install_root_str = self.draft_config.install_root.to_string_lossy().to_string();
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
                        .button(RichText::new("💾 Salvar e Sincronizar").strong())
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

                    if ui.button("Exportar hub_config.json para distribuir").clicked() {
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
                                        "hub_config.json salvo em {}. Distribua junto com o .exe!",
                                        out_path.display()
                                    ),
                                    false,
                                ));
                            }
                            Err(e) => {
                                self.status_message = Some((format!("Erro ao exportar: {e}"), true));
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
        self.render_settings_window(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(15, 18, 25))
                    .inner_margin(egui::Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                self.render_hub_update_banner(ui, ctx);

                if !self.warnings.is_empty() {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(69, 26, 3))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(180, 83, 9)))
                        .rounding(Rounding::same(6.0))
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

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if filtered.is_empty() {
                        if self.syncing {
                            ui.label("Carregando programas do Git...");
                        } else {
                            ui.label(
                                RichText::new("Nenhum programa encontrado com esses filtros.")
                                    .color(Color32::from_rgb(148, 163, 184)),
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

fn badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::none()
        .fill(bg)
        .rounding(Rounding::same(5.0))
        .inner_margin(egui::Margin::symmetric(7.0, 2.0))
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

fn apply_dark_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.window_rounding = Rounding::same(8.0);
    style.visuals.widgets.noninteractive.rounding = Rounding::same(6.0);
    style.visuals.widgets.inactive.rounding = Rounding::same(6.0);
    style.visuals.widgets.hovered.rounding = Rounding::same(6.0);
    style.visuals.widgets.active.rounding = Rounding::same(6.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    ctx.set_style(style);
}
