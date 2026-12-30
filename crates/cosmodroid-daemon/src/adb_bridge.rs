//! Fallback `ADB-over-TCP` bridge for standard `x86_64` Android images (such as Bliss OS)
//! that do not ship `cosmodroid-guest-agent` over `AF_VSOCK`.
//!
//! When `QEMU` launches with `hostfwd=tcp:127.0.0.1:<port>-:5555`, this module transparently
//! installs APKs / Split-APKs / OBBs, lists installed packages, launches or stops apps,
//! injects navigation keyevents, and updates the guest clipboard via `adb -s 127.0.0.1:<port>`.

use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use cosmodroid_proto::{InstalledAppInfo, PackagePart, PackagePartKind};
use tokio::process::Command;
use tokio::time::timeout;
use tracing::{debug, info};
use zip::ZipArchive;

const ADB_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const ADB_BOOT_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const ADB_CMD_TIMEOUT: Duration = Duration::from_secs(20);
const ADB_APK_PULL_TIMEOUT: Duration = Duration::from_secs(8);
const ADB_INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_NEW_ICON_PULLS_PER_LIST: usize = 16;
const MAX_ICON_BYTES: usize = 512 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Computes the deterministic localhost TCP port forwarded to Android guest port `5555`
/// for an instance's `vsock_cid` (CID `10` -> `5555`, CID `11` -> `5556`, ...).
#[must_use]
pub fn adb_port_for_cid(vsock_cid: u32) -> u16 {
    let offset = u16::try_from(vsock_cid.saturating_sub(10)).unwrap_or(0);
    5555u16.saturating_add(offset)
}

/// Returns `true` once the Android guest reports `sys.boot_completed == 1` over ADB.
pub async fn check_boot_completed(port: u16) -> bool {
    let serial = format!("127.0.0.1:{port}");
    let Ok(conn) = run_adb(&["connect", &serial], ADB_BOOT_PROBE_TIMEOUT).await else {
        return false;
    };
    let combined = format!("{}\n{}", conn.stdout, conn.stderr).to_ascii_lowercase();
    if !combined.contains("connected to") && !combined.contains("already connected") {
        return false;
    }
    let Ok(out) = run_adb(
        &["-s", &serial, "shell", "getprop", "sys.boot_completed"],
        ADB_BOOT_PROBE_TIMEOUT,
    )
    .await
    else {
        return false;
    };
    out.success && out.stdout.trim() == "1"
}

/// Hides Android's top status bar and bottom navigation bar (`immersive.full=*`), suppresses
/// Android's fullscreen reminder banner, and disables guest screen-off sleep so apps look native.
pub async fn apply_immersive_zero_bars(port: u16) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let cmds: &[&[&str]] = &[
        &[
            "-s",
            &serial,
            "shell",
            "settings",
            "put",
            "global",
            "policy_control",
            "immersive.full=*",
        ],
        &[
            "-s",
            &serial,
            "shell",
            "settings",
            "put",
            "secure",
            "immersive_mode_confirmations",
            "confirmed",
        ],
        &[
            "-s",
            &serial,
            "shell",
            "settings",
            "put",
            "system",
            "screen_off_timeout",
            "2147483647",
        ],
    ];
    for args in cmds {
        let _ = run_adb(args, ADB_CMD_TIMEOUT).await;
    }
    info!(
        serial,
        "applied immersive.full=* zero-bar mode to Android guest"
    );
    Ok(())
}

/// Queries the currently focused foreground Android package via `dumpsys window` / `dumpsys activity`.
pub async fn query_foreground_package(port: u16) -> Option<String> {
    let serial = format!("127.0.0.1:{port}");
    let out = run_adb(
        &["-s", &serial, "shell", "dumpsys", "window", "windows"],
        ADB_BOOT_PROBE_TIMEOUT,
    )
    .await
    .ok()?;
    if out.success
        && let Some(pkg) = parse_foreground_package_from_dumpsys(&out.stdout)
    {
        return Some(pkg);
    }
    let act = run_adb(
        &["-s", &serial, "shell", "dumpsys", "activity", "activities"],
        ADB_BOOT_PROBE_TIMEOUT,
    )
    .await
    .ok()?;
    if act.success {
        return parse_foreground_package_from_dumpsys(&act.stdout);
    }
    None
}

/// Extracts the active Android package name from `dumpsys window` or `dumpsys activity` output.
#[must_use]
pub fn parse_foreground_package_from_dumpsys(raw: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "mCurrentFocus=Window{",
        "mFocusedApp=ActivityRecord{",
        "topResumedActivity=ActivityRecord{",
        "mResumedActivity: ActivityRecord{",
    ];
    for marker in MARKERS {
        for line in raw.lines() {
            let Some(after) = line.split_once(marker).map(|(_, rhs)| rhs) else {
                continue;
            };
            if let Some(pkg) = extract_component_package(after) {
                return Some(pkg);
            }
        }
    }
    None
}

