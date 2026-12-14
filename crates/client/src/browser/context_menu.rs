//! The right-click menu, as the desktop app's: on a file or folder, what can be done with it (and
//! the rest of the selection); on the empty part of a folder, what can be done there.

use arke_protocol::{Entry, Operation};
use arke_types::FileKind;
use arke_ui::assets::Icon;
use arke_ui::components::MenuRow;
use arke_ui::theme;
use gpui::{Context, MouseButton, MouseDownEvent, Pixels, Point, Window, div, prelude::*, px};

use super::Browser;

/// An open right-click menu.
pub(super) struct ContextMenu {
    /// Where it was opened, in the window.
    pub(super) at: Point<Pixels>,
    /// The file or folder it is for; `None` for the folder shown in the pane.
    pub(super) item: Option<Entry>,
}

/// One line of the menu: its id (the action), label, icon and whether it can be chosen.
type Line = (&'static str, &'static str, Icon, bool);

impl Browser {
    /// Right-click on `item` in pane `pane`: the item joins the selection (or becomes it, when it
    /// wasn't in it, as in File Explorer), then its menu opens.
    pub(super) fn item_menu(
        &mut self,
        pane: usize,
        item: &Entry,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.active = pane;
        let listing = &mut self.tabs[self.tab].panes[pane];
        if !listing.selected.contains(&item.path) {
            if let Some(row) = listing
                .listing
                .entries
                .iter()
                .position(|entry| entry.path == item.path)
            {
                listing.selected.select_only(&listing.listing.entries, row);
            } else {
                self.select_column_file(pane, item, cx);
            }
        }
        self.context_menu = Some(ContextMenu {
            at: event.position,
            item: Some(item.clone()),
        });
        cx.stop_propagation();
        cx.notify();
    }

    /// Right-click on the empty part of pane `pane`.
    pub(super) fn folder_menu(
        &mut self,
        pane: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.active = pane;
        if self.tabs[self.tab].panes[pane].listing.path == super::HOME {
            return;
        }
        self.tabs[self.tab].panes[pane].selected.clear();
        self.context_menu = Some(ContextMenu {
            at: event.position,
            item: None,
        });
        cx.notify();
    }

    /// The lines for a file or folder.
    fn item_lines(&self, item: &Entry) -> Vec<Vec<Line>> {
        let many = self.selected().len() > 1;
        let folder = item.directory;
        let one_folder = folder && !many;
        let archive = item.category == FileKind::Archive && !many;
        let split = self.tabs[self.tab].split;
        let mut groups = vec![
            vec![
                ("open", "Open", Icon::Open, !many),
                ("open-tab", "Open in new tab", Icon::TabNew, one_folder),
                ("open-split", "Open in other pane", Icon::Split, one_folder),
                ("terminal", "Open terminal here", Icon::Terminal, one_folder),
            ],
            vec![
                ("cut", "Cut", Icon::Cut, true),
                ("copy", "Copy", Icon::Copy, true),
                (
                    "paste-into",
                    "Paste into folder",
                    Icon::Paste,
                    one_folder && self.clipboard.is_some(),
                ),
                ("rename", "Rename", Icon::Rename, true),
                ("recycle", "Delete", Icon::Trash, true),
            ],
            vec![
                ("download", "Download", Icon::KfDownload, !folder || many),
                ("shelf-add", "Add to shelf", Icon::Shelf, true),
                ("favorite", "Add to Favorites", Icon::Pin, one_folder),
                ("compress", "Compress to ZIP", Icon::Zip, true),
                ("extract", "Extract archive", Icon::Open, archive),
                ("copy-path", "Copy path", Icon::CopyPath, true),
            ],
            vec![("properties", "Properties", Icon::Info, !many)],
        ];
        if split {
            groups.insert(
                2,
                vec![
                    ("copy-other", "Copy to other pane", Icon::Copy, true),
                    ("move-other", "Move to other pane", Icon::Cut, true),
                ],
            );
        }
        groups
    }

    /// The lines for the folder a pane shows.
    fn folder_lines(&self) -> Vec<Vec<Line>> {
        let undo = self.jobs.iter().any(|job| job.can_undo);
        vec![
            vec![
                ("mkdir", "New folder", Icon::FolderPlus, true),
                ("new-file", "New file…", Icon::PageLine, true),
                (
                    "upload",
                    "Upload files…",
                    Icon::ArrowUp,
                    self.upload_picker.is_some(),
                ),
                (
                    "upload-folder",
                    "Upload a folder…",
                    Icon::FolderPlus,
                    self.folder_picker.is_some(),
                ),
            ],
            vec![
                ("paste", "Paste", Icon::Paste, self.clipboard.is_some()),
                ("undo", "Undo", Icon::Undo, undo),
                ("select-all", "Select all", Icon::Check, true),
                ("refresh", "Refresh", Icon::Refresh, true),
            ],
            vec![
                ("terminal-here", "Open terminal here", Icon::Terminal, true),
                ("copy-folder-path", "Copy path", Icon::CopyPath, true),
                ("folder-properties", "Properties", Icon::Info, true),
            ],
        ]
    }

