//! The embedded terminal's dock under the file panes: opened in the active pane's folder,
//! shown and hidden with Ctrl+` (Ctrl+Shift+` opens another), and brought back after a reload.
use super::*;
use crate::terminal::{Hide, TerminalPanel};

/// The terminal panel, once opened, and whether it is shown.
pub(super) struct TerminalDock {
    pub(super) panel: Entity<TerminalPanel>,
    pub(super) shown: bool,
    _hide: Subscription,
}

impl Browser {
    /// The active pane's folder, where a new terminal starts.
    fn terminal_folder(&self) -> String {
        self.tabs[self.tab].panes[self.active].listing.path.clone()
    }

    /// The dock's panel, made (and shown) the first time.
    fn terminal_panel(
        &mut self,
        sessions: Vec<arke_protocol::TerminalInfo>,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalPanel> {
        if let Some(dock) = &self.terminal {
            return dock.panel.clone();
        }
        let remote = Rc::clone(&self.remote);
        let panel = cx.new(|cx| TerminalPanel::new(remote, sessions, path, cx));
        let hide = cx.subscribe(&panel, |this, _, _: &Hide, cx| {
            if let Some(dock) = &mut this.terminal {
                dock.shown = false;
            }
            cx.notify();
        });
        self.terminal = Some(TerminalDock {
            panel: panel.clone(),
            shown: true,
            _hide: hide,
        });
        panel
    }

    fn show_terminal(&mut self, shown: bool) {
        if let Some(dock) = &mut self.terminal {
            dock.shown = shown;
        }
    }

    /// Ctrl+` and the toolbar: shows the terminal and gives it the keyboard; hides it when it
    /// has it.
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.terminal_folder();
        let panel = self.terminal_panel(vec![], Some(path), cx);
        let focus = panel.read(cx).focus_handle().clone();
        if self.terminal_focused(window, cx) {
            self.show_terminal(false);
            window.focus(&self.focus, cx);
        } else {
            self.show_terminal(true);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Ctrl+Shift+`: another shell, in the active pane's folder.
    pub(super) fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.terminal_folder();
        self.new_terminal_at(path, window, cx);
    }

    /// Another shell, in `path` (the context menu's "Open terminal here").
    pub(super) fn new_terminal_at(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existed = self.terminal.is_some();
        let panel = self.terminal_panel(vec![], Some(path.clone()), cx);
        if existed {
            panel.update(cx, |panel, cx| panel.open(path, cx));
        }
        self.show_terminal(true);
        let focus = panel.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// After a reload: the shells still running on the server come back in the dock.
    pub(super) fn restore_terminals(&self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let sessions = TerminalPanel::list(&remote).await;
            if sessions.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.terminal.is_none() {
                    this.terminal_panel(sessions, None, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether the terminal has the keyboard: the file list's shortcuts are then the shell's keys.
    pub(super) fn terminal_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.terminal.as_ref().is_some_and(|dock| {
            dock.shown
                && dock
                    .panel
                    .read(cx)
                    .focus_handle()
                    .contains_focused(window, cx)
        })
    }

    /// Ctrl+` and Ctrl+Shift+`, wherever the keyboard is.
    pub(super) fn terminal_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        if !keystroke.modifiers.control || !matches!(keystroke.key.as_str(), "`" | "~") {
            return false;
        }
        if keystroke.modifiers.shift {
            self.new_terminal(window, cx);
        } else {
            self.toggle_terminal(window, cx);
        }
        true
    }
}