fn extract_component_package(fragment: &str) -> Option<String> {
    for token in fragment.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '{' | '}' | ',' | ';'));
        if let Some((pkg, activity)) = cleaned.split_once('/')
            && !pkg.is_empty()
            && !activity.is_empty()
            && pkg.contains('.')
            && pkg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Some(pkg.to_string());
        }
    }
    None
}

/// Returns `true` when `pkg` is a known Android home launcher / desktop shell package
/// (used by `CosmoDroid`'s "Zero Android Desktop" auto-return guard).
#[must_use]
pub fn is_android_launcher_package(pkg: &str) -> bool {
    let lower = pkg.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    matches!(
        lower.as_str(),
        "com.android.launcher"
            | "com.android.launcher2"
            | "com.android.launcher3"
            | "com.google.android.apps.nexuslauncher"
            | "com.blissos.launcher"
            | "org.blissos.launcher"
            | "foundation.e.blisslauncher"
            | "com.farmerbb.taskbar"
            | "com.farmerbb.taskbar.support"
            | "ch.deletescape.lawnchair"
            | "ch.deletescape.lawnchair.plah"
            | "com.android.tv.launcher"
            | "com.android.car.carlauncher"
            | "com.android.systemui"
    ) || lower.contains("launcher3")
        || (lower.contains("bliss") && lower.contains("launcher"))
}

/// Clamps requested guest display dimensions to safe even pixels and reasonable DPI bounds.
#[must_use]
pub fn clamp_display_geometry(width: u32, height: u32, dpi: u32) -> (u32, u32, u32) {
    let w = (width.clamp(480, 3840) / 2) * 2;
    let h = (height.clamp(480, 2160) / 2) * 2;
    let d = dpi.clamp(120, 480);
    (w, h, d)
}

/// Dynamically resizes Android's framebuffer (`wm size` + `wm density`) to match the host
/// `CosmoDroid` viewport edge-to-edge without black letterbox bars, then re-applies immersive mode.
pub async fn set_display_geometry(
    port: u16,
    width: u32,
    height: u32,
    dpi: u32,
) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let (w, h, d) = clamp_display_geometry(width, height, dpi);
    let size_arg = format!("{w}x{h}");
    let dpi_arg = d.to_string();

    let sz = run_adb(
        &["-s", &serial, "shell", "wm", "size", &size_arg],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !sz.success {
        return Err((
            "adb_resize_failed".into(),
            non_empty_detail(&sz.stdout, &sz.stderr),
        ));
    }
    let _ = run_adb(
        &["-s", &serial, "shell", "wm", "density", &dpi_arg],
        ADB_CMD_TIMEOUT,
    )
    .await;
    let _ = apply_immersive_zero_bars(port).await;
    info!(
        serial,
        width = w,
        height = h,
        dpi = d,
        "resized Android guest display"
    );
    Ok(())
}

/// Injects Unicode text (including Turkish characters `ğ, ü, ş, ı, İ, ö, ç` and pasted strings)
/// into the focused Android text field via Android 12+ clipboard + `KEYCODE_PASTE` (`279`),
/// falling back to `input text` for simple ASCII strings.
pub async fn input_unicode_text(port: u16, text: &str) -> Result<(), (String, String)> {
    if text.is_empty() {
        return Ok(());
    }
    let serial = ensure_connected(port).await?;
    let simple_ascii = text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b',' | b'-' | b'_' | b' '));
    if simple_ascii {
        let escaped = text.replace(' ', "%s");
        let out = run_adb(
            &["-s", &serial, "shell", "input", "text", &escaped],
            ADB_CMD_TIMEOUT,
        )
        .await?;
        if out.success {
            return Ok(());
        }
    }

    let quoted = posix_shell_quote(text);
    let clip = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "cmd",
            "clipboard",
            "set-text",
            &quoted,
        ],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !clip.success {
        return Err((
            "adb_unicode_input_failed".into(),
            non_empty_detail(&clip.stdout, &clip.stderr),
        ));
    }
    let paste = run_adb(
        &["-s", &serial, "shell", "input", "keyevent", "279"],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if !paste.success {
        return Err((
            "adb_paste_failed".into(),
            non_empty_detail(&paste.stdout, &paste.stderr),
        ));
    }
    Ok(())
}

