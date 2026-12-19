// RFBOARD user station. Everything shown here comes from this station's own copy of
// the BBS; nothing is fetched live except while connected. What you write waits in the
// outbox and goes on your next call.
'use strict';

const T_INFO = 1, T_BULLETIN = 2, T_BOARD = 3, T_POST = 4, T_MAIL = 5, T_EVENT = 6, T_FILE = 7, T_CALLER = 8, T_TEMPLATE = 9, CUSTOM = 32;
let S = null;            // last snapshot
let frame = null;
let open = {};           // which items are expanded: key -> true
let ui = { board: null, mailTab: 'inbox', writing: {} };
let sessionEnd = 0;
let linkStatus = null;

const DEFAULT_LAYOUT = () => ({
  left: ['link', 'bbs', 'callers'],
  right: ['calendar', 'outbox', 'log'],
  pages: [
    { name: 'Home', tiles: ['bulletins'] },
    { name: 'Boards', tiles: ['boards'] },
    { name: 'Mail', tiles: ['mail'] },
    { name: 'Files', tiles: ['files'] },
  ],
  folded: { log: true },
  page: 0,
});

const recs = tpl => S?.records?.[tpl] || [];
const tplOf = id => S?.templates?.find(t => t.id === id);
const info = () => recs(T_INFO)[0]?.fields || {};
const connected = () => S?.connected;
const me = () => S?.call || '';

function unseen(list) { return list.filter(r => !r.seen && r.owner !== me()).length; }
function seen(r) { if (!r.seen) { r.seen = true; call('user', 'mark_seen', { ids: [r.id] }).catch(() => { }); } }

function toggle(key, r) {
  open[key] = !open[key];
  if (r) seen(r);
  frame.render();
}

// ---- estimates: what a form will cost on the air ----
const estTimers = {};
function estimateEl(fid, tplId) {
  const el = h('span', { class: 'est', id: 'est-' + fid }, '');
  const run = async () => {
    const t = tplOf(tplId);
    if (!t) return;
    try {
      const r = await invoke('act', { side: 'user', action: 'estimate', args: { tpl: tplId, fields: draftFields(fid, t) } });
      const e = document.getElementById('est-' + fid);
      if (e) e.textContent = r.error ? '' : `On air: ${r.bytes} B, ${r.blocks} block${r.blocks === 1 ? '' : 's'}, about ${r.seconds.toFixed(1)} s at ${S.link.cond}`;
    } catch { }
  };
  clearTimeout(estTimers[fid]);
  estTimers[fid] = setTimeout(run, 50);
  return el;
}
function watchEstimate(form, fid, tplId) {
  form.addEventListener('input', () => { clearTimeout(estTimers[fid]); estTimers[fid] = setTimeout(() => estimateEl(fid, tplId) && null, 250); });
  form.addEventListener('change', () => { clearTimeout(estTimers[fid]); estTimers[fid] = setTimeout(() => estimateEl(fid, tplId) && null, 100); });
}

/// A composer for any tile type. `fixed` fills fields the form doesn't show.
function composer(fid, tplId, { fixed = {}, hide = [], label = 'Send', done } = {}) {
  const t = tplOf(tplId);
  if (!t) return h('div', { class: 'empty' }, 'This tile type is not known here yet.');
  const form = h('div', { class: 'form' });
  for (const [k, v] of Object.entries(fixed)) draft(fid)[k] = v;
  for (const f of t.fields) {
    if (hide.includes(f.key) || f.key in fixed) continue;
    form.append(fieldInput(fid, f, { refOptions }));
  }
  const send = async () => {
    const fields = draftFields(fid, t);
    await call('user', 'queue', { kind: 'submit', body: { tpl: tplId, fields } });
    clearDraft(fid);
    toast(connected() ? 'Sending now.' : 'In the outbox. It goes on your next call.', 'ok');
    done?.();
    refresh();
  };
  form.append(h('div', { class: 'buttons' }, estimateEl(fid, tplId),
    done ? h('button', { class: 'ghost', onclick: () => { clearDraft(fid); done(); frame.render(); } }, 'Cancel') : null,
    h('button', { class: 'primary', onclick: send }, connected() ? label : label + ' (on next call)')));
  watchEstimate(form, fid, tplId);
  return form;
}

