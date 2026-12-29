//! The relay's API over HTTP.
use std::{
    fmt::Display,
    io::SeekFrom,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::{Body, BodyDataStream, Bytes},
    extract::{ConnectInfo, MatchedPath, Path, Query, Request, State},
    http::{HeaderMap, HeaderName, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use bound_domain::{DeviceId, EntryHash, Outcome, PART_BYTES, TransferId};
use bound_relay_core::{Arrival, Part, PartTicket, Refusal, Relay, Saved, Session};
use bound_wire::{MAX_FIRST_PART_BYTES, encode_batches, encode_inbox, encode_relay_status, read_header};
use futures_util::{StreamExt as _, stream};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt as _, AsyncSeekExt as _},
    sync::{Semaphore, watch},
};

use crate::{
    client_ip::{client_ip, looks_like_unlisted_proxy, shorten},
    config::Config,
    gate::Gate,
    hex, log,
    metrics::Counters,
    parts::{DiskParts, NotSaved},
    store::SqliteStore,
    unhex,
};

pub use crate::internal::internal;

/// Who makes a request, and the signature.
pub const REQUEST: HeaderName = HeaderName::from_static("bound-request");
/// What an uploaded part is, and the sender's signature.
pub const PART: HeaderName = HeaderName::from_static("bound-part");

/// How long a body may stand still.
const IDLE_BODY: Duration = Duration::from_secs(120);
/// The same, for what the relay reads only to be polite.
const IDLE_REST: Duration = Duration::from_secs(10);
/// The longest that a request for the inbox waits.
const LONGEST_WAIT: u64 = 60;
/// The largest log, or part of one, in a request.
const MAX_LOG_BODY: usize = 4 * 1024 * 1024;
const MAX_BODY: usize = 64 * 1024;
/// How much of a file is read at once.
const READ_BYTES: usize = 256 * 1024;

/// The running relay.
pub struct App {
    pub(crate) config: Config,
    relay: Mutex<Relay<SqliteStore, DiskParts>>,
    parts: DiskParts,
    bodies: Semaphore,
    gate: Gate,
    pub(crate) counters: Counters,
    /// Changes whenever a device could find something new.
    news: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
    pub(crate) is_broken: AtomicBool,
    warned_of_proxy: AtomicBool,
    pub(crate) last_state: Mutex<&'static str>,
    /// Makes the names of devices in the log useless after a restart.
    salt: [u8; 16],
}

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl App {
    /// Starts with what's stored.
    pub fn new(config: Config, store: SqliteStore, parts: DiskParts) -> Result<Arc<Self>, String> {
        let mut relay = Relay::new(store, parts.clone(), config.public_url.clone(), config.limits.clone());
        relay.remove_leftovers().map_err(|_| "leftover files can't be deleted")?;
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| "there's no randomness")?;
        Ok(Arc::new(Self {
            bodies: Semaphore::new(config.max_concurrent),
            config,
            relay: Mutex::new(relay),
            parts,
            gate: Gate::default(),
            counters: Counters::default(),
            news: watch::Sender::new(0),
            stopping: watch::Sender::new(false),
            is_broken: AtomicBool::new(false),
            warned_of_proxy: AtomicBool::new(false),
            last_state: Mutex::new("starting"),
            salt,
        }))
    }

    /// Asks the relay's rules, one request at a time. The disk may keep this thread busy.
    pub(crate) fn relay<T>(&self, act: impl FnOnce(&mut Relay<SqliteStore, DiskParts>) -> T) -> T {
        tokio::task::block_in_place(|| act(&mut self.relay.lock().unwrap_or_else(PoisonError::into_inner)))
    }

    /// Accepts no more work, and lets waiting requests go.
    pub fn stop(&self) {
        self.stopping.send_replace(true);
        self.refresh_state();
    }

    /// Returns once [`App::stop`] was called.
    pub async fn stopped(&self) {
        let _ = self.stopping.subscribe().wait_for(|stop| *stop).await;
    }

    pub(crate) fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    pub(crate) fn tell(&self) {
        self.news.send_modify(|count| *count += 1);
    }

    fn pseudonym(&self, device: DeviceId) -> String {
        let hash: [u8; 32] = Sha256::new().chain_update(self.salt).chain_update(device.0).finalize().into();
        hex(&hash).chars().take(8).collect()
    }
}

