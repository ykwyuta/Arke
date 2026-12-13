//! Browser fetch transport. No tokens, passwords or external origin configuration.
use crate::Transport;
use arke_protocol::{Failure, Request, Response};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{RequestCredentials, RequestInit};

pub(crate) struct Fetch;

fn error(value: JsValue) -> Failure {
    Failure::new(
        "network",
        value
            .as_string()
            .unwrap_or_else(|| "Could not contact the Arke service".into()),
    )
}

impl Transport for Fetch {
    async fn send(&self, request: Request) -> Result<Response, Failure> {
        let options = RequestInit::new();
        options.set_method("POST");
        options.set_credentials(RequestCredentials::SameOrigin);
        let body =
            serde_json::to_string(&request).map_err(|e| Failure::new("encode", e.to_string()))?;
        options.set_body(&JsValue::from_str(&body));
        let request =
            web_sys::Request::new_with_str_and_init("/api/rpc", &options).map_err(error)?;
        request
            .headers()
            .set("Content-Type", "application/json")
            .map_err(error)?;
        request
            .headers()
            .set("X-Arke-Request", "1")
            .map_err(error)?;
        let window = web_sys::window()
            .ok_or_else(|| Failure::new("browser", "A browser window is required"))?;
        let response: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(error)?
            .dyn_into()
            .map_err(error)?;
        if !response.ok() {
            return Err(Failure::new(
                "http",
                format!("Service returned HTTP {}", response.status()),
            ));
        }
        let text = JsFuture::from(response.text().map_err(error)?)
            .await
            .map_err(error)?
            .as_string()
            .ok_or_else(|| Failure::new("decode", "Expected a JSON response"))?;
        serde_json::from_str(&text).map_err(|e| Failure::new("decode", e.to_string()))
    }
}

/// Upload the browser-owned file directly; it is not copied into WASM memory.
pub(crate) async fn upload(file: web_sys::File, folder: &str) -> Result<(), Failure> {
    let path = format!("{}/{}", folder.trim_end_matches('/'), file.name());
    let encoded = js_sys::encode_uri_component(&path)
        .as_string()
        .ok_or_else(|| Failure::new("encode", "Invalid path"))?;
    let options = RequestInit::new();
    options.set_method("POST");
    options.set_credentials(RequestCredentials::SameOrigin);
    options.set_body(file.as_ref());
    let request =
        web_sys::Request::new_with_str_and_init(&format!("/api/upload?path={encoded}"), &options)
            .map_err(error)?;
    request
        .headers()
        .set("X-Arke-Request", "1")
        .map_err(error)?;
    let window = web_sys::window().ok_or_else(|| Failure::new("browser", "Browser required"))?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(error)?
        .dyn_into()
        .map_err(error)?;
    if !response.ok() {
        return Err(Failure::new(
            "upload",
            format!("Upload failed (HTTP {})", response.status()),
        ));
    }
    Ok(())
}
