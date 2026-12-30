//! Rust-based `crosvm` / KVM implementation of [`HypervisorBackend`] with `gfxstream` & Venus
//! 3D acceleration and `crosvm` control-socket (`suspend`/`resume`/`stop`) lifecycle management.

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

use crate::qemu::{build_android_kernel_cmdline, verify_launch_files};
use crate::{HypervisorBackend, HypervisorError, LaunchArtifacts};

const CONTROL_READY_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(6);

struct RunningCrosvmVm {
    child: Child,
    control_socket: PathBuf,
    paused: bool,
}

/// Manages active `crosvm` VM processes using per-instance Unix control sockets.
#[derive(Clone)]
pub struct CrosvmBackend {
    crosvm_binary: String,
    running: Arc<Mutex<HashMap<Uuid, RunningCrosvmVm>>>,
}

impl Default for CrosvmBackend {
    fn default() -> Self {
        Self::new("crosvm")
    }
}

impl CrosvmBackend {
    /// Creates a new `CrosvmBackend` invoking the specified `crosvm` binary name or path.
    pub fn new(crosvm_binary: impl Into<String>) -> Self {
        Self {
            crosvm_binary: crosvm_binary.into(),
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns the number of `crosvm` instances currently tracked by this backend.
    pub async fn active_count(&self) -> usize {
        self.running.lock().await.len()
    }

    async fn run_control_command(
        &self,
        subcommand: &str,
        socket_path: &PathBuf,
    ) -> Result<(), HypervisorError> {
        let output = Command::new(&self.crosvm_binary)
            .arg(subcommand)
            .arg(socket_path)
            .output()
            .await
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    HypervisorError::BinaryNotFound {
                        binary: self.crosvm_binary.clone(),
                    }
                } else {
                    HypervisorError::Io(err)
                }
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(HypervisorError::DiskOperation(format!(
                "crosvm {subcommand} failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl HypervisorBackend for CrosvmBackend {
    fn kind(&self) -> HypervisorKind {
        HypervisorKind::Crosvm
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
        let args = build_crosvm_args(config, artifacts)?;

        if let Some(parent) = artifacts.qmp_socket_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if artifacts.qmp_socket_path.exists() {
            let _ = tokio::fs::remove_file(&artifacts.qmp_socket_path).await;
        }

        let log_path = artifacts.userdata_disk_path.parent().map_or_else(
            || PathBuf::from("/tmp/cosmodroid-crosvm.log"),
            |d| d.join("crosvm.log"),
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
            "launching crosvm Android VM"
        );

        let mut child = Command::new(&self.crosvm_binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_log))
            .stderr(Stdio::from(stderr_log))
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    HypervisorError::BinaryNotFound {
                        binary: self.crosvm_binary.clone(),
                    }
                } else {
                    HypervisorError::Io(err)
                }
            })?;

        let deadline = Instant::now() + CONTROL_READY_TIMEOUT;
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(HypervisorError::ExitedEarly {
                    status: status.to_string(),
                    log_path,
                });
            }
            if artifacts.qmp_socket_path.exists() {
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
            RunningCrosvmVm {
                child,
                control_socket: artifacts.qmp_socket_path.clone(),
                paused: false,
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

        if self
            .run_control_command("stop", &vm.control_socket)
            .await
            .is_ok()
        {
            let deadline = Instant::now() + GRACEFUL_STOP_TIMEOUT;
            while Instant::now() < deadline {
                if vm.child.try_wait()?.is_some() {
                    let _ = tokio::fs::remove_file(&vm.control_socket).await;
                    return Ok(());
                }
                sleep(Duration::from_millis(120)).await;
            }
        }

        warn!(%instance_id, "crosvm stop timed out; killing process");
        let _ = vm.child.kill().await;
        let _ = vm.child.wait().await;
        let _ = tokio::fs::remove_file(&vm.control_socket).await;
        Ok(())
    }

    async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let socket = {
            let map = self.running.lock().await;
            let vm = map
                .get(&instance_id)
                .ok_or(HypervisorError::NotRunning(instance_id))?;
            vm.control_socket.clone()
        };
        self.run_control_command("suspend", &socket).await?;
        let mut map = self.running.lock().await;
        if let Some(vm) = map.get_mut(&instance_id) {
            vm.paused = true;
        }
        Ok(())
    }

    async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
        let socket = {
            let map = self.running.lock().await;
            let vm = map
                .get(&instance_id)
                .ok_or(HypervisorError::NotRunning(instance_id))?;
            vm.control_socket.clone()
        };
        self.run_control_command("resume", &socket).await?;
        let mut map = self.running.lock().await;
        if let Some(vm) = map.get_mut(&instance_id) {
            vm.paused = false;
        }
        Ok(())
    }

