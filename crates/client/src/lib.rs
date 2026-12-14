//! Typed Arke service client, independent of the browser and of the server's OS.
use arke_protocol::{Command, Failure, Reply, Request, Response, VERSION};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_family = "wasm")]
mod browser;
#[cfg(target_family = "wasm")]
mod conflicts;
#[cfg(target_family = "wasm")]
mod connections;
#[cfg(target_family = "wasm")]
mod markdown;
#[cfg(target_family = "wasm")]
mod media;
mod paths;
#[cfg(target_family = "wasm")]
mod preview;
#[cfg(target_family = "wasm")]
mod sheet;
#[cfg(target_family = "wasm")]
mod terminal;
pub mod terminal_core;
#[cfg(target_family = "wasm")]
mod transport;

#[cfg(target_family = "wasm")]
pub use browser::start;

/// A transport supplies only delivery. Version and correlation checks are shared.
pub trait Transport {
    /// Send one request; it is never safe to retry a mutation automatically.
    fn send(&self, request: Request) -> impl Future<Output = Result<Response, Failure>>;
}

/// The same client is used by WASM and native integration tests.
pub struct Client<T> {
    transport: T,
    next: AtomicU64,
}

impl<T: Transport> Client<T> {
    /// Create a client with a transport tied to one service endpoint.
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            next: AtomicU64::new(1),
        }
    }

    /// Execute once and validate the response before exposing it to a view.
    pub async fn execute(&self, command: Command) -> Result<Reply, Failure> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let response = self
            .transport
            .send(Request {
                version: VERSION,
                id,
                command,
            })
            .await?;
        if response.version != VERSION || response.id != id {
            return Err(Failure::new(
                "protocol",
                "Server returned an incompatible or mismatched response",
            ));
        }
        response.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct WrongId;
    impl Transport for WrongId {
        #[expect(
            clippy::unused_async_trait_impl,
            reason = "a test double of an async trait"
        )]
        async fn send(&self, request: Request) -> Result<Response, Failure> {
            Ok(Response {
                version: VERSION,
                id: request.id + 1,
                result: Ok(Reply::Done),
            })
        }
    }
    #[test]
    fn mismatched_reply_is_not_a_success() {
        let client = Client::new(WrongId);
        let mut future = std::pin::pin!(client.execute(Command::Capabilities));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(
            matches!(future.as_mut().poll(&mut context), std::task::Poll::Ready(Err(Failure {code, ..})) if code == "protocol")
        );
    }
}
