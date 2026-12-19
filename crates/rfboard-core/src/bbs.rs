//! The BBS side of one call.
//!
//! In plain terms: when a station connects, the BBS checks who it is, works out what
//! it may see, sends everything that changed since its last call, then takes in
//! whatever the user wrote offline. It hangs up when the user says goodbye or the
//! session time runs out. Only one caller at a time: Data2G turns a second caller
//! away as busy.

use crate::proto::{Change, LoginStatus, Msg, Record, Templates, PROTO};
use crate::schema::{self, CUSTOM_BASE, T_CALLER, T_FILE, T_MAIL, T_POST, T_TEMPLATE};
use crate::store::BbsStore;
use crate::totp;
use serde_json::{json, Map};
use std::collections::HashSet;

/// Largest number of changes per Changes message, so a cut-off session keeps what
/// arrived (each message moves the station's change number forward).
const CHANGES_PER_MSG: usize = 16;

pub struct BbsSession {
    pub caller: String,
    pub started: i64,
    pub status: Option<LoginStatus>,
    /// Who the caller may see as: Some(call) once logged in.
    pub viewer: Option<String>,
    pub limit_s: i64,
    /// The station holds everything through this change (gated items through
    /// `gated_through`).
    sent_through: u64,
    gated_through: u64,
    /// Changes the station already has because it made them this session.
    own: HashSet<u64>,
    pub ended: bool,
    pub log_id: i64,
}

fn notice(t: &str) -> Msg {
    Msg::Notice { text: t.into() }
}

impl BbsSession {
    pub fn new(store: &BbsStore, caller: &str, now: i64) -> Self {
        let limit_s = store.settings().map(|s| s.session_min.clamp(1, 240) as i64 * 60).unwrap_or(1800);
        let log_id = store.session_start(caller, now).unwrap_or(0);
        Self { caller: caller.to_string(), started: now, status: None, viewer: None, limit_s, sent_through: 0, gated_through: 0, own: HashSet::new(), ended: false, log_id }
    }

    pub fn seconds_left(&self, now: i64) -> i64 {
        (self.started + self.limit_s - now).max(0)
    }

    fn login(&mut self, store: &BbsStore, code: Option<u32>, now: i64) -> crate::store::R<(LoginStatus, u64)> {
        let s = store.settings()?;
        let wait = s.wait_min as i64 * 60;
        let user = store.user(&self.caller)?;
        if user.as_ref().is_some_and(|u| u.status == "revoked") {
            return Ok((LoginStatus::Refused, 0));
        }
        if let Some(end) = store.last_end(&self.caller)? {
            if now < end + wait {
                return Ok((LoginStatus::TooSoon, (end + wait - now) as u64));
            }
        }
        let Some(u) = user else { return Ok((LoginStatus::Guest, 0)) };
        if u.status == "pending" {
            return Ok((LoginStatus::Pending, 0));
        }
        let Some(code) = code else { return Ok((LoginStatus::Guest, 0)) };
        if u.locked_until > now {
            return Ok((LoginStatus::Locked, (u.locked_until - now) as u64));
        }
        let secret = u.secret.clone().unwrap_or_default();
        match totp::verify(&secret, code, now, u.last_step) {
            Some(step) => {
                store.login_ok(&self.caller, step, now)?;
                Ok((LoginStatus::Ok, 0))
            }
            None => {
                let locked = store.login_bad(&self.caller, now)?;
                Ok((if locked { LoginStatus::Locked } else { LoginStatus::BadCode }, 0))
            }
        }
    }

