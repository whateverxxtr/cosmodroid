//! Individual Linux host probes inspecting procfs, sysfs, device nodes, PATH, and desktop env.

use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{CheckStatus, DetectedGpu, DiagnosticCheck, GpuVendor};

pub struct CpuProbeResult {
    pub logical_cores: u32,
    pub check: DiagnosticCheck,
}

pub struct MemoryProbeResult {
    pub total_mib: u64,
    pub check: DiagnosticCheck,
}

pub struct GpuProbeResult {
    pub gpus: Vec<DetectedGpu>,
    pub render_node_accessible: bool,
    pub has_hardware_vulkan_icd: bool,
    pub gpu_check: DiagnosticCheck,
    pub render_check: DiagnosticCheck,
    pub vulkan_check: DiagnosticCheck,
}

#[allow(clippy::struct_excessive_bools)]
pub struct HypervisorProbeResult {
    pub qemu_available: bool,
    pub qemu_supports_venus: bool,
    pub crosvm_available: bool,
    pub crosvm_supports_gfxstream: bool,
    pub qemu_check: DiagnosticCheck,
    pub qemu_img_check: DiagnosticCheck,
    pub crosvm_check: DiagnosticCheck,
}

pub struct DesktopProbeResult {
    pub cosmic_detected: bool,
    pub session_check: DiagnosticCheck,
    pub cosmic_check: DiagnosticCheck,
    pub pipewire_check: DiagnosticCheck,
}

/// Inspects `/proc/cpuinfo` for virtualization extensions (`vmx` / `svm`) and logical cores.
pub fn probe_cpu() -> CpuProbeResult {
    let logical_cores =
        std::thread::available_parallelism().map_or(2, |n| u32::try_from(n.get()).unwrap_or(4));

    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let (model, has_virt) = parse_cpuinfo(&cpuinfo);

    let (status, summary, remediation) = if has_virt {
        (
            CheckStatus::Pass,
            format!("{model} ({logical_cores} threads, hardware virtualization supported)"),
            None,
        )
    } else if std::env::consts::ARCH == "aarch64" {
        (
            CheckStatus::Info,
            format!("{model} ({logical_cores} threads, ARM64 host)"),
            None,
        )
    } else {
        (
            CheckStatus::Warn,
            format!("{model} ({logical_cores} threads, VT-x/AMD-V flag not exposed in /proc/cpuinfo)"),
            Some("Enable Intel VT-x or AMD-V (SVM) in BIOS/UEFI, or nested virtualization if inside a VM.".into()),
        )
    };

    CpuProbeResult {
        logical_cores,
        check: DiagnosticCheck {
            id: "cpu_virt".into(),
            category: "CPU".into(),
            title: "Hardware Virtualization".into(),
            status,
            summary,
            remediation,
        },
    }
}

/// Checks `/dev/kvm` existence and read/write permissions.
pub fn probe_kvm() -> DiagnosticCheck {
    let kvm_path = Path::new("/dev/kvm");
    if !kvm_path.exists() {
        return DiagnosticCheck {
            id: "kvm_device".into(),
            category: "KVM".into(),
            title: "/dev/kvm Accelerator".into(),
            status: CheckStatus::Fail,
            summary: "/dev/kvm not found; hardware-accelerated VMs cannot start".into(),
            remediation: Some(
                "Load kvm_intel or kvm_amd kernel module and ensure virtualization is enabled in BIOS/UEFI.".into(),
            ),
        };
    }

    match OpenOptions::new().read(true).write(true).open(kvm_path) {
        Ok(_) => DiagnosticCheck {
            id: "kvm_device".into(),
            category: "KVM".into(),
            title: "/dev/kvm Accelerator".into(),
            status: CheckStatus::Pass,
            summary: "/dev/kvm is present and accessible (read/write)".into(),
            remediation: None,
        },
        Err(err) => DiagnosticCheck {
            id: "kvm_device".into(),
            category: "KVM".into(),
            title: "/dev/kvm Accelerator".into(),
            status: CheckStatus::Fail,
            summary: format!("/dev/kvm exists but cannot be opened: {err}"),
            remediation: Some(
                "Add your user to the kvm group: `sudo usermod -aG kvm $USER` and log out/in."
                    .into(),
            ),
        },
    }
}

