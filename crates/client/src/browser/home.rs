//! The Home page: favorites as cards, the places to start from (this server and the saved
//! connections), and the folders and files visited last. It takes a pane's place, at the path
//! [`HOME`], so it has its tab, its history and its spot in the path bar like any folder.
use super::*;

/// Where a pane shows the Home page instead of a folder.
pub(super) const HOME: &str = "home:";

/// Recent items listed: enough to find today's work, few enough to stay a list.
const RECENT_SHOWN: u32 = 24;

impl Browser {
    /// Asks the service for the recent visits the Home page lists.
    pub(super) fn load_recent(&self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote
                .execute(Command::RecentVisits {
                    limit: RECENT_SHOWN,
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match reply {
                    Ok(Reply::Visits(visits)) => {
                        this.recent = Some(visits);
                        this.message.clear();
                    }
                    Ok(_) => this.message = "Unexpected service response".into(),
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn home_heading(title: &'static str, detail: Option<gpui::AnyElement>) -> gpui::Div {
        div()
            .mt(theme::s_24())
            .mb(theme::s_8())
            .flex()
            .items_center()
            .justify_between()
            .child(theme::type_page_section(div()).child(title))
            .children(detail)
    }

    /// A large card: an icon, a name and what it is under it.
    fn home_card(
        id: impl Into<gpui::ElementId>,
        icon: gpui::Div,
        name: String,
        detail: String,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .w(px(220.))
            .h(px(68.))
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .rounded(theme::r_8())
            .bg(theme::card())
            .border_1()
            .border_color(theme::line())
            .cursor_pointer()
            .hover(|card| card.bg(theme::wash()).border_color(theme::line_strong()))
            .child(icon.flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .child(
                        div()
                            .text_size(theme::fs_14())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        theme::type_caption(div())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(detail),
                    ),
            )
    }

    fn place_glyph(icon: Icon) -> gpui::Div {
        let color = theme::place_tint(icon).map_or_else(theme::signal, |(line, _)| line);
        div().child(svg().size(px(28.)).path(icon.path()).text_color(color))
    }

    fn home_favorites(&self, cx: &mut Context<Self>) -> gpui::Div {
        let cards = self
            .preferences
            .favorites
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let target = path.clone();
                Self::home_card(
                    ("home-favorite", i),
                    chrome::kind_icon(arke_types::FileKind::Folder, px(32.)),
                    self.folder_name(path),
                    path.clone(),
                )
                .tooltip(chrome::tip(path.clone()))
                .map(|card| Self::favorite_dnd(card, i, path, cx))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.navigate(target.clone(), true, cx)),
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let body = if cards.is_empty() {
            theme::type_detail(div())
                .child("Folders added to Favorites show here. Use + beside Favorites, or right-click a folder.")
        } else {
            div().flex().flex_wrap().gap(theme::s_8()).children(cards)
        };
        div()
            .child(Self::home_heading("Favorites", None))
            .child(body)
    }

    fn home_places(&self, cx: &mut Context<Self>) -> gpui::Div {
        let server = Self::home_card(
            "home-server",
            Self::place_glyph(Icon::Drive),
            "This server".into(),
            "All shared files".into(),
        )
        .on_click(cx.listener(|this, _, _, cx| this.navigate("/".into(), true, cx)));
        let mut remotes = self.remote_names.iter().collect::<Vec<_>>();
        remotes.sort_by(|a, b| a.1.cmp(b.1));
        let remotes = remotes.into_iter().map(|(root, label)| {
            let target = format!("remote://{root}/");
            Self::home_card(
                gpui::SharedString::from(format!("home-remote-{root}")),
                Self::place_glyph(Icon::NetDrive),
                label.clone(),
                "Saved connection".into(),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.navigate(target.clone(), true, cx)))
        });
        let add = Self::home_card(
            "home-connect",
            Self::place_glyph(Icon::Plus),
            "Connect…".into(),
            "SFTP, WebDAV, SMB, S3".into(),
        )
        .on_click(cx.listener(|this, _, window, cx| this.show_connections(window, cx)));
        div().child(Self::home_heading("Places", None)).child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::s_8())
                .child(server)
                .children(remotes)
                .child(add),
        )
    }

    fn recent_row(
        index: usize,
        visit: &arke_protocol::RecentVisit,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let name = chrome::leaf(&visit.path);
        let reveal = name.clone();
        let folder = parent(&visit.path);
        let where_ = if folder == "/" {
            "This server".to_owned()
        } else {
            folder.clone()
        };
        let path = visit.path.clone();
        let is_dir = visit.is_dir;
        #[expect(clippy::cast_possible_wrap, reason = "Unix seconds fit an i64")]
        let when = chrome::format_time(visit.last as i64);
        div()
            .id(("home-recent", index))
            .h(px(44.))
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .rounded(theme::r_8())
            .cursor_pointer()
            .hover(|row| row.bg(theme::wash()))
            .child(chrome::kind_icon(visit.kind, px(24.)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(theme::fs_13())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        theme::type_caption(div())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(where_),
                    ),
            )
            .child(theme::type_detail(div()).flex_none().child(when))
            .tooltip(chrome::tip(visit.path.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_dir {
                    this.navigate(path.clone(), true, cx);
                } else {
                    this.open_file(path.clone(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    // Go to where it is, with it picked, to act on it there.
                    if !is_dir {
                        this.navigate(folder.clone(), true, cx);
                        this.tabs[this.tab].panes[this.active].reveal = Some(reveal.clone());
                    }
                    cx.stop_propagation();
                }),
            )
    }

    fn home_recent(&self, cx: &mut Context<Self>) -> gpui::Div {
        let remember = self.preferences.visit_history == arke_protocol::HistoryMode::Remember;
        let clear = (remember && self.recent.as_ref().is_some_and(|r| !r.is_empty())).then(|| {
            Button::new("home-forget", "Clear")
                .on_click(cx.listener(|this, _, _, cx| {
                    let remote = Rc::clone(&this.remote);
                    cx.spawn(async move |this, cx| {
                        let reply = remote.execute(Command::ForgetVisits).await;
                        let _ = this.update(cx, |this, cx| {
                            match reply {
                                Err(error) => this.message = error.message,
                                Ok(_) => this.recent = Some(Vec::new()),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }))
                .into_any_element()
        });
        let body = match self.recent.as_deref() {
            _ if !remember => theme::type_detail(div())
                .child("Recent folders and files are not remembered. Turn on “Remember opened files” in View settings.")
                .into_any_element(),
            None => theme::type_detail(div()).child("Loading…").into_any_element(),
            Some([]) => theme::type_detail(div())
                .child("Folders you visit and files you open show here.")
                .into_any_element(),
            Some(visits) => div()
                .flex()
                .flex_col()
                .children(
                    visits
                        .iter()
                        .enumerate()
                        .map(|(i, visit)| Self::recent_row(i, visit, cx)),
                )
                .into_any_element(),
        };
        div().child(Self::home_heading("Recent", clear)).child(body)
    }

    /// The Home page, in place of a pane's folder.
    pub(super) fn home_view(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(("home", index))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .max_w(px(960.))
                    .px(theme::s_24())
                    .pt(theme::s_8())
                    .pb(theme::s_24())
                    .child(theme::type_page_title(div()).child("Home"))
                    .child(self.home_favorites(cx))
                    .child(self.home_places(cx))
                    .child(self.home_recent(cx)),
            )
    }
}
