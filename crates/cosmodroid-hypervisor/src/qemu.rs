//! Real `QEMU 8.2+` / KVM implementation of [`HypervisorBackend`] with `QMP` lifecycle control,
//! direct-boot `EROFS` & bootable `x86_64` `.iso` support, and runtime display/audio/GPU probing.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cosmodroid_core::{GpuBackend, HypervisorKind, InstanceConfig, InstanceState};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};
use tracing::{info, warn};
use uuid::Uuid;

use crate::qmp::QmpClient;
use crate::{HypervisorBackend, HypervisorError, LaunchArtifacts};

const QMP_READY_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);

struct RunningVm {
    child: Child,
    qmp_socket: PathBuf,
    vnc_socket: Option<PathBuf>,
    qemu_log: PathBuf,
}

/// Probed runtime capabilities of the host's `qemu-system-x86_64` binary and kernel devices.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct QemuCapabilities {
    pub has_gtk: bool,
    pub has_sdl: bool,
    pub has_dbus_display: bool,
    pub has_egl_headless: bool,
    pub has_dri_render_node: bool,
    pub has_virtio_vga_gl: bool,
    pub has_venus: bool,
    pub has_rutabaga: bool,
    pub has_usb_host: bool,
    pub audio_driver: Option<&'static str>,
    pub vhost_vsock_accessible: bool,
}

impl QemuCapabilities {
    /// Full capability baseline used by deterministic dry-run previews and unit tests.
    const fn assumed_full() -> Self {
        Self {
            has_gtk: true,
            has_sdl: true,
            has_dbus_display: true,
            has_egl_headless: true,
            has_dri_render_node: true,
            has_virtio_vga_gl: true,
            has_venus: true,
            has_rutabaga: true,
            has_usb_host: true,
            audio_driver: Some("pipewire"),
            vhost_vsock_accessible: true,
        }
    }
}

/// Manages active `qemu-system-x86_64` VM processes using `QMP` sockets for control.
#[derive(Clone)]
pub struct QemuBackend {
    qemu_binary: String,
    running: Arc<Mutex<HashMap<Uuid, RunningVm>>>,
}

impl Default for QemuBackend {
    fn default() -> Self {
        Self::new("qemu-system-x86_64")
    }
}