/// Checks `/dev/vhost-vsock` availability for fast Host <-> Guest Agent IPC.
pub fn probe_vhost_vsock() -> DiagnosticCheck {
    let path = Path::new("/dev/vhost-vsock");
    if !path.exists() {
        return DiagnosticCheck {
            id: "vhost_vsock".into(),
            category: "IPC".into(),
            title: "virtio-vsock Kernel Device".into(),
            status: CheckStatus::Warn,
            summary: "/dev/vhost-vsock not loaded (guest agent requires vsock or fallback)".into(),
            remediation: Some("Load the kernel module: `sudo modprobe vhost_vsock`.".into()),
        };
    }

    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(_) => DiagnosticCheck {
            id: "vhost_vsock".into(),
            category: "IPC".into(),
            title: "virtio-vsock Kernel Device".into(),
            status: CheckStatus::Pass,
            summary: "/dev/vhost-vsock is accessible for low-latency guest RPC".into(),
            remediation: None,
        },
        Err(err) => DiagnosticCheck {
            id: "vhost_vsock".into(),
            category: "IPC".into(),
            title: "virtio-vsock Kernel Device".into(),
            status: CheckStatus::Warn,
            summary: format!("/dev/vhost-vsock exists but is not rw accessible: {err}"),
            remediation: Some(
                "Ensure udev grants kvm group access to /dev/vhost-vsock (or install CosmoDroid udev rules).".into(),
            ),
        },
    }
}

/// Inspects `/proc/meminfo` for total and available host RAM.
pub fn probe_memory() -> MemoryProbeResult {
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (total_mib, avail_mib) = parse_meminfo_mib(&meminfo);

    let (status, remediation) = if total_mib < 4096 {
        (
            CheckStatus::Fail,
            Some("At least 4 GiB host RAM (8 GiB+ recommended) is required to run Android VMs smoothly.".into()),
        )
    } else if total_mib < 8192 {
        (
            CheckStatus::Warn,
            Some("8 GiB+ RAM is recommended for 3D Android gaming and ARM translation.".into()),
        )
    } else {
        (CheckStatus::Pass, None)
    };

    MemoryProbeResult {
        total_mib,
        check: DiagnosticCheck {
            id: "host_memory".into(),
            category: "RAM".into(),
            title: "Host Memory".into(),
            status,
            summary: format!("{total_mib} MiB total ({avail_mib} MiB currently available)"),
            remediation,
        },
    }
}

/// Scans `/sys/class/drm`, `/dev/dri/renderD*`, and Vulkan ICD directories.
pub fn probe_gpus_and_vulkan() -> GpuProbeResult {
    let gpus = detect_drm_gpus(Path::new("/sys/class/drm"));

    let gpu_check = if gpus.is_empty() {
        DiagnosticCheck {
            id: "gpu_hardware".into(),
            category: "GPU".into(),
            title: "DRM Graphics Adapter".into(),
            status: CheckStatus::Warn,
            summary: "No DRM GPU cards detected under /sys/class/drm (headless/software mode)"
                .into(),
            remediation: Some(
                "Verify host GPU kernel drivers (amdgpu, i915/xe, or nvidia-drm) are loaded."
                    .into(),
            ),
        }
    } else {
        let desc = gpus
            .iter()
            .map(|g| {
                let drv = g.driver.as_deref().unwrap_or("unknown-driver");
                format!("{} ({} / {drv})", g.card_name, g.vendor.label())
            })
            .collect::<Vec<_>>()
            .join(", ");

        let has_nvidia = gpus
            .iter()
            .any(|g| g.vendor == GpuVendor::Nvidia && g.driver.as_deref() == Some("nvidia"));
        let remediation = if has_nvidia {
            Some(
                "NVIDIA proprietary driver detected: CosmoDroid will prefer gfxstream/Vulkan over VirGL to avoid DMA-BUF black screens.".into(),
            )
        } else {
            None
        };

        DiagnosticCheck {
            id: "gpu_hardware".into(),
            category: "GPU".into(),
            title: "DRM Graphics Adapter".into(),
            status: CheckStatus::Pass,
            summary: desc,
            remediation,
        }
    };

    let (render_node_accessible, render_check) = probe_dri_render_nodes(Path::new("/dev/dri"));
    let (has_hardware_vulkan_icd, vulkan_check) = probe_vulkan_icds();

    GpuProbeResult {
        gpus,
        render_node_accessible,
        has_hardware_vulkan_icd,
        gpu_check,
        render_check,
        vulkan_check,
    }
}