type Shared = State<Arc<App>>;
/// Whatever goes wrong becomes a response right away.
type Answer = Result<Response, Response>;

/// What devices can reach.
pub fn public(app: Arc<App>) -> Router {
    Router::new()
        .route("/v1/identities", post(register))
        .route("/v1/identities/{id}/log", get(read_log).post(add_entries))
        .route("/v1/recovery/{hash}", get(recover))
        .route("/v1/devices/{id}/prekeys", get(fetch_prekeys).put(publish_prekeys))
        .route("/v1/inbox", get(inbox))
        .route("/v1/transfers/{id}/parts/{number}", put(upload))
        .route("/v1/transfers/{id}/offer", get(offer))
        .route("/v1/transfers/{id}/payload", get(payload))
        .route("/v1/transfers/{id}/claim", post(claim).delete(release))
        .route("/v1/transfers/{id}/receipt", post(answer))
        .route("/v1/transfers/{id}/status", get(status))
        .route("/v1/transfers/{id}", delete(cancel))
        // Addresses that keep failing don't get as far as the checks above.
        .route_layer(middleware::from_fn_with_state(app.clone(), hold_back))
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(app.clone(), record))
        .with_state(app)
}

/// Goes along with a response, for the log.
#[derive(Clone, Copy)]
struct Refused(Refusal);
#[derive(Clone, Copy)]
struct By(DeviceId);

fn refuse(refusal: Refusal) -> Response {
    use Refusal::*;
    let (status, word) = match refusal {
        Malformed => (StatusCode::BAD_REQUEST, "malformed"),
        Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
        WrongTime => (StatusCode::UNAUTHORIZED, "wrong_time"),
        Replayed => (StatusCode::UNAUTHORIZED, "replayed"),
        Removed => (StatusCode::UNAUTHORIZED, "removed"),
        BadInvite => (StatusCode::FORBIDDEN, "bad_invite"),
        Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        NotFound => (StatusCode::NOT_FOUND, "not_found"),
        Conflict => (StatusCode::CONFLICT, "conflict"),
        Gone => (StatusCode::GONE, "gone"),
        TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        TooMany => (StatusCode::TOO_MANY_REQUESTS, "too_many"),
        Full => (StatusCode::INSUFFICIENT_STORAGE, "full"),
        Broken => (StatusCode::INTERNAL_SERVER_ERROR, "broken"),
    };
    let mut response = (status, word).into_response();
    response.extensions_mut().insert(Refused(refusal));
    response
}

fn stopping() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, "stopping").into_response()
}

/// The security event for a refused request, if it's one, with the reason.
fn security_event(refusal: Refusal, route: &str) -> Option<(&'static str, &'static str)> {
    match refusal {
        Refusal::Unauthorized => Some(("auth_failed", "bad_signature")),
        Refusal::WrongTime => Some(("auth_failed", "wrong_time")),
        Refusal::Replayed => Some(("auth_failed", "replayed")),
        Refusal::Removed => Some(("device_removed", "removed")),
        Refusal::BadInvite => Some(("invite_failed", "unknown_or_used")),
        Refusal::Malformed => Some(("request_malformed", "malformed")),
        Refusal::NotFound if route.starts_with("/v1/recovery/") => Some(("recovery_lookup_failed", "unknown")),
        _ => None,
    }
}

fn route_of(request: &Request) -> String {
    request.extensions().get::<MatchedPath>().map_or("unmatched", MatchedPath::as_str).into()
}

