//! In-window Office and RAW previews for GPUI's single-window browser platform.
use crate::{Client, transport::Fetch};
use arke_protocol::{Command, OfficePreview, Reply};
use arke_types::office::{Block, Span};
use arke_ui::{components::Button, theme};
use base64::Engine as _;
use gpui::{FontStyle, FontWeight, HighlightStyle, SharedString, Window, div, img, prelude::*, px};
use std::rc::Rc;
use std::sync::Arc;

mod select;

enum Data {
    Text {
        text: String,
        marks: Vec<(std::ops::Range<usize>, arke_types::HighlightToken)>,
    },
    Markdown(arke_types::markdown::Doc),
    Office(OfficePreview),
    Archive(arke_protocol::ArchivePreview),
    Media(crate::media::Player),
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
    pdf: Option<(u32, u32)>,
    message: String,
    loading: bool,
    selection: arke_ui::text_select::TextSelect,
    scroll: gpui::ScrollHandle,
    pictures: Option<std::collections::BTreeMap<String, Arc<gpui::Image>>>,
}

impl PreviewPane {
    pub(crate) fn new(
        remote: Rc<Client<Fetch>>,
        path: String,
        reply: Reply,
    ) -> Result<Self, String> {
        let (reply, pdf) = match reply {
            Reply::Pdf(pdf) => (Reply::Image(pdf.image), Some((pdf.page, pdf.pages))),
            reply => (reply, None),
        };
        let data = match reply {
            Reply::Archive(archive) => Data::Archive(archive),
            Reply::Media(media) => Data::Media(crate::media::Player::new(&path, media.video)?),
            Reply::Markdown(doc) => Data::Markdown(doc),
            Reply::Preview(text) => Data::Text {
                text: format!(
                    "{}{}",
                    text.text,
                    if text.truncated {
                        "\n\n… Preview truncated"
                    } else {
                        ""
                    }
                ),
                marks: text.marks,
            },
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
            pdf,
            message: String::new(),
            loading: false,
            selection: arke_ui::text_select::TextSelect::default(),
            scroll: gpui::ScrollHandle::new(),
            pictures: None,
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
                        this.selection.clear();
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

    fn page(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let remote = Rc::clone(&self.remote);
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let result = remote
                .execute(Command::PreviewPage {
                    path: path.clone(),
                    page,
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(reply) => match Self::new(remote, path, reply) {
                        Ok(preview) => {
                            this.data = preview.data;
                            this.pdf = preview.pdf;
                            this.message.clear();
                        }
                        Err(error) => this.message = error,
                    },
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_pictures(&mut self, cx: &mut Context<Self>) {
        if self.pictures.is_some() {
            return;
        }
        self.pictures = Some(std::collections::BTreeMap::default());
        let Data::Markdown(doc) = &self.data else {
            return;
        };
        let sources = doc.local_images();
        let folder = self
            .path
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .to_owned();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            for src in sources.into_iter().take(32) {
                let Some(relative) = arke_types::markdown::local_image_path(&src) else {
                    continue;
                };
                let path = format!("{folder}/{}", relative.to_string_lossy().replace('\\', "/"));
                if let Ok(Reply::Image(image)) = remote.execute(Command::Thumbnail { path }).await
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(image.png)
                {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(pictures) = &mut this.pictures {
                            pictures.insert(
                                src,
                                Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
                            );
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn content(&self) -> gpui::AnyElement {
        match &self.data {
            Data::Media(player) => player.element().into_any_element(),
            Data::Archive(archive) => archive_contents(archive),
            Data::Text { text, marks } => div()
                .font_family(theme::mono_font())
                .child(arke_ui::text_select::text_piece(
                    &self.selection,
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
            Data::Markdown(doc) => crate::markdown::document(
                doc,
                &self.pictures.clone().unwrap_or_default(),
                &self.selection,
            ),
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
                        .map(|block| document_block(block, self.zoom, &self.selection)),
                )
                .when(document.truncated, |view| {
                    view.child("… Native document preview limit reached")
                })
                .into_any_element(),
            Data::Office(OfficePreview::Workbook(book)) => workbook(book, &self.selection),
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
                                .child(arke_ui::text_select::text_piece(
                                    &self.selection,
                                    SharedString::from(slide.title.clone()),
                                    vec![],
                                )),
                        )
                        .children(slide.lines.iter().map(
                            |(level, line)| {
                                div().pl(px(f32::from(*level) * 16.)).child(
                                    arke_ui::text_select::text_piece(
                                        &self.selection,
                                        SharedString::from(format!("• {line}")),
                                        vec![],
                                    ),
                                )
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

fn archive_contents(archive: &arke_protocol::ArchivePreview) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(format!(
            "{} files · {} folders · {} bytes",
            archive.files, archive.directories, archive.size
        ))
        .children(archive.items.iter().map(|item| {
            div()
                .flex()
                .gap_2()
                .child(if item.directory { "▸" } else { "·" })
                .child(div().flex_1().child(item.path.clone()))
                .child(item.size.to_string())
        }))
        .when(!archive.complete, |view| {
            view.child("… Archive preview limit reached")
        })
        .into_any_element()
}

fn workbook(
    book: &arke_types::office::Workbook,
    select: &arke_ui::text_select::TextSelect,
) -> gpui::AnyElement {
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
                        .child(arke_ui::text_select::text_piece(
                            select,
                            SharedString::from(
                                cell.map_or("", |cell| cell.text.as_str()).to_owned(),
                            ),
                            vec![],
                        ))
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
        self.selection.begin_frame();
        self.load_pictures(cx);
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
        if let Some((page, pages)) = self.pdf {
            controls.push(
                Button::new("pdf-back", "Previous page")
                    .disabled(self.loading || page == 0)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.page(page.saturating_sub(1), cx)),
                    ),
            );
            controls.push(
                Button::new("pdf-next", format!("Next page · {} / {pages}", page + 1))
                    .disabled(self.loading || page + 1 >= pages)
                    .on_click(cx.listener(move |this, _, _, cx| this.page(page + 1, cx))),
            );
        }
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
                        this.selection.clear();
                        this.slide = this.slide.saturating_sub(1);
                        cx.notify();
                    })),
            );
            controls.push(
                Button::new("slide-next", "Next slide")
                    .disabled(self.slide + 1 >= length)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selection.clear();
                        this.slide = (this.slide + 1).min(length.saturating_sub(1));
                        cx.notify();
                    })),
            );
        }
        if matches!(
            self.data,
            Data::Text { .. } | Data::Markdown(_) | Data::Office(_)
        ) {
            controls.push(
                Button::new("select-preview-text", "Select all text")
                    .on_click(cx.listener(|this, _, _, cx| this.select_all(cx))),
            );
            controls.push(
                Button::new("copy-preview-text", "Copy selected text")
                    .disabled(self.selection.selected().is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.copy_selected(cx);
                    })),
            );
        }
        let content = self.selectable(self.content(), cx);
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
                    .track_scroll(&self.scroll)
                    .text_size(px(14. * self.zoom))
                    .p_2()
                    .child(content),
            )
            .when(!self.message.is_empty(), |view| {
                view.child(self.message.clone())
            })
    }
}

fn rich(spans: &[Span], select: &arke_ui::text_select::TextSelect) -> gpui::Div {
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
    arke_ui::text_select::text_piece(select, SharedString::from(text), highlights)
}
fn document_block(
    block: &Block,
    zoom: f32,
    select: &arke_ui::text_select::TextSelect,
) -> gpui::AnyElement {
    match block {
        Block::Heading { level, spans } => div()
            .text_size(px((24. - f32::from(*level).min(4.) * 2.) * zoom))
            .font_weight(FontWeight::BOLD)
            .child(rich(spans, select))
            .into_any_element(),
        Block::Paragraph(spans) => div()
            .min_h(px(8.))
            .child(rich(spans, select))
            .into_any_element(),
        Block::ListItem { depth, spans } => div()
            .flex()
            .gap_2()
            .pl(px(f32::from(*depth) * 16.))
            .child("•")
            .child(rich(spans, select))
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
                            .child(arke_ui::text_select::text_piece(
                                select,
                                SharedString::from(cell.clone()),
                                vec![],
                            ))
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
