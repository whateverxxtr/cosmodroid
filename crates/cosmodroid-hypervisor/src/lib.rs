//! Hypervisor backend abstraction (`QEMU/KVM` + `QMP` and `crosvm`), `CoW` `qcow2` disk
//! management, per-instance disk snapshots, procfs telemetry, and runtime GPU backend resolution.

pub mod crosvm;
pub mod disk;
pub mod gpu;
pub mod hibernate;
pub mod qemu;
pub mod qmp;
pub mod snapshots;
pub mod telemetry;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use cosmodroid_core::{GpuBackend, HypervisorKind, InstanceConfig, InstanceState};
use thiserror::Error;
use tokio::sync::Mutex;
use uuid::Uuid;

pub use crosvm::{CrosvmBackend, build_crosvm_args};
pub use disk::{Qcow2DiskInfo, clone_userdata_cow, ensure_userdata_disk, inspect_disk};
pub use gpu::{fallback_chain_for, resolve_gpu_backend};
pub use hibernate::{
    HIBERNATE_META_FILE, HIBERNATE_STATE_FILE, HibernateMetadata, clear_hibernate_state,
    compute_vm_fingerprint, has_hibernate_state, valid_hibernate_state_path,
    write_hibernate_metadata,
};
pub use qemu::{QemuBackend, build_qemu_args};
pub use qmp::{QmpClient, QmpError, QmpMigrateStatus, QmpStatus};
pub use snapshots::{
    create_snapshot, delete_snapshot, list_snapshots, restore_snapshot, validate_snapshot_name,
};
pub use telemetry::{
    VmTelemetrySample, compute_cpu_percent, parse_proc_stat_cpu_ticks, parse_proc_status_rss_mib,
    sample_process_telemetry,
};

/// Errors returned by hypervisor backends and disk managers.
#[derive(Debug, Error)]
pub enum HypervisorError {
    #[error("invalid VM configuration: {0}")]
    InvalidConfig(String),

    #[error("required hypervisor binary '{binary}' was not found on PATH")]
    BinaryNotFound { binary: String },

    #[error("missing required boot artifact ({role}) at {path}")]
    MissingArtifact { role: String, path: PathBuf },

    #[error("VM instance {0} is already running")]
    AlreadyRunning(Uuid),

    #[error("VM instance {0} is not currently running")]
    NotRunning(Uuid),

    #[error("hypervisor exited prematurely ({status}); inspect log at {log_path}")]
    ExitedEarly { status: String, log_path: PathBuf },

    #[error("timed out waiting for hypervisor control socket; inspect log at {log_path}")]
    StartupTimeout { log_path: PathBuf },

    #[error("QMP error: {0}")]
    Qmp(#[from] QmpError),

    #[error("disk operation failed: {0}")]
    DiskOperation(String),

    #[error("hypervisor backend '{0:?}' is not yet implemented in this phase")]
    NotImplemented(HypervisorKind),

    #[error("I/O error communicating with hypervisor: {0}")]
    Io(#[from] std::io::Error),
}

/// Single read-only modular `EROFS` overlay image mounted into the Android VM (`/dev/block/vd*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayMount {
    pub id: String,
    pub path: PathBuf,
}

/// Resolved host-side disk and socket paths required to boot an Android VM instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArtifacts {
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
    /// Optional bootable `x86_64` Android `.iso` image (e.g. Bliss OS FOSS).
    /// When set, `QEMU` boots from the ISO + persistent `userdata_disk_path` instead of
    /// direct-boot `kernel`/`initrd`/`EROFS` partitions.
    pub boot_iso_path: Option<PathBuf>,
    pub userdata_disk_path: PathBuf,
    /// Optional read-only `EROFS` overlay modules (`microG`, ARM translator, etc.).
    pub overlay_erofs_mounts: Vec<OverlayMount>,
    pub qmp_socket_path: PathBuf,
    pub display_dbus_addr: Option<String>,
    /// Optional local Unix socket where QEMU serves an embedded RFB (VNC) framebuffer
    /// stream (`-display egl-headless` / `-display none` + `-vnc unix:<path>,share=force-shared`).
    /// When set (and `display_dbus_addr` is `None`), QEMU runs with zero external pop-up windows.
    pub vnc_socket_path: Option<PathBuf>,
    /// Optional localhost TCP port forwarded to Android guest port `5555` (ADB over TCP)
    /// when using QEMU user-mode networking (`hostfwd=tcp:127.0.0.1:<port>-:5555`).
    pub adb_host_port: Option<u16>,
    pub virtiofs_socket_path: Option<PathBuf>,
    pub passt_socket_path: Option<PathBuf>,
    /// Optional validated Instant Resume RAM state file (`resume.vmstate`) to load via `-incoming`.
    pub hibernate_resume_path: Option<PathBuf>,
    /// Optional host USB UVC webcam `(vendor_id, product_id)` passed via `usb-host`.
    pub webcam_usb: Option<(u16, u16)>,
    pub resolved_gpu: GpuBackend,
}

/// Uniform async lifecycle contract implemented by [`QemuBackend`], [`CrosvmBackend`],
/// and [`MultiHypervisorBackend`].
#[async_trait]
pub trait HypervisorBackend: Send + Sync {
    /// Returns which hypervisor engine backs this implementation.
    fn kind(&self) -> HypervisorKind;

    /// Launches the Android VM instance.
    async fn start(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
    ) -> Result<(), HypervisorError>;

