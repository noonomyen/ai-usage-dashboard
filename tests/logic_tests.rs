use std::fs;
use std::io::Write;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::Timestamp;

use aiud::app::{
    InstanceAcquire, InstanceScope, ProviderSlot, acquire_or_toggle, clamp_measured_window_size,
    clamped_initial_window_size, initial_window_size,
};
use aiud::config::{
    AppConfig, BarDirection, LayoutDirection, PositionConfig, PositionMode, ProviderKind,
    SecretsError, SizingConfig, SizingMode, ThemeMode, ThemePreference, default_colors_path,
    default_config_path, default_secrets_path, load_config, load_secret_value,
    parse_and_validate_config, resolve_colors_path, resolve_secrets_path,
};
use aiud::domain::{
    BarMetric, MetricValue, ProviderContent, format_bar_summary, format_credit_value,
    format_reset_countdown,
};
use aiud::providers::antigravity::parse_agy_usage_json;
use aiud::providers::custom::parse_and_validate_custom_json;
use aiud::providers::mistral_vibe::parse_mistral_billing_json;
use aiud::providers::opencode::parse_opencode_go_usage_json;
use aiud::providers::vercel_ai_gateway::parse_vercel_credits_json;
use aiud::ui::assets::{IconCache, load_custom_icon};
use aiud::ui::components::compute_scroll_step;
use aiud::ui::theme::DashboardTheme;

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
    assert_eq!(format_credit_value(1e30, "token"), "1.00e21B token");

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
    assert_eq!(
        format_bar_summary(&overage, BarDirection::Used),
        "120% used (120 / 100 USD)"
    );
    assert_eq!(
        format_bar_summary(&overage, BarDirection::Left),
        "0% left (-20 / 100 USD)"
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

fn collect_repo_text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("read directory");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_repo_text_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| matches!(ext, "rs" | "toml" | "md" | "json" | "svg" | "txt"))
        {
            out.push(path);
        }
    }
}

fn find_repo_char_violations(mut is_violation: impl FnMut(char) -> bool) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Cargo.toml")];
    for extra in ["README.md", "LICENSE"] {
        let path = root.join(extra);
        if path.is_file() {
            files.push(path);
        }
    }
    for sub in ["src", "tests", "assets", "docs"] {
        let sub_dir = root.join(sub);
        if sub_dir.is_dir() {
            collect_repo_text_files(&sub_dir, &mut files);
        }
    }
    files.sort();
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("read UTF-8 source file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        for (line_idx, line) in text.lines().enumerate() {
            for (col_idx, ch) in line.chars().enumerate() {
                if is_violation(ch) {
                    violations.push(format!(
                        "{}:{}:{}: U+{:04X}",
                        rel.display(),
                        line_idx + 1,
                        col_idx + 1,
                        ch as u32
                    ));
                }
            }
        }
    }
    violations
}