/// Safely quotes arbitrary UTF-8 text for Android's POSIX `/system/bin/sh` (`adb shell`).
#[must_use]
fn posix_shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Pushes a host file into Android's `/sdcard/Download/CosmoDroid/` directory and broadcasts
/// `MEDIA_SCANNER_SCAN_FILE` so photos, videos, and documents appear immediately in Android apps.
pub async fn push_file_and_scan(port: u16, host_path: &Path) -> Result<String, (String, String)> {
    if !host_path.is_file() {
        return Err((
            "file_not_found".into(),
            format!("Dosya bulunamadı: {}", host_path.display()),
        ));
    }
    let raw_name = host_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("dosya");
    let safe_name = sanitize_guest_filename(raw_name);
    let guest_dir = "/sdcard/Download/CosmoDroid";
    let guest_path = format!("{guest_dir}/{safe_name}");
    let host_str = host_path.to_string_lossy().into_owned();

    let serial = ensure_connected(port).await?;
    let _ = run_adb(
        &["-s", &serial, "shell", "mkdir", "-p", guest_dir],
        ADB_CMD_TIMEOUT,
    )
    .await;
    let push = run_adb(
        &["-s", &serial, "push", &host_str, &guest_path],
        ADB_INSTALL_TIMEOUT,
    )
    .await?;
    if !push.success {
        return Err((
            "adb_push_failed".into(),
            format!(
                "Dosya Android'e aktarılamadı: {}",
                non_empty_detail(&push.stdout, &push.stderr)
            ),
        ));
    }
    let file_uri = format!("file://{guest_path}");
    let _ = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "am",
            "broadcast",
            "-a",
            "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
            "-d",
            &file_uri,
        ],
        ADB_CMD_TIMEOUT,
    )
    .await;
    info!(serial, guest_path, "pushed host file to Android guest");
    Ok(guest_path)
}

#[must_use]
pub fn sanitize_guest_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        "cosmodroid_file".into()
    } else {
        trimmed.replace(' ', "_")
    }
}

/// Active user-facing Android notification extracted from `dumpsys notification --noredact`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestNotificationRecord {
    pub key: String,
    pub package_name: String,
    pub title: String,
    pub text: String,
}

/// Polls active user-app notifications inside the running Android guest over ADB.
pub async fn query_active_notifications(port: u16) -> Vec<GuestNotificationRecord> {
    let Ok(serial) = ensure_connected(port).await else {
        return Vec::new();
    };
    let Ok(out) = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "dumpsys",
            "notification",
            "--noredact",
        ],
        ADB_CONNECT_TIMEOUT,
    )
    .await
    else {
        return Vec::new();
    };
    if !out.success {
        return Vec::new();
    }
    parse_notifications_from_dumpsys(&out.stdout)
}

/// Parses user-facing notifications from Android 12–15 `dumpsys notification --noredact` output,
/// filtering out low-level system notifications (`android`, `systemui`, `downloads`, etc.).
#[must_use]
pub fn parse_notifications_from_dumpsys(raw: &str) -> Vec<GuestNotificationRecord> {
    let mut records = Vec::new();
    let mut current: Option<GuestNotificationRecord> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("NotificationRecord(") {
            flush_notification_record(&mut current, &mut records);
            if let Some(pkg) = extract_token_after(trimmed, "pkg=") {
                let key = extract_token_after(trimmed, "key=")
                    .map_or_else(|| pkg.clone(), |k| k.trim_end_matches(':').to_string());
                current = Some(GuestNotificationRecord {
                    key,
                    package_name: pkg,
                    title: String::new(),
                    text: String::new(),
                });
            }
            continue;
        }
        let Some(rec) = current.as_mut() else {
            continue;
        };
        if let Some(val) = trimmed.strip_prefix("android.title=") {
            if let Some(clean) = clean_dumpsys_extra_value(val) {
                rec.title = clean;
            }
        } else if let Some(val) = trimmed
            .strip_prefix("android.text=")
            .or_else(|| trimmed.strip_prefix("android.bigText="))
            && rec.text.is_empty()
            && let Some(clean) = clean_dumpsys_extra_value(val)
        {
            rec.text = clean;
        }
    }
    flush_notification_record(&mut current, &mut records);
    records
}

fn flush_notification_record(
    current: &mut Option<GuestNotificationRecord>,
    out: &mut Vec<GuestNotificationRecord>,
) {
    let Some(rec) = current.take() else {
        return;
    };
    if is_noisy_system_notification_pkg(&rec.package_name)
        || (rec.title.is_empty() && rec.text.is_empty())
    {
        return;
    }
    out.push(rec);
}

fn is_noisy_system_notification_pkg(pkg: &str) -> bool {
    matches!(
        pkg,
        "android"
            | "com.android.systemui"
            | "com.android.providers.downloads"
            | "com.android.shell"
            | "com.android.vending"
            | "com.android.settings"
    ) || is_android_launcher_package(pkg)
}

