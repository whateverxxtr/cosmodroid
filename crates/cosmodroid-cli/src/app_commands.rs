//! `cosmodroid app` subcommand handlers communicating through `cosmodroid-daemon` -> `guest-agent`.

use anyhow::{Context, Result, bail};
use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonRequest, DaemonResponse, keycodes};

use crate::AppAction;
use crate::commands::resolve_instance;

pub async fn handle_app(action: AppAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());

    match action {
        AppAction::List {
            instance,
            include_system,
        } => list_apps(&paths, &repo, &instance, include_system).await,
        AppAction::Install {
            instance,
            package_name,
            files,
            grant_permissions,
        } => {
            let inst = resolve_instance(&repo, &instance)?;
            send_ok(
                &paths,
                "install",
                DaemonRequest::InstallLocalApk {
                    instance_id: inst.id.to_string(),
                    package_name: package_name.clone(),
                    apk_paths: files,
                    grant_permissions,
                },
            )
            .await?;
            println!("Installed '{package_name}' into '{}'.", inst.name);
            Ok(())
        }
        AppAction::Launch {
            instance,
            package_name,
            single_window,
        } => {
            let inst = resolve_instance(&repo, &instance)?;
            send_ok(
                &paths,
                "launch",
                DaemonRequest::LaunchApp {
                    instance_id: inst.id.to_string(),
                    package_name: package_name.clone(),
                    single_window,
                },
            )
            .await?;
            println!("Launched '{package_name}' inside '{}'.", inst.name);
            Ok(())
        }
        AppAction::Stop {
            instance,
            package_name,
        } => {
            let inst = resolve_instance(&repo, &instance)?;
            send_ok(
                &paths,
                "stop",
                DaemonRequest::StopApp {
                    instance_id: inst.id.to_string(),
                    package_name: package_name.clone(),
                },
            )
            .await?;
            println!("Stopped '{package_name}' inside '{}'.", inst.name);
            Ok(())
        }
        AppAction::Key { instance, key } => {
            let inst = resolve_instance(&repo, &instance)?;
            let keycode = parse_android_key(&key)?;
            send_ok(
                &paths,
                "key",
                DaemonRequest::InjectKeyEvent {
                    instance_id: inst.id.to_string(),
                    keycode,
                },
            )
            .await?;
            println!(
                "Sent Android key '{key}' (keycode={keycode}) to '{}'.",
                inst.name
            );
            Ok(())
        }
        AppAction::Clipboard { instance, text } => {
            let inst = resolve_instance(&repo, &instance)?;
            send_ok(
                &paths,
                "clipboard",
                DaemonRequest::SetGuestClipboard {
                    instance_id: inst.id.to_string(),
                    text,
                },
            )
            .await?;
            println!("Synced clipboard text to '{}'.", inst.name);
            Ok(())
        }
    }
}

async fn list_apps(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    instance: &str,
    include_system: bool,
) -> Result<()> {
    let inst = resolve_instance(repo, instance)?;
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;

    match client
        .call(DaemonRequest::ListGuestApps {
            instance_id: inst.id.to_string(),
            include_system,
        })
        .await?
    {
        DaemonResponse::GuestApps { apps } => {
            if apps.is_empty() {
                println!("No apps found in '{}'.", inst.name);
                return Ok(());
            }
            for app in apps {
                let tag = if app.is_system_app { "system" } else { "user" };
                println!("{:<36} | {:<20} | {tag}", app.package_name, app.label);
            }
            Ok(())
        }
        DaemonResponse::Error { code, message } => bail!("list apps failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

async fn send_ok(paths: &CosmoDroidPaths, verb: &str, request: DaemonRequest) -> Result<()> {
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;
    match client.call(request).await? {
        DaemonResponse::Ok => Ok(()),
        DaemonResponse::Error { code, message } => bail!("{verb} failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

fn parse_android_key(raw: &str) -> Result<u32> {
    match raw.to_ascii_lowercase().as_str() {
        "home" => Ok(keycodes::KEYCODE_HOME),
        "back" => Ok(keycodes::KEYCODE_BACK),
        "recents" | "overview" => Ok(keycodes::KEYCODE_APP_SWITCH),
        "vol-up" | "volume-up" => Ok(keycodes::KEYCODE_VOLUME_UP),
        "vol-down" | "volume-down" => Ok(keycodes::KEYCODE_VOLUME_DOWN),
        other => other.parse::<u32>().with_context(|| {
            format!(
                "unknown key '{other}' (use home, back, recents, vol-up, vol-down, or a numeric Android keycode)"
            )
        }),
    }
}
