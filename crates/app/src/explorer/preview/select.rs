//! Preview selection integration; layout and selection rules are shared with the browser.
use super::super::spawn_thread;
use super::PreviewBody;
use super::pane::{PreviewEvent, PreviewPane};
use super::text::CopyJob;
use arke_ui::text_select::follow_edge;
pub(crate) use arke_ui::text_select::{
    Spot, TextSelect, select_highlights, select_runs, text_piece,
};
use gpui::{
    AnyElement, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollHandle, canvas, div, prelude::*,
};
use std::sync::Arc;
impl PreviewPane {
    /// The text selected in Quick Look (`look`) or in the side pane.
    pub(super) const fn text_select(&self, look: bool) -> &TextSelect {
        if look {
            &self.previewer.look_select
        } else {
            &self.previewer.pane_select
        }
    }

    /// The surface the keys act on: Quick Look while it is open, else the side pane.
    const fn keyed_select(&self) -> &TextSelect {
        self.text_select(self.props.look_open)
    }

    /// Whether some text is selected where the keys act.
    pub(crate) fn has_text_selection(&self) -> bool {
        self.keyed_select().selected().is_some()
    }

    /// Ctrl+C or the menu's Copy: the selected text goes to the clipboard (lines of a long file
    /// that aren't in memory are read first, off the UI thread). Whether there was any.
    pub(in crate::explorer) fn copy_text(&self) -> bool {
        let select = self.keyed_select();
        let Some((from, to)) = select.selected() else {
            return false;
        };
        let job = match self.preview.as_ref().map(|p| &p.body) {
            Some(PreviewBody::Text { doc, .. }) => doc.copy_job(from, to),
            Some(_) => CopyJob::ready(select.recorded_text(from, to)),
            None => return false,
        };
        let shell = Arc::clone(&self.services.shell);
        spawn_thread("preview-copy", move || {
            if let Err(err) = shell.set_clipboard_text(&job.run()) {
                log::warn!("preview: couldn't copy the selected text: {err}");
            }
        });
        true
    }

    /// The menu's Select all: all of the text where the keys act.
    pub(in crate::explorer) fn select_all_text(&mut self, cx: &mut Context<Self>) {
        let last = match self.preview.as_ref().map(|p| &p.body) {
            Some(PreviewBody::Text { doc, .. }) => doc.count().checked_sub(1),
            Some(_) => self.keyed_select().pieces().checked_sub(1),
            None => None,
        };
        if let Some(last) = last {
            self.keyed_select().select_all(last);
            cx.notify();
        }
    }

    /// A press at `at` somewhere in the pane: unless it was on the text, the selection goes, so
    /// Ctrl+C copies files again.
    pub(in crate::explorer) fn pressed_at(&self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let mut changed = false;
        for select in [&self.previewer.pane_select, &self.previewer.look_select] {
            if !select.pressed_here(at) {
                changed |= select.clear();
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// The text on screen changed: nothing of it is selected.
    pub(super) fn reset_text_selection(&self) {
        self.previewer.pane_select.clear();
        self.previewer.look_select.clear();
    }

    /// The pointer moved with a selection held: it follows, and scrolls the text at its edges.
    fn drag_text(
        &self,
        look: bool,
        event: &MouseMoveEvent,
        scroll: &ScrollHandle,
        cx: &mut Context<Self>,
    ) {
        let select = self.text_select(look);
        if event.pressed_button != Some(MouseButton::Left) {
            select.release();
            return;
        }
        let scrolled = follow_edge(scroll, event.position);
        if select.drag(event.position) || scrolled {
            cx.notify();
        }
    }

    /// `body`, a surface's text (Quick Look's when `look`), made selectable: a press starts a
    /// selection, a drag extends it (also outside the text, which then scrolls), a double click
    /// takes a word, a right click opens the menu with Copy.
    pub(super) fn selectable(
        &self,
        body: AnyElement,
        look: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scroll = if look {
            self.previewer.look_scroll.clone()
        } else {
            self.previewer.scroll.clone()
        };
        let over = scroll.clone();
        // While held, the drag is followed wherever the pointer goes, as a text box does.
        let follow = self.text_select(look).held().then(|| {
            let this = cx.entity();
            canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    let moved = this.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |pane, cx| pane.drag_text(look, e, &scroll, cx));
                        }
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                            this.update(cx, |pane, _| pane.text_select(look).release());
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
            .size_full()
            .cursor(gpui::CursorStyle::IBeam)
            .debug_selector(move || String::from(if look { "ql-text" } else { "pane-text" }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let select = this.text_select(look);
                    select.note_press(e.position);
                    if select.press(e.position, e.click_count, e.modifiers.shift) {
                        cx.notify();
                    }
                }),
            )
            // Over the text the drag is followed from the press on, before the frame that adds
            // the listener above is drawn.
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if this.text_select(look).held() {
                    this.drag_text(look, e, &over, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, _| {
                    this.text_select(look).release();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.text_select(look).note_press(e.position);
                    cx.emit(PreviewEvent::TextMenu {
                        position: e.position,
                    });
                }),
            )
            .child(body)
            .children(follow)
            .into_any_element()
    }
}
