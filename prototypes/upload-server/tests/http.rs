use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use bound_upload_test::{
    config::Config,
    http::{self, App},
    store::{Limits, Store},
};
use http_body_util::BodyExt;
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, path::Path, sync::Arc};
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789abcdef-0123456789";
const ID: &str = "00112233445566778899aabbccddeeff";

fn app_in(dir: &Path, change: impl Fn(&mut Limits)) -> Arc<App> {
    let config = Config::load(|k| match k {
        "BOUND_UPLOAD_TOKEN" => Some(TOKEN.into()),
        "BOUND_TRUSTED_PROXIES" => Some("10.0.0.1".into()),
        "BOUND_DATA_DIR" => Some(dir.to_str().unwrap().into()),
        _ => None,
    })
    .unwrap();
    let mut limits = Limits {
        part: 100,
        file: 1000,
        storage: 2000,
        min_free: 1,
        unfinished: 5,
        lifetime_ms: 60_000,
    };
    change(&mut limits);
    App::new(config, Store::open(dir, limits).unwrap())
}

struct Part<'a> {
    id: &'a str,
    n: u32,
    parts: u32,
    size: u64,
    body: &'a [u8],
}

fn put(p: &Part) -> Request<Body> {
    request("PUT", &format!("/v1/transfers/{}/parts/{}", p.id, p.n))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-length", p.body.len())
        .header("bound-parts", p.parts)
        .header("bound-size", p.size)
        .header("bound-part-sha256", hex::encode(Sha256::digest(p.body)))
        .body(Body::from(p.body.to_vec()))
        .unwrap()
}

fn request(method: &str, uri: &str) -> axum::http::request::Builder {
    let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
    Request::builder()
        .method(method)
        .uri(uri)
        .extension(ConnectInfo(peer))
}

