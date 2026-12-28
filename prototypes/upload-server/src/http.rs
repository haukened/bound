use crate::{
    client_ip::{client_ip, looks_like_unlisted_proxy, shorten},
    config::Config,
    log,
    store::{Begin, PartRequest, Reject, Status, Store, valid_id},
};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, MatchedPath, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Json, Response},
    routing::{get, put},
};
use futures_util::StreamExt;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{io::AsyncWriteExt, sync::Semaphore};

const IDLE_BODY: Duration = Duration::from_secs(120);
const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 20;

#[derive(Default)]
struct Counters {
    requests: Mutex<BTreeMap<(String, u16), u64>>,
    security: Mutex<BTreeMap<&'static str, u64>>,
    parts: AtomicU64,
    received_bytes: AtomicU64,
    expired: AtomicU64,
}

pub struct App {
    pub config: Config,
    pub store: Store,
    uploads: Semaphore,
    failures: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    counters: Counters,
    draining: AtomicBool,
    storage_failed: AtomicBool,
    warned_proxy: AtomicBool,
    last_state: Mutex<&'static str>,
}

impl App {
    pub fn new(config: Config, store: Store) -> Arc<Self> {
        Arc::new(App {
            uploads: Semaphore::new(config.max_concurrent),
            config,
            store,
            failures: Default::default(),
            counters: Default::default(),
            draining: AtomicBool::new(false),
            storage_failed: AtomicBool::new(false),
            warned_proxy: AtomicBool::new(false),
            last_state: Mutex::new("starting"),
        })
    }

    pub fn drain(&self) {
        self.draining.store(true, Relaxed);
        self.refresh_state();
    }

    /// Current state and, unless it's `ready`, the reason. Logs each change once.
    pub fn refresh_state(&self) -> (&'static str, &'static str) {
        let now = self.current_state();
        let mut last = self.last_state.lock().unwrap();
        if *last != now.0 {
            *last = now.0;
            let fields = json!({"state": now.0, "reason": now.1});
            if now.0 == "failed" {
                log::error("state_changed", fields);
            } else {
                log::info("state_changed", fields);
            }
        }
        now
    }

    fn current_state(&self) -> (&'static str, &'static str) {
        if self.draining.load(Relaxed) {
            return ("draining", "shutting down");
        }
        if self.storage_failed.load(Relaxed) {
            return ("failed", "storage can't be used");
        }
        let limits = self.store.limits();
        match self.store.free_disk() {
            Err(_) => ("failed", "storage can't be used"),
            Ok(free) if free < limits.min_free => ("degraded", "disk is nearly full"),
            Ok(_) if self.store.totals().reserved_bytes >= limits.storage => {
                ("degraded", "storage limit reached")
            }
            Ok(_) => ("ready", ""),
        }
    }

    /// Removes expired transfers and forgets old failures.
    pub fn tidy(&self) {
        match self.store.expire() {
            Ok(n) => {
                self.storage_failed.store(false, Relaxed);
                if n > 0 {
                    self.counters.expired.fetch_add(n as u64, Relaxed);
                    log::info("transfers_expired", json!({"count": n}));
                }
            }
            Err(e) => {
                self.storage_failed.store(true, Relaxed);
                log::error("cleanup_failed", json!({"reason": e.kind().to_string()}));
            }
        }
        self.failures
            .lock()
            .unwrap()
            .retain(|_, (since, _)| since.elapsed() < FAILURE_WINDOW);
        self.refresh_state();
    }

    fn security(&self, event: &'static str, reason: &str, ip: IpAddr, route: &str, status: u16) {
        *self
            .counters
            .security
            .lock()
            .unwrap()
            .entry(event)
            .or_default() += 1;
        log::warn(
            event,
            json!({"category": "security", "reason": reason, "client_ip": ip.to_string(),
                   "route": route, "status": status}),
        );
    }

    fn too_many_failures(&self, ip: IpAddr) -> bool {
        let f = self.failures.lock().unwrap();
        f.get(&ip)
            .is_some_and(|(since, n)| since.elapsed() < FAILURE_WINDOW && *n >= MAX_FAILURES)
    }