function refOptions(tpl) {
  if (tpl === T_BOARD) return recs(T_BOARD).map(r => ({ value: r.id, label: r.fields.name }));
  return recs(tpl).map(r => ({ value: r.id, label: r.fields.title || r.fields.subject || r.fields.name || `#${r.id}` }));
}

// =====================================================================================
// tiles
// =====================================================================================

const defs = {};

defs.link = {
  title: 'Connection', icon: 'antenna', fixed: true,
  render(el) {
    if (!me()) {
      const fid = 'setcall';
      el.append(h('div', { class: 'form' },
        h('div', {}, 'Enter your callsign to get started. In this loopback build your station calls the practice BBS on this computer.'),
        h('label', {}, 'Your callsign', inp(fid, 'call', { maxlength: 12, style: 'text-transform:uppercase' })),
        h('div', { class: 'buttons' }, h('button', { class: 'primary', onclick: async () => { await call('user', 'set_call', { call: draft(fid).call || '' }); refresh(); } }, 'Save'))));
      return;
    }
    const st = linkStatus;
    if (connected() && st) {
      const login = st.status ? ({ ok: 'Logged in', guest: 'Guest (public only)', bad_code: 'Wrong code: guest', locked: 'Locked out: guest', pending: 'Sign-up pending: guest', too_soon: 'Too soon', refused: 'Refused' })[st.status] : 'Logging in...';
      el.append(h('div', { class: 'kv' },
        h('span', { class: 'k' }, 'Link'), h('span', {}, `${st.phase}, ${st.wide ? '2400' : '500'} Hz, ${st.cond}`),
        h('span', { class: 'k' }, 'Login'), h('span', {}, login),
        h('span', { class: 'k' }, 'Time left'), h('span', { id: 'tileTimeLeft' }, sessionEnd ? mmss((sessionEnd - Date.now()) / 1000) : '...'),
        h('span', { class: 'k' }, 'Sent'), h('span', {}, `${bytes(st.bytes_up)}, ${st.air_user_s.toFixed(0)} s on air`),
        h('span', { class: 'k' }, 'Received'), h('span', {}, `${bytes(st.bytes_down)}, ${st.air_bbs_s.toFixed(0)} s on air`),
        h('span', { class: 'k' }, 'Waiting'), h('span', {}, `${bytes(st.queued_up)} up, ${bytes(st.queued_down)} down`)));
      el.append(h('div', { class: 'form' }, h('div', { class: 'buttons' },
        h('button', { class: 'ghost', title: 'Drop the link without saying goodbye, as if the band faded', onclick: () => call('user', 'abort') }, 'Drop link'),
        h('button', { class: 'primary', onclick: () => call('user', 'disconnect') }, 'Disconnect'))));
      return;
    }
    const fid = 'connect';
    const form = h('div', { class: 'form' },
      h('div', { class: 'kv' }, h('span', { class: 'k' }, 'You'), h('span', {}, me(), ' ', h('a', { href: '#', onclick: e => { e.preventDefault(); changeCall(); } }, 'change')),
        h('span', { class: 'k' }, 'BBS'), h('span', {}, S.bbs_call), h('span', { class: 'k' }, 'Your copy'), h('span', {}, `through change #${S.since}`)),
      h('label', {}, 'Authenticator code (blank: guest)', inp(fid, 'code', { maxlength: 6, inputmode: 'numeric', placeholder: '6 digits', autocomplete: 'off', class: 'mono', style: 'font-size:18px;letter-spacing:3px' })),
      h('div', { class: 'buttons' },
        h('button', { class: 'ghost', onclick: signup, title: 'Ask the sysop for an account' }, 'Sign up'),
        h('button', { class: 'primary', onclick: () => connect() }, 'Connect')));
    el.append(form);
    const lf = 'linkset';
    Object.assign(draft(lf), { cond: S.link.cond, wide: S.link.wide, speed: String(S.link.speed) });
    const save = () => call('user', 'set_link', { cond: draft(lf).cond, wide: !!draft(lf).wide, speed: Number(draft(lf).speed) }).then(refresh);
    el.append(h('div', { class: 'form' },
      h('div', { class: 'row' },
        h('label', {}, 'Band conditions', inp(lf, 'cond', { tag: 'select', options: [{ value: 'good', label: 'Good' }, { value: 'fair', label: 'Fair' }, { value: 'poor', label: 'Poor' }], onchange2: save })),
        h('label', {}, 'Speed-up', inp(lf, 'speed', { tag: 'select', options: [{ value: '1', label: 'Real time' }, { value: '5', label: '5x' }, { value: '20', label: '20x' }], onchange2: save }))),
      h('label', { class: 'inline', title: 'Ask for 2400 Hz. The session is wide only if the BBS allows it.' }, inp(lf, 'wide', { type: 'checkbox', onchange2: save }), 'Ask for wide (2400 Hz)')));
  },
};