fn extract_token_after(line: &str, prefix: &str) -> Option<String> {
    let rest = line.split(prefix).nth(1)?;
    let token = rest
        .split(|c: char| c.is_whitespace() || c == ')' || c == ',')
        .next()?
        .trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn clean_dumpsys_extra_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return None;
    }
    let unwrapped = if let Some(inner) = trimmed
        .strip_prefix("String (")
        .or_else(|| trimmed.strip_prefix("SpannableString ("))
        .or_else(|| trimmed.strip_prefix("SpannedString ("))
    {
        inner.strip_suffix(')').unwrap_or(inner)
    } else {
        trimmed
    };
    let clean = unwrapped.trim();
    if clean.is_empty() || clean == "null" || clean.starts_with("String [length=") {
        None
    } else {
        Some(clean.chars().take(200).collect())
    }
}

/// Mutes or unmutes Android's media audio stream over ADB (`cmd media_session volume`).
pub async fn set_guest_audio_mute(port: u16, muted: bool) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let level = if muted { "0" } else { "10" };
    let out = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "cmd",
            "media_session",
            "volume",
            "--stream",
            "3",
            "--set",
            level,
        ],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if out.success {
        return Ok(());
    }
    let fallback = run_adb(
        &["-s", &serial, "shell", "input", "keyevent", "164"],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if fallback.success {
        return Ok(());
    }
    Err((
        "adb_mute_failed".into(),
        non_empty_detail(&out.stdout, &out.stderr),
    ))
}

/// Injects a single tap (`x2 = None`) or timed swipe (`x2 = Some(...)`) into Android over ADB.
pub async fn inject_guest_gesture(
    port: u16,
    x1: u32,
    y1: u32,
    x2: Option<u32>,
    y2: Option<u32>,
    duration_ms: u32,
) -> Result<(), (String, String)> {
    let serial = ensure_connected(port).await?;
    let xs1 = x1.to_string();
    let ys1 = y1.to_string();
    let out = if let (Some(tx), Some(ty)) = (x2, y2) {
        let xs2 = tx.to_string();
        let ys2 = ty.to_string();
        let dur = duration_ms.clamp(30, 4_000).to_string();
        run_adb(
            &[
                "-s", &serial, "shell", "input", "swipe", &xs1, &ys1, &xs2, &ys2, &dur,
            ],
            ADB_CMD_TIMEOUT,
        )
        .await?
    } else {
        run_adb(
            &["-s", &serial, "shell", "input", "tap", &xs1, &ys1],
            ADB_CONNECT_TIMEOUT,
        )
        .await?
    };
    if !out.success {
        return Err((
            "adb_gesture_failed".into(),
            non_empty_detail(&out.stdout, &out.stderr),
        ));
    }
    Ok(())
}

/// Captures a raw PNG screenshot from Android (`adb exec-out screencap -p`) and writes it atomically.
pub async fn capture_screenshot_png(
    port: u16,
    output_path: &Path,
) -> Result<u64, (String, String)> {
    let serial = ensure_connected(port).await?;
    let cmd_out = tokio::time::timeout(
        ADB_CMD_TIMEOUT,
        Command::new("adb")
            .args(["-s", &serial, "exec-out", "screencap", "-p"])
            .output(),
    )
    .await
    .map_err(|_| {
        (
            "adb_timeout".into(),
            "Android ekran görüntüsü zaman aşımına uğradı.".into(),
        )
    })?
    .map_err(|e| ("adb_io".into(), e.to_string()))?;

    if !cmd_out.status.success()
        || cmd_out.stdout.len() < 8
        || &cmd_out.stdout[..8] != b"\x89PNG\r\n\x1a\n"
    {
        return Err((
            "adb_screencap_failed".into(),
            "ADB screencap geçerli bir PNG görüntüsü üretemedi.".into(),
        ));
    }

    if let Some(parent) = output_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| ("io_error".into(), e.to_string()))?;
    }
    let tmp = output_path.with_extension("png.tmp");
    tokio::fs::write(&tmp, &cmd_out.stdout)
        .await
        .map_err(|e| ("io_error".into(), e.to_string()))?;
    tokio::fs::rename(&tmp, output_path)
        .await
        .map_err(|e| ("io_error".into(), e.to_string()))?;
    Ok(cmd_out.stdout.len() as u64)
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
    list_installed_apps_cached(port, include_system, None, None).await
}

