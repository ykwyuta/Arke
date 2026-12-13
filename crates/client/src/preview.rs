//! In-window Office and RAW previews for GPUI's single-window browser platform.
use crate::{Client, transport::Fetch};
use arke_protocol::{Command, OfficePreview, Reply};
use arke_types::office::{Block, Span};
use arke_ui::{components::Button, theme};
use base64::Engine as _;
use gpui::{
    FontStyle, FontWeight, HighlightStyle, SharedString, StyledText, Window, div, img, prelude::*,
    px,
};
use std::rc::Rc;
use std::sync::Arc;

enum Data {
    Text(String),
    Office(OfficePreview),
    Image {
        image: Arc<gpui::Image>,
        description: String,
        metadata: Vec<(String, String)>,
    },
}

pub(crate) struct PreviewPane {
    remote: Rc<Client<Fetch>>,
    path: String,
    data: Data,
    zoom: f32,
    slide: usize,
    message: String,
    loading: bool,
}

impl PreviewPane {
    pub(crate) fn new(
        remote: Rc<Client<Fetch>>,
        path: String,
        reply: Reply,
    ) -> Result<Self, String> {
        let data = match reply {
            Reply::Preview(text) => Data::Text(format!(
                "{}{}",
                text.text,
                if text.truncated {
                    "\n\n… Preview truncated"
                } else {
                    ""
                }
            )),
            Reply::Office(office) => Data::Office(office),
            Reply::Image(photo) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(photo.png)
                    .map_err(|error| error.to_string())?;
                Data::Image {
                    image: Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
                    description: format!("{} × {}", photo.width, photo.height),
                    metadata: photo.metadata,
                }
            }
            _ => return Err("Unexpected preview response".into()),
        };
        Ok(Self {
            remote,
            path,
            data,
            zoom: 1.,
            slide: 0,
            message: String::new(),
            loading: false,
        })
    }

    fn sheet(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let remote = Rc::clone(&self.remote);
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let result = remote.execute(Command::PreviewSheet { path, index }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Reply::Office(office)) => {
                        this.data = Data::Office(office);
                        this.message.clear();
                    }
                    Err(error) => this.message = error.message,
                    _ => this.message = "Unexpected preview response".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn content(&self) -> gpui::AnyElement {
        match &self.data {
            Data::Text(text) => div().child(text.clone()).into_any_element(),
            Data::Image {
                image,
                description,
                metadata,
            } => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    img(Arc::clone(image))
                        .max_w_full()
                        .h(px(320. * self.zoom))
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .child(description.clone())
                .children(
                    metadata
                        .iter()
                        .map(|(label, value)| div().child(format!("{label}: {value}"))),
                )
                .into_any_element(),
            Data::Office(OfficePreview::Document(document)) => div()
                .flex()
                .flex_col()
                .gap_2()
                .children(
                    document
                        .blocks
                        .iter()
                        .map(|block| document_block(block, self.zoom)),
                )
                .when(document.truncated, |view| {
                    view.child("… Native document preview limit reached")
                })
                .into_any_element(),
            Data::Office(OfficePreview::Workbook(book)) => workbook(book),
            Data::Office(OfficePreview::Presentation(deck)) => {
                let slide = deck.slides.get(self.slide);
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when_some(slide, |view, slide| {
                        view.child(
                            div()
                                .text_size(px(22. * self.zoom))
                                .font_weight(FontWeight::BOLD)
                                .child(slide.title.clone()),
                        )
                        .children(slide.lines.iter().map(
                            |(level, line)| {
                                div()
                                    .pl(px(f32::from(*level) * 16.))
                                    .child(format!("• {line}"))
                            },
                        ))
                    })
                    .when(deck.truncated, |view| {
                        view.child("… Native presentation preview limit reached")
                    })
                    .into_any_element()
            }
        }
    }
}

