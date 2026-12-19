//! Tiles and their forms: templates, fields and records. PROTOCOL.md, "Records".
//!
//! In plain terms: every piece of BBS content (a bulletin, a mail, a calendar event)
//! is a filled-in form. Both stations already hold the blank form, called a template,
//! so only the answers cross the air, each packed into as few bits as it needs. A
//! choice from six options is 3 bits, a time of day 11 bits, a date about 15 bits.
//!
//! Built-in templates ship in the app with fixed numbers that never change meaning.
//! A template the sysop designs is itself a record, sent once; its number is 32 plus
//! that record's id, which the BBS never reuses.

use crate::bits::{bits_for, get_call, put_call, BitReader, BitWriter, R};
use crate::text::{get_text, put_text};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const T_BBS_INFO: u32 = 1;
pub const T_BULLETIN: u32 = 2;
pub const T_BOARD: u32 = 3;
pub const T_POST: u32 = 4;
pub const T_MAIL: u32 = 5;
pub const T_EVENT: u32 = 6;
pub const T_FILE: u32 = 7;
pub const T_CALLER: u32 = 8;
pub const T_TEMPLATE: u32 = 9;
/// Custom templates are numbered from here: CUSTOM_BASE + the template record's id.
pub const CUSTOM_BASE: u32 = 32;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    /// Free text (compressed). `long` is a hint for the form: a box, not a line.
    Text { #[serde(default)] long: bool },
    /// A whole number from min to max.
    Int { min: i64, max: i64 },
    /// One of a fixed list.
    Choice { options: Vec<String> },
    /// A calendar date, "YYYY-MM-DD".
    Date,
    /// A time of day, "HH:MM".
    Time,
    Call,
    Bool,
    /// Another record of template `tpl`, by id.
    Ref { tpl: u32 },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub kind: Kind,
    #[serde(default)]
    pub optional: bool,
}

/// Where a tile prefers to sit. The user can still put it anywhere.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Narrow,
    Wide,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Template {
    pub id: u32,
    pub name: String,
    pub column: Column,
    pub fields: Vec<Field>,
    /// True: any approved user may fill it in. False: the sysop only.
    pub users_post: bool,
    /// True: what users send is shown only to them and the sysop (a check-in form).
    pub to_sysop: bool,
    #[serde(default)]
    pub builtin: bool,
}

fn f(key: &str, label: &str, kind: Kind, optional: bool) -> Field {
    Field { key: key.into(), label: label.into(), kind, optional }
}
fn text(long: bool) -> Kind {
    Kind::Text { long }
}

pub const EVENT_KINDS: [&str; 6] = ["Net", "Meeting", "Drill", "Contest", "Class", "Other"];

