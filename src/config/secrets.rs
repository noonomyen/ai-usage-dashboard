use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config::{default_aiud_config_file, read_owner_only_file_bounded};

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
    #[error(
        "Insecure permissions on {path} (must not be accessible by group or others, e.g. 0600)"
    )]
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

    let bytes = read_owner_only_file_bounded(&path, MAX_SECRETS_FILE_BYTES).map_err(|source| {
        if source.kind() == io::ErrorKind::PermissionDenied {
            SecretsError::InsecurePermissions { path: path.clone() }
        } else {
            SecretsError::Io {
                path: path.clone(),
                source,
            }
        }
    })?;
    let raw = String::from_utf8(bytes).map_err(|e| SecretsError::Io {
        path: path.clone(),
        source: io::Error::new(io::ErrorKind::InvalidData, e),
    })?;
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