    fn count_failure(&self, ip: IpAddr) {
        let mut f = self.failures.lock().unwrap();
        let e = f.entry(ip).or_insert((Instant::now(), 0));
        if e.0.elapsed() >= FAILURE_WINDOW {
            *e = (Instant::now(), 0);
        }
        e.1 += 1;
    }

    fn token_ok(&self, headers: &HeaderMap) -> bool {
        let given = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        // Comparing hashes keeps the comparison independent of the token's length.
        given.is_some_and(|t| {
            Sha256::digest(t.as_bytes())
                .as_slice()
                .ct_eq(&self.config.token_hash)
                .into()
        })
    }
}

type Shared = State<Arc<App>>;

pub fn public(app: Arc<App>) -> Router {
    Router::new()
        .route("/v1/transfers/{id}/parts/{number}", put(put_part))
        .route(
            "/v1/transfers/{id}",
            get(get_transfer).delete(delete_transfer),
        )
        // Runs before the handlers, so nothing reads a body until the token is accepted.
        .route_layer(middleware::from_fn_with_state(app.clone(), authenticate))
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(app.clone(), record))
        .with_state(app)
}

pub fn internal(app: Arc<App>) -> Router {
    Router::new()
        .route("/livez", get(|| async { "ok" }))
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .with_state(app)
}

fn route_of(req: &Request) -> String {
    req.extensions()
        .get::<MatchedPath>()
        .map_or("unmatched", |m| m.as_str())
        .to_string()
}

fn ip_of(app: &App, req: &Request) -> IpAddr {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .expect("server provides the peer address");
    let proxies = &app.config.trusted_proxies;
    if looks_like_unlisted_proxy(peer, req.headers(), proxies)
        && !app.warned_proxy.swap(true, Relaxed)
    {
        log::warn(
            "proxy_not_trusted",
            json!({"reason": "a private address sent forwarding headers but isn't in BOUND_TRUSTED_PROXIES"}),
        );
    }
    client_ip(peer, req.headers(), proxies)
}

async fn record(State(app): Shared, req: Request, next: Next) -> Response {
    let started = Instant::now();
    let (route, method) = (route_of(&req), req.method().to_string());
    let method = if method.len() > 10 {
        "OTHER".into()
    } else {
        method
    };
    let ip = ip_of(&app, &req);
    let length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let response = next.run(req).await;
    let status = response.status().as_u16();
    *app.counters
        .requests
        .lock()
        .unwrap()
        .entry((route.clone(), status))
        .or_default() += 1;
    if route != "/healthz" {
        log::info(
            "request",
            json!({"method": method, "route": route, "status": status, "bytes": length.unwrap_or(0),
                   "duration_ms": started.elapsed().as_millis() as u64, "client_net": shorten(ip)}),
        );
    }
    response
}

async fn authenticate(State(app): Shared, req: Request, next: Next) -> Response {
    let (ip, route) = (ip_of(&app, &req), route_of(&req));
    if app.too_many_failures(ip) {
        app.security("rate_limited", "too many failed attempts", ip, &route, 429);
        return problem(StatusCode::TOO_MANY_REQUESTS, "try again later");
    }
    if !app.token_ok(req.headers()) {
        app.count_failure(ip);
        let missing = !req.headers().contains_key(header::AUTHORIZATION);
        let reason = if missing {
            "missing_token"
        } else {
            "bad_token"
        };
        app.security("auth_failed", reason, ip, &route, 401);
        return problem(StatusCode::UNAUTHORIZED, "not authorized");
    }
    next.run(req).await
}

fn problem(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error": message}))).into_response()
}

fn reject(r: Reject) -> Response {
    let (status, message) = match r {
        Reject::Invalid(m) => (StatusCode::BAD_REQUEST, m),
        Reject::Conflict => (StatusCode::CONFLICT, "different content already exists"),
        Reject::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "too large"),
        Reject::TooManyUnfinished => (StatusCode::TOO_MANY_REQUESTS, "too many unfinished uploads"),
        Reject::Full => (StatusCode::INSUFFICIENT_STORAGE, "storage is full"),
        Reject::Gone => (StatusCode::GONE, "transfer has expired or was deleted"),
        Reject::Io => {
            log::error("storage_error", json!({}));
            (StatusCode::INTERNAL_SERVER_ERROR, "storage error")
        }
    };
    problem(status, message)
}

