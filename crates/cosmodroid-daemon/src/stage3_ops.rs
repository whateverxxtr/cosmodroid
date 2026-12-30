//! Stage 3 daemon handlers for [`Orchestrator`]:
//! VM Instant Resume (`hibernate` + automatic Eco-Sleep fallback), live audio mute,
//! host V4L2/PipeWire media device management, and background Android -> COSMIC notification forwarding.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cosmodroid_core::{InstanceConfig, InstanceState};
use cosmodroid_hypervisor::{
    HIBERNATE_STATE_FILE, clear_hibernate_state, compute_vm_fingerprint, resolve_gpu_backend,
    write_hibernate_metadata,
};
use cosmodroid_proto::{DaemonEvent, DaemonResponse};
use tokio::sync::Mutex;
use tracing::{info, warn};
use uuid::Uuid;

use crate::{Orchestrator, invalid_uuid, to_summary};

const NOTIFICATION_POLL_INTERVAL: Duration = Duration::from_secs(10);

impl Orchestrator {
    /// Suspends a running Android VM to `resume.vmstate` for ~2-second Instant Resume.
    ///
    /// If the active QEMU GPU driver (e.g. `virtio-vga-gl` / `VirGL`) reports a migration blocker,
    /// seamlessly falls back to instant `<100 ms` Eco-Sleep (`QMP stop` / `InstanceState::Paused`)
    /// so the user always gets zero-CPU background sleep without losing open apps.
    pub(crate) async fn handle_hibernate_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let config = match self.repo.get_instance(uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        let inst_dir = self.paths.instance_dir(uuid);
        let state_path = inst_dir.join(HIBERNATE_STATE_FILE);
        let iso_mode = self
            .images
            .resolve_boot_files(&config.image_id)
            .is_ok_and(|f| f.boot_iso_path.is_some());
        let resolved_gpu = resolve_gpu_backend(config.gpu_backend, &self.host_report);
        let fingerprint = compute_vm_fingerprint(&config, iso_mode, resolved_gpu);

        match self.hypervisor.hibernate(uuid, &state_path).await {
            Ok(()) => {
                if let Err(err) =
                    write_hibernate_metadata(&inst_dir, fingerprint, &state_path).await
                {
                    warn!(%uuid, %err, "failed writing hibernate metadata; clearing partial state");
                    clear_hibernate_state(&inst_dir).await;
                    return DaemonResponse::Error {
                        code: "hibernate_meta_failed".into(),
                        message: err.to_string(),
                    };
                }
                self.boot_ready_instances.lock().await.remove(&uuid);
                self.broadcast_state(uuid, "stopped");
                self.tray
                    .set_status_text("Anında Açılış (2 sn) Hazır")
                    .await;
                info!(%uuid, "instance hibernated cleanly for Instant Resume");
                DaemonResponse::HibernateResult {
                    instance_id: uuid.to_string(),
                    mode: "hibernated".into(),
                    message: "Anında Açılış (2 sn) uyku durumu kaydedildi — sonraki açılışta 2-3 saniyede uyanır.".into(),
                }
            }
            Err(err) => {
                warn!(%uuid, %err, "QEMU disk hibernate unsupported by active GPU backend; falling back to Eco-Sleep");
                clear_hibernate_state(&inst_dir).await;
                if let Err(pause_err) = self.hypervisor.pause(uuid).await {
                    return DaemonResponse::Error {
                        code: "hibernate_failed".into(),
                        message: format!(
                            "Hazırda bekletme başarısız ({err}); Eco-Uyku da uygulanamadı ({pause_err})."
                        ),
                    };
                }
                self.broadcast_state(uuid, "paused");
                self.tray.set_status_text("Eco-Uyku (0 FPS)").await;
                DaemonResponse::HibernateResult {
                    instance_id: uuid.to_string(),
                    mode: "eco_sleep_fallback".into(),
                    message: "Motor anında (<1 sn) uyanan Eco-Uyku (0% CPU / 0 FPS) moduna alındı."
                        .into(),
                }
            }
        }
    }