function changeCall() {
  const fid = 'chcall';
  clearDraft(fid);
  modal('Change callsign', h('div', { class: 'form' },
    h('div', {}, 'A different callsign starts a fresh copy of the BBS on this station.'),
    h('label', {}, 'Callsign', inp(fid, 'call', { maxlength: 12, style: 'text-transform:uppercase' }, me()))), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'Save', cls: 'primary', click: async () => { await call('user', 'set_call', { call: draft(fid).call || '' }); refresh(); } },
  ]);
}

function signup() {
  const fid = 'signup';
  modal('Sign up', h('div', { class: 'form' },
    h('div', {}, `Your station calls ${S.bbs_call} and leaves a sign-up for the sysop: your callsign (${me()}) and email. When the sysop approves it, you'll get an email with a QR code for your authenticator app.`),
    h('div', { class: 'muted small' }, 'Remember: your email goes on the air in plain text, like everything else.'),
    h('label', {}, 'Email', inp(fid, 'email', { type: 'email', maxlength: 120 }))), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'Call and sign up', cls: 'primary', click: async () => { if (!(draft(fid).email || '').includes('@')) { toast('Enter your email.'); return false; } await connect(draft(fid).email); } },
  ]);
}

async function connect(email) {
  const code = (draft('connect').code || '').trim();
  sessionEnd = 0;
  await call('user', 'connect', { code, email: email || '' });
  draft('connect').code = '';
  refresh();
}

defs.bbs = {
  title: 'BBS', icon: 'broadcast',
  render(el) {
    const f = info();
    if (!f.name) { el.append(h('div', { class: 'empty' }, 'Call the BBS to get its card.')); return; }
    el.append(h('div', { style: 'font-weight:700;font-size:16px' }, f.name),
      h('div', { class: 'kv', style: 'margin:4px 0' },
        h('span', { class: 'k' }, 'Sysop'), h('span', {}, f.sysop),
        f.location ? h('span', { class: 'k' }, 'Location') : null, f.location ? h('span', {}, f.location) : null,
        h('span', { class: 'k' }, 'Sessions'), h('span', {}, `${f.session_min} min, then ${f.wait_min} min wait`),
        h('span', { class: 'k' }, 'Bandwidth'), h('span', {}, f.wide ? '500 Hz or 2400 Hz' : '500 Hz')),
      h('div', { class: 'body', style: 'white-space:pre-wrap' }, f.welcome));
  },
};

defs.bulletins = {
  title: 'Bulletins', icon: 'flag',
  count: () => unseen(recs(T_BULLETIN)),
  render(el) {
    const list = recs(T_BULLETIN);
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'No bulletins.'));
    const l = h('div', { class: 'list' });
    for (const r of list) {
      const k = 'b' + r.id;
      l.append(h('div', { class: 'item' + (open[k] ? ' open' : '') + (!r.seen ? ' new' : ''), onclick: () => toggle(k, r) },
        h('div', { class: 'row1' }, h('span', { class: 't' }, r.fields.title), h('span', { class: 'meta' }, stamp(r.created))),
        open[k] ? h('div', { class: 'body' }, r.fields.body) : null));
    }
    el.append(l);
  },
};

