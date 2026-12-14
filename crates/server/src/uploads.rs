//! Uploads in pieces. No request carries more than [`PIECE`] bytes, so a file of any size gets
//! past the request-size limit in front of the server (Cloudflare's is 100 MB). The browser shows
//! how far it got and can stop between pieces, and a piece that fails can be sent again.
//!
//! `POST /api/uploads?folder=&name=&size=` opens an upload and answers its id; `name` may hold
//! `/`, for a file inside a folder being uploaded, and missing folders on the way are created.
//! `PUT /api/uploads/{id}?offset=` adds a piece. `POST /api/uploads/{id}` finishes: a local file
//! appears at once (201); a remote one is sent on in the background (202) and
//! `GET /api/uploads/{id}` says how far that got. `DELETE /api/uploads/{id}` cancels.
//! `POST /api/uploads/folder?folder=&name=` creates a folder (an empty one in an upload).
use crate::Service;
use arke_core::remote::RemoteUrl;
use arke_remote::RemoteError;
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, Request, State},
    http::StatusCode,
};
use futures_util::StreamExt as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{BuildHasher as _, Hasher as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt as _, AsyncWriteExt as _};

/// The most one piece may carry.
pub(crate) const PIECE: u64 = 32 * 1024 * 1024;
/// An upload nobody touched for this long (a closed page, a lost connection) is dropped, with
/// what it received.
const IDLE: Duration = Duration::from_mins(10);

enum Target {
    Local(std::path::PathBuf),
    Remote(Arc<arke_remote::Remotes>, RemoteUrl),
}

struct Receiving {
    target: Target,
    temporary: tempfile::NamedTempFile,
    file: tokio::fs::File,
    size: u64,
    received: u64,
}

/// A finished upload still being sent on to a remote location.
#[derive(Default)]
struct Sending {
    cancel: AtomicBool,
    sent: AtomicU64,
    outcome: Mutex<Option<Result<(), String>>>,
}

impl arke_remote::TransferSink for Sending {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn add_bytes(&self, n: u64) {
        self.sent.fetch_add(n, Ordering::Relaxed);
    }
}

enum Slot {
    Receiving(Arc<tokio::sync::Mutex<Receiving>>),
    Sending(Arc<Sending>, u64),
}

/// The open uploads.
#[derive(Default)]
pub(crate) struct Uploads {
    slots: Mutex<HashMap<String, (Slot, Instant)>>,
}

/// Drops the uploads left idle, except those still being sent on.
fn prune(slots: &mut HashMap<String, (Slot, Instant)>) {
    slots.retain(|_, (slot, touched)| {
        touched.elapsed() < IDLE
            || matches!(slot, Slot::Sending(sending, _) if sending.outcome.lock().is_none())
    });
}

impl Uploads {
    fn receiving(&self, id: &str) -> Result<Arc<tokio::sync::Mutex<Receiving>>, StatusCode> {
        let mut slots = self.slots.lock();
        prune(&mut slots);
        match slots.get_mut(id) {
            Some((Slot::Receiving(upload), touched)) => {
                *touched = Instant::now();
                Ok(Arc::clone(upload))
            }
            Some(_) => Err(StatusCode::CONFLICT),
            None => Err(StatusCode::NOT_FOUND),
        }
    }

    fn open(&self, upload: Receiving) -> String {
        let mut slots = self.slots.lock();
        prune(&mut slots);
        let id = loop {
            let mut hasher = std::hash::RandomState::new().build_hasher();
            hasher.write_usize(slots.len());
            let id = format!("{:016x}", hasher.finish());
            if !slots.contains_key(&id) {
                break id;
            }
        };
        slots.insert(
            id.clone(),
            (
                Slot::Receiving(Arc::new(tokio::sync::Mutex::new(upload))),
                Instant::now(),
            ),
        );
        id
    }
}

#[derive(Deserialize)]
pub(crate) struct Open {
    folder: String,
    name: String,
    #[serde(default)]
    size: u64,
}

#[derive(Serialize)]
pub(crate) struct Opened {
    id: String,
}

#[derive(Deserialize)]
pub(crate) struct Piece {
    offset: u64,
}

