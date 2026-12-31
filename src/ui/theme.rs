use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{Hsla, Rgba, rgba};
use serde::Deserialize;
use thiserror::Error;

use crate::config::{ThemeMode, ThemePreference, read_regular_file_bounded};

const MAX_COLORS_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum DynamicThemeError {
    #[error("Dynamic theme requires a colors.json path, but none could be resolved")]
    MissingPath,
    #[error("Failed to read dynamic colors file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Invalid JSON in dynamic colors file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invalid hex color '{value}' for field '{field}'")]
    InvalidHex { field: &'static str, value: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicColors {
    mode: ThemeMode,
    window_bg: String,
    surface_container: String,
    surface_container_high: String,
    outline_variant: String,
    on_surface: String,
    on_surface_variant: String,
    primary: String,
    primary_container: String,
    on_primary_container: String,
    track_bg: String,
    warning: String,
    danger: String,
    error_container: String,
    on_error_container: String,
    skeleton: String,
    button_hover: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DashboardTheme {
    pub mode: ThemeMode,
    pub window_bg: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub outline_variant: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub primary: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub track_bg: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,
    pub skeleton: Hsla,
    pub button_hover: Hsla,
}

impl DashboardTheme {
    pub fn from_config(
        pref: ThemePreference,
        colors_path: Option<&Path>,
        transparent: bool,
        opacity: f32,
    ) -> Result<Self, DynamicThemeError> {
        match pref {
            ThemePreference::Dark => Ok(Self::from_mode(ThemeMode::Dark, transparent, opacity)),
            ThemePreference::Light => Ok(Self::from_mode(ThemeMode::Light, transparent, opacity)),
            ThemePreference::Dynamic => {
                let path = colors_path.ok_or(DynamicThemeError::MissingPath)?;
                Self::from_colors_file(path, transparent, opacity)
            }
        }
    }

    pub fn from_colors_file(
        path: &Path,
        transparent: bool,
        opacity: f32,
    ) -> Result<Self, DynamicThemeError> {
        let bytes =
            read_regular_file_bounded(path, MAX_COLORS_FILE_BYTES, true).map_err(|source| {
                DynamicThemeError::Io {
                    path: path.to_path_buf(),
                    source,
                }
            })?;
        let raw = String::from_utf8(bytes).map_err(|e| DynamicThemeError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, e),
        })?;
        Self::from_dynamic_json(&raw, transparent, opacity)
    }

    pub fn from_dynamic_json(
        raw: &str,
        transparent: bool,
        opacity: f32,
    ) -> Result<Self, DynamicThemeError> {
        let parsed: DynamicColors = serde_json::from_str(raw)?;
        let (window_alpha, card_alpha, subcard_alpha) = surface_layer_alphas(transparent, opacity);

        Ok(Self {
            mode: parsed.mode,
            window_bg: with_layer_alpha(
                parse_hex_required("window_bg", &parsed.window_bg)?,
                window_alpha,
            ),
            surface_container: with_layer_alpha(
                parse_hex_required("surface_container", &parsed.surface_container)?,
                card_alpha,
            ),
            surface_container_high: with_layer_alpha(
                parse_hex_required("surface_container_high", &parsed.surface_container_high)?,
                subcard_alpha,
            ),
            outline_variant: parse_hex_required("outline_variant", &parsed.outline_variant)?.into(),
            on_surface: parse_hex_required("on_surface", &parsed.on_surface)?.into(),
            on_surface_variant: parse_hex_required(
                "on_surface_variant",
                &parsed.on_surface_variant,
            )?
            .into(),
            primary: parse_hex_required("primary", &parsed.primary)?.into(),
            primary_container: parse_hex_required("primary_container", &parsed.primary_container)?
                .into(),
            on_primary_container: parse_hex_required(
                "on_primary_container",
                &parsed.on_primary_container,
            )?
            .into(),
            track_bg: parse_hex_required("track_bg", &parsed.track_bg)?.into(),
            warning: parse_hex_required("warning", &parsed.warning)?.into(),
            danger: parse_hex_required("danger", &parsed.danger)?.into(),
            error_container: parse_hex_required("error_container", &parsed.error_container)?.into(),
            on_error_container: parse_hex_required(
                "on_error_container",
                &parsed.on_error_container,
            )?
            .into(),
            skeleton: parse_hex_required("skeleton", &parsed.skeleton)?.into(),
            button_hover: parse_hex_required("button_hover", &parsed.button_hover)?.into(),
        })
    }

    pub fn from_mode(mode: ThemeMode, transparent: bool, opacity: f32) -> Self {
        let (window_alpha, card_alpha, subcard_alpha) = surface_layer_alphas(transparent, opacity);

        match mode {
            ThemeMode::Dark => Self {
                mode,
                window_bg: with_layer_alpha(rgba(0x131318ff), window_alpha),
                surface_container: with_layer_alpha(rgba(0x1d1d24ff), card_alpha),
                surface_container_high: with_layer_alpha(rgba(0x272730ff), subcard_alpha),
                outline_variant: rgba(0x3a3a46aa).into(),
                on_surface: rgba(0xe6e1e9ff).into(),
                on_surface_variant: rgba(0xc4c0ccff).into(),
                primary: rgba(0xc0c1ffff).into(),
                primary_container: rgba(0x383c6eff).into(),
                on_primary_container: rgba(0xe1e0ffff).into(),
                track_bg: rgba(0x33333eff).into(),
                warning: rgba(0xf5c36eff).into(),
                danger: rgba(0xff8983ff).into(),
                error_container: rgba(0x5c1d24cc).into(),
                on_error_container: rgba(0xffdad6ff).into(),
                skeleton: rgba(0x353542ff).into(),
                button_hover: rgba(0xffffff16).into(),
            },
            ThemeMode::Light => Self {
                mode,
                window_bg: with_layer_alpha(rgba(0xf9f8fdff), window_alpha),
                surface_container: with_layer_alpha(rgba(0xf0eff7ff), card_alpha),
                surface_container_high: with_layer_alpha(rgba(0xe7e5f0ff), subcard_alpha),
                outline_variant: rgba(0xc8c5d4cc).into(),
                on_surface: rgba(0x1b1b21ff).into(),
                on_surface_variant: rgba(0x474651ff).into(),
                primary: rgba(0x4d5394ff).into(),
                primary_container: rgba(0xdfe0ffff).into(),
                on_primary_container: rgba(0x0c134bff).into(),
                track_bg: rgba(0xdad8e5ff).into(),
                warning: rgba(0xb4690eff).into(),
                danger: rgba(0xba1a1aff).into(),
                error_container: rgba(0xffdad6ff).into(),
                on_error_container: rgba(0x410002ff).into(),
                skeleton: rgba(0xd7d5e2ff).into(),
                button_hover: rgba(0x00000010).into(),
            },
        }
    }

    pub fn bar_fill_color(&self, used_percent: f64) -> Hsla {
        if (used_percent + 1e-6) >= 90.0 {
            self.danger
        } else if (used_percent + 1e-6) >= 75.0 {
            self.warning
        } else {
            self.primary
        }
    }
}

