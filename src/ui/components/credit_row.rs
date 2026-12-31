use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px};
use jiff::Timestamp;

use crate::domain::{format_credit_value, format_reset_countdown};
use crate::ui::components::render_meta_row;
use crate::ui::theme::DashboardTheme;

pub fn render_credit_row(
    title: &str,
    description: Option<&str>,
    amount: f64,
    unit: &str,
    resets_at: Option<Timestamp>,
    now: Timestamp,
    theme: &DashboardTheme,
) -> impl IntoElement {
    let value_str = format_credit_value(amount, unit);
    let reset_text = resets_at.map(|ts| format_reset_countdown(ts, now));

    let mut row = div().w_full().flex().flex_col().gap(px(3.)).child(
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
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(8.))
                    .bg(theme.primary_container)
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.on_primary_container)
                    .child(SharedString::from(value_str)),
            ),
    );

    if description.is_some() || reset_text.is_some() {
        row = row.child(render_meta_row(description, reset_text, theme));
    }

    row
}