/// How far an upload got.
#[derive(Serialize)]
pub(crate) struct Status {
    /// `receiving`, `sending`, `done` or `failed`.
    state: &'static str,
    /// Bytes received from the browser, or sent on to the remote location.
    done: u64,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// The destination `name` names inside `folder`, with the folders on the way created.
fn destination(service: &Service, folder: &str, name: &str) -> Result<Target, StatusCode> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let folder = folder.trim_end_matches('/');
    let mut path = folder.to_owned();
    let mut folders = Vec::new();
    for part in &parts {
        path.push('/');
        path.push_str(part);
        folders.push(path.clone());
    }
    let file = folders.pop().ok_or(StatusCode::BAD_REQUEST)?;
    if folder.starts_with(crate::connections::PREFIX) {
        let hub = service
            .connections
            .hub()
            .map_err(|_failure| StatusCode::BAD_GATEWAY)?;
        let resolve = |path: &str| {
            service
                .connections
                .resolve(path)
                .map_err(|_failure| StatusCode::BAD_REQUEST)
        };
        resolve(folder)?;
        for path in &folders {
            remote_folder(&hub, &resolve(path)?)?;
        }
        let url = resolve(&file)?;
        return Ok(Target::Remote(hub, url));
    }
    for path in &folders {
        local_folder(service, path)?;
    }
    service
        .root
        .resolve(&file, true)
        .map(Target::Local)
        .map_err(|_denied| StatusCode::FORBIDDEN)
}

fn local_folder(service: &Service, path: &str) -> Result<(), StatusCode> {
    let native = service
        .root
        .resolve(path, true)
        .map_err(|_denied| StatusCode::FORBIDDEN)?;
    match std::fs::create_dir(&native) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && native.is_dir() => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StatusCode::CONFLICT);
        }
        Err(_error) => return Err(StatusCode::INSUFFICIENT_STORAGE),
    }
    service
        .root
        .check(&native)
        .map_err(|_denied| StatusCode::FORBIDDEN)
}

fn remote_folder(hub: &arke_remote::Remotes, url: &RemoteUrl) -> Result<(), StatusCode> {
    match hub.mkdir(url) {
        Ok(()) => Ok(()),
        Err(RemoteError::Exists) => match hub.stat(url) {
            Ok(entry) if entry.is_dir_like() => Ok(()),
            Ok(_) => Err(StatusCode::CONFLICT),
            Err(_error) => Err(StatusCode::BAD_GATEWAY),
        },
        Err(RemoteError::Denied | RemoteError::ReadOnly) => Err(StatusCode::FORBIDDEN),
        Err(_error) => Err(StatusCode::BAD_GATEWAY),
    }
}

/// Where a new file will go, refused when something is already there; and a temporary file
/// for its bytes, beside it when it is local so that finishing is a rename.
fn prepare(service: &Service, query: &Open) -> Result<Receiving, StatusCode> {
    let target = destination(service, &query.folder, &query.name)?;
    let temporary = match &target {
        Target::Local(path) => {
            if path.try_exists().map_err(|_io| StatusCode::FORBIDDEN)? {
                return Err(StatusCode::CONFLICT);
            }
            let parent = path.parent().ok_or(StatusCode::BAD_REQUEST)?;
            beside(parent)
        }
        Target::Remote(hub, url) => {
            match hub.stat(url) {
                Err(RemoteError::NotFound) => (),
                Ok(_) => return Err(StatusCode::CONFLICT),
                Err(_error) => return Err(StatusCode::BAD_GATEWAY),
            }
            tempfile::NamedTempFile::new()
        }
    }
    .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
    let file = temporary
        .reopen()
        .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
    Ok(Receiving {
        target,
        temporary,
        file: tokio::fs::File::from_std(file),
        size: query.size,
        received: 0,
    })
}

/// A temporary file in `parent` for an uploaded file's bytes. It gets the permissions any new
/// file there would (the process's umask applies), not a temporary file's private ones.
pub(crate) fn beside(parent: &std::path::Path) -> std::io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".arke-upload-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(parent)
}

