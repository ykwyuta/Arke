//! The Recycle Bin sheet: what was deleted from the shared folder, with its original place and
//! date, to put back or delete for good, one by one or all at once.
use super::*;
use arke_protocol::RecycledEntry;

/// Rows drawn at most; the rest are counted.
const SHOWN: usize = 200;

impl Browser {
    /// Opens the Recycle Bin sheet (or closes it when it is open).
    pub(super) fn toggle_recycle_bin(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::RecycleBin) {
            self.panel = None;
        } else {
            self.panel = Some(Panel::RecycleBin);
            self.load_recycle_bin(cx);
        }
        cx.notify();
    }

    /// Asks the service for the bin's items.
    pub(super) fn load_recycle_bin(&self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote.execute(Command::RecycleBin).await;
            let _ = this.update(cx, |this, cx| {
                match reply {
                    Ok(Reply::Recycled(items)) => this.recycled = Some(items),
                    Ok(_) => this.message = "Unexpected service response".into(),
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_recycled(&mut self, items: Vec<String>, cx: &mut Context<Self>) {
        if !items.is_empty() {
            self.operate(Operation::Restore { items }, cx);
        }
    }

    fn purge_recycled(&mut self, items: Vec<String>, cx: &mut Context<Self>) {
        let question = if items.len() == 1 {
            "Delete this item permanently? This cannot be undone.".to_owned()
        } else {
            format!(
                "Delete all {} items in the recycle bin permanently? This cannot be undone.",
                items.len()
            )
        };
        let sure = web_sys::window().and_then(|w| w.confirm_with_message(&question).ok());
        if !items.is_empty() && sure == Some(true) {
            self.operate(Operation::Purge { items }, cx);
        }
    }

    fn recycled_row(index: usize, item: &RecycledEntry, cx: &mut Context<Self>) -> gpui::Div {
        let folder = match crate::paths::parent(&item.original) {
            root if root == "/" => "This server".to_owned(),
            folder => folder,
        };
        let detail = [
            item.deleted.map(chrome::format_time),
            (!item.directory || item.size > 0).then(|| format_size(item.size)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let restore = item.id.clone();
        let purge = item.id.clone();
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .py(theme::s_2())
            .child(chrome::kind_icon(item.category, px(20.)).flex_none())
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
                            .child(item.name.clone()),
                    )
                    .child(
                        crate::sheet::note(format!("From {folder}"))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis(),
                    ),
            )
            .child(theme::type_detail(div()).flex_none().child(detail))
            .child(
                Button::new(("recycled-restore", index), "Restore")
                    .variant(ButtonVariant::Subtle)
                    .icon(Icon::Restore)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.restore_recycled(vec![restore.clone()], cx);
                    })),
            )
            .child(
                Button::new(("recycled-purge", index), "Delete")
                    .variant(ButtonVariant::Subtle)
                    .icon(Icon::Trash)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.purge_recycled(vec![purge.clone()], cx);
                    })),
            )
    }

    /// The Recycle Bin sheet.
    pub(super) fn recycle_bin_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let items = self.recycled.as_deref().unwrap_or_default();
        let all: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
        let purge_all = all.clone();
        crate::sheet::sheet(
            "recycle-bin",
            "Recycle Bin",
            cx.listener(|this, _, _, cx| {
                this.panel = None;
                cx.notify();
            }),
        )
        .child(
            crate::sheet::row_controls()
                .child(
                    Button::new("recycle-restore-all", "Restore all")
                        .icon(Icon::Restore)
                        .disabled(all.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restore_recycled(all.clone(), cx);
                        })),
                )
                .child(
                    Button::new("recycle-empty", "Empty recycle bin")
                        .icon(Icon::Trash)
                        .disabled(purge_all.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.purge_recycled(purge_all.clone(), cx);
                        })),
                )
                .child(
                    Button::new("recycle-refresh", "Refresh")
                        .icon(Icon::Refresh)
                        .on_click(cx.listener(|this, _, _, cx| this.load_recycle_bin(cx))),
                ),
        )
        .child(crate::sheet::note(match &self.recycled {
            None => "Loading…".to_owned(),
            Some(items) if items.is_empty() => {
                "The recycle bin holds nothing deleted from the shared folder.".to_owned()
            }
            Some(items) if items.len() == 1 => "1 item deleted from the shared folder.".to_owned(),
            Some(items) => format!("{} items deleted from the shared folder.", items.len()),
        }))
        .children(
            items
                .iter()
                .take(SHOWN)
                .enumerate()
                .map(|(i, item)| Self::recycled_row(i, item, cx)),
        )
        .when(items.len() > SHOWN, |sheet| {
            sheet.child(crate::sheet::note(format!(
                "{} more not shown; restore or delete some to see them.",
                items.len() - SHOWN
            )))
        })
    }
}