fn ip_of(app: &App, request: &Request) -> IpAddr {
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map_or(IpAddr::from([0, 0, 0, 0]), |peer| peer.0.ip());
    let proxies = &app.config.trusted_proxies;
    if looks_like_unlisted_proxy(peer, request.headers(), proxies) && !app.warned_of_proxy.swap(true, Relaxed) {
        let reason = "a private address sent forwarding headers but isn't in BOUND_TRUSTED_PROXIES";
        log::warn("proxy_not_trusted", json!({ "reason": reason }));
    }
    client_ip(peer, request.headers(), proxies)
}

/// Logs and counts every request, by its route and never by its address.
async fn record(State(app): Shared, request: Request, next: Next) -> Response {
    let started = Instant::now();
    let (ip, route) = (ip_of(&app, &request), route_of(&request));
    let method = Some(request.method().as_str()).filter(|method| method.len() <= 7).unwrap_or("OTHER").to_owned();
    let bytes = length_of(request.headers()).unwrap_or(0);
    let mut id = [0; 4];
    let _ = getrandom::fill(&mut id);
    let id = hex(&id);

    let response = next.run(request).await;
    let status = response.status().as_u16();
    app.counters.request(&route, status, started.elapsed());
    if let Some(Refused(refusal)) = response.extensions().get()
        && let Some((event, reason)) = security_event(*refusal, &route)
    {
        app.security(event, reason, ip, &route, status, &id);
        // A removed device is probably the owner's, at the owner's address.
        if event != "device_removed" {
            app.gate.failed(ip);
        }
    }
    if route != "/healthz" && app.config.logs_requests {
        let device = response.extensions().get().map(|By(device)| app.pseudonym(*device));
        let time = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let about = json!({"request_id": id, "method": method, "route": route, "status": status, "bytes": bytes,
            "duration_ms": time, "client_net": shorten(ip), "device": device});
        log::info("request", about);
    }
    response
}

async fn hold_back(State(app): Shared, request: Request, next: Next) -> Response {
    let (ip, route) = (ip_of(&app, &request), route_of(&request));
    // An upload is signed, though not as a request.
    let is_open = !request.headers().contains_key(REQUEST) && !request.headers().contains_key(PART);
    if app.gate.is_closed(ip) || is_open && !app.gate.may_ask(ip) {
        app.security("rate_limited", "too many requests", ip, &route, 429, "");
        return refuse(Refusal::TooMany);
    }
    if app.is_stopping() { stopping() } else { next.run(request).await }
}

impl App {
    fn security(&self, event: &'static str, reason: &str, ip: IpAddr, route: &str, status: u16, id: &str) {
        self.counters.security(event);
        let about = json!({"category": "security", "reason": reason, "client_ip": ip.to_string(), "route": route,
            "status": status, "request_id": id});
        log::warn(event, about);
    }
}

fn length_of(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH)?.to_str().ok()?.parse().ok()
}

fn id<const N: usize>(text: &str) -> Result<[u8; N], Response> {
    unhex(text).ok_or_else(|| refuse(Refusal::Malformed))
}

fn proof(headers: &HeaderMap, name: HeaderName) -> Result<Vec<u8>, Response> {
    let Some(value) = headers.get(name) else { return Err(refuse(Refusal::Unauthorized)) };
    value.to_str().ok().and_then(read_header).ok_or_else(|| refuse(Refusal::Malformed))
}

/// Reads a small body.
async fn read_body(app: &App, body: Body, most: usize) -> Result<Bytes, Response> {
    let _permit = app.bodies.try_acquire().map_err(|_| refuse(Refusal::TooMany))?;
    let read = tokio::time::timeout(IDLE_BODY, axum::body::to_bytes(body, most)).await;
    // Too long, too slow or broken off.
    read.ok().and_then(Result::ok).ok_or_else(|| refuse(Refusal::Malformed))
}

