use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::config::load_secret_value;
use crate::domain::{
    ProviderData, RawBarMode, RawProviderOutput, RawUsageGroup, RawUsageItem, RawValueSemantics,
    validate_raw_output,
};
use crate::providers::{
    ProviderError, ProviderFetcher, http_deadline, json_type_name, map_ureq_error,
    read_api_response, remaining_timeout, sanitize_untrusted_text, shared_http_agent,
};

const VERCEL_CODING_AGENT_CREDITS_URL: &str =
    "https://ai-gateway.vercel.sh/coding-agent/v1/credits";

pub struct VercelAiGatewayFetcher {
    secret_key: Option<String>,
    secrets_path: Option<PathBuf>,
}

impl VercelAiGatewayFetcher {
    pub fn new(secret_key: Option<String>, secrets_path: Option<PathBuf>) -> Self {
        Self {
            secret_key,
            secrets_path,
        }
    }
}

#[derive(Debug, Deserialize)]
struct VercelCreditsResponse {
    #[serde(default)]
    balance: Option<serde_json::Value>,
    #[serde(default)]
    total_used: Option<serde_json::Value>,
    #[serde(default)]
    token_pass: Option<VercelTokenPass>,
}

#[derive(Debug, Deserialize)]
struct VercelTokenPass {
    #[serde(default)]
    granted: Option<serde_json::Value>,
    #[serde(default)]
    remaining: Option<serde_json::Value>,
    #[serde(default)]
    resets_at: Option<String>,
    #[serde(default)]
    window: Option<VercelTokenPassWindow>,
}

#[derive(Debug, Deserialize)]
struct VercelTokenPassWindow {
    #[serde(default)]
    limit: Option<serde_json::Value>,
    #[serde(default)]
    used: Option<serde_json::Value>,
    #[serde(default)]
    resets_at: Option<String>,
}

impl ProviderFetcher for VercelAiGatewayFetcher {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError> {
        let bearer =
            resolve_vercel_api_key(self.secret_key.as_deref(), self.secrets_path.as_deref())?;
        let deadline = http_deadline(timeout);
        let req_timeout = remaining_timeout(deadline, timeout)?;
        let agent = shared_http_agent();

        let resp = agent
            .get(VERCEL_CODING_AGENT_CREDITS_URL)
            .config()
            .timeout_global(Some(req_timeout))
            .build()
            .header("Authorization", &format!("Bearer {bearer}"))
            .header("Accept", "application/json")
            .call()
            .map_err(|e| map_ureq_error("Vercel AI Gateway", &e, req_timeout))?;

        let body = read_api_response(resp, "Vercel AI Gateway")?;
        parse_vercel_credits_json(&body)
    }
}

fn resolve_vercel_api_key(
    secret_key: Option<&str>,
    secrets_path: Option<&Path>,
) -> Result<String, ProviderError> {
    if let Some(key_name) = secret_key {
        return Ok(load_secret_value(key_name, secrets_path)?);
    }
    if let Ok(env_key) = std::env::var("AI_GATEWAY_API_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    Err(ProviderError::MissingSecret(
        "No Vercel AI Gateway API key found in secrets.json or AI_GATEWAY_API_KEY".into(),
    ))
}

pub fn parse_vercel_credits_json(raw: &str) -> Result<ProviderData, ProviderError> {
    let parsed: VercelCreditsResponse =
        serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;

    let balance = parsed
        .balance
        .as_ref()
        .map(|v| parse_decimal_value("balance", v))
        .transpose()?;
    let total_used = parsed
        .total_used
        .as_ref()
        .map(|v| parse_decimal_value("total_used", v))
        .transpose()?;

    let token_pass_items = parsed
        .token_pass
        .as_ref()
        .map(build_token_pass_items)
        .transpose()?
        .unwrap_or_default();

    let credit_items = build_credit_items(balance, total_used);

    let output = if !token_pass_items.is_empty() {
        let has_nonzero_credits =
            balance.is_some_and(|b| b.abs() > 1e-9) || total_used.is_some_and(|u| u.abs() > 1e-9);
        if has_nonzero_credits && !credit_items.is_empty() {
            RawProviderOutput {
                groups: Some(vec![
                    RawUsageGroup {
                        title: "Token Pass".to_string(),
                        description: None,
                        items: token_pass_items,
                    },
                    RawUsageGroup {
                        title: "Credits".to_string(),
                        description: None,
                        items: credit_items,
                    },
                ]),
                items: None,
            }
        } else {
            RawProviderOutput {
                groups: None,
                items: Some(token_pass_items),
            }
        }
    } else if !credit_items.is_empty() {
        RawProviderOutput {
            groups: None,
            items: Some(credit_items),
        }
    } else {
        return Err(ProviderError::Parse(
            "Vercel credits response missing balance and token_pass".into(),
        ));
    };

    Ok(validate_raw_output(output)?)
}

