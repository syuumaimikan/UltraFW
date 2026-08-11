//! End-to-end benchmarks over real loopback TCP: JSON response construction,
//! a large response body, and middleware-chain overhead. Unlike
//! `benches/router.rs`, these go through the full stack (TCP accept, HTTP/1.1
//! parsing, routing, middleware, response encoding) via the public `App`
//! API, so loopback/OS overhead is part of the number — that's the price of
//! only exercising the public API, but the *relative* comparisons
//! (middleware on/off, small/large body) are still meaningful.

use std::time::Duration;

use bytes::Bytes;
use criterion::{criterion_group, criterion_main, Criterion};
use http_body_util::{BodyExt, Empty};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use tokio::runtime::Runtime;
use ultrafw::*;

const JSON_ADDR: &str = "127.0.0.1:38101";
const LARGE_ADDR: &str = "127.0.0.1:38102";
const MW_NONE_ADDR: &str = "127.0.0.1:38103";
const MW_FULL_ADDR: &str = "127.0.0.1:38104";

fn start_server(addr: &'static str, app: App) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("bench server runtime");
        rt.block_on(async move {
            let _ = app.listen(addr).await;
        });
    });
}

fn wait_until_ready(addr: &str) {
    for _ in 0..500 {
        if std::net::TcpStream::connect(addr).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("server at {addr} did not start in time");
}

fn setup() -> Runtime {
    start_server(
        JSON_ADDR,
        App::new().get("/json", |_req| async {
            Response::json(serde_json::json!({
                "id": 1,
                "name": "ultrafw",
                "active": true,
                "tags": ["fast", "light", "rust"],
            }))
        }),
    );

    let large_payload: Bytes = Bytes::from(vec![b'x'; 256 * 1024]);
    start_server(
        LARGE_ADDR,
        App::new().get("/large", move |_req| {
            let payload = large_payload.clone();
            async move { Response::bytes(payload) }
        }),
    );

    start_server(MW_NONE_ADDR, App::new().get("/", |_req| async { "ok" }));

    start_server(
        MW_FULL_ADDR,
        App::new()
            .get("/", |_req| async { "ok" })
            .middleware(middleware::request_id())
            .middleware(middleware::cors(middleware::CorsConfig::default())),
    );

    for addr in [JSON_ADDR, LARGE_ADDR, MW_NONE_ADDR, MW_FULL_ADDR] {
        wait_until_ready(addr);
    }

    Runtime::new().expect("bench client runtime")
}

type HttpClient = Client<hyper_util::client::legacy::connect::HttpConnector, Empty<Bytes>>;

async fn get(client: HttpClient, url: hyper::Uri) {
    let resp = client.get(url).await.unwrap();
    resp.into_body().collect().await.unwrap();
}

fn bench_http(c: &mut Criterion) {
    let rt = setup();
    let client: HttpClient = Client::builder(TokioExecutor::new()).build_http();

    let json_url: hyper::Uri = format!("http://{JSON_ADDR}/json").parse().unwrap();
    let large_url: hyper::Uri = format!("http://{LARGE_ADDR}/large").parse().unwrap();
    let mw_none_url: hyper::Uri = format!("http://{MW_NONE_ADDR}/").parse().unwrap();
    let mw_full_url: hyper::Uri = format!("http://{MW_FULL_ADDR}/").parse().unwrap();

    let mut group = c.benchmark_group("http");
    group.sample_size(50);

    group.bench_function("json_response", |b| {
        b.to_async(&rt).iter(|| get(client.clone(), json_url.clone()));
    });

    group.bench_function("large_response_256kb", |b| {
        b.to_async(&rt).iter(|| get(client.clone(), large_url.clone()));
    });

    group.bench_function("middleware_none", |b| {
        b.to_async(&rt).iter(|| get(client.clone(), mw_none_url.clone()));
    });

    group.bench_function("middleware_request_id_and_cors", |b| {
        b.to_async(&rt).iter(|| get(client.clone(), mw_full_url.clone()));
    });

    group.finish();
}

criterion_group!(benches, bench_http);
criterion_main!(benches);
