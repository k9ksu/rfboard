//! Loopback mode: the BBS and a user station on one computer, joined by the simulated
//! ARQ link, so the sysop and user screens can be tried side by side with no radio.

use crate::bbs::BbsSession;
use crate::link::{Channel, Cond, Phase, Side};
use crate::proto::{self, LoginStatus, Msg, Templates};
use crate::store::{now, BbsStore, UserStore};
use crate::user::{Event, UserSession};
use serde::Serialize;
use std::collections::VecDeque;

/// One line of the frame log: a message as it went on (or came off) the air.
#[derive(Clone, Debug, Serialize)]
pub struct LogLine {
    pub at: i64,
    pub t: f64,
    pub dir: String,
    pub what: String,
    pub bytes: usize,
}

pub struct Call {
    pub bbs: BbsSession,
    pub user: UserSession,
    pub chan: Channel,
    rx: [Vec<u8>; 2],
    pub started: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct CallStatus {
    pub phase: Phase,
    pub caller: String,
    pub status: Option<LoginStatus>,
    pub t: f64,
    pub seconds_left: i64,
    pub keyed: Option<Side>,
    pub air_user_s: f64,
    pub air_bbs_s: f64,
    pub bytes_up: usize,
    pub bytes_down: usize,
    pub queued_up: usize,
    pub queued_down: usize,
    pub wide: bool,
    pub cond: Cond,
}

pub struct Eval {
    pub bbs: BbsStore,
    pub user: UserStore,
    pub user_call: String,
    pub call: Option<Call>,
    pub log: VecDeque<LogLine>,
    pub events: Vec<Event>,
    /// Simulated seconds per real second (1 = real time).
    pub speed: f64,
    pub cond: Cond,
    pub want_wide: bool,
    bbs_head_seen: u64,
}

impl Eval {
    pub fn new(bbs: BbsStore, user: UserStore, user_call: &str) -> Self {
        Self { bbs, user, user_call: user_call.into(), call: None, log: VecDeque::new(), events: vec![], speed: 1.0, cond: Cond::Fair, want_wide: false, bbs_head_seen: 0 }
    }

    fn log(&mut self, dir: &str, what: String, bytes: usize, t: f64) {
        self.log.push_front(LogLine { at: now(), t, dir: dir.into(), what, bytes });
        self.log.truncate(400);
    }

    pub fn status(&self) -> Option<CallStatus> {
        self.call.as_ref().map(|c| CallStatus {
            phase: c.chan.phase,
            caller: c.user.call.clone(),
            status: c.user.status,
            t: c.chan.t,
            seconds_left: c.bbs.seconds_left(now()),
            keyed: c.chan.keyed,
            air_user_s: c.chan.air_s[0],
            air_bbs_s: c.chan.air_s[1],
            bytes_up: c.chan.bytes[0],
            bytes_down: c.chan.bytes[1],
            queued_up: c.chan.queued(Side::User),
            queued_down: c.chan.queued(Side::Bbs),
            wide: c.chan.wide,
            cond: c.chan.cond,
        })
    }

    pub fn connected(&self) -> bool {
        self.call.as_ref().is_some_and(|c| c.chan.phase != Phase::Down)
    }

    /// The user station calls the BBS.
    pub fn connect(&mut self, code: Option<u32>, signup_email: Option<&str>) -> Result<(), String> {
        if self.connected() {
            return Err("Already connected.".into());
        }
        let wide = self.want_wide && self.bbs.settings()?.wide;
        let mut chan = Channel::connect(wide, self.cond);
        let mut user = UserSession::new(&self.user_call);
        let msgs = user.start(&self.user, code, signup_email)?;
        let bbs = BbsSession::new(&self.bbs, &self.user_call, now());
        self.log("--", format!("{} connects to {} ({} Hz, {:?})", self.user_call, self.bbs.call, if wide { 2400 } else { 500 }, self.cond), 0, 0.0);
        for m in msgs {
            let b = proto::encode(&m, &self.user)?;
            self.log("up", describe(&m), b.len(), 0.0);
            chan.send(Side::User, &b);
        }
        self.bbs_head_seen = self.bbs.head()?;
        self.call = Some(Call { bbs, user, chan, rx: [vec![], vec![]], started: now() });
        Ok(())
    }

    /// The user hangs up (sends goodbye, then DISC).
    pub fn disconnect(&mut self) -> Result<(), String> {
        let Some(c) = &mut self.call else { return Ok(()) };
        if c.chan.phase == Phase::Down {
            return Ok(());
        }
        let b = proto::encode(&Msg::Bye, &self.user)?;
        c.chan.send(Side::User, &b);
        let t = c.chan.t;
        self.log("up", "bye".into(), b.len(), t);
        Ok(())
    }

    /// Something was queued in the user's outbox: send it now if connected.
    pub fn flush_user(&mut self) -> Result<(), String> {
        let Some(c) = &mut self.call else { return Ok(()) };
        if c.chan.phase == Phase::Down || c.user.ended {
            return Ok(());
        }
        let msgs = c.user.flush(&self.user)?;
        self.send_all(Side::User, msgs)
    }

