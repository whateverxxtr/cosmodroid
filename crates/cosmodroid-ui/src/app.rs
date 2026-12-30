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
    HypervisorKind, InstanceConfig,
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
    DaemonResponse, HostMediaDevicesInfo, InstalledAppInfo, InstanceSummary, InstanceTelemetry,
    OverlaySummary, ResourceBudgetInfo, SnapshotSummary, StoreDetailsInfo, StoreSearchSummary,
    SyncStatusInfo,
};
use tracing::warn;
use uuid::Uuid;

use crate::display_bridge::TransportMode;
use crate::state::{
    AppSection, CompatFilter, ContextPage, CreateInstanceDraft, DaemonConnectionState,
    ImageDownloadProgressUi, InstallProgressUi, KeymapperUiState, MultiInstanceUiState,
    PlayAuthUiState, StoreCategory, StoreSourceFilter, StoreTab, UiState, UpdaterUiState,
    ViewportState,
};
use crate::viewport_widget::ViewportInputEvent;
use crate::views;
use crate::vnc_client::{VncInputCommand, VncStreamEvent};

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
    JumpToStore,
    JumpToLibrary,
    LibraryQueryChanged(String),
    SubmitLibraryQuickLaunch,
    FocusLibrarySearch,
    RevealEngineViewport,
    WarmDefaultEngine,
    OpenInstanceViewport(Uuid),
    SelectTargetInstance(Uuid),
    VncEvent(VncStreamEvent),
    ViewportInput(ViewportInputEvent),
    SwitchToAppTab(String),
    CloseAppTab(String),
    AppTabStopped(Result<String, String>),
    ToggleViewportToolbar,
    FitGuestDisplay,
    GuestDisplayResized(Result<String, String>),
    GuestTextSent(Result<(), String>),
    PasteHostClipboard,
    WindowResized(u32, u32),
    WindowFocusChanged(bool),
    WindowCloseRequested,
    FileHoveredOverWindow(bool),
    FilesDroppedOnWindow(Vec<PathBuf>),
    GuestFilePushed(Result<String, String>),
    OpenRawAndroidDesktop,
    GuestAudioMuteResult(Result<(), String>),
    HibernateActiveEngine,
    HibernateFinished(Result<String, String>),
    ClearHibernateState(Uuid),
    RefreshHostMediaDevices,
    HostMediaDevicesLoaded(Result<HostMediaDevicesInfo, String>),
    ToggleActiveAudio(bool),
    ToggleActiveMicrophone(bool),
    SelectActiveWebcam(Option<String>),
    MediaDevicesUpdated(Result<String, String>),
    OpenNotificationApp(String),
    ClearNotifications,
    RunDoctor,
    DoctorCompleted(Box<HostReport>),
    RefreshDaemon,
    RestartDaemon,
    DaemonRestarted(Result<String, String>),
    DaemonPolled(Result<DaemonSnapshot, String>),
    DaemonEventReceived(DaemonEvent),
    DownloadDefaultImage,
    ImageDownloadProgress(ImageDownloadProgressUi),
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
    SetStoreTab(StoreTab),
    SetStoreCategory(StoreCategory),
    SelectHeroApp(String),
    StoreQueryChanged(String),
    SubmitStoreSearch,
    ClearStoreSearch,
    SetSourceFilter(StoreSourceFilter),
    SetCompatFilter(CompatFilter),
    StoreSearchFinished(Result<Vec<StoreSearchSummary>, String>),
    StoreIconsFetched(Vec<(String, PathBuf)>),
    RefreshGuestApps,
    GuestAppsLoaded(Result<Vec<InstalledAppInfo>, String>),
    LaunchGuestApp(String),
    GuestAppLaunched {
        package_name: String,
        result: Result<String, String>,
    },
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
    PlayEmailDraftChanged(String),
    PlayTokenDraftChanged(String),
    PlayGsfIdDraftChanged(String),
    AuthenticatePlayAnonymous,
    SubmitPersonalPlaySession,
    LogoutPlay,
    PlayAuthUpdated(Result<PlayAuthUiState, String>),
    SetAutoDownloadImage(bool),
    SetCreateDesktopShortcuts(bool),
    SetEcoMode(bool),
    SetAutoStartEngineOnLaunch(bool),
    SetShowRawBootScreen(bool),
    SetHideAndroidDesktop(bool),
    SetEnableInstantResume(bool),
    SetBackgroundEcoSleepOnClose(bool),
    SetForwardAndroidNotifications(bool),
    SetEnableSystemTray(bool),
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
    ToggleKeymapHudEdit,
    SetKeymapHudOpacity(u8),
    QuickAddHudBinding(usize),
    ToggleKeymapRuntime(bool),
    ToggleMobaRightClickMove(bool),
    ApplyGamePreset(String),
    ToggleMacroRecording,
    ClearRecordedMacro,
    AddMacroWaitStep(u32),
    MacroHotkeyDraftChanged(String),
    MacroLabelDraftChanged(String),
    SetMacroLoopCount(u8),
    SaveRecordedMacro,
    PlayRecordedMacro,
    PlayMacroBinding(usize),
    MacroPlaybackFinished(Result<String, String>),
    CaptureScreenshot,
    SaveReplayClip,
    MediaCaptureFinished(Result<String, String>),
    SetTargetFps(u32),
    SetCasSharpness(u8),
    SetUseWgpuGpuViewport(bool),
    SetPreferDbusGpuDisplay(bool),
    SetShowFpsCrosshair(bool),
    SetEnableReplayBuffer(bool),
    SetReplayBufferSecs(u16),
    SetAutoApplyGameProfile(bool),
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
    PeriodicSelfUpdateCheck,
    SelfUpdateChecked {
        result: Result<Box<AppUpdateCheckInfo>, String>,
        silent: bool,
    },
    ApplySelfUpdate,
    SelfUpdateApplied(Result<AppUpdateAppliedInfo, String>),
    SelfUpdateDaemonRestarted(Result<String, String>),
    RelaunchApp,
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
    pub daemon_version: String,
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
    pub stopped: bool,
    pub silent: bool,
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
            .version(cosmodroid_core::APP_VERSION)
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

        if let Some(active_id) = app.state.viewport.active_instance_id {
            app.attach_vnc_if_available(active_id);
        }

        let featured_icon_jobs: Vec<(String, Option<String>, bool)> = app
            .state
            .store_featured
            .iter()
            .filter(|a| a.source == cosmodroid_store::StoreSource::FDroid || a.icon_url.is_some())
            .map(|a| {
                (
                    a.package_name.clone(),
                    a.icon_url.clone(),
                    a.source == cosmodroid_store::StoreSource::FDroid,
                )
            })
            .collect();

        let mut startup_tasks = vec![
            app.update_title(),
            app.spawn_daemon_poll(),
            app.spawn_refresh_host_media_devices(),
            app.spawn_fetch_store_icons(featured_icon_jobs),
        ];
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
        let mut items: Vec<Element<'_, Self::Message>> = Vec::with_capacity(6);
        if let Some(ver) = &self.state.updater.last_applied_version {
            items.push(
                widget::button::suggested(format!("Yeniden Başlat (v{ver})"))
                    .on_press(Message::RelaunchApp)
                    .into(),
            );
        } else if let Some(check) = &self.state.updater.latest_check
            && check.update_available
        {
            items.push(
                widget::button::suggested(if self.state.updater.applying {
                    "Güncelleniyor...".to_string()
                } else {
                    format!("Güncelleme: v{}", check.latest_version)
                })
                .on_press(Message::JumpToSettings)
                .into(),
            );
        }
        if let Some(old_ver) = self.state.stale_daemon_version() {
            items.push(
                widget::button::destructive(format!("Motor Eski: v{old_ver}"))
                    .on_press(Message::RestartDaemon)
                    .into(),
            );
        } else {
            let (badge, action) = match &self.state.daemon {
                DaemonConnectionState::Checking => ("Motor: Kontrol...", Message::RefreshDaemon),
                DaemonConnectionState::Offline(_) => ("Motor: Kapalı", Message::RestartDaemon),
                DaemonConnectionState::Connected { .. } => {
                    let rt = self.state.active_runtime_state();
                    if rt == "paused" {
                        let wake = self
                            .state
                            .viewport
                            .active_instance_id
                            .map_or(Message::WarmDefaultEngine, Message::ResumeInstance);
                        ("Motor: Eco-Uyku", wake)
                    } else if self.state.active_boot_completed() {
                        ("Motor: Hazır", Message::RefreshDaemon)
                    } else if rt == "starting" || rt == "running" {
                        ("Motor: Hazırlanıyor...", Message::RefreshDaemon)
                    } else if self.state.needs_first_launch_image() {
                        ("Kurulum Bekliyor", Message::JumpToLibrary)
                    } else if self.state.active_has_hibernate_state() {
                        ("Motor: 2 sn Hazır", Message::WarmDefaultEngine)
                    } else {
                        ("Motor: Beklemede", Message::WarmDefaultEngine)
                    }
                }
            };
            items.push(widget::button::standard(badge).on_press(action).into());
        }
        if self.state.active_runtime_state() == "running" && self.state.active_boot_completed() {
            items.push(
                widget::button::standard(if self.state.hibernating_engine {
                    "Uyutuluyor..."
                } else {
                    "Uyku"
                })
                .on_press(Message::HibernateActiveEngine)
                .into(),
            );
        }
        let notif_count = self.state.notifications.len();
        let notif_btn = if notif_count > 0 {
            widget::button::suggested(format!("Bildirim ({notif_count})"))
        } else {
            widget::button::standard("Bildirimler")
        };
        items.push(
            notif_btn
                .on_press(Message::ToggleContextPage(ContextPage::Notifications))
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
        self.flush_pending_playtime();
        self.nav.activate(id);
        let active = self.nav.data::<AppSection>(id).copied();
        if active == Some(AppSection::Instances)
            && let Some(inst_id) = self.state.viewport.active_instance_id
        {
            self.attach_vnc_if_available(inst_id);
        }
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
            ContextPage::StoreAccount => widget::context_drawer(
                self.store_account_drawer(),
                Message::ToggleContextPage(ContextPage::StoreAccount),
            )
            .title("Mağaza Hesabı & Giriş"),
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
            ContextPage::Notifications => widget::context_drawer(
                self.notifications_drawer(),
                Message::ToggleContextPage(ContextPage::Notifications),
            )
            .title("Android Bildirimleri"),
        }
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let active = self
            .nav
            .active_data::<AppSection>()
            .copied()
            .unwrap_or(AppSection::Library);

        let tab_bar = views::app_tabs::view(&self.state, active);
        let page = match active {
            AppSection::Library => views::library::view(&self.state),
            AppSection::Store => views::store::view(&self.state),
            AppSection::Instances => views::instances::view(&self.state),
            AppSection::Settings => views::settings::view(&self.state),
        };

        let mut root = widget::column::with_capacity(3)
            .push(tab_bar)
            .push(page)
            .height(Length::Fill);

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

            root = root.push(bar);
        }

        root.into()
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let window_and_hotkey_events = cosmic::iced::event::listen_with(|event, status, _id| {
            match event {
                cosmic::iced::Event::Window(
                    cosmic::iced::window::Event::Opened { size, .. }
                    | cosmic::iced::window::Event::Resized(size),
                ) => {
                    let (w, h) = window_size_to_u32(size);
                    if w > 0 && h > 0 {
                        return Some(Message::WindowResized(w, h));
                    }
                    return None;
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::FileHovered(_)) => {
                    return Some(Message::FileHoveredOverWindow(true));
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::FilesHoveredLeft) => {
                    return Some(Message::FileHoveredOverWindow(false));
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::FileDropped(paths))
                    if !paths.is_empty() =>
                {
                    return Some(Message::FilesDroppedOnWindow(paths));
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Focused) => {
                    return Some(Message::WindowFocusChanged(true));
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Unfocused) => {
                    return Some(Message::WindowFocusChanged(false));
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::CloseRequested) => {
                    return Some(Message::WindowCloseRequested);
                }
                _ => {}
            }
            if status == cosmic::iced::event::Status::Captured {
                return None;
            }
            if let cosmic::iced::Event::Keyboard(cosmic::iced::keyboard::Event::KeyPressed {
                ref key,
                modifiers,
                ..
            }) = event
            {
                if modifiers.control()
                    && matches!(key, cosmic::iced::keyboard::Key::Character(ch) if ch.eq_ignore_ascii_case("k"))
                {
                    return Some(Message::FocusLibrarySearch);
                }
                if !modifiers.control() && !modifiers.alt() && !modifiers.logo() {
                    match key {
                        cosmic::iced::keyboard::Key::Named(
                            cosmic::iced::keyboard::key::Named::F1,
                        ) => return Some(Message::ToggleFpsPointerLock),
                        cosmic::iced::keyboard::Key::Named(
                            cosmic::iced::keyboard::key::Named::F2,
                        ) => return Some(Message::ToggleKeymapHudEdit),
                        cosmic::iced::keyboard::Key::Named(
                            cosmic::iced::keyboard::key::Named::F9,
                        ) => return Some(Message::CaptureScreenshot),
                        cosmic::iced::keyboard::Key::Named(
                            cosmic::iced::keyboard::key::Named::F10,
                        ) => return Some(Message::SaveReplayClip),
                        _ => {}
                    }
                }
            }
            None
        });
        Subscription::batch([
            cosmic::iced::time::every(Duration::from_secs(5)).map(|_| Message::RefreshDaemon),
            cosmic::iced::time::every(Duration::from_secs(300))
                .map(|_| Message::PeriodicSelfUpdateCheck),
            window_and_hotkey_events,
            self.daemon_events_subscription(),
            self.vnc_display_subscription(),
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
            Message::RestartDaemon => self.spawn_restart_daemon(),
            Message::DaemonPolled(res) => self.on_daemon_polled(res),
            Message::WarmDefaultEngine => self.on_warm_default_engine(),
            Message::FocusLibrarySearch => {
                self.activate_section(AppSection::Library);
                widget::text_input::focus(views::library::library_search_id())
            }
            Message::SubmitLibraryQuickLaunch => {
                if let Some(pkg) = self
                    .state
                    .filtered_installed_apps()
                    .first()
                    .map(|a| a.package_name.clone())
                {
                    return self.spawn_launch_guest_app(pkg);
                }
                Task::none()
            }
            Message::DaemonRestarted(res) => {
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Daemon yeniden başlatılamadı: {err}"),
                });
                self.spawn_daemon_poll()
            }
            Message::DownloadDefaultImage => self.spawn_direct_image_download(),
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
            Message::StartInstance(id) => {
                self.state.viewport.boot_completed = false;
                self.state.viewport.boot_started_at = Some(std::time::Instant::now());
                self.spawn_instance_rpc(
                    id,
                    DaemonRequest::StartInstance {
                        instance_id: id.to_string(),
                    },
                    false,
                )
            }
            Message::StopInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::StopInstance {
                    instance_id: id.to_string(),
                },
                false,
            ),
            Message::PauseInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::PauseInstance {
                    instance_id: id.to_string(),
                },
                false,
            ),
            Message::ResumeInstance(id) => self.spawn_instance_rpc(
                id,
                DaemonRequest::ResumeInstance {
                    instance_id: id.to_string(),
                },
                false,
            ),
            Message::AndroidNavBack => {
                self.spawn_nav_keyevent(cosmodroid_proto::keycodes::KEYCODE_BACK)
            }
            Message::AndroidNavHome => {
                self.spawn_nav_keyevent(cosmodroid_proto::keycodes::KEYCODE_HOME)
            }
            Message::InstanceActionFinished(Ok(outcome)) => self.on_instance_action_ok(outcome),
            Message::SaveKeymapProfile => self.spawn_save_keymap_profile(),
            Message::DeleteKeymapProfile(pkg) => self.spawn_delete_keymap_profile(pkg),
            other => self.handle_store_or_secondary_message(other),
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

        let target_fps = global_config.target_fps.clamp(30, 144);
        let enable_replay_buffer = global_config.enable_replay_buffer;
        let replay_buffer_secs = global_config.replay_buffer_secs;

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
                target_fps_atomic: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(
                    target_fps,
                )),
                replay_buffer: std::sync::Arc::new(std::sync::Mutex::new(
                    crate::media_capture::ReplayClipBuffer::new(
                        enable_replay_buffer,
                        replay_buffer_secs,
                    ),
                )),
                ..ViewportState::default()
            },
            open_app_tabs: Vec::new(),
            dragging_file_over: false,
            host_media: crate::stage3_tasks::initial_host_media_info(),
            notifications: Vec::new(),
            next_notification_id: 1,
            hibernating_engine: false,
            library_query: String::new(),
            auto_warm_attempted: false,
            guest_apps_synced_for_boot: false,
            store_tab: StoreTab::Discover,
            store_category: StoreCategory::All,
            store_hero_package: None,
            store_query: String::new(),
            store_searching: false,
            store_installing_pkg: None,
            install_progress: None,
            store_source_filter: StoreSourceFilter::All,
            store_compat_filter: CompatFilter::All,
            store_live_results: None,
            store_featured: UiState::placeholder_store_catalog(),
            store_icon_paths: HashMap::new(),
            installed_guest_apps: Vec::new(),
            loading_guest_apps: false,
            selected_app_details: None,
            loading_app_details: false,
            local_apk_path_input: String::new(),
            available_updates: Vec::new(),
            checking_updates: false,
            play_auth: PlayAuthUiState::default(),
            dispenser_url_draft,
            play_email_draft: String::new(),
            play_token_draft: String::new(),
            play_gsf_id_draft: String::new(),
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

    fn handle_store_or_secondary_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::SubmitStoreSearch => self.spawn_store_search(),
            Message::StoreSearchFinished(res) => self.on_store_search_finished(res),
            Message::SetStoreTab(tab) => {
                self.state.store_tab = tab;
                if tab == StoreTab::Installed {
                    return self.spawn_refresh_guest_apps();
                }
                Task::none()
            }
            Message::RefreshGuestApps => self.spawn_refresh_guest_apps(),
            Message::LaunchGuestApp(pkg) => self.spawn_launch_guest_app(pkg),
            Message::OpenAppDetails {
                package_name,
                source,
            } => self.spawn_store_details(package_name, source),
            Message::RequestInstallApp {
                package_name,
                source,
            } => self.spawn_store_install(package_name, source),
            Message::AppInstallFinished {
                package_name,
                result,
            } => {
                let ok = result.is_ok();
                self.on_app_install_finished(&package_name, result);
                if ok {
                    return self.spawn_refresh_guest_apps();
                }
                Task::none()
            }
            Message::SubmitLocalApkInstall => self.spawn_local_apk_install(),
            Message::CheckUpdates => self.spawn_check_updates(),
            Message::RequestUninstallApp(pkg) => self.spawn_uninstall_app(pkg),
            Message::AuthenticatePlayAnonymous => self.spawn_play_auth_anonymous(),
            Message::SubmitPersonalPlaySession => self.spawn_set_personal_play_session(),
            Message::LogoutPlay => self.spawn_play_logout(),
            other => self.handle_secondary_message(other),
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
            | Message::PeriodicSelfUpdateCheck
            | Message::SelfUpdateChecked { .. }
            | Message::ApplySelfUpdate
            | Message::SelfUpdateApplied(_)
            | Message::SelfUpdateDaemonRestarted(_)
            | Message::RelaunchApp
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
            msg @ (Message::ViewportInput(_)
            | Message::SwitchToAppTab(_)
            | Message::CloseAppTab(_)
            | Message::AppTabStopped(_)
            | Message::ToggleViewportToolbar
            | Message::ToggleOrientation
            | Message::FitGuestDisplay
            | Message::GuestDisplayResized(_)
            | Message::GuestTextSent(_)
            | Message::PasteHostClipboard
            | Message::WindowResized(_, _)
            | Message::FileHoveredOverWindow(_)
            | Message::FilesDroppedOnWindow(_)
            | Message::GuestFilePushed(_)
            | Message::OpenRawAndroidDesktop) => self.handle_viewport_stage2_message(msg),
            Message::DaemonEventReceived(evt) => self.on_daemon_event(evt),
            other => self.handle_stage3_or_stage4_message(other),
        }
    }

    fn handle_stage3_or_stage4_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            msg @ (Message::ToggleMute
            | Message::GuestAudioMuteResult(_)
            | Message::HibernateActiveEngine
            | Message::HibernateFinished(_)
            | Message::ClearHibernateState(_)
            | Message::RefreshHostMediaDevices
            | Message::HostMediaDevicesLoaded(_)
            | Message::ToggleActiveAudio(_)
            | Message::ToggleActiveMicrophone(_)
            | Message::SelectActiveWebcam(_)
            | Message::MediaDevicesUpdated(_)
            | Message::OpenNotificationApp(_)
            | Message::ClearNotifications
            | Message::WindowFocusChanged(_)
            | Message::WindowCloseRequested) => self.handle_stage3_message(msg),
            msg @ (Message::ToggleKeymapHudEdit
            | Message::SetKeymapHudOpacity(_)
            | Message::QuickAddHudBinding(_)
            | Message::ToggleKeymapRuntime(_)
            | Message::ToggleMobaRightClickMove(_)
            | Message::ApplyGamePreset(_)
            | Message::ToggleMacroRecording
            | Message::ClearRecordedMacro
            | Message::AddMacroWaitStep(_)
            | Message::MacroHotkeyDraftChanged(_)
            | Message::MacroLabelDraftChanged(_)
            | Message::SetMacroLoopCount(_)
            | Message::SaveRecordedMacro
            | Message::PlayRecordedMacro
            | Message::PlayMacroBinding(_)
            | Message::MacroPlaybackFinished(_)
            | Message::CaptureScreenshot
            | Message::SaveReplayClip
            | Message::MediaCaptureFinished(_)
            | Message::SetTargetFps(_)
            | Message::SetCasSharpness(_)
            | Message::SetUseWgpuGpuViewport(_)
            | Message::SetPreferDbusGpuDisplay(_)
            | Message::SetShowFpsCrosshair(_)
            | Message::SetEnableReplayBuffer(_)
            | Message::SetReplayBufferSecs(_)
            | Message::SetAutoApplyGameProfile(_)) => self.handle_stage4_message(msg),
            other => {
                self.handle_sync_message(other);
                Task::none()
            }
        }
    }

    fn handle_sync_message(&mut self, message: Message) {
        match message {
            Message::ToggleContextPage(page) => self.on_toggle_context_page(page),
            Message::JumpToSettings => {
                self.flush_pending_playtime();
                self.activate_section(AppSection::Settings);
            }
            Message::JumpToStore => {
                self.flush_pending_playtime();
                self.activate_section(AppSection::Store);
            }
            Message::JumpToLibrary => {
                self.flush_pending_playtime();
                self.activate_section(AppSection::Library);
            }
            Message::LibraryQueryChanged(q) => self.state.library_query = q,
            Message::RevealEngineViewport => {
                self.state.viewport.reveal_raw_viewport = true;
                self.activate_section(AppSection::Instances);
                if let Some(id) = self.state.viewport.active_instance_id {
                    self.attach_vnc_if_available(id);
                }
            }
            Message::OpenInstanceViewport(id) => {
                self.state.viewport.active_instance_id = Some(id);
                self.state.viewport.reveal_raw_viewport = true;
                self.activate_section(AppSection::Instances);
                self.attach_vnc_if_available(id);
            }
            Message::SelectTargetInstance(id) => {
                self.state.viewport.active_instance_id = Some(id);
                self.attach_vnc_if_available(id);
            }
            Message::VncEvent(evt) => self.on_vnc_event(evt),
            Message::DoctorCompleted(report) => {
                self.state.host_report = *report;
                self.state.last_toast = Some("Sistem donanım taraması güncellendi.".into());
            }
            Message::ImageDownloadProgress(prog) => self.state.download_progress = Some(prog),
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
                self.state.viewport.pending_launch_package = None;
                self.state.last_toast = Some(err.clone());
                self.state.viewport.status_banner = err;
            }
            Message::DraftNameChanged(name) => self.state.create_draft.name = name,
            Message::DraftProfileSelected(idx) => self.state.create_draft.profile_index = idx,
            Message::DraftImageSelected(image_id) => self.state.create_draft.image_id = image_id,
            Message::CreateInstanceSubmit => self.submit_new_instance(),
            Message::SetAutoDownloadImage(_)
            | Message::SetCreateDesktopShortcuts(_)
            | Message::SetEcoMode(_)
            | Message::SetAutoStartEngineOnLaunch(_)
            | Message::SetShowRawBootScreen(_)
            | Message::SetHideAndroidDesktop(_)
            | Message::SetEnableInstantResume(_)
            | Message::SetBackgroundEcoSleepOnClose(_)
            | Message::SetForwardAndroidNotifications(_)
            | Message::SetEnableSystemTray(_) => self.handle_preference_toggle(&message),
            Message::ToggleFpsHud => {
                self.state.viewport.show_fps_hud = !self.state.viewport.show_fps_hud;
            }
            Message::ToggleKeymapOverlay => {
                self.state.viewport.show_keymap_overlay = !self.state.viewport.show_keymap_overlay;
            }
            Message::DismissToast => self.state.last_toast = None,
            Message::OpenUrl(url) => self.state.last_toast = Some(format!("Bağlantı: {url}")),
            other => self.handle_store_sync_message(other),
        }
    }

    fn handle_preference_toggle(&mut self, message: &Message) {
        match *message {
            Message::SetAutoDownloadImage(v) => {
                self.state.global_config.auto_download_image_on_first_launch = v;
            }
            Message::SetCreateDesktopShortcuts(v) => {
                self.state.global_config.create_desktop_shortcuts_on_install = v;
            }
            Message::SetEcoMode(v) => {
                self.state.global_config.enable_eco_mode_when_unfocused = v;
            }
            Message::SetAutoStartEngineOnLaunch(v) => {
                self.state.global_config.auto_start_engine_on_launch = v;
            }
            Message::SetShowRawBootScreen(v) => {
                self.state.global_config.show_raw_boot_screen = v;
            }
            Message::SetHideAndroidDesktop(v) => {
                self.state.global_config.hide_android_desktop = v;
            }
            Message::SetEnableInstantResume(v) => {
                self.state.global_config.enable_instant_resume = v;
            }
            Message::SetBackgroundEcoSleepOnClose(v) => {
                self.state.global_config.background_eco_sleep_on_close = v;
            }
            Message::SetForwardAndroidNotifications(v) => {
                self.state.global_config.forward_android_notifications = v;
            }
            Message::SetEnableSystemTray(v) => {
                self.state.global_config.enable_system_tray = v;
                self.state.last_toast = Some(
                    "Sistem tepsisi ayarı kaydedildi (değişikliğin uygulanması için motoru yenileyin)."
                        .into(),
                );
            }
            _ => return,
        }
        self.persist_global_config();
    }

    fn handle_store_sync_message(&mut self, message: Message) {
        match message {
            Message::SetStoreCategory(cat) => self.state.store_category = cat,
            Message::SelectHeroApp(pkg) => self.state.store_hero_package = Some(pkg),
            Message::StoreQueryChanged(q) => self.state.store_query = q,
            Message::ClearStoreSearch => {
                self.state.store_query.clear();
                self.state.store_live_results = None;
                self.state.store_searching = false;
            }
            Message::SetSourceFilter(f) => self.state.store_source_filter = f,
            Message::SetCompatFilter(f) => self.state.store_compat_filter = f,
            Message::StoreIconsFetched(pairs) => {
                for (pkg, path) in pairs {
                    self.state.store_icon_paths.insert(pkg, path);
                }
            }
            Message::GuestAppsLoaded(res) => self.on_guest_apps_loaded(res),
            Message::GuestAppLaunched {
                package_name,
                result,
            } => match result {
                Ok(msg) => self.state.last_toast = Some(msg),
                Err(err) => {
                    self.state.last_toast = Some(format!("'{package_name}' açılamadı: {err}"));
                }
            },
            Message::AppDetailsLoaded(res) => self.on_app_details_loaded(res),
            Message::LocalApkInputChanged(p) => self.state.local_apk_path_input = p,
            Message::UpdatesLoaded(res) => self.on_updates_loaded(res),
            Message::DispenserUrlChanged(u) => self.state.dispenser_url_draft = u,
            Message::PlayEmailDraftChanged(v) => self.state.play_email_draft = v,
            Message::PlayTokenDraftChanged(v) => self.state.play_token_draft = v,
            Message::PlayGsfIdDraftChanged(v) => self.state.play_gsf_id_draft = v,
            Message::PlayAuthUpdated(res) => self.on_play_auth_updated(res),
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

    fn on_instance_action_ok(
        &mut self,
        outcome: InstanceActionOutcome,
    ) -> Task<cosmic::Action<Message>> {
        if !outcome.silent {
            self.state.last_toast = Some(outcome.message.clone());
        }
        self.state.viewport.status_banner = outcome.message;
        if outcome.stopped {
            if self.state.viewport.active_instance_id == Some(outcome.instance_id) {
                self.flush_pending_playtime();
                self.detach_vnc();
                self.state.viewport.display_socket = None;
                self.state.viewport.boot_completed = false;
                self.state.viewport.boot_started_at = None;
                self.state.viewport.reveal_raw_viewport = false;
                self.state.viewport.pending_launch_package = None;
                self.state.viewport.active_app_package = None;
                self.state.viewport.active_app_label = None;
                self.state.viewport.last_app_launched_at = None;
                self.state.viewport.last_guest_resize_sent = None;
                self.state.open_app_tabs.clear();
                self.state.guest_apps_synced_for_boot = false;
            }
        } else if let Some(sock) = outcome.display_socket {
            self.state.viewport.active_instance_id = Some(outcome.instance_id);
            self.state.viewport.display_socket = Some(sock.clone());
            self.state.viewport.boot_completed = false;
            self.state
                .viewport
                .boot_started_at
                .get_or_insert_with(std::time::Instant::now);
            self.state.guest_apps_synced_for_boot = false;
            let fallback_vnc = self
                .paths
                .runtime_dir
                .join(format!("vnc-{}.sock", outcome.instance_id));
            if let Some(dbus_path) = sock
                .strip_prefix("dbus+unix://")
                .or_else(|| sock.strip_prefix("unix:path="))
            {
                self.state.viewport.dbus_socket_path = Some(PathBuf::from(dbus_path));
                self.state.viewport.vnc_socket_path = Some(fallback_vnc);
                self.state.viewport.transport = TransportMode::DmaBufZeroCopy;
                if !outcome.silent {
                    self.activate_section(AppSection::Instances);
                }
            } else if let Some(vnc_path) = sock.strip_prefix("vnc+unix://") {
                self.state.viewport.dbus_socket_path = None;
                self.state.viewport.vnc_socket_path = Some(PathBuf::from(vnc_path));
                self.state.viewport.transport = TransportMode::EmbeddedVnc;
                if !outcome.silent {
                    self.activate_section(AppSection::Instances);
                }
            } else {
                self.detach_vnc();
                self.state.viewport.transport = TransportMode::DmaBufZeroCopy;
            }
        }
        self.spawn_daemon_poll()
    }

    fn on_vnc_event(&mut self, evt: VncStreamEvent) {
        match evt {
            VncStreamEvent::Connected {
                width,
                height,
                input_tx,
                transport,
            } => {
                self.state.viewport.vnc_connected = true;
                self.state.viewport.vnc_resolution = Some((width, height));
                self.state.viewport.vnc_input_tx = Some(input_tx);
                self.state.viewport.transport = transport;
                self.state.viewport.status_banner = format!(
                    "Gömülü Android ekranı bağlı ({width}x{height} • {}).",
                    transport.label()
                );
            }
            VncStreamEvent::Frame {
                seq,
                width,
                height,
                pixels,
                handle,
                fps,
                frame_time_ms,
                transport,
            } => {
                self.state.viewport.vnc_connected = true;
                self.state.viewport.vnc_resolution = Some((width, height));
                self.state.viewport.vnc_frame = Some((width, height, handle));
                self.state.viewport.gpu_frame = Some(crate::cas_shader::GpuFrameData {
                    seq,
                    width,
                    height,
                    pixels,
                });
                self.state.viewport.fps = fps;
                self.state.viewport.frame_time_ms = frame_time_ms;
                self.state.viewport.transport = transport;
            }
            VncStreamEvent::Disconnected(reason) => {
                self.state.viewport.vnc_connected = false;
                self.state.viewport.vnc_input_tx = None;
                self.state.viewport.vnc_frame = None;
                self.state.viewport.gpu_frame = None;
                self.state.viewport.fps = 0.0;
                self.state.viewport.frame_time_ms = 0.0;
                self.state.viewport.transport = TransportMode::Disconnected;
                self.state.viewport.status_banner = reason;
            }
        }
    }

    pub(crate) fn attach_vnc_if_available(&mut self, instance_id: Uuid) {
        let dbus_candidate = self
            .paths
            .runtime_dir
            .join(format!("display-{instance_id}.sock"));
        let vnc_candidate = self
            .paths
            .runtime_dir
            .join(format!("vnc-{instance_id}.sock"));
        if dbus_candidate.exists() {
            if self.state.viewport.dbus_socket_path.as_ref() != Some(&dbus_candidate) {
                self.state.viewport.vnc_frame = None;
                self.state.viewport.gpu_frame = None;
                self.state.viewport.vnc_input_tx = None;
                self.state.viewport.vnc_connected = false;
                self.state.viewport.display_socket =
                    Some(format!("dbus+unix://{}", dbus_candidate.display()));
                self.state.viewport.dbus_socket_path = Some(dbus_candidate);
                self.state.viewport.vnc_socket_path = Some(vnc_candidate);
                self.state.viewport.transport = TransportMode::DmaBufZeroCopy;
            }
        } else if vnc_candidate.exists() {
            if self.state.viewport.vnc_socket_path.as_ref() != Some(&vnc_candidate)
                || self.state.viewport.dbus_socket_path.is_some()
            {
                self.state.viewport.vnc_frame = None;
                self.state.viewport.gpu_frame = None;
                self.state.viewport.vnc_input_tx = None;
                self.state.viewport.vnc_connected = false;
                self.state.viewport.display_socket =
                    Some(format!("vnc+unix://{}", vnc_candidate.display()));
                self.state.viewport.dbus_socket_path = None;
                self.state.viewport.vnc_socket_path = Some(vnc_candidate);
                self.state.viewport.transport = TransportMode::EmbeddedVnc;
            }
        } else if self.state.viewport.vnc_socket_path.as_ref() != Some(&vnc_candidate)
            && self.state.viewport.dbus_socket_path.as_ref() != Some(&dbus_candidate)
        {
            self.detach_vnc();
        }
    }

    fn detach_vnc(&mut self) {
        self.state.viewport.dbus_socket_path = None;
        self.state.viewport.vnc_socket_path = None;
        self.state.viewport.vnc_connected = false;
        self.state.viewport.vnc_resolution = None;
        self.state.viewport.vnc_frame = None;
        self.state.viewport.gpu_frame = None;
        self.state.viewport.vnc_input_tx = None;
        self.state.viewport.fps = 0.0;
        self.state.viewport.frame_time_ms = 0.0;
        self.state.viewport.transport = TransportMode::Disconnected;
        if let Ok(mut buf) = self.state.viewport.replay_buffer.lock() {
            buf.clear();
        }
    }

    fn on_guest_apps_loaded(&mut self, res: Result<Vec<InstalledAppInfo>, String>) {
        self.state.loading_guest_apps = false;
        match res {
            Ok(apps) => {
                self.state.installed_guest_apps = apps;
            }
            Err(err) => {
                if self.state.store_tab == StoreTab::Installed {
                    self.state.last_toast = Some(format!("Yüklü uygulamalar alınamadı: {err}"));
                }
            }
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

    fn on_daemon_polled(
        &mut self,
        res: Result<DaemonSnapshot, String>,
    ) -> Task<cosmic::Action<Message>> {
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
                    daemon_version: snap.daemon_version,
                    uptime_secs: snap.uptime_secs,
                    running_instances: snap.running_instances,
                    installed_images: snap.installed_images,
                };
                self.state.live_summaries = snap.summaries;
                if let Some(auth) = snap.play_auth {
                    self.state.play_auth = auth;
                }

                let mut follow_ups: Vec<Task<cosmic::Action<Message>>> = Vec::new();
                if let Some(active_id) = self.state.viewport.active_instance_id {
                    let st = self.state.runtime_state_for(active_id).to_string();
                    let ready = self.state.active_boot_completed();
                    self.state.viewport.boot_completed = ready;
                    if st == "running" || st == "starting" || st == "paused" {
                        self.state
                            .viewport
                            .boot_started_at
                            .get_or_insert_with(std::time::Instant::now);
                        self.attach_vnc_if_available(active_id);
                    } else if st == "stopped" {
                        self.state.viewport.boot_completed = false;
                        self.state.viewport.boot_started_at = None;
                        self.state.guest_apps_synced_for_boot = false;
                        if self.state.viewport.vnc_socket_path.is_some() {
                            self.detach_vnc();
                        }
                    }

                    if ready {
                        if !self.state.guest_apps_synced_for_boot && !self.state.loading_guest_apps
                        {
                            self.state.guest_apps_synced_for_boot = true;
                            follow_ups.push(self.spawn_refresh_guest_apps());
                        }
                        if let Some(pkg) = self.state.viewport.pending_launch_package.take() {
                            follow_ups.push(self.spawn_launch_guest_app(pkg));
                        }
                        self.tick_active_app_playtime();
                        self.check_zero_desktop_return();
                    }
                }

                if !self.state.auto_warm_attempted
                    && self.state.global_config.auto_start_engine_on_launch
                    && !self.state.installed_images.is_empty()
                {
                    self.state.auto_warm_attempted = true;
                    if let Some(id) = self.ensure_default_engine_instance()
                        && self.state.runtime_state_for(id) == "stopped"
                    {
                        follow_ups.push(self.spawn_silent_engine_start(id));
                    }
                }

                if follow_ups.is_empty() {
                    Task::none()
                } else {
                    Task::batch(follow_ups)
                }
            }
            Err(err) => {
                self.state.daemon = DaemonConnectionState::Offline(err);
                Task::none()
            }
        }
    }

    fn on_daemon_event(&mut self, evt: DaemonEvent) -> Task<cosmic::Action<Message>> {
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
                self.on_foreground_package_changed(&package_name);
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
            DaemonEvent::AndroidNotification {
                package_name,
                title,
                body,
                ..
            } => {
                let preview = if body.is_empty() {
                    title.clone()
                } else {
                    format!("{title}: {body}")
                };
                self.state
                    .push_guest_notification(package_name, title, body);
                self.state.last_toast = Some(format!("Bildirim • {preview}"));
            }
            DaemonEvent::NotificationActionClicked { package_name, .. } => {
                return self.spawn_launch_guest_app(package_name);
            }
            DaemonEvent::InstanceStateChanged { .. } => {}
        }
        Task::none()
    }

    fn on_foreground_package_changed(&mut self, package_name: &str) {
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
            self.state.viewport.status_banner = format!("Ön plan uygulaması: {package_name}");
            self.maybe_auto_apply_game_profile(package_name);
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
                self.state.auto_warm_attempted = false;
                self.state.last_toast = Some(msg);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("İmaj indirilemedi: {err}"));
            }
        }
    }

    fn on_store_search_finished(
        &mut self,
        res: Result<Vec<StoreSearchSummary>, String>,
    ) -> Task<cosmic::Action<Message>> {
        self.state.store_searching = false;
        match res {
            Ok(items) => {
                let count = items.len();
                let mut details = Vec::with_capacity(count);
                let mut icon_jobs = Vec::new();
                for item in items {
                    if let Some(icon_path) = &item.cached_icon_path {
                        self.state
                            .store_icon_paths
                            .insert(item.package_name.clone(), PathBuf::from(icon_path));
                    } else if item.icon_url.is_some() || item.source == "f_droid" {
                        icon_jobs.push((
                            item.package_name.clone(),
                            item.icon_url.clone(),
                            item.source == "f_droid",
                        ));
                    }
                    details.push(UiState::store_summary_to_details(item));
                }
                self.state.store_tab = StoreTab::Discover;
                self.state.store_category = StoreCategory::All;
                self.state.store_live_results = Some(details);
                self.state.last_toast = Some(format!("{count} mağaza sonucu bulundu."));
                self.spawn_fetch_store_icons(icon_jobs)
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Mağaza araması başarısız: {err}"));
                Task::none()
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
                    self.state.play_token_draft.clear();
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
        // If embedded VNC is connected, send immediate Escape on Back so it responds even without ADB.
        if keycode == cosmodroid_proto::keycodes::KEYCODE_BACK
            && let Some(tx) = &self.state.viewport.vnc_input_tx
        {
            let _ = tx.send(VncInputCommand::Key {
                down: true,
                keysym: 0xFF1B,
            });
            let _ = tx.send(VncInputCommand::Key {
                down: false,
                keysym: 0xFF1B,
            });
            return Task::none();
        }
        self.spawn_instance_rpc(
            id,
            DaemonRequest::InjectKeyEvent {
                instance_id: id.to_string(),
                keycode,
            },
            false,
        )
    }

    pub(crate) fn ensure_default_engine_instance(&mut self) -> Option<Uuid> {
        if let Some(id) = self.state.viewport.active_instance_id
            && self.state.instances.iter().any(|i| i.id == id)
        {
            return Some(id);
        }
        if let Some(first) = self.state.instances.first() {
            let id = first.id;
            self.state.viewport.active_instance_id = Some(id);
            return Some(id);
        }
        let image_id = self.state.installed_images.first()?.id.clone();
        let repo = ConfigRepository::new(self.paths.clone());
        let cid = repo.allocate_next_vsock_cid().ok()?;
        let profile = DeviceProfile::rog_phone_9();
        let mut inst = InstanceConfig::new_default("CosmoDroid Motoru", image_id, cid);
        inst.display = profile.default_display;
        inst.device_profile = profile;
        if repo.save_instance(&inst).is_err() {
            return None;
        }
        let id = inst.id;
        self.state.instances = repo.list_instances().unwrap_or_default();
        self.state.viewport.active_instance_id = Some(id);
        Some(id)
    }

    fn on_warm_default_engine(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.ensure_default_engine_instance() else {
            self.state.last_toast =
                Some("Motoru hazırlamak için önce Android sistem imajını indirin.".into());
            return Task::none();
        };
        if self.state.runtime_state_for(id) != "stopped" {
            return self.spawn_daemon_poll();
        }
        self.spawn_silent_engine_start(id)
    }

    pub(crate) fn spawn_silent_engine_start(&mut self, id: Uuid) -> Task<cosmic::Action<Message>> {
        self.state.viewport.boot_completed = false;
        self.state.viewport.boot_started_at = Some(std::time::Instant::now());
        self.spawn_instance_rpc(
            id,
            DaemonRequest::StartInstance {
                instance_id: id.to_string(),
            },
            true,
        )
    }

    fn tick_active_app_playtime(&mut self) {
        let on_viewport = self.nav.active_data::<AppSection>() == Some(&AppSection::Instances);
        if !on_viewport {
            return;
        }
        let Some(pkg) = self.state.viewport.active_app_package.clone() else {
            return;
        };
        self.state.global_config.add_app_playtime(&pkg, 5);
        self.state.viewport.playtime_ticks_unsaved += 1;
        if self.state.viewport.playtime_ticks_unsaved >= 6 {
            self.state.viewport.playtime_ticks_unsaved = 0;
            self.persist_global_config();
        }
    }

    pub(crate) fn flush_pending_playtime(&mut self) {
        if self.state.viewport.playtime_ticks_unsaved > 0 {
            self.state.viewport.playtime_ticks_unsaved = 0;
            self.persist_global_config();
        }
    }

    pub(crate) fn is_on_instances_view(&self) -> bool {
        self.nav.active_data::<AppSection>() == Some(&AppSection::Instances)
    }

    fn check_zero_desktop_return(&mut self) {
        if !self.state.global_config.hide_android_desktop
            || self.state.viewport.reveal_raw_viewport
            || self.state.viewport.pending_launch_package.is_some()
            || !self.is_on_instances_view()
        {
            return;
        }
        if let Some(launched_at) = self.state.viewport.last_app_launched_at
            && launched_at.elapsed() < Duration::from_secs(6)
        {
            return;
        }
        let Some(fg) = self.state.active_foreground_package() else {
            return;
        };
        if cosmodroid_daemon::is_android_launcher_package(fg) {
            self.flush_pending_playtime();
            self.activate_section(AppSection::Library);
            self.state.last_toast =
                Some("Uygulama kapandı — Uygulamalarım ekranına dönüldü.".into());
        } else if let Some(tab) = self
            .state
            .open_app_tabs
            .iter()
            .find(|t| t.package_name == fg)
            .cloned()
        {
            self.state.viewport.active_app_package = Some(tab.package_name);
            self.state.viewport.active_app_label = Some(tab.label);
        }
    }

    pub(crate) fn update_title(&mut self) -> Task<cosmic::Action<Message>> {
        let section_title = self
            .nav
            .active_data::<AppSection>()
            .map_or("Uygulamalarım", |s| s.title());
        let title = format!("{APP_NAME} — {section_title}");
        if let Some(id) = self.core.main_window_id() {
            self.set_window_title(title, id)
        } else {
            Task::none()
        }
    }

    pub(crate) fn activate_section(&mut self, target: AppSection) {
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

    pub(crate) fn spawn_daemon_poll(&self) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                let daemon_version = client.daemon_version().to_string();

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
                    daemon_version,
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

    fn spawn_instance_rpc(
        &self,
        instance_id: Uuid,
        request: DaemonRequest,
        silent: bool,
    ) -> Task<cosmic::Action<Message>> {
        let is_stop = matches!(request, DaemonRequest::StopInstance { .. });
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client.call(request).await.map_err(|e| e.to_string())? {
                    DaemonResponse::InstanceDisplayReady { display_socket, .. } => {
                        let message = if display_socket == "native-window" {
                            "Android motoru başlatıldı — yerel pencere açılıyor.".into()
                        } else if display_socket.starts_with("vnc+unix://") {
                            "Android motoru arka planda hazırlanıyor...".into()
                        } else {
                            "Android motoru başlatıldı ve ekran soketi hazır.".into()
                        };
                        Ok(InstanceActionOutcome {
                            instance_id,
                            message,
                            display_socket: Some(display_socket),
                            stopped: false,
                            silent,
                        })
                    }
                    DaemonResponse::Ok => Ok(InstanceActionOutcome {
                        instance_id,
                        message: if is_stop {
                            "Android motoru durduruldu.".into()
                        } else {
                            "Motor komutu uygulandı.".into()
                        },
                        display_socket: None,
                        stopped: is_stop,
                        silent,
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

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn window_size_to_u32(size: cosmic::iced::Size) -> (u32, u32) {
    (
        size.width.max(0.0).round() as u32,
        size.height.max(0.0).round() as u32,
    )
}