fn workbook(book: &arke_types::office::Workbook) -> gpui::AnyElement {
    let columns = book.sheet.columns();
    let header = div()
        .flex()
        .child(div().w_10().child("#"))
        .children((0..columns).map(|column| {
            div()
                .w_40()
                .px_2()
                .font_weight(FontWeight::BOLD)
                .child(column_label(column))
        }));
    div()
        .id("workbook-table")
        .overflow_x_scroll()
        .child(header)
        .children(book.sheet.rows.iter().enumerate().map(|(index, row)| {
            div()
                .flex()
                .border_b_1()
                .border_color(theme::line())
                .child(div().w_10().child((index + 1).to_string()))
                .children((0..columns).map(|column| {
                    let cell = row.get(column);
                    div()
                        .w_40()
                        .flex_shrink_0()
                        .px_2()
                        .when(cell.is_some_and(|cell| cell.numeric), |view| {
                            view.text_align(gpui::TextAlign::Right)
                        })
                        .child(cell.map_or("", |cell| cell.text.as_str()).to_owned())
                }))
        }))
        .when(
            book.sheet.more_rows || book.sheet.more_cols || book.sheet.truncated,
            |view| view.child("… Native worksheet preview limit reached"),
        )
        .into_any_element()
}

impl Render for PreviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut controls = vec![
            Button::new("zoom-out", "−").on_click(cx.listener(|this, _, _, cx| {
                this.zoom = (this.zoom / 1.2).max(0.5);
                cx.notify();
            })),
            Button::new("zoom-in", "+").on_click(cx.listener(|this, _, _, cx| {
                this.zoom = (this.zoom * 1.2).min(3.);
                cx.notify();
            })),
        ];
        if let Data::Office(OfficePreview::Workbook(book)) = &self.data {
            for (index, name) in book.names.iter().enumerate() {
                controls.push(
                    Button::new(("sheet", index), name.clone())
                        .disabled(self.loading || index == book.index)
                        .on_click(cx.listener(move |this, _, _, cx| this.sheet(index, cx))),
                );
            }
        }
        if let Data::Office(OfficePreview::Presentation(deck)) = &self.data {
            let length = deck.slides.len();
            controls.push(
                Button::new("slide-back", "Previous slide")
                    .disabled(self.slide == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.slide = this.slide.saturating_sub(1);
                        cx.notify();
                    })),
            );
            controls.push(
                Button::new("slide-next", "Next slide")
                    .disabled(self.slide + 1 >= length)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.slide = (this.slide + 1).min(length.saturating_sub(1));
                        cx.notify();
                    })),
            );
        }
        div()
            .id("rich-preview")
            .flex()
            .flex_col()
            .min_h_0()
            .h_full()
            .child(div().flex().flex_wrap().gap_1().children(controls))
            .child(
                div()
                    .id("preview-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(px(14. * self.zoom))
                    .p_2()
                    .child(self.content()),
            )
            .when(!self.message.is_empty(), |view| {
                view.child(self.message.clone())
            })
    }
}

fn rich(spans: &[Span]) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        if span.bold || span.italic {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    font_weight: span.bold.then_some(FontWeight::BOLD),
                    font_style: span.italic.then_some(FontStyle::Italic),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(SharedString::from(text)).with_highlights(highlights)
}
fn document_block(block: &Block, zoom: f32) -> gpui::AnyElement {
    match block {
        Block::Heading { level, spans } => div()
            .text_size(px((24. - f32::from(*level).min(4.) * 2.) * zoom))
            .font_weight(FontWeight::BOLD)
            .child(rich(spans))
            .into_any_element(),
        Block::Paragraph(spans) => div().min_h(px(8.)).child(rich(spans)).into_any_element(),
        Block::ListItem { depth, spans } => div()
            .flex()
            .gap_2()
            .pl(px(f32::from(*depth) * 16.))
            .child("•")
            .child(rich(spans))
            .into_any_element(),
        Block::Table(rows) => div()
            .border_1()
            .border_color(theme::line())
            .children(rows.iter().map(|row| {
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme::line())
                    .children(row.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .p_2()
                            .border_r_1()
                            .border_color(theme::line())
                            .child(cell.clone())
                    }))
            }))
            .into_any_element(),
        Block::PageBreak => div().h(px(1.)).my_3().bg(theme::line()).into_any_element(),
        Block::Image => div()
            .text_color(theme::text_muted())
            .child("[Embedded image]")
            .into_any_element(),
    }
}
fn column_label(index: usize) -> String {
    let mut index = index + 1;
    let mut name = Vec::new();
    while index > 0 {
        name.push(char::from(
            b'A' + u8::try_from((index - 1) % 26).unwrap_or(0),
        ));
        index = (index - 1) / 26;
    }
    name.into_iter().rev().collect()
}