/// Lists installed Android packages via `adb shell pm list packages -f` and populates
/// cached or freshly extracted PNG app icons (and optional `aapt` labels) for third-party apps.
pub async fn list_installed_apps_cached(
    port: u16,
    include_system: bool,
    guest_icon_cache: Option<&Path>,
    store_icon_cache: Option<&Path>,
) -> Result<Vec<InstalledAppInfo>, (String, String)> {
    let serial = ensure_connected(port).await?;
    let mut args = vec!["-s", &serial, "shell", "pm", "list", "packages", "-f"];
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

    let entries = parse_pm_packages_with_paths(&out.stdout, !include_system);
    if let Some(dir) = guest_icon_cache {
        let _ = fs::create_dir_all(dir);
    }

    let mut apps = Vec::with_capacity(entries.len());
    let mut pulled_count = 0usize;

    for (mut info, apk_path) in entries {
        if let Some(cached_label) = read_cached_label(guest_icon_cache, &info.package_name) {
            info.label = cached_label;
        }
        if let Some(bytes) = read_cached_icon(store_icon_cache, &info.package_name)
            .or_else(|| read_cached_icon(guest_icon_cache, &info.package_name))
        {
            info.icon_png = Some(bytes);
        } else if !info.is_system_app
            && pulled_count < MAX_NEW_ICON_PULLS_PER_LIST
            && !has_icon_miss_marker(guest_icon_cache, &info.package_name)
            && let Some(remote_apk) = apk_path.as_deref()
        {
            pulled_count += 1;
            let (icon_opt, label_opt) =
                pull_and_extract_apk_metadata(&serial, &info.package_name, remote_apk).await;
            if let Some(label) = label_opt {
                write_cached_label(guest_icon_cache, &info.package_name, &label);
                info.label = label;
            }
            if let Some(bytes) = icon_opt {
                write_cached_icon(guest_icon_cache, &info.package_name, &bytes);
                info.icon_png = Some(bytes);
            } else {
                write_icon_miss_marker(guest_icon_cache, &info.package_name);
            }
        }
        apps.push(info);
    }

    apps.sort_by_key(|a| a.label.to_lowercase());
    Ok(apps)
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
    let quoted = posix_shell_quote(text);
    let out = run_adb(
        &[
            "-s",
            &serial,
            "shell",
            "cmd",
            "clipboard",
            "set-text",
            &quoted,
        ],
        ADB_CMD_TIMEOUT,
    )
    .await?;
    if out.success {
        return Ok(());
    }
    // Fallback for older Android versions: input text directly if short single-line
    if !text.contains('\n') && text.len() <= 256 {
        let escaped = posix_shell_quote(&text.replace(' ', "%s"));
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

/// Parses `pm list packages -f` (`package:/data/app/.../base.apk=org.videolan.vlc`) as well
/// as plain `package:org.videolan.vlc` lines into `(InstalledAppInfo, Option<apk_path>)`.
#[must_use]
pub fn parse_pm_packages_with_paths(
    raw: &str,
    third_party_only: bool,
) -> Vec<(InstalledAppInfo, Option<String>)> {
    let mut apps: Vec<(InstalledAppInfo, Option<String>)> = raw
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix("package:")?.trim();
            if rest.is_empty() {
                return None;
            }
            let (apk_path, pkg) = match rest.rsplit_once('=') {
                Some((path, pkg_name)) if path.starts_with('/') && !pkg_name.trim().is_empty() => {
                    (Some(path.trim().to_string()), pkg_name.trim())
                }
                _ => (None, rest),
            };
            if pkg.is_empty() {
                return None;
            }
            Some((
                InstalledAppInfo {
                    label: friendly_label_from_package(pkg),
                    package_name: pkg.to_string(),
                    version_name: String::new(),
                    version_code: 0,
                    is_system_app: !third_party_only && is_likely_system_package(pkg),
                    icon_png: None,
                },
                apk_path,
            ))
        })
        .collect();
    apps.sort_by_key(|(a, _)| a.label.to_lowercase());
    apps.dedup_by(|(a, _), (b, _)| a.package_name == b.package_name);
    apps
}

async fn pull_and_extract_apk_metadata(
    serial: &str,
    package_name: &str,
    remote_apk: &str,
) -> (Option<Vec<u8>>, Option<String>) {
    let tmp_path = std::env::temp_dir().join(format!(
        "cosmodroid-apk-{}-{}.apk",
        sanitize_pkg_filename(package_name),
        std::process::id()
    ));
    let tmp_str = tmp_path.to_string_lossy().into_owned();
    let pulled = run_adb(
        &["-s", serial, "pull", remote_apk, &tmp_str],
        ADB_APK_PULL_TIMEOUT,
    )
    .await;
    if !pulled.is_ok_and(|o| o.success) || !tmp_path.is_file() {
        let _ = fs::remove_file(&tmp_path);
        return (None, None);
    }

    let label = extract_aapt_label(&tmp_path).await;
    let path_for_zip = tmp_path.clone();
    let icon =
        tokio::task::spawn_blocking(move || extract_best_icon_png_from_apk_file(&path_for_zip))
            .await
            .ok()
            .flatten();
    let _ = fs::remove_file(&tmp_path);
    (icon, label)
}

