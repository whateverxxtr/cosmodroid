//! `cosmodroid overlay` CLI subcommands managing modular read-only `EROFS` overlays
//! (`microG`, optional user ARM translator, and optional Google Services layers).

use std::path::Path;

use anyhow::{Result, bail};
use cosmodroid_core::CosmoDroidPaths;
use cosmodroid_image::{OverlayInstallSpec, OverlayManager, overlay_kind_code, parse_overlay_kind};

use crate::OverlayAction;

pub async fn handle_overlay(action: OverlayAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    paths.ensure_all()?;
    let mgr = OverlayManager::new(paths)?;

    match action {
        OverlayAction::List => list_overlays(&mgr)?,
        OverlayAction::Install {
            id,
            name,
            kind,
            version,
            description,
            source,
            sha256,
            min_api,
            max_api,
        } => {
            let parsed_kind = parse_overlay_kind(&kind)?;
            let display_name = name.unwrap_or_else(|| id.clone());
            let spec = OverlayInstallSpec {
                id,
                name: display_name,
                kind: parsed_kind,
                version,
                description,
                expected_sha256: sha256,
                enable_on_install: true,
                min_api,
                max_api,
            };
            let rec = if source.starts_with("http://") || source.starts_with("https://") {
                mgr.install_from_url(&spec, &source).await?
            } else {
                mgr.install_from_local_file(&spec, Path::new(&source))
                    .await?
            };
            println!(
                "Installed overlay '{}' ({}, {}, {} bytes, sha256={}) [enabled].",
                rec.id,
                overlay_kind_code(rec.kind),
                format_api_range(rec.min_api, rec.max_api),
                rec.size_bytes,
                rec.sha256
            );
        }
        OverlayAction::Enable { id } => {
            let rec = mgr.set_enabled(&id, true)?;
            println!("Enabled overlay '{}'.", rec.id);
        }
        OverlayAction::Disable { id } => {
            let rec = mgr.set_enabled(&id, false)?;
            println!("Disabled overlay '{}'.", rec.id);
        }
        OverlayAction::Verify { id, all } => {
            if all {
                let verified = mgr.verify_all().await?;
                println!(
                    "OK: verified {} installed overlay(s): {}",
                    verified.len(),
                    if verified.is_empty() {
                        "none".into()
                    } else {
                        verified.join(", ")
                    }
                );
            } else if let Some(target_id) = id {
                mgr.verify(&target_id).await?;
                println!("OK: overlay '{target_id}' passed SHA-256 verification.");
            } else {
                bail!("provide an <ID> or pass --all to verify every installed overlay");
            }
        }
        OverlayAction::Remove { id } => {
            if mgr.remove(&id)? {
                println!("Removed overlay '{id}'.");
            } else {
                println!("Overlay '{id}' was not installed.");
            }
        }
    }

    Ok(())
}

fn list_overlays(mgr: &OverlayManager) -> Result<()> {
    let items = mgr.list()?;
    if items.is_empty() {
        println!(
            "No modular overlays installed yet. Install open-source microG or a custom EROFS overlay with `cosmodroid overlay install`."
        );
        return Ok(());
    }
    for item in items {
        let state = if item.enabled { "enabled" } else { "disabled" };
        let api_span = format_api_range(item.min_api, item.max_api);
        println!(
            "{:<20} | {:<15} | {:<8} | v{:<8} | {:<11} | {} KiB | {}",
            item.id,
            overlay_kind_code(item.kind),
            state,
            item.version,
            api_span,
            item.size_bytes / 1024,
            item.name
        );
    }
    Ok(())
}

fn format_api_range(min_api: Option<u32>, max_api: Option<u32>) -> String {
    match (min_api, max_api) {
        (Some(lo), Some(hi)) => format!("API {lo}..={hi}"),
        (Some(lo), None) => format!("API >={lo}"),
        (None, Some(hi)) => format!("API <={hi}"),
        (None, None) => "API any".into(),
    }
}
