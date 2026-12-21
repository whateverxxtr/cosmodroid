//! `cosmodroid store` subcommand handlers (Google Play + F-Droid search, one-click install,
//! and local `.xapk`/`.apkm`/`.apks` bundle unpacking).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonRequest, DaemonResponse, StoreSearchSummary};
use cosmodroid_store::{StoreAggregator, compatibility_badge_code, unpack_package_bundle};

use crate::StoreAction;
use crate::commands::resolve_instance;

pub async fn handle_store(action: StoreAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());

    match action {
        StoreAction::Search {
            query,
            limit,
            direct,
        } => handle_search(&paths, &query, limit, direct).await,
        StoreAction::Install {
            instance,
            package_name,
            source,
        } => handle_install(&paths, &repo, &instance, package_name, source).await,
        StoreAction::Unpack { bundle, out } => handle_unpack(&bundle, out),
    }
}

async fn handle_search(
    paths: &CosmoDroidPaths,
    query: &str,
    limit: usize,
    direct: bool,
) -> Result<()> {
    let items = if !direct
        && let Ok(mut client) =
            DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await
    {
        match client
            .call(DaemonRequest::SearchStore {
                query: query.to_string(),
                limit,
            })
            .await?
        {
            DaemonResponse::StoreResults { items } => items,
            DaemonResponse::Error { code, message } => {
                bail!("store search failed ({code}): {message}");
            }
            other => bail!("unexpected daemon reply: {other:?}"),
        }
    } else {
        if !direct {
            eprintln!("note: cosmodroid-daemon offline, querying store providers directly...");
        }
        let agg = StoreAggregator::with_default_providers(Some(paths.store_cache_dir()))?;
        agg.search(query, limit)
            .await?
            .into_iter()
            .map(|d| StoreSearchSummary {
                package_name: d.package_name,
                title: d.title,
                developer: d.developer,
                rating: d.rating,
                icon_url: d.icon_url,
                source: d.source.as_code().to_string(),
                compatibility: compatibility_badge_code(d.compatibility).to_string(),
            })
            .collect()
    };

    if items.is_empty() {
        println!("No store results found for '{query}'.");
        return Ok(());
    }

    for item in items {
        let rating = item
            .rating
            .map_or_else(|| "-".to_string(), |r| format!("{r:.1}*"));
        println!(
            "{:<36} | {:<24} | {:<11} | {:<5} | {}",
            item.package_name, item.title, item.source, rating, item.compatibility
        );
    }

    Ok(())
}

async fn handle_install(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    instance: &str,
    package_name: String,
    source: String,
) -> Result<()> {
    let inst = resolve_instance(repo, instance)?;
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;

    match client
        .call(DaemonRequest::InstallApp {
            instance_id: inst.id.to_string(),
            package_name: package_name.clone(),
            source: source.clone(),
        })
        .await?
    {
        DaemonResponse::Ok => {
            println!(
                "Installed '{package_name}' (source={source}) into '{}' ({}).",
                inst.name, inst.id
            );
            Ok(())
        }
        DaemonResponse::Error { code, message } => {
            bail!("store install failed ({code}): {message}")
        }
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

fn handle_unpack(bundle: &std::path::Path, out: Option<PathBuf>) -> Result<()> {
    let dest = out.unwrap_or_else(|| {
        let stem = bundle
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("bundle");
        bundle
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(format!("{stem}-unpacked"))
    });

    let unpacked = unpack_package_bundle(bundle, &dest)?;
    println!("Unpacked bundle into {}", dest.display());
    if let Some(pkg) = &unpacked.package_name {
        println!("  package : {pkg}");
    }
    if let Some(title) = &unpacked.title {
        println!("  title   : {title}");
    }
    println!("  apks    : {}", unpacked.apk_paths.len());
    for apk in &unpacked.apk_paths {
        println!("    - {}", apk.display());
    }
    if !unpacked.obb_paths.is_empty() {
        println!("  obbs    : {}", unpacked.obb_paths.len());
        for obb in &unpacked.obb_paths {
            println!("    - {}", obb.display());
        }
    }
    Ok(())
}
