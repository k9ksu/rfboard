// RFBOARD BBS station, sysop screen. The BBS runs unattended; this screen is the sysop
// at the BBS's own keyboard: approve sign-ups, post, design tiles, set the rules.
// Everything the sysop changes here reaches each user on their next call (or at once,
// if they are connected now).
'use strict';

const T_INFO = 1, T_BULLETIN = 2, T_BOARD = 3, T_POST = 4, T_MAIL = 5, T_EVENT = 6, T_FILE = 7, T_CALLER = 8, T_TEMPLATE = 9, CUSTOM = 32;
let S = null;
let frame = null;
let open = {};
let ui = { board: null, writing: {}, userTab: 'all' };
let linkStatus = null;

const LAYOUT_KEY = 'rfboard-sysop-layout-1';
const DEFAULT_LAYOUT = () => ({
  left: ['onair', 'approvals', 'sessions'],
  right: ['checkins', 'mail', 'log'],
  pages: [
    { name: 'Bulletins', tiles: ['bulletins'] },
    { name: 'Boards', tiles: ['boards'] },
    { name: 'Calendar', tiles: ['calendar'] },
    { name: 'Files', tiles: ['files'] },
    { name: 'Users', tiles: ['users'] },
    { name: 'Tiles', tiles: ['designer'] },
    { name: 'Settings', tiles: ['settings'] },
  ],
  folded: { log: true },
  page: 0,
});

const recs = tpl => S?.records?.[tpl] || [];
const tplOf = id => S?.templates?.find(t => t.id === id);
const bbs = () => S?.call || '';
const set = () => S.settings;
const pending = () => (S?.users || []).filter(u => u.status === 'pending');

/// A post or entry, by the sysop, from a template's fields.
function composer(fid, tplId, { fixed = {}, hide = [], label = 'Post', done, editId } = {}) {
  const t = tplOf(tplId);
  if (!t) return h('div', { class: 'empty' }, 'Unknown tile type.');
  const form = h('div', { class: 'form' });
  for (const [k, v] of Object.entries(fixed)) draft(fid)[k] = v;
  for (const f of t.fields) {
    if (hide.includes(f.key) || f.key in fixed) continue;
    form.append(fieldInput(fid, f, { refOptions }));
  }
  const send = async () => {
    const fields = draftFields(fid, t);
    if (editId) await call('bbs', 'update', { id: editId, fields });
    else await call('bbs', 'post', { tpl: tplId, fields });
    clearDraft(fid);
    toast(editId ? 'Saved. Callers get the change on their next sync.' : 'Posted. Callers get it on their next sync.', 'ok');
    done?.();
  };
  form.append(h('div', { class: 'buttons' },
    done ? h('button', { class: 'ghost', onclick: () => { clearDraft(fid); done(); frame.render(); } }, 'Cancel') : null,
    h('button', { class: 'primary', onclick: send }, label)));
  return form;
}

function refOptions(tpl) {
  return recs(tpl).slice().sort((a, b) => a.id - b.id).map(r => ({ value: r.id, label: r.fields.name || r.fields.title || r.fields.subject || `#${r.id}` }));
}

function edit(r, key) {
  const fid = 'edit' + r.id;
  clearDraft(fid);
  Object.assign(draft(fid), r.fields);
  ui.writing[key] = r.id;
  frame.render();
}

function del(r, what = 'this') {
  modal('Delete?', h('div', {}, `Delete ${what}? Each user's copy drops it on their next sync.`), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'Delete', cls: 'danger', click: () => call('bbs', 'delete', { id: r.id }) },
  ]);
}

function toggle(k) { open[k] = !open[k]; frame.render(); }

/// The usual list of records with open/edit/delete.
function recordList(el, list, { key, title, meta, body, editable = true, what }) {
  if (!list.length) return el.append(h('div', { class: 'empty' }, 'Nothing here yet.'));
  const l = h('div', { class: 'list' });
  for (const r of list) {
    const k = key + r.id;
    const div = h('div', { class: 'item' + (open[k] ? ' open' : '') },
      h('div', { class: 'row1', onclick: () => toggle(k) }, h('span', { class: 't' }, title(r)), h('span', { class: 'meta' }, meta(r))),
      open[k] && body ? h('div', { class: 'body' }, body(r)) : null);
    if (open[k]) {
      if (ui.writing[key] === r.id) {
        div.append(composer('edit' + r.id, r.tpl, { editId: r.id, label: 'Save', done: () => { ui.writing[key] = null; } }));
      } else {
        div.append(h('div', { class: 'acts' },
          editable ? h('button', { class: 'small', onclick: () => edit(r, key) }, icon('pencil', 'sm'), ' Edit') : null,
          h('button', { class: 'small ghost', onclick: () => del(r, what) }, icon('trash', 'sm'), ' Delete')));
      }
    }
    l.append(div);
  }
  el.append(l);
}

