use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::Timestamp;

use aiud::app::{
    InstanceAcquire, InstanceScope, ProviderSlot, acquire_or_toggle, clamp_measured_window_size,
    clamped_initial_window_size, initial_window_size, orchestrator::map_fetch_result,
};
use aiud::config::{
    AppConfig, BarDirection, LayoutDirection, PositionConfig, PositionMode, ProviderKind,
    SecretsError, SizingConfig, SizingMode, ThemeMode, ThemePreference, default_colors_path,
    default_config_path, default_secrets_path, load_config, load_secret_value,
    parse_and_validate_config, resolve_colors_path, resolve_secrets_path,
};
use aiud::domain::{
    BarMetric, FetchStatus, MetricValue, ProviderContent, ProviderData, format_bar_summary,
    format_compact_number, format_credit_value, format_reset_countdown,
};
use aiud::providers::ProviderError;
use aiud::providers::antigravity::parse_agy_usage_json;
use aiud::providers::custom::parse_and_validate_custom_json;
use aiud::providers::mistral_vibe::{parse_mistral_billing_json, read_mistral_dotenv_key};
use aiud::providers::mock::mock_all_states;
use aiud::providers::opencode::{parse_opencode_go_usage_json, read_opencode_go_token};
use aiud::providers::vercel_ai_gateway::parse_vercel_credits_json;
use aiud::ui::assets::{IconCache, load_custom_icon};
use aiud::ui::components::compute_scroll_step;
use aiud::ui::theme::{DashboardTheme, read_colors_stamp};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create isolated temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn config_built_in_rejects_extra_fields_and_formats_title() {
    let valid = r#"{
        "bar_direction": "left",
        "providers": [
            { "type": "antigravity", "enabled": true, "name": "Work", "timeout_ms": 9000 },
            { "type": "opencode", "enabled": true, "secret_key": "oc_personal" },
            { "type": "mistral-vibe", "enabled": false, "name": "  " },
            { "type": "vercel-ai-gateway", "enabled": true, "secret_key": "vercel_gw" },
            { "type": "custom", "enabled": true, "command": "/bin/true", "icon": "/tmp/a.svg", "secret_key": "custom_tok" },
            { "type": "custom", "enabled": true, "name": "My Endpoint", "command": "/bin/true" }
        ]
    }"#;

    let cfg = parse_and_validate_config(valid, Path::new("aiud.json")).expect("valid config");
    assert_eq!(cfg.providers.len(), 6);
    assert_eq!(cfg.providers[0].display_title(), "Antigravity - Work");
    assert_eq!(cfg.providers[1].display_title(), "OpenCode Go");
    assert_eq!(cfg.providers[1].secret_key(), Some("oc_personal"));
    assert_eq!(cfg.providers[2].display_title(), "Mistral Vibe");
    assert_eq!(cfg.providers[3].display_title(), "Vercel AI Gateway");
    assert_eq!(cfg.providers[3].secret_key(), Some("vercel_gw"));
    assert_eq!(cfg.providers[4].display_title(), "Custom");
    assert_eq!(cfg.providers[4].secret_key(), Some("custom_tok"));
    assert_eq!(cfg.providers[5].display_title(), "My Endpoint");

    let agy_secret = r#"{
        "providers": [
            { "type": "antigravity", "enabled": true, "secret_key": "bad" }
        ]
    }"#;
    assert!(parse_and_validate_config(agy_secret, Path::new("aiud.json")).is_err());

    let empty_secret_key = r#"{
        "providers": [
            { "type": "opencode", "enabled": true, "secret_key": "   " }
        ]
    }"#;
    assert!(parse_and_validate_config(empty_secret_key, Path::new("aiud.json")).is_err());

    let invalid_extra = r#"{
        "providers": [
            { "type": "opencode", "enabled": true, "unit": "USD" }
        ]
    }"#;
    assert!(parse_and_validate_config(invalid_extra, Path::new("aiud.json")).is_err());

    let invalid_opacity = r#"{
        "window": { "opacity": 1.5 },
        "providers": []
    }"#;
    assert!(parse_and_validate_config(invalid_opacity, Path::new("aiud.json")).is_err());

    let negative_margin = r#"{
        "window": { "position": { "margin": { "top": -1 } } },
        "providers": []
    }"#;
    assert!(parse_and_validate_config(negative_margin, Path::new("aiud.json")).is_err());

    assert!(
        parse_and_validate_config(
            r#"{"providers":[{"type":"opencode","timeout_ms":0}]}"#,
            Path::new("aiud.json"),
        )
        .is_err()
    );
    assert!(
        parse_and_validate_config(
            r#"{"providers":[{"type":"opencode","timeout_ms":999999999}]}"#,
            Path::new("aiud.json"),
        )
        .is_err()
    );
}

