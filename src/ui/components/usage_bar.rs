use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px};
use jiff::Timestamp;

use crate::config::BarDirection;
use crate::domain::{BarMetric, UsageItem, format_bar_summary, format_reset_countdown};
use crate::ui::components::render_meta_row;
use crate::ui::theme::DashboardTheme;

pub fn render_usage_bar(
    item: &UsageItem,
    bar: &BarMetric,
    now: Timestamp,
    direction: BarDirection,
    reveal: f32,
    theme: &DashboardTheme,
) -> impl IntoElement {
    let title = item.title.as_str();
    let description = item.description.as_deref();
    let resets_at = item.resets_at;
    let summary = format_bar_summary(bar, direction);
    let target_fill = bar.fill_fraction(direction);
    let fill_pct = (target_fill * reveal.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let fill_color = theme.bar_fill_color(bar.used_percent);
    let is_critical_left = direction == BarDirection::Left && (bar.used_percent + 1e-6) >= 90.0;
    let summary_color = if is_critical_left {
        theme.danger
    } else {
        theme.on_surface_variant
    };
    let track_bg = if is_critical_left && target_fill <= 0.001 {
        theme.error_container
    } else {
        theme.track_bg
    };
    let reset_text = resets_at.map(|ts| format_reset_countdown(ts, now));

    let mut container = div().w_full().flex().flex_col().gap(px(5.)).child(
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.on_surface)
                    .child(SharedString::from(title.to_string())),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(summary_color)
                    .child(SharedString::from(summary)),
            ),
    );

    container = container.child(
        div()
            .w_full()
            .h(px(7.))
            .rounded(px(999.))
            .bg(track_bg)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(fill_pct))
                    .rounded(px(999.))
                    .bg(fill_color),
            ),
    );

    if description.is_some() || reset_text.is_some() {
        container = container.child(render_meta_row(description, reset_text, theme));
    }

    container
}