    /// What choosing line `id` does.
    fn context_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.context_menu.take().and_then(|menu| menu.item);
        let folder = self.tabs[self.tab].panes[self.active].listing.path.clone();
        match (id, item) {
            ("open", Some(item)) => self.open(item, cx),
            ("open-tab", Some(item)) => {
                self.add_tab(window, cx);
                self.tab = self.tabs.len() - 1;
                self.active = 0;
                self.navigate(item.path, true, cx);
            }
            ("open-split", Some(item)) => {
                self.tabs[self.tab].split = true;
                self.active = 1 - self.active;
                self.navigate(item.path, true, cx);
            }
            ("terminal", Some(item)) => self.new_terminal_at(item.path, window, cx),
            ("terminal-here", _) => self.new_terminal_at(folder, window, cx),
            ("cut", _) => self.copy(true, cx),
            ("copy", _) => self.copy(false, cx),
            ("paste-into", Some(item)) => {
                if let Some((paths, moving)) = self.clipboard.clone() {
                    let destination = item.path;
                    self.operate(
                        if moving {
                            Operation::Move { paths, destination }
                        } else {
                            Operation::Copy { paths, destination }
                        },
                        cx,
                    );
                }
            }
            ("paste", _) => self.paste(cx),
            ("rename", _) => self.prompt("rename", cx),
            ("mkdir", _) => self.prompt("mkdir", cx),
            ("recycle", _) => self.recycle(cx),
            ("download", _) => self.download(),
            ("upload", _) => {
                if let Some(picker) = &self.upload_picker {
                    picker.input.click();
                }
            }
            ("upload-folder", _) => {
                if let Some(picker) = &self.folder_picker {
                    picker.input.click();
                }
            }
            ("favorite", Some(item)) => {
                if !self.preferences.favorites.contains(&item.path) {
                    self.preferences.favorites.push(item.path);
                    self.save_state(cx);
                }
            }
            ("copy-path", Some(_)) => {
                let paths = self.selected().join("\n");
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(paths));
            }
            ("copy-folder-path", _) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(folder));
            }
            ("copy-other" | "move-other", _) => {
                let paths = self.selected();
                let other = 1 - self.active;
                let destination = self.tabs[self.tab].panes[other].listing.path.clone();
                if !paths.is_empty() && destination != folder {
                    self.operate(
                        if id == "move-other" {
                            Operation::Move { paths, destination }
                        } else {
                            Operation::Copy { paths, destination }
                        },
                        cx,
                    );
                }
            }
            ("undo", _) => self.undo_redo(false, cx),
            ("select-all", _) => {
                let pane = &mut self.tabs[self.tab].panes[self.active];
                pane.selected.select_all(&pane.listing.entries);
            }
            ("refresh", _) => self.load(self.tab, self.active, cx),
            ("folder-properties", _) => self.file_tool("properties", cx),
            (tool, _) => self.file_tool(tool, cx),
        }
        cx.notify();
    }

    /// Undoes (or redoes) the latest job that can be.
    pub(super) fn undo_redo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if let Some(job) = self
            .jobs
            .iter()
            .rev()
            .find(|job| if redo { job.can_redo } else { job.can_undo })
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

    /// The open menu, drawn over everything at the pointer.
    pub(super) fn context_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.context_menu.as_ref()?;
        let groups = match &menu.item {
            Some(item) => self.item_lines(item),
            None => self.folder_lines(),
        };
        let mut view = div()
            .id("context-menu")
            .occlude()
            .min_w(px(240.))
            .py(theme::s_4())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_menu())
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .font_family(theme::default_ui_font())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
            // A second right-click elsewhere opens a new menu there instead.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, group) in groups.into_iter().enumerate() {
            if index > 0 {
                view = view.child(
                    div()
                        .h(px(1.))
                        .my(theme::s_4())
                        .mx(theme::s_8())
                        .bg(theme::line()),
                );
            }
            for (id, label, icon, enabled) in group {
                view = view.child(
                    MenuRow::new(id, label)
                        .icon(icon)
                        .danger(id == "recycle")
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_action(id, window, cx);
                        })),
                );
            }
        }
        Some(gpui::deferred(
            gpui::anchored()
                .position(menu.at)
                .snap_to_window_with_margin(px(8.))
                .child(view),
        ))
    }
}
