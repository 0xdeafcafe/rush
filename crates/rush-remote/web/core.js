'use strict';
// Rush's web app: your sessions, on this machine and the others it knows,
// from a phone or a browser, in rush's own look. Plain JS and app.css.
// This file is what the screens share: words and markdown, asking the
// machines, their live lists, and the small pieces of interface.
// lists.js has the lists and forms, session.js a session, app.js the start.
//
// Routes are the hash, and the hash alone says what's on screen: #/ every
// machine's sessions, #/s/<machine>/<id> one, #/new, #/feed, #/devices,
// #/accounts.
// Each screen is a scope: leaving it ends its streams and timers, and
// anything still in flight from it is dropped, so nothing late ever draws
// over the screen you're on. A request always names its machine.

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[c]));
const el = html => { const t = document.createElement('template'); t.innerHTML = html.trim(); return t.content.firstElementChild; };
const enc = encodeURIComponent;
const plural = (n, one, many = one + 's') => `${n} ${n === 1 ? one : many}`;

// a finger, with no keyboard to hand: nothing brings one up but a tap
const touchQ = matchMedia('(hover: none) and (pointer: coarse)');
const wideQ = matchMedia('(min-width: 1100px)');
const phoneQ = matchMedia('(max-width: 700px)');

// what this browser remembers; a private window may refuse
const kept = {
  get(k, d) { try { return JSON.parse(localStorage.getItem('rush.' + k)) ?? d; } catch { return d; } },
  set(k, v) { try { v === undefined || v === '' ? localStorage.removeItem('rush.' + k) : localStorage.setItem('rush.' + k, JSON.stringify(v)); } catch {} },
  forget(pre) { try { Object.keys(localStorage).filter(k => k.startsWith('rush.' + pre)).forEach(k => localStorage.removeItem(k)); } catch {} },
};

// ── asking a machine ──
// machines are this one (the hub, which signs you in) and its peers, asked
// through it. A machine is always passed along, never a picked one: a late
// answer or a stale link can't reach the wrong one.
let machines = [], me = '';
const hub = () => machines.find(m => m.self) || machines[0];
const baseOf = m => m.self ? '' : '/m/' + enc(m.name);
// What went wrong, in words. sure: the machine said no, so nothing was done;
// otherwise a write may have got there with only its answer lost.
class Refused { constructor(words, sure) { this.words = words; this.sure = sure; } toString() { return this.words; } }
// GET reads are safe to repeat; writes are sent once and never retried
// (a send that was delivered but unanswered would be sent twice).
let writes = 0; // under way
const ask = (m, p, o = {}) => o.method ? (writes++, request(m, p, o).finally(() => { writes--; })) : request(m, p, o);
const request = (m, p, o) => fetch(baseOf(m) + '/api' + p, o.method ? o : {signal: AbortSignal.timeout(20000), ...o}).then(async r => {
  if (r.status === 401) throw 401;
  if (!r.ok) throw new Refused((await r.json().catch(() => ({}))).error || r.statusText, r.status < 500);
  return r;
}, e => { throw new Refused(e.name === 'TimeoutError' ? `${m.name} didn't answer` : `can't reach ${m.self ? 'rush' : m.name}`, false); });
const askJson = (m, p) => ask(m, p).then(r => r.json());
const tell = (m, p, b) => ask(m, p, {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(b), signal: AbortSignal.timeout(60000)});
const failed = e => e === 401 ? signIn() : toast(String(e), 'bad');
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js');

// the rush bottle, as the header draws it, a pixel to a cell
const bottle = (cls = 'bottle') => `<svg class="${cls}" viewBox="0 0 6 10" shape-rendering="crispEdges" aria-hidden="true">
  <rect width="6" height="1" fill="#707074"/><rect y="1" width="6" height="1" fill="#404044"/><rect y="2" width="6" height="1" fill="#58585c"/>
  <rect x="1" y="3" width="4" height="1" fill="#9a4c14"/><rect y="4" width="6" height="1" fill="#9a4c14"/><rect y="5" width="6" height="3" fill="#fad61e"/>
  <rect x="1" y="6" width="4" height="1" fill="#d61c18"/><rect y="8" width="6" height="1" fill="#9a4c14"/><rect y="9" width="6" height="1" fill="#542606"/></svg>`;

