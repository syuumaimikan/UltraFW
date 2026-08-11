//! Pure routing-layer benchmarks: `ultrafw-router`'s `Router::find` in
//! isolation, no HTTP/network involved. This is the number that matters
//! most for the "zero-copy, high-speed routing" claim, since it measures
//! exactly the router's hot path with nothing else in the way.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use ultrafw_router::{Method, Router};

fn build_router(route_count: usize) -> Router<usize> {
    let mut router = Router::new();
    router.insert(Method::Get, "/", 0);
    router.insert(Method::Get, "/users", 1);
    router.insert(Method::Get, "/users/:id", 2);
    router.insert(Method::Get, "/users/:id/posts/:post_id", 3);
    router.insert(Method::Get, "/static/*", 4);

    // Pad the tree with extra static siblings so lookups aren't trivially
    // "the only route in the tree" — more representative of a real app.
    const EXTRA_PATHS: &[&str] = &[
        "/about", "/contact", "/pricing", "/docs", "/blog", "/api/v1/status", "/api/v1/health",
        "/api/v1/metrics", "/settings", "/settings/profile", "/settings/security",
        "/settings/billing", "/orgs/:org_id", "/orgs/:org_id/members", "/orgs/:org_id/teams",
    ];
    for (i, path) in EXTRA_PATHS.iter().take(route_count).enumerate() {
        router.insert(Method::Get, path, 100 + i);
    }
    router
}

fn bench_router(c: &mut Criterion) {
    let router = build_router(15);

    let mut group = c.benchmark_group("router");

    group.bench_function(BenchmarkId::new("lookup", "static"), |b| {
        b.iter(|| router.find(Method::Get, std::hint::black_box("/users")));
    });

    group.bench_function(BenchmarkId::new("lookup", "param"), |b| {
        b.iter(|| router.find(Method::Get, std::hint::black_box("/users/1234")));
    });

    group.bench_function(BenchmarkId::new("lookup", "multi_param"), |b| {
        b.iter(|| router.find(Method::Get, std::hint::black_box("/users/1234/posts/5678")));
    });

    group.bench_function(BenchmarkId::new("lookup", "wildcard"), |b| {
        b.iter(|| router.find(Method::Get, std::hint::black_box("/static/css/app.min.css")));
    });

    group.bench_function(BenchmarkId::new("lookup", "not_found_404"), |b| {
        b.iter(|| router.find(Method::Get, std::hint::black_box("/this/does/not/exist")));
    });

    group.finish();
}

criterion_group!(benches, bench_router);
criterion_main!(benches);