impl QemuBackend {
    /// Creates a new `QemuBackend` invoking the specified QEMU binary name or path.
    pub fn new(qemu_binary: impl Into<String>) -> Self {
        Self {
            qemu_binary: qemu_binary.into(),
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns the number of VM instances currently tracked by this backend.
    pub async fn active_count(&self) -> usize {
        self.running.lock().await.len()
    }

    async fn spawn_and_wait_qmp(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
        caps: &QemuCapabilities,
        log_path: &Path,
    ) -> Result<Child, HypervisorError> {
        let args = build_qemu_args_with_caps(config, artifacts, caps)?;
        prepare_runtime_sockets(artifacts).await?;

        if let Some(parent) = log_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let stdout_log = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(log_path)?;
        let stderr_log = stdout_log.try_clone()?;

        info!(
            instance_id = %config.id,
            name = %config.name,
            gpu = ?artifacts.resolved_gpu,
            iso_boot = artifacts.boot_iso_path.is_some(),
            embedded_vnc = artifacts.vnc_socket_path.is_some(),
            instant_resume = artifacts.hibernate_resume_path.is_some(),
            webcam = ?artifacts.webcam_usb,
            adb_port = ?artifacts.adb_host_port,
            audio = ?caps.audio_driver,
            mic = config.enable_microphone,
            "launching QEMU Android VM"
        );

        let mut cmd = Command::new(&self.qemu_binary);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_log))
            .stderr(Stdio::from(stderr_log))
            .kill_on_drop(true);
        if artifacts.display_dbus_addr.is_none() && artifacts.vnc_socket_path.is_none() {
            inject_wayland_display_env(&mut cmd);
        }

        let mut child = cmd.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HypervisorError::BinaryNotFound {
                    binary: self.qemu_binary.clone(),
                }
            } else {
                HypervisorError::Io(err)
            }
        })?;

        let deadline = Instant::now() + QMP_READY_TIMEOUT;
        loop {
            if let Some(status) = child.try_wait()? {
                let tail = read_log_tail(log_path);
                let detail = if tail.is_empty() {
                    status.to_string()
                } else {
                    format!("{status}: {tail}")
                };
                return Err(HypervisorError::ExitedEarly {
                    status: detail,
                    log_path: log_path.to_path_buf(),
                });
            }

            if artifacts.qmp_socket_path.exists()
                && QmpClient::connect(&artifacts.qmp_socket_path).await.is_ok()
            {
                return Ok(child);
            }

            if Instant::now() >= deadline {
                let _ = child.kill().await;
                return Err(HypervisorError::StartupTimeout {
                    log_path: log_path.to_path_buf(),
                });
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
}

#[async_trait]
impl HypervisorBackend for QemuBackend {
    fn kind(&self) -> HypervisorKind {
        HypervisorKind::Qemu
    }

    async fn start(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
    ) -> Result<(), HypervisorError> {
        {
            let map = self.running.lock().await;
            if map.contains_key(&config.id) {
                return Err(HypervisorError::AlreadyRunning(config.id));
            }
        }

        verify_launch_files(artifacts)?;
        let mut effective_artifacts = artifacts.clone();
        check_adb_port_available(config.id, &mut effective_artifacts);
        let caps = probe_qemu_capabilities(&self.qemu_binary).await?;
        let log_path = effective_artifacts.userdata_disk_path.parent().map_or_else(
            || PathBuf::from("/tmp/cosmodroid-qemu.log"),
            |d| d.join("qemu.log"),
        );

        let child = if let Some(resume_path) = effective_artifacts.hibernate_resume_path.clone() {
            match self
                .try_instant_resume(config, &effective_artifacts, &caps, &log_path)
                .await
            {
                Ok(resumed_child) => {
                    if let Some(inst_dir) = resume_path.parent() {
                        crate::hibernate::clear_hibernate_state(inst_dir).await;
                    }
                    info!(instance_id = %config.id, "QEMU Instant Resume completed cleanly");
                    resumed_child
                }
                Err(err) => {
                    warn!(
                        instance_id = %config.id,
                        %err,
                        "Instant Resume state could not be restored; clearing state and falling back to cold boot"
                    );
                    if let Some(inst_dir) = resume_path.parent() {
                        crate::hibernate::clear_hibernate_state(inst_dir).await;
                    }
                    effective_artifacts.hibernate_resume_path = None;
                    self.spawn_and_wait_qmp(config, &effective_artifacts, &caps, &log_path)
                        .await?
                }
            }
        } else {
            self.spawn_and_wait_qmp(config, &effective_artifacts, &caps, &log_path)
                .await?
        };

        let mut map = self.running.lock().await;
        map.insert(
            config.id,
            RunningVm {
                child,
                qmp_socket: effective_artifacts.qmp_socket_path,
                vnc_socket: effective_artifacts.vnc_socket_path,
                qemu_log: log_path,
            },
        );
        Ok(())
    }

    async fn stop(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let mut vm = {
            let mut map = self.running.lock().await;
            map.remove(&instance_id)
                .ok_or(HypervisorError::NotRunning(instance_id))?
        };

        // 1. Try graceful ACPI shutdown over QMP first
        if let Ok(mut qmp) = QmpClient::connect(&vm.qmp_socket).await {
            let _ = qmp.system_powerdown().await;
            let deadline = Instant::now() + GRACEFUL_SHUTDOWN_TIMEOUT;
            while Instant::now() < deadline {
                if vm.child.try_wait()?.is_some() {
                    let _ = tokio::fs::remove_file(&vm.qmp_socket).await;
                    if let Some(vnc) = &vm.vnc_socket {
                        let _ = tokio::fs::remove_file(vnc).await;
                    }
                    return Ok(());
                }
                sleep(Duration::from_millis(150)).await;
            }
            warn!(%instance_id, "graceful ACPI powerdown timed out; sending QMP quit");
            let _ = qmp.quit().await;
        }

        // 2. Fallback to hard kill if QEMU is still alive
        if vm.child.try_wait()?.is_none() {
            let _ = vm.child.kill().await;
            let _ = vm.child.wait().await;
        }
        let _ = tokio::fs::remove_file(&vm.qmp_socket).await;
        if let Some(vnc) = &vm.vnc_socket {
            let _ = tokio::fs::remove_file(vnc).await;
        }
        let _ = &vm.qemu_log;
        Ok(())
    }

    async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let socket = {
            let map = self.running.lock().await;
            map.get(&instance_id)
                .map(|vm| vm.qmp_socket.clone())
                .ok_or(HypervisorError::NotRunning(instance_id))?
        };
        let mut qmp = QmpClient::connect(&socket).await?;
        qmp.pause().await?;
        Ok(())
    }

    async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let socket = {
            let map = self.running.lock().await;
            map.get(&instance_id)
                .map(|vm| vm.qmp_socket.clone())
                .ok_or(HypervisorError::NotRunning(instance_id))?
        };
        let mut qmp = QmpClient::connect(&socket).await?;
        qmp.resume().await?;
        Ok(())
    }

    async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError> {
        let socket = {
            let mut map = self.running.lock().await;
            let Some(vm) = map.get_mut(&instance_id) else {
                return Ok(InstanceState::Stopped);
            };
            if let Some(exit) = vm.child.try_wait()? {
                map.remove(&instance_id);
                return Ok(if exit.success() {
                    InstanceState::Stopped
                } else {
                    InstanceState::Failed
                });
            }
            vm.qmp_socket.clone()
        };

        match QmpClient::connect(&socket).await {
            Ok(mut qmp) => match qmp.query_status().await {
                Ok(status) if status.running => Ok(InstanceState::Running),
                Ok(status) if status.status == "paused" => Ok(InstanceState::Paused),
                Ok(_) => Ok(InstanceState::Starting),
                Err(_) => Ok(InstanceState::Running),
            },
            Err(_) => Ok(InstanceState::Starting),
        }
    }

    async fn pid(&self, instance_id: Uuid) -> Option<u32> {
        let map = self.running.lock().await;
        map.get(&instance_id).and_then(|vm| vm.child.id())
    }

    async fn hibernate(
        &self,
        instance_id: Uuid,
        target_state_path: &Path,
    ) -> Result<(), HypervisorError> {
        let socket = {
            let map = self.running.lock().await;
            map.get(&instance_id)
                .map(|vm| vm.qmp_socket.clone())
                .ok_or(HypervisorError::NotRunning(instance_id))?
        };
        if let Some(parent) = target_state_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut qmp = QmpClient::connect(&socket).await?;
        qmp.pause().await?;
        if let Err(err) = qmp.migrate_to_file(target_state_path).await {
            let _ = tokio::fs::remove_file(target_state_path).await;
            let _ = qmp.resume().await;
            return Err(HypervisorError::Qmp(err));
        }

        // Migration succeeded cleanly — gracefully terminate QEMU while preserving userdata & vmstate
        let _ = qmp.quit().await;
        let vm_opt = self.running.lock().await.remove(&instance_id);
        if let Some(mut vm) = vm_opt {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if vm.child.try_wait()?.is_some() {
                    break;
                }
                sleep(Duration::from_millis(80)).await;
            }
            if vm.child.try_wait()?.is_none() {
                let _ = vm.child.kill().await;
                let _ = vm.child.wait().await;
            }
            let _ = tokio::fs::remove_file(&vm.qmp_socket).await;
            if let Some(vnc) = &vm.vnc_socket {
                let _ = tokio::fs::remove_file(vnc).await;
            }
        }
        Ok(())
    }

    async fn set_live_webcam(
        &self,
        instance_id: Uuid,
        webcam_usb: Option<(u16, u16)>,
    ) -> Result<(), HypervisorError> {
        let Some(socket) = ({
            let map = self.running.lock().await;
            map.get(&instance_id).map(|vm| vm.qmp_socket.clone())
        }) else {
            return Ok(());
        };
        let mut qmp = QmpClient::connect(&socket).await?;
        let _ = qmp.unplug_usb_webcam().await;
        if let Some((vid, pid)) = webcam_usb {
            qmp.hotplug_usb_webcam(vid, pid).await?;
        }
        Ok(())
    }
}