defs.boards = {
  title: 'Message boards', icon: 'users',
  count: () => unseen(recs(T_POST)),
  render(el) {
    const boards = recs(T_BOARD).slice().sort((a, b) => a.id - b.id);
    if (!boards.length) return el.append(h('div', { class: 'empty' }, 'No boards yet. Call the BBS.'));
    if (!boards.some(b => b.id === ui.board)) ui.board = boards[0].id;
    const posts = recs(T_POST);
    const tabs = h('div', { class: 'tabs' });
    for (const b of boards) {
      const n = unseen(posts.filter(p => p.fields.board === b.id));
      tabs.append(h('button', { class: ui.board === b.id ? 'on' : '', title: b.fields.about || '', onclick: () => { ui.board = b.id; frame.render(); } }, b.fields.name, n ? ` (${n})` : ''));
    }
    el.append(tabs);
    const mine = posts.filter(p => p.fields.board === ui.board);
    const top = mine.filter(p => !p.fields.reply_to || !mine.some(q => q.id === p.fields.reply_to));
    const kids = id => mine.filter(p => p.fields.reply_to === id).sort((a, b) => a.created - b.created);
    const l = h('div', { class: 'list' });
    const item = (r, depth) => {
      const k = 'p' + r.id;
      const div = h('div', { class: 'item' + (depth ? ' reply' : '') + (open[k] ? ' open' : '') + (!r.seen && r.owner !== me() ? ' new' : '') },
        h('div', { class: 'row1', onclick: () => toggle(k, r) }, h('span', { class: 't' }, r.fields.subject), h('span', { class: 'meta' }, `${r.owner} · ${ago(r.created)}`)),
        open[k] ? h('div', { class: 'body' }, r.fields.body) : null);
      if (open[k]) {
        const acts = h('div', { class: 'acts' }, h('button', { class: 'small', onclick: () => { ui.writing['reply' + r.id] = true; frame.render(); } }, icon('reply', 'sm'), ' Reply'));
        if (r.owner === me()) acts.append(h('button', { class: 'small ghost', onclick: () => del(r) }, 'Delete'));
        div.append(acts);
        if (ui.writing['reply' + r.id]) {
          const fid = 'reply' + r.id;
          if (!draft(fid).subject) draft(fid).subject = r.fields.subject.startsWith('Re: ') ? r.fields.subject : 'Re: ' + r.fields.subject;
          div.append(composer(fid, T_POST, { fixed: { board: r.fields.board, reply_to: r.id }, label: 'Post reply', done: () => { ui.writing['reply' + r.id] = false; } }));
        }
      }
      l.append(div);
      for (const c of kids(r.id)) item(c, depth + 1);
    };
    for (const r of top) item(r, 0);
    if (!top.length) l.append(h('div', { class: 'empty' }, 'Nothing on this board yet.'));
    el.append(l);
    if (ui.writing.post) el.append(h('div', { style: 'margin-top:8px' }, composer('post', T_POST, { fixed: { board: ui.board }, hide: ['reply_to'], label: 'Post', done: () => { ui.writing.post = false; } })));
    else el.append(h('div', { class: 'form' }, h('div', { class: 'buttons' }, h('button', { class: 'primary', onclick: () => { ui.writing.post = true; frame.render(); } }, icon('pencil', 'sm'), ' New post'))));
  },
};

function del(r) {
  modal('Delete?', h('div', {}, `"${r.fields.subject || r.fields.name || r.fields.title}" will be deleted from the BBS on your next call.`), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'Delete', cls: 'danger', click: () => call('user', 'queue', { kind: 'delete', body: { id: r.id } }).then(refresh) },
  ]);
}

