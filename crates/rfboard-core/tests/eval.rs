//! Whole calls through the simulated link: sign-up, approval, login, sync, posting.

use rfboard_core::eval::Eval;
use rfboard_core::proto::LoginStatus;
use rfboard_core::schema::{T_BULLETIN, T_MAIL, T_POST, CUSTOM_BASE, T_TEMPLATE};
use rfboard_core::sim;
use rfboard_core::store::{now, BbsStore, UserStore};
use rfboard_core::totp;
use rfboard_core::user::Event;
use serde_json::json;

fn world() -> Eval {
    let b = BbsStore::memory(sim::BBS_CALL).unwrap();
    sim::seed(&b).unwrap();
    let mut s = b.settings().unwrap();
    s.wait_min = 0;
    b.save_settings(&s).unwrap();
    let mut e = Eval::new(b, UserStore::memory().unwrap(), "K9KSU");
    e.speed = 1000.0;
    e
}

fn run(e: &mut Eval) -> Vec<Event> {
    let mut ev = vec![];
    for _ in 0..20_000 {
        e.step(0.05).unwrap();
        ev.extend(e.take_events());
        if !e.connected() {
            break;
        }
    }
    ev
}

/// Connects, lets the sync finish, says bye.
fn call(e: &mut Eval, code: Option<u32>, email: Option<&str>) -> Vec<Event> {
    e.connect(code, email).unwrap();
    let mut ev = vec![];
    for _ in 0..20_000 {
        e.step(0.05).unwrap();
        ev.extend(e.take_events());
        if ev.iter().any(|x| matches!(x, Event::Synced { .. } | Event::Ended { .. })) && e.status().is_some_and(|s| s.queued_down == 0 && s.queued_up == 0) {
            break;
        }
    }
    e.disconnect().unwrap();
    ev.extend(run(e));
    ev
}

fn status(ev: &[Event]) -> Option<LoginStatus> {
    ev.iter().find_map(|x| match x {
        Event::LoggedIn { status, .. } => Some(*status),
        _ => None,
    })
}

#[test]
fn signup_approve_login_and_post() {
    let mut e = world();
    // A call with a sign-up: answered "pending", public content only.
    let ev = call(&mut e, None, Some("k9ksu@example.com"));
    assert_eq!(status(&ev), Some(LoginStatus::Pending));
    assert!(ev.iter().any(|x| matches!(x, Event::Notice { text } if text.contains("Sign-up received"))));
    assert_eq!(e.user.list(T_BULLETIN).unwrap().len(), 3);
    assert!(e.user.list(T_MAIL).unwrap().is_empty());
    // The custom tile arrived and was announced.
    assert!(ev.iter().any(|x| matches!(x, Event::NewTiles { tiles } if tiles[0].name == "Weekly check-in")));
    let first_since = e.user.since().unwrap();
    assert!(first_since > 0);

    // Pending until the sysop approves.
    let ev = call(&mut e, None, None);
    assert_eq!(status(&ev), Some(LoginStatus::Pending));

    let secret = e.bbs.approve("K9KSU").unwrap();
    sim::welcome_mail(&e.bbs, "K9KSU").unwrap();

    // Wrong code: public only.
    let good = totp::code_at(&secret, totp::step_of(now()));
    let ev = call(&mut e, Some((good + 1) % 1_000_000), None);
    assert_eq!(status(&ev), Some(LoginStatus::BadCode));
    assert!(e.user.list(T_MAIL).unwrap().is_empty());

    // Right code: the welcome mail (gated) arrives even though `since` moved on.
    let ev = call(&mut e, Some(good), None);
    assert_eq!(status(&ev), Some(LoginStatus::Ok));
    let mail = e.user.list(T_MAIL).unwrap();
    assert_eq!(mail.len(), 1, "{mail:?}");
    assert_eq!(mail[0].0.fields["subject"], "Welcome to Practice Board");

    // The same code can't be used twice.
    let ev = call(&mut e, Some(good), None);
    assert_eq!(status(&ev), Some(LoginStatus::BadCode));

    // Offline writing, sent on the next call.
    let board = e.user.list(rfboard_core::schema::T_BOARD).unwrap()[0].0.id;
    e.user.queue("submit", &json!({"tpl": T_POST, "fields": {"board": board, "subject": "Hello", "body": "First post from the loopback test."}})).unwrap();
    e.user.queue("submit", &json!({"tpl": T_MAIL, "fields": {"to": "SIM2CD", "subject": "Hi", "body": "Testing mail."}})).unwrap();
    e.user.queue("submit", &json!({"tpl": T_MAIL, "fields": {"to": "N0BODY", "subject": "Hi", "body": "No account."}})).unwrap();
    let tile = e.user.list(T_TEMPLATE).unwrap()[0].0.id as u32 + CUSTOM_BASE;
    e.user.queue("submit", &json!({"tpl": tile, "fields": {"f0": "Battery", "f1": true}})).unwrap();
    let posts_before = e.bbs.list(T_POST).unwrap().len();
    let code = totp::code_at(&secret, totp::step_of(now()) + 1);
    let ev = call(&mut e, Some(code), None);
    assert_eq!(status(&ev), Some(LoginStatus::Ok));
    assert_eq!(e.bbs.list(T_POST).unwrap().len(), posts_before + 1);
    assert!(ev.iter().any(|x| matches!(x, Event::Failed { why, .. } if why.contains("N0BODY"))));
    let out = e.user.outbox().unwrap();
    assert_eq!(out.len(), 1, "only the bad mail stays: {out:?}");
    // The check-in went to the sysop only.
    let checkins = e.bbs.list(tile).unwrap();
    assert_eq!(checkins[0].to.as_deref(), Some(sim::BBS_CALL));
    // Own post stored locally without being sent back.
    assert!(e.user.list(T_POST).unwrap().iter().any(|(r, _)| r.fields["subject"] == "Hello"));
}

#[test]
fn wait_between_sessions_and_deletions() {
    let mut e = world();
    let mut s = e.bbs.settings().unwrap();
    s.wait_min = 10;
    e.bbs.save_settings(&s).unwrap();
    call(&mut e, None, None);
    let ev = call(&mut e, None, None);
    assert_eq!(status(&ev), Some(LoginStatus::TooSoon));
    e.bbs.clear_wait("K9KSU").unwrap();
    // A deleted bulletin disappears on the next call.
    let b = e.bbs.list(T_BULLETIN).unwrap()[0].id;
    e.bbs.delete(b).unwrap();
    call(&mut e, None, None);
    assert!(e.user.list(T_BULLETIN).unwrap().iter().all(|(r, _)| r.id != b));
    assert_eq!(e.user.since().unwrap(), e.bbs.head().unwrap());
}

#[test]
fn second_sync_is_small() {
    let mut e = world();
    call(&mut e, None, None);
    let first = e.bbs.sessions(1).unwrap()[0].bytes_out;
    call(&mut e, None, None);
    let second = e.bbs.sessions(1).unwrap()[0].bytes_out;
    assert!(first > 600, "{first}");
    // Only the new last-caller entry... guests don't add one, so next to nothing.
    assert!(second < 40, "{second}");
}
