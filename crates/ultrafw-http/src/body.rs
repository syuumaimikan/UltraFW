use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body as HttpBody, Frame, SizeHint};
use http_body_util::combinators::BoxBody;
use http_body_util::BodyExt;

use crate::Error;

/// A response body.
///
/// Three shapes, in order of increasing cost:
/// - [`Body::Empty`]: no allocation, no data.
/// - a single in-memory [`bytes::Bytes`] chunk: zero-copy for anything that
///   was already `Bytes` (e.g. read from a request, or `'static` data) —
///   `Bytes::clone` is a refcount bump, not a copy.
/// - a boxed [`http_body::Body`]: for streaming responses, static files, or
///   compressed output, where the whole payload should never sit in memory
///   at once.
#[derive(Default)]
pub enum Body {
    #[default]
    Empty,
    Bytes(Option<Bytes>),
    Boxed(BoxBody<Bytes, Error>),
}

impl Body {
    pub fn empty() -> Self {
        Body::Empty
    }

    pub fn from_bytes(bytes: impl Into<Bytes>) -> Self {
        Body::Bytes(Some(bytes.into()))
    }

    /// Wraps an arbitrary [`http_body::Body`] (e.g. a file or a stream) as
    /// an UltraFW body, boxing it. Prefer [`Body::from_bytes`] for
    /// already-buffered data — boxing has a small, one-time allocation cost.
    pub fn boxed<B>(body: B) -> Self
    where
        B: HttpBody<Data = Bytes> + Send + Sync + 'static,
        B::Error: std::fmt::Display,
    {
        Body::Boxed(
            body.map_err(|e| Error::internal(e.to_string()))
                .boxed(),
        )
    }

    /// Wraps a `futures_core::Stream` of byte chunks as a streaming body.
    pub fn from_stream<S, D, E>(stream: S) -> Self
    where
        S: futures_core::Stream<Item = Result<D, E>> + Send + Sync + 'static,
        D: Into<Bytes>,
        E: std::fmt::Display,
    {
        let framed = http_body_util::StreamBody::new(MapFrame { inner: stream });
        Body::Boxed(framed.boxed())
    }
}

impl HttpBody for Body {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        match self.get_mut() {
            Body::Empty => Poll::Ready(None),
            Body::Bytes(slot) => Poll::Ready(slot.take().map(|b| Ok(Frame::data(b)))),
            Body::Boxed(inner) => Pin::new(inner).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Body::Empty => true,
            Body::Bytes(slot) => slot.is_none(),
            Body::Boxed(inner) => inner.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Body::Empty => SizeHint::with_exact(0),
            Body::Bytes(Some(b)) => SizeHint::with_exact(b.len() as u64),
            Body::Bytes(None) => SizeHint::with_exact(0),
            Body::Boxed(inner) => inner.size_hint(),
        }
    }
}

pin_project_lite::pin_project! {
    struct MapFrame<S> {
        #[pin]
        inner: S,
    }
}

impl<S, D, E> futures_core::Stream for MapFrame<S>
where
    S: futures_core::Stream<Item = Result<D, E>>,
    D: Into<Bytes>,
    E: std::fmt::Display,
{
    type Item = Result<Frame<Bytes>, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.project();
        match this.inner.poll_next(cx) {
            Poll::Ready(Some(Ok(data))) => Poll::Ready(Some(Ok(Frame::data(data.into())))),
            Poll::Ready(Some(Err(e))) => Poll::Ready(Some(Err(Error::internal(e.to_string())))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn empty_body_yields_no_frames() {
        let body = Body::empty();
        assert!(body.is_end_stream());
        let collected = body.collect().await.unwrap();
        assert_eq!(collected.to_bytes().len(), 0);
    }

    #[tokio::test]
    async fn bytes_body_roundtrips() {
        let body = Body::from_bytes("hello");
        assert!(!body.is_end_stream());
        let collected = body.collect().await.unwrap();
        assert_eq!(&collected.to_bytes()[..], b"hello");
    }
}
