use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::ProviderConfig;
use crate::domain::{FetchStatus, ProviderData, ProviderState};
use crate::providers::{ProviderError, ProviderFetcher, build_fetcher_with_secrets};

pub struct ProviderSlot {
    pub config: ProviderConfig,
    pub fetcher: Arc<dyn ProviderFetcher>,
    pub generation: Arc<AtomicU64>,
    pub in_flight: Arc<AtomicBool>,
}

pub struct InFlightGuard(Arc<AtomicBool>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl ProviderSlot {
    pub fn from_config(config: ProviderConfig) -> Self {
        Self::from_config_with_secrets(config, None)
    }

    pub fn from_config_with_secrets(config: ProviderConfig, secrets_path: Option<&Path>) -> Self {
        let fetcher: Arc<dyn ProviderFetcher> =
            Arc::from(build_fetcher_with_secrets(&config, secrets_path));
        Self {
            config,
            fetcher,
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_fetcher(config: ProviderConfig, fetcher: Arc<dyn ProviderFetcher>) -> Self {
        Self {
            config,
            fetcher,
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn initial_state(&self, index: usize) -> ProviderState {
        ProviderState {
            index,
            kind: self.config.kind(),
            display_title: self.config.display_title(),
            custom_icon_path: self.config.custom_icon_path().map(str::to_string),
            status: FetchStatus::Loading,
            refreshing: false,
        }
    }

    pub fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_current_generation(&self, gen_id: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == gen_id
    }

    pub fn try_acquire_in_flight(&self) -> Option<InFlightGuard> {
        self.in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| InFlightGuard(Arc::clone(&self.in_flight)))
    }
}

pub fn execute_fetch_sync(
    fetcher: &dyn ProviderFetcher,
    provider_label: &str,
    timeout: std::time::Duration,
) -> FetchStatus {
    map_fetch_result(provider_label, fetcher.fetch(timeout))
}

pub fn map_fetch_result(
    provider_label: &str,
    result: Result<ProviderData, ProviderError>,
) -> FetchStatus {
    match result {
        Ok(data) => FetchStatus::Ready(data),
        Err(err) => {
            log_provider_error(provider_label, &err);
            FetchStatus::Error {
                hint: err.user_hint().to_string(),
            }
        }
    }
}

fn log_provider_error(provider_label: &str, err: &ProviderError) {
    tracing::error!(provider = provider_label, error = %err, "Provider fetch failed");
}
