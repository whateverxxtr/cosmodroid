//! `libcosmic` 1.0 `Application` implementation wiring COSMIC theming, `NavBar`, `HeaderBar`,
//! `ContextDrawer`, `ConfigRepository`, live `DaemonEvent` streaming, and async IPC tasks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::prelude::*;
use cosmic::widget::{self, about::About, icon, menu, nav_bar};
use cosmodroid_core::{
    APP_ID, APP_NAME, ConfigRepository, CosmoDroidPaths, DeviceProfile, EcoModePolicy,
    HypervisorKind, InstanceConfig, Orientation,
};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_doctor::{HostReport, run_diagnostics};
use cosmodroid_image::{HttpImageManager, OverlayManager};
use cosmodroid_input::{
    GamepadMode, KeymapPresetKind, KeymapRepository, enumerate_linux_gamepads,
    probe_wayland_pointer_support,
};
use cosmodroid_proto::{
    AppUpdateAppliedInfo, AppUpdateCheckInfo, AppUpdateInfo, DaemonEvent, DaemonRequest,
    DaemonResponse, InstanceSummary, InstanceTelemetry, OverlaySummary, ResourceBudgetInfo,
    SnapshotSummary, StoreDetailsInfo, StoreSearchSummary, SyncStatusInfo,
};
use tracing::warn;
use uuid::Uuid;

use crate::display_bridge::TransportMode;
use crate::state::{
    AppSection, CompatFilter, ContextPage, CreateInstanceDraft, DaemonConnectionState,
    ImageDownloadProgressUi, InstallProgressUi, KeymapperUiState, MultiInstanceUiState,
    PlayAuthUiState, StoreSourceFilter, UiState, UpdaterUiState, ViewportState,
};
use crate::views;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const APP_ICON: &[u8] = include_bytes!("../resources/icons/cosmodroid.svg");

/// Actions triggered from the COSMIC top-left application menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    NewInstance,
    MultiInstanceManager,
    KeymapperEditor,
    OnboardingWizard,
    CheckSelfUpdate,
    RunDoctor,
    About,
}

impl menu::action::MenuAction for MenuAction {
    type Message = Message;

    fn message(&self) -> Self::Message {
        match self {
            Self::NewInstance => Message::ToggleContextPage(ContextPage::CreateInstance),
            Self::MultiInstanceManager => {
                Message::ToggleContextPage(ContextPage::MultiInstanceManager)
            }
            Self::KeymapperEditor => Message::ToggleContextPage(ContextPage::KeymapperEditor),
            Self::OnboardingWizard => Message::ToggleContextPage(ContextPage::OnboardingWizard),
            Self::CheckSelfUpdate => Message::CheckSelfUpdate,
            Self::RunDoctor => Message::RunDoctor,
            Self::About => Message::ToggleContextPage(ContextPage::About),
        }
    }
}