#[test]
fn domain_bar_math_and_countdown_formatting() {
    let bar_pct = BarMetric::from_left_fraction(0.75);
    assert!((bar_pct.display_percent(BarDirection::Used) - 25.0).abs() < 1e-6);
    assert!((bar_pct.display_percent(BarDirection::Left) - 75.0).abs() < 1e-6);
    assert!((bar_pct.fill_fraction(BarDirection::Used) - 0.25).abs() < 1e-6);
    assert!((bar_pct.fill_fraction(BarDirection::Left) - 0.75).abs() < 1e-6);
    assert_eq!(format_bar_summary(&bar_pct, BarDirection::Left), "75% left");
    assert_eq!(format_bar_summary(&bar_pct, BarDirection::Used), "25% used");

    let budget = BarMetric::from_budget(12.5, 50.0, "USD".into());
    assert!((budget.display_percent(BarDirection::Used) - 25.0).abs() < 1e-6);
    assert_eq!(
        format_bar_summary(&budget, BarDirection::Used),
        "25% used (12.5 / 50 USD)"
    );
    assert_eq!(
        format_bar_summary(&budget, BarDirection::Left),
        "75% left (37.5 / 50 USD)"
    );

    assert_eq!(format_credit_value(450.0, "credit"), "450 credit");
    assert_eq!(format_credit_value(3.25, "USD"), "3.25 USD");
    assert_eq!(format_credit_value(40.0, "%"), "40%");
    assert_eq!(format_credit_value(750_000.0, "token"), "750k token");
    assert_eq!(format_credit_value(1e30, "token"), "1.00e30 token");
    assert_eq!(format_compact_number(999_999.999), "1M");
    assert_eq!(format_compact_number(999_999_999.0), "1B");

    let zero_max_bar = BarMetric::from_budget(10.0, 0.0, "USD".into());
    assert_eq!(
        format_bar_summary(&zero_max_bar, BarDirection::Left),
        "0% left (0 / 0 USD)"
    );
    assert_eq!(
        format_bar_summary(&zero_max_bar, BarDirection::Used),
        "0% used (0 / 0 USD)"
    );

    let near_empty = BarMetric::from_budget(99.6, 100.0, "USD".into());
    assert_eq!(
        format_bar_summary(&near_empty, BarDirection::Left),
        "<1% left (0.4 / 100 USD)"
    );
    assert_eq!(
        format_bar_summary(&near_empty, BarDirection::Used),
        "99% used (99.6 / 100 USD)"
    );

    let overage = BarMetric::from_budget(120.0, 100.0, "USD".into());
    assert!((overage.fill_fraction(BarDirection::Used) - 1.0).abs() < 1e-6);
    assert!((overage.fill_fraction(BarDirection::Left) - 0.0).abs() < 1e-6);
    assert_eq!(
        format_bar_summary(&overage, BarDirection::Used),
        "120% used (120 / 100 USD)"
    );
    assert_eq!(
        format_bar_summary(&overage, BarDirection::Left),
        "0% left (0 / 100 USD)"
    );

    let ten_pct_left = BarMetric::from_left_fraction(0.10);
    let dark_theme = DashboardTheme::from_mode(ThemeMode::Dark, true, 0.9);
    assert_eq!(
        dark_theme.bar_fill_color(ten_pct_left.used_percent),
        dark_theme.danger
    );

    let now: Timestamp = "2026-12-30T10:00:00Z".parse().unwrap();
    let future_days: Timestamp = "2027-01-01T14:15:00Z".parse().unwrap();
    assert_eq!(
        format_reset_countdown(future_days, now),
        "Resets in 2d 4h 15m"
    );

    let future_secs: Timestamp = "2026-12-30T10:00:30Z".parse().unwrap();
    assert_eq!(format_reset_countdown(future_secs, now), "Resets in <1m");

    let future_mins: Timestamp = "2026-12-30T10:25:00Z".parse().unwrap();
    assert_eq!(format_reset_countdown(future_mins, now), "Resets in 25m");

    let past: Timestamp = "2026-12-30T09:59:00Z".parse().unwrap();
    assert_eq!(format_reset_countdown(past, now), "Resetting soon");

    let stale_past: Timestamp = "2026-12-29T00:00:00Z".parse().unwrap();
    assert_eq!(format_reset_countdown(stale_past, now), "Reset pending");
}

#[test]
fn parse_antigravity_groups() {
    let raw = r#"{
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini",
                        "buckets": [
                            {
                                "id": "b1",
                                "name": "5h",
                                "window": "5h",
                                "remaining_fraction": 0.8,
                                "reset_time": "2026-12-31T05:00:00Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude & ChatGPT",
                        "buckets": [
                            {
                                "id": "b2",
                                "name": "Weekly",
                                "window": "7d",
                                "remaining_fraction": 0.4,
                                "reset_time": "2027-01-05T00:00:00Z"
                            }
                        ]
                    }
                ]
            }
        }
    }"#;

    let data = parse_agy_usage_json(raw).expect("valid agy output");
    match data.content {
        ProviderContent::Groups(groups) => {
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0].title, "Gemini");
            assert_eq!(groups[0].items[0].title, "5h");
            assert_eq!(groups[1].items[0].title, "Weekly (7d)");
        }
        _ => panic!("expected grouped content"),
    }

    let out_of_range = r#"{
        "command": {
            "data": {
                "groups": [
                    {
                        "name": "Gemini",
                        "buckets": [
                            { "name": "5h", "remaining_fraction": 1.5 }
                        ]
                    }
                ]
            }
        }
    }"#;
    assert!(parse_agy_usage_json(out_of_range).is_err());
}

#[test]
fn parse_opencode_go_and_mistral_vibe_responses() {
    let opencode_raw = r#"{
        "usage": {
            "rolling": { "status": "ok", "percent": 22.0, "resetsAt": "2026-12-31T03:00:00Z" },
            "weekly": { "status": "rate-limited", "percent": 100.0, "resetsAt": 1798761600000 },
            "monthly": { "status": "ok", "percent": 65.0, "resetsAt": null }
        }
    }"#;
    let oc = parse_opencode_go_usage_json(opencode_raw).expect("valid opencode");
    match oc.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 3);
            assert_eq!(items[1].description.as_deref(), Some("Rate limited"));
            assert!(items[1].resets_at.is_some());
        }
        _ => panic!("expected flat content"),
    }

    let overage_oc = r#"{"usage":{"rolling":{"percent":105.0}}}"#;
    let oc_clamped = parse_opencode_go_usage_json(overage_oc).expect("overage clamped");
    if let ProviderContent::Flat(items) = oc_clamped.content
        && let MetricValue::Bar(bar) = &items[0].metric
    {
        assert_eq!(bar.display_percent(BarDirection::Used), 100.0);
    }

    assert!(parse_opencode_go_usage_json(r#"{"usage":{}}"#).is_err());

    let bad_opencode_ts = r#"{
        "usage": {
            "rolling": { "percent": 10.0, "resetsAt": "not-a-timestamp" }
        }
    }"#;
    let oc_bad_ts = parse_opencode_go_usage_json(bad_opencode_ts).expect("graceful fallback");
    if let ProviderContent::Flat(items) = oc_bad_ts.content {
        assert!(items[0].resets_at.is_none());
    }

    let budget_raw = r#"{
        "vibe_budget": {
            "usage_percentage": 25.0,
            "initial_budget": 100.0,
            "included": true,
            "currency": "USD",
            "reset_at": "2027-01-01T00:00:00Z",
            "payg_enabled": false,
            "windows": [
                { "name": "month", "amount": 100.0, "used": 25.0, "usage_percentage": 25.0, "resets_at": "2027-01-01T00:00:00Z" }
            ]
        },
        "api_budget": {
            "usage_percentage": 75.0,
            "initial_budget": 100.0,
            "included": true,
            "currency": "USD",
            "reset_at": "2027-01-01T00:00:00Z",
            "payg_enabled": false,
            "windows": [
                { "name": "month", "amount": 100.0, "used": 75.0, "usage_percentage": 75.0, "resets_at": "2027-01-01T00:00:00Z" }
            ]
        },
        "merged": false
    }"#;
    let mv = parse_mistral_billing_json(Some(budget_raw)).expect("valid mistral");
    match mv.content {
        ProviderContent::Groups(groups) => {
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0].title, "Vibe");
            assert_eq!(groups[0].items[0].title, "Month");
            assert_eq!(groups[1].title, "API");
        }
        _ => panic!("expected grouped mistral items (Vibe + API)"),
    }

    let merged_fallback_api = r#"{
        "vibe_budget": {
            "usage_percentage": 40.0,
            "included": false,
            "payg_enabled": true
        },
        "api_budget": {
            "usage_percentage": 10.0,
            "initial_budget": 50.0,
            "included": true
        },
        "merged": true
    }"#;
    let mv_api = parse_mistral_billing_json(Some(merged_fallback_api))
        .expect("merged with empty vibe falls back to API group");
    match mv_api.content {
        ProviderContent::Groups(groups) => {
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].title, "API");
        }
        _ => panic!("expected API group context preserved"),
    }
}