/// Locates QEMU, `qemu-img`, and `crosvm` binaries on `PATH` and checks QEMU/crosvm GPU features.
pub fn probe_hypervisors() -> HypervisorProbeResult {
    let (qemu_available, qemu_supports_venus, qemu_check) = probe_qemu_binary();
    let qemu_img_check = probe_qemu_img();
    let (crosvm_available, crosvm_supports_gfxstream, crosvm_check) = probe_crosvm_binary();

    HypervisorProbeResult {
        qemu_available,
        qemu_supports_venus,
        crosvm_available,
        crosvm_supports_gfxstream,
        qemu_check,
        qemu_img_check,
        crosvm_check,
    }
}

fn probe_qemu_binary() -> (bool, bool, DiagnosticCheck) {
    let Some(path) = find_on_path("qemu-system-x86_64") else {
        return (
            false,
            false,
            DiagnosticCheck {
                id: "qemu_bin".into(),
                category: "VMM".into(),
                title: "QEMU (qemu-system-x86_64)".into(),
                status: CheckStatus::Fail,
                summary: "qemu-system-x86_64 not found on PATH".into(),
                remediation: Some(
                    "Install QEMU KVM packages (e.g. `sudo apt install qemu-system-x86 qemu-utils` or `sudo dnf install qemu-kvm`).".into(),
                ),
            },
        );
    };

    let version_text = run_version_cmd(&path, "--version").unwrap_or_default();
    match parse_qemu_version(&version_text) {
        Some((major, minor)) if major > 9 || (major == 9 && minor >= 2) => (
            true,
            true,
            DiagnosticCheck {
                id: "qemu_bin".into(),
                category: "VMM".into(),
                title: "QEMU (qemu-system-x86_64)".into(),
                status: CheckStatus::Pass,
                summary: format!(
                    "Found v{major}.{minor} at {} (upstream VirtIO-GPU Venus supported)",
                    path.display()
                ),
                remediation: None,
            },
        ),
        Some((major, minor)) => (
            true,
            false,
            DiagnosticCheck {
                id: "qemu_bin".into(),
                category: "VMM".into(),
                title: "QEMU (qemu-system-x86_64)".into(),
                status: CheckStatus::Warn,
                summary: format!(
                    "Found v{major}.{minor} at {} (Venus Vulkan requires QEMU 9.2+; will use VirGL)",
                    path.display()
                ),
                remediation: Some(
                    "Upgrade to QEMU 9.2+ for upstream VirtIO-GPU Venus Vulkan acceleration."
                        .into(),
                ),
            },
        ),
        None => (
            true,
            false,
            DiagnosticCheck {
                id: "qemu_bin".into(),
                category: "VMM".into(),
                title: "QEMU (qemu-system-x86_64)".into(),
                status: CheckStatus::Pass,
                summary: format!("Found at {} (version string unrecognized)", path.display()),
                remediation: None,
            },
        ),
    }
}

fn probe_qemu_img() -> DiagnosticCheck {
    match find_on_path("qemu-img") {
        Some(path) => DiagnosticCheck {
            id: "qemu_img_bin".into(),
            category: "VMM".into(),
            title: "Disk Tool (qemu-img)".into(),
            status: CheckStatus::Pass,
            summary: format!("Found at {} (Copy-on-Write qcow2 overlays ready)", path.display()),
            remediation: None,
        },
        None => DiagnosticCheck {
            id: "qemu_img_bin".into(),
            category: "VMM".into(),
            title: "Disk Tool (qemu-img)".into(),
            status: CheckStatus::Warn,
            summary: "qemu-img not found on PATH".into(),
            remediation: Some(
                "Install `qemu-utils` (Debian/Ubuntu/Pop!_OS) or `qemu-img` (Fedora/Arch) to create CoW userdata disks.".into(),
            ),
        },
    }
}