/// The built-in templates. Numbers and field order are frozen: new fields go only at
/// the end, as optional, so older versions still read the rest.
pub fn builtins() -> Vec<Template> {
    let t = |id, name: &str, column, users_post, fields| Template { id, name: name.into(), column, fields, users_post, to_sysop: false, builtin: true };
    vec![
        t(T_BBS_INFO, "BBS", Column::Narrow, false, vec![
            f("name", "BBS name", text(false), false),
            f("sysop", "Sysop", Kind::Call, false),
            f("location", "Location", text(false), true),
            f("welcome", "Welcome", text(true), false),
            f("session_min", "Session limit (minutes)", Kind::Int { min: 1, max: 240 }, false),
            f("wait_min", "Wait between sessions (minutes)", Kind::Int { min: 0, max: 1440 }, false),
            f("wide", "Wide bandwidth allowed", Kind::Bool, false),
        ]),
        t(T_BULLETIN, "Bulletins", Column::Wide, false, vec![f("title", "Title", text(false), false), f("body", "Bulletin", text(true), false)]),
        t(T_BOARD, "Board", Column::Wide, false, vec![f("name", "Board name", text(false), false), f("about", "About", text(false), true)]),
        t(T_POST, "Message boards", Column::Wide, true, vec![
            f("board", "Board", Kind::Ref { tpl: T_BOARD }, false),
            f("subject", "Subject", text(false), false),
            f("body", "Message", text(true), false),
            f("reply_to", "Reply to", Kind::Ref { tpl: T_POST }, true),
        ]),
        t(T_MAIL, "Mailbox", Column::Wide, true, vec![
            f("to", "To", Kind::Call, false),
            f("subject", "Subject", text(false), false),
            f("body", "Message", text(true), false),
            f("reply_to", "Reply to", Kind::Ref { tpl: T_MAIL }, true),
        ]),
        t(T_EVENT, "Calendar", Column::Narrow, true, vec![
            f("date", "Date", Kind::Date, false),
            f("time", "Time (local)", Kind::Time, true),
            f("minutes", "Length (minutes)", Kind::Int { min: 0, max: 1440 }, true),
            f("kind", "Kind", Kind::Choice { options: EVENT_KINDS.iter().map(|s| s.to_string()).collect() }, false),
            f("title", "Title", text(false), false),
            f("details", "Details", text(true), true),
        ]),
        t(T_FILE, "Files", Column::Wide, true, vec![
            f("name", "File name", text(false), false),
            f("about", "About", text(false), true),
            f("size", "Size (bytes)", Kind::Int { min: 0, max: 1 << 30 }, false),
        ]),
        t(T_CALLER, "Last callers", Column::Narrow, false, vec![f("call", "Callsign", Kind::Call, false)]),
    ]
}

pub fn builtin(id: u32) -> Option<Template> {
    builtins().into_iter().find(|t| t.id == id)
}

// ---- values ----

const EPOCH_DAYS: i64 = 18_262; // 2020-01-01 as days since 1970-01-01

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parse_date(s: &str) -> R<i64> {
    let p: Vec<&str> = s.trim().split('-').collect();
    if p.len() != 3 {
        return Err(format!("'{s}' is not a date (YYYY-MM-DD)"));
    }
    let y: i64 = p[0].parse().map_err(|_| "bad year")?;
    let m: u32 = p[1].parse().map_err(|_| "bad month")?;
    let d: u32 = p[2].parse().map_err(|_| "bad day")?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(2020..=2200).contains(&y) {
        return Err(format!("'{s}' is not a date this BBS can send (2020 or later)"));
    }
    Ok(days_from_civil(y, m, d) - EPOCH_DAYS)
}

pub fn date_string(days_since_2020: i64) -> String {
    let (y, m, d) = civil_from_days(days_since_2020 + EPOCH_DAYS);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_time(s: &str) -> R<u64> {
    let (h, m) = s.trim().split_once(':').ok_or(format!("'{s}' is not a time (HH:MM)"))?;
    let h: u64 = h.parse().map_err(|_| "bad hour")?;
    let m: u64 = m.parse().map_err(|_| "bad minute")?;
    if h > 23 || m > 59 {
        return Err(format!("'{s}' is not a time"));
    }
    Ok(h * 60 + m)
}

fn int_bits(min: i64, max: i64) -> Option<u32> {
    let span = (max - min) as u64 + 1;
    (span <= 1 << 16).then(|| bits_for(span))
}

fn missing(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
}

/// Packs one field's value.
fn put_value(w: &mut BitWriter, k: &Kind, v: &Value, label: &str) -> R<()> {
    match k {
        Kind::Text { .. } => put_text(w, v.as_str().unwrap_or("")),
        Kind::Int { min, max } => {
            let n = v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).ok_or(format!("{label}: not a number"))?;
            if n < *min || n > *max {
                return Err(format!("{label}: must be {min} to {max}"));
            }
            match int_bits(*min, *max) {
                Some(b) => w.bits((n - min) as u64, b),
                None => w.uvar((n - min) as u64),
            }
        }
        Kind::Choice { options } => {
            let s = v.as_str().unwrap_or("");
            let i = options.iter().position(|o| o == s).or_else(|| v.as_u64().map(|i| i as usize)).filter(|&i| i < options.len()).ok_or(format!("{label}: pick one of the choices"))?;
            w.bits(i as u64, bits_for(options.len() as u64));
        }
        Kind::Date => w.uvar(parse_date(v.as_str().unwrap_or(""))? as u64),
        Kind::Time => w.bits(parse_time(v.as_str().unwrap_or(""))?, 11),
        Kind::Call => put_call(w, &crate::call::norm(v.as_str().unwrap_or(""))).map_err(|e| format!("{label}: {e}"))?,
        Kind::Bool => w.bit(v.as_bool().unwrap_or(false)),
        Kind::Ref { .. } => w.uvar(v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).ok_or(format!("{label}: nothing picked"))?),
    }
    Ok(())
}

