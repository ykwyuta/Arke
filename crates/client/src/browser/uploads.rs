//! Uploads of files and folders of any size. Each file goes in pieces of [`PIECE`] bytes
//! (`/api/uploads`, see the server's `uploads.rs`), so no request is larger than the limits in
//! front of the server, a row under the files shows how far it got, and Cancel stops it between
//! pieces or in the middle of one. A piece the network drops is sent again.
use super::{Browser, HOME, UploadPicker, progress_bar};
use crate::transport::request;
use arke_protocol::Failure;
use arke_ui::components::{Button, ButtonVariant};
use arke_ui::theme;
use gpui::{Context, div, prelude::*};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

/// The most one request carries.
const PIECE: f64 = 8. * 1024. * 1024.;
/// How often a piece is tried before the upload gives up.
const TRIES: u32 = 4;

/// One file to send, and where it goes under the folder uploaded into (`a/b/name` for a file of
/// a folder).
pub(super) struct Item {
    file: web_sys::File,
    name: String,
}

/// An upload under way.
pub(super) struct Upload {
    id: u64,
    label: String,
    /// Bytes sent and to send.
    sent: u64,
    total: u64,
    /// What it is doing now.
    status: String,
    cancel: Rc<Cell<bool>>,
    abort: Option<web_sys::AbortController>,
}

/// What an upload did.
struct Outcome {
    files: usize,
    /// Names that were already there, left as they were.
    skipped: Vec<String>,
}

/// "1 file", "3 files".
fn files(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

fn encode(text: &str) -> String {
    js_sys::encode_uri_component(text)
        .as_string()
        .unwrap_or_default()
}

fn cancelled() -> Failure {
    Failure::new("cancelled", "Upload cancelled")
}

/// What an answer that is not a success means.
fn refused(status: u16, name: &str) -> Failure {
    let message = match status {
        403 => format!("{name}: uploading there is not allowed"),
        409 => format!("{name} is already there"),
        413 => format!("{name}: a piece was too large"),
        502 => format!("{name}: the remote location failed"),
        507 => format!("{name}: the server is out of space"),
        _ => format!("{name}: upload failed (HTTP {status})"),
    };
    Failure::new("upload", message)
}

/// Waits `ms` milliseconds.
async fn wait(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = JsFuture::from(promise).await;
}

async fn forget(id: &str) {
    let _ = request("DELETE", &format!("/api/uploads/{id}"), None, None).await;
}

/// Sends one file in pieces; `report` hears the bytes of it sent so far.
async fn send_file(
    item: &Item,
    folder: &str,
    cancel: &Cell<bool>,
    signal: Option<&web_sys::AbortSignal>,
    report: &mut dyn FnMut(u64, &str),
) -> Result<bool, Failure> {
    let size = item.file.size();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a file's size is a whole, non-negative number of bytes"
    )]
    let bytes = size as u64;
    let (status, body) = request(
        "POST",
        &format!(
            "/api/uploads?folder={}&name={}&size={bytes}",
            encode(folder),
            encode(&item.name)
        ),
        None,
        None,
    )
    .await?;
    if status == 409 {
        return Ok(false);
    }
    if status != 200 {
        return Err(refused(status, &item.name));
    }
    let id = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| value["id"].as_str().map(str::to_owned))
        .ok_or_else(|| Failure::new("upload", "The server's answer was not understood"))?;
    let mut offset = 0.;
    while offset < size {
        let end = (offset + PIECE).min(size);
        let piece = item
            .file
            .slice_with_f64_and_f64(offset, end)
            .map_err(|_error| Failure::new("upload", "The browser could not read the file"))?;
        let url = format!("/api/uploads/{id}?offset={offset}");
        let mut tries = 0;
        loop {
            if cancel.get() {
                forget(&id).await;
                return Err(cancelled());
            }
            tries += 1;
            match request("PUT", &url, Some(&piece), signal).await {
                Ok((204, _)) => break,
                Ok((status, _)) if status < 500 || tries >= TRIES => {
                    forget(&id).await;
                    return Err(refused(status, &item.name));
                }
                Err(error) if tries >= TRIES || cancel.get() => {
                    forget(&id).await;
                    return Err(if cancel.get() { cancelled() } else { error });
                }
                _ => wait(1000 * 2_i32.pow(tries)).await,
            }
        }
        offset = end;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "an offset into a file is a whole, non-negative number of bytes"
        )]
        report(offset as u64, "");
    }
    finish(&id, item, cancel, report).await
}

