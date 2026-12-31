use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px};
use jiff::Timestamp;

use crate::config::BarDirection;
use crate::domain::{MetricValue, UsageGroup, UsageItem};
use crate::ui::components::{render_credit_row, render_usage_bar};
use crate::ui::theme::DashboardTheme;

pub fn render_subcard(
    group: &UsageGroup,
    now: Timestamp,
    direction: BarDirection,
    reveal: f32,
    theme: &DashboardTheme,
) -> impl IntoElement {
    let mut card = div()
        .w_full()
        .p(px(10.))
        .rounded(px(12.))
        .bg(theme.surface_container_high)
        .border_1()
        .border_color(theme.outline_variant)
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.on_surface)
                .child(SharedString::from(group.title.clone())),
        );

    for item in &group.items {
        card = card.child(render_usage_item(item, now, direction, reveal, theme));
    }

    if let Some(desc) = &group.description {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .pt(px(2.))
                .text_size(px(11.))
                .text_color(theme.on_surface_variant)
                .child(SharedString::from(desc.clone())),
        );
    }

    card
}

pub fn render_usage_item(
    item: &UsageItem,
    now: Timestamp,
    direction: BarDirection,
    reveal: f32,
    theme: &DashboardTheme,
) -> gpui::AnyElement {
    match &item.metric {
        MetricValue::Bar(bar) => {
            render_usage_bar(item, bar, now, direction, reveal, theme).into_any_element()
        }
        MetricValue::Credit { amount, unit } => render_credit_row(
            &item.title,
            item.description.as_deref(),
            *amount,
            unit,
            item.resets_at,
            now,
            theme,
        )
        .into_any_element(),
    }
}
