//! Privacy-redacted support & diagnostics bundle generator (`.zip`) safe for GitHub Issues.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
use cosmodroid_doctor::HostReport;
use cosmodroid_image::{HttpImageManager, OverlayManager};
use serde::{Deserialize, Serialize};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::UpdaterError;

const MAX_LOG_TAIL_BYTES: usize = 64 * 1024;

/// Summary of an exported privacy-redacted diagnostics archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBundleSummary {
    pub output_path: PathBuf,
    pub file_count: usize,
    pub size_bytes: u64,
    pub excluded_secrets: Vec<String>,
}

/// Redacts home paths, email addresses, and bearer/OAuth/AAS tokens from logs and configs.
pub fn redact_sensitive_text(input: &str, home_dir: Option<&str>) -> String {
    let mut text = input.to_string();
    if let Some(home) = home_dir
        && !home.trim().is_empty()
    {
        text = text.replace(home, "/home/[REDACTED]");
    }

    let mut out_lines = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("auth_token")
            || lower.contains("aas_et/")
            || lower.contains("bearer ")
            || lower.contains("gsf_id")
            || lower.contains("password")
        {
            let prefix = line
                .split_once(':')
                .or_else(|| line.split_once('='))
                .map_or("secret", |(k, _)| k.trim());
            out_lines.push(format!("{prefix}: [REDACTED_SECRET]"));
            continue;
        }
        out_lines.push(redact_emails_in_line(line));
    }
    out_lines.join("\n")
}