/// All UI and async background events processed by [`CosmoDroidApp`].
#[derive(Debug, Clone)]
pub enum Message {
    ToggleContextPage(ContextPage),
    JumpToSettings,
    OpenInstanceViewport(Uuid),
    SelectTargetInstance(Uuid),
    RunDoctor,
    DoctorCompleted(Box<HostReport>),
    RefreshDaemon,
    DaemonPolled(Result<DaemonSnapshot, String>),
    DaemonEventReceived(DaemonEvent),
    DownloadDefaultImage,
    OfflineBundlePathChanged(String),
    SubmitImportOfflineImage,
    ImageDownloadFinished(Result<String, String>),
    SetImageChannel(cosmodroid_core::ImageChannel),
    VerifyInstalledImage(String),
    RemoveInstalledImage(String),
    PruneUnusedImages,
    CloneInstance(Uuid),
    ResetInstance(Uuid),
    InstancesReloaded(Result<String, String>),
    OverlayIdChanged(String),
    OverlaySourceChanged(String),
    OverlayKindSelected(usize),
    SubmitInstallOverlay,
    ToggleOverlay(String, bool),
    RemoveOverlay(String),
    OverlaysUpdated(Result<Vec<OverlaySummary>, String>),
    StartInstance(Uuid),
    StopInstance(Uuid),
    PauseInstance(Uuid),
    ResumeInstance(Uuid),
    InstanceActionFinished(Result<InstanceActionOutcome, String>),
    DraftNameChanged(String),
    DraftProfileSelected(usize),
    DraftImageSelected(String),
    CreateInstanceSubmit,
    StoreQueryChanged(String),
    SubmitStoreSearch,
    ClearStoreSearch,
    SetSourceFilter(StoreSourceFilter),
    SetCompatFilter(CompatFilter),
    StoreSearchFinished(Result<Vec<StoreSearchSummary>, String>),
    OpenAppDetails {
        package_name: String,
        source: String,
    },
    AppDetailsLoaded(Result<Box<StoreDetailsInfo>, String>),
    LocalApkInputChanged(String),
    SubmitLocalApkInstall,
    CheckUpdates,
    UpdatesLoaded(Result<Vec<AppUpdateInfo>, String>),
    RequestInstallApp {
        package_name: String,
        source: String,
    },
    RequestUninstallApp(String),
    AppInstallFinished {
        package_name: String,
        result: Result<String, String>,
    },
    DispenserUrlChanged(String),
    AuthenticatePlayAnonymous,
    LogoutPlay,
    PlayAuthUpdated(Result<PlayAuthUiState, String>),
    SetAutoDownloadImage(bool),
    SetCreateDesktopShortcuts(bool),
    SetEcoMode(bool),
    ToggleOrientation,
    ToggleMute,
    ToggleFpsHud,
    ToggleKeymapOverlay,
    KeymapPackageChanged(String),
    ApplyKeymapPreset(KeymapPresetKind),
    SelectSavedKeymap(String),
    KeymapNewKindSelected(usize),
    KeymapNewKeyChanged(String),
    KeymapNewLabelChanged(String),
    KeymapNewXChanged(String),
    KeymapNewYChanged(String),
    AddKeymapBinding,
    RemoveKeymapBinding(usize),
    AdjustFpsSensitivity(f32),
    SetGamepadMode(GamepadMode),
    ToggleFpsPointerLock,
    RefreshGamepads,
    SaveKeymapProfile,
    DeleteKeymapProfile(String),
    KeymapSaved(Result<String, String>),
    RefreshTelemetry,
    TelemetryLoaded(Result<(Vec<InstanceTelemetry>, ResourceBudgetInfo), String>),
    SwitchInstanceHypervisor(Uuid, HypervisorKind),
    AdjustInstanceResources(Uuid, u32, u32, Option<u32>),
    ToggleInstanceEcoMode(Uuid, bool, EcoModePolicy),
    SetAllInstancesEcoMode(bool),
    AssignInstanceGroup(Uuid, Option<String>),
    ToggleSyncFollower(Uuid),
    SetSyncJitter(u32),
    StartMultiSync,
    StopMultiSync,
    SyncStatusLoaded(Result<SyncStatusInfo, String>),
    SnapshotNameChanged(String),
    CreateInstanceSnapshot,
    RefreshSnapshots,
    RestoreInstanceSnapshot(String),
    DeleteInstanceSnapshot(String),
    SnapshotsLoaded(Result<Vec<SnapshotSummary>, String>),
    ApplyGpsPreset(&'static str),
    SetSimulatedBattery(u8, bool),
    ToggleAirplaneMode,
    SingleAppPkgChanged(String),
    LaunchSingleAppWindow,
    PreviewLayoutPreset(&'static str),
    GithubRepoDraftChanged(String),
    SaveGithubRepo,
    SetCheckAppUpdatesOnStartup(bool),
    CheckSelfUpdate,
    SelfUpdateChecked {
        result: Result<Box<AppUpdateCheckInfo>, String>,
        silent: bool,
    },
    ApplySelfUpdate,
    SelfUpdateApplied(Result<AppUpdateAppliedInfo, String>),
    ApplyUserSetup,
    UserSetupFinished(Result<String, String>),
    ExportSupportBundle,
    SupportBundleFinished(Result<String, String>),
    ExportAppBackup,
    AppBackupFinished(Result<String, String>),
    RunHostBenchmark,
    HostBenchmarkFinished(String),
    OnboardingStepSelected(u8),
    CompleteOnboardingWizard,
    AndroidNavBack,
    AndroidNavHome,
    DismissToast,
    OpenUrl(String),
}

/// Snapshot returned by polling `cosmodroid-daemon` over Unix domain socket.
#[derive(Debug, Clone)]
pub struct DaemonSnapshot {
    pub uptime_secs: u64,
    pub running_instances: usize,
    pub installed_images: usize,
    pub summaries: Vec<InstanceSummary>,
    pub play_auth: Option<PlayAuthUiState>,
}

/// Outcome of an async VM lifecycle command sent to `cosmodroid-daemon`.
#[derive(Debug, Clone)]
pub struct InstanceActionOutcome {
    pub instance_id: Uuid,
    pub message: String,
    pub display_socket: Option<String>,
}

/// Top-level `libcosmic` application model for `CosmoDroid`.
pub struct CosmoDroidApp {
    core: cosmic::Core,
    nav: nav_bar::Model,
    pub(crate) context_page: ContextPage,
    about: About,
    key_binds: HashMap<menu::KeyBind, MenuAction>,
    pub(crate) paths: CosmoDroidPaths,
    pub(crate) state: UiState,
}

impl cosmic::Application for CosmoDroidApp {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(
        core: cosmic::Core,
        _flags: Self::Flags,
    ) -> (Self, Task<cosmic::Action<Self::Message>>) {
        let mut nav = nav_bar::Model::default();
        for (idx, section) in AppSection::all().iter().copied().enumerate() {
            let item = nav
                .insert()
                .text(section.title())
                .data::<AppSection>(section)
                .icon(icon::from_name(section.icon_name()));
            if idx == 0 {
                item.activate();
            }
        }

        let about = About::default()
            .name(APP_NAME)
            .icon(icon::from_svg_bytes(APP_ICON))
            .version(env!("CARGO_PKG_VERSION"))
            .license(env!("CARGO_PKG_LICENSE"))
            .links([("GitHub Repository", REPOSITORY)]);

        let paths = CosmoDroidPaths::resolve()
            .unwrap_or_else(|_| CosmoDroidPaths::under_root("/tmp/cosmodroid"));
        let _ = paths.ensure_all();
        let state = Self::build_initial_ui_state(&paths);
        let open_onboarding =
            !state.global_config.onboarding_completed && state.installed_images.is_empty();
        let auto_check_updates = state.global_config.check_app_updates_on_startup;

        let mut app = Self {
            core,
            nav,
            context_page: if open_onboarding {
                ContextPage::OnboardingWizard
            } else {
                ContextPage::About
            },
            about,
            key_binds: HashMap::new(),
            paths,
            state,
        };
        if open_onboarding {
            app.set_show_context(true);
        }

        let mut startup_tasks = vec![app.update_title(), app.spawn_daemon_poll()];
        if auto_check_updates {
            startup_tasks.push(app.spawn_check_self_update(true));
        }
        (app, Task::batch(startup_tasks))
    }

    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        let menu_bar = menu::bar(vec![menu::Tree::with_children(
            menu::root("CosmoDroid").apply(Element::from),
            menu::items(
                &self.key_binds,
                vec![
                    menu::Item::Button("Yeni Örnek Oluştur", None, MenuAction::NewInstance),
                    menu::Item::Button(
                        "Çoklu Örnek, Eco & Sync",
                        None,
                        MenuAction::MultiInstanceManager,
                    ),
                    menu::Item::Button("Keymapper Editörü", None, MenuAction::KeymapperEditor),
                    menu::Item::Button("Kurulum Sihirbazı", None, MenuAction::OnboardingWizard),
                    menu::Item::Button("Güncellemeleri Denetle", None, MenuAction::CheckSelfUpdate),
                    menu::Item::Button("Sistemi Tara (Doctor)", None, MenuAction::RunDoctor),
                    menu::Item::Divider,
                    menu::Item::Button("Hakkında", None, MenuAction::About),
                ],
            ),
        )]);
        vec![menu_bar.into()]
    }

    fn header_end(&self) -> Vec<Element<'_, Self::Message>> {
        let daemon_badge = match &self.state.daemon {
            DaemonConnectionState::Checking => "Daemon: Kontrol...",
            DaemonConnectionState::Connected { .. } => "Daemon: Bağlı",
            DaemonConnectionState::Offline(_) => "Daemon: Çevrimdışı",
        };
        let mut items: Vec<Element<'_, Self::Message>> = Vec::with_capacity(5);
        if let Some(check) = &self.state.updater.latest_check
            && check.update_available
        {
            items.push(
                widget::button::suggested(format!("Güncelleme: v{}", check.latest_version))
                    .on_press(Message::JumpToSettings)
                    .into(),
            );
        }
        items.push(
            widget::button::standard(daemon_badge)
                .on_press(Message::RefreshDaemon)
                .into(),
        );
        items.push(
            widget::button::standard("Çoklu Örnek")
                .on_press(Message::ToggleContextPage(
                    ContextPage::MultiInstanceManager,
                ))
                .into(),
        );
        items.push(
            widget::button::standard("Keymapper")
                .on_press(Message::ToggleContextPage(ContextPage::KeymapperEditor))
                .into(),
        );
        items.push(
            widget::button::standard("Kontroller")
                .on_press(Message::ToggleContextPage(ContextPage::QuickControls))
                .into(),
        );
        items
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<cosmic::Action<Self::Message>> {
        self.nav.activate(id);
        self.update_title()
    }

    fn context_drawer(&self) -> widget::ContextDrawer<'_, Self::Message> {
        match self.context_page {
            ContextPage::About => widget::context_drawer(
                widget::about(&self.about, |url| Message::OpenUrl(url.to_string())),
                Message::ToggleContextPage(ContextPage::About),
            ),
            ContextPage::QuickControls => widget::context_drawer(
                self.quick_controls_drawer(),
                Message::ToggleContextPage(ContextPage::QuickControls),
            )
            .title("Hızlı Ekran Kontrolleri"),
            ContextPage::CreateInstance => widget::context_drawer(
                self.create_instance_drawer(),
                Message::ToggleContextPage(ContextPage::CreateInstance),
            )
            .title("Yeni Android Örneği"),
            ContextPage::AppDetails => widget::context_drawer(
                self.app_details_drawer(),
                Message::ToggleContextPage(ContextPage::AppDetails),
            )
            .title("Uygulama Detayları"),
            ContextPage::KeymapperEditor => widget::context_drawer(
                views::keymapper::drawer_view(&self.state),
                Message::ToggleContextPage(ContextPage::KeymapperEditor),
            )
            .title("COSMIC Keymapper & Gamepad"),
            ContextPage::MultiInstanceManager => widget::context_drawer(
                views::multi_instance::drawer_view(&self.state),
                Message::ToggleContextPage(ContextPage::MultiInstanceManager),
            )
            .title("Çoklu Örnek, Eco-Mode & Sync"),
            ContextPage::OnboardingWizard => widget::context_drawer(
                views::onboarding::drawer_view(&self.state),
                Message::ToggleContextPage(ContextPage::OnboardingWizard),
            )
            .title("CosmoDroid Kurulum Sihirbazı"),
        }
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let active = self
            .nav
            .active_data::<AppSection>()
            .copied()
            .unwrap_or(AppSection::Library);

        let page = match active {
            AppSection::Library => views::library::view(&self.state),
            AppSection::Store => views::store::view(&self.state),
            AppSection::Instances => views::instances::view(&self.state),
            AppSection::Settings => views::settings::view(&self.state),
        };

        if let Some(toast) = &self.state.last_toast {
            let sp = cosmic::theme::spacing();
            let bar = widget::container(
                widget::row::with_capacity(3)
                    .push(widget::text::caption(toast))
                    .push(views::h_spacer())
                    .push(widget::button::text("Kapat").on_press(Message::DismissToast))
                    .align_y(Alignment::Center),
            )
            .padding([sp.space_xxs, sp.space_m])
            .width(Length::Fill)
            .class(cosmic::style::Container::Card);

            widget::column::with_capacity(2)
                .push(page)
                .push(bar)
                .height(Length::Fill)
                .into()
        } else {
            page
        }
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        Subscription::batch([
            cosmic::iced::time::every(Duration::from_secs(5)).map(|_| Message::RefreshDaemon),
            self.daemon_events_subscription(),
        ])
    }

    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            Message::RunDoctor => Task::perform(
                tokio::task::spawn_blocking(run_diagnostics),
                |res| match res {
                    Ok(report) => cosmic::action::app(Message::DoctorCompleted(Box::new(report))),
                    Err(_) => cosmic::action::app(Message::DismissToast),
                },
            ),
            Message::RefreshDaemon => self.spawn_daemon_poll(),
            Message::DownloadDefaultImage => self.spawn_image_download(),
            Message::SubmitImportOfflineImage => self.spawn_import_offline_image(),
            Message::VerifyInstalledImage(id) => self.spawn_verify_image(id),
            Message::RemoveInstalledImage(id) => self.spawn_remove_image(id),
            Message::PruneUnusedImages => self.spawn_prune_images(),
            Message::CloneInstance(id) => self.spawn_clone_instance(id),
            Message::ResetInstance(id) => self.spawn_reset_instance(id),
            Message::InstancesReloaded(res) => {
                let repo = ConfigRepository::new(self.paths.clone());
                self.state.instances = repo.list_instances().unwrap_or_default();
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Örnek işlemi başarısız: {err}"),
                });
                self.spawn_daemon_poll()
            }
            Message::SubmitInstallOverlay => self.spawn_install_overlay(),
            Message::ToggleOverlay(id, enabled) => self.spawn_toggle_overlay(id, enabled),
            Message::RemoveOverlay(id) => self.spawn_remove_overlay(id),
            Message::StartInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::StartInstance {
                    instance_id: id.to_string(),
                },
            ),
            Message::StopInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::StopInstance {
                    instance_id: id.to_string(),
                },
            ),
            Message::PauseInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::PauseInstance {
                    instance_id: id.to_string(),
                },
            ),
            Message::ResumeInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::ResumeInstance {
                    instance_id: id.to_string(),
                },
            ),
            Message::AndroidNavBack => {
                self.spawn_nav_keyevent(cosmodroid_proto::keycodes::KEYCODE_BACK)
            }
            Message::AndroidNavHome => {
                self.spawn_nav_keyevent(cosmodroid_proto::keycodes::KEYCODE_HOME)
            }
            Message::SubmitStoreSearch => self.spawn_store_search(),
            Message::OpenAppDetails {
                package_name,
                source,
            } => self.spawn_store_details(package_name, source),
            Message::RequestInstallApp {
                package_name,
                source,
            } => self.spawn_store_install(package_name, source),
            Message::SubmitLocalApkInstall => self.spawn_local_apk_install(),
            Message::CheckUpdates => self.spawn_check_updates(),
            Message::RequestUninstallApp(pkg) => self.spawn_uninstall_app(pkg),
            Message::AuthenticatePlayAnonymous => self.spawn_play_auth_anonymous(),
            Message::LogoutPlay => self.spawn_play_logout(),
            Message::SaveKeymapProfile => self.spawn_save_keymap_profile(),
            Message::DeleteKeymapProfile(pkg) => self.spawn_delete_keymap_profile(pkg),
            Message::InstanceActionFinished(Ok(outcome)) => {
                self.state.last_toast = Some(outcome.message.clone());
                self.state.viewport.status_banner = outcome.message;
                if let Some(sock) = outcome.display_socket {
                    self.state.viewport.active_instance_id = Some(outcome.instance_id);
                    self.state.viewport.display_socket = Some(sock);
                    self.state.viewport.transport = TransportMode::DmaBufZeroCopy;
                }
                self.spawn_daemon_poll()
            }
            other => self.handle_secondary_message(other),
        }
    }
}

