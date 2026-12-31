use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;

use crate::config::{load_secret_value, read_regular_file_bounded, xdg_data_dir};
use crate::domain::{
    ProviderData, RawBarMode, RawProviderOutput, RawUsageItem, RawValueSemantics, ValidationError,
    validate_raw_output,
};
use crate::providers::{
    ProviderError, ProviderFetcher, clamp_finite_percent, http_deadline, json_type_name,
    map_ureq_error, read_api_response, read_api_response_optional, remaining_timeout,
    sanitize_untrusted_text, shared_http_agent,
};

const OPENCODE_GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const OPENCODE_BUDGETS_URL: &str = "https://opencode.ai/console/api/policies/current-budgets";

pub struct OpencodeFetcher {
    secret_key: Option<String>,
    secrets_path: Option<PathBuf>,
}

impl OpencodeFetcher {
    pub fn new(secret_key: Option<String>, secrets_path: Option<PathBuf>) -> Self {
        Self {
            secret_key,
            secrets_path,
        }
    }
}

#[derive(Deserialize)]
struct AuthFile {
    #[serde(rename = "opencode-go")]
    opencode_go: Option<OpencodeAuthEntry>,
}

#[derive(Deserialize)]
struct OpencodeAuthEntry {
    #[serde(rename = "type")]
    auth_type: Option<String>,
    key: Option<String>,
    access: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpencodeGoUsageResponse {
    usage: OpencodeGoWindows,
}

#[derive(Debug, Deserialize)]
struct OpencodeGoWindows {
    rolling: Option<OpencodeWindow>,
    weekly: Option<OpencodeWindow>,
    monthly: Option<OpencodeWindow>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpencodeWindow {
    #[serde(default)]
    status: Option<String>,
    percent: f64,
    #[serde(default)]
    resets_at: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpencodeBudgetRule {
    #[serde(default)]
    scope: Option<String>,
    limit_dollars: f64,
    spent_dollars: f64,
    #[serde(default)]
    resets_at: Option<serde_json::Value>,
}

impl ProviderFetcher for OpencodeFetcher {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError> {
        let token = match self.secret_key.as_deref() {
            Some(key_name) => load_secret_value(key_name, self.secrets_path.as_deref())?,
            None => {
                let auth_path = default_opencode_auth_path().ok_or_else(|| {
                    ProviderError::MissingSecret("Cannot determine OpenCode auth.json path".into())
                })?;
                read_opencode_go_token(&auth_path)?
            }
        };

        let deadline = http_deadline(timeout);
        let agent = shared_http_agent();
        let usage_timeout = remaining_timeout(deadline, timeout)?;
        let resp = agent
            .get(OPENCODE_GO_USAGE_URL)
            .config()
            .timeout_global(Some(usage_timeout))
            .build()
            .header("Authorization", &format!("Bearer {token}"))
            .header("Accept", "application/json")
            .call()
            .map_err(|e| map_ureq_error("OpenCode", &e, usage_timeout))?;

        let body = read_api_response(resp, "OpenCode Go")?;
        let mut raw = parse_opencode_go_raw(&body)?;

        if let Ok(rem) = remaining_timeout(deadline, timeout) {
            match agent
                .get(OPENCODE_BUDGETS_URL)
                .config()
                .timeout_global(Some(rem))
                .build()
                .header("Authorization", &format!("Bearer {token}"))
                .header("Accept", "application/json")
                .call()
            {
                Ok(b_resp) => match read_api_response_optional(b_resp, "OpenCode budgets", true) {
                    Ok(Some(b_body)) => {
                        match serde_json::from_str::<Vec<OpencodeBudgetRule>>(&b_body) {
                            Ok(rules) => {
                                if let Some(ref mut items) = raw.items {
                                    for rule in rules {
                                        if rule.limit_dollars.is_finite()
                                            && rule.limit_dollars > 0.0
                                            && rule.spent_dollars.is_finite()
                                            && rule.spent_dollars >= 0.0
                                        {
                                            let label = match rule.scope.as_deref() {
                                                Some(s) if !s.trim().is_empty() => {
                                                    format!(
                                                        "Budget ({})",
                                                        sanitize_untrusted_text(s, 64)
                                                    )
                                                }
                                                _ => "Budget".to_string(),
                                            };
                                            let resets_at = match parse_flexible_timestamp(
                                                &label,
                                                rule.resets_at.as_ref(),
                                            ) {
                                                Ok(Some(ts_raw))
                                                    if ts_raw.parse::<Timestamp>().is_ok() =>
                                                {
                                                    Some(ts_raw)
                                                }
                                                Ok(Some(ts_raw)) => {
                                                    tracing::warn!(
                                                        window = %label,
                                                        raw = %sanitize_untrusted_text(&ts_raw, 96),
                                                        "Ignoring invalid OpenCode budget resetsAt timestamp"
                                                    );
                                                    None
                                                }
                                                Ok(None) => None,
                                                Err(err) => {
                                                    tracing::warn!(error = %err, "Ignoring malformed OpenCode budget resetsAt");
                                                    None
                                                }
                                            };
                                            items.push(RawUsageItem::Bar {
                                                title: label,
                                                description: None,
                                                mode: RawBarMode::Budget,
                                                value: rule.spent_dollars,
                                                max: Some(rule.limit_dollars),
                                                unit: Some("USD".to_string()),
                                                semantics: RawValueSemantics::Used,
                                                resets_at,
                                            });
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "Failed to parse OpenCode budgets response");
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "OpenCode budgets endpoint returned error");
                    }
                },
                Err(err) => {
                    tracing::warn!(error = %err, "OpenCode budgets request failed");
                }
            }
        }

        if raw.items.as_ref().is_none_or(Vec::is_empty) {
            return Err(ProviderError::Unavailable(
                "No OpenCode Go usage windows available".into(),
            ));
        }

        Ok(validate_raw_output(raw)?)
    }
}

pub fn default_opencode_auth_path() -> Option<PathBuf> {
    xdg_data_dir().map(|dir| dir.join("opencode").join("auth.json"))
}

pub fn read_opencode_go_token(path: &Path) -> Result<String, ProviderError> {
    let bytes = read_regular_file_bounded(path, 1024 * 1024, true).map_err(|e| {
        ProviderError::MissingSecret(format!("Cannot read {}: {e}", path.display()))
    })?;
    let raw = String::from_utf8(bytes)
        .map_err(|e| ProviderError::Parse(format!("Invalid UTF-8 in {}: {e}", path.display())))?;
    let parsed: AuthFile = serde_json::from_str(&raw)
        .map_err(|e| ProviderError::Parse(format!("Invalid auth.json: {e}")))?;
    let entry = parsed.opencode_go.ok_or_else(|| {
        ProviderError::MissingSecret("No 'opencode-go' entry in auth.json".into())
    })?;

    let clean_non_empty =
        |opt: Option<String>| opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let token = match entry.auth_type.as_deref() {
        Some("oauth") => clean_non_empty(entry.access),
        _ => clean_non_empty(entry.key).or_else(|| clean_non_empty(entry.access)),
    };

    token.ok_or_else(|| {
        ProviderError::MissingSecret("Missing 'opencode-go' token in auth.json".into())
    })
}

pub fn parse_opencode_go_usage_json(raw: &str) -> Result<ProviderData, ProviderError> {
    let parsed = parse_opencode_go_raw(raw)?;
    if parsed.items.as_ref().is_none_or(Vec::is_empty) {
        return Err(ProviderError::Unavailable(
            "No OpenCode Go usage windows available".into(),
        ));
    }
    Ok(validate_raw_output(parsed)?)
}

fn parse_opencode_go_raw(raw: &str) -> Result<RawProviderOutput, ProviderError> {
    let parsed: OpencodeGoUsageResponse =
        serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;

    let mut items = Vec::new();
    for (label, win_opt) in [
        ("5h Rolling", parsed.usage.rolling),
        ("Weekly", parsed.usage.weekly),
        ("Monthly", parsed.usage.monthly),
    ] {
        let Some(w) = win_opt else { continue };
        if !w.percent.is_finite() || w.percent < 0.0 {
            return Err(ProviderError::Parse(format!(
                "Invalid OpenCode percent for window '{label}'"
            )));
        }
        let value = clamp_finite_percent(w.percent);
        let resets_at = match parse_flexible_timestamp(label, w.resets_at.as_ref()) {
            Ok(Some(ts_raw)) if ts_raw.parse::<Timestamp>().is_ok() => Some(ts_raw),
            Ok(Some(ts_raw)) => {
                tracing::warn!(
                    window = label,
                    raw = %sanitize_untrusted_text(&ts_raw, 96),
                    "Ignoring invalid OpenCode resetsAt timestamp"
                );
                None
            }
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(window = label, error = %err, "Ignoring invalid OpenCode resetsAt value");
                None
            }
        };
        let description = w.status.as_deref().and_then(|s| {
            if s == "rate-limited" {
                Some("Rate limited".to_string())
            } else {
                None
            }
        });
        items.push(RawUsageItem::Bar {
            title: label.to_string(),
            description,
            mode: RawBarMode::Percent,
            value,
            max: None,
            unit: None,
            semantics: RawValueSemantics::Used,
            resets_at,
        });
    }

    Ok(RawProviderOutput {
        groups: None,
        items: Some(items),
    })
}

fn parse_flexible_timestamp(
    title: &str,
    val: Option<&serde_json::Value>,
) -> Result<Option<String>, ValidationError> {
    match val {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(serde_json::Value::Number(n)) => {
            let raw_num = n
                .as_i64()
                .or_else(|| {
                    n.as_f64()
                        .filter(|f| {
                            f.is_finite()
                                && f.fract() == 0.0
                                && *f >= (i64::MIN as f64)
                                && *f <= (i64::MAX as f64)
                        })
                        .map(|f| f as i64)
                })
                .ok_or_else(|| ValidationError::InvalidResetTimestamp {
                    title: title.to_string(),
                    raw: sanitize_untrusted_text(&n.to_string(), 64),
                })?;
            let ts = if raw_num > 10_000_000_000 {
                Timestamp::from_millisecond(raw_num)
            } else {
                Timestamp::from_second(raw_num)
            }
            .map_err(|_| ValidationError::InvalidResetTimestamp {
                title: title.to_string(),
                raw: sanitize_untrusted_text(&n.to_string(), 64),
            })?;
            Ok(Some(ts.to_string()))
        }
        Some(other) => Err(ValidationError::InvalidResetTimestamp {
            title: title.to_string(),
            raw: json_type_name(other).to_string(),
        }),
    }
}
