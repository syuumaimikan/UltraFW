use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;

use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use crate::body::Body;
use crate::request::{Request, DEFAULT_MAX_BODY_BYTES};
use crate::response::Response;

/// A boxed, `Send` future — the shape every handler is reduced to before it
/// reaches the HTTP layer.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Runtime limits enforced by [`serve`], independent of any specific route.
#[derive(Clone, Copy, Debug)]
pub struct ServeConfig {
    /// Maximum request body size, in bytes. Exceeding it yields `413`.
    pub max_body_bytes: usize,
    /// Maximum total header size hyper will accept for a single request.
    pub max_header_bytes: usize,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_header_bytes: 16 * 1024,
        }
    }
}

/// Binds `addr` and serves connections, dispatching each request to
/// `handler`.
///
/// This is the entire boundary between the HTTP transport (hyper, TCP,
/// HTTP/1.1 or HTTP/2 framing) and everything above it: `serve` knows
/// nothing about routing, middleware, or path parameters — only "take a
/// request, produce a response." That keeps the HTTP layer swappable
/// (a different transport, or HTTP/3 in the future) without touching
/// framework code.
pub async fn serve<F>(addr: SocketAddr, handler: F, config: ServeConfig) -> std::io::Result<()>
where
    F: Fn(Request) -> BoxFuture<Response> + Clone + Send + Sync + 'static,
{
    let listener = TcpListener::bind(addr).await?;
    serve_on(listener, handler, config).await
}

/// Like [`serve`], but takes an already-bound listener. Useful for tests
/// and other callers that bind to port `0` and need to read back the
/// OS-assigned port via `TcpListener::local_addr` before serving.
pub async fn serve_on<F>(
    listener: TcpListener,
    handler: F,
    config: ServeConfig,
) -> std::io::Result<()>
where
    F: Fn(Request) -> BoxFuture<Response> + Clone + Send + Sync + 'static,
{
    #[cfg(feature = "http2")]
    let executor = hyper_util::rt::TokioExecutor::new();

    loop {
        let (stream, _peer_addr) = listener.accept().await?;
        let io = TokioIo::new(stream);
        let handler = handler.clone();
        let max_body_bytes = config.max_body_bytes;
        #[cfg(feature = "http2")]
        let executor = executor.clone();

        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req: hyper::Request<Incoming>| {
                let handler = handler.clone();
                async move {
                    let ultra_req = Request::from_hyper(req, max_body_bytes);
                    let response = handler(ultra_req).await;
                    Ok::<_, std::convert::Infallible>(to_hyper_response(response))
                }
            });

            #[cfg(feature = "http2")]
            let _ = hyper_util::server::conn::auto::Builder::new(executor)
                .serve_connection(io, service)
                .await;

            #[cfg(not(feature = "http2"))]
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });
    }
}

fn to_hyper_response(response: Response) -> hyper::Response<Body> {
    let (status, headers, body) = response.into_parts();
    let mut builder = hyper::Response::builder().status(status);
    if let Some(h) = builder.headers_mut() {
        *h = headers;
    }
    builder
        .body(body)
        .unwrap_or_else(|_| hyper::Response::new(Body::empty()))
}
