//! Render the same CommonMark/GFM tree used by the desktop; raw HTML is never executed.
use arke_types::markdown::{Block, Inline};
use arke_ui::theme;
use gpui::{
    FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString, StrikethroughStyle,
    StyledText, UnderlineStyle, div, prelude::*, px,
};
use std::{cell::Cell, collections::BTreeMap, sync::Arc};
struct Renderer<'a> {
    next: Cell<usize>,
    images: &'a BTreeMap<String, Arc<gpui::Image>>,
    select: &'a arke_ui::text_select::TextSelect,
}
pub(crate) fn document(
    doc: &arke_types::markdown::Doc,
    images: &BTreeMap<String, Arc<gpui::Image>>,
    select: &arke_ui::text_select::TextSelect,
) -> gpui::AnyElement {
    let renderer = Renderer {
        next: Cell::new(0),
        images,
        select,
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(doc.blocks.iter().map(|block| renderer.block(block)))
        .into_any_element()
}
impl Renderer<'_> {
    fn inline(&self, text: &Inline) -> gpui::AnyElement {
        let mut ranges = Vec::new();
        let mut targets = Vec::new();
        let mut at = 0;
        let marks = text.runs.iter().map(|run| {
            let range = at..at + run.len;
            at += run.len;
            if let Some(target) = run.style.link.and_then(|i| text.links.get(i)) {
                ranges.push(range.clone());
                targets.push(target.clone());
            }
            (
                range,
                HighlightStyle {
                    font_weight: run.style.strong.then_some(FontWeight::BOLD),
                    font_style: run.style.emph.then_some(FontStyle::Italic),
                    color: run.style.link.map(|_| theme::signal().into()),
                    background_color: run.style.code.then(|| theme::wash_strong().into()),
                    underline: run.style.link.map(|_| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(theme::signal().into()),
                        wavy: false,
                    }),
                    strikethrough: run.style.strike.then(|| StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
                    ..Default::default()
                },
            )
        });
        let content = SharedString::from(text.text.clone());
        let piece = self.select.piece(&content);
        let styled = StyledText::new(content.clone()).with_highlights(
            arke_ui::text_select::select_highlights(
                marks.collect(),
                self.select.range_in(piece, &content),
            ),
        );
        let probe = self.select.probe(piece, content, styled.layout().clone());
        let id = self.next.get();
        self.next.set(id + 1);
        let text =
            InteractiveText::new(("markdown", id), styled).on_click(ranges, move |index, _, cx| {
                if let Some(target) = targets.get(index) {
                    let lower = target.to_ascii_lowercase();
                    if lower.starts_with("https://")
                        || lower.starts_with("http://")
                        || lower.starts_with("mailto:")
                    {
                        cx.open_url(target);
                    }
                }
            });
        div().relative().child(text).child(probe).into_any_element()
    }
    fn block(&self, block: &Block) -> gpui::AnyElement {
        match block {
            Block::Heading { level, text } => div()
                .text_size(px(28. - f32::from(*level) * 2.))
                .font_weight(FontWeight::BOLD)
                .child(self.inline(text))
                .into_any_element(),
            Block::Paragraph(text) => div()
                .child(self.inline(text))
                .children(
                    text.images
                        .iter()
                        .filter_map(|image| self.images.get(&image.src))
                        .map(|image| {
                            gpui::img(Arc::clone(image))
                                .max_w_full()
                                .max_h(px(600.))
                                .object_fit(gpui::ObjectFit::Contain)
                        }),
                )
                .into_any_element(),
            Block::Quote(blocks) => div()
                .pl_3()
                .border_l_2()
                .border_color(theme::line())
                .children(blocks.iter().map(|block| self.block(block)))
                .into_any_element(),
            Block::Rule => div().h(px(1.)).my_2().bg(theme::line()).into_any_element(),
            Block::Code { text, marks, .. } => div()
                .p_3()
                .bg(theme::wash())
                .font_family(theme::mono_font())
                .child(arke_ui::text_select::text_piece(
                    self.select,
                    SharedString::from(text.clone()),
                    marks
                        .iter()
                        .map(|(range, token)| {
                            (
                                range.clone(),
                                HighlightStyle {
                                    color: Some(theme::code_color(*token).into()),
                                    ..Default::default()
                                },
                            )
                        })
                        .collect(),
                ))
                .into_any_element(),
            Block::List { start, items } => div()
                .flex()
                .flex_col()
                .gap_1()
                .children(items.iter().enumerate().map(|(index, item)| {
                    let marker = item.task.map_or_else(
                        || {
                            start.map_or_else(
                                || "•".into(),
                                |n| format!("{}.", n + u64::try_from(index).unwrap_or(0)),
                            )
                        },
                        |checked| if checked { "[x]".into() } else { "[ ]".into() },
                    );
                    div().flex().gap_2().child(marker).child(
                        div()
                            .flex_1()
                            .children(item.blocks.iter().map(|block| self.block(block))),
                    )
                }))
                .into_any_element(),
            Block::Table { head, rows, .. } => div()
                .border_1()
                .border_color(theme::line())
                .child(
                    div().flex().font_weight(FontWeight::BOLD).children(
                        head.iter()
                            .map(|text| div().flex_1().p_2().child(self.inline(text))),
                    ),
                )
                .children(rows.iter().map(|row| {
                    div()
                        .flex()
                        .border_t_1()
                        .border_color(theme::line())
                        .children(
                            row.iter()
                                .map(|text| div().flex_1().p_2().child(self.inline(text))),
                        )
                }))
                .into_any_element(),
        }
    }
}