function writeButton(el, key, label, make) {
  if (ui.writing[key] === 'new') el.append(make(() => { ui.writing[key] = null; }));
  else el.append(h('div', { class: 'buttons' }, h('button', { class: 'primary small', onclick: () => { ui.writing[key] = 'new'; frame.render(); } }, label)));
}

// =====================================================================================
// tiles
// =====================================================================================

const defs = {};

defs.onair = {
  title: 'On the air', icon: 'antenna', fixed: true,
  render(el) {
    const st = linkStatus;
    if (S.connected && st) {
      const login = st.status ? ({ ok: 'Logged in', guest: 'Guest', bad_code: 'Wrong code (guest)', locked: 'Locked out (guest)', pending: 'Pending sign-up (guest)', too_soon: 'Too soon', refused: 'Refused' })[st.status] : 'Logging in...';
      el.append(h('div', { class: 'kv' },
        h('span', { class: 'k' }, 'Caller'), h('span', { class: 'mono' }, st.caller),
        h('span', { class: 'k' }, 'Login'), h('span', {}, login),
        h('span', { class: 'k' }, 'Link'), h('span', {}, `${st.phase}, ${st.wide ? '2400' : '500'} Hz, ${st.cond}`),
        h('span', { class: 'k' }, 'Time left'), h('span', {}, st.seconds_left > 0 ? mmss(st.seconds_left) : '...'),
        h('span', { class: 'k' }, 'From caller'), h('span', {}, `${bytes(st.bytes_up)}, ${st.air_user_s.toFixed(0)} s`),
        h('span', { class: 'k' }, 'To caller'), h('span', {}, `${bytes(st.bytes_down)}, ${st.air_bbs_s.toFixed(0)} s`)));
      el.append(h('div', { class: 'buttons' }, h('button', { class: 'danger small', title: 'Drop the link now', onclick: () => call('bbs', 'kick') }, 'Disconnect caller')));
      return;
    }
    el.append(h('div', { class: 'kv' },
      h('span', { class: 'k' }, 'Station'), h('span', { class: 'mono' }, bbs()),
      h('span', { class: 'k' }, 'State'), h('span', {}, 'Listening (answer only)'),
      h('span', { class: 'k' }, 'Sessions'), h('span', {}, `${set().session_min} min, then ${set().wait_min} min wait`),
      h('span', { class: 'k' }, 'Bandwidth'), h('span', {}, set().wide ? 'Up to 2400 Hz' : '500 Hz'),
      h('span', { class: 'k' }, 'Change #'), h('span', {}, String(S.head))));
    el.append(h('div', { class: 'muted small' }, 'In this loopback build, calls come from the user window on this computer.'));
  },
};

// ---- sign-ups and users ----

defs.approvals = {
  title: 'Sign-ups', icon: 'checks',
  count: () => pending().length,
  render(el) {
    const list = pending();
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'No sign-ups waiting.'));
    const l = h('div', { class: 'list' });
    for (const u of list) {
      l.append(h('div', { class: 'item' },
        h('div', { class: 'row1' }, h('span', { class: 't mono' }, u.call), h('span', { class: 'meta' }, ago(u.requested))),
        h('div', { class: 'meta' }, u.email),
        h('div', { class: 'acts' },
          h('a', { class: 'small', href: `https://www.qrz.com/db/${encodeURIComponent(u.call)}`, target: '_blank', title: 'Look the callsign up' }, 'Look up'),
          h('button', { class: 'small primary', onclick: () => approve(u.call) }, 'Approve'),
          h('button', { class: 'small ghost', onclick: () => confirmUser('Refuse', u.call, 'revoke') }, 'Refuse'))));
    }
    el.append(l);
  },
};

async function approve(call) {
  const q = await call_('approve', { call });
  showQr(q, true);
}
const call_ = (action, args) => call('bbs', action, args);

/// The QR code and email for a newly approved user.
function showQr(q, fresh) {
  const body = h('div', { class: 'form' },
    h('div', {}, fresh ? `${q.call} is approved. Email this QR code to ${q.to}. They scan it with an authenticator app, and type its 6-digit code when they call.` : `New login for ${q.call}. The old QR code no longer works.`),
    h('div', { class: 'qr', html: q.svg }),
    h('div', { class: 'muted small' }, 'Key, if they type it in by hand: ', h('span', { class: 'mono' }, q.secret)),
    h('label', {}, 'Email text', h('textarea', { rows: 9, readonly: true }, q.email)),
    h('div', { class: 'muted small' }, 'The key itself never goes on the air. Only the 6-digit codes do, and each one works once.'));
  modal('Send the login', body, [
    { label: 'Copy email text', cls: 'ghost', click: async () => { await navigator.clipboard.writeText(q.email); toast('Copied.', 'ok'); return false; } },
    { label: 'Save QR as PNG', cls: 'ghost', click: async () => { await call_('save_qr', { call: q.call, png: q.png }); return false; } },
    { label: 'Done', cls: 'primary' },
  ]);
}