impl QemuBackend {
    async fn try_instant_resume(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
        caps: &QemuCapabilities,
        log_path: &Path,
    ) -> Result<Child, HypervisorError> {
        let mut child = self
            .spawn_and_wait_qmp(config, artifacts, caps, log_path)
            .await?;
        let resume_res = async {
            let mut qmp = QmpClient::connect(&artifacts.qmp_socket_path).await?;
            qmp.wait_incoming_migrate().await?;
            qmp.resume().await?;
            Ok::<(), HypervisorError>(())
        }
        .await;
        if let Err(err) = resume_res {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(err);
        }
        Ok(child)
    }
}

fn check_adb_port_available(instance_id: Uuid, artifacts: &mut LaunchArtifacts) {
    if let Some(port) = artifacts.adb_host_port
        && std::net::TcpListener::bind(("127.0.0.1", port)).is_err()
    {
        warn!(
            port,
            %instance_id,
            "local ADB hostfwd port is already in use; launching VM without ADB port forwarding"
        );
        artifacts.adb_host_port = None;
    }
}

async fn prepare_runtime_sockets(artifacts: &LaunchArtifacts) -> Result<(), HypervisorError> {
    if let Some(parent) = artifacts.qmp_socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if artifacts.qmp_socket_path.exists() {
        let _ = tokio::fs::remove_file(&artifacts.qmp_socket_path).await;
    }
    if let Some(vnc_sock) = &artifacts.vnc_socket_path {
        if let Some(parent) = vnc_sock.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if vnc_sock.exists() {
            let _ = tokio::fs::remove_file(vnc_sock).await;
        }
    }
    if let Some(dbus_sock) = artifacts
        .display_dbus_addr
        .as_deref()
        .and_then(|addr| addr.strip_prefix("unix:path="))
    {
        let sock_path = Path::new(dbus_sock);
        if let Some(parent) = sock_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if sock_path.exists() {
            let _ = tokio::fs::remove_file(sock_path).await;
        }
    }
    Ok(())
}

pub(crate) fn verify_launch_files(artifacts: &LaunchArtifacts) -> Result<(), HypervisorError> {
    if let Some(iso_path) = &artifacts.boot_iso_path {
        for (label, path) in [
            ("boot_iso", iso_path),
            ("userdata.qcow2", &artifacts.userdata_disk_path),
        ] {
            if !path.is_file() {
                return Err(HypervisorError::MissingArtifact {
                    role: label.into(),
                    path: path.clone(),
                });
            }
        }
        return Ok(());
    }

    for (label, path) in [
        ("kernel", &artifacts.kernel_path),
        ("initrd", &artifacts.initrd_path),
        ("system.erofs", &artifacts.system_erofs_path),
        ("vendor.erofs", &artifacts.vendor_erofs_path),
        ("userdata.qcow2", &artifacts.userdata_disk_path),
    ] {
        if !path.is_file() {
            return Err(HypervisorError::MissingArtifact {
                role: label.into(),
                path: path.clone(),
            });
        }
    }
    for overlay in &artifacts.overlay_erofs_mounts {
        if !overlay.path.is_file() {
            return Err(HypervisorError::MissingArtifact {
                role: format!("overlay:{}", overlay.id),
                path: overlay.path.clone(),
            });
        }
    }
    Ok(())
}

