pub mod credit_row;
pub mod provider_card;
pub mod smooth_scroll;
pub mod subcard;
pub mod top_bar;
pub mod usage_bar;

pub use credit_row::*;
pub use provider_card::*;
pub use smooth_scroll::*;
pub use subcard::*;
pub use top_bar::*;
pub use usage_bar::*;

use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px};

use crate::ui::theme::DashboardTheme;

pub fn render_meta_row(
    description: Option<&str>,
    reset_text: Option<String>,
    theme: &DashboardTheme,
) -> impl IntoElement {
    let mut meta = div()
        .w_full()
        .flex()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(8.));

    if let Some(desc) = description {
        meta = meta.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.))
                .text_color(theme.on_surface_variant)
                .child(SharedString::from(desc.to_string())),
        );
    } else {
        meta = meta.child(div().flex_1().min_w(px(0.)));
    }

    if let Some(reset) = reset_text {
        meta = meta.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(theme.on_surface_variant)
                .child(SharedString::from(reset)),
        );
    }

    meta
}