function confirmUser(verb, call, action, extra = '') {
  modal(`${verb} ${call}?`, h('div', {}, {
    revoke: `${call} will be refused when they call. ${extra}`,
    remove_user: `${call}'s account is deleted. They can sign up again.`,
  }[action] || ''), [
    { label: 'Cancel', cls: 'ghost' },
    { label: verb, cls: 'danger', click: () => call_(action, { call }) },
  ]);
}

async function showCode(call) {
  const r = await call_('eval_code', { call });
  const code = h('div', { class: 'big-code' }, r.code), left = h('span', {}, String(r.left));
  modal(`Code for ${call}`, h('div', {}, code,
    h('div', { class: 'muted small' }, 'Changes in ', left, ` s. Evaluation helper: this is what ${call}'s authenticator app shows now, so you can log in as them from the user window without a phone. A real BBS would not show this.`)));
  const t = setInterval(async () => {
    if (!code.isConnected) return clearInterval(t);
    const n = await invoke('act', { side: 'bbs', action: 'eval_code', args: { call } }).catch(() => null);
    if (n) { code.textContent = n.code; left.textContent = String(n.left); }
  }, 1000);
}

defs.users = {
  title: 'Users', icon: 'users',
  count: () => pending().length,
  render(el) {
    const tabs = h('div', { class: 'tabs' });
    for (const [k, label] of [['all', 'All'], ['approved', 'Approved'], ['pending', 'Waiting'], ['revoked', 'Refused']]) {
      tabs.append(h('button', { class: ui.userTab === k ? 'on' : '', onclick: () => { ui.userTab = k; frame.render(); } }, label));
    }
    el.append(tabs);
    const list = (S.users || []).filter(u => ui.userTab === 'all' || u.status === ui.userTab);
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'Nobody here.'));
    const now = Math.floor(Date.now() / 1000);
    const l = h('div', { class: 'list' });
    for (const u of list) {
      const k = 'u' + u.call;
      const locked = u.locked_until > now;
      const waitLeft = u.last_end ? u.last_end + set().wait_min * 60 - now : 0;
      const badges = [h('span', { class: 'badge ' + (u.status === 'approved' ? 'ok' : u.status === 'pending' ? 'warn' : 'bad') }, u.status === 'revoked' ? 'refused' : u.status)];
      if (locked) badges.push(h('span', { class: 'badge bad' }, 'locked'));
      if (waitLeft > 0) badges.push(h('span', { class: 'badge' }, `wait ${mmss(waitLeft)}`));
      const div = h('div', { class: 'item' + (open[k] ? ' open' : '') },
        h('div', { class: 'row1', onclick: () => toggle(k) }, h('span', { class: 't mono' }, u.call), ...badges, h('span', { class: 'meta' }, u.last_login ? `last on ${ago(u.last_login)}` : 'never logged in')));
      if (open[k]) {
        div.append(h('div', { class: 'kv' },
          h('span', { class: 'k' }, 'Email'), h('span', {}, u.email || '-'),
          h('span', { class: 'k' }, 'Asked'), h('span', {}, stamp(u.requested)),
          h('span', { class: 'k' }, 'Approved'), h('span', {}, u.approved ? stamp(u.approved) : '-'),
          h('span', { class: 'k' }, 'Wrong codes'), h('span', {}, String(u.bad_tries))));
        const acts = h('div', { class: 'acts' });
        if (u.status === 'pending') acts.append(h('button', { class: 'small primary', onclick: () => approve(u.call) }, 'Approve'));
        if (u.status === 'approved') {
          acts.append(h('button', { class: 'small', onclick: () => showCode(u.call) }, 'Current code'));
          acts.append(h('button', { class: 'small ghost', title: 'Make a new key; the old QR code stops working', onclick: async () => showQr(await call_('approve', { call: u.call }), false) }, 'New QR code'));
          acts.append(h('button', { class: 'small ghost', onclick: () => confirmUser('Refuse', u.call, 'revoke') }, 'Refuse'));
        }
        if (u.status === 'revoked') acts.append(h('button', { class: 'small', onclick: () => approve(u.call) }, 'Approve again'));
        if (locked) acts.append(h('button', { class: 'small', onclick: () => call_('unlock', { call: u.call }) }, 'Unlock'));
        if (waitLeft > 0) acts.append(h('button', { class: 'small', title: 'Let them call again now', onclick: () => call_('clear_wait', { call: u.call }) }, 'Clear wait'));
        acts.append(h('button', { class: 'small ghost', onclick: () => confirmUser('Remove', u.call, 'remove_user') }, icon('trash', 'sm'), ' Remove'));
        div.append(acts);
      }
      l.append(div);
    }
    el.append(l);
  },
};