    pub(crate) async fn handle_clear_hibernate_state(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        clear_hibernate_state(&self.paths.instance_dir(uuid)).await;
        DaemonResponse::Ok
    }

    pub(crate) async fn handle_set_guest_audio_mute(
        &self,
        instance_id: &str,
        muted: bool,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let vm_pid = self.hypervisor.pid(uuid).await;
        let host_muted = crate::media_hw::set_vm_host_audio_mute(vm_pid, muted).await;

        let adb_res = if let Some((port, _)) = self.resolve_adb_fallback_port(instance_id).await {
            crate::adb_bridge::set_guest_audio_mute(port, muted).await
        } else {
            Ok(())
        };

        if host_muted || adb_res.is_ok() {
            DaemonResponse::Ok
        } else if let Err((code, message)) = adb_res {
            DaemonResponse::Error { code, message }
        } else {
            DaemonResponse::Ok
        }
    }

    pub(crate) async fn handle_list_host_media_devices(&self) -> DaemonResponse {
        let info = crate::media_hw::probe_host_media_devices(self.tray.is_registered()).await;
        DaemonResponse::HostMediaDevices { info }
    }

    pub(crate) async fn handle_set_instance_media_devices(
        &self,
        instance_id: &str,
        enable_audio: bool,
        enable_microphone: bool,
        webcam_device: Option<String>,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut config = match self.repo.get_instance(uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        let normalized_cam = webcam_device
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
        config.enable_audio = enable_audio;
        config.enable_microphone = enable_microphone;
        config.webcam_device.clone_from(&normalized_cam);

        if let Err(err) = self.repo.save_instance(&config) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }

        // Hardware topology changed -> invalidate any older RAM hibernate state
        clear_hibernate_state(&self.paths.instance_dir(uuid)).await;

        let state = self
            .hypervisor
            .state(uuid)
            .await
            .unwrap_or(InstanceState::Stopped);
        if matches!(state, InstanceState::Running | InstanceState::Paused) {
            let cams = crate::media_hw::enumerate_v4l2_webcams();
            let resolved_usb = normalized_cam
                .as_deref()
                .and_then(|sel| crate::media_hw::resolve_webcam_usb_id(sel, &cams));
            if let Err(err) = self.hypervisor.set_live_webcam(uuid, resolved_usb).await {
                warn!(%uuid, %err, "live webcam hot-plug failed (will apply on next VM launch)");
            }
        }

        DaemonResponse::InstanceUpdated {
            summary: to_summary(&config, state, &self.host_report),
        }
    }

    /// Non-blocking background poll forwarding newly arrived Android notifications to COSMIC's
    /// native `org.freedesktop.Notifications` center and streaming `DaemonEvent::AndroidNotification`.
    pub(crate) async fn read_or_spawn_notification_probe(
        &self,
        inst: &InstanceConfig,
        boot_completed: bool,
    ) {
        if !boot_completed {
            self.seen_notifications.lock().await.remove(&inst.id);
            self.notif_last_poll.lock().await.remove(&inst.id);
            return;
        }
        let global = self.repo.load_global_config().unwrap_or_default();
        if !global.forward_android_notifications {
            return;
        }
        {
            let last_map = self.notif_last_poll.lock().await;
            if let Some(prev) = last_map.get(&inst.id)
                && prev.elapsed() < NOTIFICATION_POLL_INTERVAL
            {
                return;
            }
        }
        {
            let mut in_flight = self.notif_probe_in_flight.lock().await;
            if !in_flight.insert(inst.id) {
                return;
            }
        }
        self.notif_last_poll
            .lock()
            .await
            .insert(inst.id, Instant::now());

        let uuid = inst.id;
        let port = crate::adb_bridge::adb_port_for_cid(inst.vsock_cid);
        let seen_map = Arc::clone(&self.seen_notifications);
        let in_flight_set = Arc::clone(&self.notif_probe_in_flight);
        let targets_map = Arc::clone(&self.notification_targets);
        let events = self.events.clone();
        let guest_icon_dir = self.paths.cache_dir.join("guest_icons");
        let store_icon_dir = self.paths.store_cache_dir().join("icons");

        tokio::spawn(async move {
            let active = crate::adb_bridge::query_active_notifications(port).await;
            let new_items = collect_new_notifications(&seen_map, uuid, active).await;

            for rec in new_items.into_iter().take(4) {
                let icon_path =
                    resolve_cached_icon_file(&guest_icon_dir, &store_icon_dir, &rec.package_name);
                let title = if rec.title.is_empty() {
                    rec.package_name
                        .rsplit('.')
                        .next()
                        .unwrap_or(&rec.package_name)
                        .to_string()
                } else {
                    rec.title.clone()
                };
                if let Ok(Some(notif_id)) = crate::notifications::forward_android_notification_rich(
                    &rec.package_name,
                    &title,
                    &rec.text,
                    icon_path.as_deref(),
                )
                .await
                {
                    targets_map
                        .lock()
                        .await
                        .insert(notif_id, (uuid, rec.package_name.clone()));
                }
                let _ = events.send(DaemonEvent::AndroidNotification {
                    instance_id: uuid.to_string(),
                    package_name: rec.package_name,
                    title,
                    body: rec.text,
                });
            }

            in_flight_set.lock().await.remove(&uuid);
        });
    }
}