impl CosmoDroidApp {
    fn build_initial_ui_state(paths: &CosmoDroidPaths) -> UiState {
        let repo = ConfigRepository::new(paths.clone());
        let global_config = repo.load_global_config().unwrap_or_default();
        let dispenser_url_draft = global_config.play_dispenser_url.clone().unwrap_or_default();
        let instances = repo.list_instances().unwrap_or_default();
        let installed_images = HttpImageManager::new(paths.clone())
            .and_then(|mgr| mgr.list_installed_manifests())
            .unwrap_or_default();
        let installed_overlays = OverlayManager::new(paths.clone())
            .ok()
            .and_then(|mgr| crate::store_tasks::list_local_overlay_summaries(&mgr).ok())
            .unwrap_or_default();
        let saved_keymaps = KeymapRepository::new(paths.clone())
            .list_profiles()
            .unwrap_or_default();
        let mut keymapper = KeymapperUiState {
            saved_profiles: saved_keymaps.clone(),
            wayland_fps_summary: probe_wayland_pointer_support().summary,
            gamepads: enumerate_linux_gamepads(),
            ..KeymapperUiState::default()
        };
        if let Some(first_prof) = saved_keymaps.into_iter().next() {
            keymapper.package_input.clone_from(&first_prof.package_name);
            keymapper.active_profile = first_prof;
        }
        let host_report = run_diagnostics();
        let active_instance_id = instances.first().map(|i| i.id);
        let updater = UpdaterUiState::from_repo(global_config.github_repo.clone());
        let mut create_draft = CreateInstanceDraft::default();
        if let Some(first_img) = installed_images.first() {
            create_draft.image_id.clone_from(&first_img.id);
        }

        UiState {
            daemon: DaemonConnectionState::Checking,
            host_report,
            global_config,
            installed_images,
            download_progress: None,
            instances,
            live_summaries: Vec::new(),
            device_profiles: DeviceProfile::built_in_presets(),
            create_draft,
            viewport: ViewportState {
                active_instance_id,
                ..ViewportState::default()
            },
            store_query: String::new(),
            store_searching: false,
            store_installing_pkg: None,
            install_progress: None,
            store_source_filter: StoreSourceFilter::All,
            store_compat_filter: CompatFilter::All,
            store_live_results: None,
            store_featured: UiState::placeholder_store_catalog(),
            store_icon_paths: HashMap::new(),
            selected_app_details: None,
            loading_app_details: false,
            local_apk_path_input: String::new(),
            available_updates: Vec::new(),
            checking_updates: false,
            play_auth: PlayAuthUiState::default(),
            dispenser_url_draft,
            installed_overlays,
            overlay_id_draft: String::new(),
            overlay_source_draft: String::new(),
            overlay_kind_index: 0,
            offline_bundle_path_draft: String::new(),
            keymapper,
            multi: MultiInstanceUiState::default(),
            updater,
            last_toast: None,
        }
    }