pub(crate) async fn open(
    State(service): State<Arc<Service>>,
    Query(query): Query<Open>,
    request: Request,
) -> Result<Json<Opened>, StatusCode> {
    crate::transfer::guard(request.headers())?;
    let upload = tokio::task::spawn_blocking({
        let service = Arc::clone(&service);
        move || prepare(&service, &query)
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(Json(Opened {
        id: service.uploads.open(upload),
    }))
}

pub(crate) async fn folder(
    State(service): State<Arc<Service>>,
    Query(query): Query<Open>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    crate::transfer::guard(request.headers())?;
    tokio::task::spawn_blocking(move || {
        let name = query.name.trim_end_matches('/');
        let path = format!("{}/{name}", query.folder.trim_end_matches('/'));
        // The folders on the way, as for a file, then the folder itself.
        match destination(&service, &query.folder, name)? {
            Target::Local(_) => local_folder(&service, &path),
            Target::Remote(hub, url) => remote_folder(&hub, &url),
        }
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(StatusCode::CREATED)
}

pub(crate) async fn piece(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
    Query(query): Query<Piece>,
    request: Request<Body>,
) -> Result<StatusCode, StatusCode> {
    crate::transfer::guard(request.headers())?;
    let upload = service.uploads.receiving(&id)?;
    // One piece at a time.
    let mut upload = upload.try_lock().map_err(|_busy| StatusCode::CONFLICT)?;
    if query.offset != upload.received {
        return Err(StatusCode::CONFLICT);
    }
    let start = upload.received;
    let limit = (upload.size - start).min(PIECE);
    let result = write(&mut upload.file, start, limit, request.into_body()).await;
    let outcome = match result {
        Ok(n) => {
            upload.received += n;
            Ok(StatusCode::NO_CONTENT)
        }
        Err(status) => {
            // What came of a broken piece is dropped, so it can be sent again.
            let _ = upload.file.set_len(start).await;
            Err(status)
        }
    };
    drop(upload);
    outcome
}

async fn write(
    file: &mut tokio::fs::File,
    start: u64,
    limit: u64,
    body: Body,
) -> Result<u64, StatusCode> {
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
    let mut stream = body.into_data_stream();
    let mut received = 0_u64;
    while let Some(block) = stream.next().await {
        let block = block.map_err(|_cause| StatusCode::BAD_REQUEST)?;
        received += block.len() as u64;
        if received > limit {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        file.write_all(&block)
            .await
            .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
    }
    file.flush()
        .await
        .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
    Ok(received)
}

pub(crate) async fn finish(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    crate::transfer::guard(request.headers())?;
    let complete = {
        let upload = service.uploads.receiving(&id)?;
        let guard = upload.try_lock().map_err(|_busy| StatusCode::CONFLICT)?;
        guard.received == guard.size
    };
    if !complete {
        return Err(StatusCode::CONFLICT);
    }
    let upload = {
        let Some((Slot::Receiving(upload), _)) = service.uploads.slots.lock().remove(&id) else {
            return Err(StatusCode::CONFLICT);
        };
        Arc::try_unwrap(upload)
            .map_err(|_busy| StatusCode::CONFLICT)?
            .into_inner()
    };
    let Receiving {
        target,
        temporary,
        file,
        size,
        ..
    } = upload;
    drop(file);
    match target {
        Target::Local(path) => tokio::task::spawn_blocking(move || {
            service
                .root
                .check(&path)
                .map_err(|_denied| StatusCode::FORBIDDEN)?;
            temporary
                .persist_noclobber(path)
                .map_err(|_exists| StatusCode::CONFLICT)?;
            Ok(StatusCode::CREATED)
        })
        .await
        .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)?,
        Target::Remote(hub, url) => {
            let sending = Arc::new(Sending::default());
            service.uploads.slots.lock().insert(
                id,
                (Slot::Sending(Arc::clone(&sending), size), Instant::now()),
            );
            tokio::task::spawn_blocking(move || {
                let outcome = std::fs::File::open(temporary.path())
                    .map_err(RemoteError::from)
                    .and_then(|mut file| hub.upload_new_file(&url, &mut file, size, &*sending));
                drop(temporary);
                *sending.outcome.lock() = Some(outcome.map_err(|error| error.to_string()));
            });
            Ok(StatusCode::ACCEPTED)
        }
    }
}

pub(crate) async fn status(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
) -> Result<Json<Status>, StatusCode> {
    let slots = service.uploads.slots.lock();
    let status = match slots.get(&id).map(|(slot, _)| slot) {
        None => return Err(StatusCode::NOT_FOUND),
        Some(Slot::Receiving(upload)) => {
            let (done, size) = upload
                .try_lock()
                .map_or((0, 0), |upload| (upload.received, upload.size));
            Status {
                state: "receiving",
                done,
                size,
                error: None,
            }
        }
        Some(Slot::Sending(sending, size)) => {
            let outcome = sending.outcome.lock().clone();
            Status {
                state: match outcome {
                    None => "sending",
                    Some(Ok(())) => "done",
                    Some(Err(_)) => "failed",
                },
                done: sending.sent.load(Ordering::Relaxed),
                size: *size,
                error: outcome.and_then(Result::err),
            }
        }
    };
    drop(slots);
    Ok(Json(status))
}

pub(crate) async fn cancel(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    crate::transfer::guard(request.headers())?;
    let slot = service.uploads.slots.lock().remove(&id);
    match slot {
        None => Err(StatusCode::NOT_FOUND),
        // The temporary file goes once a piece being written lets go of it.
        Some((Slot::Receiving(_), _)) => Ok(StatusCode::NO_CONTENT),
        Some((Slot::Sending(sending, _), _)) => {
            sending.cancel.store(true, Ordering::Relaxed);
            Ok(StatusCode::NO_CONTENT)
        }
    }
}