#[test]
fn parse_vercel_ai_gateway_credits_budget_and_zero_balance() {
    let active = r#"{"balance":"75","total_used":"25"}"#;
    let data = parse_vercel_credits_json(active).expect("valid vercel credits");
    match data.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].title, "Balance");
            assert_eq!(items[1].title, "Total Used");
            assert!(matches!(
                items[0].metric,
                MetricValue::Credit { amount, .. } if (amount - 75.0).abs() < 1e-6
            ));
            assert!(matches!(
                items[1].metric,
                MetricValue::Credit { amount, .. } if (amount - 25.0).abs() < 1e-6
            ));
        }
        _ => panic!("expected flat content"),
    }

    let zero = r#"{"balance":"0","total_used":"0"}"#;
    let zero_data = parse_vercel_credits_json(zero).expect("valid zero credits");
    match zero_data.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].title, "Balance");
            assert_eq!(items[1].title, "Total Used");
        }
        _ => panic!("expected credit rows for zero total"),
    }

    assert!(parse_vercel_credits_json(r#"{"balance":"bad","total_used":"0"}"#).is_err());

    let token_pass_only = r#"{
        "balance": "0",
        "total_used": "0",
        "token_pass": {
            "granted": "100",
            "remaining": "75",
            "resets_at": "2027-01-01T00:00:00.000Z",
            "window": {
                "limit": "20",
                "used": "25",
                "started_at": "2026-12-18T12:40:00.000Z",
                "resets_at": "2026-12-18T17:40:00.000Z"
            }
        }
    }"#;
    let tp_data = parse_vercel_credits_json(token_pass_only).expect("valid token_pass");
    match tp_data.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].title, "Monthly");
            assert!(items[0].resets_at.is_some());
            if let MetricValue::Bar(bar) = &items[0].metric {
                assert_eq!(
                    format_bar_summary(bar, BarDirection::Left),
                    "75% left (75 / 100 USD)"
                );
            } else {
                panic!("expected monthly bar");
            }
            assert_eq!(items[1].title, "5h Window");
            assert!(items[1].resets_at.is_some());
            if let MetricValue::Bar(bar) = &items[1].metric {
                assert_eq!(
                    format_bar_summary(bar, BarDirection::Used),
                    "125% used (25 / 20 USD)"
                );
            } else {
                panic!("expected 5h window bar");
            }
        }
        _ => panic!("expected flat token_pass items when balance is zero"),
    }

    let tp_plus_with_credits = r#"{
        "balance": "60",
        "total_used": "40",
        "token_pass": {
            "granted": "200",
            "remaining": "150",
            "resets_at": "2027-01-01T00:00:00.000Z",
            "window": null
        }
    }"#;
    let grouped =
        parse_vercel_credits_json(tp_plus_with_credits).expect("valid token_pass + credits");
    match grouped.content {
        ProviderContent::Groups(groups) => {
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0].title, "Token Pass");
            assert_eq!(groups[0].items.len(), 1);
            assert_eq!(groups[0].items[0].title, "Monthly");
            assert_eq!(groups[1].title, "Credits");
            assert_eq!(groups[1].items.len(), 2);
            assert_eq!(groups[1].items[0].title, "Balance");
            assert_eq!(groups[1].items[1].title, "Total Used");
        }
        _ => panic!("expected Token Pass + Credits groups"),
    }
}

