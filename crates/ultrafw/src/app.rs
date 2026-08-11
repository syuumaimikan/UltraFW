use std::future::Future;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;

use ultrafw_http::{Body, BoxFuture, IntoResponse, Response, ServeConfig, DEFAULT_MAX_BODY_BYTES};
use ultrafw_router::{Method as RMethod, Router};

use crate::chain::{build_chain, HandlerFn, MiddlewareFn, Next};
use crate::panic_guard::{panic_message, CatchUnwind};
use crate::{Error, Request, Result};

const ALL_METHODS: [RMethod; 7] = [
    RMethod::Get,
    RMethod::Post,
    RMethod::Put,
    RMethod::Patch,
    RMethod::Delete,
    RMethod::Head,
    RMethod::Options,
];

/// An UltraFW application: a router plus an ordered middleware chain.
///
/// Every registration method (`get`, `post`, `middleware`, ...) takes and
/// returns `self` by value, so routes and middleware are set up with plain
/// method chaining and no `&mut` bookkeeping.
pub struct App {
    router: Router<HandlerFn>,
    middlewares: Vec<MiddlewareFn>,
    max_body_bytes: usize,
}

impl App {
    pub fn new() -> Self {
        Self {
            router: Router::new(),
            middlewares: Vec::new(),
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        }
    }

    /// Overrides the request body size limit (default 1 MiB). Bodies larger
    /// than this are rejected with `413` before your handler sees them.
    pub fn max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }

    pub fn get<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Get, path, handler)
    }

    pub fn post<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Post, path, handler)
    }

    pub fn put<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Put, path, handler)
    }

    pub fn patch<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Patch, path, handler)
    }

    pub fn delete<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Delete, path, handler)
    }

    pub fn head<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Head, path, handler)
    }

    pub fn options<H, Fut, R>(self, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        self.route(RMethod::Options, path, handler)
    }

    fn route<H, Fut, R>(mut self, method: RMethod, path: &'static str, handler: H) -> Self
    where
        H: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        let boxed: HandlerFn = Arc::new(move |req: Request| {
            let fut = handler(req);
            Box::pin(async move { fut.await.into_response() }) as BoxFuture<Response>
        });
        self.router.insert(method, path, boxed);
        self
    }

    /// Registers a middleware. Middleware run in registration order on the
    /// way in (each wraps everything registered after it) and in reverse
    /// order on the way out, the usual "onion" model.
    ///
    /// Call [`Next::run`] inside the closure to continue the chain — Rust
    /// has no way to make `next` itself directly callable like in
    /// Hono/Express, so this is the explicit equivalent.
    pub fn middleware<F, Fut>(mut self, mw: F) -> Self
    where
        F: Fn(Request, Next) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Response> + Send + 'static,
    {
        let mw = Arc::new(mw);
        self.middlewares.push(Arc::new(move |req: Request, next: HandlerFn| {
            let mw = Arc::clone(&mw);
            Box::pin(mw(req, Next(next))) as BoxFuture<Response>
        }));
        self
    }

    /// Binds `addr` (e.g. `"0.0.0.0:3000"`) and serves forever.
    pub async fn listen(self, addr: &str) -> Result<()> {
        let addr: SocketAddr = addr
            .parse()
            .map_err(|e| Error::bad_request(format!("invalid listen address: {e}")))?;
        let (handler, config) = self.into_handler();
        ultrafw_http::serve(addr, handler, config).await.map_err(Error::from)
    }

    /// Like [`App::listen`], but serves on an already-bound listener.
    /// Mainly useful for tests: bind to `"127.0.0.1:0"` to let the OS pick
    /// a free port, read it back with `TcpListener::local_addr`, then hand
    /// the listener here.
    pub async fn listen_with(self, listener: tokio::net::TcpListener) -> Result<()> {
        let (handler, config) = self.into_handler();
        ultrafw_http::serve_on(listener, handler, config)
            .await
            .map_err(Error::from)
    }

    fn into_handler(
        self,
    ) -> (
        impl Fn(ultrafw_http::Request) -> BoxFuture<Response> + Clone + Send + Sync + 'static,
        ServeConfig,
    ) {
        let router = Arc::new(self.router);
        let base: HandlerFn = {
            let router = Arc::clone(&router);
            Arc::new(move |req: Request| {
                let router = Arc::clone(&router);
                Box::pin(async move { dispatch(&router, req).await }) as BoxFuture<Response>
            })
        };
        let chain = build_chain(&self.middlewares, base);
        let config = ServeConfig {
            max_body_bytes: self.max_body_bytes,
            ..Default::default()
        };

        let handler = move |raw_req: ultrafw_http::Request| -> BoxFuture<Response> {
            let chain = Arc::clone(&chain);
            Box::pin(async move {
                let req = Request::new(raw_req);
                let fut = chain(req);
                match CatchUnwind::new(fut).await {
                    Ok(response) => response,
                    Err(payload) => {
                        eprintln!("ultrafw: handler panicked: {}", panic_message(&*payload));
                        Error::internal("internal server error").into_response()
                    }
                }
            })
        };

        (handler, config)
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

fn to_router_method(method: &ultrafw_http::Method) -> Option<RMethod> {
    RMethod::from_str(method.as_str()).ok()
}

async fn dispatch(router: &Router<HandlerFn>, mut req: Request) -> Response {
    let Some(method) = to_router_method(req.method()) else {
        return Error::method_not_allowed("unsupported HTTP method").into_response();
    };

    let mut matched = router.find(method, req.path());
    let is_head = method == RMethod::Head;
    if matched.is_none() && is_head {
        matched = router.find(RMethod::Get, req.path());
    }

    let Some(matched) = matched else {
        return if method_allowed_elsewhere(router, req.path(), method) {
            Error::method_not_allowed("method not allowed for this path").into_response()
        } else {
            Error::not_found("no route matches this path").into_response()
        };
    };

    let handler = Arc::clone(matched.value);
    req.set_params(matched.params);
    let response = handler(req).await;

    if is_head {
        strip_body_for_head(response)
    } else {
        response
    }
}

fn method_allowed_elsewhere(router: &Router<HandlerFn>, path: &str, exclude: RMethod) -> bool {
    ALL_METHODS
        .iter()
        .any(|&m| m != exclude && router.find(m, path).is_some())
}

fn strip_body_for_head(response: Response) -> Response {
    // RFC 9110 §9.3.2: a HEAD response must not send a body, but its
    // headers (including Content-Length) should match what GET would have
    // sent for the same resource. Well-behaved clients (browsers, hyper's
    // client, `curl -I`) already know not to read a body for a HEAD
    // request and rely on exactly this Content-Length to know the
    // resource's size without downloading it.
    let content_length = response.content_length_hint();
    let response = response.body(Body::empty());
    match content_length {
        Some(len) => response.header("content-length", len.to_string()),
        None => response,
    }
}
