use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::Deserialize;

use crate::config::{load_secret_value, read_owner_only_file_bounded};
use crate::domain::{
    ProviderData, RawBarMode, RawProviderOutput, RawUsageGroup, RawUsageItem, RawValueSemantics,
    validate_raw_output,
};
use crate::providers::{
    ProviderError, ProviderFetcher, build_http_agent, clamp_finite_percent, http_deadline,
    map_ureq_error, remaining_timeout,
};

const DEFAULT_MISTRAL_API_BASE: &str = "https://api.mistral.ai";
const API_KEY_KEYRING_SERVICE: &str = "ai.mistral.vibe";
const MAX_INFLIGHT_KEYRING_LOOKUPS: usize = 4;

pub struct MistralVibeFetcher {
    secret_key: Option<String>,
    secrets_path: Option<PathBuf>,
}

impl MistralVibeFetcher {
    pub fn new(secret_key: Option<String>, secrets_path: Option<PathBuf>) -> Self {
        Self {
            secret_key,
            secrets_path,
        }
    }
}

#[derive(Debug, Deserialize)]
struct BudgetResponse {
    #[serde(default)]
    vibe_budget: Option<BudgetDetail>,
    #[serde(default)]
    api_budget: Option<BudgetDetail>,
    #[serde(default)]
    merged: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct BudgetDetail {
    usage_percentage: f64,
    #[serde(default)]
    included: Option<bool>,
    #[serde(default)]
    initial_budget: Option<f64>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    reset_at: Option<String>,
    #[serde(default)]
    windows: Vec<BudgetWindow>,
}

#[derive(Debug, Deserialize)]
struct BudgetWindow {
    name: String,
    #[serde(default)]
    amount: Option<f64>,
    #[serde(default)]
    used: Option<f64>,
    usage_percentage: f64,
    #[serde(default)]
    resets_at: Option<String>,
}

impl ProviderFetcher for MistralVibeFetcher {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError> {
        let deadline = http_deadline(timeout);
        let agent = build_http_agent(timeout);
        let bearer = match self.secret_key.as_deref() {
            Some(key_name) => load_secret_value(key_name, self.secrets_path.as_deref())?,
            None => resolve_mistral_api_key(deadline, timeout)?,
        };
        let api_base = DEFAULT_MISTRAL_API_BASE.trim_end_matches('/');
        let budget_timeout = remaining_timeout(deadline, timeout)?;

        let budget_body = get_mistral_json(
            &agent,
            &format!("{api_base}/v1/billing/budget"),
            &bearer,
            budget_timeout,
        )?;

        parse_mistral_billing_json(budget_body.as_deref())
    }
}

fn get_mistral_json(
    agent: &ureq::Agent,
    url: &str,
    bearer: &str,
    timeout: Duration,
) -> Result<Option<String>, ProviderError> {
    let mut resp = agent
        .get(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Authorization", &format!("Bearer {bearer}"))
        .header("Accept", "application/json")
        .call()
        .map_err(|e| map_ureq_error("Mistral", &e, timeout))?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| ProviderError::Network(format!("Mistral response read failed: {e}")))?;

    if status == 401 || status == 403 {
        return Err(ProviderError::Unauthorized(format!(
            "Mistral token unauthorized (HTTP {status})"
        )));
    }
    if status == 429 {
        return Err(ProviderError::RateLimited(
            "Mistral billing endpoint rate limited (HTTP 429)".into(),
        ));
    }
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(ProviderError::Network(format!(
            "Mistral returned HTTP {status}"
        )));
    }
    Ok(Some(body))
}