/// Ends an upload whose bytes all arrived: the file appears, or a remote location gets it.
async fn finish(
    id: &str,
    item: &Item,
    cancel: &Cell<bool>,
    report: &mut dyn FnMut(u64, &str),
) -> Result<bool, Failure> {
    let url = format!("/api/uploads/{id}");
    match request("POST", &url, None, None).await? {
        (201, _) => return Ok(true),
        (202, _) => (),
        (409, _) => {
            forget(id).await;
            return Ok(false);
        }
        (status, _) => {
            forget(id).await;
            return Err(refused(status, &item.name));
        }
    }
    loop {
        if cancel.get() {
            forget(id).await;
            return Err(cancelled());
        }
        wait(500).await;
        let (_, body) = request("GET", &url, None, None).await?;
        let status: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let done = status["done"].as_u64().unwrap_or(0);
        let size = status["size"].as_u64().unwrap_or(0).max(1);
        match status["state"].as_str() {
            Some("done") => {
                forget(id).await;
                return Ok(true);
            }
            Some("sending") => report(
                u64::MAX,
                &format!(
                    "Sending {} on to the remote location ({}%)",
                    item.name,
                    done * 100 / size
                ),
            ),
            _ => {
                forget(id).await;
                let error = status["error"].as_str().unwrap_or("failed");
                return Err(Failure::new("upload", format!("{}: {error}", item.name)));
            }
        }
    }
}

/// Sends the folders, then the files, into `folder`.
async fn send_all(
    items: &[Item],
    folders: &[String],
    folder: &str,
    cancel: &Cell<bool>,
    signal: Option<&web_sys::AbortSignal>,
    report: &mut dyn FnMut(u64, String),
) -> Result<Outcome, Failure> {
    for name in folders {
        let (status, _) = request(
            "POST",
            &format!(
                "/api/uploads/folder?folder={}&name={}",
                encode(folder),
                encode(name)
            ),
            None,
            None,
        )
        .await?;
        if status != 201 {
            return Err(refused(status, name));
        }
    }
    let mut outcome = Outcome {
        files: 0,
        skipped: vec![],
    };
    let mut before = 0;
    for (index, item) in items.iter().enumerate() {
        if cancel.get() {
            return Err(cancelled());
        }
        let counting = if items.len() == 1 {
            String::new()
        } else {
            format!("{} of {}: {}", index + 1, items.len(), item.name)
        };
        report(before, counting.clone());
        let sent = send_file(item, folder, cancel, signal, &mut |sent, status| {
            if sent == u64::MAX {
                report(u64::MAX, status.to_owned());
            } else {
                report(before + sent, counting.clone());
            }
        })
        .await?;
        if sent {
            outcome.files += 1;
        } else {
            outcome.skipped.push(item.name.clone());
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a file's size is a whole, non-negative number of bytes"
        )]
        let size = item.file.size() as u64;
        before += size;
    }
    Ok(outcome)
}