    fn send_all(&mut self, from: Side, msgs: Vec<Msg>) -> Result<(), String> {
        for m in msgs {
            let b = match from {
                Side::User => proto::encode(&m, &self.user)?,
                Side::Bbs => proto::encode(&m, &self.bbs)?,
            };
            let c = self.call.as_mut().unwrap();
            c.chan.send(from, &b);
            let t = c.chan.t;
            self.log(if from == Side::User { "up" } else { "down" }, describe(&m), b.len(), t);
        }
        Ok(())
    }

    /// Runs the link for `dt` real seconds. Returns true if anything happened.
    pub fn step(&mut self, dt: f64) -> Result<bool, String> {
        let Some(c) = &mut self.call else { return Ok(false) };
        if c.chan.phase == Phase::Down {
            return Ok(false);
        }
        let mut changed = false;
        let delivered = c.chan.advance(dt * self.speed);
        for d in delivered {
            changed = true;
            let c = self.call.as_mut().unwrap();
            let i = if d.to == Side::User { 0 } else { 1 };
            c.rx[i].extend(d.data);
            loop {
                let c = self.call.as_mut().unwrap();
                let t = c.chan.t;
                let res = if d.to == Side::User { proto::take(&mut c.rx[0], &self.user) } else { proto::take(&mut c.rx[1], &self.bbs) };
                match res {
                    Ok(None) => break,
                    Err(err) => self.log("!!", err, 0, t),
                    Ok(Some(m)) => {
                        if d.to == Side::Bbs {
                            let out = c.bbs.on_msg(&self.bbs, m, now());
                            self.send_all(Side::Bbs, out)?;
                        } else {
                            let out = c.user.on_msg(&self.user, m, now())?;
                            self.send_all(Side::User, out)?;
                        }
                    }
                }
            }
        }
        let c = self.call.as_mut().unwrap();
        // The BBS's own content changed during the call: send it along.
        let head = self.bbs.head()?;
        if head != self.bbs_head_seen && c.chan.queued(Side::Bbs) == 0 {
            self.bbs_head_seen = head;
            let out = c.bbs.push_new(&self.bbs);
            self.send_all(Side::Bbs, out)?;
        }
        let c = self.call.as_mut().unwrap();
        let bye = c.bbs.tick(now());
        if !bye.is_empty() {
            self.send_all(Side::Bbs, bye)?;
        }
        let c = self.call.as_mut().unwrap();
        // Either side done and everything sent: hang up.
        if (c.bbs.ended || c.user.ended) && c.chan.queued(Side::Bbs) == 0 && c.chan.queued(Side::User) == 0 && c.chan.phase == Phase::Up {
            c.chan.close();
        }
        if c.chan.phase == Phase::Down {
            self.end_call();
            changed = true;
        }
        let c = self.call.as_mut();
        if let Some(c) = c {
            self.events.append(&mut c.user.events);
        }
        Ok(changed)
    }

    fn end_call(&mut self) {
        let Some(c) = &mut self.call else { return };
        let now = now();
        c.bbs.finish(&self.bbs, now);
        c.user.finish(&self.user);
        let status = c.bbs.status.map(|s| format!("{s:?}").to_lowercase()).unwrap_or_else(|| "no login".into());
        let _ = self.bbs.session_update(c.bbs.log_id, &status, c.chan.bytes[0], c.chan.bytes[1], c.chan.air_s[0] + c.chan.air_s[1], Some(now));
        let t = c.chan.t;
        let air = c.chan.air_s[0] + c.chan.air_s[1];
        let summary = format!("disconnected after {t:.0} s on the link, {air:.0} s of airtime ({} B up, {} B down)", c.chan.bytes[0], c.chan.bytes[1]);
        self.events.append(&mut c.user.events);
        self.events.push(Event::Ended { why: summary.clone() });
        self.log("--", summary, 0, t);
    }

    /// Drops the link without the goodbye (as if the band faded out).
    pub fn abort(&mut self) {
        if let Some(c) = &mut self.call {
            if c.chan.phase != Phase::Down {
                c.chan.abort();
                self.end_call();
            }
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

/// A short description of a message for the frame log.
pub fn describe(m: &Msg) -> String {
    match m {
        Msg::Login { code, since, .. } => format!("login{} since #{since}", if code.is_some() { " with code" } else { " (no code)" }),
        Msg::Signup { .. } => "sign-up".into(),
        Msg::Submit { rec, .. } => format!("submit ({})", crate::proto::Builtins.template(rec.tpl).map(|t| t.name).unwrap_or_else(|| format!("tile {}", rec.tpl))),
        Msg::Upload { name, data, .. } => format!("upload {name} ({} B)", data.len()),
        Msg::Delete { id } => format!("delete #{id}"),
        Msg::Fetch { id } => format!("fetch file #{id}"),
        Msg::Bye => "bye".into(),
        Msg::LoginResult { status, .. } => format!("login result: {status:?}"),
        Msg::Changes { items, through, .. } => format!("{} changes through #{through}", items.len()),
        Msg::SyncDone { head } => format!("sync done at #{head}"),
        Msg::Accepted { id, .. } => format!("accepted as #{id}"),
        Msg::Rejected { why, .. } => format!("rejected: {why}"),
        Msg::FileData { id, data } => format!("file #{id} ({} B)", data.len()),
        Msg::Notice { text } => format!("notice: {text}"),
        Msg::Goodbye { why } => format!("goodbye: {why}"),
    }
}
