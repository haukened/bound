//! The relay's API over HTTP.
use std::{
    collections::BTreeMap,
    fmt::Display,
    hash::{DefaultHasher, Hash as _, Hasher as _},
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
    body::{Body, BodyDataStream, Bytes, HttpBody as _},
    extract::{ConnectInfo, MatchedPath, Path, Query, Request, State},
    http::{HeaderMap, HeaderName, Method, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, delete, get, post, put},
};
use bound_domain::{DeviceId, DropId, Entry, EntryHash, IdentityLog, Outcome, PART_BYTES, Sender, TransferId};
use bound_relay_core::{
    Arrival, Part, PartTicket, ROOM_SECONDS, Refusal, Registration, Relay, Saved, Service, Session, Side, are_vouched_for, check_entries,
    merge_entries,
};
use bound_wire::{
    MAX_FIRST_PART_BYTES, MAX_LOG_BYTES, decode_caller, encode_batches, encode_inbox, encode_relay_status, encode_relay_use, read_header,
};
use futures_util::{StreamExt as _, stream};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt as _, AsyncSeekExt as _},
    sync::{Semaphore, SemaphorePermit, watch},
};

use crate::{
    bodies::{Arrived, Bodies, NotRead, SMALL_BODY, SMALL_LOG, Source},
    client_ip::{client_ip, looks_like_unlisted_proxy, shorten},
    config::Config,
    gate::{Checks, Crowd, Gate, Payer, client},
    hex, log,
    metrics::Counters,
    parts::{DiskParts, NotSaved},
    people::{delete_drop, drop_status, leave_note, make_drop, read_note, read_people, replace_people, signed_by_side},
    push::{Listening, Sending},
    store::SqliteStore,
    turns::Turns,
    unhex,
};

pub use crate::internal::internal;

/// Who makes a request, and the signature.
pub const REQUEST: HeaderName = HeaderName::from_static("bound-request");
/// What an uploaded part is, and the sender's signature.
pub const PART: HeaderName = HeaderName::from_static("bound-part");

/// Permission to download a part, signed ahead by the receiving device.
pub const FETCH: HeaderName = HeaderName::from_static("bound-fetch");

/// Who has a drop's key, and the signature. The device stays unknown.
pub const DROP: HeaderName = HeaderName::from_static("bound-drop");

/// How long a part may stand still. How long it may take, plus what it needs at this speed, in bytes
/// per second.
const IDLE_PART: Duration = Duration::from_secs(120);
const LONGEST_PART: Duration = Duration::from_secs(60);
const SLOWEST_PART: u64 = 16 * 1024;
// Otherwise an upload could be forgotten while its first part arrives.
const _: () = assert!(LONGEST_PART.as_secs() + PART_BYTES.get() / SLOWEST_PART < ROOM_SECONDS);
/// How long a body may stand still, and how long it may take, that the relay reads only so that the
/// device gets its answer.
const IDLE_REST: Duration = Duration::from_secs(10);
const LONGEST_REST: Duration = Duration::from_secs(600);
/// How long a request may still send that was refused at the door.
const LONGEST_REFUSED: Duration = Duration::from_secs(1);
/// How many bodies to read at once only to be polite, from all clients and from one.
const MAX_RESTS: usize = 16;
const MAX_RESTS_EACH: usize = 4;
/// How many logs to check at once. Each can keep a processor busy for a while.
const MAX_LOG_CHECKS: usize = 2;
/// How often to check and merge entries when somebody else changed the log meanwhile. It rarely changes even
/// once.
const MAX_TRIES: usize = 3;
/// How often a download checks that the device still has the transfer.
const CHECK_CLAIM: Duration = Duration::from_secs(30);
/// The longest that a request for the inbox waits.
const LONGEST_WAIT: u64 = 60;
/// The largest log, or part of one, in a request.
const MAX_LOG_BODY: usize = MAX_LOG_BYTES + 1024;
pub(crate) const MAX_BODY: usize = SMALL_BODY;
/// How much of a file is read at once.
const READ_BYTES: usize = 256 * 1024;

