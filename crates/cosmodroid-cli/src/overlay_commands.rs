//! `cosmodroid overlay` CLI subcommands managing modular read-only `EROFS` overlays
//! (`microG`, optional user ARM translator, and optional Google Services layers).

use std::path::Path;

use anyhow::Result;
use cosmodroid_core::CosmoDroidPaths;
use cosmodroid_image::{OverlayInstallSpec, OverlayManager, overlay_kind_code, parse_overlay_kind};

use crate::OverlayAction;

pub async fn handle_overlay(action: OverlayAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    paths.ensure_all()?;
    let mgr = OverlayManager::new(paths)?;

    match action {
        OverlayAction::List => {
            let items = mgr.list()?;
            if items.is_empty() {
                println!(
                    "No modular overlays installed yet. Install open-source microG or a custom EROFS overlay with `cosmodroid overlay install`."
                );
                return Ok(());
            }
            for item in items {
                let state = if item.enabled { "enabled" } else { "disabled" };
                println!(
                    "{:<20} | {:<15} | {:<8} | v{:<8} | {} KiB | {}",
                    item.id,
                    overlay_kind_code(item.kind),
                    state,
                    item.version,
                    item.size_bytes / 1024,
                    item.name
                );
            }
        }
        OverlayAction::Install {
            id,
            name,
            kind,
            version,
            description,
            source,
            sha256,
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
            };
            let rec = if source.starts_with("http://") || source.starts_with("https://") {
                mgr.install_from_url(&spec, &source).await?
            } else {
                mgr.install_from_local_file(&spec, Path::new(&source))
                    .await?
            };
            println!(
                "Installed overlay '{}' ({}, {} bytes, sha256={}) [enabled].",
                rec.id,
                overlay_kind_code(rec.kind),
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
        OverlayAction::Verify { id } => {
            mgr.verify(&id).await?;
            println!("OK: overlay '{id}' passed SHA-256 verification.");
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
