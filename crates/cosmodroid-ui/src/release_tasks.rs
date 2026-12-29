//! Phase 8 UI tasks: GitHub Releases self-updater, Onboarding Wizard,
//! user setup helper, redacted support bundle, portable backup, and host benchmarks.

use std::path::PathBuf;

use chrono::Utc;
use cosmic::prelude::*;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_doctor::run_diagnostics;
use cosmodroid_proto::{AppUpdateAppliedInfo, AppUpdateCheckInfo, DaemonRequest, DaemonResponse};
use cosmodroid_updater::{
    UpdateSource, apply_update, apply_user_setup, build_github_client, check_for_updates,
    detect_install_bin_dir, export_backup, export_support_bundle, format_benchmark_markdown,
    inspect_setup_status, is_flatpak_sandbox, parse_github_repo_slug, run_host_benchmark,
};

use crate::app::{CosmoDroidApp, Message};

impl CosmoDroidApp {
    pub(crate) fn handle_release_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::GithubRepoDraftChanged(v) => self.state.updater.github_repo_draft = v,
            Message::SaveGithubRepo => self.on_save_github_repo(),
            Message::SetCheckAppUpdatesOnStartup(enabled) => {
                self.state.global_config.check_app_updates_on_startup = enabled;
                self.persist_global_config();
            }
            Message::CheckSelfUpdate => return self.spawn_check_self_update(false),
            Message::PeriodicSelfUpdateCheck => {
                if self.state.global_config.check_app_updates_on_startup
                    && !self.state.updater.checking
                    && !self.state.updater.applying
                    && self.state.updater.last_applied_version.is_none()
                {
                    return self.spawn_check_self_update(true);
                }
            }
            Message::SelfUpdateChecked { result, silent } => {
                self.on_self_update_checked(result, silent);
            }
            Message::ApplySelfUpdate => return self.spawn_apply_self_update(),
            Message::SelfUpdateApplied(res) => return self.on_self_update_applied(res),
            Message::SelfUpdateDaemonRestarted(res) => {
                return self.on_self_update_daemon_restarted(res);
            }
            Message::RelaunchApp => return self.on_relaunch_app(),
            Message::ApplyUserSetup => return Self::spawn_apply_user_setup(),
            Message::UserSetupFinished(res) => self.on_user_setup_finished(res),
            Message::ExportSupportBundle => return self.spawn_export_support_bundle(),
            Message::SupportBundleFinished(res) => {
                self.state.last_toast = Some(match res {
                    Ok(msg) | Err(msg) => msg,
                });
            }
            Message::ExportAppBackup => return self.spawn_export_backup(),
            Message::AppBackupFinished(res) => {
                self.state.last_toast = Some(match res {
                    Ok(msg) | Err(msg) => msg,
                });
            }
            Message::RunHostBenchmark => return self.spawn_host_benchmark(),
            Message::HostBenchmarkFinished(md) => {
                self.state.updater.bench_running = false;
                self.state.updater.bench_markdown = Some(md);
                self.state.last_toast = Some("Donanım kıyaslaması tamamlandı.".into());
            }
            Message::OnboardingStepSelected(step) => {
                self.state.updater.onboarding_step = step.min(3);
            }
            Message::CompleteOnboardingWizard => {
                self.state.global_config.onboarding_completed = true;
                self.persist_global_config();
                self.set_show_context(false);
                self.state.last_toast =
                    Some("Kurulum sihirbazı tamamlandı. CosmoDroid kullanıma hazır!".into());
            }
            _ => {}
        }
        Task::none()
    }

    fn on_save_github_repo(&mut self) {
        let draft = self.state.updater.github_repo_draft.trim().to_string();
        match parse_github_repo_slug(&draft) {
            Ok((owner, repo)) => {
                let normalized = format!("{owner}/{repo}");
                self.state.global_config.github_repo.clone_from(&normalized);
                self.state.updater.github_repo_draft.clone_from(&normalized);
                self.persist_global_config();
                self.state.last_toast = Some(format!(
                    "GitHub güncelleme deposu '{normalized}' olarak kaydedildi."
                ));
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Geçersiz GitHub deposu: {err}"));
            }
        }
    }

    pub(crate) fn spawn_check_self_update(
        &mut self,
        silent: bool,
    ) -> Task<cosmic::Action<Message>> {
        self.state.updater.checking = true;
        let sock = self.paths.daemon_socket();
        let repo = self.state.global_config.github_repo.clone();
        Task::perform(
            async move {
                let result = check_self_update_via_daemon_or_direct(sock, repo).await;
                (result, silent)
            },
            |(result, silent)| {
                cosmic::action::app(Message::SelfUpdateChecked {
                    result: result.map(Box::new),
                    silent,
                })
            },
        )
    }

    fn on_self_update_checked(
        &mut self,
        result: Result<Box<AppUpdateCheckInfo>, String>,
        silent: bool,
    ) {
        self.state.updater.checking = false;
        match result {
            Ok(info) => {
                let already_notified = self.state.updater.last_notified_version.as_deref()
                    == Some(info.latest_version.as_str());
                let msg = if info.update_available {
                    if !silent || !already_notified {
                        self.state.updater.last_notified_version =
                            Some(info.latest_version.clone());
                        Some(format!(
                            "Yeni CosmoDroid sürümü hazır: v{} -> v{} ({})",
                            info.current_version, info.latest_version, info.github_repo
                        ))
                    } else {
                        None
                    }
                } else if !silent {
                    Some(format!(
                        "CosmoDroid v{} güncel ({}).",
                        info.current_version, info.github_repo
                    ))
                } else {
                    None
                };
                self.state.updater.latest_check = Some(*info);
                if let Some(toast) = msg {
                    self.state.last_toast = Some(toast);
                }
            }
            Err(err) => {
                if !silent {
                    self.state.last_toast =
                        Some(format!("GitHub güncelleme denetimi başarısız: {err}"));
                }
            }
        }
    }

    fn spawn_apply_self_update(&mut self) -> Task<cosmic::Action<Message>> {
        if is_flatpak_sandbox() {
            self.state.last_toast = Some(
                "Flatpak içinden doğrudan ikili güncellenemez; `flatpak update io.github.cosmodroid.CosmoDroid` kullanın.".into(),
            );
            return Task::none();
        }
        self.state.updater.applying = true;
        let sock = self.paths.daemon_socket();
        let repo = self.state.global_config.github_repo.clone();
        Task::perform(
            async move { apply_self_update_via_daemon_or_direct(sock, repo).await },
            |res| cosmic::action::app(Message::SelfUpdateApplied(res)),
        )
    }

    fn on_self_update_applied(
        &mut self,
        res: Result<AppUpdateAppliedInfo, String>,
    ) -> Task<cosmic::Action<Message>> {
        self.state.updater.applying = false;
        match res {
            Ok(out) => {
                let install_dir = PathBuf::from(&out.install_dir);
                let version = out.installed_version.clone();
                let note = format!(
                    "v{} atomik olarak {} dizinine yüklendi ({}). Daemon yenileniyor — yeni sürümü etkinleştirmek için 'Yeniden Başlat' düğmesine tıklayın.",
                    out.installed_version,
                    out.install_dir,
                    out.updated_binaries.join(", ")
                );
                self.state.updater.last_applied_version = Some(version.clone());
                self.state.updater.last_applied_install_dir = Some(install_dir.clone());
                self.state.updater.last_applied_note = Some(note.clone());
                if let Some(check) = &mut self.state.updater.latest_check {
                    check.update_available = false;
                }
                self.state.last_toast = Some(note);
                Task::perform(
                    async move {
                        crate::store_tasks::restart_local_daemon_from(Some(install_dir), &version)
                            .await
                    },
                    |r| cosmic::action::app(Message::SelfUpdateDaemonRestarted(r)),
                )
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Güncelleme uygulanamadı: {err}"));
                Task::none()
            }
        }
    }

    fn on_self_update_daemon_restarted(
        &mut self,
        res: Result<String, String>,
    ) -> Task<cosmic::Action<Message>> {
        let ver = self
            .state
            .updater
            .last_applied_version
            .as_deref()
            .unwrap_or(cosmodroid_core::APP_VERSION);
        match res {
            Ok(msg) => {
                let summary = format!(
                    "v{ver} hazır! {msg} Yeni arayüz için 'Yeniden Başlat' düğmesine tıklayın."
                );
                self.state.updater.last_applied_note = Some(summary.clone());
                self.state.last_toast = Some(summary);
            }
            Err(err) => {
                self.state.last_toast = Some(format!(
                    "v{ver} yüklendi ancak daemon otomatik yenilenemedi: {err}"
                ));
            }
        }
        self.spawn_daemon_poll()
    }

    fn on_relaunch_app(&mut self) -> Task<cosmic::Action<Message>> {
        use std::process::{Command, Stdio};

        let target_ui = self
            .state
            .updater
            .last_applied_install_dir
            .as_ref()
            .map(|dir| dir.join("cosmodroid-ui"))
            .filter(|path| path.is_file())
            .or_else(|| {
                let candidate = detect_install_bin_dir().join("cosmodroid-ui");
                candidate.is_file().then_some(candidate)
            })
            .or_else(|| std::env::current_exe().ok());

        let Some(exe) = target_ui else {
            self.state.last_toast = Some("Yeni cosmodroid-ui ikilisi bulunamadı.".into());
            return Task::none();
        };

        match Command::new(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => cosmic::iced::exit(),
            Err(err) => {
                self.state.last_toast =
                    Some(format!("{} yeniden başlatılamadı: {err}", exe.display()));
                Task::none()
            }
        }
    }

    fn spawn_apply_user_setup() -> Task<cosmic::Action<Message>> {
        Task::perform(
            tokio::task::spawn_blocking(|| {
                let bin_dir = detect_install_bin_dir();
                let home =
                    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
                let systemd_dir = home.join(".config/systemd/user");
                let apps_dir = home.join(".local/share/applications");
                let out = apply_user_setup(&bin_dir, &systemd_dir, &apps_dir)
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "Kullanıcı servisi ve .desktop dosyası kuruldu. Etkinleştirme: {}",
                    out.next_command_hint
                ))
            }),
            |joined| {
                let res = joined.unwrap_or_else(|e| Err(e.to_string()));
                cosmic::action::app(Message::UserSetupFinished(res))
            },
        )
    }

    fn on_user_setup_finished(&mut self, res: Result<String, String>) {
        self.state.updater.setup_status = inspect_setup_status();
        self.state.last_toast = Some(match res {
            Ok(msg) => msg,
            Err(err) => format!("Kullanıcı kurulumu başarısız: {err}"),
        });
    }

    fn spawn_export_support_bundle(&self) -> Task<cosmic::Action<Message>> {
        let paths = self.paths.clone();
        let report = self.state.host_report.clone();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let ts = Utc::now().format("%Y%m%d-%H%M%S");
                let dest = paths.cache_dir.join(format!("cosmodroid-support-{ts}.zip"));
                let summary =
                    export_support_bundle(&paths, &report, &dest).map_err(|e| e.to_string())?;
                Ok(format!(
                    "Tanı paketi oluşturuldu: {} ({} dosya, {} KiB; hariç tutulanlar: {})",
                    summary.output_path.display(),
                    summary.file_count,
                    summary.size_bytes / 1024,
                    summary.excluded_secrets.join(", ")
                ))
            }),
            |joined| {
                let res = joined.unwrap_or_else(|e| Err(e.to_string()));
                cosmic::action::app(Message::SupportBundleFinished(res))
            },
        )
    }

    fn spawn_export_backup(&self) -> Task<cosmic::Action<Message>> {
        let paths = self.paths.clone();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let ts = Utc::now().format("%Y%m%d-%H%M%S");
                let dest = paths.data_dir.join(format!("cosmodroid-backup-{ts}.zip"));
                let summary = export_backup(&paths, &dest, false).map_err(|e| e.to_string())?;
                Ok(format!(
                    "Yedek kaydedildi: {} ({} dosya, {} KiB)",
                    summary.archive_path.display(),
                    summary.file_count,
                    summary.total_bytes / 1024
                ))
            }),
            |joined| {
                let res = joined.unwrap_or_else(|e| Err(e.to_string()));
                cosmic::action::app(Message::AppBackupFinished(res))
            },
        )
    }

    fn spawn_host_benchmark(&mut self) -> Task<cosmic::Action<Message>> {
        self.state.updater.bench_running = true;
        Task::perform(
            tokio::task::spawn_blocking(|| {
                let diag = run_diagnostics();
                let report = run_host_benchmark(&diag);
                format_benchmark_markdown(&report)
            }),
            |joined| {
                let md = joined.unwrap_or_else(|e| format!("Kıyaslama hatası: {e}"));
                cosmic::action::app(Message::HostBenchmarkFinished(md))
            },
        )
    }
}

