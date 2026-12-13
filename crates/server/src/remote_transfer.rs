//! Bounded streaming between an HTTP client and the native remote transfer engine.
use crate::{Service, connections::remote_error};
use arke_remote::{RemoteError, TransferSink};
use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use std::io::{self, Write};
use std::sync::Arc;

struct DownloadWriter(tokio::sync::mpsc::Sender<Result<Bytes, io::Error>>);
impl Write for DownloadWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(bytes)))
            .map_err(|_closed| {
                io::Error::new(io::ErrorKind::BrokenPipe, "Download client disconnected")
            })?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct DownloadProgress(tokio::sync::mpsc::Sender<Result<Bytes, io::Error>>);
impl TransferSink for DownloadProgress {
    fn cancelled(&self) -> bool {
        self.0.is_closed()
    }
    fn add_bytes(&self, _: u64) {}
}

pub(crate) async fn download(service: Arc<Service>, path: String) -> Result<Response, StatusCode> {
    let (hub, url, entry) = tokio::task::spawn_blocking(move || {
        let hub = service.connections.hub()?;
        let url = service.connections.resolve(&path)?;
        let entry = hub.stat(&url).map_err(remote_error)?;
        if entry.is_dir_like() {
            return Err(arke_protocol::Failure::new(
                "invalid",
                "Open the folder to download a file",
            ));
        }
        Ok((hub, url, entry))
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_remote| StatusCode::BAD_GATEWAY)?;
    let (sender, receiver) = tokio::sync::mpsc::channel(2);
    let progress = DownloadProgress(sender.clone());
    tokio::task::spawn_blocking(move || {
        let mut writer = DownloadWriter(sender.clone());
        if let Err(error) = hub.download_to(&url, &mut writer, &progress) {
            let _ = sender.blocking_send(Err(io::Error::other(error.to_string())));
        }
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|block| (block, receiver))
    });
    let mut response = Response::new(Body::from_stream(stream));
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(entry.size));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    let disposition = format!(
        "attachment; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(&entry.name, percent_encoding::NON_ALPHANUMERIC)
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(|_header| StatusCode::BAD_REQUEST)?,
    );
    Ok(response)
}

pub(crate) async fn upload(
    service: Arc<Service>,
    path: String,
    body: Body,
) -> Result<StatusCode, StatusCode> {
    let (hub, url, temporary, file) = tokio::task::spawn_blocking(move || {
        let hub = service
            .connections
            .hub()
            .map_err(|_remote| StatusCode::BAD_GATEWAY)?;
        let url = service
            .connections
            .resolve(&path)
            .map_err(|_remote| StatusCode::BAD_REQUEST)?;
        match hub.stat(&url) {
            Err(RemoteError::NotFound) => (),
            Ok(_) => return Err(StatusCode::CONFLICT),
            Err(_error) => return Err(StatusCode::BAD_GATEWAY),
        }
        let temporary =
            tempfile::NamedTempFile::new().map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
        let file = temporary
            .reopen()
            .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
        Ok((hub, url, temporary, file))
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)??;
    let received = crate::transfer::receive(body, file).await?;
    tokio::task::spawn_blocking(move || {
        let mut file = std::fs::File::open(temporary.path())
            .map_err(|_io| StatusCode::INSUFFICIENT_STORAGE)?;
        hub.upload_new_file(&url, &mut file, received, &arke_remote::NoProgress)
            .map_err(|error| {
                if matches!(error, RemoteError::Exists) {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_GATEWAY
                }
            })
    })
    .await
    .map_err(|_worker| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(StatusCode::CREATED)
}