fn build_token_pass_items(tp: &VercelTokenPass) -> Result<Vec<RawUsageItem>, ProviderError> {
    let granted = tp
        .granted
        .as_ref()
        .map(|v| parse_decimal_value("token_pass.granted", v))
        .transpose()?;
    let remaining = tp
        .remaining
        .as_ref()
        .map(|v| parse_decimal_value("token_pass.remaining", v))
        .transpose()?;

    let mut items = Vec::new();
    match (granted, remaining) {
        (Some(max), Some(left)) if max > 0.0 => {
            let used = (max - left).max(0.0);
            items.push(RawUsageItem::Bar {
                title: "Monthly".to_string(),
                description: None,
                mode: RawBarMode::Budget,
                value: used,
                max: Some(max),
                unit: Some("USD".to_string()),
                semantics: RawValueSemantics::Used,
                resets_at: tp.resets_at.clone(),
            });
        }
        (_, Some(left)) => {
            items.push(RawUsageItem::Credit {
                title: "Monthly Remaining".to_string(),
                description: None,
                value: left,
                unit: "USD".to_string(),
                resets_at: tp.resets_at.clone(),
            });
        }
        _ => {}
    }

    if let Some(win) = &tp.window {
        let limit = win
            .limit
            .as_ref()
            .map(|v| parse_decimal_value("token_pass.window.limit", v))
            .transpose()?;
        let used = win
            .used
            .as_ref()
            .map(|v| parse_decimal_value("token_pass.window.used", v))
            .transpose()?;
        if let (Some(max), Some(used)) = (limit, used)
            && max > 0.0
            && used >= 0.0
        {
            items.push(RawUsageItem::Bar {
                title: "5h Window".to_string(),
                description: None,
                mode: RawBarMode::Budget,
                value: used,
                max: Some(max),
                unit: Some("USD".to_string()),
                semantics: RawValueSemantics::Used,
                resets_at: win.resets_at.clone(),
            });
        }
    }

    Ok(items)
}

fn build_credit_items(balance: Option<f64>, total_used: Option<f64>) -> Vec<RawUsageItem> {
    let mut items = Vec::new();
    if let Some(bal) = balance {
        items.push(RawUsageItem::Credit {
            title: "Balance".to_string(),
            description: None,
            value: bal,
            unit: "USD".to_string(),
            resets_at: None,
        });
    }
    if let Some(used) = total_used {
        items.push(RawUsageItem::Credit {
            title: "Total Used".to_string(),
            description: None,
            value: used,
            unit: "USD".to_string(),
            resets_at: None,
        });
    }
    items
}

fn parse_decimal_value(field: &str, val: &serde_json::Value) -> Result<f64, ProviderError> {
    let num = match val {
        serde_json::Value::String(s) => s.trim().parse::<f64>().map_err(|_| {
            ProviderError::Parse(format!(
                "Invalid decimal '{field}' value: '{}'",
                sanitize_untrusted_text(s, 64)
            ))
        })?,
        serde_json::Value::Number(n) => n.as_f64().ok_or_else(|| {
            ProviderError::Parse(format!(
                "Invalid numeric '{field}' value: {}",
                sanitize_untrusted_text(&n.to_string(), 64)
            ))
        })?,
        other => {
            return Err(ProviderError::Parse(format!(
                "Expected string or number for '{field}', got {}",
                json_type_name(other)
            )));
        }
    };
    if !num.is_finite() {
        return Err(ProviderError::Parse(format!("Non-finite '{field}' value")));
    }
    Ok(num)
}