async fn check_self_update_via_daemon_or_direct(
    sock: PathBuf,
    repo: String,
) -> Result<AppUpdateCheckInfo, String> {
    if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await
        && let Ok(DaemonResponse::SelfUpdateCheck { info }) = client
            .call(DaemonRequest::CheckSelfUpdate {
                repo_override: Some(repo.clone()),
                include_prereleases: false,
            })
            .await
        && info.current_version == cosmodroid_core::APP_VERSION
    {
        return Ok(*info);
    }

    let client = build_github_client().map_err(|e| e.to_string())?;
    let mut source = UpdateSource::github(repo);
    if let Ok(base) = std::env::var("COSMODROID_GITHUB_API_URL")
        && !base.trim().is_empty()
    {
        source.api_base_url = base.trim().to_string();
    }
    let res = check_for_updates(&client, &source, cosmodroid_core::APP_VERSION)
        .await
        .map_err(|e| e.to_string())?;
    let rel = res.release.as_ref();
    Ok(AppUpdateCheckInfo {
        github_repo: res.repo,
        current_version: res.current_version,
        latest_version: res.latest_version,
        update_available: res.update_available,
        flatpak_sandbox: res.managed_by_flatpak,
        release_tag: rel.map(|r| r.tag_name.clone()),
        release_name: rel.map(|r| r.name.clone()),
        release_notes: rel.map(|r| r.body.clone()),
        html_url: rel.map(|r| r.html_url.clone()),
        asset_name: rel.map(|r| r.asset_name.clone()),
        asset_size_bytes: rel.map(|r| r.asset_size_bytes),
        checksums_available: rel.is_some_and(|r| r.checksums_url.is_some()),
    })
}

