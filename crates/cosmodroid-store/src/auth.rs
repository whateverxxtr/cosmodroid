//! Persistent, owner-only (`0600`) storage for [`PlayAuthSession`] credentials.
//!
//! Stores either an Aurora-compatible anonymous dispenser token or a personal Google Play
//! `FDFE` session under `~/.config/cosmodroid/play_session.json`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::StoreError;
use crate::google_play::PlayAuthSession;

/// Manages atomic persistence of a [`PlayAuthSession`] inside the user's config directory.
#[derive(Debug, Clone)]
pub struct PlayAuthStore {
    path: PathBuf,
}

impl PlayAuthStore {
    /// Creates a store rooted at `<config_dir>/play_session.json`.
    pub fn in_config_dir(config_dir: &Path) -> Self {
        Self {
            path: config_dir.join("play_session.json"),
        }
    }

    /// Returns the underlying JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads the saved [`PlayAuthSession`], returning `Ok(None)` if no session is saved yet.
    pub fn load(&self) -> Result<Option<PlayAuthSession>, StoreError> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&self.path).map_err(|err| {
            StoreError::Io(format!("failed reading {}: {err}", self.path.display()))
        })?;
        let session = serde_json::from_str::<PlayAuthSession>(&raw)
            .map_err(|err| StoreError::Protocol(format!("invalid play_session.json: {err}")))?;
        Ok(Some(session))
    }

    /// Atomically persists `session` with `0600` owner-only permissions on Unix.
    pub fn save(&self, session: &PlayAuthSession) -> Result<(), StoreError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                StoreError::Io(format!("failed creating {}: {err}", parent.display()))
            })?;
        }

        let payload = serde_json::to_vec_pretty(session)
            .map_err(|err| StoreError::Protocol(format!("failed encoding session: {err}")))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, payload)
            .map_err(|err| StoreError::Io(format!("failed writing {}: {err}", tmp.display())))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o600);
            fs::set_permissions(&tmp, perms).map_err(|err| {
                StoreError::Io(format!(
                    "failed setting 0600 permissions on {}: {err}",
                    tmp.display()
                ))
            })?;
        }

        fs::rename(&tmp, &self.path).map_err(|err| {
            StoreError::Io(format!("failed replacing {}: {err}", self.path.display()))
        })?;
        Ok(())
    }

    /// Deletes any stored [`PlayAuthSession`] from disk.
    pub fn clear(&self) -> Result<bool, StoreError> {
        if !self.path.exists() {
            return Ok(false);
        }
        fs::remove_file(&self.path).map_err(|err| {
            StoreError::Io(format!("failed removing {}: {err}", self.path.display()))
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn saves_loads_sets_0600_and_clears_play_session() {
        let dir = std::env::temp_dir().join(format!("cd-auth-{}", Uuid::new_v4()));
        let store = PlayAuthStore::in_config_dir(&dir);
        assert_eq!(store.load().unwrap(), None);

        let session = PlayAuthSession {
            email: "anon@example.invalid".into(),
            auth_token: "secret-token".into(),
            gsf_id: "390000111222".into(),
            device_checkin_consistency_token: Some("chk".into()),
            is_anonymous: true,
        };
        store.save(&session).unwrap();
        assert_eq!(store.load().unwrap(), Some(session));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(store.clear().unwrap());
        assert_eq!(store.load().unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
