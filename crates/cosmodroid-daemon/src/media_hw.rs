//! Host Linux hardware discovery & audio stream control for Stage 3:
//! pure safe-Rust `/sys/class/video4linux` USB UVC webcam enumeration, PipeWire/PulseAudio
//! microphone detection, and per-VM live host audio muting.

use std::fs;
use std::path::{Path, PathBuf};

use cosmodroid_proto::{HostMediaDevicesInfo, HostWebcamInfo};
use tokio::process::Command;

/// Discovers host Linux V4L2 webcams from `/sys/class/video4linux`.
#[must_use]
pub fn enumerate_v4l2_webcams() -> Vec<HostWebcamInfo> {
    enumerate_v4l2_webcams_in(Path::new("/sys/class/video4linux"))
}

/// Testable V4L2 sysfs scanner accepting a custom sysfs directory.
#[must_use]
pub fn enumerate_v4l2_webcams_in(sysfs_root: &Path) -> Vec<HostWebcamInfo> {
    let Ok(entries) = fs::read_dir(sysfs_root) else {
        return Vec::new();
    };

    let mut cams = Vec::new();
    for entry in entries.flatten() {
        let node = entry.file_name().to_string_lossy().to_string();
        if !node.starts_with("video") {
            continue;
        }
        let dir = entry.path();
        // Skip metadata-only V4L2 capture nodes (index != 0)
        if let Ok(index_raw) = fs::read_to_string(dir.join("index"))
            && index_raw.trim() != "0"
        {
            continue;
        }
        let name = fs::read_to_string(dir.join("name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("V4L2 Camera ({node})"));

        let usb_pair = find_usb_vid_pid(&dir.join("device"));
        let (vendor_id, product_id, usb_id) = match usb_pair {
            Some((vid, pid)) => (Some(vid), Some(pid), Some(format!("{vid:04x}:{pid:04x}"))),
            None => (None, None, None),
        };

        cams.push(HostWebcamInfo {
            device_path: format!("/dev/{node}"),
            name,
            usb_id,
            vendor_id,
            product_id,
        });
    }

    cams.sort_by(|a, b| a.device_path.cmp(&b.device_path));
    cams
}

/// Resolves a configured webcam selector (`"vid:pid"` or `"/dev/videoN"`) into `(vendor_id, product_id)`
/// suitable for QEMU `-device usb-host`.
#[must_use]
pub fn resolve_webcam_usb_id(selector: &str, webcams: &[HostWebcamInfo]) -> Option<(u16, u16)> {
    let trimmed = selector.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some((v_hex, p_hex)) = trimmed.split_once(':')
        && let (Ok(vid), Ok(pid)) = (
            u16::from_str_radix(v_hex.trim_start_matches("0x"), 16),
            u16::from_str_radix(p_hex.trim_start_matches("0x"), 16),
        )
    {
        return Some((vid, pid));
    }
    webcams
        .iter()
        .find(|cam| {
            cam.device_path == trimmed
                || cam.usb_id.as_deref() == Some(trimmed)
                || cam.name.eq_ignore_ascii_case(trimmed)
        })
        .and_then(|cam| cam.vendor_id.zip(cam.product_id))
}

/// Probes host webcams, active audio server (PipeWire/PulseAudio/ALSA), microphone availability,
/// and system tray registration status.
pub async fn probe_host_media_devices(tray_registered: bool) -> HostMediaDevicesInfo {
    let webcams = enumerate_v4l2_webcams();
    let audio_backend = detect_host_audio_backend().await;
    let microphone_available = detect_host_microphone().await;
    HostMediaDevicesInfo {
        webcams,
        audio_backend,
        microphone_available,
        tray_registered,
    }
}

/// Attempts to mute/unmute the QEMU VM's host PipeWire/PulseAudio playback stream directly by PID.
/// Returns `true` if at least one matching host audio stream was updated.
pub async fn set_vm_host_audio_mute(vm_pid: Option<u32>, muted: bool) -> bool {
    let Some(pid) = vm_pid else {
        return false;
    };
    let Ok(output) = Command::new("pactl")
        .args(["list", "sink-inputs"])
        .output()
        .await
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let ids = parse_pactl_sink_inputs_for_pid(&text, pid);
    if ids.is_empty() {
        return false;
    }
    let flag = if muted { "1" } else { "0" };
    let mut updated = false;
    for id in ids {
        if let Ok(st) = Command::new("pactl")
            .args(["set-sink-input-mute", &id, flag])
            .status()
            .await
            && st.success()
        {
            updated = true;
        }
    }
    updated
}

/// Parses `pactl list sink-inputs` output and extracts every sink-input ID owned by `target_pid`.
#[must_use]
pub fn parse_pactl_sink_inputs_for_pid(raw: &str, target_pid: u32) -> Vec<String> {
    let pid_needle = format!("application.process.id = \"{target_pid}\"");
    let mut current_id: Option<String> = None;
    let mut matched = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            current_id = Some(rest.trim().to_string());
        } else if trimmed == pid_needle
            && let Some(id) = current_id.take()
        {
            matched.push(id);
        }
    }
    matched
}

