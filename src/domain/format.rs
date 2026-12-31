use jiff::Timestamp;

use crate::config::BarDirection;
use crate::domain::model::{BarKind, BarMetric};

pub fn format_reset_countdown(resets_at: Timestamp, now: Timestamp) -> String {
    let span = resets_at.duration_since(now);
    let diff_secs = span.as_secs();
    if diff_secs <= -300 {
        return "Reset pending".to_string();
    }
    if span.is_negative() || span.is_zero() {
        return "Resetting soon".to_string();
    }
    let total_mins = diff_secs / 60;
    if total_mins == 0 {
        return "Resets in <1m".to_string();
    }
    let days = total_mins / (24 * 60);
    let hours = (total_mins % (24 * 60)) / 60;
    let mins = total_mins % 60;

    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if mins > 0 {
        parts.push(format!("{mins}m"));
    }
    format!("Resets in {}", parts.join(" "))
}

fn format_percent_label(pct: f64) -> String {
    if !pct.is_finite() || pct == 0.0 {
        "0%".to_string()
    } else if pct > 0.0 && pct < 0.5 {
        "<1%".to_string()
    } else if (99.5..100.0).contains(&pct) {
        "99%".to_string()
    } else {
        format!("{pct:.0}%")
    }
}

pub fn format_bar_summary(bar: &BarMetric, direction: BarDirection) -> String {
    let pct = format_percent_label(bar.display_percent(direction));
    let suffix = match direction {
        BarDirection::Used => "used",
        BarDirection::Left => "left",
    };
    match &bar.kind {
        BarKind::Percent => format!("{pct} {suffix}"),
        BarKind::Budget { used, max, unit } => {
            let shown = match direction {
                BarDirection::Used => *used,
                BarDirection::Left => (*max - *used).max(0.0),
            };
            format!(
                "{pct} {suffix} ({} / {} {unit})",
                format_compact_number(shown),
                format_compact_number(*max),
            )
        }
    }
}

pub fn format_credit_value(amount: f64, unit: &str) -> String {
    let num = format_compact_number(amount);
    if unit == "%" {
        format!("{num}%")
    } else {
        format!("{num} {unit}")
    }
}

pub fn format_compact_number(v: f64) -> String {
    if !v.is_finite() || v.abs() < 0.0005 {
        return "0".to_string();
    }
    let abs = v.abs();
    if abs >= 1e12 {
        return format!("{v:.2e}");
    }
    if abs >= 1_000_000_000.0 {
        return format_scaled(v / 1_000_000_000.0, "B", None);
    }
    if abs >= 1_000_000.0 {
        return format_scaled(v / 1_000_000.0, "M", Some((v / 1_000_000_000.0, "B")));
    }
    if abs >= 10_000.0 {
        return format_scaled(v / 1_000.0, "k", Some((v / 1_000_000.0, "M")));
    }
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else if abs < 0.01 {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn format_scaled(scaled: f64, suffix: &str, next_unit: Option<(f64, &str)>) -> String {
    let rounded = (scaled * 100.0).round() / 100.0;
    if rounded.abs() >= 1000.0
        && let Some((next_scaled, next_suffix)) = next_unit
    {
        return format_scaled(next_scaled, next_suffix, None);
    }
    if (rounded - rounded.round()).abs() < 1e-6 {
        format!("{}{suffix}", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}{suffix}")
    }
}
