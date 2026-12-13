//! Browser integration of the desktop text selection engine.
use super::PreviewPane;
use gpui::{Context, div, prelude::*};
use gpui::{DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, canvas};
impl PreviewPane {
    pub(crate) fn copy_selected(&self, cx: &mut Context<Self>) -> bool {
        let Some((from, to)) = self.selection.selected() else {
            return false;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            self.selection.recorded_text(from, to),
        ));
        true
    }
    pub(crate) fn select_all(&self, cx: &mut Context<Self>) {
        if let Some(last) = self.selection.pieces().checked_sub(1) {
            self.selection.select_all(last);
            cx.notify();
        }
    }
    fn drag_selection(&self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.selection.release();
            return;
        }
        let scrolled = arke_ui::text_select::follow_edge(&self.scroll, event.position);
        if self.selection.drag(event.position) || scrolled {
            cx.notify();
        }
    }
    pub(super) fn selectable(
        &self,
        body: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let follow = self.selection.held().then(|| {
            let entity = cx.entity();
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    let moved = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |this, cx| this.drag_selection(event, cx));
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            entity.update(cx, |this, _| this.selection.release());
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        div()
            .relative()
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.selection.note_press(event.position);
                    if this.selection.press(
                        event.position,
                        event.click_count,
                        event.modifiers.shift,
                    ) {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selection.held() {
                    this.drag_selection(event, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.selection.release()),
            )
            .child(body)
            .children(follow)
            .into_any_element()
    }
}