/// The running relay.
pub struct App {
    pub(crate) config: Config,
    relay: Mutex<Relay<SqliteStore, DiskParts>>,
    parts: DiskParts,
    /// Parts to receive at once. Only owners' devices and people they know ever take a place.
    uploads: Semaphore,
    uploads_each: Crowd<EntryHash>,
    /// The places that people can take, so that they leave some for the owners' devices.
    uploads_by_people: Semaphore,
    uploads_by_each: Crowd<DropId>,
    turns: Turns,
    bodies: Bodies,
    rests: Semaphore,
    rests_each: Crowd<String>,
    gate: Gate,
    /// Turns for checking logs, first come, first served. The relay goes on meanwhile.
    log_turns: Semaphore,
    checks: Checks,
    pub(crate) counters: Counters,
    /// Changes whenever a device could find something new.
    news: watch::Sender<u64>,
    /// A hash of the inbox that each device was told last. What changed since is news too.
    told: Mutex<BTreeMap<DeviceId, u64>>,
    /// Changes whenever an identity was deleted, so that what goes on for it stops.
    deletions: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
    /// For the tasks that send pushes.
    pub(crate) apple: Sending,
    pub(crate) google: Sending,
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
        if config.apple.is_some() {
            relay.turn_on_push(Service::Apple);
        }
        if config.google_key.is_some() {
            relay.turn_on_push(Service::Google);
        }
        let lost = relay.remove_leftovers().map_err(|_| "leftover files can't be deleted")?;
        if lost > 0 {
            log::warn("transfers_lost", json!({ "count": lost, "reason": "their files are missing" }));
        }
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| "there's no randomness")?;
        Ok(Arc::new(Self {
            uploads: Semaphore::new(config.max_concurrent),
            uploads_each: Crowd::default(),
            uploads_by_people: Semaphore::new(config.max_concurrent.div_ceil(2)),
            uploads_by_each: Crowd::default(),
            turns: Turns::default(),
            bodies: Bodies::default(),
            rests: Semaphore::new(MAX_RESTS),
            rests_each: Crowd::default(),
            config,
            relay: Mutex::new(relay),
            parts,
            gate: Gate::default(),
            log_turns: Semaphore::new(MAX_LOG_CHECKS),
            checks: Checks::default(),
            counters: Counters::default(),
            news: watch::Sender::new(0),
            told: Mutex::default(),
            deletions: watch::Sender::new(0),
            stopping: watch::Sender::new(false),
            apple: Sending::default(),
            google: Sending::default(),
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

    fn knows(&self, identity: EntryHash) -> bool {
        self.relay(|relay| relay.has_identity(identity)) != Err(Refusal::NotFound)
    }

    /// Returns once this identity was deleted.
    async fn deleted(&self, identity: EntryHash) {
        let mut deletions = self.deletions.subscribe();
        while self.knows(identity) {
            let _ = deletions.changed().await;
        }
    }

    fn pseudonym(&self, device: DeviceId) -> String {
        let hash: [u8; 32] = Sha256::new().chain_update(self.salt).chain_update(device.0).finalize().into();
        hex(&hash).chars().take(8).collect()
    }
}

pub(crate) type Shared = State<Arc<App>>;
/// Whatever goes wrong becomes a response right away.
pub(crate) type Answer = Result<Response, Response>;

/// What devices can reach.
pub fn public(app: Arc<App>) -> Router {
    Router::new()
        .route("/v2/identities", post(register))
        .route("/v2/identities/{id}", delete(delete_identity))
        .route("/v2/identities/{id}/log", get(read_log).post(add_entries))
        .route("/v2/recovery/{hash}", get(recover))
        .route("/v2/devices/{id}/prekeys", get(fetch_prekeys).put(publish_prekeys))
        .route("/v2/devices/{id}/push", put(save_apples_token).delete(remove_apples_token))
        .route("/v2/devices/{id}/push/google", put(save_googles_token).delete(remove_googles_token))
        .route("/v2/usage", get(usage))
        .route("/v2/inbox", get(inbox))
        .route("/v2/transfers/{id}/parts/{number}", put(upload).get(fetch))
        .route("/v2/transfers/{id}/offer", get(offer))
        .route("/v2/transfers/{id}/payload", get(payload))
        .route("/v2/transfers/{id}/claim", post(claim).delete(release))
        .route("/v2/transfers/{id}/receipt", post(answer))
        .route("/v2/transfers/{id}/status", get(status))
        .route("/v2/transfers/{id}", delete(cancel))
        .route("/v2/people", get(read_people).put(replace_people))
        .route("/v2/drops/{id}", get(drop_status).put(make_drop).delete(delete_drop))
        .route("/v2/drops/{id}/notes/{slot}", get(read_note).put(leave_note))
        // Addresses that keep failing get to the checks above only with a name that's known here.
        .route_layer(middleware::from_fn_with_state(app.clone(), hold_back))
        .route("/v1/{*rest}", any(old_app))
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(app.clone(), record))
        .with_state(app)
}

/// Apps before v0.5 can't do anything here. They take this for a refusal, and not for news about their
/// owner, a device or a file.
async fn old_app(request: Request) -> Response {
    read_little(request.into_body().into_data_stream()).await;
    (StatusCode::NOT_FOUND, "old_app").into_response()
}

/// Goes along with a response, for the log.
#[derive(Clone, Copy)]
struct Refused(Refusal);
#[derive(Clone, Copy)]
struct By(DeviceId);
/// The body stopped coming.
#[derive(Clone, Copy)]
struct Stalled;
/// Goes along with a request: whom it comes from.
#[derive(Clone, Copy)]
struct From(IpAddr);
/// The address has to wait, unless the signature is good.
#[derive(Clone, Copy)]
struct Held;

pub(crate) fn refuse(refusal: Refusal) -> Response {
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

/// Not a refusal, as nobody did anything wrong.
fn interrupted() -> Response {
    (StatusCode::BAD_REQUEST, "interrupted").into_response()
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
        Refusal::NotFound if route.starts_with("/v2/recovery/") => Some(("recovery_lookup_failed", "unknown")),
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
async fn record(State(app): Shared, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let (ip, route) = (ip_of(&app, &request), route_of(&request));
    let method = Some(request.method().as_str()).filter(|method| method.len() <= 7).unwrap_or("OTHER").to_owned();
    let bytes = length_of(request.headers()).unwrap_or(0);
    let mut id = [0; 4];
    let _ = getrandom::fill(&mut id);
    let id = hex(&id);

    request.extensions_mut().insert(From(ip));
    let response = next.run(request).await;
    let status = response.status().as_u16();
    app.counters.request(&route, status, started.elapsed());
    if let Some(Refused(refusal)) = response.extensions().get()
        && let Some((event, reason)) = security_event(*refusal, &route)
    {
        app.security(event, reason, ip, &route, status, &id);
        // A removed device or one with a wrong clock is probably the owner's, at the owner's address. So is
        // whoever repeats a good request, which some systems do by themselves when a connection breaks.
        if event != "device_removed" && !matches!(reason, "wrong_time" | "replayed") {
            app.gate.failed(ip);
        }
    }
    if response.extensions().get::<Stalled>().is_some() {
        app.gate.stalled(ip);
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

/// Who asked, as `record` found out.
pub(crate) fn ip_from(request: &Request) -> IpAddr {
    request.extensions().get().map_or(IpAddr::from([0, 0, 0, 0]), |From(ip)| *ip)
}

async fn hold_back(State(app): Shared, mut request: Request, next: Next) -> Response {
    let (ip, route) = (ip_from(&request), route_of(&request));
    // Anyone may use these. The others need a signature, whatever the headers say.
    let brings_log = route == "/v2/identities/{id}/log" && request.method() == Method::POST;
    let is_open = route == "/v2/recovery/{hash}" || brings_log;
    if app.gate.is_closed(ip) || is_open && !app.gate.may_ask(ip) {
        // Others can share the address, such as everybody on the same Wi-Fi.
        if !app.names_somebody(request.headers(), brings_log) {
            app.security("rate_limited", "too many requests", ip, &route, 429, "");
            read_little(request.into_body().into_data_stream()).await;
            return refuse(Refusal::TooMany);
        }
        request.extensions_mut().insert(Held);
    }
    if app.is_stopping() {
        read_little(request.into_body().into_data_stream()).await;
        return stopping();
    }
    next.run(request).await
}

impl App {
    /// Whether a request says that it's from somebody who's known here. If that isn't true, the signature
    /// is wrong, and nothing else happens. A device that brings a log can be so new that only its identity is
    /// known.
    fn names_somebody(&self, headers: &HeaderMap, brings_log: bool) -> bool {
        let read = |name| proof(headers, name).ok();
        let identity = read(REQUEST).filter(|_| brings_log).and_then(|proof| decode_caller(&proof).ok()).map(|(caller, _)| caller.identity);
        self.relay(|relay| {
            if identity.is_some_and(|identity| relay.has_identity(identity).is_ok()) {
                return true;
            }
            read(REQUEST).is_some_and(|proof| matches!(relay.may_call(&proof, now()), Ok(Some(_))))
                || read(DROP).is_some_and(|proof| matches!(relay.may_visit(&proof, now()), Ok(Some(_))))
                || [PART, FETCH].into_iter().filter_map(read).any(|proof| relay.may_move_parts(&proof) == Ok(true))
        })
    }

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

pub(crate) fn id<const N: usize>(text: &str) -> Result<[u8; N], Response> {
    unhex(text).ok_or_else(|| refuse(Refusal::Malformed))
}

pub(crate) fn proof(headers: &HeaderMap, name: HeaderName) -> Result<Vec<u8>, Response> {
    let Some(value) = headers.get(name) else { return Err(refuse(Refusal::Unauthorized)) };
    value.to_str().ok().and_then(read_header).ok_or_else(|| refuse(Refusal::Malformed))
}

/// Reads the body of a request that isn't a part. `find` says whom it seems to be from, or refuses it
/// right away.
pub(crate) async fn read_body<'a>(
    app: &'a App,
    ip: IpAddr,
    body: Body,
    most: usize,
    find: impl FnOnce(&Relay<SqliteStore, DiskParts>) -> Result<Source, Refusal>,
) -> Result<Arrived<'a>, Response> {
    // Most requests have none, and they must work even if others keep the relay busy.
    if body.is_end_stream() {
        return Ok(Arrived::default());
    }
    if most == 0 {
        return Err(refuse(Refusal::Malformed));
    }
    let source = match app.relay(|relay| find(relay)) {
        Ok(source) => source,
        Err(refusal) => {
            read_little(body.into_data_stream()).await;
            return Err(refuse(refusal));
        }
    };
    let mut body = body.into_data_stream();
    match app.bodies.read(source, ip, &mut body, most).await {
        Ok(bytes) => Ok(bytes),
        Err(NotRead::TooLong) => Err(refuse(Refusal::Malformed)),
        Err(NotRead::Busy) => {
            read_little(body).await;
            Err(refuse(Refusal::TooMany))
        }
        // The device can try again, as its network may be bad.
        Err(NotRead::Stalled) => {
            let mut response = refuse(Refusal::TooMany);
            response.extensions_mut().insert(Stalled);
            Err(response)
        }
    }
}

/// Reads a signed request, then has the relay check who made it and answer.
pub(crate) async fn signed<T>(
    app: &App,
    request: Request,
    most: usize,
    act: impl FnOnce(&mut Relay<SqliteStore, DiskParts>, &Session, &[u8]) -> Result<T, Refusal>,
) -> Result<(Session, T), Response> {
    let (proof, ip) = (proof(request.headers(), REQUEST)?, ip_from(&request));
    let (head, body) = request.into_parts();
    let find = |relay: &Relay<_, _>| Ok(relay.may_call(&proof, now())?.map_or(Source::Anyone, Source::Owner));
    let body = read_body(app, ip, body, most, find).await?;
    let path = head.uri.path_and_query().map_or("", |path| path.as_str());
    app.relay(|relay| {
        let session = relay.check(&proof, head.method.as_str(), path, &body, now())?;
        let result = act(relay, &session, &body)?;
        Ok((session, result))
    })
    .map_err(refuse)
}

pub(crate) fn by(who: impl Into<Side>, response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    // Nothing about the other side of a drop goes into the log.
    if let Side::Owner(session) = who.into() {
        response.extensions_mut().insert(By(session.device));
    }
    response
}

#[derive(serde::Deserialize)]
struct Start {
    #[serde(default)]
    from: u64,
}

async fn register(State(app): Shared, request: Request) -> Answer {
    let (proof, ip) = (proof(request.headers(), REQUEST)?, ip_from(&request));
    let (head, body) = request.into_parts();
    let find = |relay: &Relay<_, _>| match relay.may_call(&proof, now()) {
        Ok(Some(identity)) => Ok(Source::Owner(identity)),
        // It's probably new.
        Ok(None) | Err(Refusal::Unauthorized) => Ok(Source::Anyone),
        Err(refusal) => Err(refusal),
    };
    let body = read_body(&app, ip, body, MAX_LOG_BODY, find).await?;
    let path = head.uri.path_and_query().map_or("", |path| path.as_str());
    let hash = tokio::task::block_in_place(|| Sha256::digest(&*body).into());
    let session = match app.relay(|relay| relay.start_registration(&proof, path, &body, hash, now())).map_err(refuse)? {
        Registration::Known(session) => session,
        Registration::New(new) => {
            if !app.checks.pay(&[Payer::Invited(new.invite())], Checks::cost(body.len())) {
                return Err(refuse(app.too_many_logs(ip, "/v2/identities")));
            }
            let _turn = app.log_turn().await?;
            let log = tokio::task::block_in_place(|| new.check()).map_err(refuse)?;
            app.relay(|relay| relay.finish_registration(&new, &log, path, now())).map_err(refuse)?
        }
    };
    Ok(by(&session, StatusCode::CREATED))
}

impl App {
    /// Waits for a turn to check a log. The relay answers others meanwhile. Keep it until the log is saved or
    /// gone, as long ones take a lot of memory.
    async fn log_turn(&self) -> Result<SemaphorePermit<'_>, Response> {
        self.log_turns.acquire().await.map_err(|_| stopping())
    }

    fn too_many_logs(&self, ip: IpAddr, route: &str) -> Refusal {
        self.security("rate_limited", "too many useless logs", ip, route, 429, "");
        Refusal::TooMany
    }

    /// Whether log entries are worth reading: if either the address or the device that seems to have signed
    /// the request can still pay for checking them.
    fn may_bring_log(&self, identity: EntryHash, head: &Parts, ip: IpAddr) -> bool {
        let device = || proof(&head.headers, REQUEST).ok().and_then(|proof| decode_caller(&proof).ok());
        !is_held(head) && self.checks.may_pay(&anyone(identity, ip))
            || device().is_some_and(|(caller, _)| self.checks.may_pay(&[Payer::Device(caller.identity, caller.device)]))
    }

    /// Whom a request with log entries counts for. That's its address, and the identity for all addresses,
    /// unless one of them has to wait. Then it's the device that signed the request, whatever others did. It's
    /// nobody if [the entries are welcome from anyone](are_vouched_for) and few.
    fn payers_of_log(&self, ours: &IdentityLog, head: &Parts, body: &[u8], ip: IpAddr) -> Result<Vec<Payer>, Response> {
        let anyone = anyone(ours.id(), ip);
        if !is_held(head) && self.checks.may_pay(&anyone) {
            return Ok(anyone.into());
        }
        let path = head.uri.path_and_query().map_or("", |path| path.as_str());
        let hash = tokio::task::block_in_place(|| Sha256::digest(body).into());
        let proof = proof(&head.headers, REQUEST);
        let is_signed = proof.is_ok();
        let session = proof.and_then(|proof| self.relay(|relay| relay.check_hashed(&proof, "POST", path, hash, now())).map_err(refuse));
        match session {
            Ok(session) => Ok(vec![Payer::Device(session.identity, session.device)]),
            Err(_) if body.len() <= SMALL_LOG && are_vouched_for(ours, body) => Ok(Vec::new()),
            Err(response) if is_held(head) => Err(response),
            // A device that's only in the log that it brings hears that it should try again.
            Err(response) => {
                if is_signed && matches!(response.extensions().get(), Some(Refused(Refusal::Unauthorized))) {
                    self.gate.failed(ip);
                }
                Err(refuse(self.too_many_logs(ip, "/v2/identities/{id}/log")))
            }
        }
    }
}

fn anyone(identity: EntryHash, ip: IpAddr) -> [Payer; 2] {
    [Payer::Client(client(ip)), Payer::Identity(identity)]
}

fn is_held(head: &Parts) -> bool {
    head.extensions.get::<Held>().is_some()
}

/// The response names no device, so that the log says as little as it can about one that's gone.
async fn delete_identity(State(app): Shared, Path(identity): Path<String>, request: Request) -> Answer {
    let identity = EntryHash(id(&identity)?);
    let (proof, ip) = (proof(request.headers(), REQUEST)?, ip_from(&request));
    read_body(&app, ip, request.into_body(), 0, |_| Ok(Source::Anyone)).await?;
    let gone = app.relay(|relay| relay.delete_identity(identity, &proof, now())).map_err(refuse)?;
    app.told.lock().unwrap_or_else(PoisonError::into_inner).retain(|device, _| !gone.devices.contains(device));
    app.counters.finished("cancelled", gone.open);
    app.deletions.send_modify(|count| *count += 1);
    app.tell();
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn read_log(State(app): Shared, Path(identity): Path<String>, Query(Start { from }): Query<Start>, request: Request) -> Answer {
    let identity = EntryHash(id(&identity)?);
    let read = |relay: &mut Relay<_, _>, session: &Session, _: &[u8]| {
        if session.identity == identity { relay.log_from(session, from) } else { Err(Refusal::NotFound) }
    };
    let (session, log) = signed(&app, request, 0, read).await?;
    Ok(by(&session, log))
}

/// Needs no signature, as the entries have their own. Only an address that has to wait needs one. The same
/// goes for one that brought too much that was wrong or known.
async fn add_entries(State(app): Shared, Path(identity): Path<String>, request: Request) -> Answer {
    let identity = EntryHash(id(&identity)?);
    let ip = ip_from(&request);
    let (head, body) = request.into_parts();
    let find = |relay: &Relay<_, _>| {
        relay.has_identity(identity)?;
        if app.may_bring_log(identity, &head, ip) { Ok(Source::Log(identity)) } else { Err(app.too_many_logs(ip, "/v2/identities/{id}/log")) }
    };
    let body = read_body(&app, ip, body, MAX_LOG_BODY, find).await?;
    let ours = app.relay(|relay| relay.known_log(identity)).map_err(refuse)?;
    let payers = app.payers_of_log(&ours, &head, &body, ip)?;
    // What branches off can take as long as the log that's here.
    let cost = Checks::cost(body.len() + ours.entries().iter().map(Entry::size).sum::<usize>());
    drop(ours);
    if !app.checks.pay(&payers, cost) {
        return Err(refuse(app.too_many_logs(ip, "/v2/identities/{id}/log")));
    }
    let done = || StatusCode::NO_CONTENT.into_response();
    let _turn = app.log_turn().await?;
    for _ in 0..MAX_TRIES {
        let ours = app.relay(|relay| relay.known_log(identity)).map_err(refuse)?;
        let theirs = match tokio::task::block_in_place(|| check_entries(&ours, &body)) {
            Ok(Some(theirs)) => theirs,
            // Seeing that takes little time.
            found @ (Ok(None) | Err(Refusal::Conflict)) => {
                app.checks.give_back(&payers, cost.saturating_sub(Checks::cost_of_known(body.len())));
                return found.map(|_| done()).map_err(refuse);
            }
            Err(refusal) => return Err(refuse(refusal)),
        };
        let Some(merged) = tokio::task::block_in_place(|| merge_entries(&ours, &theirs)).map_err(refuse)? else { return Ok(done()) };
        if app.relay(|relay| relay.replace_log(&ours, &merged)).map_err(refuse)? {
            app.checks.give_back(&payers, cost);
            app.tell();
            return Ok(done());
        }
    }
    Err(refuse(Refusal::Conflict))
}

async fn recover(State(app): Shared, Path(hash): Path<String>, Query(Start { from }): Query<Start>, request: Request) -> Answer {
    let (hash, proof) = (id(&hash)?, proof(request.headers(), REQUEST)?);
    Ok(app.relay(|relay| relay.recover(hash, from, &proof, now())).map_err(refuse)?.into_response())
}

async fn publish_prekeys(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    let device = DeviceId(id(&device)?);
    let publish = |relay: &mut Relay<_, _>, session: &Session, body: &[u8]| {
        if session.device == device { relay.publish_prekeys(session, body) } else { Err(Refusal::Forbidden) }
    };
    let (session, ()) = signed(&app, request, MAX_BODY, publish).await?;
    app.tell();
    Ok(by(&session, StatusCode::NO_CONTENT))
}

async fn save_apples_token(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    save_push_token(&app, Service::Apple, &device, request).await
}

async fn remove_apples_token(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    remove_push_token(&app, Service::Apple, &device, request).await
}

async fn save_googles_token(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    save_push_token(&app, Service::Google, &device, request).await
}

async fn remove_googles_token(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    remove_push_token(&app, Service::Google, &device, request).await
}

/// Without a key for the service, both say that there's no such thing, and the app takes that for an answer.
async fn save_push_token(app: &App, service: Service, device: &str, request: Request) -> Answer {
    let device = DeviceId(id(device)?);
    let save = |relay: &mut Relay<_, _>, session: &Session, body: &[u8]| relay.save_push_token(session, device, service, body, now());
    let (session, ()) = signed(app, request, MAX_BODY, save).await?;
    Ok(by(&session, StatusCode::NO_CONTENT))
}

async fn remove_push_token(app: &App, service: Service, device: &str, request: Request) -> Answer {
    let device = DeviceId(id(device)?);
    let (session, ()) = signed(app, request, 0, |relay, session, _| relay.remove_push_token(session, device, service)).await?;
    Ok(by(&session, StatusCode::NO_CONTENT))
}

async fn fetch_prekeys(State(app): Shared, Path(device): Path<String>, request: Request) -> Answer {
    let device = DeviceId(id(&device)?);
    let (session, batches) = signed(&app, request, 0, |relay, session, _| relay.fetch_prekeys(session, device)).await?;
    // The other device can now make more.
    app.tell();
    Ok(by(&session, encode_batches(&batches)))
}

async fn usage(State(app): Shared, request: Request) -> Answer {
    let (session, about) = signed(&app, request, 0, |relay, session, _| relay.usage(session)).await?;
    Ok(by(&session, encode_relay_use(&about)))
}

#[derive(serde::Deserialize)]
pub(crate) struct Waiting {
    #[serde(default)]
    pub(crate) after: u64,
    #[serde(default)]
    pub(crate) wait: u64,
}

/// Hears of changes. Make one before the first look, so that nothing is missed.
pub(crate) struct Changes {
    news: watch::Receiver<u64>,
    stop: watch::Receiver<bool>,
}

fn hash(answer: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    answer.hash(&mut hasher);
    hasher.finish()
}

impl Changes {
    pub(crate) fn new(app: &App) -> Self {
        Self { news: app.news.subscribe(), stop: app.stopping.subscribe() }
    }

    /// Looks again at every change, until there's something else than at first, or the time is up.
    pub(crate) async fn wait<T: PartialEq>(mut self, seconds: u64, first: T, look: impl Fn() -> Result<T, Refusal>) -> Result<T, Response> {
        let end = tokio::time::sleep(Duration::from_secs(seconds.min(LONGEST_WAIT)));
        tokio::pin!(end);
        loop {
            let is_over = tokio::select! {
                () = &mut end => true,
                _ = self.stop.wait_for(|stop| *stop) => true,
                _ = self.news.changed() => false,
            };
            let found = look().map_err(refuse)?;
            if is_over || found != first {
                return Ok(found);
            }
        }
    }
}

async fn inbox(State(app): Shared, Query(Waiting { after, wait }): Query<Waiting>, request: Request) -> Answer {
    let changes = Changes::new(&app);
    let (session, mut found) = signed(&app, request, 0, |relay, session, _| relay.inbox(session, after, now())).await?;
    let encode = |(inbox, people, any): &(_, _, _)| encode_inbox(inbox, people, any);
    // Something may have ended since the last answer, which doesn't make `newest` go up.
    let told = app.told.lock().unwrap_or_else(PoisonError::into_inner).get(&session.device).copied();
    if found.0.newest <= after && told.is_none_or(|told| told == hash(&encode(&found))) {
        let _listening = Listening::new(&app, session);
        found = changes.wait(wait, found, || app.relay(|relay| relay.inbox(&session, after, now()))).await?;
    }
    let answer = encode(&found);
    app.told.lock().unwrap_or_else(PoisonError::into_inner).insert(session.device, hash(&answer));
    Ok(by(&session, answer))
}

/// Everything is decided from the headers before the body is saved.
async fn upload(State(app): Shared, Path((transfer, number)): Path<(String, u64)>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (header, ip) = (proof(request.headers(), PART)?, ip_from(&request));
    let length = length_of(request.headers());
    let mut body = request.into_body().into_data_stream();
    let arrives = || app.relay(|relay| relay.part_arrives(transfer, number, &header, now()));
    let answer = match arrives() {
        // Strangers can't keep the relay busy.
        Err(refusal @ (Refusal::Malformed | Refusal::Unauthorized)) => return Err(refuse(refusal)),
        Err(refusal) => Err(refuse(refusal)),
        Ok(Arrival::Known) => Ok(StatusCode::OK.into_response()),
        Ok(Arrival::Read(ticket)) if length.is_some_and(|length| length != ticket.part.bytes) => Err(refuse(Refusal::Malformed)),
        Ok(Arrival::Read(ticket)) => take(&app, &ticket, arrives, &mut body).await,
    };
    read_rest(&app, ip, &mut body).await;
    answer
}

/// The same as [`read_rest`] for a request that was refused at the door. It's too short to need a
/// place, so it also works when the relay is busy.
pub(crate) async fn read_little(mut body: BodyDataStream) {
    let mut left = MAX_LOG_BODY;
    let read = async {
        while let Some(Ok(bytes)) = body.next().await {
            let Some(less) = left.checked_sub(bytes.len()) else { break };
            left = less;
        }
    };
    let _ = tokio::time::timeout(LONGEST_REFUSED, read).await;
}

/// Closing the connection while a device still sends can keep the answer from it. It would then
/// send the same part again and again.
async fn read_rest(app: &App, ip: IpAddr, body: &mut BodyDataStream) {
    let (Some(_place), Ok(_permit)) = (app.rests_each.enter(client(ip), MAX_RESTS_EACH), app.rests.try_acquire()) else { return };
    let mut left = PART_BYTES.get();
    let read = async {
        while let Ok(Some(Ok(bytes))) = tokio::time::timeout(IDLE_REST, body.next()).await {
            match left.checked_sub(bytes.len() as u64) {
                Some(less) => left = less,
                None => break,
            }
        }
    };
    let _ = tokio::time::timeout(LONGEST_REST, read).await;
}

/// Receives a part, alone.
async fn take(app: &App, ticket: &PartTicket, arrives: impl Fn() -> Result<Arrival, Refusal>, body: &mut BodyDataStream) -> Answer {
    let too_many = || refuse(Refusal::TooMany);
    // The other half is for other identities, if there are any, and for people.
    let most = app.config.max_concurrent.div_ceil(2);
    let (_own, _person, _people);
    match ticket.sender {
        Sender::Device(_) | Sender::ForAny(_) => _own = app.uploads_each.enter(ticket.identity, most).ok_or_else(too_many)?,
        Sender::Drop(drop) => {
            _person = app.uploads_by_each.enter(drop, most.div_ceil(2)).ok_or_else(too_many)?;
            _people = app.uploads_by_people.try_acquire().map_err(|_| too_many())?;
        }
    }
    let _permit = app.uploads.try_acquire().map_err(|_| too_many())?;
    let turn = app.turns.take((ticket.transfer, ticket.part.number)).await.ok_or_else(interrupted)?;
    // The one before may have saved it after all.
    match arrives().map_err(refuse)? {
        Arrival::Known => return Ok(StatusCode::OK.into_response()),
        Arrival::Read(_) => {}
    }
    tokio::select! {
        biased;
        () = turn.lost() => Err(interrupted()),
        answer = save(app, ticket, body) => answer,
    }
}

async fn save(app: &App, ticket: &PartTicket, body: &mut BodyDataStream) -> Answer {
    let first = receive(app, ticket, body).await.map_err(|refused| {
        // The disk can't keep a part whose folder was deleted with the identity.
        if app.knows(ticket.identity) {
            return refused;
        }
        app.parts.delete(ticket);
        refuse(Refusal::Unauthorized)
    })?;
    let saved = app.relay(|relay| relay.part_saved(ticket, first.as_deref(), now())).map_err(|refusal| {
        // It may be recorded all the same. If not, the next try or the end of the transfer clears it.
        if refusal != Refusal::Broken {
            app.parts.delete(ticket);
        }
        refuse(refusal)
    })?;
    app.counters.part();
    if saved == Saved::Partly {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    app.apple.news.notify_one();
    app.google.news.notify_one();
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
    let end = tokio::time::Instant::now() + LONGEST_PART + Duration::from_secs(ticket.part.bytes / SLOWEST_PART);
    let deleted = app.deleted(ticket.identity);
    tokio::pin!(deleted);
    loop {
        let next = tokio::select! {
            () = &mut deleted => return Err(refuse(Refusal::Unauthorized)),
            next = tokio::time::timeout_at(end.min(tokio::time::Instant::now() + IDLE_PART), body.next()) => next,
        };
        let Some(bytes) = next.map_err(|_| interrupted())? else { break };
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
    let read = |relay: &mut Relay<_, _>, session: &Session, _: &[u8]| relay.offer(session, transfer, now());
    let (session, part) = signed(&app, request, 0, read).await?;
    let bytes = tokio::fs::read(app.parts.path(transfer, &part)).await.map_err(|_| missing())?;
    app.counters.sent(bytes.len());
    Ok(by(&session, bytes))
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
    let body = send(&app, session, transfer, needed);
    let about = |value: &dyn Display| value.to_string();
    let length = (header::CONTENT_LENGTH, about(&(size - start)));
    Ok(match range {
        None => by(&session, ([length], body)),
        Some(_) => {
            let range = (header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", size - 1));
            by(&session, (StatusCode::PARTIAL_CONTENT, [length, range], body))
        }
    })
}

/// One part, for a device whose system downloads by itself.
async fn fetch(State(app): Shared, Path((transfer, number)): Path<(String, u64)>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let header = proof(request.headers(), FETCH)?;
    let (session, part) = app.relay(|relay| relay.fetch(transfer, number, &header, now())).map_err(refuse)?;
    let length = [(header::CONTENT_LENGTH, part.bytes.to_string())];
    Ok(by(&session, (length, send(&app, session, transfer, vec![(part, 0)]))))
}

/// These parts as a body, each from some byte on.
fn send(app: &Arc<App>, session: Session, transfer: TransferId, needed: Vec<(Part, u64)>) -> Body {
    let deletions = app.deletions.subscribe();
    let reading = Reading { app: app.clone(), session, transfer, needed: needed.into(), file: None, checked: Instant::now(), deletions };
    Body::from_stream(stream::try_unfold(reading, |mut reading| async {
        Ok::<_, std::io::Error>(reading.next().await?.map(|bytes| (bytes, reading)))
    }))
}

/// A download that's going on.
struct Reading {
    app: Arc<App>,
    session: Session,
    transfer: TransferId,
    needed: std::collections::VecDeque<(Part, u64)>,
    file: Option<tokio::fs::File>,
    /// When the relay last said that the device may go on.
    checked: Instant,
    deletions: watch::Receiver<u64>,
}

impl Reading {
    async fn next(&mut self) -> std::io::Result<Option<Bytes>> {
        loop {
            if self.file.is_none() || self.checked.elapsed() > CHECK_CLAIM || self.deletions.has_changed().unwrap_or(false) {
                self.deletions.mark_unchanged();
                // The claim may have lapsed, or the device or everything was removed.
                let still = self.app.relay(|relay| relay.payload(&self.session, self.transfer, now()));
                still.map_err(|_| std::io::Error::other("no longer allowed"))?;
                self.checked = Instant::now();
            }
            if let Some(file) = &mut self.file {
                let mut bytes = Vec::with_capacity(READ_BYTES);
                if file.take(READ_BYTES as u64).read_to_end(&mut bytes).await? > 0 {
                    self.app.counters.sent(bytes.len());
                    return Ok(Some(bytes.into()));
                }
                self.file = None;
            }
            let Some((part, start)) = self.needed.pop_front() else { return Ok(None) };
            let mut file = tokio::fs::File::open(self.app.parts.path(self.transfer, &part)).await?;
            file.seek(SeekFrom::Start(start)).await?;
            self.file = Some(file);
        }
    }
}

#[derive(serde::Deserialize)]
struct Claiming {
    r#for: Option<String>,
}

/// Answers with how many seconds the claim lasts, as clocks can differ.
async fn claim(State(app): Shared, Path(transfer): Path<String>, Query(claiming): Query<Claiming>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let in_background = match claiming.r#for.as_deref() {
        None => false,
        Some("background") => true,
        Some(_) => return Err(refuse(Refusal::Malformed)),
    };
    let start = now();
    let claim = |relay: &mut Relay<_, _>, session: &Session, _: &[u8]| relay.claim(session, transfer, in_background, start);
    let (session, until) = signed(&app, request, 0, claim).await?;
    // The owner's other devices say who's getting it.
    app.tell();
    Ok(by(&session, until.saturating_sub(start).to_string()))
}

async fn release(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (session, ()) = signed(&app, request, 0, |relay, session, _| relay.release(session, transfer)).await?;
    app.tell();
    Ok(by(&session, StatusCode::NO_CONTENT))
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
    // One answer can also replace another.
    app.tell();
    Ok(by(&session, StatusCode::NO_CONTENT))
}

async fn status(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (side, status) = signed_by_side(&app, request, 0, |relay, side, _| relay.status(side, transfer, now())).await?;
    Ok(by(side, encode_relay_status(&status)))
}

async fn cancel(State(app): Shared, Path(transfer): Path<String>, request: Request) -> Answer {
    let transfer = TransferId(id(&transfer)?);
    let (side, is_new) = signed_by_side(&app, request, 0, |relay, side, _| relay.cancel(side, transfer, now())).await?;
    if is_new {
        app.counters.finished("cancelled", 1);
        app.tell();
    }
    Ok(by(side, StatusCode::NO_CONTENT))
}

#[cfg(test)]
#[allow(dead_code, clippy::unwrap_used, clippy::indexing_slicing)]
#[path = "../../bound-relay-core/tests/common/mod.rs"]
mod common;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use bound_domain::Policy;
    use bound_relay_core::{RelayStore as _, hash_invite};
    use bound_wire::{encode_log, encode_registration};

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_log_keeps_its_turn_until_it_is_saved() {
        let log = common::two_devices();
        let folder = std::env::temp_dir().join(format!("bound-relay-turn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let settings = |name: &str| match name {
            "BOUND_PUBLIC_URL" => Some(common::ADDRESS.into()),
            "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
            _ => None,
        };
        let path = folder.join("relay.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        store.add_invite(hash_invite(&[1; 16]), now() + 60).unwrap();
        let app = App::new(Config::load(settings).unwrap(), store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
        let body = encode_registration(&[1; 16], &encode_log(log.entries()));
        let proof = common::long_proof(log.id(), 1, now(), [1; 16], ("POST", "/v2/identities", &body));
        app.relay(|relay| relay.register(&proof, "/v2/identities", &body, now())).unwrap();

        // While something else writes to the file, the relay can't save the log.
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let longer = common::enroll(&log, 3, Policy::UNRESTRICTED);
        let request = Request::new(Body::from(common::entries(&longer, 2)));
        let adding = tokio::spawn(add_entries(State(app.clone()), Path(hex(&log.id().0)), request));
        let mut saving = 0;
        for _ in 0..200 {
            let has_turn = app.log_turns.available_permits() == MAX_LOG_CHECKS - 1;
            // Nothing else keeps the relay for so long.
            saving = if has_turn && app.relay.try_lock().is_err() { saving + 1 } else { 0 };
            if saving == 20 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(saving, 20);
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(adding.await.unwrap().unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(app.log_turns.available_permits(), MAX_LOG_CHECKS);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
