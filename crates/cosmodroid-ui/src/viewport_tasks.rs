//! Stage 2 viewport tasks for [`CosmoDroidApp`]:
//! BlueStacks-style app tab lifecycle, dynamic `wm size` / `wm density` display fitting,
//! Turkish Unicode IME text injection, host clipboard paste (`Ctrl+V`), and file drag-and-drop.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cosmic::prelude::*;
use cosmodroid_core::Orientation;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonRequest, DaemonResponse};
use tokio::process::Command;

use crate::app::{CosmoDroidApp, Message};
use crate::state::AppSection;
use crate::viewport_widget::ViewportInputEvent;

const MAX_CLIPBOARD_PASTE_CHARS: usize = 4096;

impl CosmoDroidApp {
    /// Handles all Stage 2 viewport, app-tab, dynamic-resize, IME, clipboard, and drag-drop messages.
    pub(crate) fn handle_viewport_stage2_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::ViewportInput(evt) => self.on_viewport_input(evt),
            Message::SwitchToAppTab(pkg) => self.spawn_launch_guest_app(pkg),
            Message::CloseAppTab(pkg) => self.on_close_app_tab(pkg),
            Message::AppTabStopped(res) => {
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Uygulama kapatılamadı: {err}"),
                });
                Task::none()
            }
            Message::ToggleViewportToolbar => self.on_toggle_viewport_toolbar(),
            Message::ToggleOrientation => self.on_toggle_orientation(),
            Message::FitGuestDisplay => self.spawn_fit_guest_display(true),
            Message::GuestDisplayResized(res) => {
                match res {
                    Ok(msg) if !msg.is_empty() => self.state.last_toast = Some(msg),
                    Ok(_) => {}
                    Err(err) => {
                        self.state.last_toast = Some(format!("Ekran boyutu ayarlanamadı: {err}"));
                    }
                }
                Task::none()
            }
            Message::GuestTextSent(res) => {
                if let Err(err) = res {
                    self.state.last_toast = Some(format!("Metin gönderilemedi: {err}"));
                }
                Task::none()
            }
            Message::PasteHostClipboard => self.spawn_paste_host_clipboard(),
            Message::WindowResized(w, h) => self.on_window_resized(w, h),
            Message::FileHoveredOverWindow(hovered) => {
                self.state.dragging_file_over = hovered;
                Task::none()
            }
            Message::FilesDroppedOnWindow(paths) => {
                self.state.dragging_file_over = false;
                self.spawn_handle_dropped_files(paths)
            }
            Message::GuestFilePushed(res) => {
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Dosya aktarılamadı: {err}"),
                });
                Task::none()
            }
            Message::OpenRawAndroidDesktop => self.on_open_raw_android_desktop(),
            _ => Task::none(),
        }
    }

    fn on_viewport_input(&mut self, evt: ViewportInputEvent) -> Task<cosmic::Action<Message>> {
        match evt {
            ViewportInputEvent::Vnc(cmd) => {
                if let Some(tx) = &self.state.viewport.vnc_input_tx {
                    let _ = tx.send(cmd);
                }
                Task::none()
            }
            ViewportInputEvent::UnicodeText(text) => self.spawn_input_guest_text(text),
            ViewportInputEvent::PasteFromHost => self.spawn_paste_host_clipboard(),
            other => self.handle_stage4_viewport_input(other),
        }
    }

    fn on_close_app_tab(&mut self, package_name: String) -> Task<cosmic::Action<Message>> {
        self.flush_pending_playtime();
        let was_active =
            self.state.viewport.active_app_package.as_deref() == Some(package_name.as_str());
        let next_pkg = self.state.close_app_tab(&package_name);
        let stop_task = self.spawn_stop_guest_app(package_name);

        if was_active {
            if let Some(next) = next_pkg {
                return Task::batch([stop_task, self.spawn_launch_guest_app(next)]);
            }
            self.activate_section(AppSection::Library);
            return Task::batch([stop_task, self.update_title()]);
        }
        stop_task
    }

    fn on_toggle_viewport_toolbar(&mut self) -> Task<cosmic::Action<Message>> {
        self.state.viewport.toolbar_collapsed = !self.state.viewport.toolbar_collapsed;
        if self.state.active_boot_completed() {
            return self.spawn_fit_guest_display(false);
        }
        Task::none()
    }

    fn on_toggle_orientation(&mut self) -> Task<cosmic::Action<Message>> {
        self.state.viewport.orientation = match self.state.viewport.orientation {
            Orientation::Landscape => Orientation::Portrait,
            Orientation::Portrait => Orientation::Landscape,
        };
        if self.state.active_boot_completed() {
            return self.spawn_fit_guest_display(true);
        }
        Task::none()
    }

    fn on_window_resized(&mut self, width: u32, height: u32) -> Task<cosmic::Action<Message>> {
        self.state.viewport.last_host_window_size = Some((width, height));
        if !self.is_on_instances_view()
            || !self.state.active_boot_completed()
            || self.state.should_mask_boot_screen()
        {
            return Task::none();
        }
        let (target_w, target_h, _) = self.state.compute_target_guest_geometry();
        let prev = self
            .state
            .viewport
            .last_guest_resize_sent
            .or(self.state.viewport.vnc_resolution);
        let significant_change =
            prev.is_none_or(|(pw, ph)| pw.abs_diff(target_w) >= 64 || ph.abs_diff(target_h) >= 64);
        let debounced = self
            .state
            .viewport
            .last_resize_sent_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(1500));
        if significant_change && debounced {
            return self.spawn_fit_guest_display(false);
        }
        Task::none()
    }

    fn on_open_raw_android_desktop(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.ensure_default_engine_instance() else {
            self.state.last_toast =
                Some("Android masaüstünü açmak için önce sistem imajını indirin.".into());
            return Task::none();
        };
        self.state.viewport.reveal_raw_viewport = true;
        self.state.viewport.active_app_package = None;
        self.state.viewport.active_app_label = None;
        self.activate_section(AppSection::Instances);
        self.attach_vnc_if_available(id);

        if self.state.runtime_state_for(id) == "stopped" {
            self.state.last_toast = Some("Android masaüstü başlatılıyor (gelişmiş mod)...".into());
            return self.spawn_silent_engine_start(id);
        }
        self.update_title()
    }

    pub(crate) fn spawn_stop_guest_app(
        &self,
        package_name: String,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            return Task::none();
        };
        let label = self.state.app_label_for(&package_name);
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::StopApp {
                        instance_id: instance_id.to_string(),
                        package_name,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!("'{label}' kapatıldı.")),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::AppTabStopped(res)),
        )
    }

    pub(crate) fn spawn_fit_guest_display(
        &mut self,
        show_toast: bool,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            if show_toast {
                self.state.last_toast = Some("Çalışan bir Android motoru bulunamadı.".into());
            }
            return Task::none();
        };
        let (width, height, dpi) = self.state.compute_target_guest_geometry();
        self.state.viewport.last_guest_resize_sent = Some((width, height));
        self.state.viewport.last_resize_sent_at = Some(Instant::now());

        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::ResizeGuestDisplay {
                        instance_id: instance_id.to_string(),
                        width,
                        height,
                        dpi,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(if show_toast {
                        format!(
                            "Android ekranı pencereye sığdırıldı ({width}×{height} @ {dpi} DPI)."
                        )
                    } else {
                        String::new()
                    }),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestDisplayResized(res)),
        )
    }

    pub(crate) fn spawn_input_guest_text(&self, text: String) -> Task<cosmic::Action<Message>> {
        if text.is_empty() {
            return Task::none();
        }
        let Some(instance_id) = self.resolve_target_instance_id() else {
            return Task::none();
        };
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::InputGuestText {
                        instance_id: instance_id.to_string(),
                        text,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestTextSent(res)),
        )
    }

    pub(crate) fn spawn_paste_host_clipboard(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast =
                Some("Yapıştırmak için çalışan bir Android motoru gerekli.".into());
            return Task::none();
        };
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let text = read_host_clipboard_text().await?;
                let trimmed: String = text.chars().take(MAX_CLIPBOARD_PASTE_CHARS).collect();
                if trimmed.is_empty() {
                    return Err("Linux panosu boş.".into());
                }
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::InputGuestText {
                        instance_id: instance_id.to_string(),
                        text: trimmed,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestTextSent(res)),
        )
    }

    pub(crate) fn spawn_handle_dropped_files(
        &mut self,
        paths: Vec<PathBuf>,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast =
                Some("Dosya bırakmak için önce Android motoru hazır olmalıdır.".into());
            return Task::none();
        };

        let mut tasks = Vec::new();
        for path in paths.into_iter().take(6) {
            if !path.is_file() {
                self.state.last_toast =
                    Some("Klasör yerine dosya (.apk, görsel, video, belge) bırakın.".into());
                continue;
            }
            if is_android_package_file(&path) {
                tasks.push(self.spawn_dropped_apk_install(instance_id, &path));
            } else {
                tasks.push(self.spawn_push_file_to_guest(instance_id, &path));
            }
        }

        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    fn spawn_dropped_apk_install(
        &mut self,
        instance_id: uuid::Uuid,
        path: &Path,
    ) -> Task<cosmic::Action<Message>> {
        let raw_path = path.to_string_lossy().to_string();
        let pkg_guess = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("dropped.package")
            .to_string();
        self.state.store_installing_pkg = Some(pkg_guess.clone());
        self.state.last_toast = Some(format!("Sürüklenen paket kuruluyor: {pkg_guess}..."));
        let socket = self.paths.daemon_socket();
        let pkg_reply = pkg_guess.clone();

        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::InstallLocalApk {
                        instance_id: instance_id.to_string(),
                        package_name: pkg_guess,
                        apk_paths: vec![raw_path.clone()],
                        grant_permissions: true,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!("Sürüklenen paket kuruldu: {raw_path}")),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            move |result| {
                cosmic::action::app(Message::AppInstallFinished {
                    package_name: pkg_reply,
                    result,
                })
            },
        )
    }

    fn spawn_push_file_to_guest(
        &mut self,
        instance_id: uuid::Uuid,
        path: &Path,
    ) -> Task<cosmic::Action<Message>> {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("dosya")
            .to_string();
        let host_path = path.to_string_lossy().to_string();
        self.state.last_toast = Some(format!("Android'e aktarılıyor: {file_name}..."));
        let socket = self.paths.daemon_socket();

        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::PushFileToGuest {
                        instance_id: instance_id.to_string(),
                        host_path,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::GuestFilePushed { guest_path } => {
                        Ok(format!("Android İndirilenler'e aktarıldı: {guest_path}"))
                    }
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestFilePushed(res)),
        )
    }
}

