//! JSON ergonomics for UltraFW: a `Json<T>` newtype usable both as a
//! handler return value (via [`IntoResponse`]) and for constructing
//! responses explicitly.
//!
//! `Response::json(..)` (in `ultrafw-http`, `json` feature) covers the
//! common case of returning arbitrary `Serialize` data. `Json<T>` adds a
//! typed wrapper for when the type itself should carry the "this is a JSON
//! response" intent, e.g. `async fn handler() -> Json<User>`.

use serde::Serialize;
use ultrafw_http::{IntoResponse, Response};

/// Wraps a `Serialize` value; converting it `into_response()` produces a
/// `200 application/json` response, or a `500` if serialization fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Json<T>(pub T);

impl<T> From<T> for Json<T> {
    fn from(value: T) -> Self {
        Json(value)
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        Response::json(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultrafw_http::StatusCode;

    #[test]
    fn json_wrapper_serializes() {
        let resp = Json(serde_json::json!({"a": 1})).into_response();
        assert_eq!(resp.status_code(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("content-type").unwrap(),
            "application/json"
        );
    }
}