defs.mail = {
  title: 'Mailbox', icon: 'mail',
  count: () => unseen(recs(T_MAIL).filter(m => m.fields.to === me())),
  render(el) {
    const all = recs(T_MAIL);
    const inbox = all.filter(m => m.fields.to === me());
    const sent = all.filter(m => m.owner === me());
    const tabs = h('div', { class: 'tabs' },
      ...[['inbox', `Inbox (${inbox.length})`], ['sent', `Sent (${sent.length})`], ['write', 'Write']].map(([k, l]) =>
        h('button', { class: ui.mailTab === k ? 'on' : '', onclick: () => { ui.mailTab = k; frame.render(); } }, l)));
    el.append(tabs);
    if (ui.mailTab === 'write') {
      el.append(h('div', { class: 'muted small' }, 'Mail shows only to you and the person you send it to, but anyone with a radio can hear it.'));
      el.append(composer('mail', T_MAIL, { hide: ['reply_to'], done: () => { ui.mailTab = 'sent'; } }));
      return;
    }
    const list = ui.mailTab === 'inbox' ? inbox : sent;
    if (!list.length) el.append(h('div', { class: 'empty' }, ui.mailTab === 'inbox' ? 'No mail. Log in with your code to get yours.' : 'Nothing sent.'));
    const l = h('div', { class: 'list' });
    for (const r of list) {
      const k = 'm' + r.id;
      const div = h('div', { class: 'item' + (open[k] ? ' open' : '') + (!r.seen && r.owner !== me() ? ' new' : '') },
        h('div', { class: 'row1', onclick: () => toggle(k, r) }, h('span', { class: 't' }, r.fields.subject), h('span', { class: 'meta' }, `${ui.mailTab === 'inbox' ? 'from ' + r.owner : 'to ' + r.fields.to} · ${ago(r.created)}`)),
        open[k] ? h('div', { class: 'body' }, r.fields.body) : null);
      if (open[k]) {
        const acts = h('div', { class: 'acts' });
        if (ui.mailTab === 'inbox') acts.append(h('button', { class: 'small', onclick: () => { ui.writing['mr' + r.id] = true; frame.render(); } }, icon('reply', 'sm'), ' Reply'));
        acts.append(h('button', { class: 'small ghost', onclick: () => del(r) }, 'Delete'));
        div.append(acts);
        if (ui.writing['mr' + r.id]) {
          const fid = 'mr' + r.id;
          if (!draft(fid).subject) draft(fid).subject = r.fields.subject.startsWith('Re: ') ? r.fields.subject : 'Re: ' + r.fields.subject;
          div.append(composer(fid, T_MAIL, { fixed: { to: r.owner, reply_to: r.id }, label: 'Send reply', done: () => { ui.writing['mr' + r.id] = false; } }));
        }
      }
      l.append(div);
    }
    el.append(l);
  },
};

defs.calendar = {
  title: 'Calendar', icon: 'flag',
  count: () => unseen(recs(T_EVENT)),
  render(el) {
    const list = recs(T_EVENT).slice().sort((a, b) => (a.fields.date + (a.fields.time || '')).localeCompare(b.fields.date + (b.fields.time || '')));
    let last = '';
    if (!list.length) el.append(h('div', { class: 'empty' }, 'Nothing on the calendar.'));
    for (const r of list) {
      if (r.fields.date !== last) { last = r.fields.date; el.append(h('div', { class: 'cal-day' }, dayName(r.fields.date))); }
      const k = 'e' + r.id;
      el.append(h('div', { class: 'item' + (open[k] ? ' open' : '') + (!r.seen && r.owner !== me() ? ' new' : ''), onclick: () => toggle(k, r) },
        h('div', { class: 'row1' }, h('span', { class: 't' }, r.fields.title), h('span', { class: 'badge' }, r.fields.kind)),
        h('div', { class: 'meta' }, [r.fields.time, r.fields.minutes ? `${r.fields.minutes} min` : null, r.owner].filter(Boolean).join(' · ')),
        open[k] && r.fields.details ? h('div', { class: 'body' }, r.fields.details) : null));
    }
    if (ui.writing.event) el.append(composer('event', T_EVENT, { label: 'Add', done: () => { ui.writing.event = false; } }));
    else el.append(h('div', { class: 'form' }, h('div', { class: 'buttons' }, h('button', { class: 'small', onclick: () => { ui.writing.event = true; frame.render(); } }, 'Add an event'))));
  },
};