/// Builds the shared Android guest kernel command line including display mode, Eco/FPS cap,
/// device spoofing identity, and active read-only `EROFS` overlay list.
pub(crate) fn build_android_kernel_cmdline(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) -> String {
    let mut cmdline = format!(
        "console=ttyS0 androidboot.hardware=cosmodroid androidboot.selinux=permissive cosmodroid.dpi={} cosmodroid.width={} cosmodroid.height={} cosmodroid.refresh_hz={} cosmodroid.fps_limit={} cosmodroid.brand={} cosmodroid.model={} cosmodroid.manufacturer={} cosmodroid.device={}",
        config.display.dpi,
        config.display.width,
        config.display.height,
        config.display.refresh_rate_hz,
        config.effective_fps_cap(),
        sanitize_cmdline_token(&config.device_profile.brand),
        sanitize_cmdline_token(&config.device_profile.model),
        sanitize_cmdline_token(&config.device_profile.manufacturer),
        sanitize_cmdline_token(&config.device_profile.device_codename),
    );
    if !artifacts.overlay_erofs_mounts.is_empty() {
        let ids: Vec<&str> = artifacts
            .overlay_erofs_mounts
            .iter()
            .map(|o| o.id.as_str())
            .collect();
        cmdline.push_str(" androidboot.cosmodroid.overlays=");
        cmdline.push_str(&ids.join(","));
    }
    cmdline
}

/// Constructs a hardened, GPU-accelerated `qemu-system-x86_64` command-line argument list
/// for either a bootable `x86_64` Android `.iso` image or a read-only `EROFS` + `CoW` `userdata` guest.
pub fn build_qemu_args(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) -> Result<Vec<String>, HypervisorError> {
    build_qemu_args_with_caps(config, artifacts, &QemuCapabilities::assumed_full())
}

fn build_qemu_args_with_caps(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
    caps: &QemuCapabilities,
) -> Result<Vec<String>, HypervisorError> {
    config
        .validate()
        .map_err(|e| HypervisorError::InvalidConfig(e.to_string()))?;

    if let Some(iso_path) = &artifacts.boot_iso_path {
        return build_iso_qemu_args(config, artifacts, iso_path, caps);
    }

    let cmdline = build_android_kernel_cmdline(config, artifacts);

    let mut args = vec![
        "-name".into(),
        format!("cosmodroid-{}", config.id),
        "-machine".into(),
        "q35,accel=kvm,memory-backend=mem".into(),
        "-cpu".into(),
        "host".into(),
        "-smp".into(),
        config.resources.vcpus.to_string(),
        "-m".into(),
        format!("{}M", config.resources.memory_mib),
        "-object".into(),
        format!(
            "memory-backend-memfd,id=mem,size={}M,share=on",
            config.resources.memory_mib
        ),
        "-kernel".into(),
        artifacts.kernel_path.display().to_string(),
        "-initrd".into(),
        artifacts.initrd_path.display().to_string(),
        "-append".into(),
        cmdline,
        "-drive".into(),
        format!(
            "file={},format=raw,if=virtio,readonly=on",
            artifacts.system_erofs_path.display()
        ),
        "-drive".into(),
        format!(
            "file={},format=raw,if=virtio,readonly=on",
            artifacts.vendor_erofs_path.display()
        ),
        "-drive".into(),
        format!(
            "file={},format=qcow2,if=virtio,discard=unmap",
            artifacts.userdata_disk_path.display()
        ),
    ];

    for overlay in &artifacts.overlay_erofs_mounts {
        args.push("-drive".into());
        args.push(format!(
            "file={},format=raw,if=virtio,readonly=on",
            overlay.path.display()
        ));
    }

    if caps.vhost_vsock_accessible {
        args.push("-device".into());
        args.push(format!("vhost-vsock-pci,guest-cid={}", config.vsock_cid));
    } else {
        warn!("skipping vhost-vsock-pci because /dev/vhost-vsock is not accessible");
    }

    args.extend([
        "-device".into(),
        "virtio-keyboard-pci".into(),
        "-device".into(),
        "virtio-tablet-pci".into(),
        "-qmp".into(),
        format!(
            "unix:{},server=on,wait=off",
            artifacts.qmp_socket_path.display()
        ),
        "-nodefaults".into(),
    ]);

    push_erofs_gpu_and_display_args(&mut args, config, artifacts, caps)?;
    push_audio_net_fs_args(&mut args, config, artifacts, caps, false);

    Ok(args)
}

fn build_iso_qemu_args(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
    iso_path: &Path,
    caps: &QemuCapabilities,
) -> Result<Vec<String>, HypervisorError> {
    let mut args = vec![
        "-name".into(),
        format!("CosmoDroid - {}", config.name),
        "-machine".into(),
        "q35,accel=kvm,memory-backend=mem".into(),
        "-cpu".into(),
        "host".into(),
        "-smp".into(),
        config.resources.vcpus.to_string(),
        "-m".into(),
        format!("{}M", config.resources.memory_mib),
        "-object".into(),
        format!(
            "memory-backend-memfd,id=mem,size={}M,share=on",
            config.resources.memory_mib
        ),
        "-drive".into(),
        format!("file={},media=cdrom,readonly=on", iso_path.display()),
        "-drive".into(),
        format!(
            "file={},format=qcow2,if=virtio,discard=unmap",
            artifacts.userdata_disk_path.display()
        ),
        "-boot".into(),
        "order=cd,menu=on".into(),
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-tablet".into(),
        "-device".into(),
        "usb-kbd".into(),
        "-qmp".into(),
        format!(
            "unix:{},server=on,wait=off",
            artifacts.qmp_socket_path.display()
        ),
        "-nodefaults".into(),
    ];

    if caps.vhost_vsock_accessible {
        args.push("-device".into());
        args.push(format!("vhost-vsock-pci,guest-cid={}", config.vsock_cid));
    }

    push_iso_gpu_and_display_args(&mut args, config, artifacts, caps)?;
    push_audio_net_fs_args(&mut args, config, artifacts, caps, true);
    Ok(args)
}