/// Returns `true` when `path` is an installable Android package archive (`.apk`, `.xapk`, `.apkm`, `.apks`).
#[must_use]
pub(crate) fn is_android_package_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "apk" | "xapk" | "apkm" | "apks"
            )
        })
}

async fn read_host_clipboard_text() -> Result<String, String> {
    let candidates: &[(&str, &[&str])] = &[
        ("wl-paste", &["--no-newline", "--type", "text/plain"]),
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-o", "-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--output"]),
    ];

    for (bin, args) in candidates {
        if let Ok(output) = Command::new(bin).args(*args).output().await
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout)
                .trim_end_matches('\0')
                .to_string();
            if !text.is_empty() {
                return Ok(text);
            }
        }
    }

    Err("Linux panosu okunamadı veya boş (`wl-clipboard` veya `xclip` kurulu olmalıdır).".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_installable_android_package_extensions() {
        assert!(is_android_package_file(Path::new("/tmp/game.apk")));
        assert!(is_android_package_file(Path::new("/tmp/bundle.XAPK")));
        assert!(is_android_package_file(Path::new("/tmp/split.apkm")));
        assert!(is_android_package_file(Path::new("/tmp/split.apks")));
        assert!(!is_android_package_file(Path::new("/tmp/photo.png")));
        assert!(!is_android_package_file(Path::new("/tmp/readme.pdf")));
    }
}
