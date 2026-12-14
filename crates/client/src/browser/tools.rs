//! File tools dispatch typed commands; destructive operations have explicit browser confirmation.
use super::*;
use arke_ui::components::MenuRow;
impl Browser {
    fn prompt_value(message: &str, default: &str) -> Option<String> {
        web_sys::window()?
            .prompt_with_message_and_default(message, default)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    }
    fn inspect(&mut self, checksum: bool, cx: &mut Context<Self>) {
        let path = self
            .selected()
            .into_iter()
            .next()
            .unwrap_or_else(|| self.tabs[self.tab].panes[self.active].listing.path.clone());
        let command = if checksum {
            Command::Checksum { path }
        } else {
            Command::Properties { path }
        };
        self.message = "Reading metadata…".into();
        cx.notify();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote.execute(command).await;
            let _ = this.update(cx, |this, cx| {
                match reply {
                    Ok(Reply::Properties(properties)) => {
                        this.properties = Some(properties);
                        this.message.clear();
                    }
                    Err(error) => this.message = error.message,
                    _ => (),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn file_tool(&mut self, action: &str, cx: &mut Context<Self>) {
        let paths = self.selected();
        let folder = self.tabs[self.tab].panes[self.active].listing.path.clone();
        match action {
            "history" => {
                self.panel = Some(Panel::Jobs);
                cx.notify();
            }
            "properties" => self.inspect(false, cx),
            "checksum" => self.inspect(true, cx),
            "new-file" => {
                if let Some(name) = Self::prompt_value("New file name", "New file.txt") {
                    self.operate(
                        Operation::NewFile {
                            path: format!("{}/{name}", folder.trim_end_matches('/')),
                        },
                        cx,
                    );
                }
            }
            "compress" => {
                if !paths.is_empty()
                    && let Some(name) = Self::prompt_value("New ZIP archive name", "Archive.zip")
                {
                    self.operate(
                        Operation::Compress {
                            paths,
                            destination: format!("{}/{name}", folder.trim_end_matches('/')),
                        },
                        cx,
                    );
                }
            }
            "extract" => {
                if let Some(path) = paths.first()
                    && let Some(destination) = Self::prompt_value(
                        "New extraction folder",
                        &format!("{}/Extracted", folder.trim_end_matches('/')),
                    )
                {
                    self.operate(
                        Operation::Extract {
                            path: path.clone(),
                            destination,
                            password: None,
                        },
                        cx,
                    );
                }
            }
            "verify" => {
                if let Some(source) = paths.first()
                    && let Some(copy) = Self::prompt_value("Copied file or folder path", &folder)
                {
                    self.operate(
                        Operation::Verify {
                            source: source.clone(),
                            copy,
                        },
                        cx,
                    );
                }
            }
            "delete" => {
                if !paths.is_empty()
                    && web_sys::window().and_then(|w| {
                        w.confirm_with_message(
                            "Permanently delete selected items? This cannot be undone.",
                        )
                        .ok()
                    }) == Some(true)
                {
                    self.operate(Operation::Delete { paths }, cx);
                }
            }
            "pause" | "shelf-add" | "shelf-copy" | "shelf-move" | "shelf-clear" => {
                self.shelf_tool(action, cx);
            }
            _ => (),
        }
    }
    fn shelf_tool(&mut self, action: &str, cx: &mut Context<Self>) {
        let paths = self.selected();
        let folder = self.tabs[self.tab].panes[self.active].listing.path.clone();
        match action {
            "pause" => {
                self.queue_state = if self.queue_state == QueueState::Running {
                    QueueState::Paused
                } else {
                    QueueState::Running
                };
                let paused = self.queue_state == QueueState::Paused;
                let remote = Rc::clone(&self.remote);
                cx.spawn(async move |_, _| {
                    let _ = remote.execute(Command::PauseQueue { paused }).await;
                })
                .detach();
                cx.notify();
            }
            "shelf-add" => {
                for path in paths {
                    if !self.preferences.shelf.contains(&path) {
                        self.preferences.shelf.push(path);
                    }
                }
                self.save_state(cx);
                cx.notify();
            }
            "shelf-copy" | "shelf-move" => {
                if !self.preferences.shelf.is_empty() {
                    self.operate(
                        if action == "shelf-move" {
                            Operation::Move {
                                paths: self.preferences.shelf.clone(),
                                destination: folder,
                            }
                        } else {
                            Operation::Copy {
                                paths: self.preferences.shelf.clone(),
                                destination: folder,
                            }
                        },
                        cx,
                    );
                }
            }
            "shelf-clear" => {
                self.preferences.shelf.clear();
                self.save_state(cx);
                cx.notify();
            }
            _ => (),
        }
    }
    /// The Tools menu under the More button: what the toolbar has no room for.
    pub(super) fn tools_menu(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let paused = self.queue_state == QueueState::Paused;
        let chosen = !self.selected().is_empty();
        let stocked = !self.preferences.shelf.is_empty();
        let groups: [&[(&'static str, &'static str, Icon, bool)]; 4] = [
            &[
                ("new-file", "New file…", Icon::PageLine, true),
                ("properties", "Properties", Icon::Info, chosen),
                ("checksum", "SHA-256", Icon::Lock, chosen),
                ("compress", "Compress to ZIP", Icon::Zip, chosen),
                ("extract", "Extract archive", Icon::Open, chosen),
                ("verify", "Verify copy", Icon::Check, chosen),
            ],
            &[
                ("shelf-add", "Add to shelf", Icon::Shelf, chosen),
                ("shelf-copy", "Copy shelf here", Icon::Copy, stocked),
                ("shelf-move", "Move shelf here", Icon::Cut, stocked),
            ],
            &[
                (
                    "pause",
                    if paused {
                        "Resume queue"
                    } else {
                        "Pause queue"
                    },
                    Icon::Pause,
                    true,
                ),
                ("history", "Job history", Icon::History, true),
            ],
            &[("delete", "Delete permanently", Icon::Trash, chosen)],
        ];
        let mut menu = div()
            .id("tools-menu")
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
                this.panel = None;
                cx.notify();
            }));
        for (index, group) in groups.into_iter().enumerate() {
            if index > 0 {
                menu = menu.child(
                    div()
                        .h(px(1.))
                        .my(theme::s_4())
                        .mx(theme::s_8())
                        .bg(theme::line()),
                );
            }
            for &(id, label, icon, enabled) in group {
                menu = menu.child(
                    MenuRow::new(id, label)
                        .icon(icon)
                        .danger(id == "delete")
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.panel == Some(Panel::Tools) {
                                this.panel = None;
                            }
                            this.file_tool(id, cx);
                            cx.notify();
                        })),
                );
            }
        }
        menu
    }

    /// The shelf: paths gathered to copy or move together.
    pub(super) fn shelf_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let items = &self.preferences.shelf;
        let chosen = !self.selected().is_empty();
        crate::sheet::sheet(
            "shelf",
            "Shelf",
            cx.listener(|this, _, _, cx| {
                this.panel = None;
                cx.notify();
            }),
        )
        .child(
            crate::sheet::row_controls()
                .child(
                    Button::new("shelf-add", "Add selection")
                        .icon(Icon::Plus)
                        .disabled(!chosen)
                        .on_click(cx.listener(|this, _, _, cx| this.file_tool("shelf-add", cx))),
                )
                .child(
                    Button::new("shelf-copy", "Copy here")
                        .icon(Icon::Copy)
                        .disabled(items.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.file_tool("shelf-copy", cx))),
                )
                .child(
                    Button::new("shelf-move", "Move here")
                        .icon(Icon::Cut)
                        .disabled(items.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.file_tool("shelf-move", cx))),
                )
                .child(
                    Button::new("shelf-clear", "Clear")
                        .disabled(items.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.file_tool("shelf-clear", cx))),
                ),
        )
        .when(items.is_empty(), |sheet| {
            sheet.child(crate::sheet::note(
                "Nothing on the shelf. Select files and add them, then copy or move them from any folder.",
            ))
        })
        .children(items.iter().take(50).map(|path| {
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .text_size(theme::fs_13())
                .child(
                    svg()
                        .flex_none()
                        .size(theme::icon_sm())
                        .path(Icon::PageLine.path())
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(path.clone()),
                )
        }))
    }

    pub(super) fn history_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let running = self
            .jobs
            .iter()
            .any(|j| matches!(j.state, JobState::Queued | JobState::Running));
        crate::sheet::sheet(
            "job-history",
            "Job history",
            cx.listener(|this, _, _, cx| {
                this.panel = None;
                cx.notify();
            }),
        )
        .child(
            crate::sheet::row_controls().child(
                Button::new("clear-history", "Clear completed history")
                    .disabled(running)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx))),
            ),
        )
        .when(self.jobs.is_empty(), |sheet| {
            sheet.child(crate::sheet::note("No jobs yet."))
        })
        .children(self.job_views(256, false, cx))
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        if web_sys::window().and_then(|w| {
            w.confirm_with_message(
                "Forget completed jobs and their undo/redo records? Files are kept.",
            )
            .ok()
        }) != Some(true)
        {
            return;
        }
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(Command::ClearJobs).await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.message = error.message;
                } else {
                    this.jobs.clear();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn properties_panel(
        properties: &arke_protocol::Properties,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let text = properties
            .fields
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        crate::sheet::sheet(
            "properties",
            "Properties",
            cx.listener(|this, _, _, cx| {
                this.properties = None;
                cx.notify();
            }),
        )
        .child(
            crate::sheet::row_controls().child(
                Button::new("copy-properties", "Copy all")
                    .icon(Icon::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                    }),
            ),
        )
        .children(properties.fields.iter().map(|(name, value)| {
            div()
                .flex()
                .gap(theme::s_16())
                .text_size(theme::fs_13())
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(name.clone()),
                )
                .child(div().flex_1().min_w_0().child(value.clone()))
        }))
    }
}