struct ResolvedDisplay {
    display_arg: String,
    vnc_arg: Option<String>,
    gl_enabled: bool,
}

fn push_iso_gpu_and_display_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
    caps: &QemuCapabilities,
) -> Result<(), HypervisorError> {
    let want_gl = artifacts.resolved_gpu != GpuBackend::SwiftShader && caps.has_virtio_vga_gl;
    let resolved = resolve_display_mode(artifacts, caps, want_gl)?;

    args.push("-device".into());
    if want_gl && resolved.gl_enabled {
        args.push(format!(
            "virtio-vga-gl,xres={},yres={}",
            config.display.width, config.display.height
        ));
    } else {
        args.push(format!(
            "virtio-vga,xres={},yres={}",
            config.display.width, config.display.height
        ));
    }

    args.push("-display".into());
    args.push(resolved.display_arg);
    if let Some(vnc_arg) = resolved.vnc_arg {
        args.push("-vnc".into());
        args.push(vnc_arg);
    }
    Ok(())
}

fn push_erofs_gpu_and_display_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
    caps: &QemuCapabilities,
) -> Result<(), HypervisorError> {
    let gpu = match artifacts.resolved_gpu {
        GpuBackend::Auto => GpuBackend::Virgl,
        other => other,
    };
    let hostmem_gib = (config.resources.gpu_hostmem_mib / 1024).max(1);
    let want_gl = gpu != GpuBackend::SwiftShader;
    let resolved = resolve_display_mode(artifacts, caps, want_gl)?;

    args.push("-device".into());
    if resolved.gl_enabled {
        match gpu {
            GpuBackend::Venus if caps.has_venus => args.push(format!(
                "virtio-gpu-gl-pci,blob=true,hostmem={hostmem_gib}G,venus=true,xres={},yres={}",
                config.display.width, config.display.height
            )),
            GpuBackend::Gfxstream if caps.has_rutabaga => args.push(format!(
                "virtio-gpu-rutabaga,gfxstream-vulkan=on,hostmem={hostmem_gib}G,xres={},yres={}",
                config.display.width, config.display.height
            )),
            GpuBackend::Venus | GpuBackend::Gfxstream | GpuBackend::Virgl => args.push(format!(
                "virtio-gpu-gl-pci,blob=true,hostmem={hostmem_gib}G,xres={},yres={}",
                config.display.width, config.display.height
            )),
            GpuBackend::SwiftShader | GpuBackend::Auto => args.push(format!(
                "virtio-gpu-pci,xres={},yres={}",
                config.display.width, config.display.height
            )),
        }
    } else {
        args.push(format!(
            "virtio-gpu-pci,xres={},yres={}",
            config.display.width, config.display.height
        ));
    }

    args.push("-display".into());
    args.push(resolved.display_arg);
    if let Some(vnc_arg) = resolved.vnc_arg {
        args.push("-vnc".into());
        args.push(vnc_arg);
    }
    Ok(())
}

fn resolve_display_mode(
    artifacts: &LaunchArtifacts,
    caps: &QemuCapabilities,
    want_gl: bool,
) -> Result<ResolvedDisplay, HypervisorError> {
    if let Some(addr) = &artifacts.display_dbus_addr
        && caps.has_dbus_display
    {
        let gl_enabled = want_gl && caps.has_dri_render_node;
        return Ok(ResolvedDisplay {
            display_arg: if gl_enabled {
                format!("dbus,addr={addr},gl=on")
            } else {
                format!("dbus,addr={addr}")
            },
            vnc_arg: None,
            gl_enabled,
        });
    }
    if let Some(vnc_sock) = &artifacts.vnc_socket_path {
        let gl_enabled = want_gl && caps.has_egl_headless && caps.has_dri_render_node;
        return Ok(ResolvedDisplay {
            display_arg: if gl_enabled {
                "egl-headless".into()
            } else {
                "none".into()
            },
            vnc_arg: Some(format!("unix:{},share=force-shared", vnc_sock.display())),
            gl_enabled,
        });
    }
    if caps.has_gtk {
        return Ok(ResolvedDisplay {
            display_arg: if want_gl {
                "gtk,gl=on".into()
            } else {
                "gtk".into()
            },
            vnc_arg: None,
            gl_enabled: want_gl,
        });
    }
    if caps.has_sdl {
        return Ok(ResolvedDisplay {
            display_arg: if want_gl {
                "sdl,gl=on".into()
            } else {
                "sdl".into()
            },
            vnc_arg: None,
            gl_enabled: want_gl,
        });
    }
    Err(HypervisorError::InvalidConfig(
        "QEMU GUI display backend (gtk/sdl) is not installed; run `sudo apt install qemu-system-gui`"
            .into(),
    ))
}

