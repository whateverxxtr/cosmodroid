//! Fallback `ADB-over-TCP` bridge for standard `x86_64` Android images (such as Bliss OS)
//! that do not ship `cosmodroid-guest-agent` over `AF_VSOCK`.
//!
//! When `QEMU` launches with `hostfwd=tcp:127.0.0.1:<port>-:5555`, this module transparently
//! installs APKs / Split-APKs / OBBs, lists installed packages, launches or stops apps,
//! injects navigation keyevents, and updates the guest clipboard via `adb -s 127.0.0.1:<port>`.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use cosmodroid_proto::{InstalledAppInfo, PackagePart, PackagePartKind};
use tokio::process::Command;
use tokio::time::timeout;
use tracing::{debug, info};

const ADB_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const ADB_CMD_TIMEOUT: Duration = Duration::from_secs(20);
const ADB_INSTALL_TIMEOUT: Duration = Duration::from_secs(180);

/// Computes the deterministic localhost TCP port forwarded to Android guest port `5555`
/// for an instance's `vsock_cid` (CID `10` -> `5555`, CID `11` -> `5556`, ...).
#[must_use]
pub fn adb_port_for_cid(vsock_cid: u32) -> u16 {
    let offset = u16::try_from(vsock_cid.saturating_sub(10)).unwrap_or(0);
    5555u16.saturating_add(offset)
}

/// Ensures `adb` is connected to `127.0.0.1:<port>` and the guest responds as `device`.
pub async fn ensure_connected(port: u16) -> Result<String, (String, String)> {
    let serial = format!("127.0.0.1:{port}");
    let out = run_adb(&["connect", &serial], ADB_CONNECT_TIMEOUT).await?;
    let combined = format!("{}\n{}", out.stdout, out.stderr).to_lowercase();
    if combined.contains("connected to") || combined.contains("already connected") {
        // Verify device is online (not offline/unauthorized)
        let state = run_adb(&["-s", &serial, "get-state"], ADB_CONNECT_TIMEOUT).await;
        if let Ok(st) = state
            && st.stdout.trim() == "device"
        {
            return Ok(serial);
        }
        return Err((
            "adb_unauthorized".into(),
            format!(
                "ADB {serial} cihazı henüz hazır değil (offline veya onay bekliyor). Android tamamen açılınca tekrar deneyin."
            ),
        ));
    }
    Err((
        "adb_unreachable".into(),
        format!(
            "Android örneğine ADB ({serial}) ile bağlanılamadı. Android tamamen açıldıktan sonra tekrar deneyin (Ayarlar > Geliştirici Seçenekleri > Hata Ayıklama açık olmalı)."
        ),
    ))
}

/// Installs one or more APK / Split-APK / OBB parts into the Android guest over ADB.
pub async fn install_parts<F>(
    port: u16,
    package_name: &str,
    parts: &[PackagePart],
    grant_permissions: bool,
    mut on_progress: F,
) -> Result<(), (String, String)>
where
    F: FnMut(u8, &str),
{
    let serial = ensure_connected(port).await?;
    let mut apk_paths: Vec<&str> = Vec::new();
    let mut obb_parts: Vec<&PackagePart> = Vec::new();

    for part in parts {
        match part.kind {
            PackagePartKind::BaseApk | PackagePartKind::SplitApk => {
                apk_paths.push(&part.guest_path);
            }
            PackagePartKind::ObbMain | PackagePartKind::ObbPatch => {
                obb_parts.push(part);
            }
        }
    }

    if apk_paths.is_empty() {
        return Err((
            "invalid_request".into(),
            "Kurulacak en az bir .apk dosyası gerekli.".into(),
        ));
    }

    on_progress(65, "adb_installing_apk");
    let mut args: Vec<&str> = vec!["-s", &serial];
    if apk_paths.len() > 1 {
        args.push("install-multiple");
    } else {
        args.push("install");
    }
    args.push("-r");
    if grant_permissions {
        args.push("-g");
    }
    args.extend(apk_paths.iter().copied());

    info!(
        serial,
        package = package_name,
        apks = apk_paths.len(),
        "installing APK(s) via ADB"
    );
    let install_out = run_adb(&args, ADB_INSTALL_TIMEOUT).await?;
    if !install_out.success || !install_out.stdout.contains("Success") {
        let detail = non_empty_detail(&install_out.stdout, &install_out.stderr);
        return Err((
            "adb_install_failed".into(),
            format!("ADB kurulum hatası: {detail}"),
        ));
    }

    if !obb_parts.is_empty() {
        on_progress(85, "adb_pushing_obb");
        let obb_dir = format!("/sdcard/Android/obb/{package_name}");
        let _ = run_adb(
            &["-s", &serial, "shell", "mkdir", "-p", &obb_dir],
            ADB_CMD_TIMEOUT,
        )
        .await;
        for obb in obb_parts {
            let dest = format!("{obb_dir}/{}", obb.filename);
            let push_out = run_adb(
                &["-s", &serial, "push", &obb.guest_path, &dest],
                ADB_INSTALL_TIMEOUT,
            )
            .await?;
            if !push_out.success {
                let detail = non_empty_detail(&push_out.stdout, &push_out.stderr);
                return Err((
                    "adb_obb_push_failed".into(),
                    format!("OBB aktarım hatası ({}): {detail}", obb.filename),
                ));
            }
        }
    }

    on_progress(100, "installed");
    Ok(())
}