defs.sessions = {
  title: 'Sessions', icon: 'hash',
  render(el) {
    const list = S.sessions || [];
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'No calls yet.'));
    const l = h('div', { class: 'list' });
    for (const s of list.slice(0, 20)) {
      const mins = s.end ? Math.max(1, Math.round((s.end - s.start) / 60)) : null;
      l.append(h('div', { class: 'item' },
        h('div', { class: 'row1' }, h('span', { class: 't mono' }, s.call), h('span', { class: 'meta' }, stamp(s.start))),
        h('div', { class: 'meta' }, `${s.status.replace('_', ' ')} · ${mins ? mins + ' min' : 'on now'} · in ${bytes(s.bytes_in)}, out ${bytes(s.bytes_out)} · ${s.air_s.toFixed(0)} s on air`)));
    }
    el.append(l);
  },
};

// ---- content ----

defs.bulletins = {
  title: 'Bulletins', icon: 'flag',
  render(el) {
    writeButton(el, 'bul', 'New bulletin', done => composer('newbul', T_BULLETIN, { done }));
    recordList(el, recs(T_BULLETIN), { key: 'bul', title: r => r.fields.title, meta: r => stamp(r.created), body: r => r.fields.body, what: 'this bulletin' });
  },
};

defs.boards = {
  title: 'Message boards', icon: 'users',
  render(el) {
    const boards = recs(T_BOARD).slice().sort((a, b) => a.id - b.id);
    if (!boards.some(b => b.id === ui.board)) ui.board = boards[0]?.id ?? null;
    const posts = recs(T_POST);
    const tabs = h('div', { class: 'tabs' });
    for (const b of boards) tabs.append(h('button', { class: ui.board === b.id ? 'on' : '', onclick: () => { ui.board = b.id; frame.render(); } }, `${b.fields.name} (${posts.filter(p => p.fields.board === b.id).length})`));
    tabs.append(h('button', { class: ui.writing.board === 'new' ? 'on' : '', title: 'Add a board', onclick: () => { ui.writing.board = 'new'; frame.render(); } }, '+'));
    el.append(tabs);
    if (ui.writing.board === 'new') el.append(composer('newboard', T_BOARD, { label: 'Add board', done: () => { ui.writing.board = null; } }));
    const b = boards.find(b => b.id === ui.board);
    if (!b) return el.append(h('div', { class: 'empty' }, 'No boards yet.'));
    el.append(h('div', { class: 'acts' },
      h('span', { class: 'muted small' }, b.fields.about || ''),
      h('span', { class: 'spacer' }),
      h('button', { class: 'small ghost', onclick: () => { open['brd' + b.id] = true; edit(b, 'brd'); } }, icon('pencil', 'sm'), ' Edit board'),
      h('button', { class: 'small ghost', onclick: () => del(b, `the board "${b.fields.name}" and all its posts`) }, icon('trash', 'sm'), ' Delete board')));
    if (ui.writing.brd === b.id) el.append(composer('edit' + b.id, T_BOARD, { editId: b.id, label: 'Save', done: () => { ui.writing.brd = null; } }));
    writeButton(el, 'post' + b.id, 'New post', done => composer('newpost' + b.id, T_POST, { fixed: { board: b.id }, hide: ['reply_to'], done }));
    const mine = posts.filter(p => p.fields.board === b.id).sort((a, c) => c.created - a.created);
    recordList(el, mine, {
      key: 'post', what: 'this post',
      title: r => (r.fields.reply_to ? 'Re: ' : '') + r.fields.subject.replace(/^Re: /, ''),
      meta: r => `${r.owner} · ${ago(r.created)}`, body: r => r.fields.body,
      editable: true,
    });
  },
};

defs.calendar = {
  title: 'Calendar', icon: 'flag',
  render(el) {
    writeButton(el, 'ev', 'New event', done => composer('newev', T_EVENT, { done }));
    const list = recs(T_EVENT).slice().sort((a, b) => (a.fields.date + (a.fields.time || '')).localeCompare(b.fields.date + (b.fields.time || '')));
    recordList(el, list, {
      key: 'ev', what: 'this event',
      title: r => `${dayName(r.fields.date)}${r.fields.time ? ' ' + r.fields.time : ''} · ${r.fields.title}`,
      meta: r => r.fields.kind + (r.fields.minutes ? ` · ${r.fields.minutes} min` : ''),
      body: r => r.fields.details || '',
    });
  },
};

