//! A fuller example: nested params, wildcards, built-in middleware, typed
//! errors, and (with `--features static`) static file serving.
//!
//! Run with: `cargo run --example full -p ultrafw --features static`

use std::time::Duration;

use ultrafw::*;

async fn get_user(req: Request) -> Result<Response> {
    let id = req.param("id").ok_or_else(|| Error::bad_request("missing id"))?;
    if id == "0" {
        return Err(Error::not_found("no such user"));
    }
    Ok(Response::json(serde_json::json!({ "id": id })))
}

#[tokio::main]
async fn main() -> Result<()> {
    let app = App::new()
        .get("/", |_req| async { "UltraFW" })
        .get("/users/:id", get_user)
        .get("/users/:id/posts/:post_id", |req: Request| async move {
            format!(
                "user={} post={}",
                req.param("id").unwrap_or(""),
                req.param("post_id").unwrap_or("")
            )
        })
        .middleware(middleware::logger())
        .middleware(middleware::request_id())
        .middleware(middleware::cors(middleware::CorsConfig::default()))
        .middleware(middleware::timeout(Duration::from_secs(5)));

    #[cfg(feature = "static")]
    let app = app.static_dir("/static", "./examples/public");

    app.listen("0.0.0.0:3000").await
}