/// Lists installed Android packages via `adb shell pm list packages`.
pub async fn list_installed_apps(
    port: u16,
    include_system: bool,
) -> Result<Vec<InstalledAppInfo>, (String, String)> {
    let serial = ensure_connected(port).await?;
    let mut args = vec!["-s", &serial, "shell", "pm", "list", "packages"];
    if !include_system {
        args.push("-3");
    }
    let out = run_adb(&args, ADB_CMD_TIMEOUT).await?;
    if !out.success {
        return Err((
            "adb_list_failed".into(),
            non_empty_detail(&out.stdout, &out.stderr),
        ));
    }
    Ok(parse_pm_packages_output(&out.stdout, !include_system))
}

/// Launches an Android application inside the running VM using its launcher intent.
pub async fn launch_app(port: u16, package_name: &str) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    debug!(serial, package = package_name, "launching app via ADB");
    let out = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "monkey",
            "-p",
            package_name,
            "-c",
            "android.intent.category.LAUNCHER",
            "1",
        ],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !out.success || out.stdout.contains("No activities found to run") {
        let detail = non_empty_detail(&out.stdout, &out.stderr);
        return Err((
            "adb_launch_failed".into(),
            format!("Uygulama başlatılamadı ({package_name}): {detail}"),
        ));
    }
    Ok(())
}

/// Force-stops a running Android application via ADB.
pub async fn stop_app(port: u16, package_name: &str) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let out = run_adb(
        &["-s", &serial, "shell", "am", "force-stop", package_name],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !out.success {
        return Err((
            "adb_stop_failed".into(),
            non_empty_detail(&out.stdout, &out.stderr),
        ));
    }
    Ok(())
}

/// Uninstalls an Android package via `adb uninstall`.
pub async fn uninstall_package(port: u16, package_name: &str) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let out = run_adb(&["-s", &serial, "uninstall", package_name], ADB_CMD_TIMEOUT).await?;
    if !out.success && !out.stdout.contains("Success") {
        let detail = non_empty_detail(&out.stdout, &out.stderr);
        return Err((
            "adb_uninstall_failed".into(),
            format!("Uygulama kaldırılamadı ({package_name}): {detail}"),
        ));
    }
    Ok(())
}

/// Sends an Android hardware/navigation keyevent (e.g. `3` = HOME, `4` = BACK, `187` = RECENTS).
pub async fn inject_keyevent(port: u16, keycode: u32) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let code_str = keycode.to_string();
    let out = run_adb(
        &["-s", &serial, "shell", "input", "keyevent", &code_str],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !out.success {
        return Err((
            "adb_keyevent_failed".into(),
            non_empty_detail(&out.stdout, &out.stderr),
        ));
    }
    Ok(())
}

/// Writes text to Android's clipboard (Android 12+ `cmd clipboard set-text` with fallback).
pub async fn set_clipboard(port: u16, text: &str) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let out = run_adb(
        &["-s", &serial, "shell", "cmd", "clipboard", "set-text", text],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if out.success {
        return Ok(());
    }
    // Fallback for older Android versions: input text directly if short single-line
    if !text.contains('\n') && text.len() <= 256 {
        let escaped = text.replace(' ', "%s");
        let fallback = run_adb(
            &["-s", &serial, "shell", "input", "text", &escaped],
            ADB_CMD_TIMEOUT,
        )
        .await?;
        if fallback.success {
            return Ok(());
        }
    }
    Err((
        "adb_clipboard_failed".into(),
        non_empty_detail(&out.stdout, &out.stderr),
    ))
}