defs.files = {
  title: 'Files', icon: 'folder',
  render(el) {
    const fid = 'addfile';
    el.append(h('div', { class: 'form' },
      h('div', { class: 'row' },
        h('label', {}, 'About (optional)', inp(fid, 'about', { maxlength: 200 })),
        h('div', { class: 'buttons' }, h('button', { class: 'primary', onclick: async () => { await call_('add_file', { about: draft(fid).about || '' }); clearDraft(fid); } }, 'Add a file...'))),
      h('div', { class: 'muted small' }, 'Files are listed for everyone. A caller downloads one only when they ask for it, so a large file costs airtime only for them.')));
    recordList(el, recs(T_FILE), {
      key: 'file', what: 'this file', editable: true,
      title: r => r.fields.name,
      meta: r => `${bytes(r.fields.size)} · ${r.owner === bbs() ? 'sysop' : r.owner}${r.to ? ' · private to ' + r.to : ''}`,
      body: r => r.fields.about || '',
    });
  },
};

defs.mail = {
  title: 'Sysop mail', icon: 'mail',
  render(el) {
    const me = bbs();
    writeButton(el, 'mail', 'Write mail', done => composer('newmail', T_MAIL, { hide: ['reply_to'], label: 'Send', done }));
    const list = recs(T_MAIL).filter(r => r.owner === me || r.fields.to === me);
    recordList(el, list, {
      key: 'mail', what: 'this mail', editable: false,
      title: r => r.fields.subject,
      meta: r => (r.owner === me ? `to ${r.fields.to}` : `from ${r.owner}`) + ' · ' + ago(r.created),
      body: r => r.fields.body,
    });
    const others = recs(T_MAIL).length - list.length;
    if (others) el.append(h('div', { class: 'muted small' }, `${others} more between users (not shown here; they travel in the clear like everything else).`));
  },
};

/// What users sent to the sysop's custom tiles (check-ins).
defs.checkins = {
  title: 'Check-ins', icon: 'form',
  render(el) {
    const tiles = S.templates.filter(t => !t.builtin);
    const rows = tiles.flatMap(t => recs(t.id).map(r => ({ t, r }))).sort((a, b) => b.r.created - a.r.created);
    if (!rows.length) return el.append(h('div', { class: 'empty' }, 'Entries users send to your tiles show here.'));
    const l = h('div', { class: 'list' });
    for (const { t, r } of rows.slice(0, 40)) {
      const vals = t.fields.filter(f => f.key in r.fields).map(f => `${f.label}: ${f.type === 'bool' ? (r.fields[f.key] ? 'yes' : 'no') : r.fields[f.key]}`);
      l.append(h('div', { class: 'item' },
        h('div', { class: 'row1' }, h('span', { class: 't' }, `${r.owner} · ${t.name}`), h('span', { class: 'meta' }, ago(r.created))),
        h('div', { class: 'meta', style: 'white-space:normal' }, vals.join(' · '))));
    }
    el.append(l);
  },
};

// ---- tile designer ----

const FIELD_TYPES = [
  { value: 'text', label: 'Text' }, { value: 'long', label: 'Long text' }, { value: 'int', label: 'Number' },
  { value: 'choice', label: 'Choice' }, { value: 'bool', label: 'Yes / no' }, { value: 'date', label: 'Date' },
  { value: 'time', label: 'Time' }, { value: 'call', label: 'Callsign' },
];
let design = null;
function newDesign() { return { name: '', column: 'narrow', users_post: true, to_sysop: true, fields: [{ label: '', type: 'text', optional: false, options: '', min: 0, max: 100 }] }; }

function designTemplate() {
  const fields = design.fields.filter(f => f.label.trim()).map((f, i) => {
    const base = { key: 'f' + i, label: f.label.trim(), optional: !!f.optional };
    switch (f.type) {
      case 'long': return { ...base, type: 'text', long: true };
      case 'text': return { ...base, type: 'text', long: false };
      case 'int': return { ...base, type: 'int', min: Number(f.min) || 0, max: Number(f.max) || 0 };
      case 'choice': return { ...base, type: 'choice', options: f.options.split(',').map(s => s.trim()).filter(Boolean) };
      default: return { ...base, type: f.type };
    }
  });
  return { id: 0, name: design.name.trim(), column: design.column, fields, users_post: design.users_post, to_sysop: design.users_post && design.to_sysop, builtin: false };
}

let tileBytesTimer = 0;
function updateTileBytes() {
  clearTimeout(tileBytesTimer);
  tileBytesTimer = setTimeout(async () => {
    const e = $('tileBytes');
    if (!e) return;
    const r = await invoke('act', { side: 'bbs', action: 'tile_bytes', args: { tile: designTemplate() } }).catch(x => ({ error: String(x) }));
    e.textContent = r.error ? r.error : `The tile itself goes on the air once per user: ${r.bytes} B. After that, each entry is only its values.`;
  }, 150);
}

