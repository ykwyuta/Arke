//! Drag and drop, as in the desktop app: files and folders dragged onto a folder (in the list,
//! the icons, the columns, the other pane or a favorite) move there, or copy with Ctrl held;
//! between a server and the export, or two servers, they always copy. Favorites are reordered by
//! dragging them. Files dragged in from the computer upload to the folder shown.

use arke_protocol::{Entry, Operation};
use arke_ui::theme;
use gpui::{Context, Div, Pixels, Point, Render, Stateful, Window, div, prelude::*, px};
use wasm_bindgen::prelude::*;

use super::Browser;
use crate::paths::drop_effect;

/// Files and folders being dragged: their paths, and what the card under the pointer says.
#[derive(Clone)]
pub(super) struct DraggedFiles {
    pub(super) paths: Vec<String>,
    label: String,
}

impl DraggedFiles {
    /// `entry` alone.
    pub(super) fn one(entry: &Entry) -> Self {
        Self {
            paths: vec![entry.path.clone()],
            label: entry.name.to_string(),
        }
    }
}

/// A favorite being dragged to a new place in the list.
#[derive(Clone)]
pub(super) struct DraggedFavorite(pub(super) usize);

/// The card that follows the pointer, beside it rather than under it: GPUI puts a drag's view
/// where the pointer is less where it took hold of the element, so the card is pushed by that.
pub(super) struct DragCard {
    label: String,
    grip: Point<Pixels>,
}

impl Render for DragCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.grip.x + px(14.))
            .pt(self.grip.y + px(12.))
            .child(
                div()
                    .px(theme::s_8())
                    .py(theme::s_4())
                    .rounded(theme::r_8())
                    .bg(theme::overlay())
                    .shadow(theme::elev_menu())
                    .text_size(theme::fs_13())
                    .text_color(theme::text())
                    .font_family(theme::default_ui_font())
                    .child(self.label.clone()),
            )
    }
}

/// The card for a drag.
pub(super) fn drag_card(
    label: String,
) -> impl Fn(&DraggedFiles, Point<Pixels>, &mut Window, &mut gpui::App) -> gpui::Entity<DragCard> {
    move |_, grip, _, cx| {
        cx.new(|_| DragCard {
            label: label.clone(),
            grip,
        })
    }
}

/// The card for a favorite's drag.
pub(super) fn favorite_card(
    label: String,
) -> impl Fn(&DraggedFavorite, Point<Pixels>, &mut Window, &mut gpui::App) -> gpui::Entity<DragCard>
{
    move |_, grip, _, cx| {
        cx.new(|_| DragCard {
            label: label.clone(),
            grip,
        })
    }
}

impl Browser {
    /// What dragging `item` of pane `pane` carries: the selection when the item is in it (as
    /// File Explorer), else the item alone.
    pub(super) fn drag_payload(&self, pane: usize, item: &Entry) -> DraggedFiles {
        let listing = &self.tabs[self.tab].panes[pane];
        let paths = if listing.selected.contains(&item.path) {
            listing
                .listing
                .entries
                .iter()
                .filter(|entry| listing.selected.contains(&entry.path))
                .map(|entry| entry.path.clone())
                .collect()
        } else {
            vec![item.path.clone()]
        };
        let label = match paths.len() {
            1 => item.name.to_string(),
            n => format!("{n} items"),
        };
        DraggedFiles { paths, label }
    }

    /// `element` (a row, tile or column entry showing `item`) made draggable, carrying
    /// `payload`, and, for a folder, a place files can be dropped into.
    pub(super) fn file_dnd(
        element: Stateful<Div>,
        payload: DraggedFiles,
        item: &Entry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = payload.label.clone();
        let destination = item.path.clone();
        element
            .on_drag(payload, drag_card(label))
            .when(item.directory, |element| {
                element
                    .drag_over::<DraggedFiles>(|style, _, _, _| style.bg(theme::selection()))
                    .on_drop(
                        cx.listener(move |this, dragged: &DraggedFiles, window, cx| {
                            this.drop_files(dragged, destination.clone(), window, cx);
                        }),
                    )
            })
    }

    /// Favorite `index`'s sidebar row (for `path`) made draggable to reorder, and a place files
    /// can be dropped into.
    pub(super) fn favorite_dnd(
        row: Stateful<Div>,
        index: usize,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let destination = path.to_owned();
        let label = path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(path)
            .to_owned();
        row.on_drag(DraggedFavorite(index), favorite_card(label))
            .drag_over::<DraggedFavorite>(|style, _, _, _| {
                style.border_t_2().border_color(theme::signal())
            })
            .drag_over::<DraggedFiles>(|style, _, _, _| style.bg(theme::selection()))
            .on_drop(cx.listener(move |this, dragged: &DraggedFavorite, _, cx| {
                this.move_favorite(dragged.0, index, cx);
            }))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedFiles, window, cx| {
                    this.drop_files(dragged, destination.clone(), window, cx);
                }),
            )
    }

    /// Drops `dragged` into folder `destination`: a move, or a copy with Ctrl (or between
    /// origins).
    pub(super) fn drop_files(
        &mut self,
        dragged: &DraggedFiles,
        destination: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = window.modifiers();
        let Some(copy) = drop_effect(
            &dragged.paths,
            &destination,
            modifiers.control || modifiers.platform,
        ) else {
            return;
        };
        let paths = dragged.paths.clone();
        self.operate(
            if copy {
                Operation::Copy { paths, destination }
            } else {
                Operation::Move { paths, destination }
            },
            cx,
        );
        cx.notify();
    }

    /// Moves favorite `from` to where favorite `to` is.
    pub(super) fn move_favorite(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let favorites = &mut self.preferences.favorites;
        if from == to || from >= favorites.len() || to >= favorites.len() {
            return;
        }
        let moved = favorites.remove(from);
        favorites.insert(to, moved);
        self.save_state(cx);
        cx.notify();
    }

    /// Files dropped from the computer onto the page upload to the active pane's folder. GPUI's
    /// web backend takes the drop away from the browser but drops the files, so the page listens
    /// for it itself.
    pub(super) fn listen_for_file_drops(
        cx: &Context<Self>,
    ) -> Option<Closure<dyn FnMut(web_sys::DragEvent)>> {
        let window = web_sys::window()?;
        let weak = cx.weak_entity();
        let mut async_cx = cx.to_async();
        let handler =
            Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |event: web_sys::DragEvent| {
                event.prevent_default();
                let Some(files) = event.data_transfer().and_then(|data| data.files()) else {
                    return;
                };
                let files: Vec<_> = (0..files.length())
                    .filter_map(|index| files.get(index))
                    .collect();
                if !files.is_empty() {
                    let _ =
                        weak.update(&mut async_cx, |this: &mut Self, cx| this.upload(files, cx));
                }
            });
        window
            .add_event_listener_with_callback("drop", handler.as_ref().unchecked_ref())
            .ok()?;
        Some(handler)
    }
}
