//! Linux host hardware and desktop environment diagnostics for `CosmoDroid`.
//!
//! Probes KVM acceleration, `virtio-vsock`, host RAM, GPU vendors/drivers/Vulkan ICDs,
//! QEMU/`crosvm` binaries, Wayland/COSMIC theme presence, and `PipeWire` audio so
//! `CosmoDroid` can pick the best virtualization & GPU path automatically.

pub mod probes;
pub mod system_probes;

use std::fmt::Write as _;

use cosmodroid_core::{GpuBackend, HypervisorKind};
use serde::{Deserialize, Serialize};

/// Severity outcome of an individual diagnostic probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Info,
}

impl CheckStatus {
    /// Compact ASCII status badge for terminal output.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Pass => "[OK]  ",
            Self::Warn => "[WARN]",
            Self::Fail => "[FAIL]",
            Self::Info => "[INFO]",
        }
    }
}

/// Result of a single host check, including an optional actionable fix hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub id: String,
    pub category: String,
    pub title: String,
    pub status: CheckStatus,
    pub summary: String,
    pub remediation: Option<String>,
}

/// Recognized PCI GPU hardware vendor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Amd,
    Intel,
    Nvidia,
    Virtio,
    Unknown,
}

impl GpuVendor {
    /// Parses a Linux sysfs PCI vendor ID string (e.g. `"0x1002"`).
    pub fn from_pci_vendor_hex(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "0x1002" => Self::Amd,
            "0x8086" => Self::Intel,
            "0x10de" => Self::Nvidia,
            "0x1af4" => Self::Virtio,
            _ => Self::Unknown,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Amd => "AMD",
            Self::Intel => "Intel",
            Self::Nvidia => "NVIDIA",
            Self::Virtio => "VirtIO",
            Self::Unknown => "Unknown",
        }
    }
}

/// Information discovered about a DRM GPU card in `/sys/class/drm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedGpu {
    pub card_name: String,
    pub vendor: GpuVendor,
    pub driver: Option<String>,
}

/// Overall system readiness summary computed from all diagnostic checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessLevel {
    /// All critical and recommended checks passed.
    Ready,
    /// Can run, but some optional acceleration or desktop features have caveats.
    ReadyWithWarnings,
    /// One or more blocking requirements failed (e.g. missing KVM or QEMU/crosvm).
    Blocked,
}

/// Complete structured diagnostic report returned by `cosmodroid doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostReport {
    pub arch: String,
    pub readiness: ReadinessLevel,
    pub recommended_hypervisor: HypervisorKind,
    pub recommended_gpu_backend: GpuBackend,
    pub recommended_vcpus: u32,
    pub recommended_memory_mib: u32,
    pub cosmic_detected: bool,
    #[serde(default)]
    pub crosvm_available: bool,
    #[serde(default)]
    pub crosvm_supports_gfxstream: bool,
    #[serde(default)]
    pub total_host_ram_mib: u64,
    pub gpus: Vec<DetectedGpu>,
    pub checks: Vec<DiagnosticCheck>,
}

/// Selects the optimal 3D acceleration backend from detected GPUs, DRM render node access,
/// Vulkan ICD presence, and QEMU version capability.
pub fn recommend_gpu_backend(
    gpus: &[DetectedGpu],
    render_node_accessible: bool,
    has_hardware_vulkan_icd: bool,
    qemu_supports_venus: bool,
) -> GpuBackend {
    if !render_node_accessible {
        return GpuBackend::SwiftShader;
    }

    let has_mesa_hw = gpus
        .iter()
        .any(|g| matches!(g.vendor, GpuVendor::Amd | GpuVendor::Intel));
    let has_nvidia_proprietary = gpus
        .iter()
        .any(|g| g.vendor == GpuVendor::Nvidia && g.driver.as_deref() == Some("nvidia"));

    if has_mesa_hw && has_hardware_vulkan_icd && qemu_supports_venus {
        GpuBackend::Venus
    } else if has_nvidia_proprietary && has_hardware_vulkan_icd {
        GpuBackend::Gfxstream
    } else if has_mesa_hw {
        GpuBackend::Virgl
    } else if has_hardware_vulkan_icd {
        GpuBackend::Venus
    } else {
        GpuBackend::SwiftShader
    }
}

