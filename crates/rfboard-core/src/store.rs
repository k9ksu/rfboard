//! The two databases: the BBS's master copy and each user station's copy of a BBS.
//! Both are SQLite files.
//!
//! In plain terms: the BBS keeps one numbered log of changes. Every new, edited or
//! deleted item takes the next change number. A user's station remembers the last
//! number it has, and asks for everything after it. A deleted item stays behind as a
//! tiny "gone" marker for a year, so stations that call later still learn it's gone.

use crate::proto::{Change, Record, Templates};
use crate::schema::{self, Template, CUSTOM_BASE, T_BBS_INFO, T_CALLER, T_TEMPLATE};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::Path;

pub type R<T> = Result<T, String>;

fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// How long one kind of content is kept.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum Expiry {
    Never,
    /// Deleted this many days after it was posted.
    Days { n: u32 },
    /// Only the newest n are kept (per board, for board posts).
    Keep { n: u32 },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Expiries {
    pub bulletins: Expiry,
    pub posts: Expiry,
    pub mail: Expiry,
    pub files: Expiry,
    /// Calendar events go this many days after their date (0: the day after).
    pub events_after_days: u32,
    /// Last callers kept.
    pub callers_keep: u32,
}

impl Default for Expiries {
    fn default() -> Self {
        Self {
            bulletins: Expiry::Days { n: 90 },
            posts: Expiry::Keep { n: 200 },
            mail: Expiry::Days { n: 180 },
            files: Expiry::Never,
            events_after_days: 7,
            callers_keep: 20,
        }
    }
}

/// What the sysop sets at the BBS keyboard.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct BbsSettings {
    pub name: String,
    pub location: String,
    pub welcome: String,
    pub session_min: u32,
    pub wait_min: u32,
    /// Allow sessions wider than 500 Hz. Where that is legal is the sysop's call.
    pub wide: bool,
    pub expiry: Expiries,
    /// Wrong codes in a row before a callsign is locked out, and for how long.
    pub lock_tries: u32,
    pub lock_min: u32,
    /// Largest file a user may upload, in bytes.
    pub max_upload: u32,
}

