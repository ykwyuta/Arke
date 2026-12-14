//! Folders and several items download as one zip, written while it is sent: the first bytes go
//! out at once, nothing is kept on the server, and the browser's own download list shows how
//! far it got and can cancel it, which stops the writing. Already compressed formats (photos,
//! video, archives) are stored, the rest deflated.
//!
//! `GET /api/zip?folder=&name=&name=…` zips the named items of one folder, local or remote.
//! Symbolic links and items that can't be read are left out.
use crate::Service;
use arke_core::remote::RemoteUrl;
use axum::{
    body::{Body, Bytes},
    extract::{RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;
use zip::write::SimpleFileOptions;

/// What the zip writer has written goes out in blocks of this size.
const BLOCK: usize = 256 * 1024;

/// What the zip writer writes, sent on to the response a block at a time. Once the browser has
/// gone, writing fails and the zip stops.
struct Channel {
    sender: tokio::sync::mpsc::Sender<io::Result<Bytes>>,
    block: Vec<u8>,
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.block.extend_from_slice(data);
        if self.block.len() >= BLOCK {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.block.is_empty() {
            let block = Bytes::from(std::mem::take(&mut self.block));
            self.sender
                .blocking_send(Ok(block))
                .map_err(|_gone| io::Error::new(io::ErrorKind::BrokenPipe, "download stopped"))?;
        }
        Ok(())
    }
}

type Zip = zip::ZipWriter<zip::write::StreamWriter<Channel>>;

enum Source {
    Local(PathBuf),
    Remote(Arc<arke_remote::Remotes>, RemoteUrl, arke_core::Entry),
}

/// The folder and the names a query gives.
fn query(raw: Option<&str>) -> Result<(String, Vec<String>), StatusCode> {
    let mut folder = None;
    let mut names = vec![];
    for pair in raw.unwrap_or_default().split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = percent_encoding::percent_decode_str(&value.replace('+', " "))
            .decode_utf8()
            .map_err(|_invalid| StatusCode::BAD_REQUEST)?
            .into_owned();
        match key {
            "folder" => folder = Some(value),
            "name" => names.push(value),
            _ => (),
        }
    }
    let folder = folder.ok_or(StatusCode::BAD_REQUEST)?;
    if names.is_empty()
        || names
            .iter()
            .any(|name| name.is_empty() || name.contains('/') || name == "." || name == "..")
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok((folder, names))
}

/// Each named item, refused when one is missing or outside what is shared.
fn sources(service: &Service, folder: &str, names: &[String]) -> Result<Vec<Source>, StatusCode> {
    let folder = folder.trim_end_matches('/');
    names
        .iter()
        .map(|name| {
            let path = format!("{folder}/{name}");
            if folder.starts_with(crate::connections::PREFIX) {
                let hub = service
                    .connections
                    .hub()
                    .map_err(|_failure| StatusCode::BAD_GATEWAY)?;
                let url = service
                    .connections
                    .resolve(&path)
                    .map_err(|_failure| StatusCode::NOT_FOUND)?;
                let entry = hub.stat(&url).map_err(|_error| StatusCode::NOT_FOUND)?;
                return Ok(Source::Remote(hub, url, entry));
            }
            let native = service
                .root
                .resolve(&path, true)
                .map_err(|_denied| StatusCode::NOT_FOUND)?;
            std::fs::symlink_metadata(&native).map_err(|_missing| StatusCode::NOT_FOUND)?;
            Ok(Source::Local(native))
        })
        .collect()
}

fn options(name: &str, modified: Option<SystemTime>, size: u64) -> SimpleFileOptions {
    let method = if arke_core::archive::is_precompressed(name) {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };
    let options = SimpleFileOptions::default()
        .compression_method(method)
        .large_file(size >= u64::from(u32::MAX));
    if let Some([year, month, day, hour, minute, second]) =
        modified.and_then(crate::archive_ops::local_time)
        && let (Ok(month), Ok(day), Ok(hour), Ok(minute), Ok(second)) = (
            u8::try_from(month),
            u8::try_from(day),
            u8::try_from(hour),
            u8::try_from(minute),
            u8::try_from(second),
        )
        && let Ok(time) = zip::DateTime::from_date_and_time(year, month, day, hour, minute, second)
    {
        options.last_modified_time(time)
    } else {
        options
    }
}

/// A local item and, for a folder, everything in it.
fn add_local(
    zip: &mut Zip,
    root: &crate::root::Root,
    path: PathBuf,
    name: String,
) -> io::Result<()> {
    let mut stack = vec![(path, name)];
    while let Some((path, name)) = stack.pop() {
        // Leaves out links and whatever is outside the shared folder.
        if root.check(&path).is_err() {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let modified = metadata.modified().ok();
        if metadata.is_dir() {
            zip.add_directory(format!("{name}/"), options(&name, modified, 0))?;
            let Ok(children) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut children: Vec<_> = children
                .filter_map(Result::ok)
                .map(|child| child.file_name())
                .collect();
            children.sort();
            for child in children.into_iter().rev() {
                let child_name = format!("{name}/{}", child.to_string_lossy());
                stack.push((path.join(child), child_name));
            }
        } else if metadata.is_file() {
            let Ok(mut file) = std::fs::File::open(&path) else {
                continue;
            };
            zip.start_file(name.as_str(), options(&name, modified, metadata.len()))?;
            io::copy(&mut file, zip)?;
        }
    }
    Ok(())
}

/// A remote item and, for a folder, everything in it.
fn add_remote(
    zip: &mut Zip,
    hub: &arke_remote::Remotes,
    url: RemoteUrl,
    entry: &arke_core::Entry,
    name: String,
) -> io::Result<()> {
    let mut stack = vec![(url, name, entry.is_dir_like(), entry.modified, entry.size)];
    while let Some((url, name, folder, modified, size)) = stack.pop() {
        if folder {
            zip.add_directory(format!("{name}/"), options(&name, modified, 0))?;
            let Ok(mut children) = hub.list(&url) else {
                continue;
            };
            children.sort_by(|a, b| b.name.cmp(&a.name));
            for child in children {
                stack.push((
                    url.join(&child.name),
                    format!("{name}/{}", child.name),
                    child.is_dir_like(),
                    child.modified,
                    child.size,
                ));
            }
        } else {
            zip.start_file(name.as_str(), options(&name, modified, size))?;
            hub.download_to(&url, zip, &arke_remote::NoProgress)
                .map_err(io::Error::other)?;
        }
    }
    Ok(())
}

fn write(
    service: &Service,
    sources: Vec<Source>,
    names: Vec<String>,
    out: Channel,
) -> io::Result<()> {
    let mut zip = zip::ZipWriter::new_stream(out);
    for (source, name) in sources.into_iter().zip(names) {
        match source {
            Source::Local(path) => add_local(&mut zip, &service.root, path, name)?,
            Source::Remote(hub, url, entry) => add_remote(&mut zip, &hub, url, &entry, name)?,
        }
    }
    zip.finish()?.into_inner().flush()
}

pub(crate) async fn download(
    State(service): State<Arc<Service>>,
    RawQuery(raw): RawQuery,
) -> Result<Response, StatusCode> {
    let (folder, names) = query(raw.as_deref())?;
    let sources = tokio::task::spawn_blocking({
        let service = Arc::clone(&service);
        let (folder, names) = (folder.clone(), names.clone());
        move || sources(&service, &folder, &names)
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)??;
    // One item is named after itself; several after their folder.
    let title = match names.as_slice() {
        [name] => name.clone(),
        _ => folder
            .rsplit('/')
            .find(|part| !part.is_empty() && !part.ends_with(':'))
            .unwrap_or("Files")
            .to_owned(),
    };
    let (sender, receiver) = tokio::sync::mpsc::channel(8);
    let errors = sender.clone();
    tokio::task::spawn_blocking(move || {
        let out = Channel {
            sender,
            block: Vec::with_capacity(BLOCK),
        };
        if let Err(error) = write(&service, sources, names, out) {
            // A zip that broke off must not look complete.
            let _ = errors.blocking_send(Err(error));
        }
    });
    let body = Body::from_stream(futures_util::stream::unfold(
        receiver,
        |mut receiver| async move { receiver.recv().await.map(|block| (block, receiver)) },
    ));
    let disposition = format!(
        "attachment; filename*=UTF-8''{}.zip",
        percent_encoding::utf8_percent_encode(&title, percent_encoding::NON_ALPHANUMERIC)
    );
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
    Ok(response)
}
