//! Real `QEMU 9.2+` / KVM implementation of [`HypervisorBackend`] with `QMP` lifecycle control.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::PathBuf;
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
    qemu_log: PathBuf,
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
        let args = build_qemu_args(config, artifacts)?;

        if let Some(parent) = artifacts.qmp_socket_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if artifacts.qmp_socket_path.exists() {
            let _ = tokio::fs::remove_file(&artifacts.qmp_socket_path).await;
        }

        let log_path = artifacts.userdata_disk_path.parent().map_or_else(
            || PathBuf::from("/tmp/cosmodroid-qemu.log"),
            |d| d.join("qemu.log"),
        );
        if let Some(parent) = log_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let stdout_log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        let stderr_log = stdout_log.try_clone()?;

        info!(
            instance_id = %config.id,
            name = %config.name,
            gpu = ?artifacts.resolved_gpu,
            "launching QEMU Android VM"
        );

        let mut child = Command::new(&self.qemu_binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_log))
            .stderr(Stdio::from(stderr_log))
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    HypervisorError::BinaryNotFound {
                        binary: self.qemu_binary.clone(),
                    }
                } else {
                    HypervisorError::Io(err)
                }
            })?;

        // Wait until QMP responds or detect early QEMU exit
        let deadline = Instant::now() + QMP_READY_TIMEOUT;
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(HypervisorError::ExitedEarly {
                    status: status.to_string(),
                    log_path,
                });
            }

            if artifacts.qmp_socket_path.exists()
                && QmpClient::connect(&artifacts.qmp_socket_path).await.is_ok()
            {
                break;
            }

            if Instant::now() >= deadline {
                let _ = child.kill().await;
                return Err(HypervisorError::StartupTimeout { log_path });
            }
            sleep(Duration::from_millis(100)).await;
        }

        let mut map = self.running.lock().await;
        map.insert(
            config.id,
            RunningVm {
                child,
                qmp_socket: artifacts.qmp_socket_path.clone(),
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
}

pub(crate) fn verify_launch_files(artifacts: &LaunchArtifacts) -> Result<(), HypervisorError> {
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
/// for a read-only `EROFS` + `CoW` `userdata` Android guest.
pub fn build_qemu_args(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) -> Result<Vec<String>, HypervisorError> {
    config
        .validate()
        .map_err(|e| HypervisorError::InvalidConfig(e.to_string()))?;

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

    args.extend([
        "-device".into(),
        format!("vhost-vsock-pci,guest-cid={}", config.vsock_cid),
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

    push_gpu_and_display_args(&mut args, config, artifacts);
    push_audio_net_fs_args(&mut args, config, artifacts);

    Ok(args)
}

fn push_gpu_and_display_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) {
    let gpu = match artifacts.resolved_gpu {
        GpuBackend::Auto => GpuBackend::Virgl,
        other => other,
    };
    let hostmem_gib = (config.resources.gpu_hostmem_mib / 1024).max(1);

    args.push("-device".into());
    match gpu {
        GpuBackend::Venus => args.push(format!(
            "virtio-gpu-gl-pci,blob=true,hostmem={hostmem_gib}G,venus=true,xres={},yres={}",
            config.display.width, config.display.height
        )),
        GpuBackend::Gfxstream => args.push(format!(
            "virtio-gpu-rutabaga,gfxstream-vulkan=on,hostmem={hostmem_gib}G,xres={},yres={}",
            config.display.width, config.display.height
        )),
        GpuBackend::Virgl => args.push(format!(
            "virtio-gpu-gl-pci,blob=true,hostmem={hostmem_gib}G,xres={},yres={}",
            config.display.width, config.display.height
        )),
        GpuBackend::SwiftShader | GpuBackend::Auto => args.push(format!(
            "virtio-gpu-pci,xres={},yres={}",
            config.display.width, config.display.height
        )),
    }

    args.push("-display".into());
    if let Some(addr) = &artifacts.display_dbus_addr {
        args.push(format!("dbus,addr={addr},gl=on"));
    } else {
        args.push("egl-headless".into());
    }
}

fn push_audio_net_fs_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) {
    if config.enable_audio {
        args.push("-audiodev".into());
        args.push("pipewire,id=snd0".into());
        args.push("-device".into());
        args.push("virtio-sound-pci,audiodev=snd0".into());
    }

    if let Some(fs_sock) = &artifacts.virtiofs_socket_path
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
    } else {
        args.push("-netdev".into());
        args.push("user,id=net0".into());
    }
    args.push("-device".into());
    args.push("virtio-net-pci,netdev=net0".into());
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
            userdata_disk_path: PathBuf::from("/instances/1/userdata.qcow2"),
            overlay_erofs_mounts: Vec::new(),
            qmp_socket_path: PathBuf::from("/run/cosmodroid/qmp-1.sock"),
            display_dbus_addr: Some("unix:path=/run/cosmodroid/display-1.sock".into()),
            virtiofs_socket_path: Some(PathBuf::from("/run/cosmodroid/fs-1.sock")),
            passt_socket_path: None,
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
