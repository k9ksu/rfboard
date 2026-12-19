//! Session messages: what the BBS and a user's station say to each other over one
//! Data2G ARQ session. PROTOCOL.md, "Messages", is the spec.
//!
//! In plain terms: once connected, the two stations take turns sending short packed
//! messages. The user logs in and says how far its copy of the BBS goes; the BBS
//! sends every change since then; the user sends what it wrote offline; either side
//! says goodbye. ARQ makes sure every byte arrives, so there are no resends here.
//!
//! Each message on the ARQ stream is: type (1 byte), length (LEB128), then that many
//! bytes of bit-packed body. Unknown types are skipped by their length.

use crate::bits::{get_call, put_call, BitReader, BitWriter, R};
use crate::schema::{self, Template, T_TEMPLATE};
use crate::text::{get_text, put_text};
use serde::Serialize;
use serde_json::{Map, Value};

/// Protocol level. Bumped only when an older station could misread a newer one.
pub const PROTO: u64 = 1;

/// Minutes since 2020-01-01 UTC, the time unit on air.
pub fn to_air_minutes(unix: i64) -> u64 {
    ((unix - 1_577_836_800).max(0) / 60) as u64
}
pub fn from_air_minutes(m: u64) -> i64 {
    m as i64 * 60 + 1_577_836_800
}

/// One piece of BBS content.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Record {
    pub id: u64,
    pub tpl: u32,
    /// Who wrote it.
    pub owner: String,
    /// Unix seconds (sent to the minute).
    pub created: i64,
    /// Gated: shown only to this callsign (and the owner, and the sysop). None: public.
    pub to: Option<String>,
    pub fields: Map<String, Value>,
    /// For a T_TEMPLATE record: the tile it defines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub def: Option<Template>,
}

/// Looks up a template by number, for decoding a record's fields.
pub trait Templates {
    fn template(&self, tpl: u32) -> Option<Template>;
}

/// Packs a record without its id (the caller writes it).
pub fn put_record_body(w: &mut BitWriter, r: &Record, t: &dyn Templates) -> R<()> {
    w.uvar(r.tpl as u64);
    put_call(w, &r.owner)?;
    w.uvar(to_air_minutes(r.created));
    w.bit(r.to.is_some());
    if let Some(to) = &r.to {
        put_call(w, to)?;
    }
    if r.tpl == T_TEMPLATE {
        let def = r.def.as_ref().ok_or("template record without a definition")?;
        schema::put_template(w, def)
    } else {
        let tp = t.template(r.tpl).ok_or(format!("unknown template {}", r.tpl))?;
        schema::put_fields(w, &tp, &r.fields)
    }
}

pub fn get_record_body(rd: &mut BitReader, id: u64, t: &dyn Templates) -> R<Record> {
    let tpl = rd.uvar()? as u32;
    let owner = get_call(rd)?;
    let created = from_air_minutes(rd.uvar()?);
    let to = if rd.bit()? { Some(get_call(rd)?) } else { None };
    if tpl == T_TEMPLATE {
        let def = schema::get_template(rd, schema::CUSTOM_BASE + id as u32)?;
        return Ok(Record { id, tpl, owner, created, to, fields: Map::new(), def: Some(def) });
    }
    let tp = t.template(tpl).ok_or(format!("template {tpl} unknown here"))?;
    let fields = schema::get_fields(rd, &tp)?;
    Ok(Record { id, tpl, owner, created, to, fields, def: None })
}