#[test]
fn custom_provider_mixed_units_and_validation_rejects_bad_data() {
    let valid_mixed = r#"{
        "items": [
            {
                "title": "API Spend",
                "kind": "bar",
                "mode": "budget",
                "value": 15.0,
                "max": 60.0,
                "unit": "USD",
                "resets_at": "2027-01-01T00:00:00Z"
            },
            {
                "title": "Token Allowance",
                "kind": "bar",
                "mode": "budget",
                "value": 250000,
                "max": 1000000,
                "unit": "token"
            },
            {
                "title": "Extra Credits",
                "kind": "credit",
                "value": 99.5,
                "unit": "credit"
            }
        ]
    }"#;
    let parsed = parse_and_validate_custom_json(valid_mixed).expect("valid custom json");
    match parsed.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 3);
            assert!(matches!(items[2].metric, MetricValue::Credit { .. }));
        }
        _ => panic!("expected flat custom items"),
    }

    let missing_unit = r#"{
        "items": [
            { "title": "Bad", "kind": "bar", "mode": "budget", "value": 10, "max": 50 }
        ]
    }"#;
    assert!(parse_and_validate_custom_json(missing_unit).is_err());

    let zero_max = r#"{
        "items": [
            { "title": "Bad", "kind": "bar", "mode": "budget", "value": 10, "max": 0, "unit": "USD" }
        ]
    }"#;
    assert!(parse_and_validate_custom_json(zero_max).is_err());

    let ambiguous = r#"{
        "groups": [{ "title": "G", "items": [{ "title": "X", "kind": "credit", "value": 1, "unit": "credit" }] }],
        "items": [{ "title": "X", "kind": "credit", "value": 1, "unit": "credit" }]
    }"#;
    assert!(parse_and_validate_custom_json(ambiguous).is_err());

    let over_pct = r#"{
        "items": [{ "title": "Pct", "kind": "bar", "mode": "percent", "value": 105.0 }]
    }"#;
    assert!(parse_and_validate_custom_json(over_pct).is_err());

    let bad_reset_ts = r#"{
        "items": [{ "title": "Pct", "kind": "bar", "mode": "percent", "value": 50.0, "resets_at": "invalid-date" }]
    }"#;
    assert!(parse_and_validate_custom_json(bad_reset_ts).is_err());

    let negative_budget = r#"{
        "items": [{ "title": "Spend", "kind": "bar", "mode": "budget", "value": -5.0, "max": 50.0, "unit": "USD" }]
    }"#;
    assert!(parse_and_validate_custom_json(negative_budget).is_err());
}

#[test]
fn sizing_handles_fixed_and_dynamic_modes() {
    let pos = PositionConfig::default();

    let fixed_cfg = SizingConfig {
        mode: SizingMode::Fixed,
        width: 380.0,
        height: 400.0,
        card_width: None,
        max_width: Some(460.0),
        max_height: Some(780.0),
    };
    let fixed_init = initial_window_size(&fixed_cfg);
    let fixed_target = clamp_measured_window_size(
        LayoutDirection::Vertical,
        &fixed_cfg,
        &pos,
        Some((2560.0, 1440.0)),
        30.0,
        68.0,
        370.0,
        800.0,
    );
    assert_eq!(fixed_init, fixed_target);

    let dyn_cfg = SizingConfig {
        mode: SizingMode::Dynamic,
        width: 380.0,
        height: 240.0,
        card_width: None,
        max_width: Some(460.0),
        max_height: Some(680.0),
    };
    let dyn_target = clamp_measured_window_size(
        LayoutDirection::Vertical,
        &dyn_cfg,
        &pos,
        Some((2560.0, 1440.0)),
        30.0,
        68.0,
        350.0,
        345.4,
    );
    assert_eq!(dyn_target.width, 380.0);
    assert_eq!(dyn_target.height, 414.0);

    let horiz_cfg = SizingConfig {
        mode: SizingMode::Dynamic,
        width: 390.0,
        height: 240.0,
        card_width: Some(320.0),
        max_width: Some(1400.0),
        max_height: Some(780.0),
    };
    let horiz_target = clamp_measured_window_size(
        LayoutDirection::Horizontal,
        &horiz_cfg,
        &pos,
        Some((2560.0, 1440.0)),
        30.0,
        68.0,
        1600.0,
        351.2,
    );
    assert_eq!(horiz_target.width, 1400.0);
    assert_eq!(horiz_target.height, 420.0);

    let unbounded_dyn = SizingConfig {
        mode: SizingMode::Dynamic,
        width: 390.0,
        height: 240.0,
        card_width: Some(340.0),
        max_width: None,
        max_height: None,
    };
    let clamped_horiz = clamp_measured_window_size(
        LayoutDirection::Horizontal,
        &unbounded_dyn,
        &pos,
        Some((1920.0, 1080.0)),
        30.0,
        68.0,
        3500.0,
        300.0,
    );
    assert!((clamped_horiz.width - (1920.0 - 12.0)).abs() < 1e-4);
    assert!((clamped_horiz.height - 368.0).abs() < 1e-4);

    let clamped_vert = clamp_measured_window_size(
        LayoutDirection::Vertical,
        &unbounded_dyn,
        &pos,
        Some((1920.0, 1080.0)),
        30.0,
        68.0,
        360.0,
        2400.0,
    );
    assert!((clamped_vert.height - (1080.0 - 12.0)).abs() < 1e-4);

    let oversized_init = clamped_initial_window_size(
        &SizingConfig {
            width: 3000.0,
            height: 2000.0,
            ..unbounded_dyn
        },
        &pos,
        Some((1920.0, 1080.0)),
    );
    assert!((oversized_init.width - (1920.0 - 12.0)).abs() < 1e-4);
    assert!((oversized_init.height - (1080.0 - 12.0)).abs() < 1e-4);

    let small_dyn_max =
        r#"{"window":{"sizing":{"mode":"dynamic","height":260,"max_height":200}},"providers":[]}"#;
    assert!(parse_and_validate_config(small_dyn_max, Path::new("aiud.json")).is_ok());

    assert!(aiud::config::validate_config(&AppConfig::default()).is_ok());
}

#[test]
fn secrets_json_enforces_0600_rejects_symlinks_and_resolves_kv() {
    let dir_guard = TempDirGuard::new("aiud-test-secrets");
    let path = dir_guard.path().join("secrets.json");

    fs::write(
        &path,
        r#"{"oc_main": "tok_example_123", "empty_val": "  "}"#,
    )
    .expect("write secrets");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod 0644");

    let err_perm = load_secret_value("oc_main", Some(&path)).unwrap_err();
    assert!(matches!(err_perm, SecretsError::InsecurePermissions { .. }));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    assert_eq!(
        load_secret_value("oc_main", Some(&path)).expect("load 0600 secret"),
        "tok_example_123"
    );
    assert!(matches!(
        load_secret_value("missing_key", Some(&path)).unwrap_err(),
        SecretsError::MissingKey { .. }
    ));
    assert!(matches!(
        load_secret_value("empty_val", Some(&path)).unwrap_err(),
        SecretsError::MissingKey { .. }
    ));

    let link_path = dir_guard.path().join("secrets-link.json");
    std::os::unix::fs::symlink(&path, &link_path).expect("create symlink");
    assert!(matches!(
        load_secret_value("oc_main", Some(&link_path)).unwrap_err(),
        SecretsError::Io { .. }
    ));

    let def_cfg = default_config_path().expect("default config path");
    let def_colors = default_colors_path().expect("default colors path");
    let def_secrets = default_secrets_path().expect("default secrets path");
    assert_eq!(def_cfg.parent(), def_colors.parent());
    assert_eq!(def_cfg.parent(), def_secrets.parent());
    assert_eq!(
        resolve_secrets_path(Some(Path::new("/tmp/custom-dir/aiud.json"))),
        Some(std::path::PathBuf::from("/tmp/custom-dir/secrets.json"))
    );
}