/// The files of a folder dropped on the page, and its empty folders, read from the browser's
/// entries for them; each name is its path under the dropped items.
async fn walk(entries: Vec<web_sys::FileSystemEntry>) -> (Vec<Item>, Vec<String>) {
    let mut items = vec![];
    let mut folders = vec![];
    let mut stack: Vec<(web_sys::FileSystemEntry, String)> = entries
        .into_iter()
        .map(|entry| (entry, String::new()))
        .collect();
    while let Some((entry, prefix)) = stack.pop() {
        let name = format!("{prefix}{}", entry.name());
        if entry.is_file() {
            let entry: web_sys::FileSystemFileEntry = entry.unchecked_into();
            let promise = js_sys::Promise::new(&mut |resolve, reject| {
                entry.file_with_callback_and_callback(&resolve, &reject);
            });
            if let Ok(file) = JsFuture::from(promise).await {
                items.push(Item {
                    file: file.unchecked_into(),
                    name,
                });
            }
        } else if entry.is_directory() {
            let entry: web_sys::FileSystemDirectoryEntry = entry.unchecked_into();
            let reader = entry.create_reader();
            let mut empty = true;
            // A reader gives a folder's entries a batch at a time, then an empty batch.
            loop {
                let promise = js_sys::Promise::new(&mut |resolve, reject| {
                    let _ = reader.read_entries_with_callback_and_callback(&resolve, &reject);
                });
                let Ok(batch) = JsFuture::from(promise).await else {
                    break;
                };
                let batch: js_sys::Array = batch.unchecked_into();
                if batch.length() == 0 {
                    break;
                }
                empty = false;
                for child in batch.iter() {
                    stack.push((child.unchecked_into(), format!("{name}/")));
                }
            }
            if empty {
                folders.push(name);
            }
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    (items, folders)
}

impl Browser {
    /// A hidden file input that uploads what is picked in it to the active pane's folder;
    /// `directory` picks a whole folder instead of files.
    pub(super) fn make_upload_picker(cx: &Context<Self>, directory: bool) -> Option<UploadPicker> {
        let document = web_sys::window()?.document()?;
        let input: web_sys::HtmlInputElement =
            document.create_element("input").ok()?.dyn_into().ok()?;
        input.set_type("file");
        input.set_multiple(true);
        input.set_hidden(true);
        input.set_webkitdirectory(directory);
        input.set_id(if directory {
            "arke-upload-folder"
        } else {
            "arke-upload"
        });
        if let Some(body) = document.body() {
            let _ = body.append_child(&input);
        }
        let target = input.clone();
        let weak = cx.weak_entity();
        let mut async_cx = cx.to_async();
        let handler = Closure::new(move |_: web_sys::Event| {
            if let Some(files) = target.files() {
                let items = (0..files.length())
                    .filter_map(|index| files.get(index))
                    .map(|file| {
                        // A folder's files say where in it they are.
                        let name = js_sys::Reflect::get(&file, &"webkitRelativePath".into())
                            .ok()
                            .and_then(|path| path.as_string())
                            .filter(|path| !path.is_empty())
                            .unwrap_or_else(|| file.name());
                        Item { file, name }
                    })
                    .collect();
                target.set_value("");
                let _ = weak.update(&mut async_cx, |this: &mut Self, cx| {
                    this.upload(items, vec![], cx);
                });
            }
        });
        input.set_onchange(Some(handler.as_ref().unchecked_ref()));
        Some(UploadPicker {
            input,
            _handler: handler,
        })
    }

    /// Uploads files dropped on the page: whole folders when the browser gives their entries.
    pub(super) fn upload_drop(data: &web_sys::DataTransfer, cx: &mut Context<Self>) {
        let list = data.items();
        // Entries must be taken while the drop event lasts.
        let entries: Vec<_> = (0..list.length())
            .filter_map(|index| list.get(index))
            .filter(|item| item.kind() == "file")
            .filter_map(|item| item.webkit_get_as_entry().ok().flatten())
            .collect();
        if entries.is_empty() {
            let Some(files) = data.files() else {
                return;
            };
            let items: Vec<_> = (0..files.length())
                .filter_map(|index| files.get(index))
                .map(|file| Item {
                    name: file.name(),
                    file,
                })
                .collect();
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| this.upload(items, vec![], cx));
            })
            .detach();
            return;
        }
        cx.spawn(async move |this, cx| {
            let (items, folders) = walk(entries).await;
            let _ = this.update(cx, |this, cx| this.upload(items, folders, cx));
        })
        .detach();
    }

    /// Sends `items` and creates `folders` in the active pane's folder, with a row that shows
    /// how far it got.
    pub(super) fn upload(
        &mut self,
        items: Vec<Item>,
        folders: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() && folders.is_empty() {
            return;
        }
        let folder = self.tabs[self.tab].panes[self.active].listing.path.clone();
        if folder == HOME {
            self.message = "Open a folder to upload into".into();
            cx.notify();
            return;
        }
        let tab = self.tab;
        let pane = self.active;
        let id = self
            .uploads
            .iter()
            .map(|upload| upload.id + 1)
            .max()
            .unwrap_or(0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a file's size is a whole, non-negative number of bytes"
        )]
        let total = items.iter().map(|item| item.file.size() as u64).sum();
        let into = folder
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("This server");
        let label = match (items.len(), items.first()) {
            (1, Some(item)) => format!("Uploading {} to {into}", item.name),
            (count, _) => format!("Uploading {} to {into}", files(count)),
        };
        let cancel = Rc::new(Cell::new(false));
        let abort = web_sys::AbortController::new().ok();
        let signal = abort.as_ref().map(web_sys::AbortController::signal);
        self.uploads.push(Upload {
            id,
            label,
            sent: 0,
            total,
            status: String::new(),
            cancel: Rc::clone(&cancel),
            abort,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = send_all(
                &items,
                &folders,
                &folder,
                &cancel,
                signal.as_ref(),
                &mut |sent, status| {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(upload) = this.uploads.iter_mut().find(|u| u.id == id) {
                            if sent != u64::MAX {
                                upload.sent = sent;
                            }
                            upload.status = status;
                            cx.notify();
                        }
                    });
                },
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                this.uploads.retain(|upload| upload.id != id);
                this.load(tab, pane, cx);
                this.kept_message = Some(folder.clone());
                this.message = match outcome {
                    Ok(outcome) if outcome.skipped.is_empty() => {
                        format!("Uploaded {}", files(outcome.files))
                    }
                    Ok(outcome) => format!(
                        "Uploaded {}; {} already there and left as they were: {}",
                        files(outcome.files),
                        files(outcome.skipped.len()),
                        outcome.skipped.join(", ")
                    ),
                    Err(error) => error.message,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// A row for each upload under way, with Cancel.
    pub(super) fn upload_views(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.uploads
            .iter()
            .map(|upload| {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a progress bar's fraction needs no exact count"
                )]
                let fraction = if upload.total == 0 {
                    1.
                } else {
                    (upload.sent as f32 / upload.total as f32).clamp(0., 1.)
                };
                let cancel = Rc::clone(&upload.cancel);
                let abort = upload.abort.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::list_inset())
                    .py(theme::s_4())
                    .text_size(theme::fs_13())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if upload.status.is_empty() {
                                upload.label.clone()
                            } else {
                                format!("{} · {}", upload.label, upload.status)
                            }),
                    )
                    .child(progress_bar(fraction))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{} of {}",
                                super::format_size(upload.sent),
                                super::format_size(upload.total)
                            )),
                    )
                    .child(
                        Button::new(("cancel-upload", upload.id), "Cancel")
                            .variant(ButtonVariant::Subtle)
                            .disabled(upload.cancel.get())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cancel.set(true);
                                if let Some(abort) = &abort {
                                    abort.abort();
                                }
                                cx.notify();
                            })),
                    )
            })
            .collect()
    }
}