fn saved(status: Status, new: bool) -> Response {
    let code = match (new, status.state) {
        (false, _) => StatusCode::OK,
        (true, "stored") => StatusCode::CREATED,
        (true, _) => StatusCode::ACCEPTED,
    };
    (code, Json(status)).into_response()
}

fn number<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

async fn put_part(
    State(app): Shared,
    Path((id, part)): Path<(String, u32)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if app.draining.load(Relaxed) {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "shutting down");
    }
    let Some(length) = number(&headers, "content-length") else {
        return problem(StatusCode::LENGTH_REQUIRED, "Content-Length is required");
    };
    let (Some(parts), Some(size), Some(sha256)) = (
        number(&headers, "bound-parts"),
        number(&headers, "bound-size"),
        number::<String>(&headers, "bound-part-sha256"),
    ) else {
        return problem(StatusCode::BAD_REQUEST, "missing or invalid Bound headers");
    };
    let Ok(_permit) = app.uploads.try_acquire() else {
        return problem(StatusCode::TOO_MANY_REQUESTS, "too many uploads at once");
    };
    let request = PartRequest {
        id,
        number: part,
        parts,
        size,
        length,
        sha256,
    };
    let tmp = match app.store.begin(&request) {
        Ok(Begin::Write(path)) => TempFile(Some(path)),
        Ok(Begin::AlreadyHave(status)) => return saved(status, false),
        Err(r) => return reject(r),
    };
    match receive(&app, &request, tmp.0.as_deref().unwrap(), body).await {
        Ok(()) => {}
        Err(response) => return response,
    }
    match app.store.finish(&request, &tmp.keep()) {
        Ok(status) => {
            app.counters.parts.fetch_add(1, Relaxed);
            log::info(
                "part_saved",
                json!({"part": part, "parts": status.parts, "received": status.received_parts,
                       "state": status.state}),
            );
            saved(status, true)
        }
        Err(r) => reject(r),
    }
}

/// Deletes the partial file if the request ends early, including when the client disconnects.
struct TempFile(Option<std::path::PathBuf>);
impl TempFile {
    fn keep(mut self) -> std::path::PathBuf {
        self.0.take().unwrap()
    }
}
impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

async fn receive(
    app: &App,
    r: &PartRequest,
    path: &std::path::Path,
    body: Body,
) -> Result<(), Response> {
    let io = |_| reject(Reject::Io);
    let mut file = tokio::fs::File::create(path).await.map_err(io)?;
    let (mut hash, mut total) = (Sha256::new(), 0u64);
    let mut stream = body.into_data_stream();
    loop {
        let chunk = match tokio::time::timeout(IDLE_BODY, stream.next()).await {
            Err(_) => return Err(problem(StatusCode::REQUEST_TIMEOUT, "upload stalled")),
            Ok(None) => break,
            Ok(Some(Err(_))) => {
                log::info(
                    "upload_interrupted",
                    json!({"part": r.number, "bytes": total}),
                );
                return Err(problem(StatusCode::BAD_REQUEST, "upload interrupted"));
            }
            Ok(Some(Ok(chunk))) => chunk,
        };
        total += chunk.len() as u64;
        if total > r.length {
            return Err(problem(StatusCode::BAD_REQUEST, "more data than declared"));
        }
        hash.update(&chunk);
        app.counters
            .received_bytes
            .fetch_add(chunk.len() as u64, Relaxed);
        file.write_all(&chunk).await.map_err(io)?;
    }
    if total != r.length {
        return Err(problem(StatusCode::BAD_REQUEST, "less data than declared"));
    }
    if hex::encode(hash.finalize()) != r.sha256 {
        return Err(problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "content doesn't match its hash",
        ));
    }
    file.flush().await.map_err(io)?;
    file.sync_all().await.map_err(io)
}

async fn get_transfer(State(app): Shared, Path(id): Path<String>) -> Response {
    match app.store.status(&id) {
        Some(status) => Json(status).into_response(),
        None => problem(StatusCode::NOT_FOUND, "not found"),
    }
}