/// Reads a signed request, then has the relay check who made it and answer.
async fn signed<T>(
    app: &App,
    request: Request,
    most: usize,
    act: impl FnOnce(&mut Relay<SqliteStore, DiskParts>, &Session, &[u8]) -> Result<T, Refusal>,
) -> Result<(Session, T), Response> {
    let proof = proof(request.headers(), REQUEST)?;
    let (head, body) = request.into_parts();
    let body = read_body(app, body, most).await?;
    let path = head.uri.path_and_query().map_or("", |path| path.as_str());
    app.relay(|relay| {
        let session = relay.check(&proof, head.method.as_str(), path, &body, now())?;
        let result = act(relay, &session, &body)?;
        Ok((session, result))
    })
    .map_err(refuse)
}

fn by(session: Session, response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.extensions_mut().insert(By(session.device));
    response
}

#[derive(serde::Deserialize)]
struct Start {
    #[serde(default)]
    from: u64,
}

async fn register(State(app): Shared, request: Request) -> Answer {
    let proof = proof(request.headers(), REQUEST)?;
    let (head, body) = request.into_parts();
    let body = read_body(&app, body, MAX_LOG_BODY).await?;
    let path = head.uri.path_and_query().map_or("", |path| path.as_str());
    let session = app.relay(|relay| relay.register(&proof, path, &body, now())).map_err(refuse)?;
    Ok(by(session, StatusCode::CREATED))
}

async fn read_log(State(app): Shared, Path(identity): Path<String>, Query(Start { from }): Query<Start>, request: Request) -> Answer {
    let identity = EntryHash(id(&identity)?);
    let read = |relay: &mut Relay<_, _>, session: &Session, _: &[u8]| {
        if session.identity == identity { relay.log_from(session, from) } else { Err(Refusal::NotFound) }
    };
    let (session, log) = signed(&app, request, 0, read).await?;
    Ok(by(session, log))
}

/// Needs no signature, as the entries have their own.
async fn add_entries(State(app): Shared, Path(identity): Path<String>, body: Body) -> Answer {
    let identity = EntryHash(id(&identity)?);
    let body = read_body(&app, body, MAX_LOG_BODY).await?;
    app.relay(|relay| relay.add_entries(identity, &body)).map_err(refuse)?;
    app.tell();
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn recover(State(app): Shared, Path(hash): Path<String>, Query(Start { from }): Query<Start>) -> Answer {
    let hash = id(&hash)?;
    Ok(app.relay(|relay| relay.recover(hash, from)).map_err(refuse)?.into_response())
}

async fn publish_prekeys(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    let device = DeviceId(id(&device)?);
    let publish = |relay: &mut Relay<_, _>, session: &Session, body: &[u8]| {
        if session.device == device { relay.publish_prekeys(session, body) } else { Err(Refusal::Forbidden) }
    };
    let (session, ()) = signed(&app, request, MAX_BODY, publish).await?;
    app.tell();
    Ok(by(session, StatusCode::NO_CONTENT))
}

async fn fetch_prekeys(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    let device = DeviceId(id(&device)?);
    let (session, batches) = signed(&app, request, 0, |relay, session, _| relay.fetch_prekeys(session, device)).await?;
    // The other device can now make more.
    app.tell();
    Ok(by(session, encode_batches(&batches)))
}

#[derive(serde::Deserialize)]
struct Waiting {
    #[serde(default)]
    after: u64,
    #[serde(default)]
    wait: u64,
}

async fn inbox(State(app): Shared, Query(Waiting { after, wait }): Query<Waiting>, request: Request) -> Answer {
    // From before the first look, so that nothing is missed.
    let (mut news, mut stop) = (app.news.subscribe(), app.stopping.subscribe());
    let (session, first) = signed(&app, request, 0, |relay, session, _| relay.inbox(session, after, now())).await?;
    let end = tokio::time::sleep(Duration::from_secs(wait.min(LONGEST_WAIT)));
    tokio::pin!(end);
    let mut found = first.clone();
    while found.newest <= after && found == first {
        tokio::select! {
            () = &mut end => break,
            _ = stop.wait_for(|stop| *stop) => break,
            _ = news.changed() => {}
        }
        found = app.relay(|relay| relay.inbox(&session, after, now())).map_err(refuse)?;
    }
    Ok(by(session, encode_inbox(&found)))
}

/// Everything is decided from the headers before the body is saved.
async fn upload(State(app): Shared, Path((transfer, part)): Path<(String, u64)>, headers: HeaderMap, body: Body) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let header = proof(&headers, PART)?;
    let _permit = app.bodies.try_acquire().map_err(|_| refuse(Refusal::TooMany))?;
    let mut body = body.into_data_stream();
    let answer = match app.relay(|relay| relay.part_arrives(transfer, part, &header, now())) {
        // Strangers can't keep the relay busy.
        Err(refusal @ (Refusal::Malformed | Refusal::Unauthorized)) => return Err(refuse(refusal)),
        Err(refusal) => Err(refuse(refusal)),
        Ok(Arrival::Known) => Ok(StatusCode::OK.into_response()),
        Ok(Arrival::Read(ticket)) => match length_of(&headers) {
            Some(length) if length != ticket.part.bytes => Err(refuse(Refusal::Malformed)),
            _ => save(&app, &ticket, &mut body).await,
        },
    };
    // Closing the connection while a device still sends can keep the answer from it. It would then
    // send the same part again and again.
    let mut left = PART_BYTES.get();
    while let Ok(Some(Ok(bytes))) = tokio::time::timeout(IDLE_REST, body.next()).await {
        match left.checked_sub(bytes.len() as u64) {
            Some(less) => left = less,
            None => break,
        }
    }
    answer
}