fn probe_crosvm_binary() -> (bool, bool, DiagnosticCheck) {
    let Some(path) = find_on_path("crosvm") else {
        return (
            false,
            false,
            DiagnosticCheck {
                id: "crosvm_bin".into(),
                category: "VMM".into(),
                title: "crosvm (High-Perf Rust VMM)".into(),
                status: CheckStatus::Info,
                summary:
                    "Not installed (optional; install crosvm for lower memory footprint & gfxstream)"
                        .into(),
                remediation: Some(
                    "Install `crosvm` (or build with `--features gfxstream,virgl_renderer`) to enable the crosvm hypervisor backend."
                        .into(),
                ),
            },
        );
    };

    let version_line = run_version_cmd(&path, "--version").unwrap_or_default();
    let version = parse_crosvm_version(&version_line);
    let help_text = Command::new(&path)
        .args(["run", "--help"])
        .output()
        .ok()
        .map(|o| {
            format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default();
    let supports_gfxstream = crosvm_supports_gfxstream_from_help(&help_text);

    let ver_label = version.as_deref().unwrap_or("unknown");
    let gpu_label = if supports_gfxstream {
        "gfxstream/virtio-gpu ready"
    } else {
        "virtio-gpu available (gfxstream flag not detected in help output)"
    };
    (
        true,
        supports_gfxstream,
        DiagnosticCheck {
            id: "crosvm_bin".into(),
            category: "VMM".into(),
            title: "crosvm (High-Perf Rust VMM)".into(),
            status: CheckStatus::Pass,
            summary: format!("Found {ver_label} at {} ({gpu_label})", path.display()),
            remediation: None,
        },
    )
}

/// Inspects Wayland session, COSMIC desktop/theme configuration, and `PipeWire` audio socket.
pub fn probe_desktop_and_audio() -> DesktopProbeResult {
    let session_type = env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
    let wayland_display = env::var("WAYLAND_DISPLAY").ok();
    let current_desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();

    let session_check = if wayland_display.is_some() || session_type.eq_ignore_ascii_case("wayland")
    {
        DiagnosticCheck {
            id: "display_session".into(),
            category: "Desktop".into(),
            title: "Display Server".into(),
            status: CheckStatus::Pass,
            summary: format!(
                "Wayland session active (desktop: {})",
                if current_desktop.is_empty() {
                    "unspecified"
                } else {
                    &current_desktop
                }
            ),
            remediation: None,
        }
    } else {
        DiagnosticCheck {
            id: "display_session".into(),
            category: "Desktop".into(),
            title: "Display Server".into(),
            status: CheckStatus::Info,
            summary: format!(
                "Session type is '{session_type}' (Wayland/COSMIC recommended for zero-copy DMA-BUF & pointer lock)"
            ),
            remediation: None,
        }
    };

    let cosmic_config_exists = env::var_os("HOME")
        .map(PathBuf::from)
        .is_some_and(|home| home.join(".config/cosmic").exists());
    let cosmic_detected =
        current_desktop.to_ascii_uppercase().contains("COSMIC") || cosmic_config_exists;

    let cosmic_check = if cosmic_detected {
        DiagnosticCheck {
            id: "cosmic_theme".into(),
            category: "Desktop".into(),
            title: "COSMIC Theme Integration".into(),
            status: CheckStatus::Pass,
            summary: "COSMIC desktop/config detected; libcosmic will live-sync accent, dark/light, and frosted glass".into(),
            remediation: None,
        }
    } else {
        DiagnosticCheck {
            id: "cosmic_theme".into(),
            category: "Desktop".into(),
            title: "COSMIC Theme Integration".into(),
            status: CheckStatus::Info,
            summary: "COSMIC config not found on this host; libcosmic will use its built-in COSMIC dark/light theme".into(),
            remediation: None,
        }
    };

    let pipewire_sock = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .map(|d| d.join("pipewire-0"));
    let pipewire_check = match pipewire_sock {
        Some(sock) if sock.exists() => DiagnosticCheck {
            id: "pipewire_audio".into(),
            category: "Audio".into(),
            title: "PipeWire Socket".into(),
            status: CheckStatus::Pass,
            summary: format!("Active PipeWire socket at {}", sock.display()),
            remediation: None,
        },
        _ => DiagnosticCheck {
            id: "pipewire_audio".into(),
            category: "Audio".into(),
            title: "PipeWire Socket".into(),
            status: CheckStatus::Info,
            summary:
                "No PipeWire socket found in XDG_RUNTIME_DIR (normal in headless/SSH sessions)"
                    .into(),
            remediation: Some(
                "Ensure `pipewire` user service is running on desktop sessions for VM audio."
                    .into(),
            ),
        },
    };

    DesktopProbeResult {
        cosmic_detected,
        session_check,
        cosmic_check,
        pipewire_check,
    }
}

fn detect_drm_gpus(drm_root: &Path) -> Vec<DetectedGpu> {
    let mut gpus = Vec::new();
    let Ok(entries) = fs::read_dir(drm_root) else {
        return gpus;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let Ok(vendor_hex) = fs::read_to_string(dev_dir.join("vendor")) else {
            continue;
        };
        let uevent = fs::read_to_string(dev_dir.join("uevent")).unwrap_or_default();
        let driver = parse_uevent_driver(&uevent);

        gpus.push(DetectedGpu {
            card_name: name,
            vendor: GpuVendor::from_pci_vendor_hex(&vendor_hex),
            driver,
        });
    }

    gpus.sort_by(|a, b| a.card_name.cmp(&b.card_name));
    gpus
}

fn probe_dri_render_nodes(dri_dir: &Path) -> (bool, DiagnosticCheck) {
    let Ok(entries) = fs::read_dir(dri_dir) else {
        return (
            false,
            DiagnosticCheck {
                id: "dri_render".into(),
                category: "GPU".into(),
                title: "DRI Render Node (/dev/dri/renderD*)".into(),
                status: CheckStatus::Warn,
                summary: "/dev/dri directory not present; 3D GPU paravirtualization unavailable"
                    .into(),
                remediation: Some(
                    "Verify host GPU driver is active; software fallback will be used otherwise."
                        .into(),
                ),
            },
        );
    };

    let mut nodes: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("renderD"))
        })
        .collect();
    nodes.sort();

    if nodes.is_empty() {
        return (
            false,
            DiagnosticCheck {
                id: "dri_render".into(),
                category: "GPU".into(),
                title: "DRI Render Node (/dev/dri/renderD*)".into(),
                status: CheckStatus::Warn,
                summary: "No /dev/dri/renderD* nodes found; 3D acceleration unavailable".into(),
                remediation: Some("Ensure DRM render nodes are enabled for your GPU.".into()),
            },
        );
    }

    let accessible: Vec<String> = nodes
        .iter()
        .filter(|p| OpenOptions::new().read(true).write(true).open(p).is_ok())
        .map(|p| p.display().to_string())
        .collect();

    if accessible.is_empty() {
        (
            false,
            DiagnosticCheck {
                id: "dri_render".into(),
                category: "GPU".into(),
                title: "DRI Render Node (/dev/dri/renderD*)".into(),
                status: CheckStatus::Warn,
                summary: format!(
                    "Found {} render node(s) but none are read/write accessible",
                    nodes.len()
                ),
                remediation: Some(
                    "Add your user to the render/video groups: `sudo usermod -aG render,video $USER`.".into(),
                ),
            },
        )
    } else {
        (
            true,
            DiagnosticCheck {
                id: "dri_render".into(),
                category: "GPU".into(),
                title: "DRI Render Node (/dev/dri/renderD*)".into(),
                status: CheckStatus::Pass,
                summary: format!("Accessible: {}", accessible.join(", ")),
                remediation: None,
            },
        )
    }
}

