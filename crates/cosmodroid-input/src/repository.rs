//! Persistent `.ron` keymap profile repository under `CosmoDroidPaths::keymaps_dir()` with
//! community `.json` / `.ron` import and export support.

use std::fs;
use std::path::{Path, PathBuf};

use cosmodroid_core::CosmoDroidPaths;

use crate::{InputError, KeymapProfile};

/// Serialization format used when exporting keymapper profiles for sharing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Ron,
    Json,
}

/// Manages per-package `.ron` keymapper profiles under `~/.config/cosmodroid/keymaps/`.
#[derive(Debug, Clone)]
pub struct KeymapRepository {
    paths: CosmoDroidPaths,
}

impl KeymapRepository {
    /// Creates a [`KeymapRepository`] bound to `paths`.
    pub const fn new(paths: CosmoDroidPaths) -> Self {
        Self { paths }
    }

    /// Returns the filesystem path for a package's `.ron` keymapper profile.
    pub fn profile_path(&self, package_name: &str) -> Result<PathBuf, InputError> {
        validate_package_name(package_name)?;
        Ok(self.paths.keymaps_dir().join(format!("{package_name}.ron")))
    }

    /// Lists all saved keymapper profiles sorted deterministically by package name.
    pub fn list_profiles(&self) -> Result<Vec<KeymapProfile>, InputError> {
        let dir = self.paths.keymaps_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut profiles = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|source| InputError::Io {
            path: dir.clone(),
            source,
        })?;

        for entry in entries.flatten() {
            let path = entry.path();
            let is_ron = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ron"));
            if !is_ron || !path.is_file() {
                continue;
            }
            let raw = fs::read_to_string(&path).map_err(|source| InputError::Io {
                path: path.clone(),
                source,
            })?;
            profiles.push(KeymapProfile::from_ron(&raw)?);
        }

        profiles.sort_by(|a, b| a.package_name.cmp(&b.package_name));
        Ok(profiles)
    }

    /// Loads a saved profile if one exists for `package_name`.
    pub fn load_profile_if_exists(
        &self,
        package_name: &str,
    ) -> Result<Option<KeymapProfile>, InputError> {
        let path = self.profile_path(package_name)?;
        if !path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path).map_err(|source| InputError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(Some(KeymapProfile::from_ron(&raw)?))
    }

    /// Loads a saved profile or returns [`InputError::ProfileNotFound`].
    pub fn load_profile(&self, package_name: &str) -> Result<KeymapProfile, InputError> {
        self.load_profile_if_exists(package_name)?
            .ok_or_else(|| InputError::ProfileNotFound(package_name.to_string()))
    }

    /// Atomically persists `profile` as `<keymaps_dir>/<package_name>.ron`.
    pub fn save_profile(&self, profile: &KeymapProfile) -> Result<PathBuf, InputError> {
        let path = self.profile_path(&profile.package_name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| InputError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let encoded = profile.to_ron_pretty()?;
        let tmp = path.with_extension("ron.tmp");
        fs::write(&tmp, format!("{encoded}\n")).map_err(|source| InputError::Io {
            path: tmp.clone(),
            source,
        })?;
        fs::rename(&tmp, &path).map_err(|source| InputError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }

    /// Deletes a saved profile from disk. Returns `true` if a file was removed.
    pub fn delete_profile(&self, package_name: &str) -> Result<bool, InputError> {
        let path = self.profile_path(package_name)?;
        if !path.is_file() {
            return Ok(false);
        }
        fs::remove_file(&path).map_err(|source| InputError::Io { path, source })?;
        Ok(true)
    }

    /// Exports a saved profile to `dest_path` in either `.ron` or community `.json` format.
    pub fn export_profile(
        &self,
        package_name: &str,
        dest_path: &Path,
        format: ExportFormat,
    ) -> Result<KeymapProfile, InputError> {
        let profile = self.load_profile(package_name)?;
        if let Some(parent) = dest_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| InputError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let payload = match format {
            ExportFormat::Ron => profile.to_ron_pretty()?,
            ExportFormat::Json => profile.to_json_pretty()?,
        };
        fs::write(dest_path, format!("{payload}\n")).map_err(|source| InputError::Io {
            path: dest_path.to_path_buf(),
            source,
        })?;
        Ok(profile)
    }

    /// Imports a `.ron` or `.json` community profile from `src_path` and persists it in the repository.
    pub fn import_profile(&self, src_path: &Path) -> Result<KeymapProfile, InputError> {
        let raw = fs::read_to_string(src_path).map_err(|source| InputError::Io {
            path: src_path.to_path_buf(),
            source,
        })?;
        let profile = KeymapProfile::parse_auto(&raw)?;
        self.save_profile(&profile)?;
        Ok(profile)
    }
}

fn validate_package_name(pkg: &str) -> Result<(), InputError> {
    if pkg.is_empty()
        || pkg.contains("..")
        || !pkg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    {
        return Err(InputError::InvalidPackage(pkg.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn repository_saves_lists_exports_json_imports_and_deletes_profiles() {
        let root = std::env::temp_dir().join(format!("cd-km-repo-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        let repo = KeymapRepository::new(paths);

        let rpg = KeymapProfile::rpg_template("com.example.actionrpg");
        repo.save_profile(&rpg).unwrap();

        let listed = repo.list_profiles().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].package_name, "com.example.actionrpg");

        // Export to community JSON, delete, then re-import cleanly
        let json_out = root.join("community-rpg.json");
        repo.export_profile("com.example.actionrpg", &json_out, ExportFormat::Json)
            .unwrap();
        assert!(repo.delete_profile("com.example.actionrpg").unwrap());
        assert_eq!(repo.list_profiles().unwrap().len(), 0);

        let imported = repo.import_profile(&json_out).unwrap();
        assert_eq!(imported, rpg);
        assert_eq!(repo.list_profiles().unwrap().len(), 1);

        // Path traversal package ID is rejected
        assert!(matches!(
            repo.profile_path("../evil"),
            Err(InputError::InvalidPackage(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