#[test]
fn dynamic_theme_config_requires_complete_palette_and_resolves_sibling_file() {
    let raw_cfg = r#"{
        "window": { "theme": "dynamic", "transparent": true, "opacity": 0.8, "hide_close_button": true },
        "providers": []
    }"#;
    let cfg = parse_and_validate_config(raw_cfg, Path::new("aiud.json")).expect("dynamic theme");
    assert_eq!(cfg.window.theme, ThemePreference::Dynamic);
    assert!(cfg.window.hide_close_button);

    assert_eq!(
        resolve_colors_path(Some(Path::new("/tmp/custom-dir/aiud.json"))),
        Some(std::path::PathBuf::from("/tmp/custom-dir/colors.json"))
    );

    let full_light_json = r##"{
        "mode": "light",
        "window_bg": "#f5f5f5",
        "surface_container": "#eeeeee",
        "surface_container_high": "#e2e2e2",
        "outline_variant": "#707880aa",
        "on_surface": "#111213",
        "on_surface_variant": "#45474a",
        "primary": "#3366aa",
        "primary_container": "#d6e4f5",
        "on_primary_container": "#0e223d",
        "track_bg": "#d8dce2",
        "warning": "#b57c14",
        "danger": "#c62828",
        "error_container": "#f9d6d5cc",
        "on_error_container": "#4a0f0f",
        "skeleton": "#d8dce2",
        "button_hover": "#1112131a"
    }"##;
    let theme = aiud::ui::theme::DashboardTheme::from_dynamic_json(full_light_json, true, 0.8)
        .expect("valid complete dynamic colors json");
    assert_eq!(theme.mode, ThemeMode::Light);
    assert!((theme.window_bg.a - 0.8).abs() < 1e-4);
    assert!(theme.surface_container.a < theme.window_bg.a);
    assert!(theme.surface_container_high.a < theme.surface_container.a);
    assert!((theme.outline_variant.a - (170.0 / 255.0)).abs() < 0.01);
    assert!((theme.button_hover.a - (26.0 / 255.0)).abs() < 0.01);

    let opaque_theme =
        aiud::ui::theme::DashboardTheme::from_dynamic_json(full_light_json, false, 0.8)
            .expect("opaque dynamic theme");
    assert!((opaque_theme.window_bg.a - 1.0).abs() < 1e-4);
    assert!((opaque_theme.surface_container.a - 1.0).abs() < 1e-4);
    assert!((opaque_theme.surface_container_high.a - 1.0).abs() < 1e-4);

    let missing_warning = r##"{
        "mode": "dark",
        "window_bg": "#111111",
        "surface_container": "#222222",
        "surface_container_high": "#333333",
        "outline_variant": "#444444",
        "on_surface": "#eeeeee",
        "on_surface_variant": "#cccccc",
        "primary": "#5588ff",
        "primary_container": "#112244",
        "on_primary_container": "#ddeeff",
        "track_bg": "#303030",
        "danger": "#ff4444",
        "error_container": "#441111",
        "on_error_container": "#ffdddd",
        "skeleton": "#303030",
        "button_hover": "#eeeeee1a"
    }"##;
    assert!(
        aiud::ui::theme::DashboardTheme::from_dynamic_json(missing_warning, true, 0.8).is_err()
    );

    let invalid_hex = full_light_json.replace("#b57c14", "not-a-hex");
    assert!(DashboardTheme::from_dynamic_json(&invalid_hex, true, 0.8).is_err());
}

#[test]
fn read_only_loaders_never_create_or_modify_files() {
    let dir = TempDirGuard::new("aiud-readonly");
    let cfg_path = dir.path().join("aiud.json");
    let secrets_path = dir.path().join("secrets.json");
    let colors_path = dir.path().join("colors.json");
    let vibe_dir = dir.path().join("vibe_home");
    fs::create_dir_all(&vibe_dir).expect("create vibe_home");

    fs::write(
        &cfg_path,
        r#"{
            "providers": [
                { "type": "mistral-vibe" }
            ]
        }"#,
    )
    .expect("write config");
    fs::write(&secrets_path, r#"{"primary":"sk-test-readonly"}"#).expect("write secrets");
    fs::set_permissions(&secrets_path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    fs::write(
        &colors_path,
        r##"{
            "mode": "dark",
            "window_bg": "#101216",
            "surface_container": "#181c22",
            "surface_container_high": "#232830",
            "outline_variant": "#323846",
            "on_surface": "#eef1f6",
            "on_surface_variant": "#a8b0bd",
            "primary": "#7aa2f7",
            "primary_container": "#1b263b",
            "on_primary_container": "#dce7ff",
            "track_bg": "#282c34",
            "warning": "#e0af68",
            "danger": "#f7768e",
            "error_container": "#3b1d24",
            "on_error_container": "#ffd6dd",
            "skeleton": "#282c34",
            "button_hover": "#eef1f61a"
        }"##,
    )
    .expect("write colors");
    fs::write(
        vibe_dir.join("auth_mechanism.json"),
        r#"{"mechanism":"api_key"}"#,
    )
    .expect("write auth mechanism");
    fs::write(vibe_dir.join(".env"), "MISTRAL_API_KEY=readonly-test-key\n")
        .expect("write vibe .env");
    fs::set_permissions(vibe_dir.join(".env"), fs::Permissions::from_mode(0o600))
        .expect("chmod vibe .env");

    struct PermsRestoreGuard(Vec<PathBuf>);
    impl Drop for PermsRestoreGuard {
        fn drop(&mut self) {
            for p in self.0.iter().rev() {
                let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
            }
        }
    }

    fs::set_permissions(&vibe_dir, fs::Permissions::from_mode(0o500)).expect("chmod vibe_home ro");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).expect("chmod root ro");
    let _restore = PermsRestoreGuard(vec![dir.path().to_path_buf(), vibe_dir.clone()]);

    let cfg = load_config(Some(&cfg_path)).expect("load config from read-only dir");
    assert_eq!(cfg.providers.len(), 1);
    let secret = load_secret_value("primary", Some(&secrets_path)).expect("load secret");
    assert_eq!(secret, "sk-test-readonly");
    let vibe_secret = read_mistral_dotenv_key(&vibe_dir.join(".env")).expect("read vibe dotenv");
    assert_eq!(vibe_secret.as_deref(), Some("readonly-test-key"));
    let theme =
        DashboardTheme::from_config(ThemePreference::Dynamic, Some(&colors_path), true, 0.9)
            .expect("load dynamic theme");
    assert_eq!(theme.mode, ThemeMode::Dark);

    let vibe_entries: Vec<_> = fs::read_dir(&vibe_dir)
        .expect("read vibe_home")
        .map(|e| e.expect("entry").file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(vibe_entries.len(), 2);
    assert!(vibe_entries.iter().any(|n| n == "auth_mechanism.json"));
    assert!(vibe_entries.iter().any(|n| n == ".env"));
}

