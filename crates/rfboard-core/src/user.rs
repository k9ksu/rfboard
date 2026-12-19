//! The user station's side of one call.
//!
//! In plain terms: the station logs in with your callsign and the 6-digit code from
//! your authenticator app, says how far its copy of the BBS goes, and soaks up the
//! changes. Then it sends what you wrote while offline, oldest first. Anything still
//! unsent when the call ends waits for the next one.

use crate::proto::{LoginStatus, Msg, Record, PROTO};
use crate::schema::{Template, T_FILE};
use crate::store::{OutItem, UserStore, R};
use serde::Serialize;
use serde_json::{json, Map, Value};

/// Something the screen should hear about.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    LoggedIn { status: LoginStatus, session_s: u64, wait_s: u64, clock_off_s: i64 },
    Synced { head: u64, got: usize },
    NewTiles { tiles: Vec<Template> },
    Sent { local: u64, what: String },
    Failed { local: u64, why: String },
    Notice { text: String },
    FileReady { id: u64, name: String },
    Ended { why: String },
}

pub struct UserSession {
    pub call: String,
    pub status: Option<LoginStatus>,
    pub events: Vec<Event>,
    /// Records this call has received, for the "new since your last call" marks.
    pub got: usize,
    pub ended: bool,
}

impl UserSession {
    pub fn new(call: &str) -> Self {
        Self { call: call.to_string(), status: None, events: vec![], got: 0, ended: false }
    }

    /// What the station sends as soon as the link is up.
    pub fn start(&mut self, store: &UserStore, code: Option<u32>, signup_email: Option<&str>) -> R<Vec<Msg>> {
        let since = store.since()?;
        let gated: u64 = store.meta("gated_since")?.and_then(|v| v.parse().ok()).unwrap_or(0);
        // A sign-up goes first, so the login that follows already answers "pending".
        let mut out = vec![];
        if let Some(e) = signup_email {
            out.push(Msg::Signup { email: e.to_string() });
        }
        out.push(Msg::Login { proto: PROTO, code, since, gated_since: gated.min(since) });
        Ok(out)
    }

    fn logged_in(&self) -> bool {
        self.status == Some(LoginStatus::Ok)
    }

    /// Turns waiting outbox items into messages and marks them sent.
    pub fn flush(&mut self, store: &UserStore) -> R<Vec<Msg>> {
        let mut out = vec![];
        if self.ended || self.status.is_none() {
            return Ok(out);
        }
        for o in store.outbox()?.into_iter().filter(|o| o.state == "waiting") {
            let needs_login = o.kind != "fetch";
            if needs_login && !self.logged_in() {
                continue;
            }
            match self.to_msg(store, &o) {
                Ok(Some(m)) => {
                    store.out_state(o.local, "sent", "")?;
                    out.push(m);
                }
                Ok(None) => {}
                Err(why) => {
                    store.out_state(o.local, "failed", &why)?;
                    self.events.push(Event::Failed { local: o.local, why });
                }
            }
        }
        Ok(out)
    }