defs.files = {
  title: 'Files', icon: 'folder',
  count: () => unseen(recs(T_FILE)),
  render(el) {
    const list = recs(T_FILE);
    const have = new Set(S.files);
    const waiting = new Set(S.outbox.filter(o => o.kind === 'fetch').map(o => o.body.id));
    const l = h('div', { class: 'list' });
    for (const r of list) {
      const acts = have.has(r.id)
        ? h('button', { class: 'small', onclick: e => { e.stopPropagation(); call('user', 'save_file', { id: r.id }); } }, 'Save...')
        : waiting.has(r.id) ? h('span', { class: 'badge' }, connected() ? 'downloading' : 'on next call')
          : h('button', { class: 'small', title: `About ${bytes(r.fields.size)} on the air`, onclick: e => { e.stopPropagation(); seen(r); call('user', 'queue', { kind: 'fetch', body: { id: r.id } }).then(refresh); } }, 'Download');
      l.append(h('div', { class: 'item' + (!r.seen && r.owner !== me() ? ' new' : '') },
        h('div', { class: 'row1' }, h('span', { class: 't mono' }, r.fields.name), r.to ? h('span', { class: 'badge gated', title: 'Private: only you and the sysop see it' }, 'private') : null, acts),
        h('div', { class: 'meta' }, [bytes(r.fields.size), r.owner, ago(r.created), r.fields.about].filter(Boolean).join(' · '))));
    }
    if (!list.length) l.append(h('div', { class: 'empty' }, 'No files.'));
    el.append(l);
    const fid = 'upload';
    el.append(h('div', { class: 'form' },
      h('div', { class: 'row' }, h('label', {}, 'About (optional)', inp(fid, 'about', { maxlength: 100 })),
        h('label', { class: 'inline', title: 'Shown only to you and the sysop' }, inp(fid, 'private', { type: 'checkbox' }, false), 'Private')),
      h('div', { class: 'buttons' }, h('span', { class: 'est' }, 'Small text files only: every byte is airtime.'),
        h('button', { onclick: async () => { await call('user', 'upload', { about: draft(fid).about || '', private: !!draft(fid).private }); clearDraft(fid); refresh(); } }, 'Upload a file...'))));
  },
};

defs.callers = {
  title: 'Last callers', icon: 'users',
  render(el) {
    const list = recs(T_CALLER);
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'Nobody yet.'));
    for (const r of list.slice(0, 15)) el.append(h('div', { class: 'stat' }, h('span', {}, r.fields.call), h('span', { class: 'v muted' }, ago(r.created))));
  },
};

defs.outbox = {
  title: 'Outbox', icon: 'export',
  count: () => S?.outbox?.filter(o => o.state === 'failed').length || 0,
  render(el) {
    const list = S.outbox;
    if (!list.length) return el.append(h('div', { class: 'empty' }, 'Nothing waiting.'));
    for (const o of list) {
      const t = o.kind === 'submit' ? (tplOf(o.body.tpl)?.name || 'item') : o.kind;
      const what = o.body?.fields?.subject || o.body?.fields?.title || o.body?.name || (o.kind === 'fetch' ? `file #${o.body.id}` : '');
      el.append(h('div', { class: 'item' },
        h('div', { class: 'row1' }, h('span', { class: 't' }, `${t}${what ? ': ' + what : ''}`),
          h('span', { class: 'badge ' + (o.state === 'failed' ? 'bad' : o.state === 'sent' ? 'ok' : '') }, o.state)),
        o.note ? h('div', { class: 'meta', style: 'white-space:normal' }, o.note) : null,
        h('div', { class: 'acts' },
          o.state === 'failed' ? h('button', { class: 'small', onclick: () => call('user', 'retry', { local: o.local }).then(refresh) }, 'Try again') : null,
          o.state !== 'sent' ? h('button', { class: 'small ghost', onclick: () => call('user', 'unqueue', { local: o.local }).then(refresh) }, 'Remove') : null)));
    }
  },
};

