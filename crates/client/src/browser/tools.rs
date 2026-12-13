//! File tools dispatch typed commands; destructive operations have explicit browser confirmation.
use super::*;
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
    pub(super) fn tools_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("file-tools")
            .max_h(px(260.))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_3()
            .border_b_1()
            .border_color(theme::line())
            .child(
                div().flex().flex_wrap().gap_1().children(
                    [
                        ("new-file", "New file"),
                        ("properties", "Properties"),
                        ("checksum", "SHA-256"),
                        ("compress", "Compress ZIP"),
                        ("extract", "Extract archive"),
                        ("verify", "Verify copy"),
                        ("delete", "Delete permanently"),
                        (
                            "pause",
                            if self.queue_state == QueueState::Paused {
                                "Resume queue"
                            } else {
                                "Pause queue"
                            },
                        ),
                        ("shelf-add", "Add to shelf"),
                        ("shelf-copy", "Copy shelf here"),
                        ("shelf-move", "Move shelf here"),
                        ("shelf-clear", "Clear shelf"),
                        ("history", "Job history"),
                    ]
                    .into_iter()
                    .map(|(id, label)| {
                        Button::new(id, label)
                            .on_click(cx.listener(move |this, _, _, cx| this.file_tool(id, cx)))
                    }),
                ),
            )
            .child(format!("Shelf · {} items", self.preferences.shelf.len()))
            .children(
                self.preferences
                    .shelf
                    .iter()
                    .take(20)
                    .map(|path| div().child(path.clone())),
            )
    }
    pub(super) fn history_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div().id("job-history").max_h(px(300.)).flex_shrink_0().overflow_y_scroll().p_3()
            .border_b_1().border_color(theme::line())
            .child(Button::new("close-history", "Close history").on_click(cx.listener(|this, _, _, cx| { this.panel = None; cx.notify(); })))
            .child(Button::new("clear-history", "Clear completed history").disabled(self.jobs.iter().any(|j| matches!(j.state, JobState::Queued | JobState::Running)))
                .on_click(cx.listener(|this, _, _, cx| {
                    if web_sys::window().and_then(|w| w.confirm_with_message("Forget completed jobs and their undo/redo records? Files are kept.").ok()) != Some(true) { return; }
                    let remote = Rc::clone(&this.remote);
                    cx.spawn(async move |this, cx| {
                        let result = remote.execute(Command::ClearJobs).await;
                        let _ = this.update(cx, |this, cx| { if let Err(error) = result { this.message = error.message; } else { this.jobs.clear(); } cx.notify(); });
                    }).detach();
                })))
            .children(self.job_views(256, cx))
    }

    pub(super) fn properties_panel(
        properties: &arke_protocol::Properties,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id("properties")
            .max_h(px(260.))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_3()
            .border_b_1()
            .border_color(theme::line())
            .child(
                Button::new("close-properties", "Close properties").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.properties = None;
                        cx.notify();
                    },
                )),
            )
            .child(Button::new("copy-properties", "Copy properties").on_click({
                let text = properties
                    .fields
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
            }))
            .children(properties.fields.iter().map(|(name, value)| {
                div()
                    .flex()
                    .gap_3()
                    .child(div().w_40().child(name.clone()))
                    .child(value.clone())
            }))
    }
}