defs.designer = {
  title: 'Tile designer', icon: 'pencil',
  render(el) {
    design ||= newDesign();
    const d = design;
    const bind = (obj, k, attrs = {}) => {
      const e = h(attrs.tag || 'input', { ...attrs, tag: null });
      if (attrs.tag === 'select') for (const o of attrs.options) e.append(h('option', { value: o.value }, o.label));
      e.removeAttribute('options');
      if (attrs.type === 'checkbox') e.checked = !!obj[k]; else e.value = obj[k] ?? '';
      e.addEventListener(attrs.type === 'checkbox' || attrs.tag === 'select' ? 'change' : 'input', () => {
        obj[k] = attrs.type === 'checkbox' ? e.checked : e.value;
        updateTileBytes();
        if (attrs.rerender) frame.render();
      });
      return e;
    };
    el.append(h('div', { class: 'muted small' }, 'A new tile is sent to each user once, on their next call, and offered to them in a pop-up. Users fill it in like a form; only the values cross the air.'));
    const form = h('div', { class: 'form' },
      h('div', { class: 'row' },
        h('label', {}, 'Tile name', bind(d, 'name', { maxlength: 30, placeholder: 'Weekly check-in' })),
        h('label', {}, 'Default column', bind(d, 'column', { tag: 'select', options: [{ value: 'narrow', label: 'Side (narrow)' }, { value: 'wide', label: 'Middle (wide)' }] }))),
      h('label', { class: 'inline' }, bind(d, 'users_post', { type: 'checkbox', rerender: true }), 'Users can fill it in'),
      d.users_post ? h('label', { class: 'inline' }, bind(d, 'to_sysop', { type: 'checkbox' }), 'What users send goes to the sysop only (a check-in)') : null);
    d.fields.forEach((f, i) => {
      const row = h('div', { class: 'field-row' },
        bind(f, 'label', { placeholder: `Field ${i + 1} label`, maxlength: 30 }),
        bind(f, 'type', { tag: 'select', options: FIELD_TYPES, rerender: true }));
      if (f.type === 'choice') row.append(bind(f, 'options', { placeholder: 'Options, comma separated' }));
      if (f.type === 'int') row.append(bind(f, 'min', { type: 'number', style: 'width:70px', title: 'Lowest' }), bind(f, 'max', { type: 'number', style: 'width:70px', title: 'Highest' }));
      row.append(h('label', { class: 'inline small' }, bind(f, 'optional', { type: 'checkbox' }), 'optional'),
        h('button', { class: 'icon-btn', title: 'Remove field', onclick: () => { d.fields.splice(i, 1); frame.render(); updateTileBytes(); } }, icon('x', 'sm')));
      form.append(row);
    });
    form.append(h('div', { class: 'buttons' },
      h('span', { id: 'tileBytes', class: 'est' }),
      h('button', { class: 'ghost', onclick: () => { d.fields.push({ label: '', type: 'text', optional: false, options: '', min: 0, max: 100 }); frame.render(); } }, 'Add field'),
      h('button', { class: 'ghost', onclick: () => { design = newDesign(); frame.render(); } }, 'Clear'),
      h('button', {
        class: 'primary', onclick: async () => {
          const t = designTemplate();
          if (!t.fields.length) return toast('Give it at least one field.');
          await call_('create_tile', { tile: t });
          toast(`Tile "${t.name}" made. Users get it on their next call.`, 'ok');
          design = newDesign();
        },
      }, 'Make tile')));
    el.append(form);
    updateTileBytes();
    const mine = recs(T_TEMPLATE);
    el.append(h('h3', {}, 'Your tiles'));
    if (!mine.length) return el.append(h('div', { class: 'empty' }, 'None yet.'));
    const l = h('div', { class: 'list' });
    for (const r of mine) {
      const t = tplOf(CUSTOM + r.id);
      if (!t) continue;
      l.append(h('div', { class: 'item' },
        h('div', { class: 'row1' }, h('span', { class: 't' }, t.name), h('span', { class: 'meta' }, `${recs(t.id).length} entries · ${ago(r.created)}`)),
        h('div', { class: 'meta', style: 'white-space:normal' }, t.fields.map(f => f.label).join(', ') + (t.users_post ? (t.to_sysop ? ' · users send to sysop' : ' · users post') : ' · sysop posts')),
        h('div', { class: 'acts' },
          !t.users_post ? h('button', { class: 'small', onclick: () => { ui.writing['ct' + t.id] = 'new'; frame.render(); } }, 'Post to it') : null,
          h('button', { class: 'small ghost', onclick: () => del(r, `the tile "${t.name}" and all its entries`) }, icon('trash', 'sm'), ' Delete')),
        ui.writing['ct' + t.id] === 'new' ? composer('ct' + t.id, t.id, { done: () => { ui.writing['ct' + t.id] = null; } }) : null));
    }
    el.append(l);
  },
};

// ---- settings ----

