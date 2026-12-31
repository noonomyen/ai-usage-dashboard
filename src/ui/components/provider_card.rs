use gpui::{
    ElementId, ImageSource, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Styled, StyledImage, div, img, px,
};
use jiff::Timestamp;

use crate::config::BarDirection;
use crate::domain::{FetchStatus, ProviderContent, ProviderState};
use crate::ui::components::{render_subcard, render_usage_item};
use crate::ui::theme::DashboardTheme;

pub struct CardRenderStyle<'a> {
    pub card_width: Option<f32>,
    pub now: Timestamp,
    pub direction: BarDirection,
    pub reveal: f32,
    pub theme: &'a DashboardTheme,
}

pub fn render_provider_card(
    provider: &ProviderState,
    icon: Option<ImageSource>,
    style: &CardRenderStyle<'_>,
    on_refresh: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let card_width = style.card_width;
    let now = style.now;
    let direction = style.direction;
    let reveal = style.reveal;
    let theme = style.theme;
    let mut header_left = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.));

    if let Some(src) = icon {
        header_left = header_left.child(
            img(src)
                .w(px(18.))
                .h(px(18.))
                .flex_shrink_0()
                .object_fit(gpui::ObjectFit::Contain),
        );
    } else {
        header_left = header_left.child(
            div()
                .w(px(18.))
                .h(px(18.))
                .flex_shrink_0()
                .rounded(px(5.))
                .bg(theme.primary_container),
        );
    }

    header_left = header_left.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .text_sm()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.on_surface)
            .child(SharedString::from(provider.display_title.clone())),
    );

    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .child(header_left);

    let mut card = div()
        .id(ElementId::Name(
            format!("provider-card-{}", provider.index).into(),
        ))
        .p(px(12.))
        .rounded(px(16.))
        .bg(theme.surface_container)
        .border_1()
        .border_color(theme.outline_variant)
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(10.))
        .on_mouse_down(MouseButton::Right, move |_ev, window, cx| {
            cx.stop_propagation();
            on_refresh(window, cx);
        })
        .child(header);

    card = match card_width {
        Some(cw) => card.w(px(cw)).flex_shrink_0(),
        None => card.w_full(),
    };

    match &provider.status {
        FetchStatus::Loading => {
            card = card.child(render_skeleton(theme));
        }
        FetchStatus::Error { hint } => {
            card = card.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(theme.error_container)
                    .text_xs()
                    .text_color(theme.on_error_container)
                    .child(SharedString::from(hint.clone())),
            );
        }
        FetchStatus::Ready(data) => {
            let reveal_clamped = reveal.clamp(0.0, 1.0);
            let body_opacity = if provider.refreshing {
                (reveal_clamped * 0.65).min(0.65)
            } else {
                reveal_clamped
            };
            let mut body = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .opacity(body_opacity);
            match &data.content {
                ProviderContent::Flat(items) => {
                    for item in items {
                        body = body.child(render_usage_item(
                            item,
                            now,
                            direction,
                            reveal_clamped,
                            theme,
                        ));
                    }
                }
                ProviderContent::Groups(groups) => {
                    for group in groups {
                        body = body.child(render_subcard(
                            group,
                            now,
                            direction,
                            reveal_clamped,
                            theme,
                        ));
                    }
                }
            }
            card = card.child(body);
        }
    }

    card
}

fn render_skeleton(theme: &DashboardTheme) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .justify_between()
                .child(
                    div()
                        .w(px(110.))
                        .h(px(10.))
                        .rounded(px(4.))
                        .bg(theme.skeleton),
                )
                .child(
                    div()
                        .w(px(46.))
                        .h(px(10.))
                        .rounded(px(4.))
                        .bg(theme.skeleton),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(7.))
                .rounded(px(999.))
                .bg(theme.skeleton),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .justify_between()
                .child(
                    div()
                        .w(px(84.))
                        .h(px(9.))
                        .rounded(px(4.))
                        .bg(theme.skeleton),
                )
                .child(
                    div()
                        .w(px(72.))
                        .h(px(9.))
                        .rounded(px(4.))
                        .bg(theme.skeleton),
                ),
        )
}