/// Selects the recommended hypervisor engine considering QEMU, `crosvm`, and GPU backend pairing.
pub fn recommend_hypervisor(
    qemu_available: bool,
    crosvm_available: bool,
    crosvm_supports_gfxstream: bool,
    recommended_gpu: GpuBackend,
) -> HypervisorKind {
    if crosvm_available
        && (recommended_gpu == GpuBackend::Gfxstream && crosvm_supports_gfxstream
            || !qemu_available)
    {
        HypervisorKind::Crosvm
    } else {
        HypervisorKind::Qemu
    }
}

/// Computes sensible default VM CPU and memory allocations based on host capacity.
pub fn recommend_vm_resources(logical_cpus: u32, total_ram_mib: u64) -> (u32, u32) {
    let vcpus = (logical_cpus / 2).clamp(2, 8);
    let ram_mib = if total_ram_mib >= 24_000 {
        8192
    } else if total_ram_mib >= 14_000 {
        6144
    } else if total_ram_mib >= 7_500 {
        4096
    } else {
        2048
    };
    (vcpus, ram_mib)
}

/// Runs the full suite of Linux host probes and returns a structured [`HostReport`].
pub fn run_diagnostics() -> HostReport {
    let mut checks = Vec::new();

    let cpu_info = probes::probe_cpu();
    checks.push(cpu_info.check);

    let kvm_check = probes::probe_kvm();
    checks.push(kvm_check);

    checks.push(probes::probe_vhost_vsock());

    let mem_info = probes::probe_memory();
    checks.push(mem_info.check);

    checks.push(system_probes::probe_disk_space());
    checks.push(system_probes::probe_user_groups());

    let gpu_probe = probes::probe_gpus_and_vulkan();
    checks.push(gpu_probe.gpu_check);
    checks.push(gpu_probe.render_check);
    checks.push(gpu_probe.vulkan_check);

    let hypervisor_probe = probes::probe_hypervisors();
    checks.push(hypervisor_probe.qemu_check);
    checks.push(hypervisor_probe.qemu_img_check);
    checks.push(hypervisor_probe.crosvm_check);
    checks.push(system_probes::probe_virtiofsd());
    checks.push(system_probes::probe_passt_network());

    let desktop_probe = probes::probe_desktop_and_audio();
    checks.push(desktop_probe.session_check);
    checks.push(desktop_probe.cosmic_check);
    checks.push(desktop_probe.pipewire_check);

    let recommended_gpu_backend = recommend_gpu_backend(
        &gpu_probe.gpus,
        gpu_probe.render_node_accessible,
        gpu_probe.has_hardware_vulkan_icd,
        hypervisor_probe.qemu_supports_venus,
    );

    let recommended_hypervisor = recommend_hypervisor(
        hypervisor_probe.qemu_available,
        hypervisor_probe.crosvm_available,
        hypervisor_probe.crosvm_supports_gfxstream,
        recommended_gpu_backend,
    );

    let (recommended_vcpus, recommended_memory_mib) =
        recommend_vm_resources(cpu_info.logical_cores, mem_info.total_mib);

    let has_fail = checks.iter().any(|c| c.status == CheckStatus::Fail);
    let has_warn = checks.iter().any(|c| c.status == CheckStatus::Warn);

    let readiness = if has_fail {
        ReadinessLevel::Blocked
    } else if has_warn {
        ReadinessLevel::ReadyWithWarnings
    } else {
        ReadinessLevel::Ready
    };

    HostReport {
        arch: std::env::consts::ARCH.to_string(),
        readiness,
        recommended_hypervisor,
        recommended_gpu_backend,
        recommended_vcpus,
        recommended_memory_mib,
        cosmic_detected: desktop_probe.cosmic_detected,
        crosvm_available: hypervisor_probe.crosvm_available,
        crosvm_supports_gfxstream: hypervisor_probe.crosvm_supports_gfxstream,
        total_host_ram_mib: mem_info.total_mib,
        gpus: gpu_probe.gpus,
        checks,
    }
}