    fn handle_secondary_message(&mut self, message: Message) -> Task<cosmic::Action<Message>> {
        match message {
            msg @ (Message::RefreshTelemetry
            | Message::TelemetryLoaded(_)
            | Message::SwitchInstanceHypervisor(_, _)
            | Message::AdjustInstanceResources(_, _, _, _)
            | Message::ToggleInstanceEcoMode(_, _, _)
            | Message::SetAllInstancesEcoMode(_)
            | Message::AssignInstanceGroup(_, _)
            | Message::ToggleSyncFollower(_)
            | Message::SetSyncJitter(_)
            | Message::StartMultiSync
            | Message::StopMultiSync
            | Message::SyncStatusLoaded(_)
            | Message::SnapshotNameChanged(_)
            | Message::CreateInstanceSnapshot
            | Message::RefreshSnapshots
            | Message::RestoreInstanceSnapshot(_)
            | Message::DeleteInstanceSnapshot(_)
            | Message::SnapshotsLoaded(_)
            | Message::ApplyGpsPreset(_)
            | Message::SetSimulatedBattery(_, _)
            | Message::ToggleAirplaneMode
            | Message::SingleAppPkgChanged(_)
            | Message::LaunchSingleAppWindow
            | Message::PreviewLayoutPreset(_)) => self.handle_multi_instance_message(msg),
            msg @ (Message::GithubRepoDraftChanged(_)
            | Message::SaveGithubRepo
            | Message::SetCheckAppUpdatesOnStartup(_)
            | Message::CheckSelfUpdate
            | Message::SelfUpdateChecked { .. }
            | Message::ApplySelfUpdate
            | Message::SelfUpdateApplied(_)
            | Message::ApplyUserSetup
            | Message::UserSetupFinished(_)
            | Message::ExportSupportBundle
            | Message::SupportBundleFinished(_)
            | Message::ExportAppBackup
            | Message::AppBackupFinished(_)
            | Message::RunHostBenchmark
            | Message::HostBenchmarkFinished(_)
            | Message::OnboardingStepSelected(_)
            | Message::CompleteOnboardingWizard) => self.handle_release_message(msg),
            other => {
                self.handle_sync_message(other);
                Task::none()
            }
        }
    }
    fn handle_sync_message(&mut self, message: Message) {
        match message {
            Message::ToggleContextPage(page) => self.on_toggle_context_page(page),
            Message::JumpToSettings => self.activate_section(AppSection::Settings),
            Message::OpenInstanceViewport(id) => {
                self.state.viewport.active_instance_id = Some(id);
                self.activate_section(AppSection::Instances);
            }
            Message::SelectTargetInstance(id) => self.state.viewport.active_instance_id = Some(id),
            Message::DoctorCompleted(report) => {
                self.state.host_report = *report;
                self.state.last_toast = Some("Sistem donanım taraması güncellendi.".into());
            }
            Message::DaemonPolled(res) => self.on_daemon_polled(res),
            Message::DaemonEventReceived(evt) => self.on_daemon_event(evt),
            Message::ImageDownloadFinished(res) => self.on_image_download_finished(res),
            Message::SetImageChannel(ch) => {
                self.state.global_config.image_channel = ch;
                self.persist_global_config();
                self.state.last_toast = Some(format!(
                    "Android imaj güncelleme kanalı '{}' olarak kaydedildi.",
                    ch.as_str()
                ));
            }
            Message::OfflineBundlePathChanged(p) => self.state.offline_bundle_path_draft = p,
            Message::OverlayIdChanged(id) => self.state.overlay_id_draft = id,
            Message::OverlaySourceChanged(src) => self.state.overlay_source_draft = src,
            Message::OverlayKindSelected(idx) => self.state.overlay_kind_index = idx,
            Message::OverlaysUpdated(res) => self.on_overlays_updated(res),
            Message::InstanceActionFinished(Err(err)) => {
                self.state.last_toast = Some(err.clone());
                self.state.viewport.status_banner = err;
            }
            Message::DraftNameChanged(name) => self.state.create_draft.name = name,
            Message::DraftProfileSelected(idx) => self.state.create_draft.profile_index = idx,
            Message::DraftImageSelected(image_id) => self.state.create_draft.image_id = image_id,
            Message::CreateInstanceSubmit => self.submit_new_instance(),
            Message::StoreQueryChanged(q) => self.state.store_query = q,
            Message::ClearStoreSearch => {
                self.state.store_query.clear();
                self.state.store_live_results = None;
                self.state.store_searching = false;
            }
            Message::SetSourceFilter(f) => self.state.store_source_filter = f,
            Message::SetCompatFilter(f) => self.state.store_compat_filter = f,
            Message::StoreSearchFinished(res) => self.on_store_search_finished(res),
            Message::AppDetailsLoaded(res) => self.on_app_details_loaded(res),
            Message::LocalApkInputChanged(p) => self.state.local_apk_path_input = p,
            Message::UpdatesLoaded(res) => self.on_updates_loaded(res),
            Message::AppInstallFinished {
                package_name,
                result,
            } => self.on_app_install_finished(&package_name, result),
            Message::DispenserUrlChanged(u) => self.state.dispenser_url_draft = u,
            Message::PlayAuthUpdated(res) => self.on_play_auth_updated(res),
            Message::SetAutoDownloadImage(v) => {
                self.state.global_config.auto_download_image_on_first_launch = v;
                self.persist_global_config();
            }
            Message::SetCreateDesktopShortcuts(v) => {
                self.state.global_config.create_desktop_shortcuts_on_install = v;
                self.persist_global_config();
            }
            Message::SetEcoMode(v) => {
                self.state.global_config.enable_eco_mode_when_unfocused = v;
                self.persist_global_config();
            }
            Message::ToggleOrientation => {
                self.state.viewport.orientation = match self.state.viewport.orientation {
                    Orientation::Landscape => Orientation::Portrait,
                    Orientation::Portrait => Orientation::Landscape,
                };
            }
            Message::ToggleMute => self.state.viewport.muted = !self.state.viewport.muted,
            Message::ToggleFpsHud => {
                self.state.viewport.show_fps_hud = !self.state.viewport.show_fps_hud;
            }
            Message::ToggleKeymapOverlay => {
                self.state.viewport.show_keymap_overlay = !self.state.viewport.show_keymap_overlay;
            }
            Message::DismissToast => self.state.last_toast = None,
            Message::OpenUrl(url) => self.state.last_toast = Some(format!("Bağlantı: {url}")),
            other => self.handle_keymapper_sync_message(other),
        }
    }