    fn to_msg(&self, store: &UserStore, o: &OutItem) -> R<Option<Msg>> {
        let b = &o.body;
        Ok(Some(match o.kind.as_str() {
            "submit" => {
                let tpl = b["tpl"].as_u64().ok_or("no tile type")? as u32;
                store.templates()?.into_iter().find(|t| t.id == tpl).ok_or("this BBS no longer has that tile")?;
                let fields: Map<String, Value> = b["fields"].as_object().cloned().unwrap_or_default();
                Msg::Submit {
                    local: o.local,
                    rec: Record { id: 0, tpl, owner: self.call.clone(), created: crate::store::now(), to: None, fields, def: None },
                }
            }
            "delete" => {
                let id = b["id"].as_u64().ok_or("no item")?;
                store.out_remove(o.local)?;
                return Ok(Some(Msg::Delete { id }));
            }
            "fetch" => {
                let id = b["id"].as_u64().ok_or("no file")?;
                Msg::Fetch { id }
            }
            "upload" => {
                let data: Vec<u8> = b["data"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as u8).collect()).unwrap_or_default();
                Msg::Upload {
                    local: o.local,
                    name: b["name"].as_str().unwrap_or("file").to_string(),
                    about: b["about"].as_str().unwrap_or("").to_string(),
                    private: b["private"].as_bool().unwrap_or(false),
                    data,
                }
            }
            other => return Err(format!("unknown outbox item {other}")),
        }))
    }

    pub fn on_msg(&mut self, store: &UserStore, m: Msg, now: i64) -> R<Vec<Msg>> {
        let mut out = vec![];
        match m {
            Msg::LoginResult { status, session_s, wait_s, bbs_time } => {
                self.status = Some(status);
                self.events.push(Event::LoggedIn { status, session_s, wait_s, clock_off_s: bbs_time - now });
                if status.ends_session() {
                    self.ended = true;
                    self.events.push(Event::Ended { why: if status == LoginStatus::TooSoon { "Too soon after your last call".into() } else { "Refused by the BBS".into() } });
                } else {
                    out.extend(self.flush(store)?);
                }
            }
            Msg::Changes { through, reset, items } => {
                self.got += items.iter().filter(|c| matches!(c, crate::proto::Change::Put(_))).count();
                let new_tiles = store.apply(reset, &items, now)?;
                if !new_tiles.is_empty() {
                    self.events.push(Event::NewTiles { tiles: new_tiles });
                }
                self.advance(store, through)?;
            }
            Msg::SyncDone { head } => {
                self.advance(store, head)?;
                self.events.push(Event::Synced { head, got: self.got });
            }
            Msg::Accepted { local, id, chg: _ } => {
                if let Some(o) = store.out_get(local)? {
                    if o.kind == "submit" {
                        let fields: Map<String, Value> = o.body["fields"].as_object().cloned().unwrap_or_default();
                        let tpl = o.body["tpl"].as_u64().unwrap_or(0) as u32;
                        let to = if tpl == crate::schema::T_MAIL { fields.get("to").and_then(|v| v.as_str()).map(String::from) } else { None };
                        store.put_own(&Record { id, tpl, owner: self.call.clone(), created: now, to, fields, def: None }, now)?;
                    } else if o.kind == "upload" {
                        let data: Vec<u8> = o.body["data"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as u8).collect()).unwrap_or_default();
                        let mut f = Map::new();
                        f.insert("name".into(), o.body["name"].clone());
                        if o.body["about"].as_str().is_some_and(|s| !s.is_empty()) {
                            f.insert("about".into(), o.body["about"].clone());
                        }
                        f.insert("size".into(), json!(data.len()));
                        let to = o.body["private"].as_bool().unwrap_or(false).then(|| self.call.clone());
                        store.put_own(&Record { id, tpl: T_FILE, owner: self.call.clone(), created: now, to, fields: f, def: None }, now)?;
                        store.put_file(id, &data)?;
                    }
                    store.out_remove(local)?;
                    self.events.push(Event::Sent { local, what: o.kind });
                }
            }
            Msg::Rejected { local, why } => {
                store.out_state(local, "failed", &why)?;
                self.events.push(Event::Failed { local, why });
            }
            Msg::FileData { id, data } => {
                store.put_file(id, &data)?;
                for o in store.outbox()?.into_iter().filter(|o| o.kind == "fetch" && o.body["id"].as_u64() == Some(id)) {
                    store.out_remove(o.local)?;
                }
                let name = store.get(id)?.and_then(|r| r.fields.get("name").and_then(|v| v.as_str()).map(String::from)).unwrap_or_default();
                self.events.push(Event::FileReady { id, name });
            }
            Msg::Notice { text } => self.events.push(Event::Notice { text }),
            Msg::Goodbye { why } => {
                self.ended = true;
                self.events.push(Event::Ended { why });
            }
            other => self.events.push(Event::Notice { text: format!("Unexpected {} from the BBS.", other.name()) }),
        }
        Ok(out)
    }

    fn advance(&self, store: &UserStore, through: u64) -> R<()> {
        if through > store.since()? {
            store.set_since(through)?;
        }
        if self.logged_in() {
            store.set_meta("gated_since", &through.max(store.meta("gated_since")?.and_then(|v| v.parse().ok()).unwrap_or(0)).to_string())?;
        }
        Ok(())
    }

    /// The call is over: anything sent but not confirmed goes back in the outbox.
    pub fn finish(&mut self, store: &UserStore) {
        self.ended = true;
        let _ = store.out_requeue_sent();
    }
}