async fn delete_transfer(State(app): Shared, Path(id): Path<String>) -> Response {
    if !valid_id(&id) {
        return problem(StatusCode::NOT_FOUND, "not found");
    }
    match app.store.delete(&id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "not found"),
        Err(_) => reject(Reject::Io),
    }
}

async fn readyz(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let (state, reason) = app.refresh_state();
    let ok = matches!(state, "ready" | "degraded");
    let mut text = format!("{state}\n");
    if q.contains_key("verbose") {
        let t = app.store.totals();
        let l = app.store.limits();
        if !reason.is_empty() {
            let _ = writeln!(text, "reason: {reason}");
        }
        let free = app
            .store
            .free_disk()
            .map_or("unavailable".into(), |f| f.to_string());
        let _ = writeln!(text, "free disk: {free} bytes (minimum {})", l.min_free);
        let _ = writeln!(
            text,
            "storage: {} of {} bytes reserved",
            t.reserved_bytes, l.storage
        );
        let cleanup = if app.storage_failed.load(Relaxed) {
            "failed"
        } else {
            "ok"
        };
        let _ = writeln!(text, "cleanup: {cleanup}");
    }
    (
        if ok {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        text,
    )
        .into_response()
}

async fn metrics(State(app): Shared) -> Response {
    let (state, _) = app.refresh_state();
    let t = app.store.totals();
    let mut o = String::new();
    let mut metric = |name: &str, kind: &str, rows: Vec<(String, u64)>| {
        let _ = writeln!(o, "# TYPE {name} {kind}");
        for (labels, value) in rows {
            let _ = writeln!(o, "{name}{labels} {value}");
        }
    };
    let one = |v: u64| vec![(String::new(), v)];
    let by_state = |u, s| {
        vec![
            ("{state=\"uploading\"}".to_string(), u),
            ("{state=\"stored\"}".to_string(), s),
        ]
    };
    metric("bound_transfers", "gauge", by_state(t.uploading, t.stored));
    metric(
        "bound_stored_bytes",
        "gauge",
        by_state(t.uploading_bytes, t.stored_bytes),
    );
    metric("bound_reserved_bytes", "gauge", one(t.reserved_bytes));
    metric(
        "bound_storage_limit_bytes",
        "gauge",
        one(app.store.limits().storage),
    );
    metric(
        "bound_disk_free_bytes",
        "gauge",
        one(app.store.free_disk().unwrap_or(0)),
    );
    metric(
        "bound_oldest_transfer_age_seconds",
        "gauge",
        one(t.oldest_age_s),
    );
    metric("bound_next_expiry_seconds", "gauge", one(t.next_expiry_s));
    let c = &app.counters;
    metric(
        "bound_transfers_finished_total",
        "counter",
        vec![("{result=\"expired\"}".into(), c.expired.load(Relaxed))],
    );
    metric(
        "bound_parts_received_total",
        "counter",
        one(c.parts.load(Relaxed)),
    );
    metric(
        "bound_received_bytes_total",
        "counter",
        one(c.received_bytes.load(Relaxed)),
    );
    let requests = c.requests.lock().unwrap();
    metric(
        "bound_requests_total",
        "counter",
        requests
            .iter()
            .map(|((r, s), n)| (format!("{{route=\"{r}\",status=\"{s}\"}}"), *n))
            .collect(),
    );
    let security = c.security.lock().unwrap();
    metric(
        "bound_security_events_total",
        "counter",
        security
            .iter()
            .map(|(e, n)| (format!("{{event=\"{e}\"}}"), *n))
            .collect(),
    );
    metric(
        "bound_state",
        "gauge",
        ["starting", "ready", "degraded", "draining", "failed"]
            .iter()
            .map(|s| (format!("{{state=\"{s}\"}}"), (*s == state) as u64))
            .collect(),
    );
    let build = format!(
        "{{version=\"{}\",protocol=\"prototype\"}}",
        env!("CARGO_PKG_VERSION")
    );
    metric("bound_build_info", "gauge", vec![(build, 1)]);
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], o).into_response()
}