    /// Sends everything after `sent_through` that this caller may see and doesn't
    /// already have, then where the BBS stands.
    fn catch_up(&mut self, store: &BbsStore, out: &mut Vec<Msg>) -> crate::store::R<()> {
        let head = store.head()?;
        if head <= self.sent_through && head <= self.gated_through {
            return Ok(());
        }
        let (reset, list) = match store.changes_since2(self.sent_through, self.gated_through, self.viewer.as_deref())? {
            Some(l) => (false, l),
            None => (true, store.changes_since(0, self.viewer.as_deref())?.unwrap_or_default()),
        };
        let list: Vec<(u64, Change)> = list.into_iter().filter(|(c, _)| !self.own.contains(c)).collect();
        let mut first = true;
        for chunk in list.chunks(CHANGES_PER_MSG) {
            let through = chunk.last().map(|(c, _)| *c).unwrap_or(head);
            out.push(Msg::Changes { through, reset: reset && first, items: chunk.iter().map(|(_, c)| c.clone()).collect() });
            first = false;
        }
        if reset && list.is_empty() {
            out.push(Msg::Changes { through: head, reset: true, items: vec![] });
        }
        out.push(Msg::SyncDone { head });
        self.sent_through = head;
        self.gated_through = head;
        Ok(())
    }

    /// Called when the BBS's own content changed during the call (the sysop posted),
    /// so the caller gets it now rather than next time.
    pub fn push_new(&mut self, store: &BbsStore) -> Vec<Msg> {
        let mut out = vec![];
        if self.status.is_some() && !self.ended {
            let _ = self.catch_up(store, &mut out);
        }
        out
    }

    pub fn on_msg(&mut self, store: &BbsStore, m: Msg, now: i64) -> Vec<Msg> {
        let mut out = vec![];
        if self.ended {
            return out;
        }
        if let Err(err) = self.handle(store, m, now, &mut out) {
            out.push(notice(&format!("BBS error: {err}")));
        }
        out
    }

    fn handle(&mut self, store: &BbsStore, m: Msg, now: i64, out: &mut Vec<Msg>) -> crate::store::R<()> {
        let logged_in = self.status == Some(LoginStatus::Ok);
        match m {
            Msg::Login { proto, code, since, gated_since } => {
                if self.status.is_some() {
                    return Ok(());
                }
                let (status, wait) = self.login(store, code, now)?;
                self.status = Some(status);
                if status == LoginStatus::Ok {
                    self.viewer = Some(self.caller.clone());
                }
                out.push(Msg::LoginResult { status, session_s: self.seconds_left(now) as u64, wait_s: wait, bbs_time: now });
                if proto > PROTO {
                    out.push(notice("Your RFBOARD is newer than this BBS; some things may not work."));
                }
                if status.ends_session() {
                    self.ended = true;
                    return Ok(());
                }
                // A copy made on a guest call has no gated items, so those are caught
                // up from the station's last logged-in sync.
                self.sent_through = since;
                self.gated_through = if status == LoginStatus::Ok { gated_since.min(since) } else { since };
                if status == LoginStatus::Ok {
                    let mut f = Map::new();
                    f.insert("call".into(), json!(self.caller));
                    store.insert(&Record { id: 0, tpl: T_CALLER, owner: self.caller.clone(), created: now, to: None, fields: f, def: None })?;
                }
                self.catch_up(store, out)?;
            }
            Msg::Signup { email } => match store.user(&self.caller)? {
                None => {
                    store.signup(&self.caller, &email, now)?;
                    out.push(notice("Sign-up received. The sysop will email your authenticator QR code once approved."));
                }
                Some(u) if u.status == "pending" => out.push(notice("Your sign-up is already waiting for the sysop.")),
                Some(_) => out.push(notice("This callsign already has an account.")),
            },
            Msg::Submit { local, mut rec } => {
                if !logged_in {
                    out.push(Msg::Rejected { local, why: "Log in with your authenticator code to post.".into() });
                    return Ok(());
                }
                match self.check_submit(store, &mut rec, now) {
                    Ok(()) => {
                        let (id, chg) = store.insert(&rec)?;
                        self.own.insert(chg);
                        out.push(Msg::Accepted { local, id, chg });
                        self.catch_up(store, out)?;
                    }
                    Err(why) => out.push(Msg::Rejected { local, why }),
                }
            }
            Msg::Upload { local, name, about, private, data } => {
                if !logged_in {
                    out.push(Msg::Rejected { local, why: "Log in to upload.".into() });
                    return Ok(());
                }
                let max = store.settings()?.max_upload as usize;
                if data.len() > max {
                    out.push(Msg::Rejected { local, why: format!("Files are limited to {max} bytes on this BBS.") });
                    return Ok(());
                }
                let mut f = Map::new();
                f.insert("name".into(), json!(name));
                if !about.trim().is_empty() {
                    f.insert("about".into(), json!(about));
                }
                f.insert("size".into(), json!(data.len()));
                let to = private.then(|| self.caller.clone());
                let (id, chg) = store.insert(&Record { id: 0, tpl: T_FILE, owner: self.caller.clone(), created: now, to, fields: f, def: None })?;
                store.put_file(id, &data)?;
                self.own.insert(chg);
                out.push(Msg::Accepted { local, id, chg });
                self.catch_up(store, out)?;
            }
            Msg::Delete { id } => {
                let ok = logged_in
                    && store.get(id)?.is_some_and(|r| {
                        r.owner == self.caller || (r.tpl == T_MAIL && r.to.as_deref() == Some(self.caller.as_str()))
                    });
                if ok {
                    store.delete(id)?;
                    self.catch_up(store, out)?;
                } else {
                    out.push(notice("You can delete only your own items."));
                }
            }
            Msg::Fetch { id } => match store.file(id)? {
                Some(data) if store.may_see(id, self.viewer.as_deref())? => out.push(Msg::FileData { id, data }),
                _ => out.push(notice("That file isn't available.")),
            },
            Msg::Bye => self.ended = true,
            other => out.push(notice(&format!("Unexpected {} from a user station.", other.name()))),
        }
        Ok(())
    }