pub fn parse_mistral_billing_json(budget_raw: Option<&str>) -> Result<ProviderData, ProviderError> {
    let budget_resp: Option<BudgetResponse> = match budget_raw {
        Some(raw) => Some(
            serde_json::from_str(raw)
                .map_err(|e| ProviderError::Parse(format!("Invalid budget JSON: {e}")))?,
        ),
        None => None,
    };

    let mut groups = Vec::new();
    let mut api_group_present = false;

    if let Some(resp) = budget_resp {
        let merged = resp.merged.unwrap_or(false);
        let mut vibe_populated = false;

        if let Some(vibe) = resp.vibe_budget
            && let Some(group) = build_budget_group("Vibe", vibe)
        {
            vibe_populated = true;
            groups.push(group);
        }

        if (!merged || !vibe_populated)
            && let Some(api) = resp.api_budget
            && let Some(group) = build_budget_group("API", api)
        {
            api_group_present = true;
            groups.push(group);
        }
    }

    if groups.is_empty() {
        return Err(ProviderError::Unavailable(
            "Mistral billing endpoints unavailable".into(),
        ));
    }

    if groups.len() == 1
        && !api_group_present
        && let Some(only) = groups.pop()
    {
        return Ok(validate_raw_output(RawProviderOutput {
            groups: None,
            items: Some(only.items),
        })?);
    }

    Ok(validate_raw_output(RawProviderOutput {
        groups: Some(groups),
        items: None,
    })?)
}

fn sanitize_optional_timestamp(label: &str, raw: Option<String>) -> Option<String> {
    let val = raw?;
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.parse::<Timestamp>().is_ok() {
        Some(trimmed.to_string())
    } else {
        tracing::warn!(
            window = label,
            raw = trimmed,
            "Ignoring invalid Mistral reset timestamp"
        );
        None
    }
}

fn build_budget_group(group_title: &str, detail: BudgetDetail) -> Option<RawUsageGroup> {
    let has_allowance = detail
        .included
        .unwrap_or_else(|| detail.initial_budget.is_some_and(|v| v > 0.0));
    let currency = detail
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("USD")
        .to_string();

    let mut items = Vec::new();
    if has_allowance {
        if !detail.windows.is_empty() {
            for w in detail.windows {
                let title = capitalize_window_name(&w.name);
                let resets_at = sanitize_optional_timestamp(&title, w.resets_at);
                let item = match (w.used, w.amount) {
                    (Some(used), Some(max))
                        if used.is_finite() && used >= 0.0 && max.is_finite() && max > 0.0 =>
                    {
                        RawUsageItem::Bar {
                            title,
                            description: None,
                            mode: RawBarMode::Budget,
                            value: used,
                            max: Some(max),
                            unit: Some(currency.clone()),
                            semantics: RawValueSemantics::Used,
                            resets_at,
                        }
                    }
                    _ => {
                        let pct = if w.usage_percentage.is_finite() {
                            clamp_finite_percent(w.usage_percentage)
                        } else {
                            0.0
                        };
                        RawUsageItem::Bar {
                            title,
                            description: None,
                            mode: RawBarMode::Percent,
                            value: pct,
                            max: None,
                            unit: None,
                            semantics: RawValueSemantics::Used,
                            resets_at,
                        }
                    }
                };
                items.push(item);
            }
        } else {
            let resets_at = sanitize_optional_timestamp("Month", detail.reset_at);
            let safe_pct = if detail.usage_percentage.is_finite() {
                detail.usage_percentage.max(0.0)
            } else {
                0.0
            };
            let item = match detail.initial_budget {
                Some(max) if max.is_finite() && max > 0.0 => {
                    let used = (safe_pct / 100.0) * max;
                    RawUsageItem::Bar {
                        title: "Month".to_string(),
                        description: None,
                        mode: RawBarMode::Budget,
                        value: used,
                        max: Some(max),
                        unit: Some(currency),
                        semantics: RawValueSemantics::Used,
                        resets_at,
                    }
                }
                _ => {
                    let pct = clamp_finite_percent(safe_pct);
                    RawUsageItem::Bar {
                        title: "Month".to_string(),
                        description: None,
                        mode: RawBarMode::Percent,
                        value: pct,
                        max: None,
                        unit: None,
                        semantics: RawValueSemantics::Used,
                        resets_at,
                    }
                }
            };
            items.push(item);
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(RawUsageGroup {
        title: group_title.to_string(),
        description: None,
        items,
    })
}

fn capitalize_window_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "Window".to_string();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Window".to_string(),
    }
}