fn probe_vulkan_icds() -> (bool, DiagnosticCheck) {
    let dirs = ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"];
    let mut icds = Vec::new();

    for dir in dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    icds.push(name);
                }
            }
        }
    }
    icds.sort();
    icds.dedup();

    let hw_icds: Vec<&String> = icds
        .iter()
        .filter(|name| !name.contains("lvp_") && !name.contains("swiftshader"))
        .collect();

    if !hw_icds.is_empty() {
        let list = hw_icds
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        (
            true,
            DiagnosticCheck {
                id: "vulkan_icd".into(),
                category: "GPU".into(),
                title: "Host Vulkan ICD Drivers".into(),
                status: CheckStatus::Pass,
                summary: format!("Hardware Vulkan ICDs found: {list}"),
                remediation: None,
            },
        )
    } else if !icds.is_empty() {
        (
            false,
            DiagnosticCheck {
                id: "vulkan_icd".into(),
                category: "GPU".into(),
                title: "Host Vulkan ICD Drivers".into(),
                status: CheckStatus::Warn,
                summary: format!("Only software Vulkan ICDs detected: {}", icds.join(", ")),
                remediation: Some(
                    "Install Mesa Vulkan drivers (`mesa-vulkan-drivers`) or NVIDIA Vulkan driver."
                        .into(),
                ),
            },
        )
    } else {
        (
            false,
            DiagnosticCheck {
                id: "vulkan_icd".into(),
                category: "GPU".into(),
                title: "Host Vulkan ICD Drivers".into(),
                status: CheckStatus::Warn,
                summary: "No Vulkan ICD manifests found in /usr/share/vulkan/icd.d".into(),
                remediation: Some("Install `mesa-vulkan-drivers` (AMD/Intel) or NVIDIA Vulkan libraries for Venus/gfxstream.".into()),
            },
        )
    }
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn run_version_cmd(path: &Path, flag: &str) -> Option<String> {
    let output = Command::new(path).arg(flag).output().ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().next().map(ToOwned::to_owned)
}

