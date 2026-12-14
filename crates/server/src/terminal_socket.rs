//! A terminal session's WebSocket, `/api/terminal/{id}?since=N`: input from the browser, output
//! to it, replayed from byte `N` (see `arke_protocol::TerminalEvent`).
//!
//! WebSocket handshakes aren't held to the same-origin policy (no CORS preflight), so a page on
//! another site could open one with the user's Cloudflare Access cookie. The handshake is refused
//! unless its `Origin` is this server's own host, and unless the browser's `Sec-Fetch-Site`, when
//! it sends one, says the request is same-origin.
use std::sync::Arc;

use arke_protocol::{TerminalEvent, TerminalInput};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt as _, StreamExt as _};

use crate::Service;
use crate::terminals::Session;

#[derive(serde::Deserialize)]
pub(crate) struct Since {
    since: Option<u64>,
}

/// Largest input frame: a big paste, in one go.
const MAX_INPUT: usize = 1024 * 1024;

/// Whether the handshake comes from a page of this server: its `Origin`'s host and port are the
/// `Host` asked for (or the forwarded host, behind a proxy that rewrites it).
pub(crate) fn same_origin(headers: &HeaderMap) -> bool {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if header("sec-fetch-site").is_some_and(|site| site != "same-origin") {
        return false;
    }
    let Some(origin) = header("origin") else {
        return false;
    };
    let Some((_, authority)) = origin.split_once("://") else {
        return false;
    };
    let authority = authority.trim_end_matches('/');
    [header("host"), header("x-forwarded-host")]
        .into_iter()
        .flatten()
        .any(|host| host.eq_ignore_ascii_case(authority))
}

pub(crate) async fn attach(
    State(service): State<Arc<Service>>,
    Path(id): Path<u64>,
    Query(since): Query<Since>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(session) = service.terminals.get(id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let since = since.since.unwrap_or(0);
    upgrade
        .max_message_size(MAX_INPUT)
        .on_upgrade(move |socket| serve(session, since, socket))
}

fn event(event: &TerminalEvent) -> Message {
    Message::Text(serde_json::to_string(event).unwrap_or_default().into())
}

async fn serve(session: Arc<Session>, since: u64, socket: WebSocket) {
    let _attached = session.attach();
    let (mut sink, mut stream) = socket.split();
    let mut changed = session.changed.subscribe();
    let (start, bytes) = session.output.lock().from(since);
    let mut cursor = start + bytes.len() as u64;
    if sink
        .send(event(&TerminalEvent::Attached { start, end: cursor }))
        .await
        .is_err()
    {
        return;
    }
    if !bytes.is_empty() && sink.send(Message::Binary(bytes.into())).await.is_err() {
        return;
    }
    let mut told_exit = false;
    loop {
        // Output, and the exit once all of it was sent.
        let (exited, more) = {
            let output = session.output.lock();
            let (start, bytes) = output.from(cursor);
            (output.exited(), (start, bytes))
        };
        let (start, bytes) = more;
        if !bytes.is_empty() {
            cursor = start + bytes.len() as u64;
            if sink.send(Message::Binary(bytes.into())).await.is_err() {
                return;
            }
        }
        if let (true, code) = exited
            && !told_exit
        {
            told_exit = true;
            if sink
                .send(event(&TerminalEvent::Exited { code }))
                .await
                .is_err()
            {
                return;
            }
        }
        tokio::select! {
            message = stream.next() => match message {
                Some(Ok(Message::Binary(bytes))) => {
                    if !told_exit {
                        session.write(bytes.to_vec()).await;
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(TerminalInput::Resize { cols, rows }) = serde_json::from_str(&text) {
                        session.resize(cols, rows);
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
            },
            result = changed.changed() => {
                if result.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a failing test should stop right there")]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().unwrap());
        }
        map
    }

    #[test]
    fn only_pages_of_this_server_may_attach() {
        assert!(same_origin(&headers(&[
            ("host", "arke.example.com"),
            ("origin", "https://arke.example.com"),
            ("sec-fetch-site", "same-origin"),
        ])));
        assert!(same_origin(&headers(&[
            ("host", "127.0.0.1:3000"),
            ("origin", "http://127.0.0.1:3000"),
        ])));
        // Behind a proxy that rewrites Host.
        assert!(same_origin(&headers(&[
            ("host", "localhost:3000"),
            ("x-forwarded-host", "arke.example.com"),
            ("origin", "https://arke.example.com"),
        ])));
        // Another site, a missing origin, or a cross-site fetch.
        assert!(!same_origin(&headers(&[
            ("host", "arke.example.com"),
            ("origin", "https://evil.example"),
        ])));
        assert!(!same_origin(&headers(&[("host", "arke.example.com")])));
        assert!(!same_origin(&headers(&[
            ("host", "arke.example.com"),
            ("origin", "https://arke.example.com"),
            ("sec-fetch-site", "cross-site"),
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "arke.example.com"),
            ("origin", "https://arke.example.com.evil.example"),
        ])));
    }
}
