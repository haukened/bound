//! The owner deletes the identity.
use super::*;

const UNKNOWN: RelayStep = RelayStep::Ended { problem: RelayProblem::Unknown };

/// How to delete it at every relay, with this device.
fn deletions(app: &App) -> Vec<Arc<RelayDeletion>> {
    app.identity().deletions(Arc::new(TestSigner(app.first_key)))
}
fn only(app: &App) -> Arc<RelayDeletion> {
    let [one] = deletions(app).try_into().ok().unwrap();
    one
}
fn failed(why: NotDeleted) -> DeletionStep {
    DeletionStep::Failed { why }
}
/// The last request, which asks for the deletion. The relay hasn't got it yet.
fn request(relay: &TestRelay, deletion: &RelayDeletion, key: u8) -> RelayRequest {
    let mut step = deletion.start();
    loop {
        step = match step {
            DeletionStep::Ask { request } if request.method == "DELETE" => return request,
            DeletionStep::Ask { request } => {
                let (status, body) = relay.ask(&request);
                deletion.answered(Some(status), &body)
            }
            DeletionStep::Confirm { to_sign } => deletion.confirmed(TestSigner(key).sign(to_sign).unwrap()).unwrap(),
            _ => panic!(),
        };
    }
}
fn is_empty(relay: &TestRelay) -> bool {
    ["identity", "transfer", "prekeys", "push_token", "push", "drop_box", "note", "people"].iter().all(|table| relay.count(table) == 0)
        && relay.parts() == 0
}

#[test]
fn an_owner_deletes_the_identity() {
    let relay = TestRelay::new("delete");
    let (phone, mac, words) = using(&relay, "relay-delete");
    relay.visit(&phone);
    relay.visit(&mac);
    assert!(!is_empty(&relay));
    let deletion = only(&phone);
    assert_eq!(deletion.name(), "relay.example");
    assert!(relay.delete(&deletion, 3) == DeletionStep::Gone);
    assert!(is_empty(&relay));

    // The other device hears of it, and doesn't come back by itself, however often it tries.
    let before = mac.identity().version();
    for _ in 0..3 {
        relay.take_asked();
        assert!(relay.visit(&mac) == [UNKNOWN]);
        assert_eq!(relay.take_asked().iter().map(|(_, status)| *status).collect::<Vec<_>>(), [401, 404], "two requests, and no more");
    }
    assert!(is_empty(&relay));
    assert_eq!(mac.identity().version(), before, "nothing changes on that device");
    assert_eq!(find(&relay, &words).err(), Some(RecoveryError::NotFound));

    // It can delete it there too, or the owner may have asked twice.
    for app in [&phone, &mac] {
        assert!(relay.delete(&only(app), app.first_key + 2) == DeletionStep::Gone);
    }
}

#[test]
fn a_deletion_works_once_and_can_be_tried_again() {
    let relay = TestRelay::new("delete-twice");
    let (phone, _, _) = using(&relay, "relay-delete-twice");
    let deletion = only(&phone);
    // No answer at all.
    assert!(matches!(deletion.start(), DeletionStep::Ask { .. }));
    assert!(deletion.answered(None, b"") == failed(NotDeleted::Offline));
    // The relay did it, but the answer was lost.
    let sent = request(&relay, &deletion, 3);
    assert_eq!(relay.ask(&sent).0, 204);
    assert!(deletion.answered(None, b"") == failed(NotDeleted::Offline));
    assert!(relay.delete(&deletion, 3) == DeletionStep::Gone);

    // Somebody kept the request, and the owner came back.
    let (status, _) = relay.ask(&relay.invite(2).registration(&phone.identity(), Arc::new(TestSigner(1))).unwrap());
    assert_eq!(status, 201);
    assert_eq!(relay.ask(&sent), (401, b"replayed".into()));
    assert_eq!(relay.count("identity"), 1);
    assert!(relay.delete(&deletion, 3) == DeletionStep::Gone);

    assert_eq!(deletion.confirmed(vec![0; 3309]).err(), Some(BoundError::Finished));
    assert_eq!(deletion.confirmed(vec![0; 5]).err(), Some(BoundError::Invalid));
}

