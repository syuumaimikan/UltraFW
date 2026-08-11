use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ultrafw_http::IntoResponse;

use crate::{App, Error, Request, Response};

impl App {
    /// Serves files from `dir` under `mount` — e.g.
    /// `.static_dir("/static", "./public")` serves `./public/app.css` at
    /// `GET /static/app.css`. Rejects any request path that would escape
    /// `dir` (`..`, an absolute path, etc.) with `400`, and missing files
    /// with `404`.
    pub fn static_dir(self, mount: &'static str, dir: impl Into<PathBuf>) -> Self {
        let root: Arc<Path> = Arc::from(dir.into().into_boxed_path());
        // Registration happens once at startup, so leaking the small,
        // bounded pattern string to get a `&'static str` is an intentional,
        // one-time trade for keeping `Router::insert` allocation-free.
        let pattern: &'static str =
            Box::leak(format!("{}/*", mount.trim_end_matches('/')).into_boxed_str());
        self.get(pattern, move |req: Request| {
            let root = Arc::clone(&root);
            async move { serve_static(&root, req.param("*").unwrap_or("")).await }
        })
    }
}

async fn serve_static(root: &Path, raw_rel: &str) -> Response {
    let decoded = percent_decode(raw_rel);
    let rel_path = Path::new(&decoded);

    let is_safe = rel_path.components().all(|c| matches!(c, Component::Normal(_)));
    if !is_safe {
        return Error::bad_request("invalid path").into_response();
    }

    let full = root.join(rel_path);
    match tokio::fs::read(&full).await {
        Ok(bytes) => Response::bytes(bytes).header("content-type", guess_mime(&full)),
        Err(_) => Error::not_found("file not found").into_response(),
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Decodes `%XX` escapes; unlike the query-string decoder this always
/// allocates, since static file paths are not a per-request hot path.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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
