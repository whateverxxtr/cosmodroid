//! `cosmodroid store` subcommand handlers (Google Play + F-Droid search, rich details,
//! update checking, Play auth management, live-progress install, and bundle unpacking).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonEvent, DaemonRequest, DaemonResponse, StoreSearchSummary};
use cosmodroid_store::{
    CompatibilityDatabase, PlayAuthStore, StoreAggregator, StoreSource, compatibility_badge_code,
    unpack_package_bundle,
};

use crate::commands::resolve_instance;
use crate::{StoreAction, StoreAuthAction};

pub async fn handle_store(action: StoreAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());

    match action {
        StoreAction::Search {
            query,
            limit,
            direct,
        } => handle_search(&paths, &query, limit, direct).await,
        StoreAction::Details {
            package_name,
            source,
        } => handle_details(&paths, &package_name, &source).await,
        StoreAction::Install {
            instance,
            package_name,
            source,
        } => handle_install(&paths, &repo, &instance, package_name, source).await,
        StoreAction::Updates { instance } => handle_updates(&paths, &repo, &instance).await,
        StoreAction::Auth { action } => handle_auth(&paths, action).await,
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
        let compat = CompatibilityDatabase::load_from_config_dir(&paths.config_dir);
        let agg = StoreAggregator::with_default_providers(Some(paths.store_cache_dir()))?
            .with_compatibility_db(compat);
        agg.search(query, limit)
            .await?
            .into_iter()
            .map(|d| StoreSearchSummary {
                package_name: d.package_name,
                title: d.title,
                developer: d.developer,
                summary: d.summary,
                rating: d.rating,
                icon_url: d.icon_url,
                cached_icon_path: None,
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

async fn handle_details(paths: &CosmoDroidPaths, package_name: &str, source: &str) -> Result<()> {
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        match client
            .call(DaemonRequest::GetStoreDetails {
                package_name: package_name.to_string(),
                source: source.to_string(),
            })
            .await?
        {
            DaemonResponse::StoreDetails { details } => {
                println!("{} ({})", details.title, details.package_name);
                println!("  developer     : {}", details.developer);
                println!("  source        : {}", details.source);
                println!(
                    "  version       : {} (code {})",
                    details.version_name, details.version_code
                );
                println!("  compatibility : {}", details.compatibility);
                if let Some(note) = &details.compatibility_note {
                    println!("  compat note   : {note}");
                }
                if let Some(gpu) = &details.recommended_gpu {
                    println!("  rec. GPU      : {gpu}");
                }
                if let Some(icon) = &details.cached_icon_path {
                    println!("  cached icon   : {icon}");
                }
                if !details.description.is_empty() {
                    println!("\n{}", details.description);
                }
                return Ok(());
            }
            DaemonResponse::Error { code, message } => {
                bail!("store details failed ({code}): {message}");
            }
            other => bail!("unexpected daemon reply: {other:?}"),
        }
    }

    let compat = CompatibilityDatabase::load_from_config_dir(&paths.config_dir);
    let agg = StoreAggregator::with_default_providers(Some(paths.store_cache_dir()))?
        .with_compatibility_db(compat);
    let d = agg
        .details(package_name, StoreSource::from_source_hint(source))
        .await?;
    let entry = agg.compatibility_for(&d.package_name);
    println!("{} ({})", d.title, d.package_name);
    println!("  developer     : {}", d.developer);
    println!("  source        : {}", d.source.as_code());
    println!(
        "  version       : {} (code {})",
        d.version_name, d.version_code
    );
    println!(
        "  compatibility : {}",
        compatibility_badge_code(entry.badge)
    );
    if let Some(note) = entry.note {
        println!("  compat note   : {note}");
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
    let sock = paths.daemon_socket();
    let mut client = DaemonClient::connect(&sock, "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;

    // Subscribe to live install progress events on a companion connection
    let sock_evt = sock.clone();
    let pkg_filter = package_name.clone();
    let inst_filter = inst.id.to_string();
    let progress_task = tokio::spawn(async move {
        if let Ok(mut sub) = DaemonClient::connect(&sock_evt, "cosmodroid-cli-progress").await
            && sub.subscribe_events().await.is_ok()
        {
            while let Ok(Some(evt)) = sub.next_event().await {
                if let DaemonEvent::AppInstallProgress {
                    instance_id,
                    package_name,
                    percent,
                    stage,
                } = evt
                    && instance_id == inst_filter
                    && package_name == pkg_filter
                {
                    eprintln!("  [{percent:>3}%] {stage}");
                }
            }
        }
    });

    let response = client
        .call(DaemonRequest::InstallApp {
            instance_id: inst.id.to_string(),
            package_name: package_name.clone(),
            source: source.clone(),
        })
        .await?;
    progress_task.abort();

    match response {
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

async fn handle_updates(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    instance: &str,
) -> Result<()> {
    let inst = resolve_instance(repo, instance)?;
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;

    match client
        .call(DaemonRequest::CheckAppUpdates {
            instance_id: inst.id.to_string(),
        })
        .await?
    {
        DaemonResponse::AppUpdates { updates } => {
            if updates.is_empty() {
                println!("All user apps in '{}' are up to date.", inst.name);
                return Ok(());
            }
            println!("Available updates for '{}':", inst.name);
            for u in updates {
                println!(
                    "  {:<34} | {} (v{} -> v{} [{}]) | {}",
                    u.package_name,
                    u.title,
                    u.installed_version_code,
                    u.available_version_code,
                    u.available_version_name,
                    u.source
                );
            }
            Ok(())
        }
        DaemonResponse::Error { code, message } => {
            bail!("update check failed ({code}): {message}")
        }
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

async fn handle_auth(paths: &CosmoDroidPaths, action: StoreAuthAction) -> Result<()> {
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        let req = match action {
            StoreAuthAction::Status => DaemonRequest::GetPlayAuthStatus,
            StoreAuthAction::Anonymous { dispenser_url } => {
                DaemonRequest::AuthenticatePlayAnonymous { dispenser_url }
            }
            StoreAuthAction::Login {
                email,
                token,
                gsf_id,
            } => DaemonRequest::SetPlaySession {
                email,
                auth_token: token,
                gsf_id,
            },
            StoreAuthAction::Logout => DaemonRequest::ClearPlaySession,
        };
        match client.call(req).await? {
            DaemonResponse::PlayAuthStatus {
                authenticated,
                email,
                is_anonymous,
                dispenser_url,
            } => {
                println!("Google Play Auth Status:");
                println!("  authenticated : {authenticated}");
                if let Some(e) = email {
                    let kind = if is_anonymous {
                        "anonymous"
                    } else {
                        "personal"
                    };
                    println!("  account       : {e} ({kind})");
                }
                if let Some(url) = dispenser_url {
                    println!("  dispenser_url : {url}");
                }
                return Ok(());
            }
            DaemonResponse::Ok => {
                println!("Signed out and cleared stored Google Play session.");
                return Ok(());
            }
            DaemonResponse::Error { code, message } => {
                bail!("store auth failed ({code}): {message}")
            }
            other => bail!("unexpected daemon reply: {other:?}"),
        }
    }

    // Offline local fallback for status / logout
    let auth_store = PlayAuthStore::in_config_dir(&paths.config_dir);
    match action {
        StoreAuthAction::Status => match auth_store.load()? {
            Some(s) => println!(
                "Google Play Session (offline): {} ({})",
                s.email,
                if s.is_anonymous {
                    "anonymous"
                } else {
                    "personal"
                }
            ),
            None => println!("Google Play Session: not signed in"),
        },
        StoreAuthAction::Logout => {
            auth_store.clear()?;
            println!("Cleared local Google Play session.");
        }
        StoreAuthAction::Login {
            email,
            token,
            gsf_id,
        } => {
            auth_store.save(&cosmodroid_store::PlayAuthSession {
                email: email.clone(),
                auth_token: token,
                gsf_id,
                device_checkin_consistency_token: None,
                is_anonymous: false,
            })?;
            println!("Saved Google Play session for {email} (0600).");
        }
        StoreAuthAction::Anonymous { .. } => {
            bail!("start `cosmodroid-daemon` first to authenticate with an anonymous dispenser");
        }
    }
    Ok(())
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
