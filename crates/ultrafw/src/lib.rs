//! UltraFW: a lightweight, fast, low-allocation async web framework.
//!
//! ```no_run
//! use ultrafw::*;
//!
//! #[tokio::main]
//! async fn main() -> Result<()> {
//!     App::new()
//!         .get("/", |_req| async { "Hello, Ultra!" })
//!         .get("/users/:id", |req: Request| async move {
//!             req.param("id").unwrap_or("").to_string()
//!         })
//!         .listen("127.0.0.1:0")
//!         .await
//! }
//! ```
//!
//! # Layering
//!
//! - `ultrafw-router`: allocation-free-lookup trie router (method + path -> handler).
//! - `ultrafw-http`: hyper-based HTTP/1.1 (optionally HTTP/2) transport, `Request`/`Response`/`Body`.
//! - `ultrafw-json`: the `Json<T>` response wrapper (feature `json`, on by default).
//! - `ultrafw` (this crate): ties them together — `App`, middleware, and the framework-level `Request`.

mod app;
mod chain;
mod panic_guard;
mod request;

#[cfg(feature = "static")]
mod static_files;

pub use app::App;
pub use request::Request;
pub use ultrafw_http::{
    Body, Error, HeaderMap, HeaderName, HeaderValue, IntoResponse, Method, Response, Result,
    StatusCode, Uri, Version,
};

pub use chain::{builtin as middleware, Next};

#[cfg(feature = "json")]
pub use ultrafw_json::Json;

#[cfg(feature = "macros")]
pub use ultrafw_macros::main;
