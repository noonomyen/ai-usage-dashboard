use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config::default_aiud_config_file;

const MAX_SECRETS_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Error)]
pub enum SecretsError {
    #[error("Cannot determine secrets.json path")]
    NoPath,
    #[error("Cannot read secrets file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Insecure permissions on {path} (expected 0600)")]
    InsecurePermissions { path: PathBuf },
    #[error("Invalid JSON in secrets file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("Secret key '{key}' not found or empty in {path}")]
    MissingKey { key: String, path: PathBuf },
}

pub fn default_secrets_path() -> Option<PathBuf> {
    default_aiud_config_file("secrets.json")
}

pub fn load_secret_value(
    key_name: &str,
    explicit_path: Option<&Path>,
) -> Result<String, SecretsError> {
    let trimmed_key = key_name.trim();
    if trimmed_key.is_empty() {
        return Err(SecretsError::MissingKey {
            key: key_name.to_string(),
            path: explicit_path
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("secrets.json")),
        });
    }

    let path = match explicit_path {
        Some(p) => p.to_path_buf(),
        None => default_secrets_path().ok_or(SecretsError::NoPath)?,
    };

    let sym_meta = fs::symlink_metadata(&path).map_err(|source| SecretsError::Io {
        path: path.clone(),
        source,
    })?;
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return Err(SecretsError::Io {
            path,
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "secrets file must be a regular non-symlink file",
            ),
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if sym_meta.permissions().mode() & 0o077 != 0 {
            return Err(SecretsError::InsecurePermissions { path });
        }
    }

    let file = File::open(&path).map_err(|source| SecretsError::Io {
        path: path.clone(),
        source,
    })?;
    let fd_meta = file.metadata().map_err(|source| SecretsError::Io {
        path: path.clone(),
        source,
    })?;
    if !fd_meta.is_file() || fd_meta.len() > MAX_SECRETS_FILE_BYTES {
        return Err(SecretsError::Io {
            path,
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "secrets file must be a regular file <= 1 MiB",
            ),
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if (fd_meta.dev(), fd_meta.ino()) != (sym_meta.dev(), sym_meta.ino()) {
            return Err(SecretsError::Io {
                path,
                source: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "secrets file changed concurrently while opening",
                ),
            });
        }
        if fd_meta.permissions().mode() & 0o077 != 0 {
            return Err(SecretsError::InsecurePermissions { path });
        }
    }

    let mut raw = String::new();
    file.take(MAX_SECRETS_FILE_BYTES + 1)
        .read_to_string(&mut raw)
        .map_err(|source| SecretsError::Io {
            path: path.clone(),
            source,
        })?;
    if raw.len() as u64 > MAX_SECRETS_FILE_BYTES {
        return Err(SecretsError::Io {
            path,
            source: io::Error::new(io::ErrorKind::InvalidData, "secrets file exceeds 1 MiB"),
        });
    }
    let map: HashMap<String, serde_json::Value> =
        serde_json::from_str(&raw).map_err(|source| SecretsError::Parse {
            path: path.clone(),
            source,
        })?;

    let value = map
        .get(trimmed_key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SecretsError::MissingKey {
            key: trimmed_key.to_string(),
            path,
        })?;

    Ok(value)
}