fn surface_layer_alphas(transparent: bool, opacity: f32) -> (f32, f32, f32) {
    if !transparent {
        return (1.0, 1.0, 1.0);
    }
    let safe_opacity = if opacity.is_finite() { opacity } else { 1.0 };
    let base = safe_opacity.clamp(0.0, 1.0);
    if base >= 0.999 {
        return (1.0, 1.0, 1.0);
    }
    let card = (base * 0.45).clamp(0.0, 1.0);
    let subcard = (base * 0.38).clamp(0.0, 1.0);
    (base, card, subcard)
}

fn parse_hex_required(field: &'static str, input: &str) -> Result<Rgba, DynamicThemeError> {
    parse_hex_rgba(input).ok_or_else(|| DynamicThemeError::InvalidHex {
        field,
        value: input.to_string(),
    })
}

fn parse_hex_rgba(input: &str) -> Option<Rgba> {
    let trimmed = input.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            Some(rgba((rgb << 8) | 0xff))
        }
        8 => {
            let value = u32::from_str_radix(hex, 16).ok()?;
            Some(rgba(value))
        }
        _ => None,
    }
}

fn with_layer_alpha(color: Rgba, alpha: f32) -> Hsla {
    let mut hsla: Hsla = color.into();
    hsla.a = alpha.clamp(0.0, 1.0);
    hsla
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorsFileStamp {
    pub modified: SystemTime,
    pub len: u64,
    #[cfg(unix)]
    pub ino: u64,
    #[cfg(unix)]
    pub ctime: i64,
    #[cfg(unix)]
    pub ctime_nsec: i64,
}

pub fn read_colors_stamp(path: &Path) -> Option<ColorsFileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(ColorsFileStamp {
            modified,
            len: meta.len(),
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(ColorsFileStamp {
            modified,
            len: meta.len(),
        })
    }
}
