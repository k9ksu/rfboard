// RFBOARD UI helpers shared by the user and sysop windows: talking to the Rust core,
// toasts, modals, forms that survive refreshes, and the tile frame
// (narrow | wide pages that swipe | narrow) with drag and drop.
'use strict';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const listen = (ev, f) => T.event.listen(ev, e => f(e.payload));
const $ = id => document.getElementById(id);

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

function h(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k === 'html') e.innerHTML = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? '' : v);
  }
  for (const k of kids.flat()) if (k != null && k !== false) e.append(k instanceof Node ? k : document.createTextNode(k));
  return e;
}

function icon(name, cls) {
  const s = document.createElement('span');
  s.innerHTML = ic(name, cls);
  return s.firstChild || s;
}

function toast(text, kind = '', ms = 5000) {
  const t = h('div', { class: 'toast ' + kind }, text);
  $('toasts').append(t);
  setTimeout(() => t.remove(), ms);
}

async function call(side, action, args = {}) {
  try {
    return await invoke('act', { side, action, args });
  } catch (e) {
    toast(String(e), 'bad', 7000);
    throw e;
  }
}

// ---- time ----
function ago(unix) {
  const s = Math.floor(Date.now() / 1000) - unix;
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}
function stamp(unix) {
  const d = new Date(unix * 1000);
  return d.toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}
function mmss(s) {
  s = Math.max(0, Math.round(s));
  const m = Math.floor(s / 60);
  return m >= 60 ? `${Math.floor(m / 60)}:${String(m % 60).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}` : `${m}:${String(s % 60).padStart(2, '0')}`;
}
function bytes(n) {
  return n >= 10240 ? `${(n / 1024).toFixed(0)} KB` : n >= 1024 ? `${(n / 1024).toFixed(1)} KB` : `${n} B`;
}
function dayName(iso) {
  const [y, m, d] = iso.split('-').map(Number);
  const dt = new Date(y, m - 1, d);
  const today = new Date(); today.setHours(0, 0, 0, 0);
  const diff = Math.round((dt - today) / 86400000);
  if (diff === 0) return 'Today';
  if (diff === 1) return 'Tomorrow';
  return dt.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' });
}

// ---- modal ----
function modal(title, body, buttons = [{ label: 'Close' }]) {
  const m = $('modal');
  m.innerHTML = '';
  const box = h('div', { class: 'modal-body' }, h('h2', {}, title), body);
  const row = h('div', { class: 'buttons' });
  for (const b of buttons) {
    row.append(h('button', { class: b.cls || '', onclick: async () => { if (b.click && (await b.click()) === false) return; closeModal(); } }, b.label));
  }
  box.append(row);
  m.append(box);
  m.classList.remove('hidden');
  m.onclick = e => { if (e.target === m) closeModal(); };
  const f = box.querySelector('input, textarea, select');
  if (f) setTimeout(() => f.focus(), 30);
}
function closeModal() { $('modal').classList.add('hidden'); $('modal').innerHTML = ''; }
function modalOpen() { return !$('modal').classList.contains('hidden'); }

function menu(x, y, items) {
  const m = $('menu');
  m.innerHTML = '';
  for (const it of items) {
    if (it === '-') { m.append(h('div', { class: 'sep' })); continue; }
    if (it.hdr) { m.append(h('div', { class: 'hdr' }, it.hdr)); continue; }
    m.append(h('div', { class: 'mi', onclick: () => { hideMenu(); it.click(); } }, it.label, it.hint ? h('span', { class: 'hint' }, it.hint) : null));
  }
  m.classList.remove('hidden');
  const r = m.getBoundingClientRect();
  m.style.left = Math.min(x, innerWidth - r.width - 8) + 'px';
  m.style.top = Math.min(y, innerHeight - r.height - 8) + 'px';
  setTimeout(() => document.addEventListener('click', hideMenu, { once: true }), 0);
}
function hideMenu() { $('menu').classList.add('hidden'); }

