use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};

use crate::body::Body;
use crate::error::Error;

/// An HTTP response being built. Cheap to construct: [`Response::new`]
/// allocates nothing (an empty [`HeaderMap`] doesn't allocate until the
/// first insert).
pub struct Response {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Body,
}

impl Response {
    pub fn new() -> Self {
        Self {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: Body::empty(),
        }
    }

    /// Sets the status code. Invalid codes are clamped to `500` rather than
    /// panicking, since a response is never allowed to fail to build.
    pub fn status(mut self, code: u16) -> Self {
        self.status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        self
    }

    /// Sets a header. Invalid names/values are silently dropped rather than
    /// panicking — a malformed header is a developer bug, not a reason to
    /// crash request handling.
    pub fn header<K, V>(mut self, name: K, value: V) -> Self
    where
        K: TryInto<http::header::HeaderName>,
        V: TryInto<HeaderValue>,
    {
        if let (Ok(name), Ok(value)) = (name.try_into(), value.try_into()) {
            self.headers.insert(name, value);
        }
        self
    }

    pub fn body(mut self, body: impl Into<Body>) -> Self {
        self.body = body.into();
        self
    }

    pub fn status_code(&self) -> StatusCode {
        self.status
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.headers
    }

    /// The exact body length, if known ahead of time (e.g. an in-memory
    /// body always knows; a stream might not). Used internally to preserve
    /// `Content-Length` when stripping the body for `HEAD` responses.
    pub fn content_length_hint(&self) -> Option<u64> {
        use http_body::Body as _;
        self.body.size_hint().exact()
    }

    /// Buffers the whole body into memory, returning it alongside the
    /// status and headers. For middleware (e.g. compression) that needs to
    /// transform a response body; ordinary handlers should not need this.
    pub async fn collect_bytes(self) -> Result<(StatusCode, HeaderMap, Bytes), Error> {
        use http_body_util::BodyExt;
        let bytes = self.body.collect().await?.to_bytes();
        Ok((self.status, self.headers, bytes))
    }

    /// A response with an empty body (default status `200`; chain
    /// `.status(204)` for "no content").
    pub fn empty() -> Self {
        Self::new()
    }

    /// A `200 text/plain` response. Accepts `&'static str`, `String`, or any
    /// other `Into<Bytes>` source without an extra copy.
    pub fn text(body: impl Into<Bytes>) -> Self {
        Self::new()
            .header("content-type", "text/plain; charset=utf-8")
            .body(Body::from_bytes(body))
    }

    /// A `200 application/octet-stream` response over raw bytes.
    pub fn bytes(body: impl Into<Bytes>) -> Self {
        Self::new()
            .header("content-type", "application/octet-stream")
            .body(Body::from_bytes(body))
    }

    #[cfg(feature = "json")]
    /// A `200 application/json` response, serializing `data`. Serialization
    /// failure produces a `500` response rather than panicking or returning
    /// a `Result` — this keeps `Response::json(..)` usable directly as a
    /// handler's return value.
    pub fn json<T: serde::Serialize>(data: T) -> Self {
        match serde_json::to_vec(&data) {
            Ok(bytes) => Self::new()
                .header("content-type", "application/json")
                .body(Body::from_bytes(bytes)),
            Err(err) => Error::internal(format!("json serialize error: {err}")).into_response(),
        }
    }

    pub(crate) fn into_parts(self) -> (StatusCode, HeaderMap, Body) {
        (self.status, self.headers, self.body)
    }
}

impl Default for Response {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Bytes> for Body {
    fn from(b: Bytes) -> Self {
        Body::from_bytes(b)
    }
}

impl From<&'static str> for Body {
    fn from(s: &'static str) -> Self {
        Body::from_bytes(s)
    }
}

impl From<String> for Body {
    fn from(s: String) -> Self {
        Body::from_bytes(s)
    }
}

impl From<Vec<u8>> for Body {
    fn from(v: Vec<u8>) -> Self {
        Body::from_bytes(v)
    }
}

/// Converts a handler's return value into a [`Response`].
///
/// This is the one piece of "framework magic": it lets handlers return
/// `&'static str`, `String`, `Response`, `(u16, impl IntoResponse)`, or
/// `Result<impl IntoResponse, Error>` interchangeably, without a deep trait
/// hierarchy.
pub trait IntoResponse {
    fn into_response(self) -> Response;
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

impl IntoResponse for () {
    fn into_response(self) -> Response {
        Response::empty()
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Response {
        Response::text(self)
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Response {
        Response::text(self)
    }
}

impl IntoResponse for Bytes {
    fn into_response(self) -> Response {
        Response::bytes(self)
    }
}

impl IntoResponse for Vec<u8> {
    fn into_response(self) -> Response {
        Response::bytes(self)
    }
}

impl IntoResponse for StatusCode {
    fn into_response(self) -> Response {
        Response::new().status(self.as_u16())
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = self.status();
        #[cfg(feature = "json")]
        {
            Response::json(serde_json::json!({ "error": self.message() })).status(status.as_u16())
        }
        #[cfg(not(feature = "json"))]
        {
            Response::text(self.message().to_string()).status(status.as_u16())
        }
    }
}

impl<T: IntoResponse> IntoResponse for (u16, T) {
    fn into_response(self) -> Response {
        self.1.into_response().status(self.0)
    }
}

impl<T: IntoResponse, E: IntoResponse> IntoResponse for Result<T, E> {
    fn into_response(self) -> Response {
        match self {
            Ok(v) => v.into_response(),
            Err(e) => e.into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_sets_content_type() {
        let r = Response::text("hi");
        assert_eq!(r.status_code(), StatusCode::OK);
        assert_eq!(
            r.headers().get("content-type").unwrap(),
            "text/plain; charset=utf-8"
        );
    }

    #[test]
    fn status_builder_overrides_default() {
        let r = Response::new().status(201).header("x-test", "1");
        assert_eq!(r.status_code(), StatusCode::CREATED);
        assert_eq!(r.headers().get("x-test").unwrap(), "1");
    }

    #[test]
    fn tuple_into_response_sets_status() {
        let r = (404u16, "not found").into_response();
        assert_eq!(r.status_code(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn result_into_response_dispatches() {
        let ok: Result<&'static str, Error> = Ok("fine");
        assert_eq!(ok.into_response().status_code(), StatusCode::OK);

        let err: Result<&'static str, Error> = Err(Error::not_found("missing"));
        assert_eq!(err.into_response().status_code(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn invalid_header_is_dropped_not_panicking() {
        let r = Response::new().header("bad header name\n", "value");
        assert!(r.headers().is_empty());
    }
}