fn push_audio_net_fs_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
    caps: &QemuCapabilities,
    iso_mode: bool,
) {
    if config.enable_audio
        && let Some(driver) = caps.audio_driver
    {
        args.push("-audiodev".into());
        let audiodev_arg = if driver == "pipewire" {
            if config.enable_microphone {
                "pipewire,id=snd0,out.mixing-engine=on,out.frequency=48000,out.channels=2,in.mixing-engine=on,in.frequency=48000,in.channels=1".to_string()
            } else {
                "pipewire,id=snd0,out.mixing-engine=on,out.frequency=48000,out.channels=2"
                    .to_string()
            }
        } else {
            format!("{driver},id=snd0")
        };
        args.push(audiodev_arg);

        if iso_mode {
            args.push("-device".into());
            args.push("intel-hda".into());
            args.push("-device".into());
            args.push(if config.enable_microphone {
                "hda-duplex,audiodev=snd0".into()
            } else {
                "hda-output,audiodev=snd0".into()
            });
        } else {
            args.push("-device".into());
            args.push(if config.enable_microphone {
                "virtio-sound-pci,audiodev=snd0,streams=2".into()
            } else {
                "virtio-sound-pci,audiodev=snd0,streams=1".into()
            });
        }
    }

    if let Some((vendor_id, product_id)) = artifacts.webcam_usb
        && caps.has_usb_host
    {
        if !iso_mode {
            args.push("-device".into());
            args.push("qemu-xhci".into());
        }
        args.push("-device".into());
        args.push(format!(
            "usb-host,id=cosmodroid-cam0,vendorid=0x{vendor_id:04x},productid=0x{product_id:04x}"
        ));
    }

    if !iso_mode
        && let Some(fs_sock) = &artifacts.virtiofs_socket_path
        && config.enable_shared_folder
    {
        args.push("-chardev".into());
        args.push(format!("socket,id=charfs0,path={}", fs_sock.display()));
        args.push("-device".into());
        args.push("vhost-user-fs-pci,chardev=charfs0,tag=cosmodroid_share".into());
    }

    if let Some(passt_sock) = &artifacts.passt_socket_path {
        args.push("-netdev".into());
        args.push(format!(
            "stream,id=net0,server=off,addr.type=unix,addr.path={}",
            passt_sock.display()
        ));
    } else if let Some(adb_port) = artifacts.adb_host_port {
        args.push("-netdev".into());
        args.push(format!(
            "user,id=net0,hostfwd=tcp:127.0.0.1:{adb_port}-:5555"
        ));
    } else {
        args.push("-netdev".into());
        args.push("user,id=net0".into());
    }
    args.push("-device".into());
    args.push("virtio-net-pci,netdev=net0".into());

    if let Some(resume_path) = &artifacts.hibernate_resume_path {
        args.push("-incoming".into());
        args.push(format!("file:{}", resume_path.display()));
    }
}

async fn probe_qemu_capabilities(qemu_binary: &str) -> Result<QemuCapabilities, HypervisorError> {
    let display_out = run_qemu_probe(qemu_binary, &["-display", "help"]).await?;
    let audio_out = run_qemu_probe(qemu_binary, &["-audiodev", "help"])
        .await
        .unwrap_or_default();
    let device_out = run_qemu_probe(qemu_binary, &["-device", "help"])
        .await
        .unwrap_or_default();
    let gl_dev_out = run_qemu_probe(qemu_binary, &["-device", "virtio-gpu-gl-pci,help"])
        .await
        .unwrap_or_default();

    let has_line = |text: &str, token: &str| text.lines().any(|l| l.trim() == token);
    let audio_driver = ["pipewire", "pa", "alsa", "sdl"]
        .into_iter()
        .find(|drv| has_line(&audio_out, drv));

    let vhost_vsock_accessible = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/vhost-vsock")
        .is_ok();

    Ok(QemuCapabilities {
        has_gtk: has_line(&display_out, "gtk"),
        has_sdl: has_line(&display_out, "sdl"),
        has_dbus_display: has_line(&display_out, "dbus"),
        has_egl_headless: has_line(&display_out, "egl-headless"),
        has_dri_render_node: has_accessible_dri_render_node(),
        has_virtio_vga_gl: device_out.contains("\"virtio-vga-gl\""),
        has_venus: gl_dev_out.contains("venus="),
        has_rutabaga: device_out.contains("\"virtio-gpu-rutabaga\""),
        has_usb_host: device_out.contains("\"usb-host\""),
        audio_driver,
        vhost_vsock_accessible,
    })
}

fn has_accessible_dri_render_node() -> bool {
    let Ok(entries) = std::fs::read_dir("/dev/dri") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with("renderD"))
            && OpenOptions::new()
                .read(true)
                .write(true)
                .open(entry.path())
                .is_ok()
        {
            return true;
        }
    }
    false
}

async fn run_qemu_probe(qemu_binary: &str, args: &[&str]) -> Result<String, HypervisorError> {
    let output = Command::new(qemu_binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HypervisorError::BinaryNotFound {
                    binary: qemu_binary.to_string(),
                }
            } else {
                HypervisorError::Io(err)
            }
        })?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        combined.push('\n');
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(combined)
}

fn inject_wayland_display_env(cmd: &mut Command) {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
        return;
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(detect_xdg_runtime_dir_from_proc);
    if let Some(dir) = runtime_dir {
        cmd.env("XDG_RUNTIME_DIR", &dir);
        for candidate in ["wayland-1", "wayland-0", "wayland-2"] {
            let sock = dir.join(candidate);
            if StdUnixStream::connect(&sock).is_ok() {
                cmd.env("WAYLAND_DISPLAY", candidate);
                info!(
                    wayland_display = candidate,
                    runtime_dir = %dir.display(),
                    "auto-detected active Wayland socket for QEMU window"
                );
                return;
            }
        }
    }
}

fn detect_xdg_runtime_dir_from_proc() -> Option<PathBuf> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let uid = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?;
    let path = PathBuf::from(format!("/run/user/{uid}"));
    path.is_dir().then_some(path)
}

fn read_log_tail(path: &Path) -> String {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let start = lines.len().saturating_sub(3);
    lines[start..].join(" | ")
}