async fn collect_new_notifications(
    seen_map: &Arc<Mutex<std::collections::HashMap<Uuid, HashSet<String>>>>,
    uuid: Uuid,
    active: Vec<crate::adb_bridge::GuestNotificationRecord>,
) -> Vec<crate::adb_bridge::GuestNotificationRecord> {
    let mut guard = seen_map.lock().await;
    if let Some(seen) = guard.get_mut(&uuid) {
        let mut fresh = Vec::new();
        for rec in active {
            if seen.insert(rec.key.clone()) {
                fresh.push(rec);
            }
        }
        if seen.len() > 256 {
            seen.clear();
        }
        fresh
    } else {
        // Seed initial active notifications right after boot so old notifications don't spam desktop
        let initial: HashSet<String> = active.into_iter().map(|r| r.key).collect();
        guard.insert(uuid, initial);
        Vec::new()
    }
}

fn resolve_cached_icon_file(
    guest_icon_dir: &std::path::Path,
    store_icon_dir: &std::path::Path,
    package_name: &str,
) -> Option<PathBuf> {
    let safe: String = package_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let guest_png = guest_icon_dir.join(format!("{safe}.png"));
    if guest_png.is_file() {
        return Some(guest_png);
    }
    let store_png = store_icon_dir.join(format!("{safe}.png"));
    if store_png.is_file() {
        return Some(store_png);
    }
    None
}

impl Orchestrator {
    pub(crate) async fn handle_inject_guest_gesture(
        &self,
        instance_id: &str,
        x1: u32,
        y1: u32,
        x2: Option<u32>,
        y2: Option<u32>,
        duration_ms: u32,
    ) -> DaemonResponse {
        let Some((port, _)) = self.resolve_adb_fallback_port(instance_id).await else {
            return DaemonResponse::Error {
                code: "not_running".into(),
                message: "Jest göndermek için çalışan bir Android motoru gerekli.".into(),
            };
        };
        match crate::adb_bridge::inject_guest_gesture(port, x1, y1, x2, y2, duration_ms).await {
            Ok(()) => DaemonResponse::Ok,
            Err((code, message)) => DaemonResponse::Error { code, message },
        }
    }

    pub(crate) async fn handle_capture_screenshot(
        &self,
        instance_id: &str,
        output_path: &str,
    ) -> DaemonResponse {
        let Some((port, _)) = self.resolve_adb_fallback_port(instance_id).await else {
            return DaemonResponse::Error {
                code: "not_running".into(),
                message: "Ekran görüntüsü almak için çalışan bir Android motoru gerekli.".into(),
            };
        };
        let target = PathBuf::from(output_path);
        match crate::adb_bridge::capture_screenshot_png(port, &target).await {
            Ok(bytes) => DaemonResponse::MediaCaptured {
                path: target.display().to_string(),
                bytes,
            },
            Err((code, message)) => DaemonResponse::Error { code, message },
        }
    }
}
