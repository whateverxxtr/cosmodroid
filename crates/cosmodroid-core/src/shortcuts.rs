//! COSMIC / `FreeDesktop` `.desktop` shortcut generator for installed Android applications.
//!
//! Creates per-app desktop launchers under `~/.local/share/applications/` so installed
//! Android apps and games appear directly inside the COSMIC Launcher / App Library and
//! can be pinned to the COSMIC Dock.

use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::APP_ID;
use crate::error::{CoreError, Result};

/// Metadata used to generate a `FreeDesktop` `.desktop` launcher for an Android app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppShortcutSpec {
    pub instance_id: Uuid,
    pub package_name: String,
    pub title: String,
    pub summary: Option<String>,
    pub icon_path: Option<PathBuf>,
    pub is_game: bool,
    pub single_window: bool,
}

/// Returns the standardized `.desktop` filename for a given Android package ID.
pub fn shortcut_filename(package_name: &str) -> String {
    let safe_pkg: String = package_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("cosmodroid-app-{safe_pkg}.desktop")
}

/// Resolves the standard XDG user applications directory (`$XDG_DATA_HOME/applications`
/// or `~/.local/share/applications`).
pub fn user_applications_dir() -> Result<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(xdg);
        if !path.as_os_str().is_empty() {
            return Ok(path.join("applications"));
        }
    }
    let home = std::env::var_os("HOME").ok_or(CoreError::XdgResolutionFailed)?;
    Ok(PathBuf::from(home).join(".local/share/applications"))
}

/// Renders the `FreeDesktop` `.desktop` file contents for an Android app.
pub fn render_desktop_entry(spec: &AppShortcutSpec) -> String {
    let single_flag = if spec.single_window {
        " --single-window"
    } else {
        ""
    };
    let exec = format!(
        "cosmodroid app launch {} {}{single_flag}",
        spec.instance_id, spec.package_name
    );
    let icon = spec
        .icon_path
        .as_ref()
        .map_or_else(|| APP_ID.to_string(), |p| p.display().to_string());
    let comment = spec
        .summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Android app running via CosmoDroid");
    let categories = if spec.is_game {
        "Game;Emulator;"
    } else {
        "Utility;Emulator;"
    };

    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment={}\n\
         Exec={exec}\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories={categories}\n\
         StartupNotify=true\n\
         StartupWMClass=cosmodroid-app-{}\n\
         X-CosmoDroid-Package={}\n\
         X-CosmoDroid-Instance={}\n",
        sanitize_desktop_value(&spec.title),
        sanitize_desktop_value(comment),
        spec.package_name,
        spec.package_name,
        spec.instance_id
    )
}

/// Atomically writes a `.desktop` file inside `applications_dir` and returns its path.
pub fn write_app_shortcut(applications_dir: &Path, spec: &AppShortcutSpec) -> Result<PathBuf> {
    fs::create_dir_all(applications_dir).map_err(|source| CoreError::Io {
        path: applications_dir.to_path_buf(),
        source,
    })?;

    let target = applications_dir.join(shortcut_filename(&spec.package_name));
    let tmp = target.with_extension("desktop.tmp");
    let content = render_desktop_entry(spec);

    fs::write(&tmp, content).map_err(|source| CoreError::Io {
        path: tmp.clone(),
        source,
    })?;
    fs::rename(&tmp, &target).map_err(|source| CoreError::Io {
        path: target.clone(),
        source,
    })?;

    Ok(target)
}

/// Removes a previously generated Android app `.desktop` launcher if present.
pub fn remove_app_shortcut(applications_dir: &Path, package_name: &str) -> Result<bool> {
    let target = applications_dir.join(shortcut_filename(package_name));
    if !target.exists() {
        return Ok(false);
    }
    fs::remove_file(&target).map_err(|source| CoreError::Io {
        path: target,
        source,
    })?;
    Ok(true)
}

fn sanitize_desktop_value(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removes_cosmic_desktop_shortcut() {
        let dir = std::env::temp_dir().join(format!("cosmodroid-apps-{}", Uuid::new_v4()));
        let spec = AppShortcutSpec {
            instance_id: Uuid::nil(),
            package_name: "com.supercell.brawlstars".into(),
            title: "Brawl Stars".into(),
            summary: Some("3v3 action game".into()),
            icon_path: None,
            is_game: true,
            single_window: true,
        };

        let path = write_app_shortcut(&dir, &spec).unwrap();
        assert!(path.is_file());
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("Name=Brawl Stars"));
        assert!(body.contains("Exec=cosmodroid app launch 00000000-0000-0000-0000-000000000000 com.supercell.brawlstars --single-window"));
        assert!(body.contains("Categories=Game;Emulator;"));
        assert!(body.contains("X-CosmoDroid-Package=com.supercell.brawlstars"));

        assert!(remove_app_shortcut(&dir, "com.supercell.brawlstars").unwrap());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