async fn extract_aapt_label(apk_path: &Path) -> Option<String> {
    let mut cmd = Command::new("aapt");
    cmd.args(["dump", "badging"])
        .arg(apk_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = timeout(Duration::from_secs(3), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_aapt_application_label(&text)
}

fn parse_aapt_application_label(badging: &str) -> Option<String> {
    for prefix in ["application-label-tr:'", "application-label:'"] {
        for line in badging.lines() {
            if let Some(rest) = line.strip_prefix(prefix)
                && let Some(end) = rest.find('\'')
            {
                let label = rest[..end].trim();
                if !label.is_empty() {
                    return Some(label.to_string());
                }
            }
        }
    }
    None
}

fn extract_best_icon_png_from_apk_file(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut zip = ZipArchive::new(file).ok()?;
    extract_best_icon_png_from_zip(&mut zip)
}

/// Scans an Android APK archive in pure safe Rust and returns the highest-priority valid PNG
/// launcher icon (preferring `xxxhdpi`/`xxhdpi` `ic_launcher_round.png` / `ic_launcher.png`).
#[must_use]
pub fn extract_best_icon_png_from_zip<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Option<Vec<u8>> {
    let mut best_idx: Option<(i32, usize)> = None;
    for idx in 0..zip.len() {
        let Ok(entry) = zip.by_index(idx) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let size = usize::try_from(entry.size()).unwrap_or(usize::MAX);
        if !(64..=MAX_ICON_BYTES).contains(&size) {
            continue;
        }
        if let Some(score) = score_apk_icon_entry(&name, size)
            && best_idx.is_none_or(|(best_score, _)| score > best_score)
        {
            best_idx = Some((score, idx));
        }
    }

    let (_, winner_idx) = best_idx?;
    let mut entry = zip.by_index(winner_idx).ok()?;
    let mut buf = Vec::new();
    entry.read_to_end(&mut buf).ok()?;
    if buf.len() >= PNG_MAGIC.len() && buf.len() <= MAX_ICON_BYTES && &buf[..8] == PNG_MAGIC {
        Some(buf)
    } else {
        None
    }
}

fn score_apk_icon_entry(name: &str, size: usize) -> Option<i32> {
    let lower = name.to_ascii_lowercase();
    if !lower.starts_with("res/")
        || Path::new(&lower).extension().is_none_or(|ext| ext != "png")
        || lower.ends_with(".9.png")
    {
        return None;
    }
    let file_name = Path::new(&lower).file_name()?.to_str()?;
    if file_name.contains("background")
        || file_name.contains("monochrome")
        || file_name.starts_with("abc_")
        || file_name.contains("notification")
        || file_name.contains("stat_notify")
    {
        return None;
    }

    let base_score = if file_name == "ic_launcher_round.png" {
        500
    } else if file_name == "ic_launcher.png" {
        460
    } else if file_name.contains("ic_launcher") && !file_name.contains("foreground") {
        360
    } else if file_name.contains("launcher") && !file_name.contains("foreground") {
        320
    } else if file_name == "app_icon.png" || file_name == "icon.png" {
        280
    } else if file_name.contains("ic_launcher_foreground") {
        200
    } else {
        return None;
    };

    let dir_bonus = if lower.contains("mipmap") { 40 } else { 15 };
    let dpi_bonus = if lower.contains("xxxhdpi") {
        90
    } else if lower.contains("xxhdpi") {
        75
    } else if lower.contains("xhdpi") {
        55
    } else if lower.contains("hdpi") {
        35
    } else if lower.contains("mdpi") {
        15
    } else {
        25
    };
    let size_bonus = i32::try_from((size / 2048).min(40)).unwrap_or(0);
    Some(base_score + dir_bonus + dpi_bonus + size_bonus)
}

fn sanitize_pkg_filename(pkg: &str) -> String {
    pkg.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn cached_path(dir: Option<&Path>, pkg: &str, ext: &str) -> Option<PathBuf> {
    dir.map(|d| d.join(format!("{}.{ext}", sanitize_pkg_filename(pkg))))
}

fn read_cached_icon(dir: Option<&Path>, pkg: &str) -> Option<Vec<u8>> {
    let path = cached_path(dir, pkg, "png")?;
    let bytes = fs::read(path).ok()?;
    if bytes.len() >= PNG_MAGIC.len() && bytes.len() <= MAX_ICON_BYTES && &bytes[..8] == PNG_MAGIC {
        Some(bytes)
    } else {
        None
    }
}

fn write_cached_icon(dir: Option<&Path>, pkg: &str, bytes: &[u8]) {
    if let Some(path) = cached_path(dir, pkg, "png") {
        let _ = fs::write(path, bytes);
    }
}

fn read_cached_label(dir: Option<&Path>, pkg: &str) -> Option<String> {
    let path = cached_path(dir, pkg, "label")?;
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn write_cached_label(dir: Option<&Path>, pkg: &str, label: &str) {
    if let Some(path) = cached_path(dir, pkg, "label") {
        let _ = fs::write(path, label);
    }
}

fn has_icon_miss_marker(dir: Option<&Path>, pkg: &str) -> bool {
    cached_path(dir, pkg, "none").is_some_and(|p| p.exists())
}

fn write_icon_miss_marker(dir: Option<&Path>, pkg: &str) {
    if let Some(path) = cached_path(dir, pkg, "none") {
        let _ = fs::write(path, b"");
    }
}

fn friendly_label_from_package(pkg: &str) -> String {
    match pkg {
        "org.videolan.vlc" => "VLC for Android".into(),
        "com.aurora.store" => "Aurora Store".into(),
        "org.fdroid.fdroid" => "F-Droid".into(),
        "com.innersloth.spacemafia" => "Among Us".into(),
        "com.roblox.client" => "Roblox".into(),
        "com.supercell.brawlstars" => "Brawl Stars".into(),
        "com.supercell.clashroyale" => "Clash Royale".into(),
        "com.supercell.clashofclans" => "Clash of Clans".into(),
        "com.dts.freefiremax" => "Free Fire MAX".into(),
        "com.dts.freefireth" => "Free Fire".into(),
        "com.tencent.ig" => "PUBG Mobile".into(),
        "com.miHoYo.GenshinImpact" => "Genshin Impact".into(),
        "com.riotgames.league.wildrift" => "Wild Rift".into(),
        "com.mobile.legends" => "Mobile Legends".into(),
        "com.axlebolt.standoff2" => "Standoff 2".into(),
        "com.mojang.minecraftpe" => "Minecraft".into(),
        "com.olzhas.carparking.multyplayer" => "Car Parking Multiplayer".into(),
        "com.firsttouchgames.dls7" => "Dream League Soccer".into(),
        "com.kiloo.subwaysurf" => "Subway Surfers".into(),
        "org.ppsspp.ppsspp" => "PPSSPP".into(),
        "com.retroarch" => "RetroArch".into(),
        "io.anuke.mindustry" => "Mindustry".into(),
        "com.termux" => "Termux".into(),
        "com.whatsapp" => "WhatsApp".into(),
        "com.instagram.android" => "Instagram".into(),
        "org.telegram.messenger" => "Telegram".into(),
        "com.discord" => "Discord".into(),
        "com.spotify.music" => "Spotify".into(),
        "com.google.android.youtube" => "YouTube".into(),
        "org.schabi.newpipe" => "NewPipe".into(),
        "org.mozilla.firefox" => "Firefox".into(),
        "com.android.chrome" => "Chrome".into(),
        "com.netflix.mediaclient" => "Netflix".into(),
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
    use std::io::{Cursor, Write};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    #[test]
    fn adb_port_maps_deterministically_from_vsock_cid() {
        assert_eq!(adb_port_for_cid(10), 5555);
        assert_eq!(adb_port_for_cid(11), 5556);
        assert_eq!(adb_port_for_cid(15), 5560);
        assert_eq!(adb_port_for_cid(3), 5555);
    }

    #[test]
    fn parses_pm_list_packages_with_and_without_apk_paths() {
        let raw = "\
package:/data/app/~~abc==/org.videolan.vlc-1==/base.apk=org.videolan.vlc
package:/data/app/~~def==/com.aurora.store-2==/base.apk=com.aurora.store
package:com.example.mygame
";
        let parsed = parse_pm_packages_with_paths(raw, true);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].0.package_name, "com.aurora.store");
        assert_eq!(parsed[0].0.label, "Aurora Store");
        assert_eq!(
            parsed[0].1.as_deref(),
            Some("/data/app/~~def==/com.aurora.store-2==/base.apk")
        );
        assert_eq!(parsed[1].0.package_name, "com.example.mygame");
        assert_eq!(parsed[1].0.label, "Mygame");
        assert_eq!(parsed[1].1, None);
        assert_eq!(parsed[2].0.package_name, "org.videolan.vlc");
        assert_eq!(parsed[2].0.label, "VLC for Android");
    }

    #[test]
    fn extracts_highest_dpi_launcher_png_from_apk_zip() {
        let mut raw_zip = Cursor::new(Vec::new());
        let mut low_png = PNG_MAGIC.to_vec();
        low_png.extend_from_slice(&[1u8; 200]);
        let mut hi_png = PNG_MAGIC.to_vec();
        hi_png.extend_from_slice(&[9u8; 400]);

        {
            let mut writer = ZipWriter::new(&mut raw_zip);
            let opts = SimpleFileOptions::default();
            writer
                .start_file("res/mipmap-mdpi-v4/ic_launcher.png", opts)
                .unwrap();
            writer.write_all(&low_png).unwrap();
            writer
                .start_file("res/mipmap-xxxhdpi-v4/ic_launcher_round.png", opts)
                .unwrap();
            writer.write_all(&hi_png).unwrap();
            writer
                .start_file("res/drawable-xxxhdpi/ic_launcher_background.png", opts)
                .unwrap();
            writer.write_all(&hi_png).unwrap();
            writer.finish().unwrap();
        }

        raw_zip.set_position(0);
        let mut archive = ZipArchive::new(raw_zip).unwrap();
        let extracted = extract_best_icon_png_from_zip(&mut archive).expect("icon png extracted");
        assert_eq!(extracted, hi_png);
    }

    #[test]
    fn parses_aapt_localized_and_default_application_labels() {
        let sample = "package: name='com.demo'\napplication-label:'Demo App'\napplication-label-tr:'Demo Uygulama'\n";
        assert_eq!(
            parse_aapt_application_label(sample).as_deref(),
            Some("Demo Uygulama")
        );
    }

    #[test]
    fn parses_foreground_package_and_classifies_android_launchers() {
        let dumpsys = "\
  mCurrentFocus=Window{1a2b3c4 u0 com.supercell.brawlstars/com.supercell.titan.GameApp}
  mFocusedApp=ActivityRecord{9a8b7c u0 com.supercell.brawlstars/.GameApp t42}
";
        let pkg = parse_foreground_package_from_dumpsys(dumpsys).unwrap();
        assert_eq!(pkg, "com.supercell.brawlstars");
        assert!(!is_android_launcher_package(&pkg));

        let launcher_dump = "  topResumedActivity=ActivityRecord{deadbeef u0 com.android.launcher3/.uioverrides.QuickstepLauncher t1}\n";
        let launcher_pkg = parse_foreground_package_from_dumpsys(launcher_dump).unwrap();
        assert_eq!(launcher_pkg, "com.android.launcher3");
        assert!(is_android_launcher_package(&launcher_pkg));
        assert!(is_android_launcher_package("foundation.e.blisslauncher"));
        assert!(is_android_launcher_package("com.farmerbb.taskbar"));
    }

    #[test]
    fn clamps_display_geometry_and_sanitizes_guest_filenames() {
        assert_eq!(clamp_display_geometry(1367, 769, 600), (1366, 768, 480));
        assert_eq!(clamp_display_geometry(200, 100, 80), (480, 480, 120));
        assert_eq!(
            sanitize_guest_filename("..ekran görüntüsü (1).png"),
            "ekran_görüntüsü__1_.png"
        );
    }

    #[test]
    fn quotes_turkish_and_shell_metacharacters_safely() {
        assert_eq!(
            posix_shell_quote("Türkiye'nin $100 & en iyisi; ğüşıİöç"),
            "'Türkiye'\\''nin $100 & en iyisi; ğüşıİöç'"
        );
    }

    #[test]
    fn parses_android_notifications_from_dumpsys_and_filters_system_noise() {
        let sample = "\
  NotificationRecord(0x1a2b3c: pkg=android user=UserHandle{0} id=1 tag=null key=0|android|1|null|1000: Notification(channel=USB))
    extras={
      android.title=String (USB debugging connected)
      android.text=String (Tap to turn off)
    }
  NotificationRecord(0x4d5e6f: pkg=com.whatsapp user=UserHandle{0} id=42 tag=chat key=0|com.whatsapp|42|chat|10120: Notification(channel=messages))
    extras={
      android.title=String (Ahmet)
      android.text=String (Akşam maça geliyor musun?)
    }
  NotificationRecord(0x7a8b9c: pkg=com.discord user=UserHandle{0} id=99 tag=dm key=0|com.discord|99|dm|10125: Notification(channel=dm))
    extras={
      android.title=Discord
      android.text=Yeni sesli sohbet daveti
    }
";
        let records = parse_notifications_from_dumpsys(sample);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].package_name, "com.whatsapp");
        assert_eq!(records[0].title, "Ahmet");
        assert_eq!(records[0].text, "Akşam maça geliyor musun?");
        assert_eq!(records[1].package_name, "com.discord");
        assert_eq!(records[1].title, "Discord");
        assert_eq!(records[1].text, "Yeni sesli sohbet daveti");
    }
}