/// One entry of a sync: a record as it now stands, or the id of one that is gone.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Put(Record),
    Gone(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginStatus {
    /// Logged in: public and this user's gated content.
    Ok,
    /// No account or no code: public content only.
    Guest,
    /// Wrong or reused code: public content only.
    BadCode,
    /// Too many wrong codes: public content only, try again later.
    Locked,
    /// Sign-up waiting for the sysop.
    Pending,
    /// This callsign must wait before calling again. The session ends.
    TooSoon,
    /// The sysop has turned this callsign away. The session ends.
    Refused,
}

impl LoginStatus {
    fn code(self) -> u64 {
        self as u64
    }
    fn from(c: u64) -> Self {
        use LoginStatus::*;
        [Ok, Guest, BadCode, Locked, Pending, TooSoon, Refused].get(c as usize).copied().unwrap_or(Guest)
    }
    pub fn ends_session(self) -> bool {
        matches!(self, LoginStatus::TooSoon | LoginStatus::Refused)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    // user -> BBS
    /// First message of a session. `code`: the 6-digit authenticator code, if any.
    /// `since`: the last change number this station holds (0: none). `gated_since`:
    /// the last one it got while logged in (gated items, such as its mail, only come
    /// then); never more than `since`.
    Login { proto: u64, code: Option<u32>, since: u64, gated_since: u64 },
    Signup { email: String },
    /// Something written offline. `local` is the station's own number for it.
    Submit { local: u64, rec: Record },
    Delete { id: u64 },
    /// Download a file's contents.
    Fetch { id: u64 },
    /// Upload a file: name, about and contents; the BBS makes its record.
    Upload { local: u64, name: String, about: String, private: bool, data: Vec<u8> },
    Bye,
    // BBS -> user
    LoginResult { status: LoginStatus, session_s: u64, wait_s: u64, bbs_time: i64 },
    /// Changes in change-number order; `through` is the change number the station
    /// holds once it has applied them. `reset`: drop everything first (the station
    /// was too far behind for deletions to be listed).
    Changes { through: u64, reset: bool, items: Vec<Change> },
    /// Sync finished; the BBS is at change `head`.
    SyncDone { head: u64 },
    Accepted { local: u64, id: u64, chg: u64 },
    Rejected { local: u64, why: String },
    FileData { id: u64, data: Vec<u8> },
    Notice { text: String },
    /// The BBS ends the session (time is up, or it is shutting down).
    Goodbye { why: String },
}

const M_LOGIN: u8 = 0x01;
const M_SIGNUP: u8 = 0x02;
const M_SUBMIT: u8 = 0x03;
const M_DELETE: u8 = 0x04;
const M_FETCH: u8 = 0x05;
const M_UPLOAD: u8 = 0x06;
const M_BYE: u8 = 0x07;
const M_LOGIN_RESULT: u8 = 0x81;
const M_CHANGES: u8 = 0x82;
const M_SYNC_DONE: u8 = 0x83;
const M_ACCEPTED: u8 = 0x84;
const M_REJECTED: u8 = 0x85;
const M_FILE_DATA: u8 = 0x86;
const M_NOTICE: u8 = 0x87;
const M_GOODBYE: u8 = 0x88;

impl Msg {
    pub fn name(&self) -> &'static str {
        match self {
            Msg::Login { .. } => "login",
            Msg::Signup { .. } => "sign-up",
            Msg::Submit { .. } => "submit",
            Msg::Delete { .. } => "delete",
            Msg::Fetch { .. } => "fetch",
            Msg::Upload { .. } => "upload",
            Msg::Bye => "bye",
            Msg::LoginResult { .. } => "login result",
            Msg::Changes { .. } => "changes",
            Msg::SyncDone { .. } => "sync done",
            Msg::Accepted { .. } => "accepted",
            Msg::Rejected { .. } => "rejected",
            Msg::FileData { .. } => "file data",
            Msg::Notice { .. } => "notice",
            Msg::Goodbye { .. } => "goodbye",
        }
    }
}

fn put_bytes(w: &mut BitWriter, b: &[u8]) {
    w.uvar(b.len() as u64);
    w.raw(b);
}
fn get_bytes(r: &mut BitReader) -> R<Vec<u8>> {
    let n = r.uvar()? as usize;
    if n > 16 << 20 {
        return Err("too long".into());
    }
    r.raw(n)
}

/// Packs one message, with its type and length, for the ARQ stream.
pub fn encode(m: &Msg, t: &dyn Templates) -> R<Vec<u8>> {
    let mut w = BitWriter::new();
    let ty = match m {
        Msg::Login { proto, code, since, gated_since } => {
            w.uvar(*proto);
            w.bit(code.is_some());
            if let Some(c) = code {
                w.bits(*c as u64, 20);
            }
            w.uvar(*since);
            w.uvar(since.saturating_sub(*gated_since));
            M_LOGIN
        }
        Msg::Signup { email } => {
            put_text(&mut w, email);
            M_SIGNUP
        }
        Msg::Submit { local, rec } => {
            w.uvar(*local);
            put_record_body(&mut w, rec, t)?;
            M_SUBMIT
        }
        Msg::Delete { id } => {
            w.uvar(*id);
            M_DELETE
        }
        Msg::Fetch { id } => {
            w.uvar(*id);
            M_FETCH
        }
        Msg::Upload { local, name, about, private, data } => {
            w.uvar(*local);
            put_text(&mut w, name);
            put_text(&mut w, about);
            w.bit(*private);
            put_bytes(&mut w, data);
            M_UPLOAD
        }
        Msg::Bye => M_BYE,
        Msg::LoginResult { status, session_s, wait_s, bbs_time } => {
            w.bits(status.code(), 3);
            w.uvar(*session_s);
            w.uvar(*wait_s);
            w.uvar(*bbs_time as u64);
            M_LOGIN_RESULT
        }
        Msg::Changes { through, reset, items } => {
            w.uvar(*through);
            w.bit(*reset);
            w.uvar(items.len() as u64);
            for c in items {
                match c {
                    Change::Put(r) => {
                        w.uvar(r.id);
                        w.bit(false);
                        put_record_body(&mut w, r, t)?;
                    }
                    Change::Gone(id) => {
                        w.uvar(*id);
                        w.bit(true);
                    }
                }
            }
            M_CHANGES
        }
        Msg::SyncDone { head } => {
            w.uvar(*head);
            M_SYNC_DONE
        }
        Msg::Accepted { local, id, chg } => {
            w.uvar(*local);
            w.uvar(*id);
            w.uvar(*chg);
            M_ACCEPTED
        }
        Msg::Rejected { local, why } => {
            w.uvar(*local);
            put_text(&mut w, why);
            M_REJECTED
        }
        Msg::FileData { id, data } => {
            w.uvar(*id);
            put_bytes(&mut w, data);
            M_FILE_DATA
        }
        Msg::Notice { text } => {
            put_text(&mut w, text);
            M_NOTICE
        }
        Msg::Goodbye { why } => {
            put_text(&mut w, why);
            M_GOODBYE
        }
    };
    let body = w.finish();
    let mut out = vec![ty];
    let mut n = body.len();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
    out.extend(body);
    Ok(out)
}

/// Splits the next whole message off the front of `buf`. Ok(None): not all here yet.
/// A message of a type this version doesn't know comes back as Err after it is
/// removed, so the caller can log it and carry on.
pub fn take(buf: &mut Vec<u8>, t: &dyn Templates) -> R<Option<Msg>> {
    if buf.is_empty() {
        return Ok(None);
    }
    let (mut n, mut shift, mut i) = (0usize, 0, 1);
    loop {
        let Some(&b) = buf.get(i) else { return Ok(None) };
        n |= ((b & 0x7F) as usize) << shift;
        i += 1;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 28 {
            buf.clear();
            return Err("bad message length".into());
        }
    }
    if buf.len() < i + n {
        return Ok(None);
    }
    let ty = buf[0];
    let body: Vec<u8> = buf[i..i + n].to_vec();
    buf.drain(..i + n);
    decode(ty, &body, t).map(Some)
}

fn decode(ty: u8, body: &[u8], t: &dyn Templates) -> R<Msg> {
    let r = &mut BitReader::new(body);
    Ok(match ty {
        M_LOGIN => {
            let proto = r.uvar()?;
            let code = if r.bit()? { Some(r.bits(20)? as u32) } else { None };
            let since = r.uvar()?;
            Msg::Login { proto, code, since, gated_since: since.saturating_sub(r.uvar()?) }
        }
        M_SIGNUP => Msg::Signup { email: get_text(r)? },
        M_SUBMIT => {
            let local = r.uvar()?;
            Msg::Submit { local, rec: get_record_body(r, 0, t)? }
        }
        M_DELETE => Msg::Delete { id: r.uvar()? },
        M_FETCH => Msg::Fetch { id: r.uvar()? },
        M_UPLOAD => Msg::Upload { local: r.uvar()?, name: get_text(r)?, about: get_text(r)?, private: r.bit()?, data: get_bytes(r)? },
        M_BYE => Msg::Bye,
        M_LOGIN_RESULT => Msg::LoginResult { status: LoginStatus::from(r.bits(3)?), session_s: r.uvar()?, wait_s: r.uvar()?, bbs_time: r.uvar()? as i64 },
        M_CHANGES => {
            let through = r.uvar()?;
            let reset = r.bit()?;
            let n = r.uvar()? as usize;
            let mut items = Vec::with_capacity(n.min(4096));
            // Templates defined earlier in this same message decode the records after them.
            let mut local = LocalTemplates { base: t, extra: vec![] };
            for _ in 0..n {
                let id = r.uvar()?;
                if r.bit()? {
                    items.push(Change::Gone(id));
                } else {
                    let rec = get_record_body(r, id, &local)?;
                    if let Some(d) = &rec.def {
                        local.extra.push(d.clone());
                    }
                    items.push(Change::Put(rec));
                }
            }
            Msg::Changes { through, reset, items }
        }
        M_SYNC_DONE => Msg::SyncDone { head: r.uvar()? },
        M_ACCEPTED => Msg::Accepted { local: r.uvar()?, id: r.uvar()?, chg: r.uvar()? },
        M_REJECTED => Msg::Rejected { local: r.uvar()?, why: get_text(r)? },
        M_FILE_DATA => Msg::FileData { id: r.uvar()?, data: get_bytes(r)? },
        M_NOTICE => Msg::Notice { text: get_text(r)? },
        M_GOODBYE => Msg::Goodbye { why: get_text(r)? },
        other => return Err(format!("message type {other:#04x} is from a newer version; skipped")),
    })
}

struct LocalTemplates<'a> {
    base: &'a dyn Templates,
    extra: Vec<Template>,
}
impl Templates for LocalTemplates<'_> {
    fn template(&self, tpl: u32) -> Option<Template> {
        self.extra.iter().find(|t| t.id == tpl).cloned().or_else(|| self.base.template(tpl))
    }
}

