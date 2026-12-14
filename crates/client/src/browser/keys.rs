//! File-list shortcuts share the native selection model and keep its cursor in view.
use super::*;
impl Browser {
    pub(super) fn workspace_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let control = modifiers.control || modifiers.platform;
        if control {
            match key {
                "l" | "f" => {
                    let pane = &mut self.tabs[self.tab].panes[self.active];
                    if key == "l" {
                        // The breadcrumbs give way to the typed path.
                        pane.editing_path = true;
                    }
                    let input = if key == "l" {
                        &pane.path_input
                    } else {
                        &pane.search_input
                    };
                    input.update(cx, TextInput::select_all_text);
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                }
                "t" if modifiers.shift => self.reopen_tab(window, cx),
                "t" => self.add_tab(window, cx),
                "w" => self.close_tab(self.tab, window, cx),
                "d" if modifiers.shift => self.duplicate_tab(window, cx),
                "tab" => {
                    self.tab = if modifiers.shift {
                        (self.tab + self.tabs.len() - 1) % self.tabs.len()
                    } else {
                        (self.tab + 1) % self.tabs.len()
                    };
                    self.active = 0;
                }
                _ => return false,
            }
        } else if modifiers.alt {
            match key {
                "left" => self.history(-1, cx),
                "right" => self.history(1, cx),
                "up" => self.navigate(
                    parent(&self.tabs[self.tab].panes[self.active].listing.path),
                    true,
                    cx,
                ),
                _ => return false,
            }
        } else if key == "f5" {
            self.load(self.tab, self.active, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }
    pub(super) fn file_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let control = modifiers.control || modifiers.platform;
        match (control, key) {
            (true, "a") => {
                let pane = &mut self.tabs[self.tab].panes[self.active];
                pane.selected.select_all(&pane.listing.entries);
            }
            (true, "c") => self.copy(false, cx),
            (true, "x") => self.copy(true, cx),
            (true, "v") => self.paste(cx),
            (true, "z" | "y") => {
                let redo = key == "y" || modifiers.shift;
                if let Some(job) = self
                    .jobs
                    .iter()
                    .rev()
                    .find(|j| if redo { j.can_redo } else { j.can_undo })
                {
                    self.operate(
                        if redo {
                            Operation::Redo { job: job.id }
                        } else {
                            Operation::Undo { job: job.id }
                        },
                        cx,
                    );
                }
            }
            (false, "space" | "enter") => self.preview_selected(cx),
            (false, "f2") => self.prompt("rename", cx),
            (false, "delete") if modifiers.shift => self.file_tool("delete", cx),
            (false, "delete" | "backspace") => self.recycle(cx),
            (false, "escape") => {
                self.close_preview(cx);
                self.panel = None;
                self.properties = None;
            }
            (false, "tab") if self.tabs[self.tab].split => self.active = 1 - self.active,
            (false, "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown") => {
                self.move_cursor(key, modifiers.shift, window, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }
    fn move_cursor(&mut self, key: &str, extend: bool, window: &Window, cx: &mut Context<Self>) {
        if self.preferences.view.mode == arke_protocol::ViewMode::Photos
            && self.move_photo(key, extend, window, cx)
        {
            return;
        }
        let grid = self.preferences.view.mode == arke_protocol::ViewMode::Icons;
        let columns = if grid { self.grid_columns(window) } else { 1 };
        let pane = &mut self.tabs[self.tab].panes[self.active];
        let entries = &pane.listing.entries;
        if entries.is_empty() {
            return;
        }
        let cursor = pane.selected.cursor_index(entries, None);
        let current = cursor.unwrap_or(0);
        let step = if matches!(key, "pageup" | "pagedown") {
            if grid { columns * 3 } else { 15 }
        } else if matches!(key, "left" | "right") {
            1
        } else {
            columns
        };
        let index = if cursor.is_none() && key != "end" {
            0
        } else {
            match key {
                "home" => 0,
                "end" => entries.len() - 1,
                "up" | "left" | "pageup" => current.saturating_sub(step),
                _ => (current + step).min(entries.len() - 1),
            }
        };
        if extend {
            pane.selected.extend_to(entries, index, false);
        } else {
            pane.selected.select_only(entries, index);
        }
        pane.scroll
            .scroll_to_item(index / columns, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }
}
