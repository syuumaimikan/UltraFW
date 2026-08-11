//! `ultrafw-http`: the HTTP transport layer for UltraFW.
//!
//! Deliberately independent of routing and middleware — it only knows how
//! to turn TCP connections into [`Request`]s and [`Response`]s using hyper.
//! The framework crate (`ultrafw`) builds routing, params, and middleware
//! on top of this layer.

mod body;
mod error;
mod request;
mod response;
mod serve;

pub use body::Body;
pub use error::{Error, Result};
pub use request::{Request, DEFAULT_MAX_BODY_BYTES};
pub use response::{IntoResponse, Response};
pub use serve::{serve, serve_on, BoxFuture, ServeConfig};

pub use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version};