    /// What a user may post, and what the BBS fills in itself.
    fn check_submit(&self, store: &BbsStore, rec: &mut Record, now: i64) -> Result<(), String> {
        let t = store.template(rec.tpl).ok_or("This BBS doesn't have that tile.")?;
        if !t.users_post || rec.tpl == T_TEMPLATE {
            return Err(format!("Only the sysop posts to {}.", t.name));
        }
        rec.owner = self.caller.clone();
        rec.created = now;
        rec.def = None;
        rec.to = None;
        if rec.tpl == T_MAIL {
            let to = rec.fields.get("to").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if store.user(&to).ok().flatten().is_none_or(|u| u.status != "approved") && to != store.call {
                return Err(format!("{to} has no account on this BBS."));
            }
            rec.to = Some(to);
        }
        if rec.tpl == T_POST {
            let b = rec.fields.get("board").and_then(|v| v.as_u64()).unwrap_or(0);
            if !store.get(b).ok().flatten().is_some_and(|r| r.tpl == schema::T_BOARD) {
                return Err("That board is gone.".into());
            }
        }
        if rec.tpl >= CUSTOM_BASE && t.to_sysop {
            rec.to = Some(store.call.clone());
        }
        schema::check(&t, &rec.fields)
    }

    /// Time is up: the BBS says so and hangs up.
    pub fn tick(&mut self, now: i64) -> Vec<Msg> {
        if !self.ended && self.seconds_left(now) == 0 {
            self.ended = true;
            return vec![Msg::Goodbye { why: "Session time is up. 73!".into() }];
        }
        vec![]
    }

    /// The call is over (either way): start this callsign's wait.
    pub fn finish(&mut self, store: &BbsStore, now: i64) {
        self.ended = true;
        let counted = !matches!(self.status, None | Some(LoginStatus::TooSoon) | Some(LoginStatus::Refused));
        if counted {
            let _ = store.set_last_end(&self.caller, now);
        }
        let _ = store.expire(now);
    }
}
