use std::borrow::Cow;

use bytes::Bytes;
use ultrafw_http::{HeaderMap, Method, Uri, Version};
use ultrafw_router::Params;

use crate::Result;

/// An incoming HTTP request, extended with the path parameters captured by
/// the router.
///
/// Everything here is zero-copy where possible: [`Request::path`],
/// [`Request::header`], [`Request::query`], and [`Request::param`] all
/// borrow directly from the underlying request with no allocation.
pub struct Request {
    inner: ultrafw_http::Request,
    params: Params,
}

impl Request {
    pub(crate) fn new(inner: ultrafw_http::Request) -> Self {
        Self {
            inner,
            params: Params::default(),
        }
    }

    pub(crate) fn set_params(&mut self, params: Params) {
        self.params = params;
    }

    pub fn method(&self) -> &Method {
        self.inner.method()
    }

    pub fn uri(&self) -> &Uri {
        self.inner.uri()
    }

    /// The request path, zero-copy.
    pub fn path(&self) -> &str {
        self.inner.path()
    }

    pub fn version(&self) -> Version {
        self.inner.version()
    }

    pub fn headers(&self) -> &HeaderMap {
        self.inner.headers()
    }

    /// Looks up a header by name, zero-copy.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.inner.header(name)
    }

    /// The raw query string (after `?`), zero-copy.
    pub fn query(&self) -> &str {
        self.inner.query()
    }

    /// Looks up a single query parameter, percent-decoding only if needed.
    pub fn query_param(&self, key: &str) -> Option<Cow<'_, str>> {
        self.inner.query_param(key)
    }

    /// Iterates over all query parameters.
    pub fn query_pairs(&self) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
        self.inner.query_pairs()
    }

    /// Looks up a captured route parameter (e.g. `:id`), zero-copy.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.get(self.inner.path(), name)
    }

    /// Reads and buffers the whole request body, enforcing the server's
    /// configured size limit.
    pub async fn body(&mut self) -> Result<Bytes> {
        self.inner.body().await
    }

    /// Reads the body as a UTF-8 string.
    pub async fn text(&mut self) -> Result<String> {
        self.inner.text().await
    }

    #[cfg(feature = "json")]
    /// Reads and deserializes the body as JSON.
    pub async fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        self.inner.json().await
    }
}
