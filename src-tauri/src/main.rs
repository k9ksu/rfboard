// RFBOARD desktop shell, evaluation build: the BBS (sysop) and a user station run
// side by side on one computer, joined by a simulated Data2G ARQ link. No radio.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rfboard_core::eval::Eval;
use rfboard_core::link::{block_bytes, Channel, Cond};
use rfboard_core::proto::{self, Msg, Record, Templates};
use rfboard_core::schema::{self, Template, T_TEMPLATE};
use rfboard_core::store::{now, BbsSettings, BbsStore, UserStore};
use rfboard_core::{sim, totp};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

struct AppState {
    dir: PathBuf,
    eval: Arc<Mutex<Eval>>,
}

type Res = Result<Value, String>;

fn version() -> Value {
    json!({"version": rfboard_core::VERSION, "commit": rfboard_core::COMMIT, "date": rfboard_core::BUILD_DATE})
}

fn open_eval(dir: &std::path::Path, user_call: &str) -> Result<Eval, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let bbs = BbsStore::open(&dir.join("bbs.db"), sim::BBS_CALL)?;
    sim::seed(&bbs)?;
    let user = UserStore::open(&dir.join(format!("user-{}.db", sim::BBS_CALL)))?;
    let call = if user_call.is_empty() { user.meta("my_call")?.unwrap_or_default() } else { user_call.to_string() };
    let mut e = Eval::new(bbs, user, &call);
    if let Some(s) = e.user.meta("link")?.and_then(|v| serde_json::from_str::<Value>(&v).ok()) {
        e.cond = serde_json::from_value(s["cond"].clone()).unwrap_or(Cond::Fair);
        e.want_wide = s["wide"].as_bool().unwrap_or(false);
        e.speed = s["speed"].as_f64().unwrap_or(1.0).clamp(1.0, 50.0);
    }
    Ok(e)
}

fn records_json(list: Vec<(Record, bool)>) -> Value {
    Value::Array(list.into_iter().map(|(r, seen)| {
        let mut v = serde_json::to_value(&r).unwrap();
        v["seen"] = json!(seen);
        v
    }).collect())
}

fn user_snapshot(e: &Eval) -> Res {
    let u = &e.user;
    let templates = u.templates()?;
    let mut recs = Map::new();
    for t in &templates {
        recs.insert(t.id.to_string(), records_json(u.list(t.id)?));
    }
    recs.insert(T_TEMPLATE.to_string(), records_json(u.list(T_TEMPLATE)?));
    Ok(json!({
        "version": version(),
        "call": e.user_call,
        "bbs_call": e.bbs.call,
        "since": u.since()?,
        "templates": templates,
        "records": recs,
        "outbox": u.outbox()?,
        "files": u.have_files()?,
        "layout": u.meta("layout")?.and_then(|v| serde_json::from_str::<Value>(&v).ok()),
        "tiles_offered": u.meta("tiles_offered")?.and_then(|v| serde_json::from_str::<Value>(&v).ok()).unwrap_or(json!([])),
        "link": {"cond": e.cond, "wide": e.want_wide, "speed": e.speed},
        "call_status": e.status(),
        "connected": e.connected(),
        "log": e.log.iter().take(200).collect::<Vec<_>>(),
    }))
}

fn bbs_snapshot(e: &Eval) -> Res {
    let b = &e.bbs;
    let templates = b.templates()?;
    let mut recs = Map::new();
    for t in &templates {
        recs.insert(t.id.to_string(), serde_json::to_value(b.list(t.id)?).unwrap());
    }
    recs.insert(T_TEMPLATE.to_string(), serde_json::to_value(b.list(T_TEMPLATE)?).unwrap());
    let users: Vec<Value> = b.users()?.into_iter().map(|u| {
        let wait = b.last_end(&u.call).ok().flatten();
        let mut v = serde_json::to_value(&u).unwrap();
        v["last_end"] = json!(wait);
        v
    }).collect();
    Ok(json!({
        "version": version(),
        "call": b.call,
        "head": b.head()?,
        "settings": b.settings()?,
        "templates": templates,
        "records": recs,
        "users": users,
        "sessions": b.sessions(40)?,
        "call_status": e.status(),
        "connected": e.connected(),
        "log": e.log.iter().take(300).collect::<Vec<_>>(),
        "now": now(),
    }))
}