// ---- forms that keep what you typed across refreshes ----
const drafts = {};
function draft(fid) { return (drafts[fid] ||= {}); }
function clearDraft(fid) { delete drafts[fid]; }

/// An input bound to drafts[fid][key].
function inp(fid, key, attrs = {}, def = '') {
  const d = draft(fid);
  if (!(key in d)) d[key] = def;
  const tag = attrs.tag || 'input';
  const e = h(tag, { ...attrs, tag: null, 'data-fid': fid, 'data-k': key });
  if (tag === 'select') {
    for (const o of attrs.options || []) e.append(h('option', { value: o.value ?? o }, o.label ?? o));
    e.removeAttribute('options');
  }
  if (attrs.type === 'checkbox') e.checked = !!d[key];
  else e.value = d[key] ?? '';
  e.addEventListener(tag === 'select' || attrs.type === 'checkbox' ? 'change' : 'input', () => {
    d[key] = attrs.type === 'checkbox' ? e.checked : e.value;
    if (attrs.onchange2) attrs.onchange2();
  });
  return e;
}

/// A form for a tile type, from its template's fields.
function fieldInput(fid, f, opts = {}) {
  const k = f.key;
  let e;
  switch (f.type) {
    case 'text': e = f.long ? inp(fid, k, { tag: 'textarea', rows: 4, maxlength: 8000 }) : inp(fid, k, { maxlength: 200 }); break;
    case 'int': e = inp(fid, k, { type: 'number', min: f.min, max: f.max, step: 1 }); break;
    case 'choice': e = inp(fid, k, { tag: 'select', options: f.options }, f.options[0]); break;
    case 'date': e = inp(fid, k, { type: 'date' }); break;
    case 'time': e = inp(fid, k, { type: 'time' }); break;
    case 'call': e = inp(fid, k, { maxlength: 12, style: 'text-transform:uppercase', list: opts.callList || null }); break;
    case 'bool': return h('label', { class: 'inline' }, inp(fid, k, { type: 'checkbox' }, false), f.label);
    case 'ref': e = inp(fid, k, { tag: 'select', options: (opts.refOptions?.(f.tpl) || []) }, (opts.refOptions?.(f.tpl) || [{}])[0]?.value ?? ''); break;
    default: e = inp(fid, k);
  }
  return h('label', {}, f.label + (f.optional ? ' (optional)' : ''), e);
}

/// Turns a draft into field values for the core.
function draftFields(fid, tpl) {
  const d = draft(fid), out = {};
  for (const f of tpl.fields) {
    let v = d[f.key];
    if (v === undefined || v === '' || v === null) { if (f.type === 'bool') out[f.key] = false; continue; }
    if (f.type === 'int' || f.type === 'ref') v = Number(v);
    if (f.type === 'call') v = String(v).toUpperCase().trim();
    out[f.key] = v;
  }
  return out;
}

/// Remembers which input had focus, to put it back after a re-render.
function keepFocus(render) {
  const a = document.activeElement;
  const fid = a?.dataset?.fid, k = a?.dataset?.k;
  const sel = a && 'selectionStart' in a ? [a.selectionStart, a.selectionEnd] : null;
  const scrolls = [...document.querySelectorAll('.col, .page')].map(e => e.scrollTop);
  render();
  [...document.querySelectorAll('.col, .page')].forEach((e, i) => { if (scrolls[i] != null) e.scrollTop = scrolls[i]; });
  if (fid) {
    const e = document.querySelector(`[data-fid="${CSS.escape(fid)}"][data-k="${CSS.escape(k)}"]`);
    if (e) { e.focus(); if (sel) try { e.setSelectionRange(sel[0], sel[1]); } catch { } }
  }
}

