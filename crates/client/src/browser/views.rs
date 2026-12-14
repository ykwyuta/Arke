//! Icon/photo grids and navigable Miller columns share the existing selection and navigation.
use super::*;
use std::sync::Arc;

impl Browser {
    pub(super) fn cache_ancestors(&self, path: String, cx: &mut Context<Self>) {
        let mut paths = Vec::new();
        let mut current = path;
        loop {
            let next = parent(&current);
            if next == current {
                break;
            }
            if !self.listings.contains_key(&next) {
                paths.push(next.clone());
            }
            current = next;
        }
        let options = self.preferences.view.clone();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            for path in paths.into_iter().rev() {
                let result = remote
                    .execute(Command::Browse {
                        path,
                        query: String::new(),
                        options: options.clone(),
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.preferences.view == options
                        && let Ok(Reply::Listing(listing)) = result
                    {
                        this.listings.insert(listing.path.clone(), Rc::new(listing));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
    pub(super) fn select_column_file(
        &mut self,
        index: usize,
        item: &Entry,
        cx: &mut Context<Self>,
    ) {
        let folder = parent(&item.path);
        if self.tabs[self.tab].panes[index].listing.path == folder {
            let pane = &mut self.tabs[self.tab].panes[index];
            if let Some(row) = pane
                .listing
                .entries
                .iter()
                .position(|e| e.path == item.path)
            {
                pane.selected.select_only(&pane.listing.entries, row);
            }
        } else {
            self.navigate(folder, true, cx);
            self.tabs[self.tab].panes[index].reveal = Some(item.name.to_string());
        }
    }
    fn thumbnail(&mut self, item: &Entry, cx: &mut Context<Self>) -> Option<Arc<gpui::Image>> {
        if !matches!(
            item.category,
            arke_types::FileKind::Image | arke_types::FileKind::Pdf
        ) && !item.name.ends_with(".epub")
            && !item.name.ends_with(".ai")
        {
            return None;
        }
        if let Some(image) = self.thumbnails.get(&item.path) {
            return image.as_ref().map(|image| Arc::clone(&image.image));
        }
        if self.thumbnails.len() >= 512 {
            self.thumbnails.clear();
            self.thumbnail_generation += 1;
        }
        let path = item.path.clone();
        let generation = self.thumbnail_generation;
        self.thumbnails.insert(path.clone(), None);
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote
                .execute(Command::Thumbnail { path: path.clone() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.thumbnail_generation != generation {
                    return;
                }
                if let Ok(Reply::Image(image)) = reply {
                    use base64::Engine as _;
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(image.png) {
                        this.thumbnails.insert(
                            path,
                            Some(photos::Thumbnail {
                                aspect: image.width as f32 / image.height.max(1) as f32,
                                image: Arc::new(gpui::Image::from_bytes(
                                    gpui::ImageFormat::Png,
                                    bytes,
                                )),
                            }),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        None
    }
    pub(super) fn tile(
        &mut self,
        tab: usize,
        index: usize,
        position: usize,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let item = entry.clone();
        let image = self.thumbnail(entry, cx);
        let photo = self.preferences.view.mode == arke_protocol::ViewMode::Photos;
        let selected = self.tabs[tab].panes[index].selected.contains(&entry.path);
        let picture = image.map(|image| {
            gpui::img(image)
                .when(photo, |view| view.size_full().rounded(theme::r_4()))
                .when(!photo, |view| view.max_w(px(112.)).max_h(px(84.)))
                .object_fit(if photo {
                    gpui::ObjectFit::Cover
                } else {
                    gpui::ObjectFit::Contain
                })
        });
        let shown = picture.is_some();
        let glyph = div()
            .flex()
            .items_center()
            .justify_center()
            .when(photo, |view| view.flex_1().w_full())
            .when(!photo, |view| view.h(px(84.)))
            .child(chrome::kind_icon(
                entry.category,
                px(if photo { 40. } else { 56. }),
            ));
        let name = div()
            .w_full()
            .px(theme::s_4())
            .text_size(theme::fs_13())
            .text_center()
            .line_clamp(2)
            .overflow_hidden()
            .child(entry.name.to_string());
        div()
            .id(("tile", position))
            .flex_1()
            .min_w_0()
            .h_full()
            .p(if photo { theme::s_2() } else { theme::s_4() })
            .cursor_pointer()
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .rounded(if photo { theme::r_4() } else { theme::r_8() })
                    .when(photo && !shown, |view| view.bg(theme::wash()))
                    .when(!photo, |view| {
                        view.justify_center().gap(theme::s_6()).p(theme::s_8())
                    })
                    .when(selected && !photo, |view| view.bg(theme::selection()))
                    .when(selected && photo, |view| {
                        view.border_2().border_color(theme::signal())
                    })
                    .when(!selected && !photo, |view| {
                        view.hover(|view| view.bg(theme::wash()))
                    })
                    .when(!selected && photo, |view| {
                        view.hover(|view| view.opacity(0.9))
                    })
                    .map(|view| match picture {
                        Some(picture) => view.child(picture),
                        None => view.child(glyph),
                    })
                    .when(!photo || !shown, |view| {
                        view.child(name.when(photo, |name| {
                            name.pb(theme::s_6()).text_color(theme::text_muted())
                        }))
                    }),
            )
            .map(|tile| Self::file_dnd(tile, self.drag_payload(index, &item), &item, cx))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener({
                    let item = item.clone();
                    move |this, event, window, cx| this.item_menu(index, &item, event, window, cx)
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.active = index;
                if event.click_count() == 2 {
                    this.open(item.clone(), cx);
                    return;
                }
                let pane = &mut this.tabs[tab].panes[index];
                if event.modifiers().shift {
                    pane.selected.extend_to(
                        &pane.listing.entries,
                        position,
                        event.modifiers().control,
                    );
                } else if event.modifiers().control || event.modifiers().platform {
                    pane.selected.toggle(&pane.listing.entries, position);
                } else {
                    pane.selected.select_only(&pane.listing.entries, position);
                }
                cx.notify();
            }))
    }
    /// How many tiles of about 132 px fit across a pane: the window less the sidebar, halved
    /// when split.
    pub(super) fn grid_columns(&self, window: &Window) -> usize {
        let window = f32::from(window.bounds().size.width);
        let wide = window >= 800.;
        let mut width = if wide { window - 260. } else { window - 24. };
        if self.tabs[self.tab].split && wide {
            width /= 2.;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to a few columns"
        )]
        let columns = (width / 132.).floor().clamp(2., 16.) as usize;
        columns
    }
    pub(super) fn grid_view(
        &self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let columns = self.grid_columns(window);
        let listing = Rc::clone(&self.tabs[self.tab].panes[index].listing);
        let rows = listing.entries.len().div_ceil(columns);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a handful of columns, exact in f32"
        )]
        let share = 1. / columns as f32;
        let tab = self.tab;
        div().id(("grid-view", index)).flex_1().min_h_0().child(
            uniform_list(
                ("grid-rows", index),
                rows,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|row| {
                            div().flex().w_full().h(px(156.)).children(
                                (row * columns..((row + 1) * columns).min(listing.entries.len()))
                                    .map(|position| {
                                        this.tile(
                                            tab,
                                            index,
                                            position,
                                            &listing.entries[position],
                                            cx,
                                        )
                                        .flex_none()
                                        .w(gpui::relative(share))
                                    }),
                            )
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.tabs[self.tab].panes[index].scroll)
            .h_full(),
        )
    }
    pub(super) fn columns_view(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let current = &self.tabs[self.tab].panes[index].listing;
        let mut locations = vec![current.path.clone()];
        while let Some(path) = locations.last() {
            let next = parent(path);
            if &next == path {
                break;
            }
            locations.push(next);
        }
        locations.reverse();
        div()
            .id(("columns", index))
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .child(
                div().flex().h_full().children(
                    locations
                        .into_iter()
                        .filter_map(|path| self.listings.get(&path))
                        .map(|listing| {
                            div()
                                .id(format!("column-{}", listing.path))
                                .w(px(260.))
                                .flex_shrink_0()
                                .h_full()
                                .overflow_y_scroll()
                                .border_r_1()
                                .border_color(theme::line())
                                .children(listing.entries.iter().enumerate().map(|(row, entry)| {
                                    let item = entry.clone();
                                    let menu_item = entry.clone();
                                    let payload = super::dnd::DraggedFiles::one(entry);
                                    div()
                                        .id(("column-item", row))
                                        .map(|row| Self::file_dnd(row, payload, entry, cx))
                                        .on_mouse_down(
                                            gpui::MouseButton::Right,
                                            cx.listener(move |this, event, window, cx| {
                                                this.item_menu(
                                                    index, &menu_item, event, window, cx,
                                                );
                                            }),
                                        )
                                        .flex()
                                        .gap_2()
                                        .h_9()
                                        .px_2()
                                        .items_center()
                                        .cursor_pointer()
                                        .hover(|view| view.bg(theme::wash()))
                                        .child(if entry.directory { "▸" } else { "·" })
                                        .child(entry.name.to_string())
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, _, cx| {
                                                this.active = index;
                                                if item.directory || event.click_count() == 2 {
                                                    this.open(item.clone(), cx);
                                                } else {
                                                    this.select_column_file(index, &item, cx);
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                }))
                        }),
                ),
            )
    }
}