struct AdbOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

async fn run_adb(args: &[&str], limit: Duration) -> Result<AdbOutput, (String, String)> {
    let mut cmd = Command::new("adb");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = match timeout(limit, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err((
                "adb_missing".into(),
                "ADB aracı ('adb') sistemde kurulu değil. Uygulama kurabilmek için `sudo apt install adb` komutunu çalıştırın.".into(),
            ));
        }
        Ok(Err(err)) => {
            return Err(("adb_io_error".into(), format!("ADB çalıştırılamadı: {err}")));
        }
        Err(_) => {
            return Err((
                "adb_timeout".into(),
                format!(
                    "ADB komutu {} saniye içinde yanıt vermedi.",
                    limit.as_secs()
                ),
            ));
        }
    };

    Ok(AdbOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn non_empty_detail(stdout: &str, stderr: &str) -> String {
    let combined = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    if combined.is_empty() {
        "bilinmeyen ADB hatası".into()
    } else {
        combined
    }
}

/// Parses `pm list packages` output (`package:org.videolan.vlc`) into sorted [`InstalledAppInfo`] entries.
#[must_use]
pub fn parse_pm_packages_output(raw: &str, third_party_only: bool) -> Vec<InstalledAppInfo> {
    let mut apps: Vec<InstalledAppInfo> = raw
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let pkg = trimmed.strip_prefix("package:")?.trim();
            if pkg.is_empty() {
                return None;
            }
            Some(InstalledAppInfo {
                label: friendly_label_from_package(pkg),
                package_name: pkg.to_string(),
                version_name: String::new(),
                version_code: 0,
                is_system_app: !third_party_only && is_likely_system_package(pkg),
                icon_png: None,
            })
        })
        .collect();
    apps.sort_by_key(|a| a.label.to_lowercase());
    apps.dedup_by(|a, b| a.package_name == b.package_name);
    apps
}

fn friendly_label_from_package(pkg: &str) -> String {
    match pkg {
        "org.videolan.vlc" => "VLC for Android".into(),
        "com.aurora.store" => "Aurora Store".into(),
        "org.fdroid.fdroid" => "F-Droid".into(),
        "com.innersloth.spacemafia" => "Among Us".into(),
        "com.roblox.client" => "Roblox".into(),
        "com.supercell.brawlstars" => "Brawl Stars".into(),
        "com.dts.freefiremax" => "Free Fire MAX".into(),
        "com.olzhas.carparking.multyplayer" => "Car Parking Multiplayer".into(),
        "com.firsttouchgames.dls7" => "Dream League Soccer".into(),
        "com.kiloo.subwaysurf" => "Subway Surfers".into(),
        "org.ppsspp.ppsspp" => "PPSSPP".into(),
        "com.retroarch" => "RetroArch".into(),
        "io.anuke.mindustry" => "Mindustry".into(),
        "com.termux" => "Termux".into(),
        _ => {
            let tail = Path::new(pkg)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or(pkg);
            let mut chars = tail.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => pkg.to_string(),
            }
        }
    }
}

fn is_likely_system_package(pkg: &str) -> bool {
    pkg.starts_with("com.android.")
        || pkg.starts_with("android.")
        || pkg == "android"
        || pkg.starts_with("org.blissos.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adb_port_maps_deterministically_from_vsock_cid() {
        assert_eq!(adb_port_for_cid(10), 5555);
        assert_eq!(adb_port_for_cid(11), 5556);
        assert_eq!(adb_port_for_cid(15), 5560);
        assert_eq!(adb_port_for_cid(3), 5555);
    }

    #[test]
    fn parses_pm_list_packages_with_friendly_labels() {
        let raw =
            "package:org.videolan.vlc\npackage:com.aurora.store\npackage:com.example.mygame\n";
        let apps = parse_pm_packages_output(raw, true);
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].package_name, "com.aurora.store");
        assert_eq!(apps[0].label, "Aurora Store");
        assert_eq!(apps[1].package_name, "com.example.mygame");
        assert_eq!(apps[1].label, "Mygame");
        assert_eq!(apps[2].package_name, "org.videolan.vlc");
        assert_eq!(apps[2].label, "VLC for Android");
    }
}