async fn apply_self_update_via_daemon_or_direct(
    sock: PathBuf,
    repo: String,
) -> Result<AppUpdateAppliedInfo, String> {
    if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await {
        match client
            .call(DaemonRequest::ApplySelfUpdate {
                repo_override: Some(repo.clone()),
                include_prereleases: false,
                force: false,
            })
            .await
        {
            Ok(DaemonResponse::SelfUpdateApplied { outcome }) => return Ok(outcome),
            Ok(DaemonResponse::Error { message, .. }) => return Err(message),
            _ => {}
        }
    }

    let client = build_github_client().map_err(|e| e.to_string())?;
    let mut source = UpdateSource::github(repo);
    if let Ok(base) = std::env::var("COSMODROID_GITHUB_API_URL")
        && !base.trim().is_empty()
    {
        source.api_base_url = base.trim().to_string();
    }
    let check = check_for_updates(&client, &source, cosmodroid_core::APP_VERSION)
        .await
        .map_err(|e| e.to_string())?;
    if !check.update_available {
        return Err(format!(
            "CosmoDroid v{} zaten güncel.",
            check.current_version
        ));
    }
    let release = check
        .release
        .ok_or_else(|| "Sürüm dosyası bulunamadı.".to_string())?;
    let install_dir = detect_install_bin_dir();
    let pubkey = std::env::var("COSMODROID_RELEASE_PUBKEY_HEX")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let out = apply_update(&client, &release, &install_dir, pubkey.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    Ok(AppUpdateAppliedInfo {
        installed_version: out.installed_version,
        install_dir: out.install_dir.display().to_string(),
        updated_binaries: out.updated_binaries,
        asset_sha256: out.asset_sha256,
        signature_verified: pubkey.is_some(),
    })
}
