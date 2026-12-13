//! Workspace persistence and view controls, backed by the native service.
use super::*;
use arke_protocol::{SavedTab, SavedWorkspace, SortColumn, ViewMode};

impl Browser {
    pub(super) fn tab_views(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child(
                        Button::new(("tab", i), tab.panes[0].listing.path.clone()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.tab = i;
                                this.active = 0;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        Button::new(("close-tab", i), "×")
                            .disabled(self.tabs.len() == 1)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab(i, window, cx);
                            })),
                    )
            })
            .collect()
    }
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
    fn history_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new(
                    "visit-history",
                    if self.preferences.visit_history == arke_protocol::HistoryMode::Remember {
                        "Remember opened files: on"
                    } else {
                        "Remember opened files: off"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preferences.visit_history =
                        if this.preferences.visit_history == arke_protocol::HistoryMode::Remember {
                            arke_protocol::HistoryMode::Disabled
                        } else {
                            arke_protocol::HistoryMode::Remember
                        };
                    this.save_state(cx);
                    cx.notify();
                })),
            )
            .child(
                Button::new("forget-visits", "Clear opened-file history").on_click(cx.listener(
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
            )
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
    fn change_view(&mut self, cx: &mut Context<Self>) {
        for pane in 0..2 {
            self.load(self.tab, pane, cx);
        }
        self.save_state(cx);
        cx.notify();
    }

    fn mode_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        div().flex().flex_wrap().gap_1().children(
            [
                ViewMode::Details,
                ViewMode::Icons,
                ViewMode::Photos,
                ViewMode::Columns,
            ]
            .into_iter()
            .map(|mode| {
                Button::new(format!("view-{mode:?}"), format!("{mode:?}"))
                    .disabled(mode == self.preferences.view.mode)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preferences.view.mode = mode;
                        this.change_view(cx);
                    }))
            }),
        )
    }

    fn sort_controls(cx: &mut Context<Self>) -> gpui::Div {
        div().flex().flex_wrap().gap_1().children(
            [
                SortColumn::Name,
                SortColumn::Modified,
                SortColumn::Type,
                SortColumn::Size,
                SortColumn::Created,
                SortColumn::Extension,
                SortColumn::Attributes,
                SortColumn::Dimensions,
            ]
            .into_iter()
            .map(|sort| {
                Button::new(format!("sort-{sort:?}"), format!("Sort: {sort:?}")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.preferences.view.sort == sort {
                            this.preferences.view.ascending = !this.preferences.view.ascending;
                        } else {
                            this.preferences.view.sort = sort;
                            this.preferences.view.ascending = matches!(
                                sort,
                                SortColumn::Name
                                    | SortColumn::Type
                                    | SortColumn::Extension
                                    | SortColumn::Attributes
                            );
                        }
                        this.change_view(cx);
                    }),
                )
            }),
        )
    }

    fn workspace_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new(
                    "hidden",
                    if self.preferences.view.hidden {
                        "Hide hidden files"
                    } else {
                        "Show hidden files"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preferences.view.hidden = !this.preferences.view.hidden;
                    this.change_view(cx);
                })),
            )
            .child(
                Button::new("favorite", "Favorite this folder").on_click(cx.listener(
                    |this, _, _, cx| {
                        let path = this.tabs[this.tab].panes[this.active].listing.path.clone();
                        if !this.preferences.favorites.contains(&path) {
                            this.preferences.favorites.push(path);
                        }
                        this.save_state(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                Button::new("save-workspace", "Save workspace")
                    .on_click(cx.listener(|this, _, _, cx| this.workspace_save(cx))),
            )
            .child(
                Button::new("indexed", "Indexed search").on_click(cx.listener(|this, _, _, cx| {
                    this.indexed = !this.indexed;
                    this.load(this.tab, this.active, cx);
                    cx.notify();
                })),
            )
            .child(
                Button::new("rebuild-index", "Rebuild index").on_click(cx.listener(
                    |this, _, _, cx| {
                        let remote = Rc::clone(&this.remote);
                        cx.spawn(async move |_, _| {
                            let _ = remote.execute(Command::RebuildIndex).await;
                        })
                        .detach();
                    },
                )),
            )
    }
    fn recent_searches(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(
                self.preferences
                    .history
                    .iter()
                    .take(12)
                    .enumerate()
                    .map(|(index, query)| {
                        let query = query.clone();
                        Button::new(("recent-search", index), query.clone()).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.tabs[this.tab].panes[this.active]
                                    .search_input
                                    .update(cx, |input, cx| input.set_text(query.clone(), cx));
                                this.load(this.tab, this.active, cx);
                            },
                        ))
                    }),
            )
            .when(!self.preferences.history.is_empty(), |view| {
                view.child(
                    Button::new("clear-searches", "Clear recent searches").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.preferences.history.clear();
                            this.save_state(cx);
                            cx.notify();
                        },
                    )),
                )
            })
    }
    pub(super) fn view_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let favorites = self.preferences.favorites.clone();
        let workspaces = self.preferences.workspaces.clone();
        div()
            .id("view-panel")
            .max_h(px(300.))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_3()
            .border_b_1()
            .border_color(theme::line())
            .child(self.mode_controls(cx))
            .child(Self::sort_controls(cx))
            .child(self.workspace_controls(cx))
            .child(self.recent_searches(cx))
            .child(
                div()
                    .flex()
                    .gap_1()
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
                            .on_click(
                                cx.listener(|this, _, window, cx| this.reopen_tab(window, cx)),
                            ),
                    ),
            )
            .child(div().flex().flex_wrap().gap_1().children(
                favorites.into_iter().enumerate().map(|(index, path)| {
                    Button::new(("favorite", index), path.clone()).on_click(
                        cx.listener(move |this, _, _, cx| this.navigate(path.clone(), true, cx)),
                    )
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(
                        workspaces
                            .into_iter()
                            .enumerate()
                            .map(|(index, workspace)| {
                                Button::new(("workspace", index), workspace.name).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.restore_tabs(workspace.tabs.clone(), window, cx);
                                        this.save_state(cx);
                                    }),
                                )
                            }),
                    ),
            )
            .child(self.history_controls(cx))
            .when_some(self.index_status.as_ref(), |view, status| {
                view.child(format!(
                    "Index: {} searchable · {} scanned{}{}{}",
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
                ))
            })
    }
}