/// Built-in templates only.
pub struct Builtins;
impl Templates for Builtins {
    fn template(&self, tpl: u32) -> Option<Template> {
        schema::builtin(tpl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rt(m: Msg) -> (Msg, usize) {
        let b = encode(&m, &Builtins).unwrap();
        let n = b.len();
        let mut buf = b;
        buf.push(0x01); // start of a next message: must stay
        let back = take(&mut buf, &Builtins).unwrap().unwrap();
        assert_eq!(buf, vec![0x01]);
        (back, n)
    }

    #[test]
    fn login_is_tiny() {
        let m = Msg::Login { proto: PROTO, code: Some(492_039), since: 1240, gated_since: 1240 };
        let (back, n) = rt(m.clone());
        assert_eq!(back, m);
        assert!(n <= 8, "{n}"); // type, length, 46 bits
    }

    #[test]
    fn changes_round_trip() {
        let mail = Record {
            id: 77,
            tpl: schema::T_MAIL,
            owner: "SIM1AB".into(),
            created: 1_798_000_020,
            to: Some("K9KSU".into()),
            fields: json!({"to": "K9KSU", "subject": "Field day", "body": "Can you bring the generator?"}).as_object().unwrap().clone(),
            def: None,
        };
        let m = Msg::Changes { through: 9, reset: false, items: vec![Change::Put(mail), Change::Gone(12)] };
        assert_eq!(rt(m.clone()).0, m);
    }

    #[test]
    fn unknown_type_is_skipped() {
        let mut buf = vec![0x7E, 2, 0xAA, 0xBB];
        buf.extend(encode(&Msg::Bye, &Builtins).unwrap());
        assert!(take(&mut buf, &Builtins).is_err());
        assert_eq!(take(&mut buf, &Builtins).unwrap(), Some(Msg::Bye));
    }
}
