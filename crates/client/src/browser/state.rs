//! Workspace persistence and view controls, backed by the native service.
use super::*;
use arke_protocol::{SavedTab, SavedWorkspace, SortColumn, ViewMode};
use arke_ui::components::{ButtonVariant, Checkbox, Segmented};

impl Browser {
    pub(super) fn restore_state(&self, window: &Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote.execute(Command::Preferences(None)).await;
            let _ = cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    match reply {
                        Ok(Reply::Preferences(preferences)) => {
                            let session = preferences.session.clone();
                            this.dark = preferences.dark;
                            theme::set_dark(this.dark);
                            this.preferences = preferences;
                            let deep_link = web_sys::window()
                                .and_then(|w| w.location().search().ok())
                                .and_then(|search| {
                                    web_sys::UrlSearchParams::new_with_str(&search).ok()
                                })
                                .and_then(|params| params.get("path"));
                            if let Some(path) = deep_link {
                                this.navigate(path, false, cx);
                            } else if !session.is_empty() {
                                this.restore_tabs(session, window, cx);
                            }
                            this.state_loaded = true;
                        }
                        Err(error) => {
                            this.message = error.message;
                            this.state_loaded = true;
                        }
                        _ => (),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    pub(super) fn record_visit(&self, path: String, cx: &mut Context<Self>) {
        if path.starts_with("remote://")
            || path == super::HOME
            || self.preferences.visit_history == arke_protocol::HistoryMode::Disabled
        {
            return;
        }
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            if let Err(error) = remote.execute(Command::Visit { path }).await {
                let _ = this.update(cx, |this, cx| {
                    this.message = error.message;
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn session(&self) -> Vec<SavedTab> {
        self.tabs
            .iter()
            .map(|tab| SavedTab {
                paths: std::array::from_fn(|i| tab.panes[i].listing.path.clone()),
                split: tab.split,
            })
            .collect()
    }
    pub(super) fn save_state(&mut self, cx: &mut Context<Self>) {
        if !self.state_loaded {
            return;
        }
        self.preferences.dark = self.dark;
        self.preferences.session = self.session();
        self.state_generation += 1;
        if self.persistence == Persistence::Saving {
            return;
        }
        self.persistence = Persistence::Saving;
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let Ok((generation, preferences)) = this.update(cx, |this, _| {
                    (this.state_generation, this.preferences.clone())
                }) else {
                    break;
                };
                let result = remote
                    .execute(Command::Preferences(Some(preferences)))
                    .await;
                let again = this
                    .update(cx, |this, cx| {
                        if let Err(error) = result {
                            this.message = error.message;
                            this.persistence = Persistence::Idle;
                            cx.notify();
                            return false;
                        }
                        let again = this.state_generation != generation;
                        if !again {
                            this.persistence = Persistence::Idle;
                        }
                        again
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
        })
        .detach();
    }
    fn restore_tabs(&mut self, tabs: Vec<SavedTab>, window: &mut Window, cx: &mut Context<Self>) {
        self.release_watches(cx);
        self.subscriptions.clear();
        self.tabs.clear();
        for tab in tabs.into_iter().take(64) {
            self.add_tab(window, cx);
            let index = self.tab;
            self.tabs[index].split = tab.split;
            for (pane, path) in tab.paths.into_iter().enumerate() {
                self.active = pane;
                self.navigate(path, false, cx);
            }
        }
        self.tab = 0;
        self.active = 0;
        window.focus(&self.focus, cx);
        cx.notify();
    }
    /// Shows tab `index`, listing again what view settings changed since it was shown.
    pub(super) fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tab = index;
        self.active = 0;
        for pane in 0..2 {
            if self.tabs[index].panes[pane].stale {
                self.load(index, pane, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        let mut session = self.session();
        self.closed_tabs.push(session.remove(index));
        if self.closed_tabs.len() > 32 {
            self.closed_tabs.remove(0);
        }
        let active = if self.tab > index {
            self.tab - 1
        } else {
            self.tab.min(session.len() - 1)
        };
        self.restore_tabs(session, window, cx);
        self.tab = active;
        self.save_state(cx);
    }
    pub(super) fn duplicate_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() >= 64 {
            return;
        }
        let mut session = self.session();
        session.insert(self.tab + 1, session[self.tab].clone());
        let active = self.tab + 1;
        self.restore_tabs(session, window, cx);
        self.tab = active;
        self.save_state(cx);
    }
    pub(super) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() >= 64 {
            return;
        }
        let Some(tab) = self.closed_tabs.pop() else {
            return;
        };
        let mut session = self.session();
        session.push(tab);
        let active = session.len() - 1;
        self.restore_tabs(session, window, cx);
        self.tab = active;
        self.save_state(cx);
    }

    fn workspace_save(&mut self, cx: &mut Context<Self>) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Ok(Some(name)) = window.prompt_with_message("Workspace name") else {
            return;
        };
        if name.trim().is_empty() {
            return;
        }
        let tabs = self.session();
        self.preferences.workspaces.retain(|w| w.name != name);
        self.preferences
            .workspaces
            .push(SavedWorkspace { name, tabs });
        self.save_state(cx);
        cx.notify();
    }
    pub(super) fn change_view(&mut self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index != self.tab {
                for pane in &mut tab.panes {
                    pane.stale = true;
                }
            }
        }
        for pane in 0..2 {
            self.load(self.tab, pane, cx);
        }
        self.save_state(cx);
        cx.notify();
    }

    /// The settings sheet: the view of the files, search, tabs and history.
    pub(super) fn view_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        crate::sheet::sheet(
            "view-panel",
            "Settings",
            cx.listener(|this, _, _, cx| {
                this.panel = None;
                cx.notify();
            }),
        )
        .child(self.layout_row(cx))
        .child(self.sort_row(cx))
        .child(self.files_row(cx))
        .child(self.search_row(cx))
        .when(!self.preferences.history.is_empty(), |sheet| {
            sheet.child(self.recent_searches(cx))
        })
        .child(self.tabs_row(cx))
        .child(self.history_row(cx))
    }

    fn layout_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let current = self.preferences.view.mode;
        crate::sheet::sheet_row("Layout").child(
            crate::sheet::row_controls().child(
                Segmented::new().children(
                    [
                        (ViewMode::Details, "Details"),
                        (ViewMode::Icons, "Icons"),
                        (ViewMode::Photos, "Photos"),
                        (ViewMode::Columns, "Columns"),
                    ]
                    .into_iter()
                    .map(|(mode, name)| {
                        crate::sheet::choice(format!("view-{mode:?}"), name, mode == current)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.preferences.view.mode = mode;
                                this.change_view(cx);
                            }))
                    }),
                ),
            ),
        )
    }

    fn sort_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let view = &self.preferences.view;
        let current = view.sort;
        crate::sheet::sheet_row("Sort by").child(
            crate::sheet::row_controls()
                .child(
                    Segmented::new().children(
                        [
                            (SortColumn::Name, "Name"),
                            (SortColumn::Modified, "Modified"),
                            (SortColumn::Created, "Created"),
                            (SortColumn::Size, "Size"),
                            (SortColumn::Type, "Type"),
                            (SortColumn::Extension, "Extension"),
                            (SortColumn::Dimensions, "Dimensions"),
                            (SortColumn::Attributes, "Attributes"),
                        ]
                        .into_iter()
                        .map(|(sort, name)| {
                            crate::sheet::choice(format!("sort-{sort:?}"), name, sort == current)
                                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(sort, cx)))
                        }),
                    ),
                )
                .child(
                    Segmented::new()
                        .child(
                            crate::sheet::choice("sort-ascending", "Ascending", view.ascending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preferences.view.ascending = true;
                                    this.change_view(cx);
                                })),
                        )
                        .child(
                            crate::sheet::choice("sort-descending", "Descending", !view.ascending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preferences.view.ascending = false;
                                    this.change_view(cx);
                                })),
                        ),
                ),
        )
    }

    fn files_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let toggle = cx.listener(|this, on: &bool, _, cx| {
            this.preferences.view.hidden = *on;
            this.change_view(cx);
        });
        crate::sheet::sheet_row("Files").child(
            crate::sheet::row_controls().child(
                Checkbox::new("hidden", "Show hidden files", self.preferences.view.hidden)
                    .on_toggle(move |on, window, cx| toggle(&on, window, cx)),
            ),
        )
    }

    fn search_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let toggle = cx.listener(|this, on: &bool, _, cx| {
            this.indexed = *on;
            this.load(this.tab, this.active, cx);
            cx.notify();
        });
        let status = self.index_status.as_ref().map(|status| {
            format!(
                "{} searchable · {} scanned{}{}{}",
                status.count.unwrap_or(0),
                status.scanned,
                if status.source == arke_protocol::IndexSource::Journal {
                    " · live journal"
                } else {
                    ""
                },
                if status.building { " · building" } else { "" },
                if status.partial {
                    " · partial watch coverage"
                } else {
                    ""
                }
            )
        });
        crate::sheet::sheet_row("Search").child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(
                    crate::sheet::row_controls()
                        .child(
                            Checkbox::new("indexed", "Search the index", self.indexed)
                                .on_toggle(move |on, window, cx| toggle(&on, window, cx)),
                        )
                        .child(Button::new("rebuild-index", "Rebuild index").on_click(
                            cx.listener(|this, _, _, cx| {
                                let remote = Rc::clone(&this.remote);
                                cx.spawn(async move |_, _| {
                                    let _ = remote.execute(Command::RebuildIndex).await;
                                })
                                .detach();
                            }),
                        )),
                )
                .children(status.map(crate::sheet::note)),
        )
    }

    fn recent_searches(&self, cx: &mut Context<Self>) -> gpui::Div {
        crate::sheet::sheet_row("Recent searches").child(
            crate::sheet::row_controls()
                .children(self.preferences.history.iter().take(12).enumerate().map(
                    |(index, query)| {
                        let query = query.clone();
                        Button::new(("recent-search", index), query.clone())
                            .variant(ButtonVariant::Subtle)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tabs[this.tab].panes[this.active]
                                    .search_input
                                    .update(cx, |input, cx| input.set_text(query.clone(), cx));
                                this.load(this.tab, this.active, cx);
                            }))
                    },
                ))
                .child(Button::new("clear-searches", "Clear").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.preferences.history.clear();
                        this.save_state(cx);
                        cx.notify();
                    },
                ))),
        )
    }

    fn tabs_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let workspaces = self.preferences.workspaces.clone();
        crate::sheet::sheet_row("Tabs and workspaces").child(
            crate::sheet::row_controls()
                .child(
                    Button::new("duplicate-tab", "Duplicate tab")
                        .disabled(self.tabs.len() >= 64)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.duplicate_tab(window, cx)),
                        ),
                )
                .child(
                    Button::new("reopen-tab", "Reopen closed tab")
                        .disabled(self.closed_tabs.is_empty() || self.tabs.len() >= 64)
                        .on_click(cx.listener(|this, _, window, cx| this.reopen_tab(window, cx))),
                )
                .child(
                    Button::new("save-workspace", "Save workspace…")
                        .on_click(cx.listener(|this, _, _, cx| this.workspace_save(cx))),
                )
                .children(
                    workspaces
                        .into_iter()
                        .enumerate()
                        .map(|(index, workspace)| {
                            Button::new(("workspace", index), workspace.name)
                                .variant(ButtonVariant::Subtle)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.restore_tabs(workspace.tabs.clone(), window, cx);
                                    this.save_state(cx);
                                }))
                        }),
                ),
        )
    }

    fn history_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let toggle = cx.listener(|this, on: &bool, _, cx| {
            this.preferences.visit_history = if *on {
                arke_protocol::HistoryMode::Remember
            } else {
                arke_protocol::HistoryMode::Disabled
            };
            this.save_state(cx);
            cx.notify();
        });
        crate::sheet::sheet_row("Opened files").child(
            crate::sheet::row_controls()
                .child(
                    Checkbox::new(
                        "visit-history",
                        "Remember opened files",
                        self.preferences.visit_history == arke_protocol::HistoryMode::Remember,
                    )
                    .on_toggle(move |on, window, cx| toggle(&on, window, cx)),
                )
                .child(
                    Button::new("forget-visits", "Clear history").on_click(cx.listener(
                        |this, _, _, cx| {
                            let remote = Rc::clone(&this.remote);
                            cx.spawn(async move |this, cx| {
                                let reply = remote.execute(Command::ForgetVisits).await;
                                let _ = this.update(cx, |this, cx| {
                                    this.message = match reply {
                                        Err(error) => error.message,
                                        _ => "Opened-file history cleared".into(),
                                    };
                                    cx.notify();
                                });
                            })
                            .detach();
                        },
                    )),
                ),
        )
    }
}
