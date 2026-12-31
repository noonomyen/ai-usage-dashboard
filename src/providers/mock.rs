use jiff::{SignedDuration, Timestamp};

use crate::config::ProviderKind;
use crate::domain::{
    FetchStatus, ProviderContent, ProviderData, ProviderState, RawBarMode, RawProviderOutput,
    RawUsageGroup, RawUsageItem, RawValueSemantics, validate_raw_output,
};

pub fn mock_all_states(now: Timestamp) -> Vec<ProviderState> {
    vec![
        ProviderState {
            index: 0,
            kind: ProviderKind::Antigravity,
            display_title: "Antigravity".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Ready(mock_antigravity_data(now)),
            refreshing: false,
        },
        ProviderState {
            index: 1,
            kind: ProviderKind::Opencode,
            display_title: "OpenCode Go - Personal".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Ready(mock_opencode_data(now)),
            refreshing: false,
        },
        ProviderState {
            index: 2,
            kind: ProviderKind::MistralVibe,
            display_title: "Mistral Vibe".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Ready(mock_mistral_data(now)),
            refreshing: false,
        },
        ProviderState {
            index: 3,
            kind: ProviderKind::VercelAiGateway,
            display_title: "Vercel AI Gateway".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Ready(mock_vercel_data()),
            refreshing: false,
        },
        ProviderState {
            index: 4,
            kind: ProviderKind::Custom,
            display_title: "Mixed Units".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Ready(mock_custom_mixed_data(now)),
            refreshing: false,
        },
        ProviderState {
            index: 5,
            kind: ProviderKind::Custom,
            display_title: "Failed Endpoint".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Error {
                hint: "Invalid provider output".to_string(),
            },
            refreshing: false,
        },
        ProviderState {
            index: 6,
            kind: ProviderKind::Custom,
            display_title: "Pending Endpoint".to_string(),
            custom_icon_path: None,
            status: FetchStatus::Loading,
            refreshing: false,
        },
    ]
}

fn validate_mock(raw: RawProviderOutput) -> ProviderData {
    validate_raw_output(raw).unwrap_or_else(|err| {
        tracing::error!(error = %err, "Invalid mock provider payload");
        ProviderData {
            content: ProviderContent::Flat(Vec::new()),
        }
    })
}

pub fn mock_antigravity_data(now: Timestamp) -> ProviderData {
    let reset_5h = add_dhm(now, 0, 4, 0).map(|t| t.to_string());
    let reset_7d = add_dhm(now, 3, 12, 0).map(|t| t.to_string());

    validate_mock(RawProviderOutput {
        groups: Some(vec![
            RawUsageGroup {
                title: "Group A".to_string(),
                description: None,
                items: vec![
                    RawUsageItem::Bar {
                        title: "5h Window".to_string(),
                        description: None,
                        mode: RawBarMode::Percent,
                        value: 25.0,
                        max: None,
                        unit: None,
                        semantics: RawValueSemantics::Left,
                        resets_at: reset_5h.clone(),
                    },
                    RawUsageItem::Bar {
                        title: "Weekly Quota".to_string(),
                        description: None,
                        mode: RawBarMode::Percent,
                        value: 50.0,
                        max: None,
                        unit: None,
                        semantics: RawValueSemantics::Left,
                        resets_at: reset_7d,
                    },
                ],
            },
            RawUsageGroup {
                title: "Group B".to_string(),
                description: None,
                items: vec![RawUsageItem::Bar {
                    title: "5h Window".to_string(),
                    description: None,
                    mode: RawBarMode::Percent,
                    value: 75.0,
                    max: None,
                    unit: None,
                    semantics: RawValueSemantics::Left,
                    resets_at: reset_5h,
                }],
            },
        ]),
        items: None,
    })
}

