//! Linux desktop & virtualization system setup helper (`systemd --user` service,
//! COSMIC `.desktop` launcher installation, and transparent privileged KVM/udev fix scripts).

use std::fs;
use std::path::{Path, PathBuf};

use cosmodroid_core::APP_ID;
use serde::{Deserialize, Serialize};

use crate::UpdaterError;

/// Embedded `udev` rules granting active desktop sessions (`uaccess`) and `kvm`/`render`
/// group members access to `/dev/kvm`, `/dev/vhost-vsock`, and `/dev/dri/renderD*`.
pub const UDEV_RULES_CONTENT: &str = "\
KERNEL==\"kvm\", GROUP=\"kvm\", MODE=\"0660\", TAG+=\"uaccess\"\n\
KERNEL==\"vhost-vsock\", GROUP=\"kvm\", MODE=\"0660\", TAG+=\"uaccess\"\n\
SUBSYSTEM==\"drm\", KERNEL==\"renderD*\", GROUP=\"render\", MODE=\"0660\", TAG+=\"uaccess\"\n";

/// Current Linux host setup & integration checklist status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct SetupStatus {
    pub kvm_present: bool,
    pub kvm_accessible: bool,
    pub udev_rules_installed: bool,
    pub user_systemd_service_installed: bool,
    pub desktop_launcher_installed: bool,
    pub user_systemd_service_path: PathBuf,
    pub desktop_launcher_path: PathBuf,
}

/// Summary returned after installing user-scoped desktop & daemon files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSetupOutcome {
    pub systemd_service_path: PathBuf,
    pub desktop_entry_path: PathBuf,
    pub next_command_hint: String,
}

/// Probes whether user-level systemd/desktop files and system KVM/udev rules are in place.
pub fn inspect_setup_status() -> SetupStatus {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let systemd_path = home.join(".config/systemd/user/cosmodroid-daemon.service");
    let desktop_path = home.join(format!(".local/share/applications/{APP_ID}.desktop"));
    let kvm_path = Path::new("/dev/kvm");
    let kvm_present = kvm_path.exists();
    let kvm_accessible = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(kvm_path)
        .is_ok();

    SetupStatus {
        kvm_present,
        kvm_accessible,
        udev_rules_installed: Path::new("/etc/udev/rules.d/70-cosmodroid.rules").is_file(),
        user_systemd_service_installed: systemd_path.is_file(),
        desktop_launcher_installed: desktop_path.is_file(),
        user_systemd_service_path: systemd_path,
        desktop_launcher_path: desktop_path,
    }
}

/// Atomically installs the user-level `systemd --user` daemon service and COSMIC `.desktop`
/// launcher pointing to `bin_dir` (requiring zero root privileges).
pub fn apply_user_setup(
    bin_dir: &Path,
    systemd_user_dir: &Path,
    applications_dir: &Path,
) -> Result<UserSetupOutcome, UpdaterError> {
    fs::create_dir_all(systemd_user_dir)?;
    fs::create_dir_all(applications_dir)?;

    let daemon_bin = bin_dir.join("cosmodroid-daemon");
    let ui_bin = bin_dir.join("cosmodroid-ui");

    let service_body = format!(
        "[Unit]\n\
         Description=CosmoDroid Android VM Orchestrator Daemon\n\
         After=graphical-session.target pipewire.service\n\n\
         [Service]\n\
         Type=simple\n\
         ExecStart={}\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         Environment=RUST_LOG=info\n\
         PassEnvironment=WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR\n\n\
         [Install]\n\
         WantedBy=graphical-session.target\n",
        daemon_bin.display()
    );
    let service_path = systemd_user_dir.join("cosmodroid-daemon.service");
    write_atomic(&service_path, &service_body)?;

    let desktop_body = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=CosmoDroid\n\
         GenericName=Android Emulator\n\
         Comment=COSMIC-native, KVM-powered Android emulator for Linux\n\
         Exec={} %U\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=System;Emulator;Game;\n\
         Keywords=Android;Emulator;KVM;COSMIC;Games;APK;\n\
         StartupNotify=true\n\
         StartupWMClass={APP_ID}\n\
         MimeType=application/vnd.android.package-archive;\n",
        ui_bin.display()
    );
    let desktop_path = applications_dir.join(format!("{APP_ID}.desktop"));
    write_atomic(&desktop_path, &desktop_body)?;

    Ok(UserSetupOutcome {
        systemd_service_path: service_path,
        desktop_entry_path: desktop_path,
        next_command_hint: "systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR && systemctl --user daemon-reload && systemctl --user enable --now cosmodroid-daemon.service".into(),
    })
}

/// Renders a transparent, copy-pasteable privileged shell script for granting KVM,
/// `vhost-vsock`, and DRM render-node access via `udev` rules and `kvm`/`render` groups.
pub fn render_privileged_fix_script(username: &str) -> String {
    let safe_user: String = username
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let target_user = if safe_user.is_empty() {
        "$USER".to_string()
    } else {
        safe_user
    };

    format!(
        "#!/usr/bin/env bash\n\
         set -euo pipefail\n\
         # Install CosmoDroid udev rules for KVM, vhost-vsock, and DRM render nodes\n\
         sudo tee /etc/udev/rules.d/70-cosmodroid.rules >/dev/null <<'EOF'\n\
         {UDEV_RULES_CONTENT}\
         EOF\n\
         sudo usermod -aG kvm,render {target_user}\n\
         sudo udevadm control --reload-rules\n\
         sudo udevadm trigger\n\
         echo \"CosmoDroid KVM & render permissions configured. Log out and back in once to apply group changes.\"\n"
    )
}

fn write_atomic(target: &Path, content: &str) -> Result<(), UpdaterError> {
    let tmp = target.with_extension("setup.tmp");
    fs::write(&tmp, content)?;
    fs::rename(&tmp, target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn installs_user_systemd_and_desktop_files_atomically() {
        let root = std::env::temp_dir().join(format!("cd-setup-{}", Uuid::new_v4()));
        let bin = root.join("bin");
        let sysd = root.join("systemd/user");
        let apps = root.join("applications");

        let out = apply_user_setup(&bin, &sysd, &apps).unwrap();
        assert!(out.systemd_service_path.is_file());
        assert!(out.desktop_entry_path.is_file());
        let unit = fs::read_to_string(&out.systemd_service_path).unwrap();
        assert!(unit.contains("cosmodroid-daemon"));

        let script = render_privileged_fix_script("alice; rm -rf /");
        assert!(script.contains("usermod -aG kvm,render alicerm-rf"));
        assert!(!script.contains(';'));

        let _ = fs::remove_dir_all(&root);
    }
}
