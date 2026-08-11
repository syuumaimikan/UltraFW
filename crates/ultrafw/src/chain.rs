use std::sync::Arc;

use ultrafw_http::{BoxFuture, Response};

use crate::Request;

pub(crate) type HandlerFn = Arc<dyn Fn(Request) -> BoxFuture<Response> + Send + Sync>;
pub(crate) type MiddlewareFn = Arc<dyn Fn(Request, HandlerFn) -> BoxFuture<Response> + Send + Sync>;

/// The rest of the middleware chain (and, ultimately, the matched route
/// handler). Call [`Next::run`] to continue processing the request.
///
/// Named `run` rather than a bare call (`next(req)`, as in Hono/Express)
/// because stable Rust has no way to make an arbitrary struct directly
/// callable — this is the idiomatic equivalent (the same choice Axum's
/// `Next` makes).
#[derive(Clone)]
pub struct Next(pub(crate) HandlerFn);

impl Next {
    pub async fn run(self, req: Request) -> Response {
        (self.0)(req).await
    }
}

pub(crate) fn build_chain(middlewares: &[MiddlewareFn], base: HandlerFn) -> HandlerFn {
    middlewares.iter().rev().fold(base, |next, mw| {
        let mw = Arc::clone(mw);
        Arc::new(move |req: Request| mw(req, Arc::clone(&next))) as HandlerFn
    })
}

/// Built-in, dependency-free (or feature-gated) middleware.
///
/// None of these are wired in by default — add them explicitly via
/// [`crate::App::middleware`] so an app that doesn't need them pays nothing
/// for them.
pub mod builtin {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ultrafw_http::{BoxFuture, IntoResponse, Response};

    use super::Next;
    use crate::Request;

    /// Logs `METHOD path -> status (elapsed)` for every request to stderr.
    pub fn logger() -> impl Fn(Request, Next) -> BoxFuture<Response> + Clone + Send + Sync + 'static
    {
        move |req: Request, next: Next| {
            Box::pin(async move {
                let start = Instant::now();
                let method = req.method().clone();
                let path = req.path().to_string();
                let response = next.run(req).await;
                eprintln!(
                    "{method} {path} {} {:?}",
                    response.status_code(),
                    start.elapsed()
                );
                response
            })
        }
    }

    /// Minimal permissive CORS: sets `Access-Control-Allow-Origin` to
    /// `origin` on every response, and short-circuits `OPTIONS` preflight
    /// requests with a `204`.
    #[derive(Clone, Debug)]
    pub struct CorsConfig {
        pub allow_origin: &'static str,
        pub allow_methods: &'static str,
        pub allow_headers: &'static str,
    }

    impl Default for CorsConfig {
        fn default() -> Self {
            Self {
                allow_origin: "*",
                allow_methods: "GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS",
                allow_headers: "*",
            }
        }
    }

    pub fn cors(
        config: CorsConfig,
    ) -> impl Fn(Request, Next) -> BoxFuture<Response> + Clone + Send + Sync + 'static {
        let config = Arc::new(config);
        move |req: Request, next: Next| {
            let config = Arc::clone(&config);
            Box::pin(async move {
                if req.method().as_str() == "OPTIONS" {
                    return Response::new()
                        .status(204)
                        .header("access-control-allow-origin", config.allow_origin)
                        .header("access-control-allow-methods", config.allow_methods)
                        .header("access-control-allow-headers", config.allow_headers);
                }
                let response = next.run(req).await;
                response
                    .header("access-control-allow-origin", config.allow_origin)
                    .header("access-control-allow-methods", config.allow_methods)
                    .header("access-control-allow-headers", config.allow_headers)
            })
        }
    }

    /// Attaches a monotonically increasing `x-request-id` header to every
    /// response.
    pub fn request_id() -> impl Fn(Request, Next) -> BoxFuture<Response> + Clone + Send + Sync + 'static
    {
        let counter = Arc::new(AtomicU64::new(1));
        move |req: Request, next: Next| {
            let counter = Arc::clone(&counter);
            Box::pin(async move {
                let id = counter.fetch_add(1, Ordering::Relaxed);
                let response = next.run(req).await;
                response.header("x-request-id", id.to_string())
            })
        }
    }

    /// Fails the request with `408 Request Timeout` if the rest of the
    /// chain doesn't finish within `duration`.
    pub fn timeout(
        duration: Duration,
    ) -> impl Fn(Request, Next) -> BoxFuture<Response> + Clone + Send + Sync + 'static {
        move |req: Request, next: Next| {
            Box::pin(async move {
                match tokio::time::timeout(duration, next.run(req)).await {
                    Ok(response) => response,
                    Err(_) => crate::Error::new(
                        ultrafw_http::StatusCode::REQUEST_TIMEOUT,
                        "request timed out",
                    )
                    .into_response(),
                }
            })
        }
    }

    #[cfg(feature = "compression")]
    /// Gzip-compresses the response body when the client sends
    /// `Accept-Encoding: gzip` and the handler hasn't already set
    /// `Content-Encoding`. Buffers the whole body to compress it (not
    /// streaming), which is why this is opt-in rather than default.
    pub fn compression(
    ) -> impl Fn(Request, Next) -> BoxFuture<Response> + Clone + Send + Sync + 'static {
        move |req: Request, next: Next| {
            let accepts_gzip = req
                .header("accept-encoding")
                .is_some_and(|v| v.contains("gzip"));
            Box::pin(async move {
                let response = next.run(req).await;
                if !accepts_gzip || response.headers().contains_key("content-encoding") {
                    return response;
                }
                gzip_encode(response).await
            })
        }
    }

    #[cfg(feature = "compression")]
    async fn gzip_encode(response: Response) -> Response {
        use std::io::Write;

        let Ok((status, headers, bytes)) = response.collect_bytes().await else {
            return crate::Error::internal("failed to read response body").into_response();
        };

        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        if encoder.write_all(&bytes).is_err() {
            return crate::Error::internal("compression failed").into_response();
        }
        let Ok(compressed) = encoder.finish() else {
            return crate::Error::internal("compression failed").into_response();
        };

        let mut response = Response::new().status(status.as_u16()).body(compressed);
        *response.headers_mut() = headers;
        response.headers_mut().remove("content-length");
        response
            .header("content-encoding", "gzip")
            .header("vary", "accept-encoding")
    }
}
