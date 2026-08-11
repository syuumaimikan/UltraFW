# UltraFW

Rust製の軽量・高速・低メモリを志向した非同期Webフレームワーク。Tokio + Hyper上に構築し、hot path（ルーティング・パラメータ抽出）でのアロケーションを可能な限り排除している。

## 1. 特徴

- **zero-copy寄りのルーティング**: methodごとに分離されたトライ木。`Router::find` はアロケーションを行わず、パスパラメータはオフセット参照（`Copy`な `Params`）として返す。
- **低アロケーション**: パス/ヘッダ/クエリの読み取りはゼロコピー。ボディは `Bytes` ベース。
- **panic isolation**: ハンドラのpanicはconnectionごとcatchされ、`500`を返して他のリクエスト処理は継続する。
- **段階的な機能**: JSON・静的ファイル配信・gzip圧縮・HTTP/2・proc-macroはすべて任意のCargo feature。使わなければバイナリに含まれない。
- **HTTP層とframework層の分離**: `ultrafw-http` はrouting/middlewareを一切知らない。`serve(addr, |Request| -> Response, ..)` のみが境界。

## 2. Install

```toml
[dependencies]
ultrafw = "0.1"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
serde = { version = "1", features = ["derive"] } # JSONを使う場合
serde_json = "1"
```

Cargo features（`json` はdefault）:

| feature       | 内容                                  |
|---------------|---------------------------------------|
| `json`        | `req.json()` / `Response::json()` / `Json<T>` |
| `macros`      | `#[ultrafw::main]`                     |
| `static`      | `App::static_dir(...)`                |
| `compression` | gzip圧縮ミドルウェア                  |
| `http2`       | HTTP/2 (h2c) 対応                      |

## 3. Hello World

```rust
use ultrafw::*;

#[tokio::main]
async fn main() -> Result<()> {
    App::new()
        .get("/", |_req| async { "Hello, Ultra!" })
        .listen("0.0.0.0:3000")
        .await
}
```

## 4. Routing

```rust
App::new()
    .get("/", |_req| async { "root" })
    .get("/users/:id", |req: Request| async move {
        req.param("id").unwrap_or("").to_string()
    })
    .get("/users/:id/posts/:post_id", |req: Request| async move {
        format!("{}/{}", req.param("id").unwrap(), req.param("post_id").unwrap())
    })
    .get("/static/*", |req: Request| async move {
        req.param("*").unwrap_or("").to_string() // ワイルドカードの残り部分
    })
    .post("/users", |_req| async { "created" })
    .put("/users/:id", |_req| async { "updated" })
    .patch("/users/:id", |_req| async { "patched" })
    .delete("/users/:id", |_req| async { "deleted" })
    .options("/users", |_req| async { "" });
```

- 静的セグメントがパラメータより優先してマッチする（`/users/me` > `/users/:id`）。
- 未登録パスは `404`、登録済みパスに対する未対応メソッドは `405` を返す。
- `HEAD` は明示登録がなければ同パスの `GET` ハンドラへフォールバックし、ボディを取り除く。

`Request` はゼロコピーなアクセサを提供する: `method()` `path()` `uri()` `query()` `query_param(key)` `header(name)` `param(name)` に加え、非同期の `body()` `text()` `json::<T>()`。

## 5. JSON

```rust
#[derive(serde::Serialize, serde::Deserialize)]
struct User { id: u32, name: String }

App::new()
    .get("/users/:id", |req: Request| async move {
        Response::json(serde_json::json!({ "id": req.param("id") }))
    })
    .post("/users", |mut req: Request| async move {
        let user = req.json::<User>().await?;
        Ok::<_, Error>(Response::json(user))
    });
```

`Json<T>` ラッパー（`ultrafw-json`）はハンドラの戻り値としても使える: `async fn h() -> Json<User> { .. }`。

## 6. Middleware

```rust
use std::time::{Duration, Instant};

App::new()
    .get("/", |_req| async { "ok" })
    .middleware(|req, next| async move {
        let start = Instant::now();
        let response = next.run(req).await; // Rustには `next(req)` 相当の呼び出し構文がないため `.run()`
        eprintln!("{:?}", start.elapsed());
        response
    })
    .middleware(middleware::request_id())
    .middleware(middleware::cors(middleware::CorsConfig::default()))
    .middleware(middleware::timeout(Duration::from_secs(5)));
    // middleware::logger() / middleware::compression()（要 "compression" feature）も利用可能
```

登録順に外側から包む「オニオン」モデル。組み込みミドルウェアはcoreから分離されており、使わなければコンパイルもされない。

## 7. Benchmark

`cargo bench` (Criterion) で以下を計測する:

- `benches/router.rs`: `ultrafw-router` 単体のルックアップ（static/param/多重param/wildcard/404）。ネットワークを介さない純粋なルーティング性能。
- `benches/http.rs`: 実ループバックTCP経由の `App`（JSON応答・256KB応答・middleware有無の比較）。

このリポジトリの開発サンドボックス環境で一度実行した参考値（クイックモード、環境依存・再現性は保証しない）:

```
router/lookup/static        ~28 ns
router/lookup/param         ~55 ns
router/lookup/multi_param   ~58 ns
router/lookup/wildcard      ~32 ns
router/lookup/not_found_404 ~28 ns

http/json_response                    ~175 µs (loopback込み)
http/large_response_256kb             ~450 µs (loopback込み)
http/middleware_none                  ~155 µs
http/middleware_request_id_and_cors   ~175 µs
```

Hono/axum/actix-web等との比較ベンチマークは、それらをcore crateの依存に混入させないため、また未検証の数値を主張しないために本リポジトリには同梱していない。必要であれば `benches/` に別バイナリとして追加できる設計になっている。

## 8. Architecture

```
ultrafw-router  --- method別トライ木。Router<T> は http非依存。パラメータはオフセット参照でCopy。
      ^
ultrafw-http    --- hyper上のRequest/Response/Body、IntoResponse、serve()。routing/middlewareを知らない。
      ^
ultrafw-json    --- Json<T> (IntoResponse実装)。ultrafw-httpに依存。
      ^
ultrafw-macros  --- #[ultrafw::main] などのproc-macro（featureで分離）。
      ^
ultrafw         --- App / Request(パラメータ付き) / Middleware chain / 組み込みmiddleware / static file配信。
```

- `App` はbuilderパターンで `self` を消費して返す。ルート登録はサーバ起動前の一度きりの処理としてアロケーションを許容し、リクエスト処理のhot pathでは avoid している。
- コネクションはTokioタスク単位でserveされ、各リクエストのハンドラ呼び出しは `catch_unwind` でラップされる（1リクエストのpanicが同一keep-alive接続上の他のリクエストを巻き込まない）。
- HTTP/1.1が既定。`http2` featureで `hyper-util` の自動ネゴシエーション(h2c)に切り替わる。HTTP/3は将来的に `ultrafw-http::serve` と並ぶ別のトランスポート実装として追加できる設計。

## Workspace

```
ultrafw/
├── crates/
│   ├── ultrafw/          # App, Request, Middleware, Error
│   ├── ultrafw-router/   # トライ木ルーター
│   ├── ultrafw-http/     # hyperベースのHTTP層
│   ├── ultrafw-json/     # Json<T>
│   └── ultrafw-macros/   # #[ultrafw::main]
├── examples/             # hello.rs, full.rs
├── benches/              # router.rs, http.rs (Criterion)
├── tests/                # integration.rs
└── README.md
```

## Testing

```
cargo check --workspace --all-features
cargo test  --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo bench -p ultrafw-router
cargo bench -p ultrafw --features json
```