    /// Gracefully stops a running VM instance (falling back to force power-off on timeout).
    async fn stop(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Pauses VM execution (used by Eco-Mode when unfocused).
    async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Resumes a paused VM instance.
    async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Queries the current lifecycle state of an instance.
    async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError>;

    /// Returns the host OS process ID for a running/paused VM (used for `/proc/<pid>` telemetry).
    async fn pid(&self, _instance_id: Uuid) -> Option<u32> {
        None
    }

    /// Suspends the VM's live RAM/device state to `target_state_path` and exits cleanly for
    /// 2–3 second Instant Resume on the next launch.
    async fn hibernate(
        &self,
        _instance_id: Uuid,
        _target_state_path: &Path,
    ) -> Result<(), HypervisorError> {
        Err(HypervisorError::NotImplemented(self.kind()))
    }

    /// Live hot-plugs or unplugs a USB UVC webcam on a running VM without rebooting.
    async fn set_live_webcam(
        &self,
        _instance_id: Uuid,
        _webcam_usb: Option<(u16, u16)>,
    ) -> Result<(), HypervisorError> {
        Ok(())
    }
}

/// Composite hypervisor router allowing `QEMU` and `crosvm` instances to run side-by-side
/// and letting individual instances switch engines without restarting the daemon.
#[derive(Clone)]
pub struct MultiHypervisorBackend {
    qemu: Arc<dyn HypervisorBackend>,
    crosvm: Arc<dyn HypervisorBackend>,
    active_engines: Arc<Mutex<HashMap<Uuid, HypervisorKind>>>,
}

impl Default for MultiHypervisorBackend {
    fn default() -> Self {
        Self::new(
            Arc::new(QemuBackend::default()),
            Arc::new(CrosvmBackend::default()),
        )
    }
}

impl MultiHypervisorBackend {
    /// Creates a composite hypervisor routing requests to the provided `QEMU` and `crosvm` backends.
    pub fn new(qemu: Arc<dyn HypervisorBackend>, crosvm: Arc<dyn HypervisorBackend>) -> Self {
        Self {
            qemu,
            crosvm,
            active_engines: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn backend_for(&self, kind: HypervisorKind) -> &Arc<dyn HypervisorBackend> {
        match kind {
            HypervisorKind::Qemu => &self.qemu,
            HypervisorKind::Crosvm => &self.crosvm,
        }
    }
}

#[async_trait]
impl HypervisorBackend for MultiHypervisorBackend {
    fn kind(&self) -> HypervisorKind {
        HypervisorKind::Qemu
    }

    async fn start(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
    ) -> Result<(), HypervisorError> {
        let backend = self.backend_for(config.hypervisor);
        backend.start(config, artifacts).await?;
        let mut active = self.active_engines.lock().await;
        active.insert(config.id, config.hypervisor);
        Ok(())
    }

    async fn stop(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let kind = { self.active_engines.lock().await.get(&instance_id).copied() };
        let res = match kind {
            Some(k) => self.backend_for(k).stop(instance_id).await,
            None => match self.qemu.stop(instance_id).await {
                Ok(()) => Ok(()),
                Err(HypervisorError::NotRunning(_)) => self.crosvm.stop(instance_id).await,
                Err(err) => Err(err),
            },
        };
        if res.is_ok() {
            self.active_engines.lock().await.remove(&instance_id);
        }
        res
    }

    async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let kind = self
            .active_engines
            .lock()
            .await
            .get(&instance_id)
            .copied()
            .unwrap_or(HypervisorKind::Qemu);
        self.backend_for(kind).pause(instance_id).await
    }

    async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let kind = self
            .active_engines
            .lock()
            .await
            .get(&instance_id)
            .copied()
            .unwrap_or(HypervisorKind::Qemu);
        self.backend_for(kind).resume(instance_id).await
    }

    async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError> {
        let kind = { self.active_engines.lock().await.get(&instance_id).copied() };
        if let Some(k) = kind {
            let st = self.backend_for(k).state(instance_id).await?;
            if st == InstanceState::Stopped {
                self.active_engines.lock().await.remove(&instance_id);
            }
            return Ok(st);
        }
        let qemu_state = self.qemu.state(instance_id).await?;
        if qemu_state != InstanceState::Stopped {
            return Ok(qemu_state);
        }
        self.crosvm.state(instance_id).await
    }

    async fn pid(&self, instance_id: Uuid) -> Option<u32> {
        let kind = { self.active_engines.lock().await.get(&instance_id).copied() };
        if let Some(k) = kind {
            return self.backend_for(k).pid(instance_id).await;
        }
        if let Some(pid) = self.qemu.pid(instance_id).await {
            return Some(pid);
        }
        self.crosvm.pid(instance_id).await
    }

    async fn hibernate(
        &self,
        instance_id: Uuid,
        target_state_path: &Path,
    ) -> Result<(), HypervisorError> {
        let kind = self
            .active_engines
            .lock()
            .await
            .get(&instance_id)
            .copied()
            .unwrap_or(HypervisorKind::Qemu);
        let res = self
            .backend_for(kind)
            .hibernate(instance_id, target_state_path)
            .await;
        if res.is_ok() {
            self.active_engines.lock().await.remove(&instance_id);
        }
        res
    }

    async fn set_live_webcam(
        &self,
        instance_id: Uuid,
        webcam_usb: Option<(u16, u16)>,
    ) -> Result<(), HypervisorError> {
        let kind = self
            .active_engines
            .lock()
            .await
            .get(&instance_id)
            .copied()
            .unwrap_or(HypervisorKind::Qemu);
        self.backend_for(kind)
            .set_live_webcam(instance_id, webcam_usb)
            .await
    }
}