impl Default for BbsSettings {
    fn default() -> Self {
        Self {
            name: "RFBOARD".into(),
            location: String::new(),
            welcome: "Welcome to the board. Read the bulletins, check your mail, and please keep it short: every byte is airtime.".into(),
            session_min: 30,
            wait_min: 15,
            wide: false,
            expiry: Expiries::default(),
            lock_tries: 5,
            lock_min: 15,
            max_upload: 16 * 1024,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct User {
    pub call: String,
    pub email: String,
    /// pending, approved or revoked
    pub status: String,
    pub requested: i64,
    pub approved: Option<i64>,
    pub last_login: Option<i64>,
    pub bad_tries: u32,
    pub locked_until: i64,
    #[serde(skip)]
    pub secret: Option<Vec<u8>>,
    #[serde(skip)]
    pub last_step: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct SessionLog {
    pub id: i64,
    pub call: String,
    pub start: i64,
    pub end: Option<i64>,
    pub status: String,
    pub bytes_in: i64,
    pub bytes_out: i64,
    pub air_s: f64,
}

const BBS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS records(
  id INTEGER PRIMARY KEY AUTOINCREMENT, tpl INTEGER NOT NULL, owner TEXT NOT NULL,
  created INTEGER NOT NULL, gate TEXT, fields TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0,
  chg INTEGER NOT NULL, gone_at INTEGER);
CREATE INDEX IF NOT EXISTS records_chg ON records(chg);
CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS users(
  call TEXT PRIMARY KEY, email TEXT NOT NULL, status TEXT NOT NULL, requested INTEGER NOT NULL,
  approved INTEGER, secret BLOB, last_step INTEGER NOT NULL DEFAULT 0, last_login INTEGER,
  bad_tries INTEGER NOT NULL DEFAULT 0, locked_until INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS calls(call TEXT PRIMARY KEY, last_end INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sessions(
  id INTEGER PRIMARY KEY AUTOINCREMENT, call TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER,
  status TEXT NOT NULL, bytes_in INTEGER NOT NULL DEFAULT 0, bytes_out INTEGER NOT NULL DEFAULT 0,
  air_s REAL NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
";

fn get_meta(db: &Connection, k: &str) -> R<Option<String>> {
    db.query_row("SELECT v FROM meta WHERE k=?1", [k], |r| r.get(0)).optional().map_err(e)
}
fn set_meta(db: &Connection, k: &str, v: &str) -> R<()> {
    db.execute("INSERT INTO meta(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v", [k, v]).map(|_| ()).map_err(e)
}

fn row_record(r: &rusqlite::Row) -> rusqlite::Result<Record> {
    let id: i64 = r.get("id")?;
    let tpl: i64 = r.get("tpl")?;
    let fields: String = r.get("fields")?;
    let v: Value = serde_json::from_str(&fields).unwrap_or(json!({}));
    let (fields, def) = if tpl as u32 == T_TEMPLATE {
        (Map::new(), serde_json::from_value::<Template>(v).ok())
    } else {
        (v.as_object().cloned().unwrap_or_default(), None)
    };
    Ok(Record { id: id as u64, tpl: tpl as u32, owner: r.get("owner")?, created: r.get("created")?, to: r.get("gate")?, fields, def })
}

fn record_json(rec: &Record) -> String {
    match &rec.def {
        Some(d) => serde_json::to_string(d).unwrap(),
        None => Value::Object(rec.fields.clone()).to_string(),
    }
}

fn custom_template(db: &Connection, tpl: u32) -> Option<Template> {
    if tpl < CUSTOM_BASE {
        return schema::builtin(tpl);
    }
    let id = (tpl - CUSTOM_BASE) as i64;
    let s: String = db.query_row("SELECT fields FROM records WHERE id=?1 AND tpl=?2 AND deleted=0", params![id, T_TEMPLATE], |r| r.get(0)).ok()?;
    let mut t: Template = serde_json::from_str(&s).ok()?;
    t.id = tpl;
    Some(t)
}

// =====================================================================================
// BBS
// =====================================================================================

pub struct BbsStore {
    db: Connection,
    /// The BBS station's callsign (also the sysop's identity on air).
    pub call: String,
}

impl Templates for BbsStore {
    fn template(&self, tpl: u32) -> Option<Template> {
        custom_template(&self.db, tpl)
    }
}

/// What a viewer may see: public items, items gated to them, and their own.
fn visible(owner: &str, gate: Option<&str>, viewer: Option<&str>, sysop: &str) -> bool {
    match (gate, viewer) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(g), Some(v)) => g == v || owner == v || v == sysop,
    }
}

impl BbsStore {
    pub fn open(path: &Path, call: &str) -> R<Self> {
        let db = Connection::open(path).map_err(e)?;
        let s = Self::init(db, call)?;
        // A session still open here was cut off when the program stopped.
        s.db.execute("UPDATE sessions SET end=start, status='cut off' WHERE end IS NULL", []).map_err(e)?;
        Ok(s)
    }

    pub fn memory(call: &str) -> R<Self> {
        Self::init(Connection::open_in_memory().map_err(e)?, call)
    }

    fn init(db: Connection, call: &str) -> R<Self> {
        db.execute_batch(BBS_SCHEMA).map_err(e)?;
        let s = Self { db, call: crate::call::norm(call) };
        if get_meta(&s.db, "settings")?.is_none() {
            s.save_settings_raw(&BbsSettings::default())?;
        }
        if s.list(T_BBS_INFO)?.is_empty() {
            s.publish_info()?;
        }
        Ok(s)
    }

    pub fn head(&self) -> R<u64> {
        Ok(get_meta(&self.db, "head")?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    fn next_chg(&self) -> R<u64> {
        let n = self.head()? + 1;
        set_meta(&self.db, "head", &n.to_string())?;
        Ok(n)
    }

    /// Changes older than this were tidied away; a station behind it gets a full copy.
    pub fn floor(&self) -> R<u64> {
        Ok(get_meta(&self.db, "floor")?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    pub fn settings(&self) -> R<BbsSettings> {
        Ok(get_meta(&self.db, "settings")?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    fn save_settings_raw(&self, s: &BbsSettings) -> R<()> {
        set_meta(&self.db, "settings", &serde_json::to_string(s).unwrap())
    }

    /// Saves the sysop's settings and, if what users see changed, the BBS card.
    pub fn save_settings(&self, s: &BbsSettings) -> R<()> {
        self.save_settings_raw(s)?;
        self.publish_info()
    }

    fn info_fields(&self) -> R<Map<String, Value>> {
        let s = self.settings()?;
        let mut m = Map::new();
        m.insert("name".into(), json!(s.name));
        m.insert("sysop".into(), json!(self.call));
        if !s.location.trim().is_empty() {
            m.insert("location".into(), json!(s.location));
        }
        m.insert("welcome".into(), json!(s.welcome));
        m.insert("session_min".into(), json!(s.session_min.clamp(1, 240)));
        m.insert("wait_min".into(), json!(s.wait_min.min(1440)));
        m.insert("wide".into(), json!(s.wide));
        Ok(m)
    }

    /// Keeps the one BBS card record in step with the settings (sent only on change).
    fn publish_info(&self) -> R<()> {
        let fields = self.info_fields()?;
        match self.list(T_BBS_INFO)?.first() {
            Some(r) if r.fields == fields => Ok(()),
            Some(r) => self.update(r.id, fields).map(|_| ()),
            None => self.insert(&Record { id: 0, tpl: T_BBS_INFO, owner: self.call.clone(), created: now(), to: None, fields, def: None }).map(|_| ()),
        }
    }

    /// Adds a record (its id is assigned). Returns (id, change number).
    pub fn insert(&self, rec: &Record) -> R<(u64, u64)> {
        if rec.tpl == T_TEMPLATE {
            let def = rec.def.as_ref().ok_or("no tile definition")?;
            crate::schema::put_template(&mut crate::bits::BitWriter::new(), def)?;
        } else {
            let t = self.template(rec.tpl).ok_or(format!("unknown tile type {}", rec.tpl))?;
            schema::check(&t, &rec.fields)?;
        }
        let chg = self.next_chg()?;
        self.db
            .execute(
                "INSERT INTO records(tpl,owner,created,gate,fields,chg) VALUES(?1,?2,?3,?4,?5,?6)",
                params![rec.tpl, rec.owner, rec.created, rec.to, record_json(rec), chg as i64],
            )
            .map_err(e)?;
        Ok((self.db.last_insert_rowid() as u64, chg))
    }

    pub fn update(&self, id: u64, fields: Map<String, Value>) -> R<u64> {
        let mut rec = self.get(id)?.ok_or("no such item")?;
        let t = self.template(rec.tpl).ok_or("unknown tile type")?;
        schema::check(&t, &fields)?;
        rec.fields = fields;
        let chg = self.next_chg()?;
        self.db.execute("UPDATE records SET fields=?1, chg=?2 WHERE id=?3", params![record_json(&rec), chg as i64, id as i64]).map_err(e)?;
        Ok(chg)
    }

    /// Deletes a record, leaving a "gone" marker. A deleted tile type takes its
    /// records with it; a deleted board takes its posts.
    pub fn delete(&self, id: u64) -> R<u64> {
        let rec = self.get(id)?.ok_or("no such item")?;
        let chg = self.next_chg()?;
        self.db
            .execute("UPDATE records SET deleted=1, fields='{}', chg=?1, gone_at=?2 WHERE id=?3", params![chg as i64, now(), id as i64])
            .map_err(e)?;
        self.db.execute("DELETE FROM files WHERE id=?1", [id as i64]).map_err(e)?;
        if rec.tpl == T_TEMPLATE {
            for r in self.list(CUSTOM_BASE + id as u32)? {
                self.delete(r.id)?;
            }
        }
        if rec.tpl == schema::T_BOARD {
            for r in self.list(schema::T_POST)? {
                if r.fields.get("board").and_then(|v| v.as_u64()) == Some(id) {
                    self.delete(r.id)?;
                }
            }
        }
        Ok(chg)
    }

    pub fn get(&self, id: u64) -> R<Option<Record>> {
        self.db.query_row("SELECT * FROM records WHERE id=?1 AND deleted=0", [id as i64], row_record).optional().map_err(e)
    }

    /// Live records of one tile type, newest first.
    pub fn list(&self, tpl: u32) -> R<Vec<Record>> {
        let mut st = self.db.prepare("SELECT * FROM records WHERE tpl=?1 AND deleted=0 ORDER BY created DESC, id DESC").map_err(e)?;
        let v = st.query_map([tpl], row_record).map_err(e)?.collect::<Result<Vec<_>, _>>().map_err(e)?;
        Ok(v)
    }

    pub fn templates(&self) -> R<Vec<Template>> {
        let mut v = schema::builtins();
        for r in self.list(T_TEMPLATE)? {
            if let Some(t) = self.template(CUSTOM_BASE + r.id as u32) {
                v.push(t);
            }
        }
        Ok(v)
    }

    /// Everything that `viewer` may see and a station doesn't have yet, in change
    /// order, as (change number, change): public items after change `since`, gated
    /// ones after `gated_since` (the station's last logged-in sync). Returns None when
    /// the station is older than the floor and needs a full copy instead.
    pub fn changes_since(&self, since: u64, viewer: Option<&str>) -> R<Option<Vec<(u64, Change)>>> {
        self.changes_since2(since, since, viewer)
    }

    pub fn changes_since2(&self, since: u64, gated_since: u64, viewer: Option<&str>) -> R<Option<Vec<(u64, Change)>>> {
        let gated_since = gated_since.min(since);
        let floor = self.floor()?;
        if (since > 0 && since < floor) || (viewer.is_some() && gated_since > 0 && gated_since < floor) {
            return Ok(None);
        }
        let mut st = self.db.prepare("SELECT * FROM records WHERE chg > ?1 ORDER BY chg").map_err(e)?;
        let mut rows = st.query([gated_since as i64]).map_err(e)?;
        let mut out = vec![];
        while let Some(row) = rows.next().map_err(e)? {
            let chg: i64 = row.get("chg").map_err(e)?;
            let deleted: i64 = row.get("deleted").map_err(e)?;
            let owner: String = row.get("owner").map_err(e)?;
            let gate: Option<String> = row.get("gate").map_err(e)?;
            if !visible(&owner, gate.as_deref(), viewer, &self.call) {
                continue;
            }
            let from = if gate.is_some() { gated_since } else { since };
            if chg as u64 <= from {
                continue;
            }
            if deleted != 0 {
                // A station that never had it (from 0) needn't hear it's gone.
                if from > 0 {
                    let id: i64 = row.get("id").map_err(e)?;
                    out.push((chg as u64, Change::Gone(id as u64)));
                }
            } else {
                out.push((chg as u64, Change::Put(row_record(row).map_err(e)?)));
            }
        }
        Ok(Some(out))
    }

    /// Whether `viewer` may see record `id`.
    pub fn may_see(&self, id: u64, viewer: Option<&str>) -> R<bool> {
        Ok(self.get(id)?.is_some_and(|r| visible(&r.owner, r.to.as_deref(), viewer, &self.call)))
    }

    pub fn put_file(&self, id: u64, data: &[u8]) -> R<()> {
        self.db.execute("INSERT OR REPLACE INTO files(id,data) VALUES(?1,?2)", params![id as i64, data]).map(|_| ()).map_err(e)
    }

    pub fn file(&self, id: u64) -> R<Option<Vec<u8>>> {
        self.db.query_row("SELECT data FROM files WHERE id=?1", [id as i64], |r| r.get(0)).optional().map_err(e)
    }

    // ---- users ----

    fn row_user(r: &rusqlite::Row) -> rusqlite::Result<User> {
        Ok(User {
            call: r.get("call")?,
            email: r.get("email")?,
            status: r.get("status")?,
            requested: r.get("requested")?,
            approved: r.get("approved")?,
            last_login: r.get("last_login")?,
            bad_tries: r.get::<_, i64>("bad_tries")? as u32,
            locked_until: r.get("locked_until")?,
            secret: r.get("secret")?,
            last_step: r.get("last_step")?,
        })
    }

    pub fn user(&self, call: &str) -> R<Option<User>> {
        self.db.query_row("SELECT * FROM users WHERE call=?1", [call], Self::row_user).optional().map_err(e)
    }

    pub fn users(&self) -> R<Vec<User>> {
        let mut st = self.db.prepare("SELECT * FROM users ORDER BY status='pending' DESC, requested DESC").map_err(e)?;
        let v = st.query_map([], Self::row_user).map_err(e)?.collect::<Result<Vec<_>, _>>().map_err(e)?;
        Ok(v)
    }

    pub fn signup(&self, call: &str, email: &str, at: i64) -> R<()> {
        self.db
            .execute("INSERT INTO users(call,email,status,requested) VALUES(?1,?2,'pending',?3)", params![call, email.trim(), at])
            .map(|_| ())
            .map_err(e)
    }

    /// Approves a sign-up (or makes a new secret for an approved user). Returns the
    /// secret, to show as a QR code.
    pub fn approve(&self, call: &str) -> R<Vec<u8>> {
        self.user(call)?.ok_or("no such sign-up")?;
        let secret = crate::totp::new_secret();
        self.db
            .execute(
                "UPDATE users SET status='approved', approved=?1, secret=?2, last_step=0, bad_tries=0, locked_until=0 WHERE call=?3",
                params![now(), secret, call],
            )
            .map_err(e)?;
        Ok(secret)
    }

    pub fn revoke(&self, call: &str) -> R<()> {
        self.db.execute("UPDATE users SET status='revoked', secret=NULL WHERE call=?1", [call]).map(|_| ()).map_err(e)
    }

    pub fn remove_user(&self, call: &str) -> R<()> {
        self.db.execute("DELETE FROM users WHERE call=?1", [call]).map(|_| ()).map_err(e)
    }

    pub fn unlock(&self, call: &str) -> R<()> {
        self.db.execute("UPDATE users SET bad_tries=0, locked_until=0 WHERE call=?1", [call]).map(|_| ()).map_err(e)
    }

    pub fn login_ok(&self, call: &str, step: i64, at: i64) -> R<()> {
        self.db
            .execute("UPDATE users SET last_step=?1, last_login=?2, bad_tries=0, locked_until=0 WHERE call=?3", params![step, at, call])
            .map(|_| ())
            .map_err(e)
    }

    /// Counts a wrong code; locks the callsign after too many. True if now locked.
    pub fn login_bad(&self, call: &str, at: i64) -> R<bool> {
        let s = self.settings()?;
        let u = self.user(call)?.ok_or("no user")?;
        let tries = u.bad_tries + 1;
        let lock = if tries >= s.lock_tries.max(1) { at + s.lock_min as i64 * 60 } else { 0 };
        self.db
            .execute("UPDATE users SET bad_tries=?1, locked_until=?2 WHERE call=?3", params![if lock > 0 { 0 } else { tries }, lock, call])
            .map_err(e)?;
        Ok(lock > 0)
    }

    pub fn last_end(&self, call: &str) -> R<Option<i64>> {
        self.db.query_row("SELECT last_end FROM calls WHERE call=?1", [call], |r| r.get(0)).optional().map_err(e)
    }

    pub fn set_last_end(&self, call: &str, at: i64) -> R<()> {
        self.db
            .execute("INSERT INTO calls(call,last_end) VALUES(?1,?2) ON CONFLICT(call) DO UPDATE SET last_end=excluded.last_end", params![call, at])
            .map(|_| ())
            .map_err(e)
    }

    pub fn clear_wait(&self, call: &str) -> R<()> {
        self.db.execute("DELETE FROM calls WHERE call=?1", [call]).map(|_| ()).map_err(e)
    }

    // ---- session log ----

    pub fn session_start(&self, call: &str, at: i64) -> R<i64> {
        self.db.execute("INSERT INTO sessions(call,start,status) VALUES(?1,?2,'connected')", params![call, at]).map_err(e)?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn session_update(&self, id: i64, status: &str, bytes_in: usize, bytes_out: usize, air_s: f64, end: Option<i64>) -> R<()> {
        self.db
            .execute(
                "UPDATE sessions SET status=?1, bytes_in=?2, bytes_out=?3, air_s=?4, end=COALESCE(?5,end) WHERE id=?6",
                params![status, bytes_in as i64, bytes_out as i64, air_s, end, id],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn sessions(&self, limit: u32) -> R<Vec<SessionLog>> {
        let mut st = self.db.prepare("SELECT * FROM sessions ORDER BY id DESC LIMIT ?1").map_err(e)?;
        let v = st
            .query_map([limit], |r| {
                Ok(SessionLog {
                    id: r.get("id")?,
                    call: r.get("call")?,
                    start: r.get("start")?,
                    end: r.get("end")?,
                    status: r.get("status")?,
                    bytes_in: r.get("bytes_in")?,
                    bytes_out: r.get("bytes_out")?,
                    air_s: r.get("air_s")?,
                })
            })
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;
        Ok(v)
    }

    // ---- tidying ----

    /// Applies the sysop's expiry settings. Returns how many items were removed.
    pub fn expire(&self, at: i64) -> R<usize> {
        let s = self.settings()?.expiry;
        let mut gone = 0;
        let mut by = |tpl: u32, x: &Expiry, group: Option<&str>| -> R<()> {
            let list = self.list(tpl)?;
            match x {
                Expiry::Never => {}
                Expiry::Days { n } => {
                    for r in list.iter().filter(|r| at - r.created > *n as i64 * 86_400) {
                        self.delete(r.id)?;
                        gone += 1;
                    }
                }
                Expiry::Keep { n } => {
                    let mut counts: std::collections::HashMap<String, u32> = Default::default();
                    for r in &list {
                        let g = group.and_then(|k| r.fields.get(k)).map(|v| v.to_string()).unwrap_or_default();
                        let c = counts.entry(g).or_default();
                        *c += 1;
                        if *c > *n {
                            self.delete(r.id)?;
                            gone += 1;
                        }
                    }
                }
            }
            Ok(())
        };
        by(schema::T_BULLETIN, &s.bulletins, None)?;
        by(schema::T_POST, &s.posts, Some("board"))?;
        by(schema::T_MAIL, &s.mail, None)?;
        by(schema::T_FILE, &s.files, None)?;
        by(T_CALLER, &Expiry::Keep { n: s.callers_keep.max(1) }, None)?;
        let today = at.div_euclid(86_400);
        for r in self.list(schema::T_EVENT)? {
            let date = r.fields.get("date").and_then(|v| v.as_str()).unwrap_or("");
            let p: Vec<i64> = date.split('-').filter_map(|x| x.parse().ok()).collect();
            if p.len() == 3 && schema::days_from_civil(p[0], p[1] as u32, p[2] as u32) + s.events_after_days as i64 + 1 <= today {
                self.delete(r.id)?;
                gone += 1;
            }
        }
        // "Gone" markers older than a year are dropped; stations further behind than
        // that get a full copy on their next call.
        let old = at - 365 * 86_400;
        let max: Option<i64> = self.db.query_row("SELECT MAX(chg) FROM records WHERE deleted=1 AND gone_at < ?1", [old], |r| r.get(0)).map_err(e)?;
        if let Some(m) = max {
            self.db.execute("DELETE FROM records WHERE deleted=1 AND gone_at < ?1", [old]).map_err(e)?;
            set_meta(&self.db, "floor", &(m as u64 + 1).to_string())?;
        }
        Ok(gone)
    }
}

// =====================================================================================
// User station
// =====================================================================================

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct OutItem {
    pub local: u64,
    /// submit, delete, fetch, upload, signup
    pub kind: String,
    pub body: Value,
    /// waiting, sent, done, failed
    pub state: String,
    pub note: String,
    pub created: i64,
}

const USER_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS records(
  id INTEGER PRIMARY KEY, tpl INTEGER NOT NULL, owner TEXT NOT NULL, created INTEGER NOT NULL,
  gate TEXT, fields TEXT NOT NULL, got INTEGER NOT NULL, seen INTEGER NOT NULL DEFAULT 0,
  deleted INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS outbox(local INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL,
  body TEXT NOT NULL, state TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
";

/// A user station's copy of one BBS.
pub struct UserStore {
    db: Connection,
}

impl Templates for UserStore {
    fn template(&self, tpl: u32) -> Option<Template> {
        custom_template(&self.db, tpl)
    }
}

impl UserStore {
    pub fn open(path: &Path) -> R<Self> {
        let db = Connection::open(path).map_err(e)?;
        db.execute_batch(USER_SCHEMA).map_err(e)?;
        Ok(Self { db })
    }

    pub fn memory() -> R<Self> {
        let db = Connection::open_in_memory().map_err(e)?;
        db.execute_batch(USER_SCHEMA).map_err(e)?;
        Ok(Self { db })
    }

    pub fn meta(&self, k: &str) -> R<Option<String>> {
        get_meta(&self.db, k)
    }
    pub fn set_meta(&self, k: &str, v: &str) -> R<()> {
        set_meta(&self.db, k, v)
    }

    /// The last change number this copy holds.
    pub fn since(&self) -> R<u64> {
        Ok(self.meta("since")?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }
    pub fn set_since(&self, n: u64) -> R<()> {
        self.set_meta("since", &n.to_string())
    }

    /// Applies a batch of changes. Returns the custom tile types that are new here.
    pub fn apply(&self, reset: bool, items: &[Change], at: i64) -> R<Vec<Template>> {
        if reset {
            self.db.execute_batch("DELETE FROM records; DELETE FROM files;").map_err(e)?;
        }
        let mut new_tiles = vec![];
        for c in items {
            match c {
                Change::Put(r) => {
                    let existed: bool = self.db.query_row("SELECT COUNT(*) FROM records WHERE id=?1", [r.id as i64], |x| x.get::<_, i64>(0)).map_err(e)? > 0;
                    self.db
                        .execute(
                            "INSERT INTO records(id,tpl,owner,created,gate,fields,got) VALUES(?1,?2,?3,?4,?5,?6,?7)
                             ON CONFLICT(id) DO UPDATE SET tpl=excluded.tpl, owner=excluded.owner, created=excluded.created,
                             gate=excluded.gate, fields=excluded.fields, got=excluded.got, seen=0",
                            params![r.id as i64, r.tpl, r.owner, r.created, r.to, record_json(r), at],
                        )
                        .map_err(e)?;
                    if r.tpl == T_TEMPLATE && !existed {
                        if let Some(mut d) = r.def.clone() {
                            d.id = CUSTOM_BASE + r.id as u32;
                            new_tiles.push(d);
                        }
                    }
                }
                Change::Gone(id) => {
                    self.db.execute("DELETE FROM records WHERE id=?1", [*id as i64]).map_err(e)?;
                    self.db.execute("DELETE FROM files WHERE id=?1", [*id as i64]).map_err(e)?;
                }
            }
        }
        Ok(new_tiles)
    }

    /// Stores a record this station wrote, once the BBS has accepted it.
    pub fn put_own(&self, r: &Record, at: i64) -> R<()> {
        self.apply(false, &[Change::Put(r.clone())], at)?;
        self.db.execute("UPDATE records SET seen=1 WHERE id=?1", [r.id as i64]).map(|_| ()).map_err(e)
    }

    pub fn list(&self, tpl: u32) -> R<Vec<(Record, bool)>> {
        let mut st = self.db.prepare("SELECT * FROM records WHERE tpl=?1 ORDER BY created DESC, id DESC").map_err(e)?;
        let v = st
            .query_map([tpl], |r| Ok((row_record(r)?, r.get::<_, i64>("seen")? != 0)))
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;
        Ok(v)
    }

    pub fn get(&self, id: u64) -> R<Option<Record>> {
        self.db.query_row("SELECT * FROM records WHERE id=?1", [id as i64], row_record).optional().map_err(e)
    }

    pub fn mark_seen(&self, ids: &[u64]) -> R<()> {
        for id in ids {
            self.db.execute("UPDATE records SET seen=1 WHERE id=?1", [*id as i64]).map_err(e)?;
        }
        Ok(())
    }

    pub fn templates(&self) -> R<Vec<Template>> {
        let mut v = schema::builtins();
        for (r, _) in self.list(T_TEMPLATE)? {
            if let Some(t) = self.template(CUSTOM_BASE + r.id as u32) {
                v.push(t);
            }
        }
        Ok(v)
    }

    pub fn put_file(&self, id: u64, data: &[u8]) -> R<()> {
        self.db.execute("INSERT OR REPLACE INTO files(id,data) VALUES(?1,?2)", params![id as i64, data]).map(|_| ()).map_err(e)
    }
    pub fn file(&self, id: u64) -> R<Option<Vec<u8>>> {
        self.db.query_row("SELECT data FROM files WHERE id=?1", [id as i64], |r| r.get(0)).optional().map_err(e)
    }
    pub fn have_files(&self) -> R<Vec<u64>> {
        let mut st = self.db.prepare("SELECT id FROM files").map_err(e)?;
        let v = st.query_map([], |r| r.get::<_, i64>(0)).map_err(e)?.filter_map(|x| x.ok()).map(|x| x as u64).collect();
        Ok(v)
    }

    // ---- outbox: what was written offline, sent on the next call ----

    pub fn queue(&self, kind: &str, body: &Value) -> R<u64> {
        self.db
            .execute("INSERT INTO outbox(kind,body,state,created) VALUES(?1,?2,'waiting',?3)", params![kind, body.to_string(), now()])
            .map_err(e)?;
        Ok(self.db.last_insert_rowid() as u64)
    }

    pub fn outbox(&self) -> R<Vec<OutItem>> {
        let mut st = self.db.prepare("SELECT * FROM outbox ORDER BY local").map_err(e)?;
        let v = st
            .query_map([], |r| {
                let body: String = r.get("body")?;
                Ok(OutItem {
                    local: r.get::<_, i64>("local")? as u64,
                    kind: r.get("kind")?,
                    body: serde_json::from_str(&body).unwrap_or(Value::Null),
                    state: r.get("state")?,
                    note: r.get("note")?,
                    created: r.get("created")?,
                })
            })
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;
        Ok(v)
    }

    pub fn out_state(&self, local: u64, state: &str, note: &str) -> R<()> {
        self.db.execute("UPDATE outbox SET state=?1, note=?2 WHERE local=?3", params![state, note, local as i64]).map(|_| ()).map_err(e)
    }

    pub fn out_remove(&self, local: u64) -> R<()> {
        self.db.execute("DELETE FROM outbox WHERE local=?1", [local as i64]).map(|_| ()).map_err(e)
    }

    /// Items cut off by a lost session go back to waiting.
    pub fn out_requeue_sent(&self) -> R<()> {
        self.db.execute("UPDATE outbox SET state='waiting' WHERE state='sent'", []).map(|_| ()).map_err(e)
    }

    pub fn out_get(&self, local: u64) -> R<Option<OutItem>> {
        Ok(self.outbox()?.into_iter().find(|o| o.local == local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{T_BULLETIN, T_MAIL};

    fn rec(tpl: u32, owner: &str, to: Option<&str>, f: Value) -> Record {
        Record { id: 0, tpl, owner: owner.into(), created: now(), to: to.map(Into::into), fields: f.as_object().unwrap().clone(), def: None }
    }

    #[test]
    fn change_log_and_gating() {
        let b = BbsStore::memory("SIM9BB").unwrap();
        let h0 = b.head().unwrap();
        let (bul, _) = b.insert(&rec(T_BULLETIN, "SIM9BB", None, json!({"title": "Hi", "body": "Welcome"}))).unwrap();
        b.insert(&rec(T_MAIL, "SIM1AB", Some("SIM2CD"), json!({"to": "SIM2CD", "subject": "s", "body": "b"}))).unwrap();
        // A guest sees the BBS card and the bulletin, not the mail.
        let g = b.changes_since(0, None).unwrap().unwrap();
        assert_eq!(g.len(), 2);
        let m = b.changes_since(0, Some("SIM2CD")).unwrap().unwrap();
        assert_eq!(m.len(), 3);
        // Deleting shows as gone to a station that had it, not to a new one.
        b.delete(bul).unwrap();
        let since = b.changes_since(h0 + 2, Some("SIM2CD")).unwrap().unwrap();
        assert!(matches!(since.last().unwrap().1, Change::Gone(id) if id == bul));
        assert_eq!(b.changes_since(0, None).unwrap().unwrap().len(), 1);
    }

    #[test]
    fn keep_newest_per_board() {
        let b = BbsStore::memory("SIM9BB").unwrap();
        let mut s = b.settings().unwrap();
        s.expiry.posts = Expiry::Keep { n: 2 };
        b.save_settings(&s).unwrap();
        let (board, _) = b.insert(&rec(schema::T_BOARD, "SIM9BB", None, json!({"name": "General"}))).unwrap();
        for i in 0..4 {
            b.insert(&rec(schema::T_POST, "SIM1AB", None, json!({"board": board, "subject": format!("p{i}"), "body": "x"}))).unwrap();
        }
        assert_eq!(b.expire(now()).unwrap(), 2);
        assert_eq!(b.list(schema::T_POST).unwrap().len(), 2);
    }
}
