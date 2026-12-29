//! `cosmodroid keymap` and `cosmodroid gamepad` CLI subcommands managing per-app `.ron` /
//! community `.json` keymapper profiles and Linux gamepad discovery.

use anyhow::{Context, Result, bail};
use cosmodroid_core::CosmoDroidPaths;
use cosmodroid_input::{
    ExportFormat, KeymapPresetKind, KeymapProfile, KeymapRepository, enumerate_linux_gamepads,
    probe_wayland_pointer_support,
};

use crate::{GamepadAction, KeymapAction};

pub fn handle_keymap(action: KeymapAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    paths.ensure_all()?;
    let repo = KeymapRepository::new(paths);

    match action {
        KeymapAction::List => {
            let profiles = repo.list_profiles()?;
            if profiles.is_empty() {
                println!(
                    "No keymap profiles saved yet. Create one with `cosmodroid keymap preset <package_name> --kind fps|moba|rpg`."
                );
                return Ok(());
            }
            for p in profiles {
                println!(
                    "{:<32} | {:<32} | {:>2} bindings | {:?}",
                    p.package_name,
                    p.profile_name,
                    p.bindings.len(),
                    p.gamepad_mode
                );
            }
        }
        KeymapAction::Show { package_name, json } => {
            let profile = repo.load_profile(&package_name)?;
            if json {
                println!("{}", profile.to_json_pretty()?);
            } else {
                println!("{}", profile.to_ron_pretty()?);
            }
        }
        KeymapAction::Preset { package_name, kind } => {
            let preset = KeymapPresetKind::parse(&kind).with_context(|| {
                format!("unknown preset kind '{kind}' (expected fps, moba, or rpg)")
            })?;
            let profile = KeymapProfile::from_preset(&package_name, preset);
            let path = repo.save_profile(&profile)?;
            println!(
                "Saved {} preset '{}' for '{}' ({} bindings) at {}",
                kind.to_ascii_lowercase(),
                profile.profile_name,
                profile.package_name,
                profile.bindings.len(),
                path.display()
            );
        }
        KeymapAction::Export {
            package_name,
            out,
            format,
        } => {
            let fmt = match format.trim().to_ascii_lowercase().as_str() {
                "ron" => ExportFormat::Ron,
                "json" => ExportFormat::Json,
                other => bail!("unknown export format '{other}' (expected ron or json)"),
            };
            let profile = repo.export_profile(&package_name, &out, fmt)?;
            println!(
                "Exported keymap '{}' ({}) to {}",
                profile.package_name,
                format.to_ascii_lowercase(),
                out.display()
            );
        }
        KeymapAction::Import { file } => {
            let profile = repo.import_profile(&file)?;
            println!(
                "Imported keymap '{}' ('{}', {} bindings) into repository.",
                profile.package_name,
                profile.profile_name,
                profile.bindings.len()
            );
        }
        KeymapAction::Delete { package_name } => {
            if repo.delete_profile(&package_name)? {
                println!("Deleted keymap profile for '{package_name}'.");
            } else {
                println!("No keymap profile found for '{package_name}'.");
            }
        }
    }

    Ok(())
}

pub fn handle_gamepad(action: GamepadAction) {
    match action {
        GamepadAction::List => {
            let wayland = probe_wayland_pointer_support();
            println!("Wayland FPS Lock : {}", wayland.summary);
            let pads = enumerate_linux_gamepads();
            if pads.is_empty() {
                println!("Connected Gamepads: none detected under /sys/class/input/js*");
                return;
            }
            println!("Connected Gamepads ({}):", pads.len());
            for pad in pads {
                let vid_pid = match (pad.vendor_id, pad.product_id) {
                    (Some(v), Some(p)) => format!("{v:04x}:{p:04x}"),
                    _ => "unknown".into(),
                };
                println!(
                    "  {:<6} | {:<22} | {:<10} | {} | {}",
                    pad.id,
                    pad.layout.label(),
                    vid_pid,
                    pad.device_path,
                    pad.name
                );
            }
        }
    }
}
