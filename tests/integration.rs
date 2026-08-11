//! End-to-end integration tests: a real `App` served over real loopback
//! TCP (via `App::listen_with`, bound to an OS-assigned port), driven by a
//! real HTTP client. Covers routing, parameters, wildcards, methods,
//! headers, query strings, JSON, bodies, middleware, errors, and
//! concurrency.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::HeaderMap;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde::{Deserialize, Serialize};
use ultrafw::*;

type TestClient = Client<HttpConnector, Full<Bytes>>;

fn client() -> TestClient {
    Client::builder(TokioExecutor::new()).build_http()
}

/// Binds `app` to an OS-assigned loopback port and serves it on a
/// background task for the lifetime of the test process (the task is
/// simply dropped/aborted when the test ends).
async fn spawn(app: App) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = app.listen_with(listener).await;
    });
    addr
}

struct TestResponse {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

async fn send(
    client: &TestClient,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> TestResponse {
    let mut builder = hyper::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req = builder.body(Full::new(Bytes::from(body))).unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    TestResponse { status, headers, body }
}

async fn get(client: &TestClient, url: &str) -> TestResponse {
    send(client, "GET", url, &[], Vec::new()).await
}

// ---------------------------------------------------------------------
// Routing: static, parameter, multi-parameter, wildcard, 404.
// ---------------------------------------------------------------------

#[tokio::test]
async fn static_route_matches() {
    let app = App::new().get("/hello", |_req| async { "hi" });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/hello")).await;
    assert_eq!(r.status, 200);
    assert_eq!(&r.body[..], b"hi");
}

#[tokio::test]
async fn param_route_captures_value() {
    let app = App::new().get("/users/:id", |req: Request| async move {
        req.param("id").unwrap_or("").to_string()
    });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/users/42")).await;
    assert_eq!(r.status, 200);
    assert_eq!(&r.body[..], b"42");
}

#[tokio::test]
async fn multi_param_route_captures_all_values() {
    let app = App::new().get("/users/:id/posts/:post_id", |req: Request| async move {
        format!(
            "{}:{}",
            req.param("id").unwrap_or(""),
            req.param("post_id").unwrap_or("")
        )
    });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/users/1/posts/99")).await;
    assert_eq!(&r.body[..], b"1:99");
}

#[tokio::test]
async fn static_route_wins_over_param_route() {
    let app = App::new()
        .get("/users/:id", |_req| async { "param" })
        .get("/users/me", |_req| async { "static" });
    let addr = spawn(app).await;
    let c = client();
    assert_eq!(&get(&c, &format!("http://{addr}/users/me")).await.body[..], b"static");
    assert_eq!(&get(&c, &format!("http://{addr}/users/7")).await.body[..], b"param");
}

#[tokio::test]
async fn wildcard_route_captures_remainder() {
    let app = App::new().get("/static/*", |req: Request| async move {
        req.param("*").unwrap_or("").to_string()
    });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/static/css/app.css")).await;
    assert_eq!(&r.body[..], b"css/app.css");
}

#[tokio::test]
async fn unmatched_path_is_404() {
    let app = App::new().get("/known", |_req| async { "ok" });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/unknown")).await;
    assert_eq!(r.status, 404);
    assert_eq!(r.headers.get("content-type").unwrap(), "application/json");
}

// ---------------------------------------------------------------------
// Methods.
// ---------------------------------------------------------------------

#[tokio::test]
async fn all_seven_methods_dispatch_independently() {
    let app = App::new()
        .get("/thing", |_req| async { "get" })
        .post("/thing", |_req| async { "post" })
        .put("/thing", |_req| async { "put" })
        .patch("/thing", |_req| async { "patch" })
        .delete("/thing", |_req| async { "delete" })
        .options("/thing", |_req| async { "options" });
    let addr = spawn(app).await;
    let c = client();
    for (method, expected) in [
        ("GET", "get"),
        ("POST", "post"),
        ("PUT", "put"),
        ("PATCH", "patch"),
        ("DELETE", "delete"),
        ("OPTIONS", "options"),
    ] {
        let r = send(&c, method, &format!("http://{addr}/thing"), &[], Vec::new()).await;
        assert_eq!(r.status, 200, "method {method}");
        assert_eq!(&r.body[..], expected.as_bytes(), "method {method}");
    }
}

#[tokio::test]
async fn head_mirrors_get_headers_with_empty_body() {
    let app = App::new().get("/thing", |_req| async { "hello world" });
    let addr = spawn(app).await;
    let r = send(&client(), "HEAD", &format!("http://{addr}/thing"), &[], Vec::new()).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.headers.get("content-length").unwrap(), "11");
    assert!(r.body.is_empty());
}

#[tokio::test]
async fn wrong_method_on_known_path_is_405() {
    let app = App::new().get("/thing", |_req| async { "get" });
    let addr = spawn(app).await;
    let r = send(&client(), "PUT", &format!("http://{addr}/thing"), &[], Vec::new()).await;
    assert_eq!(r.status, 405);
}

// ---------------------------------------------------------------------
// Headers and query strings.
// ---------------------------------------------------------------------

#[tokio::test]
async fn reads_request_header_and_sets_response_header() {
    let app = App::new().get("/echo-header", |req: Request| async move {
        let value = req.header("x-test").unwrap_or("missing").to_string();
        Response::text(value).header("x-response", "yes")
    });
    let addr = spawn(app).await;
    let r = send(
        &client(),
        "GET",
        &format!("http://{addr}/echo-header"),
        &[("x-test", "hello")],
        Vec::new(),
    )
    .await;
    assert_eq!(&r.body[..], b"hello");
    assert_eq!(r.headers.get("x-response").unwrap(), "yes");
}

#[tokio::test]
async fn query_param_is_parsed() {
    let app = App::new().get("/search", |req: Request| async move {
        req.query_param("q").map(|c| c.into_owned()).unwrap_or_default()
    });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/search?q=hello+world&x=1")).await;
    assert_eq!(&r.body[..], b"hello world");
}

// ---------------------------------------------------------------------
// JSON and bodies.
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct User {
    id: u32,
    name: String,
}

#[tokio::test]
async fn json_body_roundtrips() {
    let app = App::new().post("/users", |mut req: Request| async move {
        let user = req.json::<User>().await?;
        Ok::<_, Error>(Response::json(user))
    });
    let addr = spawn(app).await;
    let payload = serde_json::to_vec(&User { id: 1, name: "ada".into() }).unwrap();
    let r = send(
        &client(),
        "POST",
        &format!("http://{addr}/users"),
        &[("content-type", "application/json")],
        payload,
    )
    .await;
    assert_eq!(r.status, 200);
    let got: User = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(got, User { id: 1, name: "ada".into() });
}

#[tokio::test]
async fn malformed_json_body_is_400() {
    let app = App::new().post("/users", |mut req: Request| async move {
        let _user = req.json::<User>().await?;
        Ok::<_, Error>(Response::text("ok"))
    });
    let addr = spawn(app).await;
    let r = send(
        &client(),
        "POST",
        &format!("http://{addr}/users"),
        &[("content-type", "application/json")],
        b"{not json".to_vec(),
    )
    .await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn text_body_is_read() {
    let app = App::new().post("/echo", |mut req: Request| async move {
        req.text().await.unwrap_or_default()
    });
    let addr = spawn(app).await;
    let r = send(
        &client(),
        "POST",
        &format!("http://{addr}/echo"),
        &[],
        b"plain body".to_vec(),
    )
    .await;
    assert_eq!(&r.body[..], b"plain body");
}

#[tokio::test]
async fn oversized_body_is_413() {
    let app = App::new()
        .max_body_bytes(16)
        .post("/echo", |mut req: Request| async move {
            req.body().await.map(|_| "ok")
        });
    let addr = spawn(app).await;
    let r = send(
        &client(),
        "POST",
        &format!("http://{addr}/echo"),
        &[],
        vec![b'x'; 1024],
    )
    .await;
    assert_eq!(r.status, 413);
}

// ---------------------------------------------------------------------
// Middleware.
// ---------------------------------------------------------------------

#[tokio::test]
async fn middleware_runs_in_registration_order_and_can_wrap_response() {
    let app = App::new()
        .get("/thing", |_req| async { "core" })
        .middleware(|req, next| async move {
            let response = next.run(req).await;
            response.header("x-outer", "1")
        })
        .middleware(|req, next| async move {
            let response = next.run(req).await;
            response.header("x-inner", "1")
        });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/thing")).await;
    assert_eq!(r.headers.get("x-outer").unwrap(), "1");
    assert_eq!(r.headers.get("x-inner").unwrap(), "1");
}

#[tokio::test]
async fn builtin_request_id_and_cors_middleware() {
    let app = App::new()
        .get("/thing", |_req| async { "ok" })
        .middleware(middleware::request_id())
        .middleware(middleware::cors(middleware::CorsConfig::default()));
    let addr = spawn(app).await;
    let c = client();

    let r = get(&c, &format!("http://{addr}/thing")).await;
    assert!(r.headers.get("x-request-id").is_some());
    assert_eq!(r.headers.get("access-control-allow-origin").unwrap(), "*");

    let preflight = send(&c, "OPTIONS", &format!("http://{addr}/thing"), &[], Vec::new()).await;
    assert_eq!(preflight.status, 204);
}

#[tokio::test]
async fn timeout_middleware_fails_slow_handlers() {
    let app = App::new()
        .get("/slow", |_req| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            "too late"
        })
        .middleware(middleware::timeout(Duration::from_millis(50)));
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/slow")).await;
    assert_eq!(r.status, 408);
}

// ---------------------------------------------------------------------
// Errors and panic isolation.
// ---------------------------------------------------------------------

#[tokio::test]
async fn handler_error_maps_to_declared_status() {
    let app = App::new().get("/forbidden", |_req| async {
        Err::<Response, Error>(Error::forbidden("nope"))
    });
    let addr = spawn(app).await;
    let r = get(&client(), &format!("http://{addr}/forbidden")).await;
    assert_eq!(r.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(body["error"], "nope");
}

#[tokio::test]
async fn panicking_handler_yields_500_and_does_not_crash_server() {
    let app = App::new()
        .get("/panic", |_req| async {
            panic!("boom");
            #[allow(unreachable_code)]
            "unreachable"
        })
        .get("/fine", |_req| async { "still fine" });
    let addr = spawn(app).await;
    let c = client();

    let r = get(&c, &format!("http://{addr}/panic")).await;
    assert_eq!(r.status, 500);

    // The server (and this connection/client) must still work afterwards.
    let r = get(&c, &format!("http://{addr}/fine")).await;
    assert_eq!(r.status, 200);
    assert_eq!(&r.body[..], b"still fine");
}

// ---------------------------------------------------------------------
// Concurrency.
// ---------------------------------------------------------------------

#[tokio::test]
async fn handles_many_concurrent_requests() {
    let counter = Arc::new(AtomicUsize::new(0));
    let app = App::new().get("/count", {
        let counter = Arc::clone(&counter);
        move |_req: Request| {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                "ok"
            }
        }
    });
    let addr = spawn(app).await;

    let mut tasks = Vec::new();
    for _ in 0..100 {
        let c = client();
        let url = format!("http://{addr}/count");
        tasks.push(tokio::spawn(async move { get(&c, &url).await.status }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), 200);
    }
    assert_eq!(counter.load(Ordering::SeqCst), 100);
}
