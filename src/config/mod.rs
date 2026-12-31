pub mod schema;
pub mod secrets;

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use thiserror::Error;

pub use schema::*;
pub use secrets::*;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Failed to read config file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Invalid JSON in config file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("Invalid config value: {0}")]
    Validation(String),
}

pub fn default_aiud_config_file(filename: &str) -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(&xdg);
        if p.is_absolute() {
            return Some(p.join("aiud").join(filename));
        }
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config").join("aiud").join(filename))
}

pub fn xdg_data_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(&xdg);
        if p.is_absolute() {
            return Some(p);
        }
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local").join("share"))
}

pub fn default_config_path() -> Option<PathBuf> {
    default_aiud_config_file("aiud.json")
}

pub fn default_colors_path() -> Option<PathBuf> {
    default_aiud_config_file("colors.json")
}

fn resolve_sibling_config_file(
    explicit_config_path: Option<&Path>,
    filename: &str,
) -> Option<PathBuf> {
    match explicit_config_path {
        Some(cfg) => match cfg.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => Some(dir.join(filename)),
            _ => Some(PathBuf::from(filename)),
        },
        None => default_aiud_config_file(filename),
    }
}

pub fn resolve_colors_path(explicit_config_path: Option<&Path>) -> Option<PathBuf> {
    resolve_sibling_config_file(explicit_config_path, "colors.json")
}

pub fn resolve_secrets_path(explicit_config_path: Option<&Path>) -> Option<PathBuf> {
    resolve_sibling_config_file(explicit_config_path, "secrets.json")
}

pub fn read_regular_file_bounded(
    path: &Path,
    max_bytes: u64,
    allow_symlink: bool,
) -> io::Result<Vec<u8>> {
    read_file_bounded_internal(path, max_bytes, allow_symlink, false)
}

pub fn read_owner_only_file_bounded(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    read_file_bounded_internal(path, max_bytes, false, true)
}

fn read_file_bounded_internal(
    path: &Path,
    max_bytes: u64,
    allow_symlink: bool,
    require_owner_only: bool,
) -> io::Result<Vec<u8>> {
    let sym_meta = if allow_symlink {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "path must resolve to a regular file",
            ));
        }
        None
    } else {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "path must be a regular non-symlink file",
            ));
        }
        #[cfg(unix)]
        if require_owner_only {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "secret file must not be accessible by group or others (e.g. 0600)",
                ));
            }
        }
        Some(meta)
    };

    let file = File::open(path)?;
    let fd_meta = file.metadata()?;
    if !fd_meta.is_file() || fd_meta.len() > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("file must be a regular file <= {max_bytes} bytes"),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(sym) = sym_meta
            && (fd_meta.dev(), fd_meta.ino()) != (sym.dev(), sym.ino())
        {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "file changed during open",
            ));
        }
        if require_owner_only && fd_meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "secret file must not be accessible by group or others (e.g. 0600)",
            ));
        }
    }

    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("file exceeded size limit of {max_bytes} bytes"),
        ));
    }
    Ok(buf)
}

pub fn load_config(explicit_path: Option<&Path>) -> Result<AppConfig, ConfigError> {
    let path = match explicit_path {
        Some(p) => p.to_path_buf(),
        None => match default_config_path() {
            Some(p) => match fs::symlink_metadata(&p) {
                Ok(_) => p,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(AppConfig::default()),
                Err(source) => return Err(ConfigError::Io { path: p, source }),
            },
            None => return Ok(AppConfig::default()),
        },
    };

    let bytes =
        read_regular_file_bounded(&path, 1024 * 1024, true).map_err(|source| ConfigError::Io {
            path: path.clone(),
            source,
        })?;
    let raw = String::from_utf8(bytes).map_err(|e| ConfigError::Io {
        path: path.clone(),
        source: io::Error::new(ErrorKind::InvalidData, e),
    })?;
    parse_and_validate_config(&raw, &path)
}

pub fn parse_and_validate_config(raw: &str, path: &Path) -> Result<AppConfig, ConfigError> {
    let cfg: AppConfig = serde_json::from_str(raw).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    validate_config(&cfg)?;
    Ok(cfg)
}

pub fn validate_config(cfg: &AppConfig) -> Result<(), ConfigError> {
    let w = &cfg.window;
    if !(0.0..=1.0).contains(&w.opacity) || !w.opacity.is_finite() {
        return Err(ConfigError::Validation(
            "window.opacity must be between 0.0 and 1.0".into(),
        ));
    }
    if !w.sizing.width.is_finite() || w.sizing.width < 220.0 {
        return Err(ConfigError::Validation(
            "window.sizing.width must be at least 220".into(),
        ));
    }
    if !w.sizing.height.is_finite() || w.sizing.height < 120.0 {
        return Err(ConfigError::Validation(
            "window.sizing.height must be at least 120".into(),
        ));
    }
    if let Some(cw) = w.sizing.card_width
        && (!cw.is_finite() || cw < 220.0)
    {
        return Err(ConfigError::Validation(
            "window.sizing.card_width must be at least 220".into(),
        ));
    }
    if let Some(mw) = w.sizing.max_width {
        let min_w = if w.sizing.mode == SizingMode::Fixed {
            w.sizing.width
        } else {
            220.0
        };
        if !mw.is_finite() || mw < min_w {
            return Err(ConfigError::Validation(format!(
                "window.sizing.max_width must be >= {min_w}"
            )));
        }
    }
    if let Some(mh) = w.sizing.max_height {
        let min_h = if w.sizing.mode == SizingMode::Fixed {
            w.sizing.height
        } else {
            120.0
        };
        if !mh.is_finite() || mh < min_h {
            return Err(ConfigError::Validation(format!(
                "window.sizing.max_height must be >= {min_h}"
            )));
        }
    }
    let m = &w.position.margin;
    for (edge, val) in [
        ("top", m.top),
        ("right", m.right),
        ("bottom", m.bottom),
        ("left", m.left),
    ] {
        if !val.is_finite() || val < 0.0 {
            return Err(ConfigError::Validation(format!(
                "window.position.margin.{edge} must be finite and >= 0"
            )));
        }
    }
    for (idx, p) in cfg.providers.iter().enumerate() {
        if let Some(ms) = p.timeout_ms_raw()
            && !(100..=300_000).contains(&ms)
        {
            return Err(ConfigError::Validation(format!(
                "providers[{idx}].timeout_ms must be between 100 and 300000"
            )));
        }
        if let Some(sk) = p.secret_key_raw()
            && sk.trim().is_empty()
        {
            return Err(ConfigError::Validation(format!(
                "providers[{idx}].secret_key cannot be empty when specified"
            )));
        }
        if let ProviderConfig::Custom(custom) = p {
            if custom.command.trim().is_empty() {
                return Err(ConfigError::Validation(format!(
                    "providers[{idx}].command cannot be empty for custom provider"
                )));
            }
            if custom.command.contains('\0') {
                return Err(ConfigError::Validation(format!(
                    "providers[{idx}].command must not contain NUL bytes"
                )));
            }
            if custom.args.iter().any(|arg| arg.contains('\0')) {
                return Err(ConfigError::Validation(format!(
                    "providers[{idx}].args must not contain NUL bytes"
                )));
            }
        }
    }
    Ok(())
}