// ---- the tile frame ----
// layout: { left: [ids], right: [ids], pages: [{ name, tiles: [ids] }], folded: {id: true}, page: index }
class Frame {
  constructor({ defs, layout, onSave }) {
    this.defs = defs;          // id -> { title, icon, render(el), count() }
    this.layout = layout;
    this.onSave = onSave;
    this.drag = null;
    this.bindSwipe();
  }

  save() { this.onSave?.(this.layout); }
  placed() { return [...this.layout.left, ...this.layout.right, ...this.layout.pages.flatMap(p => p.tiles)]; }

  tile(id) {
    const d = this.defs[id];
    if (!d) return null;
    const folded = this.layout.folded?.[id];
    const n = d.count?.() || 0;
    const el = h('div', { class: 'tile' + (folded ? ' folded' : ''), 'data-tile': id });
    const grip = h('span', { class: 'grip', title: 'Drag to move' }, icon('grip', 'sm'));
    grip.addEventListener('mousedown', () => el.setAttribute('draggable', 'true'));
    el.addEventListener('dragstart', e => { this.drag = id; el.classList.add('dragging'); e.dataTransfer.setData('text/plain', id); });
    el.addEventListener('dragend', () => { el.classList.remove('dragging'); el.removeAttribute('draggable'); this.drag = null; document.querySelectorAll('.over').forEach(x => x.classList.remove('over')); });
    el.append(h('div', { class: 'tile-head' },
      grip,
      d.icon ? icon(d.icon, 'sm') : null,
      h('span', { class: 'title', onclick: () => this.fold(id) }, d.title),
      n ? h('span', { class: 'count', title: 'New since you last looked' }, n) : null,
      h('button', { class: 'icon-btn', title: folded ? 'Open' : 'Fold', onclick: () => this.fold(id) }, icon(folded ? 'down' : 'up', 'sm')),
      d.fixed ? null : h('button', { class: 'icon-btn', title: 'Take off the screen (add it back from Tiles)', onclick: () => this.remove(id) }, icon('x', 'sm'))));
    const body = h('div', { class: 'tile-body' });
    if (!folded) try { d.render(body); } catch (e) { body.append(h('div', { class: 'error' }, String(e))); console.error(e); }
    el.append(body);
    return el;
  }

  /// Redraws one tile in place (for live numbers), leaving the rest alone.
  renderTile(id) {
    const old = document.querySelector(`.tile[data-tile="${CSS.escape(id)}"]`);
    const t = old && this.tile(id);
    if (t) old.replaceWith(t);
  }

  fold(id) {
    this.layout.folded ||= {};
    this.layout.folded[id] = !this.layout.folded[id];
    this.save();
    this.render();
  }

  remove(id) {
    const L = this.layout;
    L.left = L.left.filter(x => x !== id);
    L.right = L.right.filter(x => x !== id);
    for (const p of L.pages) p.tiles = p.tiles.filter(x => x !== id);
    this.save();
    this.render();
  }

  /// Puts a tile at the end of a column: 'left', 'right' or a page index.
  add(id, where) {
    this.remove(id);
    const L = this.layout;
    if (where === 'left') L.left.push(id);
    else if (where === 'right') L.right.push(id);
    else {
      const i = Math.min(where ?? L.page ?? 0, L.pages.length - 1);
      L.pages[i].tiles.push(id);
    }
    this.save();
    this.render();
  }

  dropZone(el, list) {
    el.classList.add('drop-col');
    el.addEventListener('dragover', e => { if (!this.drag) return; e.preventDefault(); el.classList.add('over'); });
    el.addEventListener('dragleave', e => { if (!el.contains(e.relatedTarget)) el.classList.remove('over'); });
    el.addEventListener('drop', e => {
      e.preventDefault();
      el.classList.remove('over');
      const id = this.drag;
      if (!id) return;
      const target = e.target.closest('.tile');
      const before = target && target.dataset.tile !== id ? target.dataset.tile : null;
      this.remove(id);
      const arr = list();
      const i = before ? arr.indexOf(before) : -1;
      if (i >= 0) arr.splice(i, 0, id); else arr.push(id);
      this.save();
      this.render();
    });
  }