function expiryInput(fid, key, label, kinds) {
  const d = draft(fid);
  const e = set().expiry[key];
  if (!(key + '_mode' in d)) { d[key + '_mode'] = e.mode; d[key + '_n'] = e.n ?? (e.mode === 'keep' ? 200 : 90); }
  const opts = kinds.map(k => ({ never: { value: 'never', label: 'Keep forever' }, days: { value: 'days', label: 'Delete after N days' }, keep: { value: 'keep', label: key === 'posts' ? 'Keep newest N per board' : 'Keep newest N' } })[k]);
  return h('div', { class: 'row' },
    h('label', {}, label, inp(fid, key + '_mode', { tag: 'select', options: opts, onchange2: () => frame.render() })),
    d[key + '_mode'] !== 'never' ? h('label', {}, 'N', inp(fid, key + '_n', { type: 'number', min: 1, max: 100000, style: 'width:90px' })) : null);
}

defs.settings = {
  title: 'BBS settings', icon: 'gear',
  render(el) {
    const fid = 'settings', s = set();
    const d = draft(fid);
    if (!d.loaded) Object.assign(d, { loaded: true, name: s.name, location: s.location, welcome: s.welcome, session_min: s.session_min, wait_min: s.wait_min, wide: s.wide, lock_tries: s.lock_tries, lock_min: s.lock_min, max_kb: Math.round(s.max_upload / 1024), events_after_days: s.expiry.events_after_days, callers_keep: s.expiry.callers_keep });
    el.append(h('div', { class: 'form' },
      h('h3', {}, 'The board'),
      h('div', { class: 'row' }, h('label', {}, 'Name', inp(fid, 'name', { maxlength: 40 })), h('label', {}, 'Location', inp(fid, 'location', { maxlength: 60 }))),
      h('label', {}, 'Welcome', inp(fid, 'welcome', { tag: 'textarea', rows: 3, maxlength: 1000 })),
      h('h3', {}, 'Sessions'),
      h('div', { class: 'row' },
        h('label', {}, 'Session length (min)', inp(fid, 'session_min', { type: 'number', min: 1, max: 240 })),
        h('label', {}, 'Wait before calling again (min)', inp(fid, 'wait_min', { type: 'number', min: 0, max: 1440 }))),
      h('label', { class: 'inline', title: 'Above 500 Hz is only legal in some places. Your call as sysop. Unattended stations must stay at 500 Hz or narrower.' }, inp(fid, 'wide', { type: 'checkbox' }), 'Allow wide sessions (up to 2400 Hz) when both ends ask'),
      h('h3', {}, 'Logins'),
      h('div', { class: 'row' },
        h('label', {}, 'Wrong codes before lockout', inp(fid, 'lock_tries', { type: 'number', min: 1, max: 50 })),
        h('label', {}, 'Lockout (min)', inp(fid, 'lock_min', { type: 'number', min: 1, max: 1440 })),
        h('label', {}, 'Largest upload (KB)', inp(fid, 'max_kb', { type: 'number', min: 0, max: 1024 }))),
      h('h3', {}, 'Clean-up'),
      h('div', { class: 'muted small' }, 'Old items are deleted on the BBS and drop out of every user\'s copy on their next call.'),
      expiryInput(fid, 'bulletins', 'Bulletins', ['never', 'days', 'keep']),
      expiryInput(fid, 'posts', 'Board posts', ['never', 'days', 'keep']),
      expiryInput(fid, 'mail', 'Mail', ['never', 'days', 'keep']),
      expiryInput(fid, 'files', 'Files', ['never', 'days', 'keep']),
      h('div', { class: 'row' },
        h('label', {}, 'Delete events this many days after', inp(fid, 'events_after_days', { type: 'number', min: 0, max: 3650 })),
        h('label', {}, 'Last callers kept', inp(fid, 'callers_keep', { type: 'number', min: 1, max: 200 }))),
      h('div', { class: 'buttons' },
        h('button', { class: 'ghost', onclick: () => { clearDraft(fid); frame.render(); } }, 'Undo changes'),
        h('button', { class: 'primary', onclick: saveSettings }, 'Save settings'))));
    el.append(h('div', { class: 'form' },
      h('h3', {}, 'Tools'),
      h('div', { class: 'buttons', style: 'justify-content:flex-start' },
        h('button', { class: 'ghost', onclick: async () => { const n = await call_('expire_now'); toast(`Clean-up done: ${n} item${n === 1 ? '' : 's'} removed.`, 'ok'); } }, 'Run clean-up now'),
        h('button', { class: 'ghost', onclick: resetPractice }, 'Reset practice data'))));
  },
};

