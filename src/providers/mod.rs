pub mod antigravity;
pub mod custom;
pub mod mistral_vibe;
pub mod mock;
pub mod opencode;
pub mod vercel_ai_gateway;

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::config::{ProviderConfig, SecretsError};
use crate::domain::{ProviderData, ValidationError};

const MAX_COMMAND_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_STDERR_LOG_BYTES: usize = 512;
const MAX_KILL_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("Missing credentials or configuration: {0}")]
    MissingSecret(String),
    #[error("Authentication rejected or expired: {0}")]
    Unauthorized(String),
    #[error("Secret loading failed: {0}")]
    Secrets(#[from] SecretsError),
    #[error("Provider usage unavailable: {0}")]
    Unavailable(String),
    #[error("Provider rate limited: {0}")]
    RateLimited(String),
    #[error("Provider CLI not installed: {0}")]
    CliNotFound(String),
    #[error("Provider command timed out after {0:?}")]
    Timeout(Duration),
    #[error("Provider execution failed: {0}")]
    Execution(String),
    #[error("Network request failed: {0}")]
    Network(String),
    #[error("Invalid JSON from provider: {0}")]
    Parse(String),
    #[error("Validation failed: {0}")]
    Validation(#[from] ValidationError),
}

impl ProviderError {
    pub fn user_hint(&self) -> &'static str {
        match self {
            Self::MissingSecret(_) => "Credentials not found",
            Self::Unauthorized(_) => "Auth expired or rejected",
            Self::Secrets(SecretsError::InsecurePermissions { .. }) => {
                "Insecure secrets.json permissions"
            }
            Self::Secrets(SecretsError::Parse { .. }) => "Invalid secrets.json",
            Self::Secrets(_) => "Credentials not found",
            Self::Unavailable(_) => "Usage data unavailable",
            Self::RateLimited(_) => "Rate limited",
            Self::CliNotFound(_) => "CLI not installed",
            Self::Timeout(_) => "Request timed out",
            Self::Execution(_) => "Command execution failed",
            Self::Network(_) => "Network request failed",
            Self::Parse(_) | Self::Validation(_) => "Invalid provider output",
        }
    }
}

pub trait ProviderFetcher: Send + Sync {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError>;
}

pub fn build_fetcher_with_secrets(
    cfg: &ProviderConfig,
    secrets_path: Option<&Path>,
) -> Box<dyn ProviderFetcher> {
    let secret_key = cfg.secret_key().map(str::to_string);
    let secrets = secrets_path.map(Path::to_path_buf);
    match cfg {
        ProviderConfig::Antigravity(_) => Box::new(antigravity::AntigravityFetcher),
        ProviderConfig::Opencode(_) => {
            Box::new(opencode::OpencodeFetcher::new(secret_key, secrets))
        }
        ProviderConfig::MistralVibe(_) => {
            Box::new(mistral_vibe::MistralVibeFetcher::new(secret_key, secrets))
        }
        ProviderConfig::VercelAiGateway(_) => Box::new(
            vercel_ai_gateway::VercelAiGatewayFetcher::new(secret_key, secrets),
        ),
        ProviderConfig::Custom(c) => Box::new(custom::CustomFetcher::new(
            c.command.trim().to_string(),
            c.args.clone(),
            secret_key,
            secrets,
        )),
    }
}

pub(crate) fn snap_percent_tolerance(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    if (-1e-6..0.0).contains(&value) || value == 0.0 {
        0.0
    } else if (100.0..=100.0 + 1e-6).contains(&value) {
        100.0
    } else {
        value
    }
}

pub(crate) fn clamp_finite_percent(value: f64) -> f64 {
    if value.is_finite() {
        let clamped = value.clamp(0.0, 100.0);
        if clamped == 0.0 { 0.0 } else { clamped }
    } else {
        value
    }
}

pub(crate) fn http_deadline(timeout: Duration) -> Instant {
    let capped = timeout.clamp(Duration::from_millis(100), Duration::from_secs(300));
    Instant::now()
        .checked_add(capped)
        .unwrap_or_else(Instant::now)
}

