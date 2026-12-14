//! Binary transfers do not pass through JSON or the UI process.
use crate::Service;
use arke_core::Fs as _;
use axum::{
    body::Body,
    extract::{Query, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use futures_util::StreamExt as _;
use serde::Deserialize;
use std::sync::Arc;
use tokio::io::AsyncWriteExt as _;
use tower::ServiceExt as _;
use tower_http::services::ServeFile;

const MAX_UPLOAD: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct FileQuery {
    path: String,
}

pub(crate) async fn download(
    State(service): State<Arc<Service>>,
    Query(query): Query<FileQuery>,
    request: Request,
) -> Result<Response, StatusCode> {
    if query.path.starts_with(crate::connections::PREFIX) {
        return crate::remote_transfer::download(
            service,
            query.path,
            request
                .headers()
                .get(header::RANGE)
                .and_then(|h| h.to_str().ok())
                .map(str::to_owned),
        )
        .await;
    }
    let path = tokio::task::spawn_blocking(move || {
        let path = service.root.resolve(&query.path, true)?;
        let entry = service.root.stat(&path)?;
        if entry.is_dir_like() || !path.is_file() {
            return Err(std::io::Error::other("Expected a regular file"));
        }
        Ok(path)
    })
    .await
    .map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_cause| StatusCode::NOT_FOUND)?;
    let name = path
        .file_name()
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_string_lossy();
    let disposition = format!(
        "attachment; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC)
    );
    let file = ServeFile::new(path);
    let mut response = file
        .oneshot(request)
        .await
        .map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
    Ok(response)
}

pub(crate) async fn upload(
    State(service): State<Arc<Service>>,
    Query(query): Query<FileQuery>,
    request: Request<Body>,
) -> Result<StatusCode, StatusCode> {
    let headers = request.headers();
    guard(headers)?;
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<u64>().ok())
        .is_some_and(|size| size > MAX_UPLOAD)
    {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    if query.path.starts_with(crate::connections::PREFIX) {
        return crate::remote_transfer::upload(service, query.path, request.into_body()).await;
    }
    let root = Arc::clone(&service.root);
    let (path, temporary, file) = tokio::task::spawn_blocking(move || {
        let path = root.resolve(&query.path, true)?;
        if path.try_exists()? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Destination exists",
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::other("Missing parent"))?;
        let temporary = crate::uploads::beside(parent)?;
        let file = temporary.reopen()?;
        Ok((path, temporary, file))
    })
    .await
    .map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_REQUEST
        }
    })?;
    receive(request.into_body(), file).await?;
    tokio::task::spawn_blocking(move || {
        service
            .root
            .check(&path)
            .map_err(|_cause| StatusCode::FORBIDDEN)?;
        temporary
            .persist_noclobber(path)
            .map_err(|_cause| StatusCode::CONFLICT)?;
        Ok::<_, StatusCode>(())
    })
    .await
    .map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(StatusCode::CREATED)
}

/// Writes need the custom header, which forces a cross-origin preflight the server never
/// grants, and must not come from another site.
pub(crate) fn guard(headers: &axum::http::HeaderMap) -> Result<(), StatusCode> {
    if headers.get("x-arke-request").and_then(|h| h.to_str().ok()) != Some("1")
        || headers
            .get("sec-fetch-site")
            .is_some_and(|h| h == "cross-site")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

pub(crate) async fn receive(body: Body, file: std::fs::File) -> Result<u64, StatusCode> {
    let mut output = tokio::fs::File::from_std(file);
    let mut stream = body.into_data_stream();
    let mut received = 0_u64;
    while let Some(block) = stream.next().await {
        let block = block.map_err(|_cause| StatusCode::BAD_REQUEST)?;
        received += block.len() as u64;
        if received > MAX_UPLOAD {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        output
            .write_all(&block)
            .await
            .map_err(|_cause| StatusCode::INSUFFICIENT_STORAGE)?;
    }
    output
        .flush()
        .await
        .map_err(|_cause| StatusCode::INSUFFICIENT_STORAGE)?;
    drop(output);
    Ok(received)
}
