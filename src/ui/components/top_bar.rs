use gpui::{InteractiveElement, IntoElement, MouseButton, ParentElement, Styled, div, px};

use crate::ui::theme::DashboardTheme;

pub fn render_top_bar(
    theme: &DashboardTheme,
    hide_close_button: bool,
    is_movable: bool,
    on_close: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mut bar = div()
        .w_full()
        .h(px(28.))
        .flex_shrink_0()
        .px(px(2.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.on_surface)
                .child("AI Usage Dashboard"),
        );

    if is_movable {
        bar = bar.on_mouse_down(MouseButton::Left, |_ev, window, _cx| {
            window.start_window_move();
        });
    }

    if !hide_close_button {
        bar = bar.child(
            div()
                .id("close-app-btn")
                .w(px(26.))
                .h(px(26.))
                .rounded(px(999.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .text_sm()
                .text_color(theme.on_surface_variant)
                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                    cx.stop_propagation();
                    on_close(window, cx);
                })
                .on_mouse_down(MouseButton::Right, |_ev, _window, cx| {
                    cx.stop_propagation();
                })
                .child("\u{00D7}"),
        );
    }

    bar
}