pub fn mock_opencode_data(now: Timestamp) -> ProviderData {
    let reset_5h = add_dhm(now, 0, 3, 0).map(|t| t.to_string());
    let reset_7d = add_dhm(now, 4, 6, 0).map(|t| t.to_string());
    let reset_30d = add_dhm(now, 15, 0, 0).map(|t| t.to_string());

    validate_mock(RawProviderOutput {
        groups: None,
        items: Some(vec![
            RawUsageItem::Bar {
                title: "5h Rolling".to_string(),
                description: None,
                mode: RawBarMode::Percent,
                value: 25.0,
                max: None,
                unit: None,
                semantics: RawValueSemantics::Used,
                resets_at: reset_5h,
            },
            RawUsageItem::Bar {
                title: "Weekly".to_string(),
                description: None,
                mode: RawBarMode::Percent,
                value: 50.0,
                max: None,
                unit: None,
                semantics: RawValueSemantics::Used,
                resets_at: reset_7d,
            },
            RawUsageItem::Bar {
                title: "Monthly".to_string(),
                description: None,
                mode: RawBarMode::Percent,
                value: 100.0,
                max: None,
                unit: None,
                semantics: RawValueSemantics::Used,
                resets_at: reset_30d,
            },
        ]),
    })
}

pub fn mock_mistral_data(now: Timestamp) -> ProviderData {
    let reset_month = add_dhm(now, 12, 0, 0).map(|t| t.to_string());

    validate_mock(RawProviderOutput {
        groups: Some(vec![
            RawUsageGroup {
                title: "Vibe".to_string(),
                description: None,
                items: vec![RawUsageItem::Bar {
                    title: "Month".to_string(),
                    description: None,
                    mode: RawBarMode::Budget,
                    value: 25.0,
                    max: Some(100.0),
                    unit: Some("USD".to_string()),
                    semantics: RawValueSemantics::Used,
                    resets_at: reset_month.clone(),
                }],
            },
            RawUsageGroup {
                title: "API".to_string(),
                description: None,
                items: vec![RawUsageItem::Bar {
                    title: "Month".to_string(),
                    description: None,
                    mode: RawBarMode::Budget,
                    value: 50.0,
                    max: Some(100.0),
                    unit: Some("USD".to_string()),
                    semantics: RawValueSemantics::Used,
                    resets_at: reset_month,
                }],
            },
        ]),
        items: None,
    })
}

pub fn mock_vercel_data() -> ProviderData {
    validate_mock(RawProviderOutput {
        groups: None,
        items: Some(vec![
            RawUsageItem::Credit {
                title: "Balance".to_string(),
                description: None,
                value: 75.0,
                unit: "USD".to_string(),
                resets_at: None,
            },
            RawUsageItem::Credit {
                title: "Total Used".to_string(),
                description: None,
                value: 25.0,
                unit: "USD".to_string(),
                resets_at: None,
            },
        ]),
    })
}

pub fn mock_custom_mixed_data(now: Timestamp) -> ProviderData {
    let reset_1d = add_dhm(now, 0, 18, 0).map(|t| t.to_string());

    validate_mock(RawProviderOutput {
        groups: None,
        items: Some(vec![
            RawUsageItem::Bar {
                title: "Token Budget".to_string(),
                description: Some("Mixed unit bar + credit example".to_string()),
                mode: RawBarMode::Budget,
                value: 750_000.0,
                max: Some(1_000_000.0),
                unit: Some("token".to_string()),
                semantics: RawValueSemantics::Used,
                resets_at: reset_1d,
            },
            RawUsageItem::Credit {
                title: "Bonus Credits".to_string(),
                description: None,
                value: 250.0,
                unit: "credit".to_string(),
                resets_at: None,
            },
        ]),
    })
}

fn add_dhm(base: Timestamp, days: i64, hours: i64, mins: i64) -> Option<Timestamp> {
    let secs = days * 86_400 + hours * 3_600 + mins * 60;
    base.checked_add(SignedDuration::from_secs(secs)).ok()
}