fn get_value(r: &mut BitReader, k: &Kind) -> R<Value> {
    Ok(match k {
        Kind::Text { .. } => json!(get_text(r)?),
        Kind::Int { min, max } => {
            let raw = match int_bits(*min, *max) {
                Some(b) => r.bits(b)?,
                None => r.uvar()?,
            };
            json!(min + raw as i64)
        }
        Kind::Choice { options } => {
            let i = r.bits(bits_for(options.len() as u64))? as usize;
            json!(options.get(i).cloned().unwrap_or_else(|| format!("#{i}")))
        }
        Kind::Date => json!(date_string(r.uvar()? as i64)),
        Kind::Time => {
            let m = r.bits(11)?;
            json!(format!("{:02}:{:02}", m / 60, m % 60))
        }
        Kind::Call => json!(get_call(r)?),
        Kind::Bool => json!(r.bit()?),
        Kind::Ref { .. } => json!(r.uvar()?),
    })
}

/// Packs a form's answers in field order. An optional field costs one bit when empty.
pub fn put_fields(w: &mut BitWriter, t: &Template, vals: &Map<String, Value>) -> R<()> {
    for fd in &t.fields {
        let v = vals.get(&fd.key).cloned().unwrap_or(Value::Null);
        if fd.optional {
            let present = !missing(&v);
            w.bit(present);
            if !present {
                continue;
            }
        } else if missing(&v) && !matches!(fd.kind, Kind::Bool | Kind::Text { .. }) {
            return Err(format!("{} is needed", fd.label));
        }
        put_value(w, &fd.kind, &v, &fd.label)?;
    }
    Ok(())
}

pub fn get_fields(r: &mut BitReader, t: &Template) -> R<Map<String, Value>> {
    let mut m = Map::new();
    for fd in &t.fields {
        if fd.optional && !r.bit()? {
            continue;
        }
        m.insert(fd.key.clone(), get_value(r, &fd.kind)?);
    }
    Ok(m)
}

/// Checks a form's answers without keeping the bytes.
pub fn check(t: &Template, vals: &Map<String, Value>) -> R<()> {
    put_fields(&mut BitWriter::new(), t, vals)
}

// ---- custom templates on air ----

fn kind_code(k: &Kind) -> u64 {
    match k {
        Kind::Text { .. } => 0,
        Kind::Int { .. } => 1,
        Kind::Choice { .. } => 2,
        Kind::Date => 3,
        Kind::Time => 4,
        Kind::Call => 5,
        Kind::Bool => 6,
        Kind::Ref { .. } => 7,
    }
}