fn arg<'a>(a: &'a Value, k: &str) -> &'a Value {
    a.get(k).unwrap_or(&Value::Null)
}
fn s_arg(a: &Value, k: &str) -> String {
    arg(a, k).as_str().unwrap_or("").to_string()
}
fn id_arg(a: &Value) -> Result<u64, String> {
    arg(a, "id").as_u64().ok_or_else(|| "no id".into())
}

/// Bytes and seconds a form would take on the air, as the user writes it.
fn estimate(e: &Eval, a: &Value) -> Res {
    let tpl = arg(a, "tpl").as_u64().unwrap_or(0) as u32;
    let fields = arg(a, "fields").as_object().cloned().unwrap_or_default();
    let rec = Record { id: 0, tpl, owner: if e.user_call.is_empty() { "N0CALL".into() } else { e.user_call.clone() }, created: now(), to: None, fields, def: None };
    let m = Msg::Submit { local: 1, rec };
    let (bytes, err) = match proto::encode(&m, &e.user) {
        Ok(b) => (b.len(), Value::Null),
        Err(x) => (0, json!(x)),
    };
    let wide = e.want_wide && e.bbs.settings().map(|s| s.wide).unwrap_or(false);
    let ch = Channel::connect(wide, e.cond);
    let blocks = bytes.div_ceil(block_bytes(wide, e.cond));
    Ok(json!({"bytes": bytes, "blocks": blocks, "seconds": ch.burst_s(bytes), "error": err}))
}