defs.log = {
  title: 'Frame log', icon: 'hash',
  render(el) {
    const l = h('div', { class: 'log' });
    for (const x of (S.log || []).slice(0, 80)) {
      l.append(h('div', { class: 'ln' }, h('span', { class: 'muted' }, x.t.toFixed(0) + 's'), h('span', { class: x.dir }, x.dir), h('span', {}, x.what), h('span', { class: 'b' }, x.bytes ? x.bytes + ' B' : '')));
    }
    if (!S.log?.length) l.append(h('div', { class: 'empty' }, 'Every message on the link shows here with its size.'));
    el.append(l);
  },
};

/// A tile the sysop designed.
function customDef(t) {
  return {
    title: t.name, icon: 'form',
    count: () => unseen(recs(t.id)),
    render(el) {
      el.append(h('div', { class: 'muted small' }, t.to_sysop ? 'What you send here goes to the sysop only.' : 'Shared with everyone on the BBS.'));
      const list = recs(t.id);
      for (const r of list.slice(0, 20)) {
        const vals = t.fields.filter(f => f.key in r.fields).map(f => `${f.label}: ${f.type === 'bool' ? (r.fields[f.key] ? 'yes' : 'no') : r.fields[f.key]}`);
        el.append(h('div', { class: 'item' + (!r.seen && r.owner !== me() ? ' new' : ''), onclick: () => seen(r) },
          h('div', { class: 'row1' }, h('span', { class: 't' }, r.owner), h('span', { class: 'meta' }, ago(r.created))),
          h('div', { class: 'meta', style: 'white-space:normal' }, vals.join(' · '))));
      }
      if (t.users_post) el.append(composer('c' + t.id, t.id, { label: 'Send' }));
    },
  };
}

// =====================================================================================

function syncDefs() {
  for (const t of S.templates.filter(t => !t.builtin)) defs['t' + t.id] = customDef(t);
  for (const k of Object.keys(defs)) if (k.startsWith('t') && !S.templates.some(t => 't' + t.id === k)) delete defs[k];
}

/// New tiles from the BBS: offer each once, in a pop-up.
function offerTiles() {
  if (modalOpen()) return;
  const offered = new Set(S.tiles_offered || []);
  const t = S.templates.find(t => !t.builtin && !offered.has(t.id));
  if (!t) return;
  offered.add(t.id);
  call('user', 'tiles_offered', { ids: [...offered] }).catch(() => { });
  S.tiles_offered = [...offered];
  const id = 't' + t.id;
  if (frame.placed().includes(id)) return;
  modal(`New tile: ${t.name}`, h('div', {},
    h('p', {}, `${S.bbs_call} has a new tile. ${t.users_post ? 'You can fill it in and send it' + (t.to_sysop ? ' to the sysop.' : '.') : 'The sysop posts to it.'}`),
    h('div', { class: 'muted small' }, 'Fields: ' + t.fields.map(f => f.label).join(', ')),
    h('p', { class: 'muted small' }, 'You can add it later from the Tiles button.')), [
    { label: 'Not now', cls: 'ghost', click: () => setTimeout(offerTiles, 50) },
    { label: 'Add to the right column', click: () => { frame.add(id, 'right'); setTimeout(offerTiles, 50); } },
    { label: 'Add to this page', cls: 'primary', click: () => { frame.add(id); setTimeout(offerTiles, 50); } },
  ]);
}

function topbar() {
  $('bbsName').textContent = info().name ? `${info().name} · ${S.bbs_call}` : S.bbs_call;
  const btn = $('btnConnect');
  btn.textContent = connected() ? 'Disconnect' : 'Connect';
  btn.className = connected() ? '' : 'primary';
  btn.onclick = () => connected() ? call('user', 'disconnect') : me() ? connect() : toast('Set your callsign first.');
  linkBar();
}