#[test]
fn single_instance_mutex_prevents_duplicate_and_toggles_cleanly() {
    let dir = TempDirGuard::new("aiud-scope-test");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("chmod 0700");
    let uid = std::os::unix::fs::MetadataExt::uid(&fs::metadata(dir.path()).expect("dir meta"));
    let cfg_a = dir.path().join("a.json");
    let cfg_b = dir.path().join("b.json");
    fs::write(&cfg_a, "{}").expect("write a");
    fs::write(&cfg_b, "{}").expect("write b");

    assert_ne!(
        InstanceScope::from_parts_in_dir(dir.path(), uid, "wayland-1", Some(&cfg_a), false)
            .expect("scope a"),
        InstanceScope::from_parts_in_dir(dir.path(), uid, "wayland-1", Some(&cfg_b), false)
            .expect("scope b")
    );
    assert_ne!(
        InstanceScope::from_parts_in_dir(dir.path(), uid, "wayland-1", Some(&cfg_a), false)
            .expect("scope a real"),
        InstanceScope::from_parts_in_dir(dir.path(), uid, "wayland-1", Some(&cfg_a), true)
            .expect("scope a mock")
    );

    let scope = InstanceScope::for_test_in(dir.path(), "mutex-toggle-flow").expect("test scope");
    let primary = match acquire_or_toggle(&scope).expect("first acquire") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected first acquire to win primary mutex"),
    };
    assert!(scope.socket_path().exists());
    let (signal, handle) = primary.spawn_toggle_listener().expect("spawn listener");
    assert!(!signal.is_triggered());

    match acquire_or_toggle(&scope).expect("second acquire should toggle existing") {
        InstanceAcquire::ToggledExisting => {}
        InstanceAcquire::Primary(_) => {
            panic!("expected second acquire to toggle, not open duplicate")
        }
    }

    assert!(signal.is_triggered());
    handle.join().expect("ipc thread join");
    assert!(!scope.socket_path().exists());

    let waker = std::task::Waker::noop();
    let mut task_cx = std::task::Context::from_waker(waker);
    let mut fut = std::pin::pin!(signal.notified());
    assert!(matches!(
        std::future::Future::poll(fut.as_mut(), &mut task_cx),
        std::task::Poll::Ready(())
    ));

    let stale_listener =
        std::os::unix::net::UnixListener::bind(scope.socket_path()).expect("create stale sock");
    drop(stale_listener);
    assert!(scope.socket_path().exists());

    let third = match acquire_or_toggle(&scope).expect("third acquire after stale sock") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected third acquire to reopen as primary"),
    };
    drop(third);
    assert!(!scope.socket_path().exists());
}

#[test]
fn instance_toggle_rejects_invalid_cmd_and_insecure_dir() {
    let dir = TempDirGuard::new("aiud-auth-test");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("chmod 0700");
    let scope = InstanceScope::for_test_in(dir.path(), "auth-reject-flow").expect("test scope");
    let primary = match acquire_or_toggle(&scope).expect("first acquire") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected primary"),
    };
    let sock_mode = fs::metadata(scope.socket_path())
        .expect("sock meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(sock_mode & 0o077, 0);
    let (signal, handle) = primary.spawn_toggle_listener().expect("spawn listener");

    let mut bad_stream = UnixStream::connect(scope.socket_path()).expect("connect raw");
    bad_stream.write_all(b"INVALID\n").expect("send bogus cmd");
    drop(bad_stream);

    std::thread::sleep(std::time::Duration::from_millis(25));
    assert!(!signal.is_triggered());

    match acquire_or_toggle(&scope).expect("real client toggle") {
        InstanceAcquire::ToggledExisting => {}
        InstanceAcquire::Primary(_) => panic!("expected legitimate toggle after rejected probe"),
    }
    assert!(signal.is_triggered());
    handle.join().expect("ipc thread join");

    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).expect("chmod 0755");
    assert!(InstanceScope::for_test_in(dir.path(), "insecure-dir").is_err());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("restore 0700");
}