#[test]
fn only_the_owner_can_delete_it() {
    let relay = TestRelay::new("delete-who");
    let (phone, mac, _) = using(&relay, "relay-delete-who");
    // The key that an unlocked device signs with by itself, and one of another device.
    for key in [1, 6] {
        assert!(relay.delete(&only(&phone), key) == failed(NotDeleted::NotAllowed));
    }
    let id = mac.identity().devices()[0].id.clone();
    let rules = DeviceRules { sends: true, receives: false, uses_relay: true };
    change(&phone, phone.identity().set_rules(id.clone(), rules, 300).unwrap());
    relay.visit(&phone);
    relay.visit(&mac);
    assert!(relay.delete(&only(&mac), 6) == failed(NotDeleted::NotAllowed), "it has limits");
    let removal = phone.identity().remove_device(id, 301).unwrap();
    let secrets = [phone.secrets.clone(), vec![removal.new_secret().unwrap().bytes]].concat();
    change(&phone, removal);
    let phone = App { secrets, ..phone };
    relay.visit(&phone);
    assert!(relay.delete(&only(&mac), 6) == failed(NotDeleted::NotAllowed), "it was removed");
    assert_eq!(relay.count("identity"), 1);
}

#[test]
fn problems_of_a_deletion_are_told_apart() {
    let mut relay = TestRelay::new("delete-problems");
    let (phone, ..) = using(&relay, "relay-delete-problems");
    let deletion = only(&phone);
    let after_log = |status, body: &[u8]| {
        deletion.start();
        deletion.answered(status, body)
    };
    // Something else than the relay answers at its address.
    for (status, body) in [(404, b"<html>".as_slice()), (502, b""), (302, b""), (429, b"too_many"), (400, b"malformed")] {
        assert!(after_log(Some(status), body) == failed(NotDeleted::Offline), "{status}");
    }
    assert!(after_log(Some(404), b"not_found") == DeletionStep::Gone);
    let after = |status, body: &[u8]| {
        request(&relay, &deletion, 3);
        deletion.answered(Some(status), body)
    };
    assert!(after(401, b"wrong_time") == failed(NotDeleted::WrongTime));
    assert!(after(401, b"removed") == failed(NotDeleted::NotAllowed));
    assert!(after(403, b"forbidden") == failed(NotDeleted::NotAllowed));
    assert!(after(500, b"broken") == failed(NotDeleted::Offline));
    assert!(after(403, b"<html>") == failed(NotDeleted::Offline));

    relay.is_old = true;
    assert!(relay.delete(&deletion, 3) == failed(NotDeleted::TooOld));
    assert_eq!(relay.count("identity"), 1);
}

#[test]
fn every_relay_of_the_past_is_asked() {
    let (first, second) = (TestRelay::named("delete-first", "first"), TestRelay::named("delete-second", "second"));
    let (phone, _, _) = using(&TestRelay::new("delete-zero"), "relay-delete-past");
    for (relay, now) in [(&first, 300), (&second, 400), (&first, 500)] {
        let code = relay.invite(now as u8);
        relay.ask(&code.registration(&phone.identity(), Arc::new(TestSigner(1))).unwrap());
        change(&phone, code.use_relay(&phone.identity(), now).unwrap());
    }
    let all = deletions(&phone);
    // The times are from long ago, so the app wouldn't connect to them any more.
    assert_eq!(phone.identity().relays_left(now()).len(), 0);
    assert_eq!(all.iter().map(|one| one.name()).collect::<Vec<_>>(), ["first.example", "second.example", "relay.example"]);
    assert!(first.delete(&all[0], 3) == DeletionStep::Gone && second.delete(&all[1], 3) == DeletionStep::Gone);
    assert!(is_empty(&first) && is_empty(&second));

    change(&phone, phone.identity().stop_using_relay(600).unwrap());
    assert_eq!(deletions(&phone).len(), 3, "also with no relay now");
}

/// The relay heard nothing of this device until now.
#[test]
fn a_new_device_can_delete_it() {
    let relay = TestRelay::new("delete-new");
    let (mut phone, _, _) = using(&relay, "relay-delete-new");
    relay.visit(&phone);
    let mut tablet = App::new(10, store("relay-delete-new-tablet").0, vec![]);
    pair(&mut phone, &mut tablet, "Tablet");
    assert!(relay.delete(&only(&tablet), 12) == DeletionStep::Gone);
    assert!(is_empty(&relay));
}