/// Extracts CPU model name and virtualization flag presence (`vmx` or `svm`) from `/proc/cpuinfo`.
pub fn parse_cpuinfo(content: &str) -> (String, bool) {
    let mut model = String::from("Unknown CPU");
    let mut has_virt = false;

    for line in content.lines() {
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim();
            let val = val.trim();
            if key == "model name" && model == "Unknown CPU" && !val.is_empty() {
                model = val.to_string();
            } else if key == "flags"
                && val
                    .split_whitespace()
                    .any(|flag| flag == "vmx" || flag == "svm")
            {
                has_virt = true;
            }
        }
    }

    (model, has_virt)
}

/// Extracts `(MemTotal MiB, MemAvailable MiB)` from `/proc/meminfo`.
pub fn parse_meminfo_mib(content: &str) -> (u64, u64) {
    let mut total_kib = 0u64;
    let mut avail_kib = 0u64;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
    }

    (total_kib / 1024, avail_kib / 1024)
}

/// Parses `DRIVER=<name>` from a Linux sysfs `uevent` file.
pub fn parse_uevent_driver(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("DRIVER="))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Parses `(major, minor)` from a `qemu-system-x86_64 --version` headline.
/// Example: `"QEMU emulator version 9.2.1 (Debian 1:9.2.1+ds-1)"` -> `Some((9, 2))`.
pub fn parse_qemu_version(line: &str) -> Option<(u32, u32)> {
    let after = line.split("version ").nth(1)?;
    let token = after.split_whitespace().next()?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Parses a version string from `crosvm --version` output (e.g. `"crosvm 0.1.0-git"`).
pub fn parse_crosvm_version(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = trimmed.strip_prefix("crosvm").map_or(trimmed, str::trim);
    let token = rest.split_whitespace().next()?;
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// Inspects `crosvm run --help` text to check whether `gfxstream` or `virglrenderer`/`venus`
/// GPU acceleration options were compiled into this `crosvm` binary.
pub fn crosvm_supports_gfxstream_from_help(help: &str) -> bool {
    let lower = help.to_ascii_lowercase();
    lower.contains("gfxstream") || (lower.contains("--gpu") && lower.contains("venus"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_cpuinfo_virtualization_flags() {
        let sample =
            "processor\t: 0\nmodel name\t: AMD Ryzen 7 7840U\nflags\t\t: fpu vme svm avx2\n";
        let (model, virt) = parse_cpuinfo(sample);
        assert_eq!(model, "AMD Ryzen 7 7840U");
        assert!(virt);
    }

    #[test]
    fn parses_proc_meminfo_values_in_mib() {
        let sample = "MemTotal:       16384000 kB\nMemFree:         2048000 kB\nMemAvailable:   12288000 kB\n";
        assert_eq!(parse_meminfo_mib(sample), (16000, 12000));
    }

    #[test]
    fn parses_qemu_version_line() {
        let line = "QEMU emulator version 9.2.1 (Debian 1:9.2.1+ds-1)";
        assert_eq!(parse_qemu_version(line), Some((9, 2)));
        assert_eq!(
            parse_qemu_version("QEMU emulator version 10.1.0"),
            Some((10, 1))
        );
    }

    #[test]
    fn parses_crosvm_version_and_gfxstream_help() {
        assert_eq!(
            parse_crosvm_version("crosvm 0.1.0-r123 (x86_64)"),
            Some("0.1.0-r123".to_string())
        );
        assert!(crosvm_supports_gfxstream_from_help(
            "--gpu backend=gfxstream,context-types=gfxstream-vulkan"
        ));
        assert!(!crosvm_supports_gfxstream_from_help("--cpus <N>"));
    }

    #[test]
    fn parses_sysfs_uevent_driver() {
        let uevent = "DRIVER=amdgpu\nPCI_CLASS=30000\n";
        assert_eq!(parse_uevent_driver(uevent).as_deref(), Some("amdgpu"));
    }
}