#[test]
fn codebase_has_no_emdash_or_endash() {
    let violations = find_repo_char_violations(|ch| matches!(ch, '\u{2014}' | '\u{2013}'));
    assert!(
        violations.is_empty(),
        "Disallowed emdash/endash characters found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn codebase_is_pure_ascii_english_only() {
    let violations = find_repo_char_violations(|ch| {
        !ch.is_ascii() || (ch.is_ascii_control() && !matches!(ch, '\n' | '\r' | '\t'))
    });
    assert!(
        violations.is_empty(),
        "Non-ASCII / disallowed control characters found:\n{}",
        violations.join("\n")
    );
}

#[derive(Debug, PartialEq, Eq)]
enum RustCommentKind {
    Line(String),
    Block,
}

#[derive(Debug, PartialEq, Eq)]
struct FoundComment {
    line: usize,
    col: usize,
    kind: RustCommentKind,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn extract_rust_comments(src: &str) -> Vec<FoundComment> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut line_start = 0usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            line_start = i;
            continue;
        }

        if b == b'r' {
            let valid_raw_prefix = i == 0
                || !is_ident_byte(bytes[i - 1])
                || ((bytes[i - 1] == b'b' || bytes[i - 1] == b'c')
                    && (i < 2 || !is_ident_byte(bytes[i - 2])));
            if valid_raw_prefix {
                let mut hashes = 0usize;
                while i + 1 + hashes < len && bytes[i + 1 + hashes] == b'#' {
                    hashes += 1;
                }
                if i + 1 + hashes < len && bytes[i + 1 + hashes] == b'"' {
                    i += 1 + hashes + 1;
                    while i < len {
                        if bytes[i] == b'\n' {
                            line += 1;
                            i += 1;
                            line_start = i;
                            continue;
                        }
                        if bytes[i] == b'"'
                            && bytes
                                .get(i + 1..i + 1 + hashes)
                                .is_some_and(|s| s.iter().all(|c| *c == b'#'))
                        {
                            i += 1 + hashes;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
            }
        }

        if b == b'"' {
            i += 1;
            while i < len {
                match bytes[i] {
                    b'\\' => {
                        i += 1;
                        if i < len {
                            if bytes[i] == b'\n' {
                                line += 1;
                                line_start = i + 1;
                            }
                            i += 1;
                        }
                    }
                    b'"' => {
                        i += 1;
                        break;
                    }
                    b'\n' => {
                        line += 1;
                        i += 1;
                        line_start = i;
                    }
                    _ => i += 1,
                }
            }
            continue;
        }

        if b == b'\'' {
            if i + 1 < len && bytes[i + 1] == b'\\' {
                let mut j = i + 2;
                if j < len {
                    j += 1;
                }
                while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
                    j += 1;
                }
                if j < len && bytes[j] == b'\'' {
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < len
                && bytes[i + 1] != b'\''
                && bytes[i + 1] != b'\n'
                && let Some(ch) = src[i + 1..].chars().next()
            {
                let next_quote = i + 1 + ch.len_utf8();
                if next_quote < len && bytes[next_quote] == b'\'' {
                    i = next_quote + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let col = src[line_start..i].chars().count() + 1;
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            let raw_comment = src[start..i].trim_end_matches('\r').to_string();
            out.push(FoundComment {
                line,
                col,
                kind: RustCommentKind::Line(raw_comment),
            });
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let col = src[line_start..i].chars().count() + 1;
            let comment_line = line;
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    line_start = i;
                } else if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(FoundComment {
                line: comment_line,
                col,
                kind: RustCommentKind::Block,
            });
            continue;
        }

        i += 1;
    }

    out
}

enum CommentPolicyVerdict {
    Warning(String),
    Error(String),
}

fn evaluate_comment(rel: &str, found: &FoundComment) -> CommentPolicyVerdict {
    match &found.kind {
        RustCommentKind::Block => CommentPolicyVerdict::Error(format!(
            "{}:{}:{}: block comment is disallowed",
            rel, found.line, found.col
        )),
        RustCommentKind::Line(text) => {
            if !text.starts_with("///")
                && !text.starts_with("//!")
                && let Some(after_slashes) = text.strip_prefix("// ")
                && let Some(desc) = after_slashes
                    .strip_prefix("TODO: ")
                    .or_else(|| after_slashes.strip_prefix("FIX: "))
                && !desc.trim().is_empty()
            {
                CommentPolicyVerdict::Warning(format!(
                    "WARNING: {rel}:{}:{}: pending comment '{text}'",
                    found.line, found.col
                ))
            } else {
                CommentPolicyVerdict::Error(format!(
                    "{}:{}:{}: disallowed comment '{text}' (only '// TODO: <msg>' or '// FIX: <msg>' is permitted)",
                    rel, found.line, found.col
                ))
            }
        }
    }
}

fn audit_rust_source_comments(rel: &str, src: &str) -> (Vec<String>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    for comment in extract_rust_comments(src) {
        match evaluate_comment(rel, &comment) {
            CommentPolicyVerdict::Warning(w) => warnings.push(w),
            CommentPolicyVerdict::Error(e) => errors.push(e),
        }
    }
    (warnings, errors)
}

#[test]
fn codebase_has_no_unapproved_comments() {
    let (sample_warnings, sample_errors) = audit_rust_source_comments(
        "sample.rs",
        r###"
            let url = "https://example.com/path";
            let raw = r#"// not a comment"#;
            let raw2 = r##"/* also not a comment */"##;
            let ch = '"';
            // TODO: replace placeholder endpoint
            // FIX: tighten timeout check
            // logic comment
            // TODO:missing_space
            // TODO:
            // todo: lowercase tag
            /// doc comment
            /* block comment */
        "###,
    );
    assert_eq!(sample_warnings.len(), 2);
    assert_eq!(sample_errors.len(), 6);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for sub in ["src", "tests"] {
        let sub_dir = root.join(sub);
        if sub_dir.is_dir() {
            collect_repo_text_files(&sub_dir, &mut files);
        }
    }
    files.retain(|p| p.extension().and_then(|e| e.to_str()) == Some("rs"));
    files.sort();
    assert!(!files.is_empty());

    let mut all_errors = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("read Rust source file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel_str = rel.display().to_string();
        let (warnings, errors) = audit_rust_source_comments(&rel_str, &text);
        for w in warnings {
            eprintln!("{w}");
        }
        all_errors.extend(errors);
    }

    assert!(
        all_errors.is_empty(),
        "Disallowed comments found:\n{}",
        all_errors.join("\n")
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LexToken {
    line: usize,
    text: String,
}

fn tokenize_rust_code_excluding_literals_and_comments(source: &str) -> Vec<LexToken> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut block_depth = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }

        if block_depth > 0 {
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                block_depth += 1;
                i += 2;
            } else if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_depth = 1;
            i += 2;
            continue;
        }

        if let Some(raw_hashes) = match_raw_string_prefix(bytes, i) {
            let prefix_len = if bytes[i] == b'b' || bytes[i] == b'c' {
                2 + raw_hashes + 1
            } else {
                1 + raw_hashes + 1
            };
            i += prefix_len;
            while i < len {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'"' {
                    let mut closed = true;
                    for h in 0..raw_hashes {
                        if bytes.get(i + 1 + h) != Some(&b'#') {
                            closed = false;
                            break;
                        }
                    }
                    if closed {
                        i += 1 + raw_hashes;
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }

        if b == b'"' || ((b == b'b' || b == b'c') && bytes.get(i + 1) == Some(&b'"')) {
            i += if b == b'"' { 1 } else { 2 };
            while i < len {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(len);
                    continue;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        if b == b'\''
            && let Some(char_lit_end) = match_char_literal_end(bytes, i)
        {
            i = char_lit_end;
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if let Ok(ident) = std::str::from_utf8(&bytes[start..i]) {
                tokens.push(LexToken {
                    line,
                    text: ident.to_string(),
                });
            }
            continue;
        }

        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            tokens.push(LexToken {
                line,
                text: "::".to_string(),
            });
            i += 2;
            continue;
        }

        if matches!(b, b'.' | b'(' | b')' | b'{' | b'}' | b';')
            && let Ok(sym) = std::str::from_utf8(&bytes[i..=i])
        {
            tokens.push(LexToken {
                line,
                text: sym.to_string(),
            });
        }

        i += 1;
    }

    tokens
}

fn match_raw_string_prefix(bytes: &[u8], i: usize) -> Option<usize> {
    let start = if bytes.get(i) == Some(&b'r') {
        i + 1
    } else if matches!(bytes.get(i), Some(b'b' | b'c')) && bytes.get(i + 1) == Some(&b'r') {
        i + 2
    } else {
        return None;
    };
    let mut k = start;
    while bytes.get(k) == Some(&b'#') {
        k += 1;
    }
    if bytes.get(k) == Some(&b'"') {
        Some(k - start)
    } else {
        None
    }
}

fn match_char_literal_end(bytes: &[u8], i: usize) -> Option<usize> {
    let after = i + 1;
    let b1 = *bytes.get(after)?;
    if b1 == b'\\' {
        let mut cur = after + 1;
        while cur < bytes.len() && bytes[cur] != b'\n' {
            if bytes[cur] == b'\'' {
                return Some(cur + 1);
            }
            if bytes[cur] == b'\\' {
                cur += 2;
                continue;
            }
            cur += 1;
        }
        None
    } else if b1 != b'\'' && b1 != b'\n' && bytes.get(after + 1) == Some(&b'\'') {
        Some(after + 2)
    } else {
        None
    }
}

fn audit_src_for_write_apis(rel_path: &str, source: &str) -> Vec<String> {
    const FORBIDDEN_SINGLE_IDENTS: &[&str] = &[
        "OpenOptions",
        "OpenOptionsExt",
        "DirBuilder",
        "create_dir",
        "create_dir_all",
        "create_new",
        "remove_file",
        "remove_dir",
        "remove_dir_all",
        "hard_link",
        "soft_link",
        "symlink",
        "set_permissions",
        "set_len",
        "set_modified",
        "set_times",
        "sync_all",
        "sync_data",
        "chown",
        "fchown",
        "lchown",
        "set_password",
        "set_secret",
        "delete_password",
        "delete_credential",
    ];
    const FORBIDDEN_FS_IMPORTS: &[&str] = &[
        "write",
        "rename",
        "copy",
        "remove_file",
        "remove_dir",
        "remove_dir_all",
        "create_dir",
        "create_dir_all",
        "hard_link",
        "soft_link",
        "set_permissions",
    ];

    let tokens = tokenize_rust_code_excluding_literals_and_comments(source);
    let mut errors = Vec::new();

    for (idx, tok) in tokens.iter().enumerate() {
        if FORBIDDEN_SINGLE_IDENTS.contains(&tok.text.as_str()) {
            errors.push(format!(
                "{}:{}: forbidden filesystem/vault mutation symbol '{}'",
                rel_path, tok.line, tok.text
            ));
        }

        if tok.text == "Command"
            && tokens.get(idx + 1).map(|t| t.text.as_str()) == Some("::")
            && tokens.get(idx + 2).map(|t| t.text.as_str()) == Some("new")
            && !rel_path.starts_with("src/providers/")
        {
            errors.push(format!(
                "{}:{}: Command::new is only allowed in src/providers/",
                rel_path, tok.line
            ));
        }

        if matches!(
            (
                tok.text.as_str(),
                tokens.get(idx + 1).map(|t| t.text.as_str()),
                tokens.get(idx + 2).map(|t| t.text.as_str()),
            ),
            ("fs", Some("::"), Some("write" | "copy" | "rename"))
                | (
                    "File",
                    Some("::"),
                    Some("create" | "create_new" | "options")
                )
                | ("UnixListener", Some("::"), Some("bind"))
                | ("UnixDatagram", Some("::"), Some("bind"))
        ) {
            let member = tokens
                .get(idx + 2)
                .map(|t| t.text.as_str())
                .unwrap_or("unknown");
            errors.push(format!(
                "{}:{}: forbidden write/bind call '{}::{}'",
                rel_path, tok.line, tok.text, member
            ));
        }

        if tok.text == "fs"
            && tokens.get(idx + 1).map(|t| t.text.as_str()) == Some("::")
            && tokens.get(idx + 2).map(|t| t.text.as_str()) == Some("{")
        {
            let mut j = idx + 3;
            while let Some(inner) = tokens.get(j) {
                if inner.text == "}" {
                    break;
                }
                if FORBIDDEN_FS_IMPORTS.contains(&inner.text.as_str()) {
                    errors.push(format!(
                        "{}:{}: forbidden std::fs import '{}'",
                        rel_path, inner.line, inner.text
                    ));
                }
                j += 1;
            }
        }
    }

    errors
}

#[test]
fn src_contains_no_file_or_vault_write_apis() {
    let sample_bad = audit_src_for_write_apis(
        "sample.rs",
        r#"
            use std::fs::{self, File, OpenOptions, write};
            fn bad() {
                let _ = fs::write("a", b"b");
                let _ = fs::rename("a", "b");
                let _ = File::create("x");
                let _ = OpenOptions::new();
                let _ = std::os::unix::net::UnixListener::bind("/tmp/x.sock");
                let _ = keyring::Entry::new("s", "u").unwrap().set_password("x");
            }
        "#,
    );
    assert!(sample_bad.len() >= 6);

    let sample_good = audit_src_for_write_apis(
        "good.rs",
        r#"
            use std::fs::{self, File};
            use std::os::unix::net::UnixListener;
            fn ok() {
                let _ = fs::read_to_string("a");
                let _ = fs::symlink_metadata("a");
                let _ = File::open("a");
                let _ = UnixListener::bind_addr(&addr);
                let _ = "fs::write File::create set_password";
            }
        "#,
    );
    assert!(
        sample_good.is_empty(),
        "Unexpected false positives: {sample_good:?}"
    );

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut src_files = Vec::new();
    collect_repo_text_files(&root.join("src"), &mut src_files);
    src_files.retain(|p| p.extension().and_then(|e| e.to_str()) == Some("rs"));
    src_files.sort();
    assert!(!src_files.is_empty());

    let mut violations = Vec::new();
    for path in src_files {
        let text = fs::read_to_string(&path).expect("read src file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        violations.extend(audit_src_for_write_apis(&rel.display().to_string(), &text));
    }
    assert!(
        violations.is_empty(),
        "Forbidden file/vault write APIs found in src/:\n{}",
        violations.join("\n")
    );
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
    let cfg_a = dir.path().join("a.json");
    let cfg_b = dir.path().join("b.json");
    fs::write(&cfg_a, "{}").expect("write a");
    fs::write(&cfg_b, "{}").expect("write b");

    assert_ne!(
        InstanceScope::from_runtime(Some(&cfg_a), false),
        InstanceScope::from_runtime(Some(&cfg_b), false)
    );
    assert_ne!(
        InstanceScope::from_runtime(Some(&cfg_a), false),
        InstanceScope::from_runtime(Some(&cfg_a), true)
    );

    let scope = InstanceScope::for_test("mutex-toggle-flow");
    let primary = match acquire_or_toggle(&scope).expect("first acquire") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected first acquire to win primary mutex"),
    };
    let (signal, handle) = primary.spawn_toggle_listener();
    assert!(!signal.is_triggered());

    match acquire_or_toggle(&scope).expect("second acquire should toggle existing") {
        InstanceAcquire::ToggledExisting => {}
        InstanceAcquire::Primary(_) => {
            panic!("expected second acquire to toggle, not open duplicate")
        }
    }

    assert!(signal.is_triggered());
    if let Some(join_handle) = handle {
        join_handle.join().expect("ipc thread join");
    }

    let waker = std::task::Waker::noop();
    let mut task_cx = std::task::Context::from_waker(waker);
    let mut fut = std::pin::pin!(signal.notified());
    assert!(matches!(
        std::future::Future::poll(fut.as_mut(), &mut task_cx),
        std::task::Poll::Ready(())
    ));

    let third = match acquire_or_toggle(&scope).expect("third acquire after toggle off") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected third acquire to reopen as primary"),
    };
    drop(third);
}

#[test]
fn instance_toggle_rejects_unauthorized_token() {
    let scope = InstanceScope::for_test("auth-reject-flow");
    let primary = match acquire_or_toggle(&scope).expect("first acquire") {
        InstanceAcquire::Primary(m) => m,
        InstanceAcquire::ToggledExisting => panic!("expected primary"),
    };
    let (signal, handle) = primary.spawn_toggle_listener();

    let addr = SocketAddr::from_abstract_name(scope.abstract_name().as_bytes()).expect("addr");
    let mut bad_stream = UnixStream::connect_addr(&addr).expect("connect raw");
    bad_stream
        .write_all(b"TOGGLE wrong_token\n")
        .expect("send bogus toggle");
    drop(bad_stream);

    std::thread::sleep(std::time::Duration::from_millis(25));
    assert!(!signal.is_triggered());

    match acquire_or_toggle(&scope).expect("real client toggle") {
        InstanceAcquire::ToggledExisting => {}
        InstanceAcquire::Primary(_) => panic!("expected legitimate toggle after rejected probe"),
    }
    assert!(signal.is_triggered());
    if let Some(join_handle) = handle {
        join_handle.join().expect("ipc thread join");
    }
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
