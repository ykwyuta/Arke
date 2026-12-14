//! The window's chrome, laid out as the desktop app's: a sidebar of places and tabs on the
//! window's frame, a top bar with the search box, and the folder on a rounded sheet of paper with
//! its path bar, an icon toolbar, the column header, the rows and a status line.
use super::*;
use arke_types::FileKind;
use arke_ui::components::{IconButton, IconButtonSize, search_frame};
use gpui::{AnyView, App, FontWeight, SharedString};

/// A tooltip: plain text on a card, as the desktop app's.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(theme::s_8())
            .py(theme::s_4())
            .rounded(theme::r_4())
            .bg(theme::card())
            .border_1()
            .border_color(theme::line())
            .text_size(theme::fs_12())
            .text_color(theme::text())
            .font_family(theme::default_ui_font())
            .child(self.0.clone())
    }
}

/// A tooltip builder showing `text`.
pub(super) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// An icon button with its name as tooltip.
pub(super) fn tool(id: impl Into<gpui::ElementId>, icon: Icon, label: &'static str) -> IconButton {
    IconButton::new(id, icon, label).tooltip(tip(label))
}

/// Layered kind icon: folders are two amber layers, files are white paper with an outline and a
/// colored glyph (the desktop list's small icons).
pub(super) fn kind_icon(kind: FileKind, size: gpui::Pixels) -> gpui::Div {
    let layer = |icon: Icon, color: gpui::Rgba| {
        svg()
            .absolute()
            .top_0()
            .left_0()
            .size(size)
            .path(icon.path())
            .text_color(color)
    };
    let base = div().relative().size(size).flex_none();
    if kind == FileKind::Folder {
        let (back, front) = theme::folder_colors();
        return base
            .child(layer(Icon::FolderBack, back))
            .child(layer(Icon::FolderFront, front));
    }
    let glyph = theme::file_glyph(kind);
    let (fill, line) = match glyph {
        Some((_, color)) => theme::small_page_colors(color),
        None => theme::page_colors(),
    };
    let big = size * GLYPH_ZOOM;
    base.child(layer(Icon::PageFill, fill))
        .child(layer(Icon::PageLine, line))
        .children(glyph.map(|(icon, color)| {
            svg()
                .absolute()
                .left(size * (-(GLYPH_ZOOM - 1.) * 0.5))
                .top(size * (-(GLYPH_ZOOM - 1.) * (9.8 / 16.)))
                .size(big)
                .path(icon.path())
                .text_color(color)
        }))
}

/// How much a small icon's glyph is enlarged, around its center at about (8, 9.8) on the 16-unit
/// canvas, so it reads at list size.
const GLYPH_ZOOM: f32 = 1.25;

/// A size as the desktop app writes it: bytes below 1 KB, then one decimal below 10.
pub(crate) fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "a size shown with one decimal")]
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if value < 10. {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// A modification time in the browser's time zone: "Today 17:40", "Yesterday 09:03", else the
/// date and time.
pub(super) fn format_time(seconds: i64) -> String {
    #[expect(
        clippy::cast_precision_loss,
        reason = "milliseconds since 1970 fit an f64"
    )]
    let date = js_sys::Date::new(&JsValue::from_f64(seconds as f64 * 1000.));
    let now = js_sys::Date::new_0();
    let day = |d: &js_sys::Date| (d.get_full_year(), d.get_month(), d.get_date());
    let yesterday = js_sys::Date::new(&JsValue::from_f64(now.get_time() - 86_400_000.));
    let time = format!("{:02}:{:02}", date.get_hours(), date.get_minutes());
    if day(&date) == day(&now) {
        format!("Today {time}")
    } else if day(&date) == day(&yesterday) {
        format!("Yesterday {time}")
    } else {
        format!(
            "{}/{:02}/{:02} {time}",
            date.get_full_year(),
            date.get_month() + 1,
            date.get_date()
        )
    }
}

