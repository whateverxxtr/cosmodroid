//! Hypervisor backend abstraction (`QEMU/KVM` and `crosvm`) and launch-argument builders.

use std::path::PathBuf;

use async_trait::async_trait;
use cosmodroid_core::{GpuBackend, HypervisorKind, InstanceConfig, InstanceState};
use thiserror::Error;
use uuid::Uuid;

/// Errors returned by hypervisor backends.
#[derive(Debug, Error)]
pub enum HypervisorError {
    #[error("invalid VM configuration: {0}")]
    InvalidConfig(String),

    #[error("required hypervisor binary '{binary}' was not found on PATH")]
    BinaryNotFound { binary: String },

    #[error("hypervisor backend '{0:?}' is not yet implemented in this phase")]
    NotImplemented(HypervisorKind),

    #[error("I/O error communicating with hypervisor: {0}")]
    Io(#[from] std::io::Error),
}

/// Resolved host-side disk and socket paths required to boot an Android VM instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArtifacts {
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
    pub userdata_disk_path: PathBuf,
    pub qmp_socket_path: PathBuf,
    pub display_dbus_addr: Option<String>,
    pub resolved_gpu: GpuBackend,
}

/// Uniform async lifecycle contract implemented by both `QemuBackend` (Phase 1)
/// and `CrosvmBackend` (Phase 7).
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
        format!(
            "console=ttyS0 androidboot.hardware=cosmodroid androidboot.selinux=permissive cosmodroid.dpi={} cosmodroid.width={} cosmodroid.height={}",
            config.display.dpi, config.display.width, config.display.height
        ),
        // Read-only shared EROFS system & vendor partitions (safe for multi-instance sharing)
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
        // Per-instance writable Copy-on-Write userdata disk
        "-drive".into(),
        format!(
            "file={},format=qcow2,if=virtio,discard=unmap",
            artifacts.userdata_disk_path.display()
        ),
        // Low-latency host <-> guest agent channel (replaces fragile ADB polling)
        "-device".into(),
        format!("vhost-vsock-pci,guest-cid={}", config.vsock_cid),
        // Multi-touch & keyboard virtio-input devices
        "-device".into(),
        "virtio-keyboard-pci".into(),
        "-device".into(),
        "virtio-tablet-pci".into(),
        // QMP control socket for lifecycle management
        "-qmp".into(),
        format!(
            "unix:{},server=on,wait=off",
            artifacts.qmp_socket_path.display()
        ),
        "-nodefaults".into(),
    ];

    push_gpu_and_display_args(&mut args, config, artifacts);

    if config.enable_audio {
        args.push("-audiodev".into());
        args.push("pipewire,id=snd0".into());
        args.push("-device".into());
        args.push("virtio-sound-pci,audiodev=snd0".into());
    }

    // Rootless user-mode networking (Phase 1 will also support pasta/passt for lower latency)
    args.push("-netdev".into());
    args.push("user,id=net0".into());
    args.push("-device".into());
    args.push("virtio-net-pci,netdev=net0".into());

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
            qmp_socket_path: PathBuf::from("/run/cosmodroid/qmp-1.sock"),
            display_dbus_addr: Some("unix:path=/run/cosmodroid/display-1.sock".into()),
            resolved_gpu: gpu,
        }
    }

    #[test]
    fn qemu_args_enable_venus_and_readonly_erofs() {
        let cfg = InstanceConfig::new_default("Gaming", "aosp-15", 10);
        let args = build_qemu_args(&cfg, &sample_artifacts(GpuBackend::Venus)).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("accel=kvm"));
        assert!(joined.contains("venus=true"));
        assert!(joined.contains("system.erofs,format=raw,if=virtio,readonly=on"));
        assert!(joined.contains("vhost-vsock-pci,guest-cid=10"));
        assert!(joined.contains("pipewire,id=snd0"));
        assert!(joined.contains("dbus,addr=unix:path=/run/cosmodroid/display-1.sock,gl=on"));
    }

    #[test]
    fn qemu_args_enable_gfxstream_for_nvidia_profile() {
        let cfg = InstanceConfig::new_default("NVIDIA Gaming", "aosp-15", 12);
        let args = build_qemu_args(&cfg, &sample_artifacts(GpuBackend::Gfxstream)).unwrap();
        let joined = args.join(" ");

        assert!(joined.contains("virtio-gpu-rutabaga,gfxstream-vulkan=on"));
    }
}
