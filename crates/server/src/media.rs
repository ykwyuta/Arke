//! Same-origin playable streams, separate from attachment downloads.
use crate::Service;
use arke_core::Fs as _;
use axum::{
    extract::{Query, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use serde::Deserialize;
use std::sync::Arc;
use tower::ServiceExt as _;

#[derive(Deserialize)]
pub(crate) struct MediaQuery {
    path: String,
}

pub(crate) fn mime(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" | "aac" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

pub(crate) async fn stream(
    State(service): State<Arc<Service>>,
    Query(query): Query<MediaQuery>,
    request: Request,
) -> Result<Response, StatusCode> {
    let remote = query.path.starts_with(crate::connections::PREFIX);
    let path = query.path.clone();
    let (local, kind, content_type) = tokio::task::spawn_blocking({
        let service = Arc::clone(&service);
        move || {
            let entry = if remote {
                service
                    .connections
                    .hub()
                    .map_err(|_e| StatusCode::BAD_GATEWAY)?
                    .stat(
                        &service
                            .connections
                            .resolve(&path)
                            .map_err(|_e| StatusCode::BAD_REQUEST)?,
                    )
                    .map_err(|_e| StatusCode::BAD_GATEWAY)?
            } else {
                let p = service
                    .root
                    .resolve(&path, true)
                    .map_err(|_e| StatusCode::NOT_FOUND)?;
                service.root.stat(&p).map_err(|_e| StatusCode::NOT_FOUND)?
            };
            let kind = arke_core::filetype::file_kind(&entry);
            let content_type = mime(entry.extension());
            let local = if remote {
                None
            } else {
                Some(
                    service
                        .root
                        .resolve(&path, true)
                        .map_err(|_e| StatusCode::NOT_FOUND)?,
                )
            };
            Ok::<_, StatusCode>((local, kind, content_type))
        }
    })
    .await
    .map_err(|_e| StatusCode::INTERNAL_SERVER_ERROR)??;
    if !matches!(
        kind,
        arke_types::FileKind::Audio | arke_types::FileKind::Video
    ) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let mut response = if let Some(local) = local {
        tower_http::services::ServeFile::new(local)
            .oneshot(request)
            .await
            .map_err(|_e| StatusCode::INTERNAL_SERVER_ERROR)?
            .into_response()
    } else {
        crate::remote_transfer::download(
            service,
            query.path,
            request
                .headers()
                .get(header::RANGE)
                .and_then(|h| h.to_str().ok())
                .map(str::to_owned),
        )
        .await?
    };
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().remove(header::CONTENT_DISPOSITION);
    Ok(response)
}