async fn save(app: &App, ticket: &PartTicket, body: &mut BodyDataStream) -> Answer {
    let first = receive(app, ticket, body).await?;
    let saved = app.relay(|relay| relay.part_saved(ticket, first.as_deref(), now())).map_err(|refusal| {
        app.parts.delete(ticket);
        refuse(refusal)
    })?;
    app.counters.part();
    if saved == Saved::Partly {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    app.tell();
    Ok(StatusCode::CREATED.into_response())
}

/// Saves a part. Returns part 0 as well, as the relay looks into that one.
async fn receive(app: &App, ticket: &PartTicket, body: &mut BodyDataStream) -> Result<Option<Vec<u8>>, Response> {
    let refuse_part = |why: NotSaved| {
        refuse(match why {
            NotSaved::Different => Refusal::Malformed,
            NotSaved::Full => Refusal::Full,
            NotSaved::Broken => Refusal::Broken,
        })
    };
    let mut first = (ticket.part.number == 0 && ticket.part.bytes <= MAX_FIRST_PART_BYTES).then(Vec::new);
    let mut file = app.parts.write(ticket).await.map_err(refuse_part)?;
    // An interrupted upload isn't an attack, so it's not one of the refusals.
    let interrupted = || (StatusCode::BAD_REQUEST, "interrupted").into_response();
    while let Some(bytes) = tokio::time::timeout(IDLE_BODY, body.next()).await.map_err(|_| interrupted())? {
        let bytes = bytes.map_err(|_| interrupted())?;
        file.add(&bytes).await.map_err(refuse_part)?;
        app.counters.received(bytes.len());
        if let Some(first) = &mut first {
            first.extend_from_slice(&bytes);
        }
    }
    file.finish().await.map_err(refuse_part)?;
    Ok(first)
}

async fn offer(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, part) = signed(&app, request, 0, |relay, session, _| relay.offer(session, transfer, now())).await?;
    let bytes = tokio::fs::read(app.parts.path(transfer, &part)).await.map_err(|_| missing())?;
    app.counters.sent(bytes.len());
    Ok(by(session, bytes))
}

/// A part that's recorded isn't there. It may have ended a moment ago.
fn missing() -> Response {
    refuse(Refusal::Gone)
}