fn user_act(app: &AppHandle, st: &AppState, action: &str, a: &Value) -> Res {
    let mut e = st.eval.lock().unwrap();
    match action {
        "snapshot" => return user_snapshot(&e),
        "estimate" => return estimate(&e, a),
        "set_call" => {
            if e.connected() {
                return Err("Disconnect first.".into());
            }
            let c = rfboard_core::call::norm(&s_arg(a, "call"));
            if !rfboard_core::call::is_call(&c) {
                return Err(format!("'{c}' doesn't look like a callsign."));
            }
            if c != e.user_call && !e.user_call.is_empty() {
                // Another operator: start a fresh copy of the BBS for them.
                let path = st.dir.join(format!("user-{}.db", sim::BBS_CALL));
                drop(std::mem::replace(&mut e.user, UserStore::memory()?));
                let _ = std::fs::remove_file(&path);
                e.user = UserStore::open(&path)?;
            }
            e.user.set_meta("my_call", &c)?;
            e.user_call = c;
        }
        "set_link" => {
            e.cond = serde_json::from_value(arg(a, "cond").clone()).unwrap_or(Cond::Fair);
            e.want_wide = arg(a, "wide").as_bool().unwrap_or(false);
            e.speed = arg(a, "speed").as_f64().unwrap_or(1.0).clamp(1.0, 50.0);
            let v = json!({"cond": e.cond, "wide": e.want_wide, "speed": e.speed});
            e.user.set_meta("link", &v.to_string())?;
        }
        "connect" => {
            if e.user_call.is_empty() {
                return Err("Set your callsign first.".into());
            }
            let code = s_arg(a, "code").chars().filter(|c| c.is_ascii_digit()).collect::<String>();
            let code = if code.is_empty() { None } else { Some(code.parse::<u32>().map_err(|_| "bad code")?) };
            if code.is_some_and(|c| c > 999_999) {
                return Err("The code is 6 digits.".into());
            }
            let email = s_arg(a, "email");
            e.connect(code, (!email.trim().is_empty()).then_some(email.trim()))?;
        }
        "disconnect" => e.disconnect()?,
        "abort" => e.abort(),
        "queue" => {
            let kind = s_arg(a, "kind");
            let body = arg(a, "body").clone();
            if kind == "submit" {
                let tpl = body["tpl"].as_u64().unwrap_or(0) as u32;
                let t = e.user.template(tpl).ok_or("unknown tile")?;
                schema::check(&t, body["fields"].as_object().ok_or("no fields")?)?;
            }
            e.user.queue(&kind, &body)?;
            e.flush_user()?;
        }
        "unqueue" => e.user.out_remove(arg(a, "local").as_u64().unwrap_or(0))?,
        "retry" => e.user.out_state(arg(a, "local").as_u64().unwrap_or(0), "waiting", "")?,
        "save_layout" => e.user.set_meta("layout", &arg(a, "layout").to_string())?,
        "tiles_offered" => e.user.set_meta("tiles_offered", &arg(a, "ids").to_string())?,
        "mark_seen" => {
            let ids: Vec<u64> = arg(a, "ids").as_array().map(|v| v.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
            e.user.mark_seen(&ids)?;
        }
        "upload" => {
            let Some(path) = app.dialog().file().set_title("Upload a file to the BBS").blocking_pick_file() else { return Ok(json!(null)) };
            let path = path.into_path().map_err(|x| x.to_string())?;
            let data = std::fs::read(&path).map_err(|x| x.to_string())?;
            let max = e.bbs.settings()?.max_upload as usize;
            if data.len() > max {
                return Err(format!("That file is {} bytes; this BBS takes up to {max}. At {} bytes a block it would take a long time on the air anyway.", data.len(), block_bytes(false, e.cond)));
            }
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
            e.user.queue("upload", &json!({"name": name, "about": s_arg(a, "about"), "private": arg(a, "private").as_bool().unwrap_or(false), "data": data}))?;
            e.flush_user()?;
        }
        "save_file" => {
            let id = id_arg(a)?;
            let data = e.user.file(id)?.ok_or("Not downloaded yet.")?;
            let name = e.user.get(id)?.and_then(|r| r.fields.get("name").and_then(|v| v.as_str()).map(String::from)).unwrap_or_else(|| "file".into());
            drop(e);
            if let Some(p) = app.dialog().file().set_file_name(&name).blocking_save_file() {
                std::fs::write(p.into_path().map_err(|x| x.to_string())?, data).map_err(|x| x.to_string())?;
            }
            return Ok(json!(null));
        }
        "reset_copy" => {
            if e.connected() {
                return Err("Disconnect first.".into());
            }
            let path = st.dir.join(format!("user-{}.db", sim::BBS_CALL));
            let call = e.user_call.clone();
            drop(std::mem::replace(&mut e.user, UserStore::memory()?));
            let _ = std::fs::remove_file(&path);
            e.user = UserStore::open(&path)?;
            e.user.set_meta("my_call", &call)?;
        }
        other => return Err(format!("unknown user action {other}")),
    }
    drop(e);
    notify(app);
    Ok(json!(null))
}

fn qr_for(b: &BbsStore, call: &str, secret: &[u8]) -> Res {
    let uri = totp::otpauth_uri(secret, &b.call, call);
    let png = totp::qr_png(&uri)?;
    let name = b.settings()?.name;
    let user = b.user(call)?.ok_or("no such user")?;
    let email = format!(
        "To: {}\nSubject: Your {} login\n\n{} has approved your account on {} ({}).\n\nScan the attached QR code with an authenticator app (Google Authenticator, Microsoft Authenticator, Aegis or similar). When you call the BBS, type the 6-digit code the app shows.\n\nIf you can't scan it, add the account by hand with this key: {}\n(time-based, 6 digits, 30 seconds)\n\n73\n",
        user.email, name, b.call, name, b.call, totp::base32(secret)
    );
    Ok(json!({"call": call, "uri": uri, "svg": totp::qr_svg(&uri)?, "png": png, "secret": totp::base32(secret), "email": email, "to": user.email}))
}

fn bbs_act(app: &AppHandle, st: &AppState, action: &str, a: &Value) -> Res {
    let e = st.eval.lock().unwrap();
    let b = &e.bbs;
    let mut result = json!(null);
    match action {
        "snapshot" => return bbs_snapshot(&e),
        "save_settings" => {
            let s: BbsSettings = serde_json::from_value(arg(a, "settings").clone()).map_err(|x| x.to_string())?;
            b.save_settings(&s)?;
        }
        "post" => {
            let tpl = arg(a, "tpl").as_u64().ok_or("no tile")? as u32;
            let fields = arg(a, "fields").as_object().cloned().unwrap_or_default();
            let to = if tpl == schema::T_MAIL { fields.get("to").and_then(|v| v.as_str()).map(rfboard_core::call::norm) } else { None };
            let (id, _) = b.insert(&Record { id: 0, tpl, owner: b.call.clone(), created: now(), to, fields, def: None })?;
            result = json!(id);
        }
        "update" => {
            b.update(id_arg(a)?, arg(a, "fields").as_object().cloned().unwrap_or_default())?;
        }
        "delete" => {
            b.delete(id_arg(a)?)?;
        }
        "create_tile" => {
            let mut t: Template = serde_json::from_value(arg(a, "tile").clone()).map_err(|x| x.to_string())?;
            t.builtin = false;
            for (i, f) in t.fields.iter_mut().enumerate() {
                f.key = format!("f{i}");
            }
            if t.name.trim().is_empty() {
                return Err("Give the tile a name.".into());
            }
            b.insert(&Record { id: 0, tpl: T_TEMPLATE, owner: b.call.clone(), created: now(), to: None, fields: Map::new(), def: Some(t) })?;
        }
        "tile_bytes" => {
            let t: Template = serde_json::from_value(arg(a, "tile").clone()).map_err(|x| x.to_string())?;
            let mut w = rfboard_core::bits::BitWriter::new();
            return match schema::put_template(&mut w, &t) {
                Ok(()) => Ok(json!({"bytes": w.finish().len()})),
                Err(x) => Ok(json!({"error": x})),
            };
        }
        "approve" => {
            let call = s_arg(a, "call");
            let fresh = b.user(&call)?.is_some_and(|u| u.status == "pending");
            let secret = b.approve(&call)?;
            if fresh {
                sim::welcome_mail(b, &call)?;
            }
            result = qr_for(b, &call, &secret)?;
        }
        "revoke" => b.revoke(&s_arg(a, "call"))?,
        "remove_user" => b.remove_user(&s_arg(a, "call"))?,
        "unlock" => b.unlock(&s_arg(a, "call"))?,
        "clear_wait" => b.clear_wait(&s_arg(a, "call"))?,
        "eval_code" => {
            let u = b.user(&s_arg(a, "call"))?.ok_or("no such user")?;
            let secret = u.secret.ok_or("no secret (not approved)")?;
            let t = now();
            return Ok(json!({"code": format!("{:06}", totp::code_at(&secret, totp::step_of(t))), "left": totp::seconds_left(t)}));
        }
        "save_qr" => {
            let png: Vec<u8> = arg(a, "png").as_array().map(|v| v.iter().filter_map(|x| x.as_u64()).map(|x| x as u8).collect()).unwrap_or_default();
            let name = format!("{}-{}-login.png", b.call, s_arg(a, "call"));
            drop(e);
            if let Some(p) = app.dialog().file().set_file_name(&name).blocking_save_file() {
                std::fs::write(p.into_path().map_err(|x| x.to_string())?, png).map_err(|x| x.to_string())?;
            }
            return Ok(json!(null));
        }
        "add_file" => {
            let Some(path) = app.dialog().file().set_title("Add a file to the BBS").blocking_pick_file() else { return Ok(json!(null)) };
            let path = path.into_path().map_err(|x| x.to_string())?;
            let data = std::fs::read(&path).map_err(|x| x.to_string())?;
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
            let mut f = Map::new();
            f.insert("name".into(), json!(name));
            let about = s_arg(a, "about");
            if !about.trim().is_empty() {
                f.insert("about".into(), json!(about));
            }
            f.insert("size".into(), json!(data.len()));
            let (id, _) = b.insert(&Record { id: 0, tpl: schema::T_FILE, owner: b.call.clone(), created: now(), to: None, fields: f, def: None })?;
            b.put_file(id, &data)?;
        }
        "expire_now" => result = json!(b.expire(now())?),
        "kick" => {
            drop(e);
            st.eval.lock().unwrap().abort();
            notify(app);
            return Ok(json!(null));
        }
        "reset_practice" => {
            drop(e);
            let mut e = st.eval.lock().unwrap();
            if e.connected() {
                return Err("Disconnect first.".into());
            }
            let call = e.user_call.clone();
            *e = Eval::new(BbsStore::memory(sim::BBS_CALL)?, UserStore::memory()?, &call);
            for f in ["bbs.db".to_string(), format!("user-{}.db", sim::BBS_CALL)] {
                let _ = std::fs::remove_file(st.dir.join(f));
            }
            *e = open_eval(&st.dir, &call)?;
            e.user.set_meta("my_call", &call)?;
            drop(e);
            notify(app);
            return Ok(json!(null));
        }
        other => return Err(format!("unknown sysop action {other}")),
    }
    drop(e);
    notify(app);
    Ok(result)
}

#[tauri::command]
fn act(app: AppHandle, st: State<AppState>, side: String, action: String, args: Value) -> Res {
    match side.as_str() {
        "user" => user_act(&app, &st, &action, &args),
        "bbs" => bbs_act(&app, &st, &action, &args),
        _ => Err("unknown side".into()),
    }
}

/// Tells both windows to refresh.
fn notify(app: &AppHandle) {
    let _ = app.emit("changed", json!({}));
}

/// Runs the simulated link and tells the windows what happened.
fn run_link(app: AppHandle, eval: Arc<Mutex<Eval>>) {
    std::thread::spawn(move || {
        let mut last = Instant::now();
        let mut last_tick = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let dt = last.elapsed().as_secs_f64();
            last = Instant::now();
            let mut e = eval.lock().unwrap();
            let changed = match e.step(dt) {
                Ok(c) => c,
                Err(x) => {
                    let _ = app.emit("error", x);
                    false
                }
            };
            let events = e.take_events();
            let status = e.status();
            let connected = e.connected();
            drop(e);
            if !events.is_empty() {
                let _ = app.emit("events", &events);
            }
            if changed || !events.is_empty() {
                notify(&app);
            }
            if connected && last_tick.elapsed() >= Duration::from_millis(250) {
                last_tick = Instant::now();
                let _ = app.emit("link", json!({"status": status, "connected": connected}));
            }
        }
    });
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("rfboard-data")).join("eval");
            let eval = open_eval(&dir, "").map_err(|e| e.to_string())?;
            let eval = Arc::new(Mutex::new(eval));
            app.manage(AppState { dir, eval: eval.clone() });
            run_link(app.handle().clone(), eval);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![act])
        .build(tauri::generate_context!())
        .expect("error while running RFBOARD")
        .run(|app, ev| {
            if let tauri::RunEvent::ExitRequested { .. } = ev {
                // Hang up cleanly (in loopback there is no radio to unkey, but the
                // radio build will do the same).
                if let Some(st) = app.try_state::<AppState>() {
                    st.eval.lock().unwrap().abort();
                }
            }
        });
}
