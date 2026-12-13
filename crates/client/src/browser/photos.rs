//! The desktop masonry algorithm and band virtualization run unchanged in WebAssembly.
use super::*;
use arke_types::photo_layout::{self, Frame, Place, Wall};
use std::sync::Arc;
pub(super) struct Thumbnail {
    pub image: Arc<gpui::Image>,
    pub aspect: f32,
}
pub(super) struct Layout {
    paths: Vec<String>,
    aspects: Vec<f32>,
    width: f32,
    pub wall: Rc<Wall>,
}
const BAND: f32 = 32.;
impl Browser {
    fn photo_wall(&self, index: usize, window: &Window) -> Rc<Wall> {
        let pane = &self.tabs[self.tab].panes[index];
        let width = f32::from(window.bounds().size.width)
            / if self.tabs[self.tab].split && window.bounds().size.width >= px(800.) {
                2.
            } else {
                1.
            };
        let paths: Vec<_> = pane
            .listing
            .entries
            .iter()
            .map(|e| e.path.clone())
            .collect();
        let aspects: Vec<_> = pane
            .listing
            .entries
            .iter()
            .map(|entry| {
                let aspect = self
                    .thumbnails
                    .get(&entry.path)
                    .and_then(|image| image.as_ref())
                    .map(|image| image.aspect);
                photo_layout::tile_aspect(
                    aspect,
                    if entry.category == arke_types::FileKind::Image {
                        4. / 3.
                    } else {
                        1.
                    },
                )
            })
            .collect();
        let mut cached = pane.photos.borrow_mut();
        if let Some(old) = cached.as_ref()
            && old.width.to_bits() == width.to_bits()
            && old.paths == paths
            && old.aspects == aspects
        {
            return Rc::clone(&old.wall);
        }
        let frame = Frame {
            width,
            column: 220.,
            gap: 4.,
            top: 8.,
            bottom: 8.,
            side: 8.,
        };
        let rebuilt = cached
            .as_ref()
            .filter(|old| old.width.to_bits() == width.to_bits() && old.paths == paths)
            .and_then(|old| {
                photo_layout::rearrange(
                    &old.wall,
                    &(0..paths.len()).map(Place::Was).collect::<Vec<_>>(),
                    &aspects,
                    &frame,
                    paths.len(),
                )
            });
        let wall = Rc::new(rebuilt.unwrap_or_else(|| photo_layout::masonry(&aspects, &frame)));
        if let Some(old) = cached.as_ref()
            && old.paths == paths
        {
            let handle = &pane.scroll.0.borrow().base_handle;
            let offset = handle.offset();
            if let Some(anchor) = old.wall.first_at(-f32::from(offset.y))
                && let Some(before) = old.wall.cells.get(anchor)
                && let Some(after) = wall.cells.get(anchor)
            {
                handle.set_offset(gpui::point(offset.x, offset.y - px(after.y - before.y)));
            }
        }
        *cached = Some(Layout {
            paths,
            aspects,
            width,
            wall: Rc::clone(&wall),
        });
        wall
    }
    pub(super) fn move_photo(
        &mut self,
        key: &str,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use arke_types::photo_layout::Vertical;
        let pane = &mut self.tabs[self.tab].panes[self.active];
        let Some(wall) = pane
            .photos
            .borrow()
            .as_ref()
            .map(|layout| Rc::clone(&layout.wall))
        else {
            return false;
        };
        let entries = &pane.listing.entries;
        if entries.is_empty() {
            return true;
        }
        let cursor = pane.selected.cursor_index(entries, None);
        let current = cursor.unwrap_or(0);
        let distance = f32::from(window.bounds().size.height) * 0.7;
        let position = if cursor.is_none() && key != "end" {
            0
        } else {
            match key {
                "home" => 0,
                "end" => entries.len() - 1,
                "left" => current.saturating_sub(1),
                "right" => (current + 1).min(entries.len() - 1),
                "up" => wall.step(current, Vertical::Up).unwrap_or(current),
                "down" => wall.step(current, Vertical::Down).unwrap_or(current),
                "pageup" => wall.page(current, -distance),
                "pagedown" => wall.page(current, distance),
                _ => current,
            }
        }
        .min(entries.len() - 1);
        if extend {
            pane.selected.extend_to(entries, position, false);
        } else {
            pane.selected.select_only(entries, position);
        }
        if let Some(cell) = wall.cells.get(position) {
            pane.scroll
                .scroll_to_item((cell.y / BAND) as usize, gpui::ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }
    pub(super) fn photo_view(
        &self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wall = self.photo_wall(index, window);
        let listing = Rc::clone(&self.tabs[self.tab].panes[index].listing);
        let tab = self.tab;
        let bands = (wall.height / BAND).ceil() as usize;
        div().id(("photo-wall", index)).flex_1().min_h_0().child(
            uniform_list(
                ("photo-bands", index),
                bands,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let top = range.start as f32 * BAND;
                    let bottom = range.end as f32 * BAND;
                    let shown = wall.visible(top, bottom);
                    let mut rows = Vec::new();
                    if !range.is_empty() {
                        rows.push(div().relative().w_full().h(px(BAND)).children(
                            shown.into_iter().map(|position| {
                                let cell = wall.cells[position];
                                this.tile(tab, index, position, &listing.entries[position], cx)
                                    .absolute()
                                    .left(px(cell.x))
                                    .top(px(cell.y - top))
                                    .w(px(cell.w))
                                    .h(px(cell.h))
                            }),
                        ));
                        rows.extend((1..range.len()).map(|_| div().h(px(BAND))));
                    }
                    rows
                }),
            )
            .track_scroll(&self.tabs[self.tab].panes[index].scroll)
            .h_full(),
        )
    }
}