fn vibe_home_dir() -> Option<PathBuf> {
    if let Some(vh) = std::env::var_os("VIBE_HOME")
        && !vh.is_empty()
    {
        return Some(PathBuf::from(vh));
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".vibe"))
}

struct KeyringInflightGuard(&'static AtomicUsize);

impl Drop for KeyringInflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn keyring_get_with_timeout(
    service: &'static str,
    user: &'static str,
    timeout: Duration,
) -> Option<String> {
    static INFLIGHT: AtomicUsize = AtomicUsize::new(0);
    let prev = INFLIGHT.fetch_add(1, Ordering::AcqRel);
    if prev >= MAX_INFLIGHT_KEYRING_LOOKUPS {
        INFLIGHT.fetch_sub(1, Ordering::AcqRel);
        tracing::warn!("Skipping Mistral keyring lookup: too many stalled keyring calls");
        return None;
    }

    let (tx, rx) = mpsc::sync_channel(1);
    let spawn_res = std::thread::Builder::new()
        .name("aiud-keyring".into())
        .spawn(move || {
            let _guard = KeyringInflightGuard(&INFLIGHT);
            let res = keyring::Entry::new(service, user)
                .ok()
                .and_then(|e| e.get_password().ok());
            let _ = tx.send(res);
        });
    if spawn_res.is_err() {
        INFLIGHT.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    rx.recv_timeout(timeout).ok().flatten()
}

fn resolve_mistral_api_key(
    deadline: Instant,
    total_timeout: Duration,
) -> Result<String, ProviderError> {
    if let Ok(val) = std::env::var("MISTRAL_API_KEY")
        && !val.trim().is_empty()
    {
        return Ok(val.trim().to_string());
    }

    let vibe_home = vibe_home_dir();
    resolve_api_key(vibe_home.as_deref(), deadline, total_timeout)?.ok_or_else(|| {
        ProviderError::MissingSecret(
            "No Mistral API key found in secrets.json, ~/.vibe/.env, keyring, or MISTRAL_API_KEY"
                .into(),
        )
    })
}

fn parse_dotenv_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parsed = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"').map(|(inner, _)| inner).unwrap_or(rest)
    } else if let Some(rest) = trimmed.strip_prefix('\'') {
        rest.split_once('\'')
            .map(|(inner, _)| inner)
            .unwrap_or(rest)
    } else {
        let mut end = trimmed.len();
        for (idx, ch) in trimmed.char_indices() {
            if ch == '#'
                && idx
                    .checked_sub(1)
                    .and_then(|prev| trimmed.as_bytes().get(prev))
                    .is_some_and(u8::is_ascii_whitespace)
            {
                end = idx;
                break;
            }
        }
        trimmed.get(..end).unwrap_or(trimmed).trim()
    };
    let clean = parsed.trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

fn resolve_api_key(
    vibe_home: Option<&Path>,
    deadline: Instant,
    total_timeout: Duration,
) -> Result<Option<String>, ProviderError> {
    if let Some(home) = vibe_home {
        let env_path = home.join(".env");
        if is_safe_secret_file(&env_path)
            && let Ok(bytes) = read_owner_only_file_bounded(&env_path, 1024 * 1024)
            && let Ok(dotenv) = String::from_utf8(bytes)
        {
            for line in dotenv.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('#') || trimmed.is_empty() {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=')
                    && k.trim() == "MISTRAL_API_KEY"
                    && let Some(val) = parse_dotenv_value(v)
                {
                    return Ok(Some(val));
                }
            }
        }
    }
    let rem = remaining_timeout(deadline, total_timeout)?.min(Duration::from_secs(2));
    if let Some(secret) = keyring_get_with_timeout(API_KEY_KEYRING_SERVICE, "MISTRAL_API_KEY", rem)
        && !secret.trim().is_empty()
    {
        return Ok(Some(secret.trim().to_string()));
    }
    Ok(None)
}

fn is_safe_secret_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        tracing::warn!(path = %path.display(), "Ignoring secret file that is a symlink or non-regular file");
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            tracing::warn!(path = %path.display(), "Ignoring secret file with insecure permissions (expected 0600)");
            return false;
        }
    }
    true
}