pub(crate) fn remaining_timeout(
    deadline: Instant,
    total_timeout: Duration,
) -> Result<Duration, ProviderError> {
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        Err(ProviderError::Timeout(total_timeout))
    } else {
        Ok(rem)
    }
}

pub(crate) fn map_ureq_error(
    provider_name: &str,
    err: &ureq::Error,
    timeout: Duration,
) -> ProviderError {
    let is_timeout = matches!(err, ureq::Error::Timeout(_))
        || matches!(err, ureq::Error::Io(io_err) if io_err.kind() == ErrorKind::TimedOut);
    if is_timeout {
        ProviderError::Timeout(timeout)
    } else {
        ProviderError::Network(format!("{provider_name} request failed: {err}"))
    }
}

pub(crate) fn sanitize_untrusted_text(raw: &str, max_bytes: usize) -> String {
    let filtered: String = raw
        .trim()
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect();
    if filtered.len() <= max_bytes {
        filtered
    } else {
        let mut end = max_bytes;
        while !filtered.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", filtered.get(..end).unwrap_or(""))
    }
}

pub(crate) fn read_api_response(
    resp: ureq::http::Response<ureq::Body>,
    provider_name: &str,
) -> Result<String, ProviderError> {
    read_api_response_optional(resp, provider_name, false)?.ok_or_else(|| {
        ProviderError::Network(format!("{provider_name} returned empty 404 response"))
    })
}

pub(crate) fn read_api_response_optional(
    mut resp: ureq::http::Response<ureq::Body>,
    provider_name: &str,
    allow_404: bool,
) -> Result<Option<String>, ProviderError> {
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(ProviderError::Unauthorized(format!(
            "{provider_name} auth rejected (HTTP {status})"
        )));
    }
    if status == 429 {
        return Err(ProviderError::RateLimited(format!(
            "{provider_name} rate limited (HTTP 429)"
        )));
    }
    if allow_404 && status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(ProviderError::Network(format!(
            "{provider_name} returned HTTP {status}"
        )));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_HTTP_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| {
            ProviderError::Network(format!("{provider_name} response read failed: {e}"))
        })?;
    Ok(Some(body))
}

fn active_pgids() -> &'static Mutex<Vec<u32>> {
    static REGISTRY: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

struct ActiveChildGuard {
    pgid: Option<u32>,
}

impl ActiveChildGuard {
    fn register(pgid: u32) -> Self {
        if cfg!(unix) && pgid > 1 {
            if let Ok(mut list) = active_pgids().lock() {
                list.push(pgid);
            }
            Self { pgid: Some(pgid) }
        } else {
            Self { pgid: None }
        }
    }

    fn disarm_locked(&mut self, list: &mut Vec<u32>) -> Option<u32> {
        let pgid = self.pgid.take()?;
        if let Some(pos) = list.iter().position(|&p| p == pgid) {
            list.swap_remove(pos);
        }
        Some(pgid)
    }

    fn disarm(&mut self) -> Option<u32> {
        if let Ok(mut list) = active_pgids().lock() {
            self.disarm_locked(&mut list)
        } else {
            self.pgid.take()
        }
    }
}

impl Drop for ActiveChildGuard {
    fn drop(&mut self) {
        let _ = self.disarm();
    }
}

