//! The look of the panels that open over the files (settings, job history, properties): a
//! titled sheet with a close button, and labelled rows of controls, as in the desktop app's
//! settings pages.
use arke_ui::assets::Icon;
use arke_ui::components::{IconButton, segment};
use arke_ui::theme;
use gpui::{App, ClickEvent, FontWeight, SharedString, Window, div, prelude::*, px};

/// A sheet over the files: its title, a close button running `close`, then what the caller
/// adds. It scrolls when taller than a third of the window.
pub(crate) fn sheet(
    id: &'static str,
    title: &'static str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .max_h(px(380.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .px(theme::s_16())
        .pt(theme::s_8())
        .pb(theme::s_16())
        .border_b_1()
        .border_color(theme::line())
        .child(
            div()
                .flex()
                .items_center()
                .h(theme::h_ctl())
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::fs_15())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    IconButton::new(
                        SharedString::from(format!("{id}-close")),
                        Icon::Close,
                        "Close",
                    )
                    .on_click(close),
                ),
        )
}

/// A row of a sheet: its label in a column of its own, then the controls, wrapping.
pub(crate) fn sheet_row(label: &'static str) -> gpui::Div {
    div().flex().items_start().gap(theme::s_16()).child(
        div()
            .w(px(150.))
            .flex_none()
            .min_h(theme::h_ctl_sm())
            .flex()
            .items_center()
            .text_size(theme::fs_13())
            .text_color(theme::text_muted())
            .child(label),
    )
}

/// The controls of a [`sheet_row`]: side by side, wrapping on a narrow window.
pub(crate) fn row_controls() -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_6())
}

/// One choice of a segmented control, raised while `on`.
pub(crate) fn choice(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    segment(
        div()
            .id(id)
            .h(theme::h_ctl_sm())
            .px(theme::s_12())
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(theme::fs_13())
            .child(label.into()),
        on,
        theme::text_muted(),
    )
}

/// A quiet line of text under the controls: a status or a hint.
pub(crate) fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(theme::fs_12())
        .text_color(theme::text_subtle())
        .child(text.into())
}