/// A custom template's definition, as the fields of its T_TEMPLATE record.
pub fn put_template(w: &mut BitWriter, t: &Template) -> R<()> {
    if t.fields.is_empty() || t.fields.len() > 32 {
        return Err("a tile needs 1 to 32 fields".into());
    }
    put_text(w, &t.name);
    w.bit(t.column == Column::Wide);
    w.bit(t.users_post);
    w.bit(t.to_sysop);
    w.uvar(t.fields.len() as u64 - 1);
    for fd in &t.fields {
        put_text(w, &fd.label);
        w.bit(fd.optional);
        w.bits(kind_code(&fd.kind), 4);
        match &fd.kind {
            Kind::Text { long } => w.bit(*long),
            Kind::Int { min, max } => {
                if max < min {
                    return Err(format!("{}: the largest number is below the smallest", fd.label));
                }
                w.svar(*min);
                w.uvar((max - min) as u64);
            }
            Kind::Choice { options } => {
                if options.len() < 2 || options.len() > 64 {
                    return Err(format!("{}: give 2 to 64 choices", fd.label));
                }
                w.uvar(options.len() as u64 - 2);
                for o in options {
                    put_text(w, o);
                }
            }
            Kind::Ref { tpl } => w.uvar(*tpl as u64),
            _ => {}
        }
    }
    Ok(())
}

pub fn get_template(r: &mut BitReader, id: u32) -> R<Template> {
    let name = get_text(r)?;
    let column = if r.bit()? { Column::Wide } else { Column::Narrow };
    let users_post = r.bit()?;
    let to_sysop = r.bit()?;
    let n = r.uvar()? as usize + 1;
    if n > 32 {
        return Err("too many fields".into());
    }
    let mut fields = vec![];
    for i in 0..n {
        let label = get_text(r)?;
        let optional = r.bit()?;
        let kind = match r.bits(4)? {
            0 => Kind::Text { long: r.bit()? },
            1 => {
                let min = r.svar()?;
                Kind::Int { min, max: min + r.uvar()? as i64 }
            }
            2 => {
                let k = r.uvar()? as usize + 2;
                Kind::Choice { options: (0..k).map(|_| get_text(r)).collect::<R<_>>()? }
            }
            3 => Kind::Date,
            4 => Kind::Time,
            5 => Kind::Call,
            6 => Kind::Bool,
            7 => Kind::Ref { tpl: r.uvar()? as u32 },
            c => return Err(format!("field kind {c} is from a newer version")),
        };
        fields.push(Field { key: format!("f{i}"), label, kind, optional });
    }
    Ok(Template { id, name, column, fields, users_post, to_sysop, builtin: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_is_small() {
        let t = builtin(T_EVENT).unwrap();
        let v = json!({"date": "2026-12-21", "time": "19:30", "kind": "Net", "title": "Sunday night net"});
        let mut w = BitWriter::new();
        put_fields(&mut w, &t, v.as_object().unwrap()).unwrap();
        let bits = w.len_bits();
        let b = w.finish();
        let back = get_fields(&mut BitReader::new(&b), &t).unwrap();
        assert_eq!(back["date"], "2026-12-21");
        assert_eq!(back["time"], "19:30");
        assert_eq!(back["kind"], "Net");
        assert_eq!(back["title"], "Sunday night net");
        assert!(!back.contains_key("minutes"));
        // date 15 + time 1+11 + minutes 1 + kind 3 + title ~ + details 1
        assert!(b.len() <= 18, "{} bytes ({bits} bits)", b.len());
    }

    #[test]
    fn custom_template_round_trip() {
        let t = Template {
            id: 40,
            name: "Weekly check-in".into(),
            column: Column::Narrow,
            fields: vec![
                Field { key: "f0".into(), label: "Power".into(), kind: Kind::Choice { options: vec!["Grid".into(), "Battery".into(), "Solar".into()] }, optional: false },
                Field { key: "f1".into(), label: "Watts".into(), kind: Kind::Int { min: 1, max: 1500 }, optional: true },
                Field { key: "f2".into(), label: "Notes".into(), kind: Kind::Text { long: true }, optional: true },
            ],
            users_post: true,
            to_sysop: true,
            builtin: false,
        };
        let mut w = BitWriter::new();
        put_template(&mut w, &t).unwrap();
        let b = w.finish();
        assert_eq!(get_template(&mut BitReader::new(&b), 40).unwrap(), t);
    }

    #[test]
    fn dates() {
        assert_eq!(date_string(parse_date("2026-12-19").unwrap()), "2026-12-19");
        assert!(parse_date("2019-12-31").is_err());
    }
}