fn sanitize_cmdline_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "cosmodroid".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_artifacts(gpu: GpuBackend) -> LaunchArtifacts {
        LaunchArtifacts {
            kernel_path: PathBuf::from("/images/vmlinuz"),
            initrd_path: PathBuf::from("/images/initrd.img"),
            system_erofs_path: PathBuf::from("/images/system.erofs"),
            vendor_erofs_path: PathBuf::from("/images/vendor.erofs"),
            boot_iso_path: None,
            userdata_disk_path: PathBuf::from("/instances/1/userdata.qcow2"),
            overlay_erofs_mounts: Vec::new(),
            qmp_socket_path: PathBuf::from("/run/cosmodroid/qmp-1.sock"),
            display_dbus_addr: Some("unix:path=/run/cosmodroid/display-1.sock".into()),
            vnc_socket_path: None,
            adb_host_port: None,
            virtiofs_socket_path: Some(PathBuf::from("/run/cosmodroid/fs-1.sock")),
            passt_socket_path: None,
            hibernate_resume_path: None,
            webcam_usb: None,
            resolved_gpu: gpu,
        }
    }

    #[test]
    fn qemu_args_enable_venus_virtiofs_and_readonly_erofs() {
        let cfg = InstanceConfig::new_default("Gaming", "aosp-15", 10);
        let args = build_qemu_args(&cfg, &sample_artifacts(GpuBackend::Venus)).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("accel=kvm"));
        assert!(joined.contains("venus=true"));
        assert!(joined.contains("system.erofs,format=raw,if=virtio,readonly=on"));
        assert!(joined.contains("vhost-vsock-pci,guest-cid=10"));
        assert!(joined.contains("pipewire,id=snd0"));
        assert!(joined.contains("in.frequency=48000"));
        assert!(joined.contains("virtio-sound-pci,audiodev=snd0,streams=2"));
        assert!(joined.contains("vhost-user-fs-pci,chardev=charfs0,tag=cosmodroid_share"));
        assert!(joined.contains("dbus,addr=unix:path=/run/cosmodroid/display-1.sock,gl=on"));
        assert!(joined.contains("cosmodroid.brand=asus"));
        assert!(joined.contains("cosmodroid.model=ASUS_AI2501"));
    }

    #[test]
    fn qemu_args_inject_sanitized_device_profile_boot_properties() {
        let mut cfg = InstanceConfig::new_default("Pixel Profile", "aosp-15", 15);
        cfg.device_profile = cosmodroid_core::DeviceProfile::pixel_9_pro();
        let args = build_qemu_args(&cfg, &sample_artifacts(GpuBackend::Venus)).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("cosmodroid.brand=google"));
        assert!(joined.contains("cosmodroid.model=Pixel_9_Pro"));
        assert!(joined.contains("cosmodroid.manufacturer=Google"));
        assert!(joined.contains("cosmodroid.device=caiman"));
        assert!(joined.contains("cosmodroid.refresh_hz=120"));
    }

    #[test]
    fn qemu_args_attach_readonly_erofs_overlays_and_cmdline_list() {
        let cfg = InstanceConfig::new_default("MicroG Gaming", "aosp-15", 14);
        let mut artifacts = sample_artifacts(GpuBackend::Venus);
        artifacts.overlay_erofs_mounts = vec![
            crate::OverlayMount {
                id: "microg-0.3.6".into(),
                path: PathBuf::from("/overlays/microg-0.3.6.erofs"),
            },
            crate::OverlayMount {
                id: "arm-translator".into(),
                path: PathBuf::from("/overlays/arm-translator.erofs"),
            },
        ];

        let args = build_qemu_args(&cfg, &artifacts).unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("androidboot.cosmodroid.overlays=microg-0.3.6,arm-translator"));
        assert!(
            joined.contains("file=/overlays/microg-0.3.6.erofs,format=raw,if=virtio,readonly=on")
        );
        assert!(
            joined.contains("file=/overlays/arm-translator.erofs,format=raw,if=virtio,readonly=on")
        );
    }

    #[test]
    fn qemu_args_enable_gfxstream_and_passt_stream_network() {
        let cfg = InstanceConfig::new_default("NVIDIA Gaming", "aosp-15", 12);
        let mut artifacts = sample_artifacts(GpuBackend::Gfxstream);
        artifacts.passt_socket_path = Some(PathBuf::from("/run/cosmodroid/passt-12.sock"));
        let args = build_qemu_args(&cfg, &artifacts).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("virtio-gpu-rutabaga,gfxstream-vulkan=on"));
        assert!(joined.contains("stream,id=net0,server=off,addr.type=unix"));
    }

    #[test]
    fn qemu_iso_boot_uses_virtio_vga_gl_native_gtk_display_and_usb_input() {
        let cfg = InstanceConfig::new_default("Bliss Gaming", "bliss-os-16-x86_64", 16);
        let mut artifacts = sample_artifacts(GpuBackend::Virgl);
        artifacts.boot_iso_path = Some(PathBuf::from("/images/Bliss-v16.9.7.iso"));
        artifacts.display_dbus_addr = None;

        let args = build_qemu_args(&cfg, &artifacts).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("file=/images/Bliss-v16.9.7.iso,media=cdrom,readonly=on"));
        assert!(joined.contains("-boot order=cd,menu=on"));
        assert!(joined.contains("virtio-vga-gl,xres=1920,yres=1080"));
        assert!(joined.contains("-display gtk,gl=on"));
        assert!(joined.contains("usb-tablet"));
        assert!(joined.contains("intel-hda"));
        assert!(joined.contains("hda-duplex,audiodev=snd0"));
        assert!(!joined.contains("-kernel"));
    }

    #[test]
    fn qemu_iso_boot_falls_back_to_sdl_non_gl_when_gtk_and_virgl_absent() {
        let cfg = InstanceConfig::new_default("Fallback ISO", "bliss-os-16-x86_64", 17);
        let mut artifacts = sample_artifacts(GpuBackend::SwiftShader);
        artifacts.boot_iso_path = Some(PathBuf::from("/images/Bliss.iso"));
        artifacts.display_dbus_addr = None;
        let limited = QemuCapabilities {
            has_gtk: false,
            has_sdl: true,
            has_dbus_display: false,
            has_egl_headless: false,
            has_dri_render_node: false,
            has_virtio_vga_gl: false,
            has_venus: false,
            has_rutabaga: false,
            has_usb_host: false,
            audio_driver: Some("pa"),
            vhost_vsock_accessible: false,
        };

        let args = build_qemu_args_with_caps(&cfg, &artifacts, &limited).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("virtio-vga,xres=1920,yres=1080"));
        assert!(joined.contains("-display sdl"));
        assert!(!joined.contains("gl=on"));
        assert!(joined.contains("pa,id=snd0"));
        assert!(!joined.contains("vhost-vsock-pci"));
    }

    #[test]
    fn qemu_iso_boot_embedded_vnc_uses_egl_headless_and_adb_hostfwd() {
        let cfg = InstanceConfig::new_default("Embedded Bliss", "bliss-os-16-x86_64", 10);
        let mut artifacts = sample_artifacts(GpuBackend::Virgl);
        artifacts.boot_iso_path = Some(PathBuf::from("/images/Bliss-v16.9.7.iso"));
        artifacts.display_dbus_addr = None;
        artifacts.vnc_socket_path = Some(PathBuf::from("/run/cosmodroid/vnc-1.sock"));
        artifacts.adb_host_port = Some(5555);

        let args = build_qemu_args(&cfg, &artifacts).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("virtio-vga-gl,xres=1920,yres=1080"));
        assert!(joined.contains("-display egl-headless"));
        assert!(joined.contains("-vnc unix:/run/cosmodroid/vnc-1.sock,share=force-shared"));
        assert!(joined.contains("user,id=net0,hostfwd=tcp:127.0.0.1:5555-:5555"));
        assert!(!joined.contains("-display gtk"));
        assert!(!joined.contains("-display sdl"));
    }

    #[test]
    fn qemu_iso_boot_embedded_vnc_falls_back_to_display_none_without_egl_headless() {
        let cfg = InstanceConfig::new_default("Software Embedded", "bliss-os-16-x86_64", 11);
        let mut artifacts = sample_artifacts(GpuBackend::Virgl);
        artifacts.boot_iso_path = Some(PathBuf::from("/images/Bliss.iso"));
        artifacts.display_dbus_addr = None;
        artifacts.vnc_socket_path = Some(PathBuf::from("/run/cosmodroid/vnc-2.sock"));
        artifacts.adb_host_port = Some(5556);
        let no_egl = QemuCapabilities {
            has_gtk: false,
            has_sdl: false,
            has_dbus_display: false,
            has_egl_headless: false,
            has_dri_render_node: false,
            has_virtio_vga_gl: true,
            has_venus: false,
            has_rutabaga: false,
            has_usb_host: false,
            audio_driver: None,
            vhost_vsock_accessible: false,
        };

        let args = build_qemu_args_with_caps(&cfg, &artifacts, &no_egl).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("virtio-vga,xres=1920,yres=1080"));
        assert!(joined.contains("-display none"));
        assert!(joined.contains("-vnc unix:/run/cosmodroid/vnc-2.sock,share=force-shared"));
        assert!(joined.contains("user,id=net0,hostfwd=tcp:127.0.0.1:5556-:5555"));
    }

    #[test]
    fn qemu_args_support_instant_resume_usb_webcam_and_mic_privacy_toggle() {
        let mut cfg = InstanceConfig::new_default("Cam & Resume", "bliss-os-16-x86_64", 12);
        cfg.enable_microphone = false;
        let mut artifacts = sample_artifacts(GpuBackend::Virgl);
        artifacts.boot_iso_path = Some(PathBuf::from("/images/Bliss.iso"));
        artifacts.display_dbus_addr = None;
        artifacts.vnc_socket_path = Some(PathBuf::from("/run/cosmodroid/vnc-12.sock"));
        artifacts.webcam_usb = Some((0x046d, 0x0825));
        artifacts.hibernate_resume_path = Some(PathBuf::from("/instances/1/resume.vmstate"));

        let args = build_qemu_args(&cfg, &artifacts).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("hda-output,audiodev=snd0"));
        assert!(!joined.contains("in.frequency=48000"));
        assert!(joined.contains("usb-host,id=cosmodroid-cam0,vendorid=0x046d,productid=0x0825"));
        assert!(joined.contains("-incoming file:/instances/1/resume.vmstate"));
    }

    #[tokio::test]
    async fn qemu_backend_reports_stopped_for_unknown_instance() {
        let backend = QemuBackend::default();
        assert_eq!(
            backend.state(Uuid::new_v4()).await.unwrap(),
            InstanceState::Stopped
        );
        assert_eq!(backend.active_count().await, 0);
    }
}