    fn handle_keymapper_sync_message(&mut self, message: Message) {
        match message {
            Message::KeymapPackageChanged(p) => self.state.keymapper.package_input = p,
            Message::ApplyKeymapPreset(kind) => self.on_apply_keymap_preset(kind),
            Message::SelectSavedKeymap(pkg) => self.on_select_saved_keymap(&pkg),
            Message::KeymapNewKindSelected(idx) => self.state.keymapper.new_binding_kind = idx,
            Message::KeymapNewKeyChanged(k) => self.state.keymapper.new_key_input = k,
            Message::KeymapNewLabelChanged(l) => self.state.keymapper.new_label_input = l,
            Message::KeymapNewXChanged(x) => self.state.keymapper.new_x_input = x,
            Message::KeymapNewYChanged(y) => self.state.keymapper.new_y_input = y,
            Message::AddKeymapBinding => self.on_add_keymap_binding(),
            Message::RemoveKeymapBinding(idx) => self.on_remove_keymap_binding(idx),
            Message::AdjustFpsSensitivity(delta) => self.on_adjust_fps_sensitivity(delta),
            Message::SetGamepadMode(mode) => self.on_set_gamepad_mode(mode),
            Message::ToggleFpsPointerLock => self.on_toggle_fps_pointer_lock(),
            Message::RefreshGamepads => self.on_refresh_gamepads(),
            Message::KeymapSaved(res) => self.on_keymap_saved(res),
            _ => {}
        }
    }