fn resolve_kill_binary() -> Option<&'static Path> {
    for candidate in ["/usr/bin/kill", "/bin/kill"] {
        let path = Path::new(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn kill_pgid_abs(pgid: u32) {
    #[cfg(unix)]
    {
        if pgid <= 1 {
            return;
        }
        let Some(kill_bin) = resolve_kill_binary() else {
            return;
        };
        let Ok(mut killer) = Command::new(kill_bin)
            .args(["-KILL", &format!("-{pgid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let deadline = Instant::now() + MAX_KILL_WAIT;
        loop {
            match killer.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = killer.kill();
                        let _ = killer.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
    }
}

pub fn terminate_active_children() {
    if let Ok(mut list) = active_pgids().lock() {
        let pgids = std::mem::take(&mut *list);
        for pgid in pgids {
            kill_pgid_abs(pgid);
        }
    }
}

fn kill_child_and_reap(child: &mut Child, guard: &mut ActiveChildGuard) {
    if let Some(pgid) = guard.disarm() {
        kill_pgid_abs(pgid);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_pipe_reader<R: Read + Send + 'static>(pipe: R, max_bytes: u64) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.take(max_bytes).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    rx
}

fn sanitize_stderr(raw: &[u8], envs: &[(&str, &str)]) -> String {
    let mut text = String::from_utf8_lossy(raw).into_owned();
    for &(_, secret_val) in envs {
        if !secret_val.is_empty() {
            text = text.replace(secret_val, "[REDACTED]");
        }
    }
    sanitize_untrusted_text(&text, MAX_STDERR_LOG_BYTES)
}

pub(crate) fn json_type_name(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

pub(crate) fn run_isolated_command_with_timeout(
    program: &str,
    args: &[String],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> Result<String, ProviderError> {
    run_command_internal(program, args, envs, timeout, true)
}

fn apply_safe_env_allowlist(cmd: &mut Command) {
    cmd.env_clear();
    for key in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "TERM",
        "TZ",
        "TMPDIR",
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
    ] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    for (k, v) in std::env::vars_os() {
        let ks = k.to_string_lossy();
        if ks.starts_with("LC_") {
            cmd.env(k, v);
        }
    }
}

fn run_command_internal(
    program: &str,
    args: &[String],
    envs: &[(&str, &str)],
    timeout: Duration,
    isolate_env: bool,
) -> Result<String, ProviderError> {
    let mut cmd = Command::new(program);
    if isolate_env {
        apply_safe_env_allowlist(&mut cmd);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            ProviderError::CliNotFound(format!("command '{program}' not found"))
        } else {
            ProviderError::Execution(format!("failed to spawn '{program}': {e}"))
        }
    })?;
    let mut active_guard = ActiveChildGuard::register(child.id());

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ProviderError::Execution("missing stdout pipe".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ProviderError::Execution("missing stderr pipe".into()))?;

    let stdout_rx = spawn_pipe_reader(stdout, MAX_COMMAND_OUTPUT_BYTES.saturating_add(1));
    let stderr_rx = spawn_pipe_reader(stderr, MAX_COMMAND_OUTPUT_BYTES);

    let deadline = http_deadline(timeout);
    let status = loop {
        let poll_res = {
            let mut list = active_pgids().lock().ok();
            let res = child.try_wait();
            if let Ok(Some(_)) = &res {
                if let Some(ref mut g) = list {
                    let _ = active_guard.disarm_locked(g);
                } else {
                    let _ = active_guard.pgid.take();
                }
            }
            res
        };
        match poll_res {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child_and_reap(&mut child, &mut active_guard);
                    return Err(ProviderError::Timeout(timeout));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                kill_child_and_reap(&mut child, &mut active_guard);
                return Err(ProviderError::Execution(format!("wait error: {e}")));
            }
        }
    };

    let pipe_wait = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(20));
    let out_bytes = match stdout_rx.recv_timeout(pipe_wait) {
        Ok(b) => b,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            return Err(ProviderError::Timeout(timeout));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Vec::new(),
    };
    let err_bytes = stderr_rx
        .recv_timeout(Duration::from_millis(100))
        .unwrap_or_default();

    if !status.success() {
        let err_str = sanitize_stderr(&err_bytes, envs);
        return Err(ProviderError::Execution(format!(
            "'{program}' exited with {status}: {err_str}"
        )));
    }
    if out_bytes.len() as u64 > MAX_COMMAND_OUTPUT_BYTES {
        return Err(ProviderError::Parse(format!(
            "stdout from '{program}' exceeded {MAX_COMMAND_OUTPUT_BYTES} bytes"
        )));
    }

    String::from_utf8(out_bytes)
        .map_err(|e| ProviderError::Parse(format!("non-UTF-8 stdout from '{program}': {e}")))
}

pub(crate) fn shared_http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into()
    })
}
