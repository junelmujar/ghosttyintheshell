use crate::model::{Entry, EntryCategory, Folder, FolderId, UiPreferences};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use thiserror::Error;

const APP_SUPPORT_DIR_NAME: &str = "Shellbay";
const CONFIG_FILE_NAME: &str = "config.json";

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("unable to determine user home directory")]
    NoHomeDir,
    #[error("I/O error accessing config at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid JSON in config at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub preferences: UiPreferences,
}

impl AppConfig {
    /// Clears any `entry.folder_id` that references a missing folder or a folder in another category.
    pub fn sanitize_folders(&mut self) {
        let folder_cats: HashMap<&FolderId, EntryCategory> =
            self.folders.iter().map(|f| (&f.id, f.category)).collect();
        for entry in &mut self.entries {
            if let Some(ref fid) = entry.folder_id {
                let valid = folder_cats
                    .get(fid)
                    .is_some_and(|&cat| cat == entry.category());
                if !valid {
                    entry.folder_id = None;
                }
            }
        }
    }
}

const fn default_schema_version() -> u32 {
    1
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            folders: Vec::new(),
            entries: Vec::new(),
            preferences: UiPreferences::default(),
        }
    }
}

pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn default_store() -> Result<Self, StorageError> {
        let home = std::env::var_os("HOME").ok_or(StorageError::NoHomeDir)?;
        let path = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join(APP_SUPPORT_DIR_NAME)
            .join(CONFIG_FILE_NAME);
        Ok(Self { path })
    }

    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_or_default(&self) -> Result<AppConfig, StorageError> {
        if !self.path.exists() {
            return Ok(AppConfig::default());
        }
        let raw = fs::read_to_string(&self.path).map_err(|source| StorageError::Io {
            path: self.path.clone(),
            source,
        })?;
        let mut config: AppConfig =
            serde_json::from_str(&raw).map_err(|source| StorageError::Json {
                path: self.path.clone(),
                source,
            })?;
        config.sanitize_folders();
        Ok(config)
    }

    /// Atomically writes `config` to disk with `0700` directory and `0600` file permissions.
    pub fn save(&self, config: &AppConfig) -> Result<(), StorageError> {
        let parent = self.path.parent().ok_or_else(|| StorageError::Io {
            path: self.path.clone(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "config path has no parent directory",
            ),
        })?;

        fs::create_dir_all(parent).map_err(|source| StorageError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|source| {
            StorageError::Io {
                path: parent.to_path_buf(),
                source,
            }
        })?;

        let serialized =
            serde_json::to_vec_pretty(config).map_err(|source| StorageError::Json {
                path: self.path.clone(),
                source,
            })?;

        let tmp_path = parent.join(format!(".{CONFIG_FILE_NAME}.tmp.{}", std::process::id()));

        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|source| StorageError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        file.write_all(&serialized)
            .map_err(|source| StorageError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        file.sync_all().map_err(|source| StorageError::Io {
            path: tmp_path.clone(),
            source,
        })?;

        fs::rename(&tmp_path, &self.path).map_err(|source| StorageError::Io {
            path: self.path.clone(),
            source,
        })?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CommandConfig, MultiHostLayout, SshConfig, SshHost};
    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn atomic_save_enforces_0700_dir_and_0600_file_and_roundtrips() {
        let tmp_dir = std::env::temp_dir().join(format!("shellbay-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        let config_path = tmp_dir.join("nested").join("config.json");
        let store = ConfigStore::with_path(&config_path);

        let config = AppConfig {
            entries: vec![
                Entry::new_command(
                    "cmd-1",
                    "Dev server",
                    CommandConfig {
                        command: "echo hi".into(),
                        working_dir: Some("~".into()),
                        env: BTreeMap::new(),
                        restart_on_exit: false,
                    },
                ),
                Entry::new_ssh(
                    "ssh-1",
                    "Host",
                    SshConfig {
                        hosts: vec![SshHost::new(Some("ops".into()), "example.internal", 22)],
                        identity_file: None,
                        extra_options: String::new(),
                        default_layout: MultiHostLayout::Splits,
                        broadcast_on_start: false,
                    },
                ),
            ],
            ..AppConfig::default()
        };

        store.save(&config).expect("save config");

        let dir_mode = fs::metadata(config_path.parent().unwrap()).unwrap().mode() & 0o777;
        let file_mode = fs::metadata(&config_path).unwrap().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);

        let loaded = store.load_or_default().expect("load config");
        assert_eq!(loaded, config);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn sanitize_folders_clears_orphaned_and_cross_category_folder_ids() {
        let mut cmd = Entry::new_command(
            "cmd-1",
            "Dev",
            CommandConfig {
                command: "echo hi".into(),
                working_dir: None,
                env: BTreeMap::new(),
                restart_on_exit: false,
            },
        );
        cmd.folder_id = Some("fld-ssh".into()); // wrong category

        let mut ssh_valid = Entry::new_ssh(
            "ssh-1",
            "Prod",
            SshConfig {
                hosts: vec![SshHost::new(None, "prod.internal", 22)],
                identity_file: None,
                extra_options: String::new(),
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );
        ssh_valid.folder_id = Some("fld-ssh".into());

        let mut ssh_orphan = Entry::new_ssh(
            "ssh-2",
            "Staging",
            SshConfig {
                hosts: vec![SshHost::new(None, "staging.internal", 22)],
                identity_file: None,
                extra_options: String::new(),
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );
        ssh_orphan.folder_id = Some("fld-missing".into());

        let mut config = AppConfig {
            folders: vec![Folder::new("fld-ssh", "Prod Fleet", EntryCategory::Ssh)],
            entries: vec![cmd, ssh_valid, ssh_orphan],
            ..AppConfig::default()
        };
        config.sanitize_folders();

        assert_eq!(config.entries[0].folder_id, None);
        assert_eq!(config.entries[1].folder_id.as_deref(), Some("fld-ssh"));
        assert_eq!(config.entries[2].folder_id, None);
    }
}
