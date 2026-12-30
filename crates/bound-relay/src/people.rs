//! The part of the API that other people reach, each through the drop they were given.
use axum::{
    extract::{Path, Query, Request, State},
    http::StatusCode,
};
use bound_domain::DropId;
use bound_relay_core::{Refusal, Relay, Session, Side};
use bound_wire::{MAX_NOTE_BYTES, MAX_PEOPLE_BYTES, NoteSlot, encode_drop_status, encode_people_answer};

use crate::{
    http::{Answer, App, Changes, DROP, MAX_BODY, Shared, Waiting, by, id, ip_from, now, proof, read_body, read_little, refuse, signed},
    parts::DiskParts,
    store::SqliteStore,
};

/// Reads a request that's signed by one of the owner's devices or with a drop's key, then has the
/// relay check that and answer.
pub(crate) async fn signed_by_side<T>(
    app: &App,
    request: Request,
    most: usize,
    act: impl FnOnce(&mut Relay<SqliteStore, DiskParts>, &Side, &[u8]) -> Result<T, Refusal>,
) -> Result<(Side, T), axum::response::Response> {
    if !request.headers().contains_key(DROP) {
        let (session, result) = signed(app, request, most, |relay, session, body| act(relay, &session.into(), body)).await?;
        return Ok((Side::Owner(session), result));
    }
    let (proof, ip) = (proof(request.headers(), DROP)?, ip_from(&request));
    let (head, body) = request.into_parts();
    // The key of a deleted drop is known, so its requests needn't be read.
    if let Err(refusal) = app.relay(|relay| relay.may_visit(&proof)) {
        read_little(body).await;
        return Err(refuse(refusal));
    }
    let body = read_body(app, ip, body, most).await?;
    let path = head.uri.path_and_query().map_or("", |path| path.as_str());
    app.relay(|relay| {
        let side = Side::Visitor(relay.check_visitor(&proof, head.method.as_str(), path, &body, now())?);
        let result = act(relay, &side, &body)?;
        Ok((side, result))
    })
    .map_err(refuse)
}

pub(crate) async fn read_people(State(app): Shared, request: Request) -> Answer {
    let (session, list) = signed(&app, request, 0, |relay, session, _| relay.people(session)).await?;
    Ok(by(&session, encode_people_answer(list.as_deref())))
}

pub(crate) async fn replace_people(State(app): Shared, request: Request) -> Answer {
    // A little more, so that it's the relay's rules that say it's too large. The same goes for notes.
    let (session, ()) = signed(&app, request, MAX_PEOPLE_BYTES + 1024, Relay::replace_people).await?;
    app.tell();
    Ok(by(&session, StatusCode::NO_CONTENT))
}

pub(crate) async fn make_drop(State(app): Shared, Path(drop): Path<String>, request: Request) -> Answer {
    let drop = DropId(id(&drop)?);
    let make = |relay: &mut Relay<_, _>, session: &Session, body: &[u8]| relay.make_drop(session, drop, body);
    let (session, ()) = signed(&app, request, MAX_BODY, make).await?;
    Ok(by(&session, StatusCode::NO_CONTENT))
}

pub(crate) async fn delete_drop(State(app): Shared, Path(drop): Path<String>, request: Request) -> Answer {
    let drop = DropId(id(&drop)?);
    let (session, ended) = signed(&app, request, 0, |relay, session, _| relay.delete_drop(session, drop, now())).await?;
    app.counters.finished("cancelled", ended);
    app.tell();
    Ok(by(&session, StatusCode::NO_CONTENT))
}

pub(crate) async fn drop_status(
    State(app): Shared,
    Path(drop): Path<String>,
    Query(Waiting { after, wait, .. }): Query<Waiting>,
    request: Request,
) -> Answer {
    let drop = DropId(id(&drop)?);
    let changes = Changes::new(&app);
    let (side, mut found) = signed_by_side(&app, request, 0, |relay, side, _| relay.drop_status(side, drop, after)).await?;
    if found.newest <= after {
        found = changes.wait(wait, found, || app.relay(|relay| relay.drop_status(&side, drop, after))).await?;
    }
    Ok(by(side, encode_drop_status(&found)))
}

pub(crate) async fn read_note(State(app): Shared, Path((drop, slot)): Path<(String, String)>, request: Request) -> Answer {
    let (drop, slot) = (DropId(id(&drop)?), NoteSlot(id(&slot)?));
    let (side, note) = signed_by_side(&app, request, 0, |relay, side, _| relay.read_note(side, drop, slot)).await?;
    Ok(by(side, note))
}

pub(crate) async fn leave_note(State(app): Shared, Path((drop, slot)): Path<(String, String)>, request: Request) -> Answer {
    let (drop, slot) = (DropId(id(&drop)?), NoteSlot(id(&slot)?));
    let leave = |relay: &mut Relay<_, _>, side: &Side, body: &[u8]| relay.leave_note(side, drop, slot, body, now());
    let (side, ()) = signed_by_side(&app, request, MAX_NOTE_BYTES + 1024, leave).await?;
    app.tell();
    Ok(by(side, StatusCode::NO_CONTENT))
}