async fn send(router: Router, r: Request<Body>) -> (StatusCode, String) {
    let response = router.oneshot(r).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn upload(app: &Arc<App>, p: Part<'_>) -> StatusCode {
    send(http::public(app.clone()), put(&p)).await.0
}

fn files(dir: &Path) -> Vec<String> {
    let Ok(d) = std::fs::read_dir(dir.join("transfers").join(ID)) else {
        return vec![];
    };
    d.map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn parts_in_any_order_become_stored_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    let p = |n, body| Part {
        id: ID,
        n,
        parts: 3,
        size: 25,
        body,
    };
    assert_eq!(upload(&app, p(3, b"tail!")).await, StatusCode::ACCEPTED);
    assert_eq!(
        upload(&app, p(1, b"0123456789")).await,
        StatusCode::ACCEPTED
    );
    drop(app);
    let app = app_in(dir.path(), |_| {});
    assert_eq!(upload(&app, p(1, b"0123456789")).await, StatusCode::OK);
    assert_eq!(upload(&app, p(2, b"abcdefghij")).await, StatusCode::CREATED);
    assert_eq!(upload(&app, p(2, b"abcdefghij")).await, StatusCode::OK);
    let get = request("GET", &format!("/v1/transfers/{ID}"))
        .header("authorization", format!("Bearer {TOKEN}"));
    let (_, body) = send(http::public(app), get.body(Body::empty()).unwrap()).await;
    assert!(body.contains("\"state\":\"stored\""), "{body}");
}

#[tokio::test]
async fn conflicting_or_inconsistent_parts_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    let p = |n, parts, size, body| Part {
        id: ID,
        n,
        parts,
        size,
        body,
    };
    assert_eq!(
        upload(&app, p(1, 2, 20, b"0123456789")).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        upload(&app, p(1, 2, 20, b"9876543210")).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        upload(&app, p(2, 3, 20, b"0123456789")).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        upload(&app, p(2, 2, 20, b"short")).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(&app, p(3, 2, 20, b"0123456789")).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(&app, p(0, 2, 20, b"0123456789")).await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn unauthenticated_upload_is_refused_without_reading_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    let stream = futures_util::stream::poll_fn(
        |_| -> std::task::Poll<Option<Result<Bytes, std::io::Error>>> { panic!("body was read") },
    );
    let r = request("PUT", &format!("/v1/transfers/{ID}/parts/1"))
        .header("authorization", "Bearer wrong")
        .header("content-length", 10)
        .body(Body::from_stream(stream))
        .unwrap();
    assert_eq!(send(http::public(app), r).await.0, StatusCode::UNAUTHORIZED);
    assert!(files(dir.path()).is_empty());
}

#[tokio::test]
async fn repeated_failures_are_limited_per_client_not_per_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    let attempt = async |ip: &str, token: &str| {
        let r = request("GET", &format!("/v1/transfers/{ID}"))
            .header("x-forwarded-for", ip)
            .header("authorization", format!("Bearer {token}"));
        send(http::public(app.clone()), r.body(Body::empty()).unwrap())
            .await
            .0
    };
    for _ in 0..20 {
        assert_eq!(
            attempt("203.0.113.7", "wrong").await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        attempt("203.0.113.7", TOKEN).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(attempt("203.0.113.8", TOKEN).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn damaged_and_interrupted_parts_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    let mut r = put(&Part {
        id: ID,
        n: 1,
        parts: 1,
        size: 5,
        body: b"hello",
    });
    r.headers_mut()
        .insert("bound-part-sha256", "0".repeat(64).parse().unwrap());
    assert_eq!(
        send(http::public(app.clone()), r).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let mut r = put(&Part {
        id: ID,
        n: 1,
        parts: 1,
        size: 5,
        body: b"hello",
    });
    *r.body_mut() = Body::from_stream(futures_util::stream::iter([
        Ok(Bytes::from_static(b"he")),
        Err(std::io::Error::other("gone")),
    ]));
    assert_eq!(
        send(http::public(app.clone()), r).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(files(dir.path()), ["meta.json"]);
    let p = Part {
        id: ID,
        n: 1,
        parts: 1,
        size: 5,
        body: b"hello",
    };
    assert_eq!(upload(&app, p).await, StatusCode::CREATED);
}

#[tokio::test]
async fn limits_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |l| {
        l.unfinished = 2;
        l.storage = 1000;
    });
    let ids: Vec<String> = (1..=3u8).map(|n| hex::encode([n; 16])).collect();
    let p = |id, size, body| Part {
        id,
        n: 1,
        parts: 2,
        size,
        body,
    };
    assert_eq!(
        upload(&app, p(&ids[0], 900, &[0; 101])).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        upload(&app, p(&ids[0], 1001, b"x")).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        upload(&app, p(&ids[0], 900, b"x")).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        upload(&app, p(&ids[1], 101, b"x")).await,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert_eq!(
        upload(&app, p(&ids[1], 100, b"x")).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        upload(&app, p(&ids[2], 2, b"x")).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn states_and_metrics_follow_storage() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |l| l.storage = 5);
    let ask = async |uri: &str| {
        send(
            http::internal(app.clone()),
            Request::get(uri).body(Body::empty()).unwrap(),
        )
        .await
    };
    assert_eq!(ask("/readyz").await, (StatusCode::OK, "ready\n".into()));
    let p = Part {
        id: ID,
        n: 1,
        parts: 1,
        size: 5,
        body: b"hello",
    };
    assert_eq!(upload(&app, p).await, StatusCode::CREATED);
    let (code, text) = ask("/readyz?verbose").await;
    assert_eq!(code, StatusCode::OK);
    assert!(
        text.starts_with("degraded\nreason: storage limit reached"),
        "{text}"
    );
    let metrics = ask("/metrics").await.1;
    assert!(
        metrics.contains("bound_transfers{state=\"stored\"} 1"),
        "{metrics}"
    );
    assert!(metrics.contains("bound_stored_bytes{state=\"stored\"} 5"));
    assert!(!metrics.contains(ID) && !metrics.contains("10.0.0"));
    app.drain();
    assert_eq!(ask("/readyz").await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(ask("/livez").await.0, StatusCode::OK);
}

#[tokio::test]
async fn internal_endpoints_are_not_public() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |_| {});
    for (path, want) in [
        ("/healthz", 200),
        ("/livez", 404),
        ("/readyz", 404),
        ("/metrics", 404),
    ] {
        let r = request("GET", path).body(Body::empty()).unwrap();
        assert_eq!(
            send(http::public(app.clone()), r).await.0.as_u16(),
            want,
            "{path}"
        );
    }
}

#[tokio::test]
async fn expired_transfers_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), |l| l.lifetime_ms = 1);
    let p = Part {
        id: ID,
        n: 1,
        parts: 1,
        size: 5,
        body: b"hello",
    };
    upload(&app, p).await;
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(app.store.status(ID).is_none());
    app.tidy();
    assert!(!dir.path().join("transfers").join(ID).exists());
}
