use std::time::Duration;

use serde::Deserialize;

use crate::domain::{
    ProviderData, RawBarMode, RawProviderOutput, RawUsageGroup, RawUsageItem, RawValueSemantics,
    validate_raw_output,
};
use crate::providers::{
    ProviderError, ProviderFetcher, run_isolated_command_with_timeout, snap_percent_tolerance,
};

pub struct AntigravityFetcher;

#[derive(Debug, Deserialize)]
struct AgyOutput {
    command: AgyCommand,
}

#[derive(Debug, Deserialize)]
struct AgyCommand {
    data: AgyUsageData,
}

#[derive(Debug, Deserialize)]
struct AgyUsageData {
    groups: Vec<AgyGroup>,
}

#[derive(Debug, Deserialize)]
struct AgyGroup {
    name: String,
    buckets: Vec<AgyBucket>,
}

#[derive(Debug, Deserialize)]
struct AgyBucket {
    name: String,
    #[serde(default)]
    window: Option<String>,
    remaining_fraction: f64,
    #[serde(default)]
    reset_time: Option<String>,
}

impl ProviderFetcher for AntigravityFetcher {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError> {
        let args = vec!["usage".to_string(), "--json".to_string()];
        let stdout = run_isolated_command_with_timeout("agy", &args, &[], timeout)?;
        parse_agy_usage_json(&stdout)
    }
}

pub fn parse_agy_usage_json(raw: &str) -> Result<ProviderData, ProviderError> {
    let parsed: AgyOutput =
        serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;

    let groups = parsed
        .command
        .data
        .groups
        .into_iter()
        .map(|g| {
            let items = g
                .buckets
                .into_iter()
                .map(|b| {
                    let item_title =
                        match b.window.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
                            Some(w) if b.name.trim().is_empty() => w.to_string(),
                            Some(w) if !b.name.contains(w) => format!("{} ({w})", b.name.trim()),
                            _ => b.name.trim().to_string(),
                        };
                    let percent_left = if b.remaining_fraction.is_finite() {
                        snap_percent_tolerance(b.remaining_fraction * 100.0)
                    } else {
                        b.remaining_fraction
                    };

                    RawUsageItem::Bar {
                        title: item_title,
                        description: None,
                        mode: RawBarMode::Percent,
                        value: percent_left,
                        max: None,
                        unit: None,
                        semantics: RawValueSemantics::Left,
                        resets_at: b.reset_time,
                    }
                })
                .collect();

            RawUsageGroup {
                title: g.name,
                description: None,
                items,
            }
        })
        .collect();

    Ok(validate_raw_output(RawProviderOutput {
        groups: Some(groups),
        items: None,
    })?)
}
