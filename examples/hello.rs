//! The canonical UltraFW example: static, parameter, and JSON routes.
//!
//! Run with: `cargo run --example hello -p ultrafw`

use serde::{Deserialize, Serialize};
use ultrafw::*;

#[derive(Debug, Serialize, Deserialize)]
struct User {
    id: String,
    name: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    App::new()
        .get("/", |_req| async { "Hello, Ultra!" })
        .get("/users/:id", |req: Request| async move {
            Response::json(serde_json::json!({ "id": req.param("id") }))
        })
        .post("/users", |mut req: Request| async move {
            let user = req.json::<User>().await?;
            Ok::<_, Error>(Response::json(user))
        })
        .middleware(|req, next| async move {
            let start = std::time::Instant::now();
            let path = req.path().to_string();
            let response = next.run(req).await;
            eprintln!("{path} in {:?}", start.elapsed());
            response
        })
        .listen("0.0.0.0:3000")
        .await
}