// ── words ──
const ago = t => {
  if (!t || t.startsWith('0001')) return '';
  const s = (Date.now() - new Date(t)) / 1000;
  if (s < 45) return 'now';
  if (s < 3600) return Math.round(s / 60) + 'm';
  if (s < 86400) return Math.round(s / 3600) + 'h';
  if (s < 7 * 86400) return Math.round(s / 86400) + 'd';
  return new Date(t).toLocaleDateString([], {day: 'numeric', month: 'short'});
};
const home = p => String(p || '').replace(/^\/(Users|home)\/[^/]+/, '~');
// the project a folder is of, by name: a worktree is its repository's
const repo = cwd => home(String(cwd || '').split(/\/\.(?:(?:claude|rush)\/)?worktrees\//)[0]).replace(/\/+$/, '');
const project = cwd => { const p = repo(cwd); return p === '~' ? 'home' : p.split('/').pop(); };
const icons = {
  back: 'M15 5l-7 7 7 7', plus: 'M12 5v14M5 12h14', more: 'M5 12h.01M12 12h.01M19 12h.01', send: 'M12 19V5M5 12l7-7 7 7',
  down: 'M12 5v14M5 12l7 7 7-7', line: 'M20 5v7a3 3 0 0 1-3 3H5M9 11l-4 4 4 4', stop: 'M8 8h8v8H8z', close: 'M6 6l12 12M18 6L6 18',
};
const icon = n => `<svg class="icon icon-${n}" viewBox="0 0 24 24" aria-hidden=true><path d="${icons[n]}"/></svg>`;
const money = n => n ? '$' + n.toFixed(2) : '';
const agentName = k => ({'': 'Claude', claude: 'Claude', codex: 'Codex', gemini: 'Gemini', kimi: 'Kimi',
  glm: 'GLM', 'glm-claude': 'GLM (Claude Code)', 'glm-pi': 'GLM (Pi)', antigravity: 'Antigravity'}[k || ''] || k);
// a Claude model by the name people use; any other as it's given
const modelName = id => { const x = String(id || '').match(/^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?!\d)/); return x ? x[1][0].toUpperCase() + x[1].slice(1) + ' ' + x[2] + (x[3] ? '.' + x[3] : '') + (/\[1m\]$/.test(id) ? ' · 1M' : '') : id || ''; };
const marks = {blocked: '●', working: '✻', starting: '✻', idle: '◆', asleep: '◇', stopped: '·'};
const stateWords = (st, needs) => st === 'blocked' ? 'needs ' + (needs || 'you') : st;
const state = (st, needs) => `<span class="st-${esc(st)}"><i>${marks[st] || '·'}</i> ${esc(stateWords(st, needs))}</span>`;
// what an agent says it's at, as a line of words: no markdown, and no
// start of a script, which reads as noise
const atWords = s => { const t = String(s || '').replace(/[*`#]+/g, '').replace(/\s+/g, ' ').trim(); return /^running\s+\S*[(){}$=;|]/.test(t) ? 'running a script' : t; };
// a tool by its name as words: mcp__rush__contact_sheet is "contact sheet"
const toolWords = n => { const own = String(n || '').startsWith('mcp__') ? n.split('__').pop() : String(n || ''); return own.replace(/_/g, ' ').replace(/([a-z])([A-Z])/g, (_, a, b) => a + ' ' + b.toLowerCase()); };
const atWork = st => st === 'working' || st === 'starting';
// md is the markdown agents write: fenced code, headings, lists, tables,
// quotes, rules and paragraphs; inline code, bold, italic, strikethrough and
// links. Everything is escaped first; only http(s) links become anchors, and
// a link to a file on the machine is its words, with the path on hover.
const mdInline = t => {
  const codes = [];
  t = t.replace(/`([^`\n]+)`/g, (_, c) => { codes.push(c); return `\u0000${codes.length - 1}\u0000`; });
  t = t
    .replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target=_blank rel=noopener>$1</a>')
    .replace(/\[([^\]\n]+)\]\(((?:file:\/\/|~?\/|\.{0,2}\/)[^\s)]+)\)/g, '<span class=path title="$2">$1</span>')
    .replace(/\*\*([^*\n]+)\*\*/g, '<b>$1</b>')
    .replace(/(^|[^\w*])\*([^*\n]+)\*(?!\w)/g, '$1<i>$2</i>')
    .replace(/(^|[^\w])_([^_\n]+)_(?!\w)/g, '$1<i>$2</i>')
    .replace(/~~([^~\n]+)~~/g, '<s>$1</s>');
  return t.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[+i]}</code>`);
};
// mdBlocks is it a block at a time, an element each, so a reply being
// written changes only its last.
const mdBlocks = src => {
  const L = esc(src).split('\n'), out = [];
  const cells = r => r.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map(c => c.trim());
  for (let i = 0; i < L.length;) {
    const l = L[i];
    let m;
    if ((m = l.match(/^\s*(```|~~~)/))) {
      const fence = m[1], body = [];
      for (i++; i < L.length && !L[i].trim().startsWith(fence); i++) body.push(L[i]);
      i++;
      out.push(`<pre>${body.join('\n')}</pre>`);
    } else if (!l.trim()) {
      i++;
    } else if ((m = l.match(/^\s*(#{1,6})\s+(.*)$/))) {
      out.push(`<h${m[1].length} class=md-h>${mdInline(m[2])}</h${m[1].length}>`); i++;
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(l)) {
      out.push('<hr>'); i++;
    } else if (/^\s*\|.*\|\s*$/.test(l) && i + 1 < L.length && /^\s*\|?\s*:?-{2,}/.test(L[i + 1])) {
      const head = cells(l), rows = [];
      for (i += 2; i < L.length && /^\s*\|.*\|\s*$/.test(L[i]); i++) rows.push(cells(L[i]));
      out.push(`<div class=md-table><table><thead><tr>${head.map(c => `<th>${mdInline(c)}</th>`).join('')}</tr></thead><tbody>${rows.map(r => `<tr>${r.map(c => `<td>${mdInline(c)}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`);
    } else if (/^\s*&gt;/.test(l)) {
      const q = [];
      for (; i < L.length && /^\s*&gt;/.test(L[i]); i++) q.push(L[i].replace(/^\s*&gt;\s?/, ''));
      out.push(`<blockquote>${md(q.join('\n').replace(/&gt;/g, '>').replace(/&lt;/g, '<').replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, '&'))}</blockquote>`);
    } else if (/^\s*([-*+]|\d+[.)])\s+/.test(l)) {
      // a list, nested by indent
      const items = [];
      for (; i < L.length; i++) {
        const x = L[i];
        if ((m = x.match(/^(\s*)([-*+]|\d+[.)])\s+(.*)$/))) items.push({d: m[1].length, ol: /\d/.test(m[2]), t: m[3]});
        else if (x.trim() && /^\s+/.test(x) && items.length) items[items.length - 1].t += ' ' + x.trim();
        else break;
      }
      const build = (k, depth) => {
        const ol = items[k].ol, h = [];
        while (k < items.length && items[k].d >= depth) {
          if (items[k].d > depth) { const [inner, nk] = build(k, items[k].d); h[h.length - 1] = h[h.length - 1].replace(/<\/li>$/, inner + '</li>'); k = nk; continue; }
          const t = items[k].t.replace(/^\[( |x)\]\s+/i, (_, c) => c === ' ' ? '☐ ' : '☑ ');
          h.push(`<li>${mdInline(t)}</li>`); k++;
        }
        return [`<${ol ? 'ol' : 'ul'}>${h.join('')}</${ol ? 'ol' : 'ul'}>`, k];
      };
      out.push(build(0, items[0].d)[0]);
    } else {
      const p = [];
      // its first line is always taken, whatever it looks like, so this ends
      for (; i < L.length && L[i].trim() && !(p.length && /^\s*(```|~~~|#{1,6}\s|&gt;|([-*+]|\d+[.)])\s+)/.test(L[i])) && !(p.length && /^\s*\|.*\|\s*$/.test(L[i]) && i + 1 < L.length && /^\s*\|?\s*:?-{2,}/.test(L[i + 1])); i++) p.push(mdInline(L[i]));
      out.push(`<p>${p.join('<br>')}</p>`);
    }
  }
  return out;
};
const md = src => mdBlocks(src).join('');
// mdInto draws src in node, leaving each block that hasn't changed as it is:
// a selection in it, or a code block scrolled sideways, stays put.
const mdInto = (node, src) => {
  const now = mdBlocks(src), was = node._blocks || [];
  now.forEach((h, i) => {
    if (was[i] === h && node.children[i]) return;
    const n = el(h);
    if (node.children[i]) node.children[i].replaceWith(n); else node.append(n);
  });
  while (node.children.length > now.length) node.lastElementChild.remove();
  node._blocks = now;
};

// ── every machine's sessions, live ──
// One list a machine, kept from the start and shared by every screen, so
// going back to the list shows it at once. serve sends its rows, then only
// what changes. A machine that can't be reached keeps the rows it last had,
// marked so; each is asked on its own, and none holds up another.
const lists = new Map(); // by machine name: {m, rows: Map, status, at, …}
const hearing = new Set();
let drawing = 0;
const listsChanged = () => {
  if (!drawing) drawing = requestAnimationFrame(() => { drawing = 0; hearing.forEach(f => f()); });
};
const onLists = (sc, f) => { hearing.add(f); sc.on(() => hearing.delete(f)); };

// how a row reads, and the group it's listed under. since is when it got
// there: a list goes by that, so one at work doesn't jump about as it works.
const DAY = 864e5;
const place = (l, r) => {
  r.st = r.needs ? 'blocked' : !r.alive ? (r.sleeping ? 'asleep' : 'stopped') : r.state === 'blocked' ? 'idle' : r.state || 'idle';
  r.mach = l.m.name;
  r.key = r.mach + '/' + r.id;
  const at = +new Date(r.updatedAt || 0) || 0, was = l.rows.get(r.id);
  r.group = r.st === 'blocked' ? 'blocked' : atWork(r.st) ? 'working' : r.done || Date.now() - at > DAY ? 'past' : 'idle';
  r.since = was && was.group === r.group ? was.since : was ? Date.now() : at;
  return r;
};
function took(l, v) {
  l.heard = Date.now();
  if (v.app) { if (l.m.self) newApp(v.app); return; }
  if (v.me) { if (l.m.self && me !== v.me) { me = v.me; listsChanged(); } return; }
  // only a whole list says a machine is up to date; a change to one adds to it
  if (v.rows) l.rows = new Map(v.rows.map(r => [r.id, place(l, r)]));
  else if (!l.at) return;
  (v.changed || []).forEach(r => l.rows.set(r.id, place(l, r)));
  (v.gone || []).forEach(id => l.rows.delete(id));
  const news = v.rows || v.changed || v.gone || l.status !== 'live';
  l.status = 'live'; l.at = Date.now(); l.tries = 0;
  if (news) { listsChanged(); keepSoon(l); }
}
// The newest rows are kept, so opening the app shows the list at once; what
// serve says replaces them a moment later.
const keepSoon = l => { l.keep ||= setTimeout(() => {
  l.keep = 0;
  if (lists.get(l.m.name) === l) kept.set('rows.' + l.m.name, [...l.rows.values()].sort((a, b) => (b.group === 'blocked') - (a.group === 'blocked') || (a.updatedAt < b.updatedAt ? 1 : -1)).slice(0, 60));
}, 4e3); };
// serve moves onto a newer rush by itself, and may have another app than
// this page then: it's loaded again, once, when nothing of yours would be
// lost or interrupted. Coming back to the page is the best time; otherwise
// it waits for an empty box and a quiet moment.
let appNow = '', touched = 0, back = 0;
for (const t of ['keydown', 'input', 'pointerdown', 'wheel', 'touchmove']) addEventListener(t, () => { touched = Date.now(); }, {capture: true, passive: true});
const holding = () => writes > 0 || $('#pics')?.childElementCount || $('#outbox')?.childElementCount || $('dialog[open]');
const typed = () => $$('textarea, input').some(x => !['checkbox', 'radio', 'button', 'file'].includes(x.type) && x.value.trim());
function newApp(id) {
  appNow = id;
  const mine = document.documentElement.dataset.app;
  let tried = ''; try { tried = sessionStorage.getItem('rush.app'); } catch { return; }
  if (id === mine || tried === id || holding()) return;
  const now = Date.now();
  // just back: a draft is kept, and nothing's being typed yet
  if (touched > back || now - back > 5e3) { if (typed() || now - touched < 5e3) return; }
  try { sessionStorage.setItem('rush.app', id); } catch { return; }
  location.reload();
}
setInterval(() => { if (appNow && !document.hidden) newApp(appNow); }, 3e3);
const lost = (l, status) => { if (l.status !== status) { l.status = status; listsChanged(); } };
const deaf = l => { l.es?.close(); l.es = null; clearTimeout(l.timer); };
// listen opens l's stream anew. What an earlier one still says is dropped.
// Each opening sends the whole list, so the rows it has stay till then.
function listen(l) {
  deaf(l);
  if (document.hidden) return; // opened again when you look
  const es = l.es = new EventSource(baseOf(l.m) + '/api/sessions/stream?rows=1&zip=1');
  l.heard = Date.now();
  const again = async () => {
    if (l.es !== es) return;
    deaf(l); l.tries++;
    lost(l, l.tries > 1 || !l.at ? 'off' : 'stale');
    // a stream doesn't say why it was refused: a small request does
    if (l.m.self) { const r = await fetch('/api/machines').catch(() => null); if (r?.status === 401) return signIn(); }
    if (lists.get(l.m.name) === l && !l.es) l.timer = setTimeout(() => listen(l), Math.min(30e3, 1500 * 2 ** Math.min(l.tries, 5)));
  };
  es.onmessage = m => { if (l.es === es) took(l, JSON.parse(m.data)); };
  es.onerror = again;
  l.again = again;
}
// A machine that went to sleep doesn't say so: its stream goes quiet. A
// live one says something every 15 seconds.
setInterval(() => {
  if (document.hidden) return;
  for (const l of lists.values()) if (l.es && Date.now() - l.heard > (l.at ? 35e3 : 12e3)) l.again();
}, 3e3);
function listenAll() {
  for (const [n, l] of lists) if (!machines.some(m => m.name === n)) { deaf(l); lists.delete(n); }
  for (const m of machines) if (!lists.has(m.name)) {
    const l = {m, rows: new Map(), status: 'loading', at: 0, tries: 0, heard: 0};
    kept.get('rows.' + m.name, []).forEach(r => l.rows.set(r.id, place(l, r)));
    lists.set(m.name, l); listen(l);
  }
}
function listenNone() { lists.forEach(deaf); lists.clear(); listsChanged(); }
const allRows = () => [...lists.values()].flatMap(l => [...l.rows.values()]);
const rowOf = (m, id) => lists.get(m.name)?.rows.get(id);
// the machine the lists are narrowed to; "" for all, also once it's gone
const pickedMach = () => { const n = kept.get('mach', ''); return machines.some(m => m.name === n) ? n : ''; };
// A browser holds few connections to one place, shared by all its tabs, and
// a phone drops them while it's put away: a tab you're not looking at has none.
document.addEventListener('visibilitychange', () => {
  if (document.hidden) { lists.forEach(deaf); return; }
  back = Date.now();
  if (machines.length) { lists.forEach(listen); refreshMachines(); }
});
addEventListener('online', () => lists.forEach(listen));
// a machine added to or taken out of remote.json, without a reload
const refreshMachines = () => fetch('/api/machines').then(async r => {
  if (r.status === 401) return signIn();
  if (!r.ok || !machines.length) return;
  machines = await r.json(); listenAll(); listsChanged();
}, () => {});

// ── screens ──
let scope = null;
function newScope() {
  if (scope) scope.end();
  const ends = [];
  const s = {live: true, on: f => ends.push(f), end() { s.live = false; ends.splice(0).forEach(f => { try { f(); } catch {} }); }};
  return scope = s;
}
const hear = (sc, t, name, f, o) => { t.addEventListener(name, f, o); sc.on(() => t.removeEventListener(name, f, o)); };
function bar({title = 'Rush', sub = '', back = false, actions = []}) {
  set($('#title'), '', title, true);
  set($('#sub'), '', sub, true);
  const b = $('#back');
  set(b, '', back ? icon('back') : bottle(), true);
  b.disabled = !back;
  // null: those there stay as they are
  if (actions) $('#actions').replaceChildren(...actions);
}
const action = (id, words, onclick, label) => { const b = el(`<button class="key key-plain" id="${id}"${label ? ` aria-label="${label}"` : ''}>${words}</button>`); b.onclick = onclick; return b; };
const go = h => { if (location.hash === h) route(); else location.hash = h; };

// ── toasts, sheets ──
function toast(text, kind) {
  const t = el(`<div class=toast data-kind="${kind || ''}" role=${kind === 'bad' ? 'alert' : 'status'}>${esc(text)}</div>`);
  $('#toasts').append(t);
  setTimeout(() => t.remove(), kind === 'bad' ? 9000 : 3500);
}
// a sheet over the screen. Closing it gives focus back to what opened it,
// as a dialog does; when that's gone, sheetClosed says where it goes.
let sheetClosed = null;
function sheet(title, html, id) {
  const d = el(`<dialog class=sheet${id ? ` id=${id}` : ''} aria-label="${esc(title)}"><div class=sheet-body>
    <div class=sheet-head><b>${esc(title)}</b><button class="key key-plain" data-close aria-label=Close>×</button></div>${html}</div></dialog>`);
  const opener = document.activeElement;
  document.body.append(d);
  d.addEventListener('close', () => { d.remove(); if (!opener?.isConnected || opener === document.body) sheetClosed?.(); });
  d.addEventListener('click', e => { if (e.target === d || e.target.closest('[data-close]')) d.close(); });
  d.showModal();
  scope && scope.on(() => d.open && d.close());
  return d;
}
function confirmSheet(title, text, ok, danger) {
  return new Promise(res => {
    const d = sheet(title, `<p class="text-sub py-1">${esc(text)}</p>
      <div class="flex gap-2 justify-end pt-2"><button class=key id=cancel>cancel</button><button class="key ${danger ? 'key-bad' : 'key-on'}" id=ok>${esc(ok)}</button></div>`);
    let v = false;
    $('#ok', d).onclick = () => { v = true; d.close(); };
    $('#cancel', d).onclick = () => d.close();
    // Enter or a stray space never says yes
    $('#cancel', d).focus();
    d.addEventListener('close', () => res(v));
  });
}
// a menu of places and acts: [words, what it's for, act]
function menuSheet(title, items) {
  const d = sheet(title, items.map(([w, note], i) => `<button class="row menu-row" data-i=${i}><b>${esc(w)}</b>${note ? `<small>${esc(note)}</small>` : ''}</button>`).join(''), 'menu');
  d.addEventListener('click', e => { const b = e.target.closest('[data-i]'); if (b) { d.close(); items[b.dataset.i][2](); } });
}

// keyed puts one element per item in box, in order, updating those it has
// rather than drawing them again: what you're looking at stays put. held
// only updates: nothing comes, goes or moves. It says whether anything
// would have.
function keyed(box, items, key, make, update, held) {
  const had = new Map();
  for (const e of $$(':scope > [data-key]', box)) if (had.has(e.dataset.key)) e.remove(); else had.set(e.dataset.key, e);
  let prev = null, moved = false;
  const seen = new Set();
  for (const it of items) {
    const k = key(it);
    if (seen.has(k)) continue;
    seen.add(k);
    let e = had.get(k);
    if (held) {
      if (e) update(e, it); else moved = true;
    } else {
      if (!e) { e = make(it); e.dataset.key = k; }
      update(e, it);
      const at = prev ? prev.nextElementSibling : box.firstElementChild;
      if (at !== e) { box.insertBefore(e, at); moved = true; }
    }
    had.delete(k);
    prev = e || prev;
  }
  if (had.size) { moved = true; if (!held) had.forEach(e => e.remove()); }
  return moved;
}
const set = (e, sel, v, html) => { const t = sel ? $(sel, e) : e; const k = html ? '_h' : '_t'; if (t[k] === v) return; t[k] = v; html ? t.innerHTML = v : t.textContent = v; };

// times say how long ago, kept current
setInterval(() => $$('time[data-t]').forEach(t => { t.textContent = ago(t.dataset.t); }), 30e3);

// ── picking a model ──
// What an agent offers on a machine, asked again after a minute or when you
// say: a model its harness has come to know shows with no reload.
const offers = new Map();
const offersOf = async (m, kind, again) => {
  const k = m.name + '/' + kind, had = offers.get(k);
  if (had && !again && Date.now() - had.at < 60e3) return had.v;
  const v = await askJson(m, `/agents/${enc(kind)}/choices`);
  offers.set(k, {v, at: Date.now()});
  return v;
};
const modelWords = (v, id) => { const m = (v?.models || []).find(x => x.id === id); return m ? (m.name || m.id) + (/\[1m\]$/.test(id) ? ' · 1M' : '') : modelName(id); };
const usedModel = (m, kind, id) => { const k = `models.${m.name}/${kind}`; if (id) kept.set(k, [id, ...kept.get(k, []).filter(x => x !== id)].slice(0, 5)); };
// pickModel resolves to an id, "" for the default, or null when closed
function pickModel(m, kind, now) {
  return new Promise(res => {
    const d = sheet('model', `<input type=search class=field id=mq role=combobox aria-expanded=true aria-controls=mlist aria-autocomplete=list aria-label="Find a model" placeholder="find, or type a model's id" autocapitalize=off autocomplete=off autocorrect=off spellcheck=false>
      <div id=mlist role=listbox aria-label=Models></div><div class="flex items-center gap-2 pt-1"><small id=mnote class="flex-1 text-dim" role=status></small><button class="key key-plain" id=magain>refresh</button></div>`, 'models');
    let picked = null, v = null, at = 0, on = null, rows = [];
    const q = $('#mq', d), box = $('#mlist', d), note = $('#mnote', d);
    d.addEventListener('close', () => res(picked));
    const draw = () => {
      const words = q.value.trim().toLowerCase().split(/\s+/).filter(Boolean), all = v?.models || [];
      const hit = t => words.every(w => t.toLowerCase().includes(w));
      const recent = kept.get(`models.${m.name}/${kind}`, []);
      rows = [];
      const def = v?.defaults?.model;
      const add = (id, name, sub, tag) => { if (hit([id, name, sub].join(' ')) && !rows.some(r => r.id === id)) rows.push({id, name, sub, tag}); };
      if (now) add(now, modelWords(v, now), now, 'now');
      add('', def ? `Default · ${modelWords(v, def)}` : 'Default', "this agent's own setting", now === '' ? 'now' : '');
      const line = x => add(x.id, modelWords(v, x.id), [x.id, x.note, x.context > 0 && x.context.toLocaleString() + ' tokens'].filter(Boolean).join(' · '), recent.includes(x.id) ? 'recent' : '');
      recent.forEach(id => { const x = all.find(x => x.id === id); if (x) line(x); else add(id, id, 'typed before', 'recent'); });
      all.forEach(line);
      const typed = q.value.trim();
      if (typed && !all.some(x => x.id === typed)) rows.push({id: typed, name: `Use “${typed}”`, sub: 'as you typed it', tag: ''});
      const same = rows.findIndex(r => r.id === typed);
      if (typed && same > 0) rows.unshift(...rows.splice(same, 1));
      at = on === null ? 0 : Math.max(0, rows.findIndex(r => r.id === on));
      q.setAttribute('aria-activedescendant', rows[at] ? 'mo' + at : '');
      box.innerHTML = rows.map((r, i) => `<button class="row menu-row" role=option tabindex=-1 id=mo${i} data-i=${i} aria-selected=${i === at}><b>${esc(r.name)}${r.tag ? ` <span class=tag>${r.tag}</span>` : ''}</b><small>${esc(r.sub)}</small></button>`).join('');
    };
    const load = again => {
      note.textContent = 'asking…';
      offersOf(m, kind, again).then(x => { if (d.isConnected) { v = x; note.textContent = x.models.length ? `as ${m.name} lists them` : `${agentName(kind)} doesn't say which it has; type an id`; draw(); } },
        e => { if (d.isConnected) { note.textContent = `couldn't ask: ${e}. Type an id, or refresh.`; draw(); } });
    };
    const take = i => { if (rows[i]) { picked = rows[i].id; d.close(); } };
    q.oninput = () => { on = null; draw(); };
    q.onkeydown = e => {
      if (e.isComposing) return;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); at = Math.max(0, Math.min(rows.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1))); on = rows[at]?.id ?? null; draw(); $(`[data-i="${at}"]`, box)?.scrollIntoView({block: 'nearest'}); }
      if (e.key === 'Enter') { e.preventDefault(); take(at); }
    };
    box.onclick = e => { const b = e.target.closest('[data-i]'); if (b) take(+b.dataset.i); };
    $('#magain', d).onclick = () => load(true);
    draw(); load();
    if (touchQ.matches) d.focus(); else q.focus();
  });
}
