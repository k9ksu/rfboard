//! Practice data: a BBS that already has bulletins, boards, posts, a calendar, files,
//! a custom tile and a few practice members, so every tile has something in it the
//! first time RFBOARD opens. Practice callsigns start with SIM, like RFCHAT's.

use crate::proto::Record;
use crate::schema::{Column, Field, Kind, Template, T_BOARD, T_BULLETIN, T_CALLER, T_EVENT, T_FILE, T_MAIL, T_POST, T_TEMPLATE};
use crate::store::{now, BbsStore, R};
use serde_json::{json, Value};

pub const BBS_CALL: &str = "SIM9BBS";
pub const MEMBERS: [&str; 4] = ["SIM1AB", "SIM2CD", "SIM3EF", "SIM4GH"];

fn rec(tpl: u32, owner: &str, to: Option<&str>, ago_min: i64, f: Value) -> Record {
    Record { id: 0, tpl, owner: owner.into(), created: now() - ago_min * 60, to: to.map(Into::into), fields: f.as_object().cloned().unwrap_or_default(), def: None }
}

fn day(offset: i64) -> String {
    crate::schema::date_string(now().div_euclid(86_400) + offset - 18_262)
}

/// Fills an empty BBS with practice content. Does nothing if it has any.
pub fn seed(b: &BbsStore) -> R<bool> {
    if !b.list(T_BULLETIN)?.is_empty() || !b.list(T_BOARD)?.is_empty() {
        return Ok(false);
    }
    let sys = b.call.clone();
    let mut s = b.settings()?;
    s.name = "Practice Board".into();
    s.location = "Simulator, EN52".into();
    s.welcome = "Welcome to the practice board. Everything here is made up, so try anything: post, mail a SIM station, fill in the check-in tile, upload a file. Every byte you send counts against the clock, just like on the air.".into();
    b.save_settings(&s)?;

    for (i, call) in MEMBERS.iter().enumerate() {
        b.signup(call, &format!("{}@example.com", call.to_lowercase()), now() - 86_400 * (30 - i as i64))?;
        b.approve(call)?;
    }
    b.signup("SIM5JK", "sim5jk@example.com", now() - 3600)?;

    b.insert(&rec(T_BULLETIN, &sys, None, 60 * 24 * 3, json!({"title": "Winter Field Day plans", "body": "WFD is the last full weekend of January. We'll run two stations from the county EOC. Sign up on the Events board or mail the sysop."})))?;
    b.insert(&rec(T_BULLETIN, &sys, None, 60 * 30, json!({"title": "Board etiquette", "body": "Keep posts short. Read before you post. Mail goes only to the person you send it to, but remember that anyone with a radio can hear it."})))?;
    b.insert(&rec(T_BULLETIN, &sys, None, 90, json!({"title": "Repeater outage", "body": "The 147.090 machine is off the air for a feedline repair. Use the HF net until further notice."})))?;

    let general = b.insert(&rec(T_BOARD, &sys, None, 60 * 24 * 30, json!({"name": "General", "about": "Anything ham radio"})))?.0;
    let swap = b.insert(&rec(T_BOARD, &sys, None, 60 * 24 * 30, json!({"name": "Swap and shop", "about": "Buy, sell, trade"})))?.0;
    let emcomm = b.insert(&rec(T_BOARD, &sys, None, 60 * 24 * 30, json!({"name": "EmComm", "about": "ARES, drills, served agencies"})))?.0;
    let tech = b.insert(&rec(T_BOARD, &sys, None, 60 * 24 * 30, json!({"name": "Tech talk", "about": "Antennas, rigs, software"})))?.0;

    let posts = [
        (general, "SIM1AB", 60 * 26, "New antenna up", "Finally got the 40 m dipole up at 35 feet. NVIS is working great to the north end of the county.", None),
        (general, "SIM3EF", 60 * 20, "Re: New antenna up", "Nice! What did you use for the center insulator?", Some(0usize)),
        (swap, "SIM2CD", 60 * 50, "FS: 100 Ah LiFePO4", "Used two seasons, holds charge fine. $250 or trade for a good SWR meter.", None),
        (swap, "SIM4GH", 60 * 10, "WTB: 9:1 unun", "Looking for a 9:1 unun for an end-fed. Local pickup preferred.", None),
        (emcomm, "SIM2CD", 60 * 72, "Drill debrief", "Thanks to all 11 stations on Saturday. Traffic passed in 38 minutes. Next time we'll pre-stage the forms.", None),
        (emcomm, "SIM1AB", 60 * 5, "Shelter kit list", "Posting the shelter go-kit list to Files tonight. Please check yours against it.", None),
        (tech, "SIM3EF", 60 * 15, "Data2G settings", "Running 500 Hz, CAT PTT, never VOX. Decodes down to about -6 dB here on 40 m.", None),
    ];
    let mut ids = vec![];
    for (board, who, ago, subject, body, reply) in posts {
        let mut f = json!({"board": board, "subject": subject, "body": body});
        if let Some(i) = reply {
            f["reply_to"] = json!(ids[i]);
        }
        ids.push(b.insert(&rec(T_POST, who, None, ago, f))?.0);
    }

    b.insert(&rec(T_MAIL, "SIM2CD", Some("SIM1AB"), 300, json!({"to": "SIM1AB", "subject": "Battery", "body": "Still interested in the LiFePO4? I can bring it to the meeting."})))?;
    b.insert(&rec(T_MAIL, "SIM1AB", Some("SIM2CD"), 240, json!({"to": "SIM2CD", "subject": "Re: Battery", "body": "Yes please. Cash or the SWR meter, your pick."})))?;

    let events = [
        (1, "19:30", 60, "Net", "County ARES net", "3.940 MHz LSB, net control SIM2CD"),
        (3, "09:00", 120, "Drill", "Shelter comms drill", "Bring your go-kit"),
        (6, "19:00", 90, "Meeting", "Club meeting", "Fire station 2"),
        (8, "19:30", 60, "Net", "County ARES net", "3.940 MHz LSB"),
        (12, "18:00", 0, "Class", "Tech license class", "Week 3 of 6"),
    ];
    for (d, time, min, kind, title, details) in events {
        let mut f = json!({"date": day(d), "time": time, "kind": kind, "title": title, "details": details});
        if min > 0 {
            f["minutes"] = json!(min);
        }
        b.insert(&rec(T_EVENT, &sys, None, 60 * 24, f))?;
    }

    let files: [(&str, &str, &str, &str); 2] = [
        ("SIM1AB", "net-preamble.txt", "Net control preamble", "This is SIM2CD, net control for the County ARES net. This is a directed net. Stations with emergency or priority traffic call now.\n"),
        (BBS_CALL, "frequencies.txt", "Local frequencies", "3.940 LSB  County ARES HF net\n7.238 LSB  State net\n147.090 +  County repeater (PL 103.5)\n"),
    ];
    for (who, name, about, content) in files {
        let (id, _) = b.insert(&rec(T_FILE, who, None, 60 * 40, json!({"name": name, "about": about, "size": content.len()})))?;
        b.put_file(id, content.as_bytes())?;
    }

    let checkin = Template {
        id: 0,
        name: "Weekly check-in".into(),
        column: Column::Narrow,
        fields: vec![
            Field { key: "f0".into(), label: "Power".into(), kind: Kind::Choice { options: vec!["Grid".into(), "Generator".into(), "Battery".into(), "Solar".into()] }, optional: false },
            Field { key: "f1".into(), label: "Ready to deploy".into(), kind: Kind::Bool, optional: false },
            Field { key: "f2".into(), label: "Notes".into(), kind: Kind::Text { long: false }, optional: true },
        ],
        users_post: true,
        to_sysop: true,
        builtin: false,
    };
    b.insert(&Record { id: 0, tpl: T_TEMPLATE, owner: sys.clone(), created: now() - 86_400 * 2, to: None, fields: Default::default(), def: Some(checkin) })?;

    for (i, call) in ["SIM3EF", "SIM1AB", "SIM2CD", "SIM4GH"].iter().enumerate() {
        b.insert(&rec(T_CALLER, call, None, 60 * (4 + i as i64 * 7), json!({"call": call})))?;
    }
    Ok(true)
}

/// The welcome mail the BBS leaves for a newly approved member.
pub fn welcome_mail(b: &BbsStore, call: &str) -> R<()> {
    let name = b.settings()?.name;
    b.insert(&Record {
        id: 0,
        tpl: T_MAIL,
        owner: b.call.clone(),
        created: now(),
        to: Some(call.into()),
        fields: json!({"to": call, "subject": format!("Welcome to {name}"), "body": "Your account is approved. Log in with the 6-digit code from your authenticator app. 73, the sysop"}).as_object().cloned().unwrap(),
        def: None,
    })?;
    Ok(())
}