    fn on_overlays_updated(&mut self, res: Result<Vec<OverlaySummary>, String>) {
        match res {
            Ok(items) => {
                let count = items.len();
                self.state.installed_overlays = items;
                self.state.overlay_id_draft.clear();
                self.state.overlay_source_draft.clear();
                self.state.last_toast = Some(format!(
                    "Modüler overlay listesi güncellendi ({count} kayıt)."
                ));
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Overlay işlemi başarısız: {err}"));
            }
        }
    }

    fn on_toggle_context_page(&mut self, page: ContextPage) {
        if self.context_page == page {
            self.toggle_show_context();
        } else {
            self.context_page = page;
            self.set_show_context(true);
        }
    }

    fn on_daemon_polled(&mut self, res: Result<DaemonSnapshot, String>) {
        match res {
            Ok(snap) => {
                if snap.installed_images != self.state.installed_images.len() {
                    self.state.installed_images = HttpImageManager::new(self.paths.clone())
                        .and_then(|mgr| mgr.list_installed_manifests())
                        .unwrap_or_default();
                    if !self
                        .state
                        .installed_images
                        .iter()
                        .any(|m| m.id == self.state.create_draft.image_id)
                        && let Some(first) = self.state.installed_images.first()
                    {
                        self.state.create_draft.image_id.clone_from(&first.id);
                    }
                }
                self.state.daemon = DaemonConnectionState::Connected {
                    uptime_secs: snap.uptime_secs,
                    running_instances: snap.running_instances,
                    installed_images: snap.installed_images,
                };
                self.state.live_summaries = snap.summaries;
                if let Some(auth) = snap.play_auth {
                    self.state.play_auth = auth;
                }
            }
            Err(err) => self.state.daemon = DaemonConnectionState::Offline(err),
        }
    }

    fn on_daemon_event(&mut self, evt: DaemonEvent) {
        match evt {
            DaemonEvent::AppInstallProgress {
                package_name,
                percent,
                stage,
                ..
            } => {
                if percent >= 100 {
                    self.state.install_progress = None;
                } else {
                    self.state.install_progress = Some(InstallProgressUi {
                        package_name,
                        percent,
                        stage,
                    });
                }
            }
            DaemonEvent::ImageDownloadProgress {
                image_id,
                artifact,
                downloaded_bytes,
                total_bytes,
            } => {
                let percent = downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(total_bytes)
                    .map_or(0, |v| u8::try_from(v.min(100)).unwrap_or(100));
                self.state.download_progress = Some(ImageDownloadProgressUi {
                    image_id,
                    artifact: artifact.clone(),
                    percent,
                    status_text: format!("İndiriliyor: {artifact} (%{percent})"),
                });
            }
            DaemonEvent::ForegroundPackageChanged { package_name, .. } => {
                if let Some(found) = self
                    .state
                    .keymapper
                    .saved_profiles
                    .iter()
                    .find(|p| p.package_name == package_name)
                    .cloned()
                {
                    let prof_name = found.profile_name.clone();
                    self.state
                        .keymapper
                        .package_input
                        .clone_from(&found.package_name);
                    self.state.keymapper.active_profile = found;
                    self.state.viewport.status_banner =
                        format!("Ön plan: {package_name} • Aktif Keymap: {prof_name}");
                } else {
                    self.state.viewport.status_banner =
                        format!("Ön plan uygulaması: {package_name}");
                }
            }
            DaemonEvent::EcoModeChanged {
                enabled,
                target_fps,
                ..
            } => {
                self.state.last_toast = Some(if enabled {
                    format!("Eco-Mode etkinleştirildi ({target_fps} FPS).")
                } else {
                    format!("Eco-Mode kapatıldı ({target_fps} FPS).")
                });
            }
            DaemonEvent::ResourceBudgetWarning {
                utilization_percent,
                allocated_ram_mib,
                host_total_ram_mib,
            } => {
                self.state.last_toast = Some(format!(
                    "RAM Bütçesi Uyarısı (%{utilization_percent}): {allocated_ram_mib} / {host_total_ram_mib} MiB — Eco-Mode önerilir."
                ));
            }
            DaemonEvent::AppUpdateAvailable {
                current_version,
                latest_version,
                html_url,
            } => {
                self.state.last_toast = Some(format!(
                    "Yeni CosmoDroid sürümü yayınlandı: v{current_version} -> v{latest_version} ({html_url})"
                ));
            }
            DaemonEvent::InstanceStateChanged { .. } | DaemonEvent::AndroidNotification { .. } => {}
        }
    }

