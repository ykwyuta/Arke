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
    fn select_column_file(&mut self, index: usize, item: &Entry, cx: &mut Context<Self>) {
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
        div()
            .id(("tile", position))
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!photo, Styled::p_2)
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1()
            .cursor_pointer()
            .when(selected, |view| view.bg(theme::selection()))
            .child(if let Some(image) = image {
                gpui::img(image)
                    .when(photo, Styled::size_full)
                    .when(!photo, |view| view.w(px(120.)).h(px(108.)))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element()
            } else {
                svg()
                    .path(if entry.directory {
                        Icon::FolderFront.path()
                    } else {
                        Icon::PageLine.path()
                    })
                    .size_10()
                    .text_color(theme::text_muted())
                    .into_any_element()
            })
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .when(photo, |view| {
                        view.absolute().bottom_0().left_0().bg(theme::wash()).px_1()
                    })
                    .child(entry.name.to_string()),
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
    pub(super) fn grid_columns(&self, window: &Window) -> usize {
        let width = if self.tabs[self.tab].split && window.bounds().size.width >= px(800.) {
            window.bounds().size.width / 2.
        } else {
            window.bounds().size.width
        };
        if width < px(500.) {
            2
        } else if width < px(850.) {
            3
        } else {
            6
        }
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
        let tab = self.tab;
        div().id(("grid-view", index)).flex_1().min_h_0().child(
            uniform_list(
                ("grid-rows", index),
                rows,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|row| {
                            div().flex().h(px(156.)).children(
                                (row * columns..((row + 1) * columns).min(listing.entries.len()))
                                    .map(|position| {
                                        this.tile(
                                            tab,
                                            index,
                                            position,
                                            &listing.entries[position],
                                            cx,
                                        )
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
                                    div()
                                        .id(("column-item", row))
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
