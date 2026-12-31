use std::path::PathBuf;
use std::time::Duration;

use crate::config::load_secret_value;
use crate::domain::{ProviderData, RawProviderOutput, validate_raw_output};
use crate::providers::{ProviderError, ProviderFetcher, run_isolated_command_with_timeout};

pub struct CustomFetcher {
    command: String,
    args: Vec<String>,
    secret_key: Option<String>,
    secrets_path: Option<PathBuf>,
}

impl CustomFetcher {
    pub fn new(
        command: String,
        args: Vec<String>,
        secret_key: Option<String>,
        secrets_path: Option<PathBuf>,
    ) -> Self {
        Self {
            command,
            args,
            secret_key,
            secrets_path,
        }
    }
}

impl ProviderFetcher for CustomFetcher {
    fn fetch(&self, timeout: Duration) -> Result<ProviderData, ProviderError> {
        let stdout = if let Some(key_name) = self.secret_key.as_deref() {
            let secret = load_secret_value(key_name, self.secrets_path.as_deref())?;
            run_isolated_command_with_timeout(
                &self.command,
                &self.args,
                &[("AIUD_SECRET", secret.as_str())],
                timeout,
            )?
        } else {
            run_isolated_command_with_timeout(&self.command, &self.args, &[], timeout)?
        };
        parse_and_validate_custom_json(&stdout)
    }
}

pub fn parse_and_validate_custom_json(raw: &str) -> Result<ProviderData, ProviderError> {
    let parsed: RawProviderOutput =
        serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;
    Ok(validate_raw_output(parsed)?)
}