fn find_usb_vid_pid(device_path: &Path) -> Option<(u16, u16)> {
    let resolved = fs::canonicalize(device_path).unwrap_or_else(|_| device_path.to_path_buf());
    let mut cur: Option<PathBuf> = Some(resolved);
    for _ in 0..4 {
        let dir = cur?;
        if let (Ok(v_raw), Ok(p_raw)) = (
            fs::read_to_string(dir.join("idVendor")),
            fs::read_to_string(dir.join("idProduct")),
        ) && let (Ok(vid), Ok(pid)) = (
            u16::from_str_radix(v_raw.trim(), 16),
            u16::from_str_radix(p_raw.trim(), 16),
        ) {
            return Some((vid, pid));
        }
        cur = dir.parent().map(Path::to_path_buf);
    }
    None
}

async fn detect_host_audio_backend() -> String {
    if let Ok(rt_dir) = std::env::var("XDG_RUNTIME_DIR")
        && Path::new(&rt_dir).join("pipewire-0").exists()
    {
        return "PipeWire".into();
    }
    if let Ok(out) = Command::new("pactl").args(["info"]).output().await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        if txt.to_ascii_lowercase().contains("pipewire") {
            return "PipeWire".into();
        }
        return "PulseAudio".into();
    }
    if Path::new("/proc/asound/cards").is_file() {
        return "ALSA".into();
    }
    "Yok".into()
}

async fn detect_host_microphone() -> bool {
    if let Ok(out) = Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
        .await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        if txt
            .lines()
            .any(|l| !l.trim().is_empty() && !l.contains(".monitor"))
        {
            return true;
        }
    }
    if let Ok(cards) = fs::read_to_string("/proc/asound/cards") {
        return !cards.trim().is_empty() && !cards.contains("no soundcards");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn enumerates_usb_webcams_and_skips_secondary_metadata_nodes() {
        let root = std::env::temp_dir().join(format!("cosmodroid-v4l2-{}", Uuid::new_v4()));
        let usb_parent = root.join("usb1");
        let cam0_dev = usb_parent.join("1-1.0");
        let cam0 = root.join("video0");
        let cam1 = root.join("video1");
        fs::create_dir_all(&cam0_dev).unwrap();
        fs::create_dir_all(&cam0).unwrap();
        fs::create_dir_all(&cam1).unwrap();

        fs::write(usb_parent.join("idVendor"), "046d\n").unwrap();
        fs::write(usb_parent.join("idProduct"), "0825\n").unwrap();
        fs::write(cam0.join("name"), "HD Pro Webcam C920\n").unwrap();
        fs::write(cam0.join("index"), "0\n").unwrap();
        std::os::unix::fs::symlink(&cam0_dev, cam0.join("device")).unwrap();

        // Secondary metadata node (index=1) should be skipped
        fs::write(cam1.join("name"), "HD Pro Webcam C920 Meta\n").unwrap();
        fs::write(cam1.join("index"), "1\n").unwrap();

        let discovered = enumerate_v4l2_webcams_in(&root);
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].device_path, "/dev/video0");
        assert_eq!(discovered[0].name, "HD Pro Webcam C920");
        assert_eq!(discovered[0].usb_id.as_deref(), Some("046d:0825"));
        assert_eq!(
            resolve_webcam_usb_id("/dev/video0", &discovered),
            Some((0x046d, 0x0825))
        );
        assert_eq!(
            resolve_webcam_usb_id("046d:0825", &discovered),
            Some((0x046d, 0x0825))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_pactl_sink_inputs_for_qemu_pid() {
        let sample = "\
Sink Input #41
\tDriver: PipeWire
\tProperties:
\t\tapplication.name = \"Firefox\"
\t\tapplication.process.id = \"1020\"
Sink Input #77
\tDriver: PipeWire
\tProperties:
\t\tapplication.name = \"qemu-system-x86_64\"
\t\tapplication.process.id = \"4242\"
";
        assert_eq!(parse_pactl_sink_inputs_for_pid(sample, 4242), vec!["77"]);
        assert_eq!(parse_pactl_sink_inputs_for_pid(sample, 9999).len(), 0);
    }
}