/// Renders a human-readable terminal report with actionable remediation hints.
pub fn format_report(report: &HostReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "CosmoDroid System Doctor (arch: {})", report.arch);
    let _ = writeln!(out, "================================================");

    for check in &report.checks {
        let _ = writeln!(
            out,
            "{} [{}] {}: {}",
            check.status.badge(),
            check.category,
            check.title,
            check.summary
        );
        if let Some(fix) = &check.remediation {
            let _ = writeln!(out, "       -> Fix: {fix}");
        }
    }

    let _ = writeln!(out, "------------------------------------------------");
    let readiness_str = match report.readiness {
        ReadinessLevel::Ready => "READY (Optimal hardware acceleration available)",
        ReadinessLevel::ReadyWithWarnings => {
            "READY WITH WARNINGS (Usable, check recommendations above)"
        }
        ReadinessLevel::Blocked => "BLOCKED (Resolve [FAIL] items before launching VMs)",
    };
    let _ = writeln!(out, "Overall Status       : {readiness_str}");
    let _ = writeln!(
        out,
        "Recommended Engine   : {:?} + {}",
        report.recommended_hypervisor,
        report.recommended_gpu_backend.label()
    );
    let _ = writeln!(
        out,
        "Recommended VM Alloc : {} vCPUs / {} MiB RAM",
        report.recommended_vcpus, report.recommended_memory_mib
    );
    let _ = writeln!(
        out,
        "COSMIC Theme Bridge  : {}",
        if report.cosmic_detected {
            "Detected (live libcosmic theme sync ready)"
        } else {
            "Not active (will fall back to standalone COSMIC light/dark theme)"
        }
    );

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd_gpu_with_vulkan_and_qemu_9_2_selects_venus() {
        let gpus = vec![DetectedGpu {
            card_name: "card0".into(),
            vendor: GpuVendor::Amd,
            driver: Some("amdgpu".into()),
        }];
        assert_eq!(
            recommend_gpu_backend(&gpus, true, true, true),
            GpuBackend::Venus
        );
    }

    #[test]
    fn nvidia_proprietary_selects_gfxstream() {
        let gpus = vec![DetectedGpu {
            card_name: "card0".into(),
            vendor: GpuVendor::Nvidia,
            driver: Some("nvidia".into()),
        }];
        assert_eq!(
            recommend_gpu_backend(&gpus, true, true, true),
            GpuBackend::Gfxstream
        );
    }

    #[test]
    fn inaccessible_render_node_falls_back_to_swiftshader() {
        let gpus = vec![DetectedGpu {
            card_name: "card0".into(),
            vendor: GpuVendor::Intel,
            driver: Some("xe".into()),
        }];
        assert_eq!(
            recommend_gpu_backend(&gpus, false, true, true),
            GpuBackend::SwiftShader
        );
    }

    #[test]
    fn vm_resource_recommendations_scale_reasonably() {
        assert_eq!(recommend_vm_resources(16, 32_768), (8, 8192));
        assert_eq!(recommend_vm_resources(8, 16_384), (4, 6144));
        assert_eq!(recommend_vm_resources(4, 8_192), (2, 4096));
    }

    #[test]
    fn recommends_crosvm_for_nvidia_gfxstream_or_missing_qemu() {
        assert_eq!(
            recommend_hypervisor(true, true, true, GpuBackend::Gfxstream),
            HypervisorKind::Crosvm
        );
        assert_eq!(
            recommend_hypervisor(true, true, true, GpuBackend::Venus),
            HypervisorKind::Qemu
        );
        assert_eq!(
            recommend_hypervisor(false, true, false, GpuBackend::Virgl),
            HypervisorKind::Crosvm
        );
    }
}