  render() {
    keepFocus(() => this.renderNow());
  }

  renderNow() {
    const L = this.layout;
    L.page = Math.min(L.page || 0, L.pages.length - 1);
    for (const side of ['left', 'right']) {
      const col = $(side + 'Tiles');
      col.innerHTML = '';
      for (const id of L[side]) { const t = this.tile(id); if (t) col.append(t); }
      if (!col.dataset.zone) { this.dropZone(col, () => this.layout[side]); col.dataset.zone = 1; }
    }
    const track = $('track');
    track.innerHTML = '';
    L.pages.forEach((p, i) => {
      const pg = h('div', { class: 'page', 'data-page': i });
      const zone = h('div', { style: 'min-height: 100%' });
      for (const id of p.tiles) { const t = this.tile(id); if (t) zone.append(t); }
      if (!p.tiles.length) zone.append(h('div', { class: 'empty' }, 'An empty page. Drag tiles here, or add one from Tiles.'));
      this.dropZone(zone, () => this.layout.pages[i].tiles);
      pg.append(zone);
      track.append(pg);
    });
    track.style.transform = `translateX(${-100 * L.page}%)`;
    const dots = $('pageDots');
    dots.innerHTML = '';
    L.pages.forEach((p, i) => {
      const d = h('button', { class: 'pagedot' + (i === L.page ? ' on' : ''), title: p.name, onclick: () => this.go(i) });
      d.addEventListener('dragover', e => { if (this.drag) { e.preventDefault(); this.go(i); } });
      dots.append(d);
    });
    $('pageName').textContent = L.pages[L.page]?.name || '';
  }

  go(i) {
    const L = this.layout;
    i = Math.max(0, Math.min(L.pages.length - 1, i));
    if (i === L.page) return;
    L.page = i;
    this.save();
    $('track').style.transform = `translateX(${-100 * i}%)`;
    [...$('pageDots').children].forEach((d, j) => d.classList.toggle('on', j === i));
    $('pageName').textContent = L.pages[i].name;
    this.onPage?.(i);
  }

  addPage(name) {
    this.layout.pages.push({ name: name || `Page ${this.layout.pages.length + 1}`, tiles: [] });
    this.layout.page = this.layout.pages.length - 1;
    this.save();
    this.render();
  }

  removePage(i) {
    const L = this.layout;
    if (L.pages.length <= 1) return toast('The middle needs at least one page.');
    const [p] = L.pages.splice(i, 1);
    L.pages[Math.max(0, i - 1)].tiles.push(...p.tiles);
    L.page = Math.max(0, i - 1);
    this.save();
    this.render();
  }

  movePage(i, by) {
    const L = this.layout, j = i + by;
    if (j < 0 || j >= L.pages.length) return;
    [L.pages[i], L.pages[j]] = [L.pages[j], L.pages[i]];
    L.page = j;
    this.save();
    this.render();
  }

  bindSwipe() {
    const pages = $('pages');
    let acc = 0, timer = 0;
    pages.addEventListener('wheel', e => {
      if (Math.abs(e.deltaX) <= Math.abs(e.deltaY)) return;
      e.preventDefault();
      acc += e.deltaX;
      clearTimeout(timer);
      timer = setTimeout(() => { acc = 0; }, 180);
      if (Math.abs(acc) > 80) { this.go(this.layout.page + Math.sign(acc)); acc = 0; }
    }, { passive: false });
    let start = null;
    pages.addEventListener('pointerdown', e => {
      if (e.pointerType === 'mouse' || e.target.closest('input, textarea, select, button')) return;
      start = { x: e.clientX, y: e.clientY };
    });
    pages.addEventListener('pointerup', e => {
      if (!start) return;
      const dx = e.clientX - start.x, dy = e.clientY - start.y;
      start = null;
      if (Math.abs(dx) > 60 && Math.abs(dx) > 2 * Math.abs(dy)) this.go(this.layout.page - Math.sign(dx));
    });
    document.addEventListener('keydown', e => {
      if (e.target.closest?.('input, textarea, select') || modalOpen()) return;
      if (e.key === 'ArrowLeft' || e.key === 'PageUp') this.go(this.layout.page - 1);
      if (e.key === 'ArrowRight' || e.key === 'PageDown') this.go(this.layout.page + 1);
    });
    $('pagePrev').onclick = () => this.go(this.layout.page - 1);
    $('pageNext').onclick = () => this.go(this.layout.page + 1);
  }
}