    fn on_image_download_finished(&mut self, res: Result<String, String>) {
        self.state.download_progress = None;
        match res {
            Ok(msg) => {
                self.state.installed_images = HttpImageManager::new(self.paths.clone())
                    .and_then(|mgr| mgr.list_installed_manifests())
                    .unwrap_or_default();
                if !self
                    .state
                    .installed_images
                    .iter()
                    .any(|m| m.id == self.state.create_draft.image_id)
                    && let Some(first) = self.state.installed_images.first()
                {
                    self.state.create_draft.image_id.clone_from(&first.id);
                }
                self.state.last_toast = Some(msg);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("İmaj indirilemedi: {err}"));
            }
        }
    }

    fn on_store_search_finished(&mut self, res: Result<Vec<StoreSearchSummary>, String>) {
        self.state.store_searching = false;
        match res {
            Ok(items) => {
                let count = items.len();
                let mut details = Vec::with_capacity(count);
                for item in items {
                    if let Some(icon_path) = &item.cached_icon_path {
                        self.state
                            .store_icon_paths
                            .insert(item.package_name.clone(), PathBuf::from(icon_path));
                    }
                    details.push(UiState::store_summary_to_details(item));
                }
                self.state.store_live_results = Some(details);
                self.state.last_toast = Some(format!("{count} mağaza sonucu bulundu."));
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Mağaza araması başarısız: {err}"));
            }
        }
    }

    fn on_app_details_loaded(&mut self, res: Result<Box<StoreDetailsInfo>, String>) {
        self.state.loading_app_details = false;
        match res {
            Ok(details) => {
                if let Some(icon_path) = &details.cached_icon_path {
                    self.state
                        .store_icon_paths
                        .insert(details.package_name.clone(), PathBuf::from(icon_path));
                }
                self.state.selected_app_details = Some(*details);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Uygulama detayı alınamadı: {err}"));
            }
        }
    }

    fn on_updates_loaded(&mut self, res: Result<Vec<AppUpdateInfo>, String>) {
        self.state.checking_updates = false;
        match res {
            Ok(updates) => {
                let count = updates.len();
                self.state.available_updates = updates;
                self.state.last_toast = Some(if count == 0 {
                    "Tüm yüklü kullanıcı uygulamaları güncel.".into()
                } else {
                    format!("{count} uygulama için güncelleme bulundu.")
                });
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Güncelleme denetimi başarısız: {err}"));
            }
        }
    }

    fn on_play_auth_updated(&mut self, res: Result<PlayAuthUiState, String>) {
        match res {
            Ok(status) => {
                let msg = if status.authenticated {
                    format!(
                        "Google Play oturumu etkin: {}",
                        status.email.as_deref().unwrap_or("anonim")
                    )
                } else {
                    "Google Play oturumu kapatıldı.".into()
                };
                self.state.play_auth = status;
                self.state.last_toast = Some(msg);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Play oturum hatası: {err}"));
            }
        }
    }

    fn on_app_install_finished(&mut self, package_name: &str, result: Result<String, String>) {
        if self.state.store_installing_pkg.as_deref() == Some(package_name) {
            self.state.store_installing_pkg = None;
        }
        self.state.install_progress = None;
        match result {
            Ok(msg) => self.state.last_toast = Some(msg),
            Err(err) => {
                self.state.last_toast = Some(format!("'{package_name}' işlemi başarısız: {err}"));
            }
        }
    }

    fn spawn_nav_keyevent(&mut self, keycode: u32) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            self.state.last_toast = Some("Önce aktif bir Android örneği seçin.".into());
            return Task::none();
        };
        self.spawn_instance_rpc(
            id,
            DaemonRequest::InjectKeyEvent {
                instance_id: id.to_string(),
                keycode,
            },
        )
    }

    fn update_title(&mut self) -> Task<cosmic::Action<Message>> {
        let section_title = self
            .nav
            .active_data::<AppSection>()
            .map_or("Kütüphane", |s| s.title());
        let title = format!("{APP_NAME} — {section_title}");
        if let Some(id) = self.core.main_window_id() {
            self.set_window_title(title, id)
        } else {
            Task::none()
        }
    }

    fn activate_section(&mut self, target: AppSection) {
        let target_id = self
            .nav
            .iter()
            .find(|&id| self.nav.data::<AppSection>(id) == Some(&target));
        if let Some(id) = target_id {
            self.nav.activate(id);
        }
    }

    pub(crate) fn persist_global_config(&mut self) {
        let repo = ConfigRepository::new(self.paths.clone());
        if let Err(err) = repo.save_global_config(&self.state.global_config) {
            warn!(%err, "failed saving config.ron");
            self.state.last_toast = Some(format!("Ayar kaydedilemedi: {err}"));
        }
    }

    fn submit_new_instance(&mut self) {
        let repo = ConfigRepository::new(self.paths.clone());
        let cid = match repo.allocate_next_vsock_cid() {
            Ok(c) => c,
            Err(err) => {
                self.state.last_toast = Some(format!("CID atanamadı: {err}"));
                return;
            }
        };

        let profile = self
            .state
            .device_profiles
            .get(self.state.create_draft.profile_index)
            .cloned()
            .unwrap_or_else(DeviceProfile::rog_phone_9);

        let name = if self.state.create_draft.name.trim().is_empty() {
            format!("Android {cid}")
        } else {
            self.state.create_draft.name.trim().to_string()
        };

        let mut inst =
            InstanceConfig::new_default(name, self.state.create_draft.image_id.clone(), cid);
        inst.display = profile.default_display;
        inst.device_profile = profile;
        inst.resources.vcpus = self.state.create_draft.vcpus;
        inst.resources.memory_mib = self.state.create_draft.memory_mib;

        match repo.save_instance(&inst) {
            Ok(()) => {
                self.state.instances = repo.list_instances().unwrap_or_default();
                self.state.viewport.active_instance_id = Some(inst.id);
                self.set_show_context(false);
                self.state.last_toast = Some(format!("'{}' örneği oluşturuldu.", inst.name));
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Örnek kaydedilemedi: {err}"));
            }
        }
    }

    fn spawn_daemon_poll(&self) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;

                let status = client
                    .call(DaemonRequest::GetDaemonStatus)
                    .await
                    .map_err(|e| e.to_string())?;
                let (uptime_secs, running_instances, installed_images) = match status {
                    DaemonResponse::DaemonStatus {
                        uptime_secs,
                        running_instances,
                        installed_images,
                    } => (uptime_secs, running_instances, installed_images),
                    DaemonResponse::Error { message, .. } => return Err(message),
                    _ => return Err("unexpected status reply".into()),
                };

                let summaries = match client
                    .call(DaemonRequest::ListInstances)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Instances { items } => items,
                    _ => Vec::new(),
                };

                let play_auth = match client.call(DaemonRequest::GetPlayAuthStatus).await {
                    Ok(DaemonResponse::PlayAuthStatus {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    }) => Some(PlayAuthUiState {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    }),
                    _ => None,
                };

                Ok(DaemonSnapshot {
                    uptime_secs,
                    running_instances,
                    installed_images,
                    summaries,
                    play_auth,
                })
            },
            |res| cosmic::action::app(Message::DaemonPolled(res)),
        )
    }

    fn spawn_image_download(&mut self) -> Task<cosmic::Action<Message>> {
        let image_id = cosmodroid_image::DEFAULT_IMAGE_ID.to_string();
        self.state.download_progress = Some(ImageDownloadProgressUi {
            image_id: image_id.clone(),
            artifact: "catalog.json".into(),
            percent: 1,
            status_text: "GitHub kataloğu alınıyor ve indirme başlatılıyor...".into(),
        });
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::DownloadImage { image_id })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(
                        "Bliss OS 16.9.7 FOSS imajı indirildi ve SHA-256 ile doğrulandı.".into(),
                    ),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen yanıt: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::ImageDownloadFinished(res)),
        )
    }

    fn spawn_instance_rpc(
        &self,
        instance_id: Uuid,
        request: DaemonRequest,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client.call(request).await.map_err(|e| e.to_string())? {
                    DaemonResponse::InstanceDisplayReady { display_socket, .. } => {
                        let message = if display_socket == "native-window" {
                            "Android örneği başlatıldı — QEMU penceresi açılıyor.".into()
                        } else {
                            "Android örneği başlatıldı ve ekran soketi hazır.".into()
                        };
                        Ok(InstanceActionOutcome {
                            instance_id,
                            message,
                            display_socket: Some(display_socket),
                        })
                    }
                    DaemonResponse::Ok => Ok(InstanceActionOutcome {
                        instance_id,
                        message: "Örnek komutu başarıyla uygulandı.".into(),
                        display_socket: None,
                    }),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::InstanceActionFinished(res)),
        )
    }

    fn quick_controls_drawer(&self) -> Element<'_, Message> {
        widget::settings::section()
            .title("Ekran & Girdi")
            .add(
                widget::settings::item::builder("FPS & Aktarım HUD").control(
                    widget::toggler(self.state.viewport.show_fps_hud)
                        .on_toggle(|_| Message::ToggleFpsHud),
                ),
            )
            .add(
                widget::settings::item::builder("Keymapper Katmanı").control(
                    widget::toggler(self.state.viewport.show_keymap_overlay)
                        .on_toggle(|_| Message::ToggleKeymapOverlay),
                ),
            )
            .add(widget::settings::item::builder("Sesi Kapat").control(
                widget::toggler(self.state.viewport.muted).on_toggle(|_| Message::ToggleMute),
            ))
            .into()
    }

    fn create_instance_drawer(&self) -> Element<'_, Message> {
        let sp = cosmic::theme::spacing();
        let mut profiles_col =
            widget::column::with_capacity(self.state.device_profiles.len()).spacing(sp.space_xxs);

        for (idx, p) in self.state.device_profiles.iter().enumerate() {
            let label = format!(
                "{} ({}x{} @ {}Hz)",
                p.display_name,
                p.default_display.width,
                p.default_display.height,
                p.default_display.refresh_rate_hz
            );
            let btn = if idx == self.state.create_draft.profile_index {
                widget::button::suggested(label)
            } else {
                widget::button::standard(label)
            }
            .on_press(Message::DraftProfileSelected(idx));
            profiles_col = profiles_col.push(btn);
        }

        let mut images_col =
            widget::column::with_capacity(self.state.installed_images.len().max(1))
                .spacing(sp.space_xxs);
        if self.state.installed_images.is_empty() {
            images_col = images_col.push(widget::text::caption(format!(
                "Varsayılan: {} (Kütüphane sekmesinden indirilir)",
                self.state.create_draft.image_id
            )));
        } else {
            for img in &self.state.installed_images {
                let selected = img.id == self.state.create_draft.image_id;
                let label = format!("{} (Android {})", img.name, img.android_version);
                let btn = if selected {
                    widget::button::suggested(label)
                } else {
                    widget::button::standard(label)
                }
                .on_press(Message::DraftImageSelected(img.id.clone()));
                images_col = images_col.push(btn);
            }
        }

        widget::column::with_capacity(7)
            .push(widget::text::caption("Örnek Adı"))
            .push(
                widget::text_input("Örn: Main Gaming", &self.state.create_draft.name)
                    .on_input(Message::DraftNameChanged),
            )
            .push(widget::text::caption("Cihaz Profili (Play Store & Ekran)"))
            .push(profiles_col)
            .push(widget::text::caption("Taban Android İmajı"))
            .push(images_col)
            .push(
                widget::button::suggested("Örneği Kaydet").on_press(Message::CreateInstanceSubmit),
            )
            .spacing(sp.space_s)
            .into()
    }
}