function linkBar() {
  const st = linkStatus;
  const ls = $('linkState');
  if (connected() && st) {
    ls.innerHTML = '';
    ls.append(h('span', { class: 'dot ' + (st.phase === 'up' ? 'up' : 'mid') }), `${st.phase === 'connecting' ? 'Connecting to' : st.phase === 'closing' ? 'Disconnecting from' : 'Connected to'} ${S.bbs_call}`);
    const tx = $('txPill');
    tx.classList.toggle('hidden', !st.keyed);
    tx.className = 'pill ' + (st.keyed === 'user' ? 'tx' : 'accent') + (st.keyed ? '' : ' hidden');
    tx.textContent = st.keyed === 'user' ? 'TX' : 'RX';
  } else {
    ls.innerHTML = '';
    ls.append(h('span', { class: 'dot' }), 'Not connected');
    $('txPill').classList.add('hidden');
  }
  const tl = $('timeLeft');
  if (connected() && sessionEnd) {
    const left = (sessionEnd - Date.now()) / 1000;
    tl.textContent = `${mmss(left)} left`;
    tl.className = 'pill ' + (left < 60 ? 'bad' : left < 300 ? 'warn' : '');
    const t = $('tileTimeLeft');
    if (t) t.textContent = mmss(left);
  } else tl.classList.add('hidden');
}

async function refresh() {
  S = await invoke('act', { side: 'user', action: 'snapshot', args: {} });
  linkStatus = S.connected ? S.call_status : null;
  showVersion(S.version);
  syncDefs();
  if (!frame) {
    const layout = S.layout?.pages ? S.layout : DEFAULT_LAYOUT();
    frame = new Frame({ defs, layout, onSave: l => call('user', 'save_layout', { layout: l }).catch(() => { }) });
    frame.reset = () => { frame.layout = DEFAULT_LAYOUT(); frame.save(); frame.render(); };
    bindFrameButtons(frame);
  }
  topbar();
  frame.render();
  offerTiles();
}

function onEvents(list) {
  for (const e of list) {
    switch (e.kind) {
      case 'logged_in': {
        if (!e.status.endsWith?.('soon')) sessionEnd = Date.now() + e.session_s * 1000;
        const msg = {
          ok: ['Logged in.', 'ok'], guest: ['Connected as a guest: public content only.', ''], bad_code: ['Wrong or already-used code. Connected as a guest.', 'bad'],
          locked: [`Too many wrong codes. Locked for ${Math.ceil(e.wait_s / 60)} min; connected as a guest.`, 'bad'], pending: ['Your sign-up is waiting for the sysop. Connected as a guest.', ''],
          too_soon: [`Too soon: wait ${mmss(e.wait_s)} before calling again.`, 'bad'], refused: ['The BBS refused this callsign.', 'bad'],
        }[e.status] || [e.status, ''];
        toast(msg[0], msg[1]);
        if (Math.abs(e.clock_off_s) > 20) toast(`Your clock is ${Math.abs(e.clock_off_s)} s ${e.clock_off_s > 0 ? 'behind' : 'ahead of'} the BBS. Codes need both within about 30 s.`, 'bad', 10000);
        break;
      }
      case 'synced': if (e.got) toast(`Got ${e.got} new or changed item${e.got === 1 ? '' : 's'}.`, 'ok'); break;
      case 'sent': toast(`Sent: ${e.what}.`, 'ok', 3000); break;
      case 'failed': toast(`Not accepted: ${e.why}`, 'bad', 8000); break;
      case 'notice': toast(e.text, '', 8000); break;
      case 'file_ready': toast(`Downloaded ${e.name}. Save it from the Files tile.`, 'ok'); break;
      case 'ended': toast(e.why, '', 8000); sessionEnd = 0; break;
    }
  }
}

document.addEventListener('DOMContentLoaded', async () => {
  $('frame').outerHTML = frameHtml();
  listen('changed', () => refresh());
  listen('events', onEvents);
  listen('link', p => { linkStatus = p.status; if (S) S.connected = p.connected; linkBar(); });
  setInterval(() => { if (frame && linkStatus) frame.renderTile('link'); }, 1000);
  listen('error', e => toast(String(e), 'bad'));
  setInterval(linkBar, 1000);
  await refresh();
});