function frameHtml() {
  return `
  <main class="layout">
    <aside class="col left"><div id="leftTiles"></div><div id="version" class="version"></div></aside>
    <section class="mid">
      <div class="pagebar">
        <button id="pagePrev" class="icon-btn" title="Previous page (Left arrow)">&#8249;</button>
        <div id="pageDots" class="pagedots"></div>
        <button id="pageNext" class="icon-btn" title="Next page (Right arrow)">&#8250;</button>
        <span id="pageName" class="pagename"></span>
        <span class="spacer"></span>
        <button id="btnPage" class="ghost small" title="Add, rename, move or remove pages">Pages</button>
        <button id="btnTiles" class="ghost small" title="Put tiles back on the screen">Tiles</button>
      </div>
      <div id="pages" class="pages"><div id="track" class="track"></div></div>
    </section>
    <aside class="col right"><div id="rightTiles"></div></aside>
  </main>
  <div id="menu" class="menu hidden"></div>
  <div id="modal" class="modal hidden" role="dialog" aria-modal="true"></div>
  <div id="toasts" class="toasts"></div>`;
}

/// The Pages and Tiles buttons.
function bindFrameButtons(frame) {
  $('btnPage').onclick = e => {
    const L = frame.layout, i = L.page;
    menu(e.clientX - 160, e.clientY + 10, [
      { hdr: `Page: ${L.pages[i].name}` },
      { label: 'Add a page', click: () => askName('New page', '', n => frame.addPage(n)) },
      { label: 'Rename this page', click: () => askName('Rename page', L.pages[i].name, n => { L.pages[i].name = n; frame.save(); frame.render(); }) },
      { label: 'Move this page left', click: () => frame.movePage(i, -1) },
      { label: 'Move this page right', click: () => frame.movePage(i, 1) },
      { label: 'Remove this page', hint: 'its tiles move', click: () => frame.removePage(i) },
    ]);
  };
  $('btnTiles').onclick = e => {
    const placed = new Set(frame.placed());
    const off = Object.keys(frame.defs).filter(id => !placed.has(id));
    const items = [{ hdr: off.length ? 'Not on the screen' : 'Every tile is on the screen' }];
    for (const id of off) {
      items.push({ label: frame.defs[id].title, hint: 'this page', click: () => frame.add(id) });
      items.push({ label: '  ... left column', click: () => frame.add(id, 'left') });
      items.push({ label: '  ... right column', click: () => frame.add(id, 'right') });
    }
    items.push('-', { label: 'Reset to the standard layout', click: () => frame.reset?.() });
    menu(e.clientX - 200, e.clientY + 10, items);
  };
}

function askName(title, value, done) {
  const fid = 'ask-' + title;
  clearDraft(fid);
  draft(fid).v = value;
  modal(title, h('div', { class: 'form' }, inp(fid, 'v', { maxlength: 30 })), [
    { label: 'Cancel', cls: 'ghost' },
    { label: 'OK', cls: 'primary', click: () => { const v = (draft(fid).v || '').trim(); if (v) done(v); } },
  ]);
}

function showVersion(v) {
  if (v && $('version')) $('version').textContent = `RFBOARD ${v.version} · ${v.commit} · ${v.date} · GPLv3 · K9KSU`;
}