    async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError> {
        let mut map = self.running.lock().await;
        let Some(vm) = map.get_mut(&instance_id) else {
            return Ok(InstanceState::Stopped);
        };
        if let Some(_status) = vm.child.try_wait()? {
            map.remove(&instance_id);
            return Ok(InstanceState::Stopped);
        }
        Ok(if vm.paused {
            InstanceState::Paused
        } else {
            InstanceState::Running
        })
    }

    async fn pid(&self, instance_id: Uuid) -> Option<u32> {
        let map = self.running.lock().await;
        map.get(&instance_id).and_then(|vm| vm.child.id())
    }
}

/// Constructs a low-overhead `crosvm run` command-line argument list with `gfxstream` / `Venus`
/// VirtIO-GPU, read-only `EROFS` partitions + modular overlays, `virtio-vsock`, and device props.
pub fn build_crosvm_args(
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) -> Result<Vec<String>, HypervisorError> {
    config
        .validate()
        .map_err(|e| HypervisorError::InvalidConfig(e.to_string()))?;

    if artifacts.boot_iso_path.is_some() {
        return Err(HypervisorError::InvalidConfig(
            "crosvm requires direct-boot EROFS images; set this instance's hypervisor to 'qemu' to boot an Android .iso image".into(),
        ));
    }

    let cmdline = build_android_kernel_cmdline(config, artifacts);
    let mut args = vec![
        "run".into(),
        "--disable-sandbox".into(),
        "--cpus".into(),
        config.resources.vcpus.to_string(),
        "--mem".into(),
        config.resources.memory_mib.to_string(),
        "--socket".into(),
        artifacts.qmp_socket_path.display().to_string(),
        "--initrd".into(),
        artifacts.initrd_path.display().to_string(),
        "--params".into(),
        cmdline,
        "--block".into(),
        format!("path={},ro=true", artifacts.system_erofs_path.display()),
        "--block".into(),
        format!("path={},ro=true", artifacts.vendor_erofs_path.display()),
        "--block".into(),
        format!("path={}", artifacts.userdata_disk_path.display()),
    ];

    for overlay in &artifacts.overlay_erofs_mounts {
        args.push("--block".into());
        args.push(format!("path={},ro=true", overlay.path.display()));
    }

    args.push("--vsock".into());
    args.push(format!("cid={}", config.vsock_cid));

    push_crosvm_gpu_args(&mut args, config, artifacts);

    if config.enable_audio && !(config.eco_mode.enabled && config.eco_mode.mute_audio) {
        args.push("--virtio-snd".into());
        args.push("backend=null,num_output_devices=1,num_input_devices=1".into());
    }

    if let Some(fs_sock) = &artifacts.virtiofs_socket_path
        && config.enable_shared_folder
    {
        args.push("--vhost-user".into());
        args.push(format!("fs,socket={}", fs_sock.display()));
    }

    if config.sensors.airplane_mode {
        // Omit networking device when airplane mode is active at boot.
    } else if artifacts.passt_socket_path.is_some() {
        args.push("--net".into());
        args.push("tap-name=cosmodroid0".into());
    }

    // Kernel image is the final positional argument to `crosvm run`.
    args.push(artifacts.kernel_path.display().to_string());
    Ok(args)
}