fn redact_emails_in_line(line: &str) -> String {
    line.split(' ')
        .map(|tok| {
            let trimmed = tok.trim_matches(|c: char| {
                matches!(c, '"' | '\'' | ',' | ';' | '<' | '>' | '(' | ')')
            });
            if let Some((local, domain)) = trimmed.split_once('@')
                && !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
            {
                tok.replace(trimmed, "[REDACTED_EMAIL]")
            } else {
                tok.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Exports a redacted `.zip` support bundle containing `doctor`, `config.ron`, instance summaries,
/// installed images/overlays, and trimmed VM logs — explicitly excluding `play_session.json`.
pub fn export_support_bundle(
    paths: &CosmoDroidPaths,
    report: &HostReport,
    output_zip: &Path,
) -> Result<SupportBundleSummary, UpdaterError> {
    if let Some(parent) = output_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let home = std::env::var("HOME").ok();
    let file = File::create(output_zip)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    let mut file_count = 0usize;

    // 1. Metadata header
    let meta = serde_json::json!({
        "generated_at": Utc::now().to_rfc3339(),
        "cosmodroid_version": cosmodroid_core::APP_VERSION,
        "arch": std::env::consts::ARCH,
        "redacted": true,
    });
    write_zip_text(
        &mut zip,
        "bundle-info.json",
        &serde_json::to_string_pretty(&meta)?,
        opts,
    )?;
    file_count += 1;

    // 2. Doctor report (redacted)
    let doctor_json =
        redact_sensitive_text(&serde_json::to_string_pretty(report)?, home.as_deref());
    write_zip_text(&mut zip, "doctor-report.json", &doctor_json, opts)?;
    file_count += 1;

    // 3. Global config (redacted; never includes play_session.json)
    let repo = ConfigRepository::new(paths.clone());
    if let Ok(raw_cfg) = fs::read_to_string(repo.global_config_path()) {
        let safe_cfg = redact_sensitive_text(&raw_cfg, home.as_deref());
        write_zip_text(&mut zip, "config-redacted.ron", &safe_cfg, opts)?;
        file_count += 1;
    }

    // 4. Instances summary + trimmed VM logs
    let instances = repo.list_instances().unwrap_or_default();
    let inst_json =
        redact_sensitive_text(&serde_json::to_string_pretty(&instances)?, home.as_deref());
    write_zip_text(&mut zip, "instances.json", &inst_json, opts)?;
    file_count += 1;

    for inst in &instances {
        let dir = paths.instance_dir(inst.id);
        for log_name in ["qemu.log", "crosvm.log"] {
            let log_path = dir.join(log_name);
            if let Ok(bytes) = fs::read(&log_path) {
                let start = bytes.len().saturating_sub(MAX_LOG_TAIL_BYTES);
                let tail = String::from_utf8_lossy(&bytes[start..]);
                let safe = redact_sensitive_text(&tail, home.as_deref());
                write_zip_text(
                    &mut zip,
                    &format!("logs/{}-{log_name}", inst.id),
                    &safe,
                    opts,
                )?;
                file_count += 1;
            }
        }
    }

    // 5. Images & overlays inventory
    let images = HttpImageManager::new(paths.clone())
        .and_then(|mgr| mgr.list_installed_manifests())
        .unwrap_or_default();
    let overlays = OverlayManager::new(paths.clone())
        .and_then(|mgr| mgr.list())
        .unwrap_or_default();
    let inv = serde_json::json!({
        "images": images,
        "overlays": overlays,
    });
    let inv_json = redact_sensitive_text(&serde_json::to_string_pretty(&inv)?, home.as_deref());
    write_zip_text(&mut zip, "images-and-overlays.json", &inv_json, opts)?;
    file_count += 1;

    let mut finished = zip.finish()?;
    finished.flush()?;
    let size_bytes = fs::metadata(output_zip)?.len();

    Ok(SupportBundleSummary {
        output_path: output_zip.to_path_buf(),
        file_count,
        size_bytes,
        excluded_secrets: vec!["play_session.json".into(), "Ed25519 private keys".into()],
    })
}

fn write_zip_text(
    zip: &mut ZipWriter<File>,
    name: &str,
    content: &str,
    opts: SimpleFileOptions,
) -> Result<(), UpdaterError> {
    zip.start_file(name, opts)?;
    zip.write_all(content.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_core::{GpuBackend, HypervisorKind, InstanceConfig};
    use cosmodroid_doctor::ReadinessLevel;
    use std::io::Read;
    use uuid::Uuid;
    use zip::ZipArchive;

    #[test]
    fn redacts_home_paths_emails_and_play_tokens() {
        let raw = "user=/home/alice/games\nemail=alice@example.com\nauth_token: secret_xyz_123\n";
        let safe = redact_sensitive_text(raw, Some("/home/alice"));
        assert!(!safe.contains("alice"));
        assert!(!safe.contains("secret_xyz_123"));
        assert!(safe.contains("/home/[REDACTED]/games"));
        assert!(safe.contains("[REDACTED_EMAIL]"));
        assert!(safe.contains("[REDACTED_SECRET]"));
    }

    #[test]
    fn support_bundle_excludes_play_session_and_redacts_logs() {
        let root = std::env::temp_dir().join(format!("cd-sup-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        let repo = ConfigRepository::new(paths.clone());
        repo.save_global_config(&repo.load_global_config().unwrap())
            .unwrap();
        // Seed secret session file that must NEVER be bundled
        fs::write(
            paths.config_dir.join("play_session.json"),
            r#"{"auth_token":"TOP_SECRET"}"#,
        )
        .unwrap();

        let inst = InstanceConfig::new_default("Debug VM", "aosp-15", 5);
        repo.save_instance(&inst).unwrap();
        fs::write(
            paths.instance_dir(inst.id).join("qemu.log"),
            "boot ok user@secret.org\nauth_token: leak_me\n",
        )
        .unwrap();

        let report = HostReport {
            arch: "x86_64".into(),
            readiness: ReadinessLevel::Ready,
            recommended_hypervisor: HypervisorKind::Qemu,
            recommended_gpu_backend: GpuBackend::Venus,
            recommended_vcpus: 4,
            recommended_memory_mib: 4096,
            cosmic_detected: true,
            crosvm_available: false,
            crosvm_supports_gfxstream: false,
            total_host_ram_mib: 16_384,
            gpus: Vec::new(),
            checks: Vec::new(),
        };

        let out_zip = root.join("support-bundle.zip");
        let summary = export_support_bundle(&paths, &report, &out_zip).unwrap();
        assert!(summary.file_count >= 5);

        let mut archive = ZipArchive::new(File::open(&out_zip).unwrap()).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            let mut f = archive.by_index(i).unwrap();
            names.push(f.name().unwrap().into_owned());
            let mut body = String::new();
            f.read_to_string(&mut body).unwrap();
            assert!(!body.contains("TOP_SECRET"));
            assert!(!body.contains("leak_me"));
            assert!(!body.contains("user@secret.org"));
        }
        assert!(!names.iter().any(|n| n.contains("play_session")));
        let _ = fs::remove_dir_all(&root);
    }
}