async function saveSettings() {
  const d = draft('settings');
  const ex = k => {
    const m = d[k + '_mode'];
    return m === 'never' ? { mode: 'never' } : { mode: m, n: Math.max(1, Number(d[k + '_n']) || 1) };
  };
  const s = {
    ...set(),
    name: (d.name || '').trim() || 'RFBOARD', location: (d.location || '').trim(), welcome: d.welcome || '',
    session_min: Number(d.session_min) || 30, wait_min: Number(d.wait_min) || 0, wide: !!d.wide,
    lock_tries: Number(d.lock_tries) || 5, lock_min: Number(d.lock_min) || 15, max_upload: (Number(d.max_kb) || 0) * 1024,
    expiry: { bulletins: ex('bulletins'), posts: ex('posts'), mail: ex('mail'), files: ex('files'), events_after_days: Number(d.events_after_days) || 0, callers_keep: Number(d.callers_keep) || 20 },
  };
  await call_('save_settings', { settings: s });
  clearDraft('settings');
  toast('Saved. Callers get the new BBS card on their next sync.', 'ok');
}

function resetPractice() {
  modal('Reset practice data?', h('div', {}, 'Both the BBS and the user station go back to the practice content. Your callsign on the user side is kept.'), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'Reset', cls: 'danger', click: async () => { await call_('reset_practice'); for (const k of Object.keys(drafts)) delete drafts[k]; design = null; toast('Practice data reset.', 'ok'); } },
  ]);
}

defs.log = {
  title: 'Frame log', icon: 'hash',
  render(el) {
    const l = h('div', { class: 'log' });
    for (const x of (S.log || []).slice(0, 120)) {
      l.append(h('div', { class: 'ln' }, h('span', { class: 'muted' }, x.t.toFixed(0) + 's'), h('span', { class: x.dir }, x.dir), h('span', {}, x.what), h('span', { class: 'b' }, x.bytes ? x.bytes + ' B' : '')));
    }
    if (!S.log?.length) l.append(h('div', { class: 'empty' }, 'Every message on the link shows here with its size.'));
    el.append(l);
  },
};

// =====================================================================================

function topbar() {
  const info = recs(T_INFO)[0]?.fields || {};
  $('bbsName').textContent = `${info.name || set().name} · ${bbs()}`;
  const p = pending().length;
  const pp = $('pendingPill');
  pp.classList.toggle('hidden', !p);
  pp.textContent = `${p} sign-up${p === 1 ? '' : 's'} waiting`;
  pp.onclick = () => { const i = frame.layout.pages.findIndex(x => x.tiles.includes('users')); if (i >= 0) { ui.userTab = 'pending'; frame.go(i); frame.render(); } };
  linkBar();
}

function linkBar() {
  const st = linkStatus, ls = $('linkState'), tx = $('txPill');
  ls.innerHTML = '';
  if (S?.connected && st) {
    ls.append(h('span', { class: 'dot ' + (st.phase === 'up' ? 'up' : 'mid') }), `${st.caller} ${st.phase === 'connecting' ? 'calling' : st.phase === 'closing' ? 'leaving' : 'on'}${st.seconds_left > 0 ? ', ' + mmss(st.seconds_left) + ' left' : ''}`);
    tx.className = 'pill ' + (st.keyed === 'bbs' ? 'tx' : 'accent') + (st.keyed ? '' : ' hidden');
    tx.textContent = st.keyed === 'bbs' ? 'TX' : 'RX';
  } else {
    ls.append(h('span', { class: 'dot' }), 'Listening');
    tx.classList.add('hidden');
  }
}

function loadLayout() {
  try {
    const l = JSON.parse(localStorage.getItem(LAYOUT_KEY));
    if (l?.pages?.length) return l;
  } catch { }
  return DEFAULT_LAYOUT();
}

async function refresh() {
  S = await invoke('act', { side: 'bbs', action: 'snapshot', args: {} });
  if (!S.connected) linkStatus = null; else linkStatus ||= S.call_status;
  showVersion(S.version);
  if (!frame) {
    frame = new Frame({ defs, layout: loadLayout(), onSave: l => localStorage.setItem(LAYOUT_KEY, JSON.stringify(l)) });
    frame.reset = () => { frame.layout = DEFAULT_LAYOUT(); frame.save(); frame.render(); };
    bindFrameButtons(frame);
  }
  topbar();
  frame.render();
}

function onEvents(list) {
  for (const e of list) {
    if (e.kind === 'ended') toast('Caller ' + e.why, '', 8000);
    if (e.kind === 'logged_in' && linkStatus?.caller) toast(`${linkStatus.caller} called: ${e.status.replace('_', ' ')}.`, '', 4000);
  }
}

let refreshing = 0;
document.addEventListener('DOMContentLoaded', async () => {
  $('frame').outerHTML = frameHtml();
  listen('changed', () => { clearTimeout(refreshing); refreshing = setTimeout(refresh, 60); });
  listen('events', onEvents);
  listen('link', p => { const was = !!linkStatus; linkStatus = p.status; if (S) S.connected = p.connected; linkBar(); if (!was) refresh(); });
  listen('error', e => toast(String(e), 'bad'));
  setInterval(() => { if (frame && linkStatus) frame.renderTile('onair'); }, 1000);
  await refresh();
});
