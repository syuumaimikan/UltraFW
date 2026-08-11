use std::borrow::Cow;

use bytes::Bytes;
use http::{HeaderMap, Method, Uri, Version};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;

use crate::error::{Error, Result};

/// Default cap on request body size (1 MiB) applied when none is configured.
/// Prevents an unbounded body from exhausting memory.
pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;

/// An incoming HTTP request.
///
/// This is the pure HTTP-layer request: method, URI, headers, and body. It
/// has no notion of routing or path parameters — those are added by the
/// framework layer, which wraps this type.
pub struct Request {
    method: Method,
    uri: Uri,
    version: Version,
    headers: HeaderMap,
    incoming: Option<Incoming>,
    max_body_bytes: usize,
}

impl Request {
    pub fn from_hyper(req: hyper::Request<Incoming>, max_body_bytes: usize) -> Self {
        let (parts, body) = req.into_parts();
        Self {
            method: parts.method,
            uri: parts.uri,
            version: parts.version,
            headers: parts.headers,
            incoming: Some(body),
            max_body_bytes,
        }
    }

    pub fn method(&self) -> &Method {
        &self.method
    }

    pub fn uri(&self) -> &Uri {
        &self.uri
    }

    /// The request path, zero-copy (borrows from the underlying URI).
    pub fn path(&self) -> &str {
        self.uri.path()
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Looks up a header by name, returning its value as `&str` if present
    /// and valid UTF-8. Zero-copy.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// The raw query string (everything after `?`), zero-copy. Empty string
    /// if there is none.
    pub fn query(&self) -> &str {
        self.uri.query().unwrap_or("")
    }

    /// Looks up a single query parameter by key. Percent-decodes only when
    /// necessary: if the value contains no `%` escapes, this borrows
    /// directly from the URI with no allocation.
    pub fn query_param(&self, key: &str) -> Option<Cow<'_, str>> {
        self.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Iterates over all `key=value` pairs in the query string.
    pub fn query_pairs(&self) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
        self.query().split('&').filter(|s| !s.is_empty()).map(|pair| {
            match pair.split_once('=') {
                Some((k, v)) => (percent_decode(k), percent_decode(v)),
                None => (percent_decode(pair), Cow::Borrowed("")),
            }
        })
    }

    /// Reads and buffers the whole body, enforcing the configured size
    /// limit. Can only be called once (the body is a single-use stream);
    /// subsequent calls return an error.
    pub async fn body(&mut self) -> Result<Bytes> {
        let incoming = self
            .incoming
            .take()
            .ok_or_else(|| Error::internal("request body already consumed"))?;
        let limited = Limited::new(incoming, self.max_body_bytes);
        match limited.collect().await {
            Ok(collected) => Ok(collected.to_bytes()),
            Err(err) => {
                if err.downcast_ref::<http_body_util::LengthLimitError>().is_some() {
                    Err(Error::payload_too_large("request body exceeds size limit"))
                } else {
                    Err(Error::bad_request(format!("failed to read request body: {err}")))
                }
            }
        }
    }

    /// Reads the body as a UTF-8 string.
    pub async fn text(&mut self) -> Result<String> {
        let bytes = self.body().await?;
        String::from_utf8(bytes.to_vec())
            .map_err(|e| Error::bad_request(format!("invalid utf-8 body: {e}")))
    }

    #[cfg(feature = "json")]
    /// Reads and deserializes the body as JSON.
    pub async fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        let bytes = self.body().await?;
        serde_json::from_slice(&bytes).map_err(Error::from)
    }
}

/// Minimal percent-decoding: returns a borrowed slice unless the input
/// actually contains `%XX` escapes or `+`, in which case it allocates.
fn percent_decode(input: &str) -> Cow<'_, str> {
    if !input.as_bytes().iter().any(|&b| b == b'%' || b == b'+') {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                match (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    (Some(hi), Some(lo)) => {
                        out.push((hi << 4) | lo);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    Cow::Owned(String::from_utf8_lossy(&out).into_owned())
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