fn push_crosvm_gpu_args(
    args: &mut Vec<String>,
    config: &InstanceConfig,
    artifacts: &LaunchArtifacts,
) {
    let gpu = match artifacts.resolved_gpu {
        GpuBackend::Auto => GpuBackend::Gfxstream,
        other => other,
    };
    let display = format!(
        "displays=[[mode=windowed[{},{}],dpi={},refresh-rate={}]]",
        config.display.width,
        config.display.height,
        config.display.dpi,
        config.effective_fps_cap(),
    );

    let gpu_spec = match gpu {
        GpuBackend::Gfxstream | GpuBackend::Auto => format!(
            "backend=gfxstream,context-types=gfxstream-vulkan:gfxstream-gles,vulkan=true,{display}"
        ),
        GpuBackend::Venus => {
            format!("backend=virglrenderer,context-types=venus:cross-domain,vulkan=true,{display}")
        }
        GpuBackend::Virgl => {
            format!("backend=virglrenderer,context-types=virgl2,{display}")
        }
        GpuBackend::SwiftShader => format!("backend=2d,{display}"),
    };

    args.push("--gpu".into());
    args.push(gpu_spec);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OverlayMount;
    use cosmodroid_core::EcoModeConfig;

    fn sample_artifacts(gpu: GpuBackend) -> LaunchArtifacts {
        LaunchArtifacts {
            kernel_path: PathBuf::from("/images/bzImage"),
            initrd_path: PathBuf::from("/images/initrd.img"),
            system_erofs_path: PathBuf::from("/images/system.erofs"),
            vendor_erofs_path: PathBuf::from("/images/vendor.erofs"),
            boot_iso_path: None,
            userdata_disk_path: PathBuf::from("/instances/1/userdata.qcow2"),
            overlay_erofs_mounts: vec![OverlayMount {
                id: "microg".into(),
                path: PathBuf::from("/overlays/microg.erofs"),
            }],
            qmp_socket_path: PathBuf::from("/run/cosmodroid/crosvm-1.sock"),
            display_dbus_addr: None,
            vnc_socket_path: None,
            adb_host_port: None,
            virtiofs_socket_path: Some(PathBuf::from("/run/cosmodroid/fs.sock")),
            passt_socket_path: None,
            hibernate_resume_path: None,
            webcam_usb: None,
            resolved_gpu: gpu,
        }
    }

    #[test]
    fn crosvm_args_configure_gfxstream_erofs_overlays_and_vsock() {
        let mut cfg = InstanceConfig::new_default("Crosvm Gaming", "aosp-15", 7);
        cfg.hypervisor = HypervisorKind::Crosvm;
        let args = build_crosvm_args(&cfg, &sample_artifacts(GpuBackend::Gfxstream)).unwrap();

        assert_eq!(args[0], "run");
        assert!(
            args.iter()
                .any(|a| a.contains("backend=gfxstream") && a.contains("gfxstream-vulkan"))
        );
        assert!(args.iter().any(|a| a == "cid=7"));
        assert!(args.iter().any(|a| a.contains("microg.erofs,ro=true")));
        assert!(
            args.iter()
                .any(|a| a.contains("androidboot.cosmodroid.overlays=microg"))
        );
        assert_eq!(args.last().map(String::as_str), Some("/images/bzImage"));
    }

    #[test]
    fn crosvm_args_respect_eco_mode_fps_cap_and_audio_mute() {
        let mut cfg = InstanceConfig::new_default("Eco Farm", "aosp-15", 8);
        cfg.hypervisor = HypervisorKind::Crosvm;
        cfg.eco_mode = EcoModeConfig {
            enabled: true,
            target_fps: 10,
            mute_audio: true,
            ..EcoModeConfig::default()
        };
        let args = build_crosvm_args(&cfg, &sample_artifacts(GpuBackend::Venus)).unwrap();
        assert!(args.iter().any(|a| a.contains("refresh-rate=10")));
        assert!(args.iter().any(|a| a.contains("cosmodroid.fps_limit=10")));
        assert!(!args.iter().any(|a| a == "--virtio-snd"));
    }

    #[tokio::test]
    async fn crosvm_backend_reports_stopped_for_unknown_instance() {
        let backend = CrosvmBackend::default();
        assert_eq!(backend.kind(), HypervisorKind::Crosvm);
        assert_eq!(
            backend.state(Uuid::new_v4()).await.unwrap(),
            InstanceState::Stopped
        );
    }
}