/// The Type column, named as Windows names the common types; others by their extension.
pub(super) fn type_label(entry: &Entry) -> String {
    if entry.directory {
        return "Folder".into();
    }
    let ext = entry
        .name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.is_empty() && ext.len() <= 8);
    let Some(ext) = ext else {
        return "File".into();
    };
    let known = match ext.as_str() {
        "doc" | "docx" => "Microsoft Word Document",
        "xls" | "xlsx" => "Microsoft Excel Worksheet",
        "ppt" | "pptx" => "Microsoft PowerPoint Presentation",
        "pdf" => "PDF Document",
        "txt" | "log" => "Text Document",
        "zip" => "Compressed (zipped) Folder",
        "json" => "JSON Source File",
        "html" | "htm" => "HTML Document",
        "csv" => "CSV File",
        "exe" => "Application",
        "lnk" => "Shortcut",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let upper = ext.to_uppercase();
    match entry.category {
        FileKind::Image => format!("{upper} Image"),
        FileKind::Archive => format!("{upper} Archive"),
        _ => format!("{upper} File"),
    }
}

/// The last part of a path, for a tab's or a place's name.
pub(super) fn leaf(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("remote://") {
        return rest
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(rest)
            .to_owned();
    }
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("This server")
        .to_owned()
}

impl Browser {
    /// A row of the sidebar: an icon, a name, and it lights up when it is where the pane is.
    fn side_row(
        id: impl Into<gpui::ElementId>,
        icon: gpui::Div,
        name: String,
        here: bool,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .h(theme::h_row_side())
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .when(here, |row| row.bg(theme::here_fill()))
            .when(!here, |row| row.hover(|row| row.bg(theme::wash())))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(name),
            )
    }

    fn place_icon(icon: Icon) -> gpui::Div {
        let color = theme::place_tint(icon).map_or_else(theme::text_muted, |(line, _)| line);
        div().child(
            svg()
                .size(theme::icon())
                .path(icon.path())
                .text_color(color),
        )
    }

    fn section(title: &'static str, buttons: Vec<gpui::AnyElement>) -> gpui::Div {
        div()
            .mt(theme::s_12())
            .h(theme::h_ctl_xs())
            .px(theme::s_8())
            .flex()
            .items_center()
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().child(title))
            .children(buttons)
    }

    fn sidebar_nav(cx: &mut Context<Self>) -> gpui::Div {
        div()
            .h(theme::h_bar())
            .flex()
            .items_center()
            .gap(theme::s_2())
            .px(theme::s_4())
            .child(
                div()
                    .px(theme::s_8())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Arke"),
            )
            .child(div().flex_1())
            .child(
                tool("nav-back", Icon::ArrowLeft, "Back (Alt+Left)")
                    .on_click(cx.listener(|this, _, _, cx| this.history(-1, cx))),
            )
            .child(
                tool("nav-forward", Icon::ArrowRight, "Forward (Alt+Right)")
                    .on_click(cx.listener(|this, _, _, cx| this.history(1, cx))),
            )
            .child(
                tool("nav-refresh", Icon::Refresh, "Refresh (F5)")
                    .on_click(cx.listener(|this, _, _, cx| this.load(this.tab, this.active, cx))),
            )
    }

    fn sidebar_foot(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(theme::s_2())
            .pb(theme::s_8())
            .child(
                Self::side_row(
                    "foot-terminal",
                    Self::place_icon(Icon::Terminal),
                    "Terminal".into(),
                    self.terminal.as_ref().is_some_and(|dock| dock.shown),
                )
                .tooltip(tip("Terminal (Ctrl+`)"))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
            )
            .child(
                Self::side_row(
                    "foot-settings",
                    Self::place_icon(Icon::Settings),
                    "Settings".into(),
                    self.panel == Some(Panel::View),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.panel = (this.panel != Some(Panel::View)).then_some(Panel::View);
                    cx.notify();
                })),
            )
    }

    /// The Tabs section: a row per tab, and the button adding one.
    fn sidebar_tabs(&self, cx: &mut Context<Self>) -> (Vec<gpui::Stateful<gpui::Div>>, IconButton) {
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let active = i == self.tab;
                Self::side_row(
                    ("side-tab", i),
                    if tab.panes[0].listing.path == super::HOME {
                        Self::place_icon(Icon::KfHome)
                    } else {
                        kind_icon(FileKind::Folder, theme::icon())
                    },
                    self.folder_name(&tab.panes[0].listing.path),
                    active,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.switch_tab(i, cx)))
                .when(self.tabs.len() > 1, |row| {
                    row.child(
                        IconButton::new(("side-tab-close", i), Icon::Close, "Close tab")
                            .size(IconButtonSize::Small)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab(i, window, cx);
                                cx.stop_propagation();
                            })),
                    )
                })
            })
            .collect();
        let add_tab = IconButton::new("tab-add", Icon::Plus, "New tab")
            .size(IconButtonSize::Compact)
            .tooltip(tip("New tab (Ctrl+T)"))
            .on_click(cx.listener(|this, _, window, cx| this.add_tab(window, cx)));
        (tabs, add_tab)
    }

    /// The sidebar: navigation, places, favorites, connections, tabs and the settings at the foot.
    /// The Places section's rows: this server, connections, the shelf and the recycle bin.
    fn sidebar_places(&self, here: &str, cx: &mut Context<Self>) -> [gpui::Stateful<gpui::Div>; 4] {
        let server = Self::side_row(
            "place-server",
            Self::place_icon(Icon::Drive),
            "This server".into(),
            here == "/",
        )
        .on_click(cx.listener(|this, _, _, cx| this.navigate("/".into(), true, cx)));
        let connections = Self::side_row(
            "place-network",
            Self::place_icon(Icon::NetDrive),
            "Connections".into(),
            self.connections.is_some(),
        )
        .on_click(cx.listener(|this, _, window, cx| this.show_connections(window, cx)));
        let recycle_row = Self::side_row(
            "place-recycle-bin",
            Self::place_icon(Icon::Trash),
            "Recycle Bin".into(),
            self.panel == Some(Panel::RecycleBin),
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_recycle_bin(cx)));
        let shelf_row = Self::side_row(
            "place-shelf",
            Self::place_icon(Icon::Shelf),
            format!("Shelf ({})", self.preferences.shelf.len()),
            self.panel == Some(Panel::Shelf),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.panel = (this.panel != Some(Panel::Shelf)).then_some(Panel::Shelf);
            cx.notify();
        }));
        [server, connections, shelf_row, recycle_row]
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let here = self.tabs[self.tab].panes[self.active].listing.path.clone();
        let nav = Self::sidebar_nav(cx);
        let foot = self.sidebar_foot(cx);
        let (tabs, add_tab) = self.sidebar_tabs(cx);
        let home = Self::side_row(
            "place-home",
            Self::place_icon(Icon::KfHome),
            "Home".into(),
            here == super::HOME,
        )
        .on_click(cx.listener(|this, _, _, cx| this.navigate(super::HOME.into(), true, cx)));
        let favorites = self
            .preferences
            .favorites
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let target = path.clone();
                Self::side_row(
                    ("favorite", i),
                    kind_icon(FileKind::Folder, theme::icon()),
                    leaf(path),
                    here == *path,
                )
                .tooltip(tip(path.clone()))
                .map(|row| Self::favorite_dnd(row, i, path, cx))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.navigate(target.clone(), true, cx)),
                )
            })
            .collect::<Vec<_>>();
        let add_favorite = IconButton::new("favorite-add", Icon::Plus, "Add this folder")
            .size(IconButtonSize::Compact)
            .tooltip(tip("Add this folder to Favorites"))
            .on_click(cx.listener(|this, _, _, cx| {
                let path = this.tabs[this.tab].panes[this.active].listing.path.clone();
                if !this.preferences.favorites.contains(&path) {
                    this.preferences.favorites.push(path);
                    this.save_state(cx);
                    cx.notify();
                }
            }));
        div()
            .id("sidebar")
            .w(theme::sidebar_full_width())
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .px(theme::s_8())
            .child(nav)
            .child(
                div()
                    .id("sidebar-places")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .child(home)
                    .child(Self::section(
                        "Favorites",
                        vec![add_favorite.into_any_element()],
                    ))
                    .children(favorites)
                    .child(Self::section("Places", vec![]))
                    .children(self.sidebar_places(&here, cx))
                    .child(Self::section("Tabs", vec![add_tab.into_any_element()]))
                    .children(tabs),
            )
            .child(foot)
    }

    fn close_drawer(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drawer = Drawer::Closed;
        cx.notify();
    }

    /// The sidebar of a narrow window, over the files behind a scrim; any click in it or on the
    /// scrim puts it away.
    pub(super) fn drawer_view(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .bg(theme::frame())
                    .border_r_1()
                    .border_color(theme::line())
                    .shadow_lg()
                    .on_mouse_up(gpui::MouseButton::Left, cx.listener(Self::close_drawer))
                    .child(self.sidebar(cx)),
            )
            .child(
                div()
                    .id("drawer-scrim")
                    .flex_1()
                    .h_full()
                    .bg(gpui::black().opacity(0.3))
                    .on_mouse_up(gpui::MouseButton::Left, cx.listener(Self::close_drawer)),
            )
    }

    /// The top bar over the paper: the search box of the active pane, and the theme switch.
    pub(super) fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let pane = &self.tabs[self.tab].panes[self.active];
        let input = pane.search_input.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let typed = !input.read(cx).text().is_empty();
        let recursive = pane.recursive;
        let narrow = window.bounds().size.width < px(800.);
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_8())
            .when(narrow, |bar| {
                bar.child(
                    tool("drawer", Icon::Sidebar, "Places, tabs and settings").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.drawer = Drawer::Open;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    tool("narrow-back", Icon::ArrowLeft, "Back")
                        .on_click(cx.listener(|this, _, _, cx| this.history(-1, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                search_frame(focused, typed)
                    .w(px(520.))
                    .max_w_full()
                    .child(
                        svg()
                            .size(theme::icon())
                            .path(Icon::Search.path())
                            .text_color(theme::text_muted()),
                    )
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .when(typed, |frame| {
                        frame.child(
                            IconButton::new("search-clear", Icon::Close, "Clear search")
                                .size(IconButtonSize::Small)
                                .on_click(move |_, _, cx| {
                                    input.update(cx, |input, cx| input.set_text("", cx));
                                }),
                        )
                    }),
            )
            .child(
                tool("search-scope", Icon::Subfolders, "Search subfolders too")
                    .selected(recursive)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let pane = &mut this.tabs[this.tab].panes[this.active];
                        pane.recursive = !pane.recursive;
                        this.load(this.tab, this.active, cx);
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                tool("theme", Icon::Theme, "Light or dark theme").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dark = !this.dark;
                        theme::set_dark(this.dark);
                        this.save_state(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                tool("source", Icon::External, "Source code").on_click(|_, _, _| {
                    if let Some(window) = web_sys::window() {
                        let source = option_env!("ARKE_WEB_SOURCE_URL")
                            .unwrap_or("https://github.com/ykwyuta/Arke/tree/feat/web-interface");
                        let _ = window.open_with_url_and_target(source, "_blank");
                    }
                }),
            )
    }

    /// A pane's path bar: up, the path as clickable folders (or the path box while editing it).
    fn path_bar(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let pane = &self.tabs[self.tab].panes[index];
        let path = pane.listing.path.clone();
        let editing =
            pane.editing_path || pane.path_input.read(cx).focus_handle(cx).is_focused(window);
        let mut crumbs: Vec<(String, String)> = vec![];
        if let Some(rest) = path.strip_prefix("remote://") {
            let mut so_far = String::from("remote://");
            for part in rest.split('/').filter(|p| !p.is_empty()) {
                so_far.push_str(part);
                so_far.push('/');
                crumbs.push((self.folder_name(&so_far), so_far.clone()));
            }
        } else if path == super::HOME {
            crumbs.push(("Home".into(), path));
        } else {
            crumbs.push(("This server".into(), "/".into()));
            let mut so_far = String::new();
            for part in path.split('/').filter(|p| !p.is_empty()) {
                so_far.push('/');
                so_far.push_str(part);
                crumbs.push((part.to_owned(), so_far.clone()));
            }
        }
        let last = crumbs.len().saturating_sub(1);
        let frame = div()
            .id(("path-bar", index))
            .flex_1()
            .min_w_0()
            .h(theme::h_ctl())
            .px(theme::s_4())
            .flex()
            .items_center()
            .gap(theme::s_2())
            .rounded(theme::r_8())
            .bg(theme::wash())
            .border_1()
            .border_color(if editing {
                theme::signal_line()
            } else {
                theme::clear()
            })
            .overflow_hidden();
        if editing {
            return div()
                .flex_1()
                .min_w_0()
                .child(frame.px(theme::s_8()).child(pane.path_input.clone()));
        }
        let segments = crumbs
            .into_iter()
            .enumerate()
            .flat_map(|(i, (name, target))| {
                let chevron = (i > 0).then(|| {
                    svg()
                        .flex_none()
                        .size(theme::icon_sm())
                        .path(Icon::ChevronRight.path())
                        .text_color(theme::text_subtle())
                        .into_any_element()
                });
                let crumb = div()
                    .id(("crumb", index * 1000 + i))
                    .flex_none()
                    .px(theme::s_6())
                    .h(theme::h_ctl_xs())
                    .flex()
                    .items_center()
                    .rounded(theme::r_4())
                    .cursor_pointer()
                    .hover(|c| c.bg(theme::wash_strong()))
                    .when(i == last, |c| c.font_weight(FontWeight::SEMIBOLD))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = index;
                        this.navigate(target.clone(), true, cx);
                        cx.stop_propagation();
                    }))
                    .into_any_element();
                chevron.into_iter().chain(std::iter::once(crumb))
            });
        div().flex_1().min_w_0().child(
            frame
                .cursor_text()
                .children(segments)
                .child(div().flex_1().h_full())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.active = index;
                    let pane = &mut this.tabs[this.tab].panes[index];
                    pane.editing_path = true;
                    let input = pane.path_input.clone();
                    let path = pane.listing.path.clone();
                    input.update(cx, |input, cx| {
                        input.set_text(path, cx);
                        input.select_all_text(cx);
                    });
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                    cx.notify();
                })),
        )
    }

    fn pane_actions(
        &self,
        index: usize,
        active: bool,
        count: usize,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let home = self.tabs[self.tab].panes[index].listing.path == super::HOME;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_2())
            .child(
                tool(("mkdir", index), Icon::FolderPlus, "New folder")
                    .disabled(home)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = index;
                        this.prompt("mkdir", cx);
                    })),
            )
            .child(
                tool(("upload", index), Icon::ArrowUp, "Upload files here")
                    .disabled(home || self.upload_picker.is_none())
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.active = index;
                        if let Some(picker) = &this.upload_picker {
                            picker.input.click();
                        }
                    })),
            )
            .child(
                tool(("download", index), Icon::ArrowUp, "Download")
                    .turn(std::f32::consts::PI)
                    .disabled(!active || count == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.download();
                        cx.notify();
                    })),
            )
            .child(bar_divider())
            .child(
                tool(("cut", index), Icon::Cut, "Cut (Ctrl+X)")
                    .disabled(!active || count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(true, cx))),
            )
            .child(
                tool(("copy", index), Icon::Copy, "Copy (Ctrl+C)")
                    .disabled(!active || count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(false, cx))),
            )
            .child(
                tool(("paste", index), Icon::Paste, "Paste (Ctrl+V)")
                    .disabled(self.clipboard.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = index;
                        this.paste(cx);
                    })),
            )
            .child(
                tool(("rename", index), Icon::Rename, "Rename (F2)")
                    .disabled(!active || count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.prompt("rename", cx))),
            )
            .child(
                tool(
                    ("recycle", index),
                    Icon::Trash,
                    if remote {
                        "Delete"
                    } else {
                        "Move to the recycle bin"
                    },
                )
                .danger(true)
                .disabled(!active || count == 0)
                .on_click(cx.listener(|this, _, _, cx| this.recycle(cx))),
            )
    }

    fn pane_views(
        &self,
        index: usize,
        active: bool,
        count: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mode = self.preferences.view.mode;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_2())
            .children(
                [
                    (ViewModeIcon::Details, Icon::ViewList, "Details"),
                    (ViewModeIcon::Icons, Icon::ViewGrid, "Icons"),
                    (ViewModeIcon::Columns, Icon::ViewColumns, "Columns"),
                    (ViewModeIcon::Photos, Icon::ViewPhotos, "Photos"),
                ]
                .into_iter()
                .map(|(view, icon, label)| {
                    let wanted = view.mode();
                    tool(("view", index * 10 + view as usize), icon, label)
                        .selected(mode == wanted)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.preferences.view.mode = wanted;
                            this.change_view(cx);
                        }))
                }),
            )
            .child(bar_divider())
            .child(
                tool(("quick-look", index), Icon::Preview, "Quick Look (Space)")
                    .selected(self.preview.is_some())
                    .disabled(!active || (count != 1 && self.preview.is_none()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.preview.is_some() {
                            this.close_preview(cx);
                        } else {
                            this.preview_selected(cx);
                        }
                    })),
            )
            .child(
                tool(("split", index), Icon::Split, "Split view")
                    .selected(self.tabs[self.tab].split)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tabs[this.tab].split = !this.tabs[this.tab].split;
                        this.active = 0;
                        this.save_state(cx);
                        cx.notify();
                    })),
            )
            .child(
                tool(("more", index), Icon::More, "Tools, jobs and properties")
                    .selected(self.panel == Some(Panel::Tools))
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        this.menu_at = event.position();
                        this.panel = (this.panel != Some(Panel::Tools)).then_some(Panel::Tools);
                        cx.notify();
                    })),
            )
    }

    /// A pane's bar: up, the path bar, then the file actions and the views as icons.
    pub(super) fn pane_bar(
        &self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let pane = &self.tabs[self.tab].panes[index];
        let count = pane.selected.len();
        let remote = pane.listing.path.starts_with("remote://");
        let active = index == self.active;
        let narrow = window.bounds().size.width < px(800.);
        let actions = self.pane_actions(index, active, count, remote, cx);
        let views = self.pane_views(index, active, count, cx);
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_8())
            .py(theme::s_8())
            .child(
                tool(("up", index), Icon::ArrowUp, "Up (Alt+Up)").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.active = index;
                        let path = parent(&this.tabs[this.tab].panes[index].listing.path);
                        this.navigate(path, true, cx);
                    },
                )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .flex()
                    .child(self.path_bar(index, window, cx)),
            )
            .child(actions)
            .when(!narrow, |bar| bar.child(bar_divider()))
            .child(views)
    }

    /// The column header of the details view; a click sorts by the column.
    pub(super) fn column_header(&self, cx: &mut Context<Self>) -> gpui::Div {
        use arke_protocol::SortColumn;
        let view = &self.preferences.view;
        let column = |id: &'static str,
                      name: &'static str,
                      sort: SortColumn,
                      width: Option<gpui::Pixels>,
                      right: bool| {
            let arrow = (view.sort == sort).then(|| {
                svg()
                    .size(theme::icon_sm())
                    .path(Icon::ArrowUp.path())
                    .text_color(theme::text_muted())
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(
                        if view.ascending {
                            0.
                        } else {
                            std::f32::consts::PI
                        },
                    )))
            });
            div()
                .id(id)
                .h_full()
                .flex()
                .items_center()
                .gap(theme::s_4())
                .px(theme::s_8())
                .when(right, gpui::Styled::justify_end)
                .map(|c| match width {
                    Some(w) => c.w(w).flex_none(),
                    None => name_column(c),
                })
                .rounded(theme::r_4())
                .cursor_pointer()
                .hover(|c| c.bg(theme::wash()))
                .when(view.sort == sort, |c| c.text_color(theme::text()))
                .child(name)
                .children(arrow)
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(sort, cx)))
        };
        div()
            .flex()
            .flex_none()
            .h(theme::h_header())
            .mx(theme::list_inset())
            .pl(theme::s_8() + theme::icon())
            .border_b_1()
            .border_color(theme::line())
            .text_size(theme::fs_13())
            .text_color(theme::text_muted())
            .child(column("col-name", "Name", SortColumn::Name, None, false))
            .when(!self.compact(), |header| {
                header.child(column(
                    "col-modified",
                    "Date modified",
                    SortColumn::Modified,
                    Some(theme::col_modified()),
                    false,
                ))
            })
            .child(column(
                "col-size",
                "Size",
                SortColumn::Size,
                Some(theme::col_size()),
                true,
            ))
            .when(!self.compact(), |header| {
                header.child(column(
                    "col-type",
                    "Type",
                    SortColumn::Type,
                    Some(theme::col_type()),
                    false,
                ))
            })
            .child(div().flex_1())
    }

    /// Sorts by `sort`, or turns the order around when already sorted by it.
    pub(super) fn sort_by(&mut self, sort: arke_protocol::SortColumn, cx: &mut Context<Self>) {
        use arke_protocol::SortColumn;
        if self.preferences.view.sort == sort {
            self.preferences.view.ascending = !self.preferences.view.ascending;
        } else {
            self.preferences.view.sort = sort;
            self.preferences.view.ascending = matches!(
                sort,
                SortColumn::Name
                    | SortColumn::Type
                    | SortColumn::Extension
                    | SortColumn::Attributes
            );
        }
        self.change_view(cx);
    }

    /// The status line under the list: how many items, and what is selected.
    pub(super) fn status_line(&self, index: usize) -> gpui::Div {
        let pane = &self.tabs[self.tab].panes[index];
        let entries = &pane.listing.entries;
        let count = entries.len();
        let selected: Vec<&Entry> = entries
            .iter()
            .filter(|entry| pane.selected.contains(&entry.path))
            .collect();
        let items = if count == 1 {
            "1 item".to_owned()
        } else {
            format!("{count} items")
        };
        let chosen = match selected.len() {
            0 => String::new(),
            n => {
                let bytes: u64 = selected
                    .iter()
                    .filter(|e| !e.directory)
                    .map(|e| e.size)
                    .sum();
                let files = selected.iter().any(|e| !e.directory);
                if files {
                    format!("{n} selected · {}", format_size(bytes))
                } else {
                    format!("{n} selected")
                }
            }
        };
        div()
            .flex()
            .flex_none()
            .gap(theme::s_24())
            .h(theme::h_ctl())
            .items_center()
            .px(theme::list_inset())
            .border_t_1()
            .border_color(theme::line())
            .text_size(theme::fs_13())
            .text_color(theme::text_muted())
            .child(items)
            .child(chosen)
    }
}

/// The Name column: it takes the room the others leave, up to the desktop list's widest name
/// column, and the rest of the row stays empty as there.
pub(super) fn name_column<E: Styled>(cell: E) -> E {
    cell.flex_grow(100.)
        .flex_shrink(1.)
        .flex_basis(theme::col_name())
        .min_w(px(120.))
        .max_w(theme::col_name_max())
}

/// A thin upright line between groups of a bar's buttons.
fn bar_divider() -> gpui::Div {
    div()
        .w(px(1.))
        .h(theme::s_16())
        .mx(theme::s_4())
        .bg(theme::line())
}

/// The view buttons' modes, numbered for their ids.
#[derive(Clone, Copy)]
enum ViewModeIcon {
    Details,
    Icons,
    Columns,
    Photos,
}

impl ViewModeIcon {
    fn mode(self) -> arke_protocol::ViewMode {
        match self {
            Self::Details => arke_protocol::ViewMode::Details,
            Self::Icons => arke_protocol::ViewMode::Icons,
            Self::Columns => arke_protocol::ViewMode::Columns,
            Self::Photos => arke_protocol::ViewMode::Photos,
        }
    }
}
