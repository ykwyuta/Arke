//! Per-item decisions are applied to the exact native scan held by the server.
use crate::{Client, transport::Fetch};
use arke_protocol::{Command, ConflictChoice, CopyPlan, Reply};
use arke_ui::{
    components::{Button, ButtonVariant, Segmented},
    theme,
};
use gpui::{EventEmitter, Window, div, prelude::*, px};
use std::rc::Rc;
pub(crate) struct Resolved(pub String);
pub(crate) struct ConflictPanel {
    remote: Rc<Client<Fetch>>,
    plan: CopyPlan,
    choices: Vec<ConflictChoice>,
    busy: bool,
    message: String,
}
impl EventEmitter<Resolved> for ConflictPanel {}
impl ConflictPanel {
    pub(crate) fn new(remote: Rc<Client<Fetch>>, plan: CopyPlan) -> Self {
        let choices = vec![ConflictChoice::KeepBoth; plan.conflicts.len()];
        Self {
            remote,
            plan,
            choices,
            busy: false,
            message: String::new(),
        }
    }
    fn choose(&mut self, index: usize, choice: ConflictChoice, cx: &mut Context<Self>) {
        if let Some(value) = self.choices.get_mut(index) {
            *value = choice;
        }
        cx.notify();
    }
    pub(crate) fn submit(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let command = if accept {
            Command::ApplyCopy {
                plan: self.plan.id,
                choices: self.choices.clone(),
            }
        } else {
            Command::DiscardCopy { plan: self.plan.id }
        };
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(command).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Reply::JobStarted(id)) => {
                        cx.emit(Resolved(format!("Queued operation {id}")));
                    }
                    Ok(Reply::Done) => cx.emit(Resolved(
                        if accept {
                            "No files selected"
                        } else {
                            "Cancelled"
                        }
                        .into(),
                    )),
                    Err(error) => this.message = error.message,
                    _ => this.message = "Unexpected conflict response".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for ConflictPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("copy-conflicts")
            .max_h(px(440.))
            .flex_shrink_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .px(theme::s_16())
            .py(theme::s_12())
            .border_b_1()
            .border_color(theme::line())
            .child(
                div()
                    .text_size(theme::fs_15())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Some names are already taken here"),
            )
            .children(
                self.plan
                    .conflicts
                    .iter()
                    .enumerate()
                    .map(|(index, conflict)| {
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme::s_8())
                            .py(theme::s_6())
                            .border_b_1()
                            .border_color(theme::line())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .child(conflict.name.clone())
                                    .child(
                                        div()
                                            .text_size(theme::fs_12())
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "Incoming {} · existing {}",
                                                size(conflict.incoming),
                                                size(conflict.existing)
                                            )),
                                    ),
                            )
                            .child(
                                Segmented::new().children(
                                    [
                                        (ConflictChoice::KeepBoth, "Keep both"),
                                        (ConflictChoice::Replace, "Replace"),
                                        (ConflictChoice::Skip, "Skip"),
                                    ]
                                    .into_iter()
                                    .map(|(choice, label)| {
                                        let usable = !self.busy
                                            && (choice != ConflictChoice::Replace
                                                || conflict.replaceable);
                                        crate::sheet::choice(
                                            format!("choice-{index}-{choice:?}"),
                                            label,
                                            self.choices[index] == choice,
                                        )
                                        .when(!usable, |c| c.opacity(0.5))
                                        .when(
                                            usable,
                                            |c| {
                                                c.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.choose(index, choice, cx);
                                                }))
                                            },
                                        )
                                    }),
                                ),
                            )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(theme::s_6())
                    .pt(theme::s_8())
                    .child(
                        Button::new("apply-copy", "Apply choices")
                            .variant(ButtonVariant::Primary)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(true, cx))),
                    )
                    .child(
                        Button::new("cancel-copy", "Cancel")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(false, cx))),
                    ),
            )
            .child(self.message.clone())
    }
}

/// A byte count as the file list shows it.
fn size(bytes: u64) -> String {
    crate::browser::format_size(bytes)
}