#[test]
fn regression_fixes_for_validation_dotenv_and_parsers() {
    let dir = TempDirGuard::new("aiud-regressions");
    assert!(read_colors_stamp(dir.path()).is_none());

    let nul_cmd = r#"{"providers":[{"type":"custom","command":"/bin/true\u0000x"}]}"#;
    assert!(parse_and_validate_config(nul_cmd, Path::new("aiud.json")).is_err());
    let nul_arg = r#"{"providers":[{"type":"custom","command":"/bin/true","args":["a\u0000b"]}]}"#;
    assert!(parse_and_validate_config(nul_arg, Path::new("aiud.json")).is_err());

    let long_unit = format!(
        r#"{{"items":[{{"title":"X","kind":"credit","value":1,"unit":"{}"}}]}}"#,
        "u".repeat(64)
    );
    assert!(parse_and_validate_custom_json(&long_unit).is_err());

    let env_path = dir.path().join(".env");
    fs::write(
        &env_path,
        "MISTRAL_API_KEY=old_key\nexport MISTRAL_API_KEY=new_key\n",
    )
    .expect("write dotenv");
    fs::set_permissions(&env_path, fs::Permissions::from_mode(0o644)).expect("chmod 0644");
    assert!(matches!(
        read_mistral_dotenv_key(&env_path),
        Err(ProviderError::Secrets(
            SecretsError::InsecurePermissions { .. }
        ))
    ));
    fs::set_permissions(&env_path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    assert_eq!(
        read_mistral_dotenv_key(&env_path)
            .expect("read valid dotenv")
            .as_deref(),
        Some("new_key")
    );

    assert!(parse_opencode_go_usage_json(r#"{"usage":{"rolling":{"percent":-1.0}}}"#).is_err());
    assert!(
        parse_mistral_billing_json(Some(
            r#"{"vibe_budget":{"usage_percentage":-5.0,"included":true}}"#
        ))
        .is_err()
    );

    let obj_err = parse_vercel_credits_json(r#"{"balance":{"nested":"huge"}}"#).unwrap_err();
    assert!(obj_err.to_string().contains("got object"));
    assert!(!obj_err.to_string().contains("nested"));

    let missing_used = r#"{
        "balance": "10",
        "token_pass": {
            "granted": "100",
            "remaining": "50",
            "window": { "limit": "20" }
        }
    }"#;
    let vp = parse_vercel_credits_json(missing_used).expect("window without used skipped");
    match vp.content {
        ProviderContent::Groups(groups) => {
            assert_eq!(groups[0].items.len(), 1);
            assert_eq!(groups[0].items[0].title, "Monthly");
        }
        _ => panic!("expected groups"),
    }

    let auth_path = dir.path().join("auth.json");
    fs::write(
        &auth_path,
        r#"{"opencode-go":{"type":"api","key":"   ","access":"fallback-token"}}"#,
    )
    .expect("write auth");
    assert_eq!(
        read_opencode_go_token(&auth_path).expect("fallback to access"),
        "fallback-token"
    );
}

#[test]
fn icon_cache_and_custom_loader_handle_pending_failed_and_invalid_files() {
    let mut cache = IconCache::default();
    for kind in [
        ProviderKind::Antigravity,
        ProviderKind::Opencode,
        ProviderKind::MistralVibe,
        ProviderKind::VercelAiGateway,
    ] {
        assert!(
            cache
                .get_for_provider(kind, ThemeMode::Dark, None, None)
                .is_some()
        );
        assert!(
            cache
                .get_for_provider(kind, ThemeMode::Light, None, None)
                .is_some()
        );
    }
    let dark_theme = DashboardTheme::from_mode(ThemeMode::Dark, true, 0.9);
    let light_theme = DashboardTheme::from_mode(ThemeMode::Light, true, 0.9);
    assert!(
        cache
            .get_for_provider(
                ProviderKind::MistralVibe,
                ThemeMode::Dark,
                Some(dark_theme.on_surface),
                None,
            )
            .is_some()
    );
    assert!(
        cache
            .get_for_provider(
                ProviderKind::MistralVibe,
                ThemeMode::Dark,
                Some(light_theme.on_surface),
                None,
            )
            .is_some()
    );

    assert!(cache.needs_custom_load("/tmp/pending.svg"));
    cache.mark_custom_pending("/tmp/pending.svg");
    assert!(!cache.needs_custom_load("/tmp/pending.svg"));

    assert!(cache.needs_custom_load("/tmp/failed.svg"));
    cache.mark_custom_pending("/tmp/failed.svg");
    cache.insert_custom("/tmp/failed.svg", None);
    assert!(!cache.needs_custom_load("/tmp/failed.svg"));

    cache.clear_failed_custom();
    assert!(!cache.needs_custom_load("/tmp/pending.svg"));
    assert!(cache.needs_custom_load("/tmp/failed.svg"));

    cache.insert_custom("/tmp/a.svg", None);
    cache.insert_custom("/tmp/b.svg", None);
    cache.clear_failed_custom_for("/tmp/a.svg");
    assert!(cache.needs_custom_load("/tmp/a.svg"));
    assert!(!cache.needs_custom_load("/tmp/b.svg"));

    let dir = TempDirGuard::new("aiud-test-icons");
    let valid_svg = dir.path().join("valid.svg");
    fs::write(
        &valid_svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="black"/></svg>"#,
    )
    .expect("write valid svg");
    assert!(load_custom_icon(&valid_svg).is_some());

    let zero_svg = dir.path().join("zero.svg");
    fs::write(
        &zero_svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"></svg>"#,
    )
    .expect("write zero svg");
    assert!(load_custom_icon(&zero_svg).is_none());

    let corrupt_png = dir.path().join("corrupt.png");
    fs::write(&corrupt_png, b"not-a-real-png").expect("write corrupt png");
    assert!(load_custom_icon(&corrupt_png).is_none());
    assert!(load_custom_icon(&dir.path().join("missing.svg")).is_none());
}

#[test]
fn smooth_scroll_and_theme_edge_cases() {
    assert_eq!(
        compute_scroll_step(0.0, -10.0, 200.0, 0.0, false, LayoutDirection::Horizontal),
        (-10.0, 0.0)
    );
    assert_eq!(
        compute_scroll_step(0.0, -10.0, 200.0, 200.0, true, LayoutDirection::Horizontal),
        (-10.0, 0.0)
    );
    assert_eq!(
        compute_scroll_step(0.0, -10.0, 200.0, 200.0, false, LayoutDirection::Horizontal),
        (0.0, -10.0)
    );
    assert_eq!(
        compute_scroll_step(f32::NAN, 12.0, 0.0, 200.0, false, LayoutDirection::Vertical),
        (0.0, 12.0)
    );

    assert!(DashboardTheme::from_config(ThemePreference::Dynamic, None, true, 0.8).is_err());

    let translucent_dynamic_json = r##"{
        "mode": "dark",
        "window_bg": "#10121680",
        "surface_container": "#181c2280",
        "surface_container_high": "#23283080",
        "outline_variant": "#323846",
        "on_surface": "#eef1f6",
        "on_surface_variant": "#a8b0bd",
        "primary": "#7aa2f7",
        "primary_container": "#1b263b",
        "on_primary_container": "#dce7ff",
        "track_bg": "#282c34",
        "warning": "#e0af68",
        "danger": "#f7768e",
        "error_container": "#3b1d24",
        "on_error_container": "#ffd6dd",
        "skeleton": "#282c34",
        "button_hover": "#eef1f61a"
    }"##;
    let opaque = DashboardTheme::from_dynamic_json(translucent_dynamic_json, false, 0.4)
        .expect("opaque theme");
    assert!((opaque.window_bg.a - 1.0).abs() < 1e-4);
    assert!((opaque.surface_container.a - 1.0).abs() < 1e-4);
    assert!((opaque.surface_container_high.a - 1.0).abs() < 1e-4);

    let transparent = DashboardTheme::from_dynamic_json(translucent_dynamic_json, true, 0.8)
        .expect("transparent theme");
    assert!((transparent.window_bg.a - 0.8).abs() < 1e-4);

    let nan_opacity = DashboardTheme::from_mode(ThemeMode::Dark, true, f32::NAN);
    assert!((nan_opacity.window_bg.a - 1.0).abs() < 1e-4);
}

#[test]
fn sizing_handles_nan_floating_and_tiny_display_bounds() {
    let mut cfg = SizingConfig {
        mode: SizingMode::Dynamic,
        width: 390.0,
        height: 260.0,
        card_width: Some(340.0),
        max_width: None,
        max_height: None,
    };
    let floating = PositionConfig {
        mode: PositionMode::Floating,
        ..PositionConfig::default()
    };

    let init = clamped_initial_window_size(&cfg, &floating, None);
    assert!((init.width - 390.0).abs() < 1e-3);
    assert!((init.height - 260.0).abs() < 1e-3);

    let nan_measured = clamp_measured_window_size(
        LayoutDirection::Vertical,
        &cfg,
        &floating,
        Some((180.0, 100.0)),
        f32::NAN,
        f32::NAN,
        -10.0,
        f32::INFINITY,
    );
    assert!(nan_measured.width.is_finite() && nan_measured.width >= 220.0);
    assert!(nan_measured.height.is_finite() && nan_measured.height >= 120.0);

    cfg.mode = SizingMode::Fixed;
    cfg.width = 2000.0;
    cfg.height = 1500.0;
    let clamped_fixed = clamped_initial_window_size(&cfg, &floating, Some((1024.0, 768.0)));
    assert!(clamped_fixed.width <= 1024.0);
    assert!(clamped_fixed.height <= 768.0);
}

#[test]
fn mistral_parser_drops_invalid_resets_at_and_handles_missing_amounts() {
    let raw = r#"{
        "vibe_budget": {
            "usage_percentage": 42.5,
            "included": true,
            "initial_budget": 100.0,
            "currency": "USD",
            "reset_at": "not-a-timestamp",
            "windows": [
                { "name": "month", "usage_percentage": 42.5, "resets_at": "bad-ts" }
            ]
        },
        "merged": true
    }"#;
    let data = parse_mistral_billing_json(Some(raw)).expect("lenient mistral timestamp fallback");
    match data.content {
        ProviderContent::Flat(items) => {
            assert_eq!(items.len(), 1);
            assert!(items[0].resets_at.is_none());
        }
        _ => panic!("expected flattened vibe items"),
    }
}

#[test]
fn config_size_cap_and_provider_slot_guards_work() {
    let dir = TempDirGuard::new("aiud-slot-cfg-test");
    let big_cfg = dir.path().join("huge.json");
    let big_payload = format!("{{\"providers\":[],\"pad\":\"{}\"}}", "a".repeat(1_050_000));
    fs::write(&big_cfg, big_payload).expect("write oversized config");
    assert!(load_config(Some(&big_cfg)).is_err());

    let slot =
        ProviderSlot::from_config_with_secrets(AppConfig::default().providers[0].clone(), None);
    let g1 = slot.next_generation();
    assert!(slot.is_current_generation(g1));
    let g2 = slot.next_generation();
    assert!(!slot.is_current_generation(g1));
    assert!(slot.is_current_generation(g2));

    let guard = slot.try_acquire_in_flight().expect("first acquire");
    assert!(slot.try_acquire_in_flight().is_none());
    drop(guard);
    assert!(slot.try_acquire_in_flight().is_some());
}

#[test]
fn opencode_token_reader_fetch_mapping_and_mock_states_work() {
    let dir = TempDirGuard::new("aiud-opencode-auth-test");
    let auth_path = dir.path().join("auth.json");

    fs::write(
        &auth_path,
        r#"{"opencode-go":{"type":"api","key":"sk-test-token"}}"#,
    )
    .expect("write api auth");
    assert_eq!(
        read_opencode_go_token(&auth_path).expect("read api token"),
        "sk-test-token"
    );

    fs::write(
        &auth_path,
        r#"{"opencode-go":{"type":"oauth","access":"oa-test-token","key":"fallback"}}"#,
    )
    .expect("write oauth auth");
    assert_eq!(
        read_opencode_go_token(&auth_path).expect("read oauth token"),
        "oa-test-token"
    );

    fs::write(&auth_path, r#"{"other":{}}"#).expect("write missing entry");
    assert!(matches!(
        read_opencode_go_token(&auth_path),
        Err(ProviderError::MissingSecret(_))
    ));

    let ok_data = ProviderData {
        content: ProviderContent::Flat(Vec::new()),
    };
    assert!(matches!(
        map_fetch_result("test", Ok(ok_data)),
        FetchStatus::Ready(_)
    ));
    assert!(matches!(
        map_fetch_result("test", Err(ProviderError::MissingSecret("x".into()))),
        FetchStatus::Error { .. }
    ));

    let states = mock_all_states("2026-12-30T10:00:00Z".parse().unwrap());
    assert_eq!(states.len(), 7);
    assert!(matches!(states[5].status, FetchStatus::Error { .. }));
    assert!(matches!(states[6].status, FetchStatus::Loading));
}
