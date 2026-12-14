//! Native service boundary for browser and other remote clients.
mod archive_ops;
mod connections;
mod history;
mod jobs;
mod media;
mod plans;
mod preview;
mod recycle_bin;
mod remote_ops;
mod remote_transfer;
mod rich_preview;
mod root;
mod service;
mod terminal_socket;
mod terminals;
mod transfer;
mod uploads;
mod watches;
mod workspace;
mod zip_download;

use arke_protocol::{Request, Response};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    routing::{get, post, put},
};
use std::sync::Arc;
use tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer};

pub use service::Service;

/// Build an HTTP endpoint and serve a compiled WASM client's assets.
/// No login or CORS is provided: the deployment delegates authentication to Cloudflare.
pub fn router(service: Arc<Service>, assets: &std::path::Path) -> Router {
    Router::new()
        .route("/api/rpc", post(rpc))
        .route("/api/file", get(transfer::download))
        .route("/api/zip", get(zip_download::download))
        .route("/api/media", get(media::stream))
        .route("/api/upload", post(transfer::upload))
        .route("/api/uploads", post(uploads::open))
        .route("/api/uploads/folder", post(uploads::folder))
        .route(
            "/api/uploads/{id}",
            put(uploads::piece)
                .post(uploads::finish)
                .get(uploads::status)
                .delete(uploads::cancel),
        )
        .route("/api/terminal/{id}", get(terminal_socket::attach))
        .fallback_service(ServeDir::new(assets))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'"),
        ))
        .with_state(service)
}

async fn rpc(
    State(service): State<Arc<Service>>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Json<Response>, StatusCode> {
    // Custom header forces a cross-origin preflight; the server never grants CORS.
    if headers.get("x-arke-request").and_then(|h| h.to_str().ok()) != Some("1")
        || headers
            .get("sec-fetch-site")
            .is_some_and(|h| h == "cross-site")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    tokio::task::spawn_blocking(move || Json(service.dispatch(request)))
        .await
        .map_err(|_cause| StatusCode::INTERNAL_SERVER_ERROR)
}
