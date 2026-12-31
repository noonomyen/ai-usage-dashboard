use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{BarDirection, ProviderKind};

#[derive(Debug, Clone, PartialEq)]
pub enum FetchStatus {
    Loading,
    Ready(ProviderData),
    Error { hint: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderState {
    pub index: usize,
    pub kind: ProviderKind,
    pub display_title: String,
    pub custom_icon_path: Option<String>,
    pub status: FetchStatus,
    pub refreshing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderData {
    pub content: ProviderContent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderContent {
    Flat(Vec<UsageItem>),
    Groups(Vec<UsageGroup>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageGroup {
    pub title: String,
    pub description: Option<String>,
    pub items: Vec<UsageItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageItem {
    pub title: String,
    pub description: Option<String>,
    pub metric: MetricValue,
    pub resets_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetricValue {
    Bar(BarMetric),
    Credit { amount: f64, unit: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarMetric {
    pub kind: BarKind,
    pub used_percent: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BarKind {
    Percent,
    Budget { used: f64, max: f64, unit: String },
}

fn sanitize_percent(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let clamped = v.clamp(0.0, 100.0);
    if clamped == 0.0 { 0.0 } else { clamped }
}

fn sanitize_non_negative(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 { 0.0 } else { v }
}

impl BarMetric {
    pub fn from_used_percent(used_percent: f64) -> Self {
        Self {
            kind: BarKind::Percent,
            used_percent: sanitize_percent(used_percent),
        }
    }

    pub fn from_left_fraction(left_fraction: f64) -> Self {
        let used = if left_fraction.is_finite() {
            (1.0 - left_fraction.clamp(0.0, 1.0)) * 100.0
        } else {
            0.0
        };
        Self::from_used_percent(used)
    }

    pub fn from_budget(used: f64, max: f64, unit: String) -> Self {
        let safe_max = if max.is_finite() && max > 0.0 {
            max
        } else {
            0.0
        };
        let safe_used = sanitize_non_negative(used);
        let used_percent = if safe_max > 0.0 {
            let pct = (safe_used / safe_max) * 100.0;
            if pct.is_finite() { pct.max(0.0) } else { 100.0 }
        } else {
            0.0
        };
        Self {
            kind: BarKind::Budget {
                used: safe_used,
                max: safe_max,
                unit,
            },
            used_percent,
        }
    }

    pub fn display_percent(&self, direction: BarDirection) -> f64 {
        let used = sanitize_non_negative(self.used_percent);
        match direction {
            BarDirection::Used => used,
            BarDirection::Left => sanitize_percent(100.0 - used),
        }
    }

    pub fn fill_fraction(&self, direction: BarDirection) -> f32 {
        (self.display_percent(direction).clamp(0.0, 100.0) / 100.0) as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RawBarMode {
    #[default]
    Percent,
    Budget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RawValueSemantics {
    #[default]
    Used,
    Left,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawProviderOutput {
    #[serde(default)]
    pub groups: Option<Vec<RawUsageGroup>>,
    #[serde(default)]
    pub items: Option<Vec<RawUsageItem>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawUsageGroup {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub items: Vec<RawUsageItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RawUsageItem {
    Bar {
        title: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        mode: RawBarMode,
        value: f64,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        unit: Option<String>,
        #[serde(default)]
        semantics: RawValueSemantics,
        #[serde(default)]
        resets_at: Option<String>,
    },
    Credit {
        title: String,
        #[serde(default)]
        description: Option<String>,
        value: f64,
        unit: String,
        #[serde(default)]
        resets_at: Option<String>,
    },
}

#[derive(Debug, Error, PartialEq)]
pub enum ValidationError {
    #[error("Provider output must provide either 'groups' or 'items' (not both and not empty)")]
    InvalidTopLevelShape,
    #[error("{0} must not be empty")]
    EmptyField(&'static str),
    #[error("Item '{title}' has non-finite numeric value")]
    NonFiniteNumber { title: String },
    #[error("Item '{title}' has out-of-range percentage {value}")]
    InvalidPercent { title: String, value: f64 },
    #[error("Budget item '{title}' requires finite positive 'max' and non-negative 'value'")]
    InvalidBudget { title: String },
    #[error("Item '{title}' requires a non-empty 'unit'")]
    MissingUnit { title: String },
    #[error("Item '{title}' has invalid RFC3339 resets_at '{raw}'")]
    InvalidResetTimestamp { title: String, raw: String },
}

pub fn validate_raw_output(raw: RawProviderOutput) -> Result<ProviderData, ValidationError> {
    let content = match (raw.groups, raw.items) {
        (Some(groups), None) => {
            if groups.is_empty() {
                return Err(ValidationError::InvalidTopLevelShape);
            }
            let mut validated_groups = Vec::with_capacity(groups.len());
            for g in groups {
                let title = require_non_empty(&g.title, "group.title")?;
                if g.items.is_empty() {
                    return Err(ValidationError::EmptyField("group.items"));
                }
                let mut items = Vec::with_capacity(g.items.len());
                for item in g.items {
                    items.push(validate_item(item)?);
                }
                validated_groups.push(UsageGroup {
                    title,
                    description: normalize_opt(g.description),
                    items,
                });
            }
            ProviderContent::Groups(validated_groups)
        }
        (None, Some(items)) => {
            if items.is_empty() {
                return Err(ValidationError::InvalidTopLevelShape);
            }
            let mut validated_items = Vec::with_capacity(items.len());
            for item in items {
                validated_items.push(validate_item(item)?);
            }
            ProviderContent::Flat(validated_items)
        }
        _ => return Err(ValidationError::InvalidTopLevelShape),
    };

    Ok(ProviderData { content })
}

fn validate_item(raw: RawUsageItem) -> Result<UsageItem, ValidationError> {
    match raw {
        RawUsageItem::Bar {
            title,
            description,
            mode,
            value,
            max,
            unit,
            semantics,
            resets_at,
        } => {
            let title = require_non_empty(&title, "item.title")?;
            if !value.is_finite() {
                return Err(ValidationError::NonFiniteNumber { title });
            }
            let metric = match mode {
                RawBarMode::Percent => {
                    if !(0.0..=100.0).contains(&value) {
                        return Err(ValidationError::InvalidPercent { title, value });
                    }
                    let used_percent = match semantics {
                        RawValueSemantics::Used => value,
                        RawValueSemantics::Left => 100.0 - value,
                    };
                    MetricValue::Bar(BarMetric::from_used_percent(used_percent))
                }
                RawBarMode::Budget => {
                    let Some(max_val) = max else {
                        return Err(ValidationError::InvalidBudget { title });
                    };
                    if !max_val.is_finite() || max_val <= 0.0 || value < 0.0 {
                        return Err(ValidationError::InvalidBudget { title });
                    }
                    let unit = normalize_opt(unit).ok_or_else(|| ValidationError::MissingUnit {
                        title: title.clone(),
                    })?;
                    let used = match semantics {
                        RawValueSemantics::Used => value,
                        RawValueSemantics::Left => (max_val - value).max(0.0),
                    };
                    MetricValue::Bar(BarMetric::from_budget(used, max_val, unit))
                }
            };
            let resets_at = parse_reset_ts(&title, resets_at)?;
            Ok(UsageItem {
                title,
                description: normalize_opt(description),
                metric,
                resets_at,
            })
        }
        RawUsageItem::Credit {
            title,
            description,
            value,
            unit,
            resets_at,
        } => {
            let title = require_non_empty(&title, "item.title")?;
            if !value.is_finite() {
                return Err(ValidationError::NonFiniteNumber { title });
            }
            let unit = normalize_opt(Some(unit)).ok_or_else(|| ValidationError::MissingUnit {
                title: title.clone(),
            })?;
            let resets_at = parse_reset_ts(&title, resets_at)?;
            Ok(UsageItem {
                title,
                description: normalize_opt(description),
                metric: MetricValue::Credit {
                    amount: value,
                    unit,
                },
                resets_at,
            })
        }
    }
}

fn require_non_empty(s: &str, field: &'static str) -> Result<String, ValidationError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        Err(ValidationError::EmptyField(field))
    } else {
        Ok(trimmed.to_string())
    }
}

fn normalize_opt(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

fn parse_reset_ts(title: &str, raw: Option<String>) -> Result<Option<Timestamp>, ValidationError> {
    match normalize_opt(raw) {
        None => Ok(None),
        Some(s) => {
            s.parse::<Timestamp>()
                .map(Some)
                .map_err(|_| ValidationError::InvalidResetTimestamp {
                    title: title.to_string(),
                    raw: s,
                })
        }
    }
}