/// The encrypted file, or what's left of it from some byte on.
async fn payload(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let range = request.headers().get(header::RANGE).cloned();
    let (session, parts) = signed(&app, request, 0, |relay, session, _| relay.payload(session, transfer, now())).await?;
    let size: u64 = parts.iter().map(|part| part.bytes).sum();
    let start = match &range {
        None => 0,
        Some(range) => {
            let start = range.to_str().ok().and_then(|range| range.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok());
            start.ok_or_else(|| refuse(Refusal::Malformed))?
        }
    };
    if start >= size {
        return Err((StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response());
    }
    // The first part that's needed, and where in it to start.
    let mut before = 0;
    let mut needed = Vec::new();
    for part in parts {
        let end = before + part.bytes;
        if end > start {
            needed.push((part, start.saturating_sub(before)));
        }
        before = end;
    }
    let reading = Reading { app: app.clone(), session, transfer, needed: needed.into(), file: None };
    let body = Body::from_stream(stream::try_unfold(reading, |mut reading| async {
        Ok::<_, std::io::Error>(reading.next().await?.map(|bytes| (bytes, reading)))
    }));
    let about = |value: &dyn Display| value.to_string();
    let length = (header::CONTENT_LENGTH, about(&(size - start)));
    Ok(match range {
        None => by(session, ([length], body)),
        Some(_) => {
            let range = (header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", size - 1));
            by(session, (StatusCode::PARTIAL_CONTENT, [length, range], body))
        }
    })
}

/// A download that's going on.
struct Reading {
    app: Arc<App>,
    session: Session,
    transfer: TransferId,
    needed: std::collections::VecDeque<(Part, u64)>,
    file: Option<tokio::fs::File>,
}

impl Reading {
    async fn next(&mut self) -> std::io::Result<Option<Bytes>> {
        loop {
            if let Some(file) = &mut self.file {
                let mut bytes = Vec::with_capacity(READ_BYTES);
                if file.take(READ_BYTES as u64).read_to_end(&mut bytes).await? > 0 {
                    self.app.counters.sent(bytes.len());
                    return Ok(Some(bytes.into()));
                }
                self.file = None;
            }
            let Some((part, start)) = self.needed.pop_front() else { return Ok(None) };
            // The claim may have lapsed since the last part.
            let still = self.app.relay(|relay| relay.payload(&self.session, self.transfer, now()));
            still.map_err(|_| std::io::Error::other("no longer allowed"))?;
            let mut file = tokio::fs::File::open(self.app.parts.path(self.transfer, &part)).await?;
            file.seek(SeekFrom::Start(start)).await?;
            self.file = Some(file);
        }
    }
}

/// Answers with how many seconds the claim lasts, as clocks can differ.
async fn claim(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let start = now();
    let (session, until) = signed(&app, request, 0, |relay, session, _| relay.claim(session, transfer, start)).await?;
    Ok(by(session, until.saturating_sub(start).to_string()))
}

async fn release(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, ()) = signed(&app, request, 0, |relay, session, _| relay.release(session, transfer)).await?;
    Ok(by(session, StatusCode::NO_CONTENT))
}

async fn answer(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, outcome) = signed(&app, request, MAX_BODY, |relay, session, body| relay.answer(session, transfer, body, now())).await?;
    if let Some(outcome) = outcome {
        let result = match outcome {
            Outcome::Delivered => "delivered",
            Outcome::Declined => "declined",
            Outcome::Failed(_) => "failed",
        };
        app.counters.finished(result, 1);
    }
    Ok(by(session, StatusCode::NO_CONTENT))
}

async fn status(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, status) = signed(&app, request, 0, |relay, session, _| relay.status(session, transfer, now())).await?;
    Ok(by(session, encode_relay_status(&status)))
}

async fn cancel(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, is_new) = signed(&app, request, 0, |relay, session, _| relay.cancel(session, transfer, now())).await?;
    if is_new {
        app.counters.finished("cancelled", 1);
        app.tell();
    }
    Ok(by(session, StatusCode::NO_CONTENT))
}
