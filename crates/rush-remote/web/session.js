'use strict';
// One session: its conversation, live, with the message box; what it's
// changed, its agents and shells; and what it's doing now, one line that
// says only what rush knows for itself.

const tabNames = new Set(['c', 'changes', 'more', 'agents', 'shells', 'overview']);
let curTab = null;
// the sessions you had open last, as they were left
const open_ = new Map();

// ── calls ──
// a call's kind as rush numbers it (core's KINDS), the glyph each draws,
// and one drawn: folded, what it works on, and, open, what went in and
// what came out.
const K = {SHELL: 1, READ: 2, EDIT: 3, WRITE: 4, DELETE: 5, MOVE: 6, SEARCH: 7, GLOB: 8, FETCH: 9, WEB: 10, AGENT: 11, TODO: 12, ASK: 13, PLAN: 14, MCP: 15, NOTE: 16, THINK: 17};
const kindGlyph = ['·', '$', '◧', '✎', '✎', '✕', '→', '⌕', '⌕', '⊕', '⊕', '⇉', '☐', '?', '◫', '◆', '▦', '·'];
const kindName = k => Object.entries(K).find(([, n]) => n === k)?.[0].toLowerCase() || 'other';
// what's always shown as itself; a run of the rest is one line
const shownKinds = new Set([K.EDIT, K.WRITE, K.DELETE, K.MOVE, K.AGENT, K.ASK, K.PLAN]);
const kindWords = {[K.SHELL]: ['command', 'commands'], [K.READ]: ['read', 'reads'], [K.NOTE]: ['read', 'reads'], [K.SEARCH]: ['search', 'searches'], [K.GLOB]: ['search', 'searches'], [K.FETCH]: ['web page', 'web pages'], [K.WEB]: ['web search', 'web searches']};

const lineCount = s => s ? s.split('\n').length - (s.endsWith('\n') ? 1 : 0) : 0;
// the lines an edit takes out and puts in, those it leaves as they were at
// either end not counted
const changedLines = e => {
  const a = (e.Old || '').split('\n'), b = (e.New || '').split('\n');
  let s = 0, t = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  while (t < a.length - s && t < b.length - s && a[a.length - 1 - t] === b[b.length - 1 - t]) t++;
  return [e.New ? b.slice(s, b.length - t) : [], e.Old ? a.slice(s, a.length - t) : []];
};
const counts = (a, d) => [a && `<span class=add-n>+${a}</span>`, d && `<span class=del-n>−${d}</span>`].filter(Boolean).join(' ');
const pathWords = p => { const h = home(p || ''), i = h.lastIndexOf('/'); return i > 0 ? `<b>${esc(h.slice(i + 1))}</b> <span class=dir>${esc(h.slice(0, i))}</span>` : `<b>${esc(h)}</b>`; };
const dline = (cls, sign, t) => `<div class="dl ${cls}"><i>${sign}</i><span>${esc(t) || ' '}</span></div>`;
const diffLines = ls => `<div class=diff>${ls.map(l => l.startsWith('@@') ? dline('hunk', '', l) : l.startsWith('+') ? dline('add', '+', l.slice(1)) : l.startsWith('-') ? dline('del', '−', l.slice(1)) : dline('', '', l.replace(/^ /, ''))).join('')}</div>`;
const editDiff = e => { const [a, d] = changedLines(e); return `<div class=diff>${d.map(l => dline('del', '−', l)).join('')}${a.map(l => dline('add', '+', l)).join('')}</div>`; };
const todoBox = (label, ts) => `<div class=plan><div>${esc(label)} <span class=text-dim>${ts.filter(t => t.Status === 'completed').length}/${ts.length}</span></div><ul>${ts.map(t => `<li data-s="${esc(t.Status)}"><span>${t.Status === 'completed' ? '✓' : t.Status === 'in_progress' ? '▸' : '·'}</span><span>${esc(t.Label)}</span></li>`).join('')}</ul></div>`;
const cutText = (t, most, tail) => t.length <= most ? esc(t) : tail ? '…' + esc(t.slice(-most)) : esc(t.slice(0, most)) + '…';
const callBody = c => {
  const i = c.Input || {};
  switch (c.Kind) {
    case K.SHELL: return `${i.Cwd ? `<div class=where>${esc(home(i.Cwd))}${i.Background ? ' · in the background' : ''}</div>` : ''}<pre class=cmd>${esc(i.Command || '')}</pre>`;
    case K.EDIT: return (i.Edits || []).map(e => `<div class=file>${pathWords(e.Path || i.Path)}</div><div class=asked>${editDiff(e)}</div>`).join('') || `<div class=file>${pathWords(i.Path)}</div>`;
    case K.WRITE: return `<div class=file>${pathWords(i.Path)}</div>${i.Content ? `<pre class=asked>${cutText(i.Content, 4000)}</pre>` : ''}`;
    case K.READ: case K.NOTE: return `<div class=file>${pathWords(i.Path)}${i.Offset ? ` <span class=text-dim>from line ${+i.Offset}${i.Limit ? `, ${+i.Limit} lines` : ''}</span>` : ''}</div>`;
    case K.DELETE: return `<div class=file>${pathWords(i.Path)}</div>`;
    case K.MOVE: return `<div class=file>${esc(home(i.Path))} → ${esc(home(i.To))}</div>`;
    case K.FETCH: return `${/^https?:/.test(i.URL || '') ? `<a href="${esc(i.URL)}" target=_blank rel="noopener noreferrer">${esc(i.URL)}</a>` : esc(i.URL)}${i.Prompt ? `<p class=text-dim>${esc(i.Prompt)}</p>` : ''}`;
    case K.WEB: return `<p>${esc(i.Query || '')}</p>`;
    case K.SEARCH: case K.GLOB: return `<pre>${esc(i.Pattern || '')}${i.Path ? `\n<span class=text-dim>in ${esc(home(i.Path))}</span>` : ''}</pre>`;
    case K.TODO: return todoBox((i.Todos || []).find(t => t.Status === 'in_progress')?.Active || 'task list', i.Todos || []);
    case K.AGENT: return `<div class=agent>${esc(i.Agent || c.Name || 'agent')}</div>${i.Prompt ? `<p class=text-sub>${cutText(i.Prompt, 1200)}</p>` : ''}`;
    default: return c.Title ? `<p class=text-dim>${esc(c.Title)}</p>` : '';
  }
};
const callWhat = c => { const i = c.Input || {};
  switch (c.Kind) {
    // a harness that wraps each command in a shell of its own: the command
    case K.SHELL: return i.Description || (i.Command || '').replace(/^\S*\/(?:ba|z)?sh -l?i?c\s+['"]?/, '').split('\n')[0] || '';
    case K.READ: case K.EDIT: case K.WRITE: case K.NOTE: case K.DELETE: return home(i.Path || i.Edits?.[0]?.Path);
    case K.MOVE: return `${home(i.Path)} → ${home(i.To)}`;
    case K.SEARCH: case K.GLOB: return i.Pattern || '';
    case K.FETCH: return i.URL || '';
    case K.WEB: return i.Query || '';
    case K.AGENT: return i.Description || (i.Prompt || '').split('\n')[0] || 'subagent';
    case K.TODO: { const t = (i.Todos || []).find(x => x.Status === 'in_progress'); return (t && (t.Active || t.Label)) || 'task list'; }
    default: return i.Description || home(i.Path) || i.Pattern || (i.Command || '').split('\n')[0] || '';
  }
};
const callMore = c => { const i = c.Input || {};
  if (c.Kind === K.WRITE) return counts(lineCount(i.Content), 0);
  if (c.Kind === K.EDIT) { let a = 0, d = 0; for (const e of i.Edits || []) { const [x, y] = changedLines(e); a += x.length; d += y.length; } return counts(a, d); }
  return c.Kind === K.AGENT ? esc(i.Agent || '') : '';
};
const pathed = new Set([K.READ, K.EDIT, K.WRITE, K.NOTE, K.DELETE]);
const callEl = c => {
  const what = callWhat(c) || c.Title || c.Name;
  const e = el(`<details class=step data-kind=${kindName(c.Kind)}><summary><span class=run>✻</span><span class=glyph>${kindGlyph[c.Kind] || '·'}</span><span class=what>${pathed.has(c.Kind) && callWhat(c) ? pathWords(what) : esc(what)}</span><span class=more>${callMore(c)}</span></summary><div class=step-body>${callBody(c)}</div></details>`);
  e._call = c;
  return e;
};
// a call's output lands in its card: what its edit did as patches, what it
// said, the end of it when it failed, and how it exited
const callOut = (c, o) => {
  if (c._done) return;
  c._done = true;
  const b = $('.step-body', c), bad = c._bad = !!(o.IsError || (o.Exit != null && o.Exit !== 0));
  const mark = $('summary > span', c);
  mark.className = bad ? 'bad' : 'ok'; mark.textContent = bad ? '✗' : '✓';
  mark.setAttribute('aria-label', bad ? 'failed' : 'done');
  if (bad) c.dataset.err = '';
  if (o.Patches?.length) {
    $$('.asked', b).forEach(x => x.remove()); $$('.file', b).forEach(x => x.remove());
    const n = s => o.Patches.reduce((k, p) => k + (p.lines || []).filter(l => l[0] === s).length, 0);
    b.insertAdjacentHTML('beforeend', o.Patches.map(p => `<div class=file>${pathWords(p.path)}</div>${diffLines(p.lines || [])}`).join(''));
    if (n('+') || n('-')) $('summary .more', c).innerHTML = counts(n('+'), n('-'));
  }
  const text = (t, cls) => {
    if (!t) return;
    const p = el(`<pre class="out ${cls}"></pre>`);
    p.textContent = t.length <= 3000 ? t : bad ? '…' + t.slice(-3000) : t.slice(0, 3000) + '…';
    b.append(p);
    if (t.length > 3000) { const a = el(`<button class="key key-plain">show all ${lineCount(t) > 1 ? lineCount(t) + ' lines' : 'of it'}</button>`); a.onclick = () => { p.textContent = t; a.remove(); }; b.append(a); }
  };
  const said = o.Text || o.Stdout || '';
  text(said, '');
  if (o.Stderr && !said.includes(o.Stderr.trim())) text(o.Stderr, bad ? 'err-out' : '');
  if (o.Exit != null && o.Exit !== 0) b.insertAdjacentHTML('beforeend', `<p class=exit>exit ${+o.Exit}</p>`);
};

// ── who said it ──
// An agent is told everything as a message of yours: what you typed, what
// other agents hand it, several queued at once, and its own notes. said is
// text as what it is: {text} yours, {from, name, text, failed} an agent's
// result, {note, text} neither's.
const QUEUED = /^(\d+) messages, queued while you worked\. Each is its own message; take them in order\.\n\n/;
const RESULT = /^([^\n]{1,60}?) \(agent ([\w-]{4,40})\)(?: "?([^\n]*?)"?)? finished(, failing: |:\n\n)/;
const NOTES = [[/^<task-notification>/, 'a background task finished'], [/^<agent-message/, 'a subagent reported back'], [/^<cross-session-message/, 'a message from another session'], [/^<rush-pr-news/, 'news of a pull request'], [/^<(system-reminder|local-command|command-name|bash-std)/, 'a note to the agent']];
const said = text => {
  const t = String(text || '').trim();
  let m = t.match(QUEUED);
  if (m) {
    const parts = [];
    let rest = t.slice(m[0].length);
    for (let i = 1; i <= +m[1]; i++) {
      const head = `[Message ${i} of ${m[1]}]\n`, next = i < +m[1] ? rest.indexOf(`\n\n[Message ${i + 1} of ${m[1]}]\n`) : rest.length;
      if (!rest.startsWith(head) || next < 0) return [{text: t}];
      parts.push(rest.slice(head.length, next)); rest = rest.slice(next + 2);
    }
    return parts.flatMap(said);
  }
  if ((m = t.match(RESULT))) return [{from: m[2], name: m[3] || m[1], text: t.slice(m[0].length), failed: m[4][0] === ','}];
  if (t.slice(0, 700).includes('This session is being continued from a previous conversation')) return [{note: 'carried on from a summary of what came before', text: t}];
  m = NOTES.find(([re]) => re.test(t));
  return [m ? {note: m[1], text: t.replace(/<[^>\n]*>/g, '').trim()} : {text: t}];
};
// what two tellings of one message have in common
const gist = t => String(t || '').trim().replace(RESULT, '').slice(0, 400);
const isLong = t => t.length > 700 || lineCount(t) > 10;

// ── a conversation's log ──
// Its nodes are in order, each with the event it's from (_i, and _j the
// last for a run of several). Routine calls in a row are one line to open,
// and so are results other agents hand back; a call that fails comes out of
// its run to be seen.
function conversation(log, nameOf = () => '') {
  const calls = new Map(), outs = new Map();
  const put = (n, i, box) => { n._i = n._j = i; (box || log).append(n); return n; };
  const inside = r => $('.run-body', r);
  const words = r => {
    const l = [...inside(r).children];
    r._i = l[0]._i; r._j = l[l.length - 1]._j;
    if (r.dataset.run === 'news') {
      const from = new Set(l.map(x => x._from));
      set($('summary', r), '.what', `${plural(l.length, 'result')} from ${from.size === 1 ? esc(l[0]._name) : plural(from.size, 'agent')}`, true);
      return;
    }
    const n = new Map();
    for (const x of l) { const [one, many] = kindWords[x._call.Kind] || ['other step', 'other steps']; const had = n.get(one); n.set(one, [(had?.[0] || 0) + 1, many]); }
    const busy = l.findLast(x => !x._done);
    const m = $('summary > span', r);
    m.className = busy ? 'run' : 'ok'; m.textContent = busy ? '✻' : '✓';
    set($('summary', r), '.what', [...n].map(([one, [k, many]]) => `${k} ${k === 1 ? one : many}`).join(', '));
  };
  const runOf = type => { const r = el(`<details class=steps data-run=${type}><summary><span class=ok>${type === 'news' ? '←' : '✓'}</span><span class=what></span></summary><div class=run-body></div></details>`); return r; };
  const loose = (n, type) => n && (n.dataset.run === type || (n._run === type && !n._bad));
  // joins b, just after a, with it: two alone make a run, a run takes more
  const join = (a, b, type) => {
    let r = a;
    if (a.dataset.run !== type) { r = runOf(type); a.replaceWith(r); inside(r).append(a); }
    if (b.dataset.run === type) { inside(r).append(...inside(b).children); b.remove(); if (b.open) r.open = true; } else inside(r).append(b);
    words(r);
    return r;
  };
  const putRun = (n, i, box, type) => {
    const last = (box || log).lastElementChild;
    n._run = type; put(n, i, box);
    if (loose(last, type)) join(last, n, type);
    return n;
  };
  // takes n out of its run, which becomes the two either side of it
  const out = n => {
    const r = n.closest('.steps');
    if (!r) return;
    const l = [...inside(r).children], at = l.indexOf(n);
    const some = (x, open) => { if (!x.length) return []; if (x.length === 1) return x; const q = runOf('calls'); inside(q).append(...x); q.open = open; words(q); return [q]; };
    r.replaceWith(...some(l.slice(0, at), r.open), n, ...some(l.slice(at + 1), r.open));
  };
  const finish = (c, o) => {
    if (c._done) return;
    callOut(c, o);
    const r = c.closest('.steps');
    if (r) c._bad ? out(c) : words(r);
  };
  const api = {calls, put,
    clear() { log.replaceChildren(); calls.clear(); outs.clear(); },
    call(c, i, box) {
      const n = callEl(c);
      calls.set(c.ID, n);
      // its output may have come from further on than what's drawn
      if (outs.has(c.ID)) callOut(n, outs.get(c.ID));
      if (!shownKinds.has(c.Kind) && !n._bad) putRun(n, i, box, 'calls'); else put(n, i, box);
      return n;
    },
    output(o) { outs.set(o.CallID, o); const c = calls.get(o.CallID); if (c) finish(c, o); },
    update(c) {
      const was = calls.get(c.ID);
      if (!was) return;
      const n = callEl(c);
      n._i = was._i; n._j = was._j; n._run = was._run; n.open = was.open;
      was.replaceWith(n); calls.set(c.ID, n);
      if (outs.has(c.ID)) callOut(n, outs.get(c.ID));
      const r = n.closest('.steps');
      if (r) shownKinds.has(c.Kind) || n._bad ? out(n) : words(r);
      if (shownKinds.has(c.Kind)) n._run = '';
    },
    // a line to open, what it says drawn when it is
    fold(cls, mark, what, text) {
      const n = el(`<details class="step ${cls}"><summary><span class=mk>${mark}</span><span class=what>${what}</span></summary><div class="step-body say"></div></details>`);
      n.addEventListener('toggle', () => { const b = $('.step-body', n); if (n.open && !b.childElementCount) b.innerHTML = md(text || '') || '<p class=text-dim>nothing said</p>'; });
      return n;
    },
    // talk between agents: who it's from or to, and how it starts
    exchange(x, i, box) {
      const got = x.Direction !== 'sent', p = (got ? x.Sender : x.Receiver) || {}, name = p.Name || agentName(p.Kind) || 'an agent';
      const noun = x.failed ? '<span class=text-red>failed</span>' : `<span class=text-dim>${{request: 'task', result: 'result'}[x.Phase] || 'message'}</span>`;
      const n = api.fold('exch', got ? '←' : '→', `<b>${esc(name)}</b> ${noun} ${esc((x.Text || '').trim().split('\n')[0].replace(/[*`#]+/g, '').slice(0, 200))}`, x.Text);
      n._from = p.SessionID || name; n._name = name;
      return got && x.Phase === 'result' ? putRun(n, i, box, 'news') : put(n, i, box);
    },
    say(text, i, box) { return put(el(`<div class=say>${md(text)}</div>`), i, box); },
    // your words, and what else came as a message of yours, as what it is
    you(text, i, box, images) {
      for (const x of said(text)) {
        if (x.from) { api.exchange({Phase: 'result', Text: x.text, failed: x.failed, Sender: {SessionID: x.from, Name: nameOf(x.from) || x.name}}, i, box); continue; }
        if (x.note) { put(api.fold('note', '·', x.note, x.text), i, box); continue; }
        const long = isLong(x.text), n = el(`<div class=you><div class="t${long ? ' cut' : ''}">${md(x.text)}</div>${images ? `<small>${plural(images, 'image')}</small>` : ''}${long ? '<button class="key key-plain">show all</button>' : ''}</div>`);
        if (long) $('button', n).onclick = e => { const cut = $('.t', n).classList.toggle('cut'); e.target.textContent = cut ? 'show all' : 'show less'; };
        put(n, i, box);
      }
    },
    // once, though the agent said it as its answer too; one another account
    // would get past offers them
    err(text, i, box) {
      const same = t => t.replace(/\W+/g, ''), last = (box || log).lastElementChild;
      if (last?.matches('.say,.err-line') && same(last._err || last.textContent) === same(text)) last.remove();
      const n = el(`<div class=err-line><p>${esc(text).replace(/https?:\/\/[^\s)]+/g, u => `<a href="${u}" target=_blank rel=noopener>${u}</a>`)}</p>${ACCOUNT.test(text) ? '<button class="key key-on" data-switch>Switch account</button>' : ''}</div>`);
      n._err = text;
      return put(n, i, box);
    },
    // box's nodes above the log's, a run at the seam made one
    above(box) {
      const a = box.lastElementChild, b = log.firstElementChild;
      log.prepend(box);
      for (const t of ['calls', 'news']) if (loose(a, t) && loose(b, t)) { join(a, b, t); break; }
    },
    shift(k) { for (const n of $$('.step,.steps', log).concat([...log.children])) if (!n._moved) { n._i += k; n._j += k; n._moved = true; } for (const n of $$('*', log)) delete n._moved; },
    running: () => [...calls.values()].findLast(c => !c._done && c.isConnected),
  };
  // one message's parts, and the few other events that draw something
  api.event = (e, i, box, {live} = {}) => {
    const v = e.e || {};
    switch (e.t) {
      case 'sent': {
        const x = v.Exchange || e.from;
        x ? api.exchange({...x, Text: x.Text || v.Text}, i, box) : api.you(v.Text, i, box, v.Images?.length); break;
      }
      case 'message':
        if (v.Parent) break;
        for (const p of v.Parts || []) {
          if (v.Role === 'assistant') {
            if (p.Kind === 0 && p.Text.trim()) { if (!live?.(p.Text, i)) api.say(p.Text, i, box); } else if (p.Kind === 2 && p.Call) api.call(p.Call, i, box);
          } else {
            if (p.Kind === 0 && p.Text && !v.Injected) e.from ? api.exchange({...e.from, Text: e.from.Text || p.Text}, i, box) : api.you(p.Text, i, box);
            if (p.Kind === 3 && p.Output) api.output(p.Output);
          }
        }
        break;
      case 'call_updated': api.update(v.Call); break;
      case 'exchange': api.exchange(v, i, box); break;
      case 'turn_end': if (v.Err) api.err(v.Err, i, box); break;
      case 'error': api.err(v.Error, i, box); break;
    }
  };
  return api;
}
// what an agent says when it's the account that's in the way
const ACCOUNT = /subscription|billing|usage limit|rate limit|limit reached|quota|credit|log ?in|sign(ed)? ?in|logged (in|out)|authenticat|unauthori[sz]ed|api key|oauth|token (has )?expired/i;
const drawn = new Set(['sent', 'message', 'call_updated', 'exchange', 'turn_end', 'error', 'plan']);

// ── what an agent asks ──
// Its questions as fields: options to tick, or your own words. read gives
// what was chosen, or null, saying which is missing.
let asked = 0;
const questionsHtml = asks => { const g = 'q' + asked++; return (asks || []).map((q, n) => `<fieldset class=q data-q=${n}><legend>${esc(q.Text)}</legend>${(q.Options || []).map((o, k) => `<label class=opt><input type=${q.Multi ? 'checkbox' : 'radio'} name=${g}-${n} value=${k}${o.Picked ? ' checked' : ''}><span><b>${esc(o.Label)}</b>${o.Picked ? ' <span class=tag>its pick</span>' : ''}${o.Description ? `<small>${esc(o.Description)}</small>` : ''}${o.Preview ? `<pre>${esc(o.Preview)}</pre>` : ''}</span></label>`).join('')}
  <input class=field data-own aria-label="In your own words" placeholder="${q.Options?.length ? 'or in your own words' : 'your answer'}" autocomplete=off><p class="miss text-red" role=alert></p></fieldset>`).join(''); };
const readAnswers = (box, asks, need) => {
  let first = null;
  const out = (asks || []).map((q, n) => {
    const f = $(`[data-q="${n}"]`, box), own = $('[data-own]', f).value.trim(), picks = $$('input:checked', f).map(x => q.Options[x.value]);
    const none = !own && !picks.length;
    $('.miss', f).textContent = none && need ? 'pick one, or say it in your own words' : '';
    if (none && need) first ||= f;
    return {q, own, picks};
  });
  if (first) { ($('input', first)).focus(); return null; }
  return out;
};

// ── the screen ──
function sessionScreen(m, id, init) {
  const sc = newScope(), at = `/sessions/${enc(id)}`, hash = t => `#/s/${enc(m.name)}/${enc(id)}${t === 'c' ? '' : '/' + t}`;
  let info = {...rowOf(m, id)}, tab = '';
  const working = () => atWork(info.state) && info.alive !== false;
  const op = o => tell(m, at + '/op', o).then(() => true, e => { failed(e); return false; });

  $('#main').innerHTML = `<button id=earlier class="key key-plain hidden">show earlier</button>
    <div id=log role=log aria-label=Conversation></div><div id=wait class="p-3" role=status aria-label=Loading><div class="skeleton h-4 w-2/3 my-2"></div><div class="skeleton h-4 w-1/3 my-2"></div></div>
    <div id=outbox></div><section id=tabpane class="px-3 pt-2 hidden"></section>
    <div id=dock class=dock><button id=jump class="key jump hidden" aria-label="To the newest">${icon('down')}</button>
      <div id=now class=now aria-label=Now></div><div id=asks class=asks></div>
      <div class=composer id=composer><div id=pics class=chips></div>
        <div class=box-row><button class="key key-plain" id=pic aria-label="Add an image">${icon('plus')}</button><input id=file type=file accept="image/*" multiple class=hidden>
          <textarea id=txt rows=1 aria-label=Message enterkeyhint=send></textarea>
          <button class="key key-plain touch hidden" id=nl aria-label="New line">${icon('line')}</button><button class="key key-on" id=send></button></div>
        <div class="hints hidden" id=busy><button class="key key-plain" id=steer>send into this turn</button><button class="key key-plain key-bad" id=halt>stop</button></div></div></div>`;
  const log = $('#log'), pane = $('#tabpane'), box = $('#txt'), dock = $('#dock');
  const conv = conversation(log, x => rowOf(m, x)?.name), tasks = new Map(), asks = new Map();

  // a wide screen has the session's pages in its header; a phone has what's
  // changed there, and the rest a press away
  const nav = el(`<nav class=tabs id=tabs aria-label="This session">${[['c', 'Chat'], ['changes', 'Changes'], ['agents', 'Agents'], ['shells', 'Shells'], ['overview', 'Overview']].map(([t, w]) => `<a class=tab data-t=${t} href="${hash(t)}">${w}<small></small></a>`).join('')}</nav>`);
  const diffs = action('diffs', '', () => go(hash('changes')), 'What it changed');
  const info_ = action('info', icon('more'), () => wideTabs() ? details() : go(hash('more')), 'More');
  const acts = () => { $('#actions').replaceChildren(...(wideTabs() ? [nav, info_] : tab === 'c' ? [diffs, info_] : [])); };
  const names = {changes: 'Changes', more: '', agents: 'Agents', shells: 'Shells', overview: 'Overview'};
  let placed = !!info.cwd;
  const head = () => {
    if (!placed && info.cwd) { placed = true; if (tab === 'changes') drawChanges(); changedSoon(); }
    const st = info.needs ? 'blocked' : info.alive === false ? (info.sleeping ? 'asleep' : 'stopped') : info.state || 'idle';
    const page = !wideTabs() && names[tab], where = [project(info.cwd), machines.length > 1 && m.name].filter(Boolean).join(' · ');
    // nothing is said of one till something's known; idle goes without saying
    const known = info.cwd || info.state, name = info.name || (known ? id : 'Opening…');
    bar({title: esc(page || name), sub: page ? `<span class=truncate>${esc(name)}</span>` : !known ? '' : `${st === 'idle' ? '' : state(st, info.needs)}<span class=truncate>${esc(where)}</span>`, back: true, actions: null});
    box.placeholder = working() ? 'Queue a message' : st === 'asleep' || st === 'stopped' ? 'Message to wake it' : 'Message';
    sends();
  };
  // One button: send when there's something to, stop when it's at work and
  // there isn't. One that's just turned to stop takes no press, as it was
  // meant for send.
  let stopAt = 0;
  const sends = () => {
    const has = !!(box.value.trim() || pics.length), stop = working() && !has, b = $('#send'), is = stop ? 'stop' : 'send';
    if (b.dataset.is !== is) { b.dataset.is = is; b.innerHTML = icon(is); b.ariaLabel = stop ? 'Stop' : 'Send'; if (stop) stopAt = Date.now(); }
    b.disabled = !stop && !has;
    $('#busy').classList.toggle('hidden', !working() || !has);
    $('#nl').classList.toggle('hidden', !box.value);
  };
  onLists(sc, () => {
    const x = rowOf(m, id);
    if (x && ['name', 'state', 'alive', 'needs', 'model', 'cwd', 'sleeping'].some(k => (x[k] || '') !== (info[k] || ''))) { info = {...info, ...x, state: x.needs ? info.state : x.state}; head(); }
    drawNow();
  });

  // ── the message box ──
  const draftAt = `d.${m.name}/${id}`;
  let pics = [], reading = 0;
  const grow = () => { box.style.height = 'auto'; box.style.height = Math.min(box.scrollHeight, 180) + 'px'; };
  box.value = kept.get(draftAt, '');
  box.oninput = () => { kept.set(draftAt, box.value); grow(); sends(); };
  box.onkeydown = e => enterSends(e, () => say(false));
  const drawPics = () => { $('#pics').innerHTML = pics.map((p, i) => `<span class=chip><img src="data:${p.type};base64,${p.data}" alt="attached image"><button data-i=${i} aria-label="Remove image">×</button></span>`).join('') + (reading ? '<span class="chip text-dim">reading…</span>' : ''); sends(); };
  $('#pics').onclick = e => { const i = e.target.dataset.i; if (i !== undefined) { pics.splice(+i, 1); drawPics(); } };
  const addFiles = async files => {
    for (const f of files) {
      if (!f.type.startsWith('image/')) { toast(`${f.name || 'That'} isn't an image`, 'bad'); continue; }
      if (pics.length + reading >= 8) { toast('Eight images at most', 'bad'); break; }
      reading++; drawPics();
      try { const p = await picture(f); if (sc.live) pics.push(p); } catch (e) { toast(`${f.name || 'image'}: ${e}`, 'bad'); }
      reading--; if (!sc.live) return; drawPics();
    }
  };
  $('#pic').onclick = () => $('#file').click();
  $('#file').onchange = e => { addFiles([...e.target.files]); e.target.value = ''; };
  $('#nl').onclick = () => newLine(box);
  const pasted = e => { const fs = [...(e.clipboardData?.files || [])]; if (fs.length) { addFiles(fs); if (!e.clipboardData.getData('text/plain')) e.preventDefault(); } };
  box.onpaste = pasted;

  // Sent messages wait under the log till the conversation has them: being
  // sent, taken, or not known to have arrived. Those in its queue are there
  // too, to send now or take back.
  let sending = [];
  const outbox = $('#outbox');
  const drawOut = () => {
    const queue = (info.queue || []).map((t, i) => ({k: `q${i}:${t}`, t, q: i, s: 'queued for when this turn ends'}));
    keyed(outbox, [...queue, ...sending.map(x => ({k: 's' + x.n, t: x.text || plural(x.pics.length, 'image'), x, s: x.s}))], x => x.k,
      () => el('<div class="you waits"><div class="t cut"></div><small></small><span class=acts></span></div>'), (e, x) => {
        const w = said(x.t)[0];
        e._x = x; set(e, '.t', w.from ? `← ${rowOf(m, w.from)?.name || w.name}: ${w.text}` : w.note || w.text); set(e, 'small', x.s);
        set(e, '.acts', x.x ? (x.x.lost ? '<button class="key key-plain" data-o=back>put it back in the box</button><button class="key key-plain" data-o=drop>dismiss</button>' : '') : '<button class="key key-plain" data-o=now>send now</button><button class="key key-plain" data-o=unq>take back</button>', true);
      });
    down();
  };
  const inBox = t => { box.value = box.value.trim() ? t + '\n' + box.value : t; box.oninput(); };
  outbox.onclick = async e => {
    const o = e.target.closest('[data-o]')?.dataset.o, x = e.target.closest('.waits')?._x;
    if (!o) return;
    if (o === 'now') op({op: 'queue_send', index: x.q, was: x.t});
    if (o === 'unq' && await op({op: 'queue_remove', index: x.q, was: x.t}) && sc.live) { inBox(x.t); box.focus(); }
    if (o === 'back') { inBox(x.x.text); pics.push(...x.x.pics); drawPics(); }
    if (o === 'back' || o === 'drop') { sending = sending.filter(y => y !== x.x); drawOut(); }
  };
  // the conversation has it, or its queue does
  const arrived = t => { const i = sending.findIndex(x => x.text === (t || '').trim()); if (i >= 0) { sending[i].got = true; if (sending[i].ok || sending[i].lost) sending.splice(i, 1); drawOut(); } };
  let nth = 0;
  const say = async guide => {
    const text = box.value.trim(), att = pics;
    if (reading) return toast('Still reading the image');
    if (!text && !att.length) return;
    const x = {n: nth++, text, pics: att, s: 'sending…'};
    sending.push(x); pics = []; box.value = ''; box.oninput(); drawPics();
    stick = true; drawOut();
    if (tab !== 'c') go(hash('c'));
    try {
      await tell(m, at + '/op', {op: 'send', text, guide, pictures: att.length ? att : undefined});
      x.ok = true; x.s = 'taken';
      if (x.got || info.queue?.includes(text)) sending = sending.filter(y => y !== x);
    } catch (e) {
      if (e === 401 || e.sure) {
        // it was refused, so it's nowhere but here
        sending = sending.filter(y => y !== x);
        if (sc.live) { inBox(text); pics = att.concat(pics); drawPics(); } else { const d = kept.get(draftAt, ''); kept.set(draftAt, d ? text + '\n' + d : text); }
        if (e === 401) return signIn();
        toast(`Not sent: ${e}`, 'bad');
      } else if (x.got) sending = sending.filter(y => y !== x);
      else {
        x.lost = true; x.s = `not confirmed: ${e}. It may have arrived.`;
        if (!sc.live) { kept.set(draftAt, [text, kept.get(draftAt, '')].filter(Boolean).join('\n')); toast(`Your message to ${info.name || id} wasn't confirmed; it's kept in its box.`, 'bad'); }
      }
    }
    if (sc.live) drawOut();
  };
  $('#send').onclick = () => { if ($('#send').dataset.is !== 'stop') return say(false); if (Date.now() - stopAt > 700) op({op: 'interrupt'}); };
  $('#steer').onclick = () => say(true);
  // your last message, sent again once the session is on another account
  const sayAgain = async () => {
    const e = evts.findLast(e => e.t === 'sent' && e.e?.Text && !e.e.Exchange && !e.from), text = e && said(e.e.Text)[0];
    if (!sc.live || !text || text.from || text.note) return;
    if (await op({op: 'send', text: text.text})) { stick = true; down(); }
  };
  log.addEventListener('click', e => { if (e.target.closest('[data-switch]')) accountSheet(m, info.kind || 'claude', sayAgain); });
  $('#halt').onclick = () => op({op: 'interrupt'});

  // Typing, pasting and dictation land in the box wherever you last
  // clicked, unless you're in another field.
  const typing = t => t?.closest?.('input,textarea,select,[contenteditable]');
  const mine = () => tab === 'c' && !$('dialog[open]');
  const toBox = () => { if (mine() && !touchQ.matches && !typing(document.activeElement)) box.focus({preventScroll: true}); };
  hear(sc, document, 'keydown', e => {
    if (!mine() || typing(e.target) || e.metaKey || e.ctrlKey || e.altKey || e.isComposing || e.key.length !== 1) return;
    if (e.key === ' ' && e.target.closest('button,a,summary')) return;
    box.focus({preventScroll: true}); // the key itself then types there
  });
  hear(sc, document, 'paste', e => {
    if (!mine() || typing(e.target)) return;
    const t = e.clipboardData?.getData('text/plain');
    pasted(e);
    if (t) { e.preventDefault(); box.focus({preventScroll: true}); box.setRangeText(t, box.selectionStart, box.selectionEnd, 'end'); box.oninput(); }
  });
  hear(sc, window, 'focus', toBox);
  hear(sc, $('#main'), 'click', e => { if (!e.target.closest('button,a,summary,label,input,textarea,select') && String(getSelection()) === '') toBox(); });
  // a press on a button leaves the box its focus, and a phone its keyboard
  hear(sc, dock, 'mousedown', e => { if (e.target.closest('button')) e.preventDefault(); });
  sheetClosed = toBox;
  sc.on(() => { sheetClosed = null; });

  // the page ends above the dock, whatever its height, and the dock sits
  // above a phone's keyboard
  const fit = () => {
    const v = window.visualViewport;
    dock.style.bottom = v ? Math.max(0, Math.round(innerHeight - v.height - v.offsetTop)) + 'px' : '';
    $('#main').style.paddingBottom = dock.offsetHeight + 12 + 'px';
    down();
  };
  const ro = new ResizeObserver(fit); ro.observe(dock); sc.on(() => { ro.disconnect(); $('#main').style.paddingBottom = ''; });
  if (window.visualViewport) { hear(sc, visualViewport, 'resize', fit); hear(sc, visualViewport, 'scroll', fit); }

  // ── drawing and scrolling ──
  // Only what's costly waits for the next frame. The page keeps to the
  // bottom till you scroll up, by any amount, and again once you're back.
  let stick = true, live = null, plan = null, frame = 0, replaying = true, agentsChanged = false;
  const pending = new Set();
  const gap = () => document.documentElement.scrollHeight - innerHeight - scrollY;
  const paint = () => {
    if (!sc.live) return;
    cancelAnimationFrame(frame); frame = 0;
    for (const n of pending) if (n.isConnected) mdInto(n, n._s);
    pending.clear();
    if (tab === 'shells') drawShells();
    if (tab === 'agents' && agentsChanged) drawAgents();
    $('#earlier').classList.toggle('hidden', replaying || tab !== 'c' || !(more || lo > 0));
    if (!replaying && stick && tab === 'c') scrollTo(0, document.documentElement.scrollHeight);
    $('#jump').classList.toggle('hidden', stick || tab !== 'c');
  };
  const down = () => { if (sc.live && !frame) frame = requestAnimationFrame(paint); };
  sc.on(() => cancelAnimationFrame(frame));
  let lastY = scrollY;
  hear(sc, window, 'scroll', () => {
    const y = scrollY, up = y < lastY;
    lastY = y;
    if (tab !== 'c' || replaying) return;
    if (up && gap() > 4) stick = false; else if (gap() < 40) stick = true;
    $('#jump').classList.toggle('hidden', stick);
    if (up && y < 1500) earlier();
  }, {passive: true});
  const grown = new ResizeObserver(() => { if (tab === 'c') down(); }); grown.observe(log); sc.on(() => grown.disconnect());
  $('#jump').onclick = () => { stick = true; down(); };

  // ── history, paged back ──
  // Every event loaded that draws (evts, oldest first), which of them the
  // log draws from (lo; the rest were dropped off the top to keep it a
  // window), and where the server reads on from (cursor, more).
  const CAP = 600, PAGE = 300;
  let evts = [], lo = 0, cursor = null, more = false, busy = false, generation = 0;
  const seenIds = new Set();
  const hold = f => { const h = document.documentElement.scrollHeight, y = scrollY; f(); scrollTo(0, y + document.documentElement.scrollHeight - h); lastY = scrollY; };
  const older = (from, to) => {
    const f = document.createElement('div'), planAt = plan ? -1 : evts.slice(from, to).findLastIndex(e => e.t === 'plan') + from;
    for (let i = from; i < to; i++) if (evts[i].t !== 'plan') conv.event(evts[i], i, f); else if (i === planAt) drawPlan(evts[i].e, i, f);
    const all = document.createDocumentFragment(); all.append(...f.childNodes);
    return all;
  };
  const earlier = () => {
    if (busy || !sc.live) return;
    if (lo > 0) { const from = Math.max(0, lo - PAGE), f = older(from, lo); lo = from; hold(() => conv.above(f)); down(); } else if (more) page();
  };
  $('#earlier').onclick = () => { stick = false; earlier(); };
  const yours = e => e && (e.t === 'sent' ? e.e?.Text : e.t === 'message' && e.e?.Role === 'user' ? e.e.Parts?.find(p => p.Kind === 0)?.Text : '')?.trim();
  const page = async () => {
    busy = true;
    const gen = generation, exact = cursor?.startsWith('replay-');
    $('#earlier').textContent = 'loading…';
    try {
      const v = await askJson(m, `${at}/events/before?${cursor ? `cursor=${enc(cursor)}&` : ''}limit=120&slim=1`);
      if (!sc.live || gen !== generation) return;
      if (v.reset) return stream(); // it was rewritten: the stream says so
      more = !!v.more; cursor = v.cursor || null;
      // nothing the stream drew: a message by its id, a call by its card
      let got = (v.events || []).filter(e => drawn.has(e.t) && !(e.t === 'message' && (seenIds.has(e.e?.ID) || e.e?.Parts?.some(p => p.Call && conv.calls.has(p.Call.ID)))));
      if (!exact && got.length && evts.length && JSON.stringify(got.at(-1).e?.Parts) === JSON.stringify(evts[0].e?.Parts) && got.at(-1).t === evts[0].t) got.pop();
      // an agent that writes a prompt down twice said it once
      got = got.filter((e, i) => !(yours(e) && yours(e) === yours(got[i - 1])));
      if (yours(got.at(-1)) && yours(got.at(-1)) === yours(evts[0])) got.pop();
      got.forEach(e => { if (e.e?.ID && e.t === 'message') seenIds.add(e.e.ID); });
      conv.shift(got.length);
      evts = got.concat(evts);
      const f = older(0, got.length);
      hold(() => conv.above(f));
    } catch (e) { if (sc.live && gen === generation) failed(e); } finally {
      if (sc.live && gen === generation) { busy = false; $('#earlier').textContent = 'show earlier'; down(); }
    }
  };
  // whole events drop off the top once there are many and you're at the end
  const trim = () => {
    if (!stick || replaying) return;
    while (log.childElementCount > CAP) {
      let n = 0, last = -1;
      for (const c of log.children) { if (n && c._i > last) break; last = Math.max(last, c._j); n++; }
      if (last >= evts.length - 40) break;
      while (n--) log.firstElementChild.remove();
      lo = last + 1;
    }
    if (plan && !plan.isConnected) plan = null;
  };

  // ── events ──
  let planNow = null;
  // One message can be told as sent, as the agent has it, and as between
  // agents: it's drawn once, and as whoever's it is.
  let told = new Map();
  const again = e => {
    const v = e.e || {}, x = e.t === 'exchange' ? v.Direction !== 'sent' && v : e.t === 'sent' && v.Exchange;
    const t = x ? x.Text || v.Text : e.t === 'sent' ? v.Text : e.t === 'message' && v.Role === 'user' && !v.Injected ? v.Parts?.find(p => p.Kind === 0)?.Text : '';
    const k = gist(t);
    if (!k) return false;
    const had = told.get(k) || {n: {}}, most = Math.max(0, ...Object.entries(had.n).filter(([y]) => y !== e.t).map(([, n]) => n));
    told.set(k, had); had.n[e.t] = (had.n[e.t] || 0) + 1;
    if (had.n[e.t] > most) { had.e = e; if (x) had.x = x; else if (had.x) e.from = had.x; return false; }
    // drawn as yours, and now said to be an agent's
    if (x && !had.x && had.e) {
      had.x = had.e.from = x;
      const i = evts.indexOf(had.e), n = i >= 0 && $$('.you', log).filter(n => n._i === i);
      if (n?.length) { const f = document.createElement('div'); conv.event(had.e, i, f); n[0].replaceWith(...f.childNodes); n.slice(1).forEach(y => y.remove()); }
    }
    return true;
  };
  const drawPlan = (v, i, into) => {
    const ts = v?.Todos || [], now = ts.find(t => t.Status === 'in_progress'), n = el(todoBox(now ? now.Label : 'plan', ts));
    if (plan?.isConnected && !into) { n._i = plan._i; n._j = plan._j; plan.replaceWith(n); plan = n; } else plan = conv.put(n, i, into);
  };
  const takeLive = (text, i) => { if (!live) return false; pending.delete(live); live._i = live._j = i; mdInto(live, text); live = null; return true; };
  const apply = (e, i) => {
    const v = e.e || {};
    if (e.t.startsWith('task_') || e.t === 'background') { agentsChanged = true; down(); }
    switch (e.t) {
      case 'cut': more = true; cursor = v.cursor || null; break;
      case 'delta': if (v.Kind !== 0) break;
        if (!live) { live = conv.put(el('<div class=say></div>'), i); live._s = ''; }
        if (live._again) { live._s = ''; live._again = false; }
        live._s += v.Text; pending.add(live); down(); break;
      case 'plan': planNow = v.Todos || []; drawPlan(v, i); break;
      case 'approval': case 'question': ask(e.t, v); break;
      case 'approval_cancelled': case 'answered': drop(v.ID); break;
      case 'task_started': tasks.set(v.ID, v); break;
      case 'task_updated': case 'task_done': { const t = tasks.get(v.ID) || {ID: v.ID}; if (v.Status || e.t === 'task_done') { t.done = true; t.result = v.Status; t.status = v.Err || v.Summary; } if (v.Label) t.Label = v.Label; tasks.set(v.ID, t); } break;
      case 'task_progress': { const t = tasks.get(v.ID); if (t) t.status = v.Summary || v.LastTool; } break;
      case 'background': { const ids = new Set((v.Tasks || []).map(t => t.ID)); tasks.forEach((t, k) => { if (!ids.has(k)) t.done = true; }); (v.Tasks || []).forEach(t => tasks.set(t.ID, {...tasks.get(t.ID), ...t, done: false})); } break;
      case 'info':
        info = v; head(); drawDetails();
        // one no longer waited on is stale
        if (v.state && v.state !== 'blocked') { asks.forEach((a, k) => { if (k !== 'decisions') drop(k); }); }
        showDecisions(v.decisions); (v.queue || []).forEach(arrived); drawOut(); break;
      default:
        if (e.t === 'message' && v.ID) seenIds.add(v.ID);
        if (e.t === 'sent') { live = null; arrived(v.Text); }
        if (e.t === 'message' && v.Role !== 'assistant') (v.Parts || []).forEach(p => { if (p.Kind === 0 && !v.Injected) arrived(p.Text); if (p.Kind === 3 && !replaying) changedSoon(); });
        if (again(e)) { e.twice = true; break; }
        conv.event(e, i, null, {live: takeLive});
        if (e.t === 'turn_end') { live = null; if (!replaying) changedSoon(); }
        down();
    }
    if (!replaying) nowSoon();
  };

  // ── what it waits on you for: above the box, on every tab ──
  const drop = k => { asks.get(k)?.remove(); asks.delete(k); nowSoon(); };
  // answers once: its buttons wait, and are there again if it's refused
  const answer = async (a, k, o) => {
    if (a._busy) return false;
    a._busy = true; $$('button', a).forEach(b => { b.disabled = true; });
    const ok = await op(o);
    a._busy = false; $$('button', a).forEach(b => { b.disabled = false; });
    if (ok) drop(k);
    return ok;
  };
  const ask = (t, v) => {
    const had = asks.get(v.ID);
    if (had) { had._old = false; return; } // told again: what you've typed in it stays
    const a = el('<div class=ask role=group></div>');
    if (t === 'approval') {
      const always = 'It won\'t ask you again for calls like this one.';
      a.innerHTML = `<h3>${v.Call.Kind === K.SHELL ? 'run this command?' : v.Call.Kind === K.EDIT || v.Call.Kind === K.WRITE ? 'make this edit?' : `allow ${esc(v.Call.Name)}?`}</h3>${v.Reason ? `<p class=text-sub>${esc(v.Reason)}</p>` : ''}<div class=ask-body>${callBody(v.Call) || `<p class=text-sub>${esc(callWhat(v.Call))}</p>`}</div>
        <div class=actions><button class="key key-on" data-k=a>allow</button><button class="key key-bad" data-k=d>deny</button><button class="key key-plain" data-k=al>always allow…</button></div>`;
      a._what = callWhat(v.Call) || v.Call.Name;
      a.onclick = async ev => {
        const k = ev.target.closest('[data-k]')?.dataset.k;
        if (!k || (k === 'al' && !await confirmSheet('always allow', `${always} ${callWhat(v.Call)}`, 'always allow', true)) || !sc.live) return;
        answer(a, v.ID, k === 'd' ? {op: 'deny', id: v.ID} : {op: 'allow', id: v.ID, always: k === 'al'});
      };
    } else {
      a.innerHTML = `<h3>${esc(v.Title || 'it asks')}</h3><div class=ask-body>${questionsHtml(v.Asks)}</div><div class=actions><button class="key key-on" data-k=ok>answer</button></div>`;
      a._what = v.Title || v.Asks?.[0]?.Text || 'a question';
      const send = () => {
        const got = readAnswers(a, v.Asks, true);
        if (!got) return;
        // the input AskUserQuestion takes: the questions, and answers by question text
        const answers = Object.fromEntries(got.map(({q, own, picks}) => [q.Text, [...picks.map(o => o.Label), own].filter(Boolean).join(', ')]));
        answer(a, v.ID, {op: 'allow', id: v.ID, input: {title: v.Title || undefined, answers, questions: (v.Asks || []).map(q => ({question: q.Text, header: q.Header, multiSelect: !!q.Multi, options: (q.Options || []).map(o => ({label: o.Label, description: o.Description, preview: o.Preview || undefined}))}))}});
      };
      a.onclick = ev => { if (ev.target.closest('[data-k]')) send(); };
      a.onkeydown = ev => { if (ev.target.matches('[data-own]')) enterSends(ev, send); };
    }
    a._told = [t, v]; asks.set(v.ID, a); $('#asks').append(a);
    if (!replaying) navigator.vibrate?.(60);
  };
  // the decisions its last turn ended with, its own picks ticked. Answers go
  // as your next message in the block's numbering; dismissing sends nothing.
  let decided = null;
  const showDecisions = v => {
    const had = asks.get('decisions');
    if (had && had._id !== v?.ID) drop('decisions');
    if (!v || v.ID === decided || asks.has('decisions')) return;
    const a = el(`<div class=ask role=group><h3>decide</h3><div class=ask-body>${questionsHtml(v.Asks)}</div><div class=actions><button class="key key-on" data-k=ok>send answers</button><button class=key data-k=no>dismiss</button></div></div>`);
    a._id = v.ID; a._what = plural(v.Asks?.length || 1, 'decision');
    const done = async yes => {
      const text = yes && readAnswers(a, v.Asks).map(({q, own, picks}) => own ? `${q.ID}: ${own}` : picks.map(o => `${q.ID}${o.Key}. ${q.Header}: ${o.Label}`).join('\n')).filter(Boolean).join('\n\n');
      if (yes && !text) return toast('Pick an answer, or dismiss it');
      if (await answer(a, 'decisions', text ? {op: 'send', text} : {op: 'decisions_dismiss', id: v.ID})) decided = v.ID;
    };
    a.onclick = ev => { const k = ev.target.closest('[data-k]')?.dataset.k; if (k) done(k === 'ok'); };
    a.onkeydown = ev => { if (ev.target.matches('[data-own]')) enterSends(ev, () => done(true)); };
    asks.set('decisions', a); $('#asks').append(a);
  };

  // ── now ──
  // A line over the box: what can't be seen elsewhere on the screen, and
  // nothing when there's nothing.
  let changed = null, changedTimer = 0, nowTimer = 0;
  const agentsNow = () => [...tasks.values()].filter(t => !t.done && t.Kind === 1).length;
  const shellsNow = () => [...tasks.values()].filter(t => !t.done && t.Kind !== 1).length;
  const drawNow = () => {
    const items = [], add = (k, mark, cls, what, href) => items.push({k, mark, cls, what, href}), chat = tab === 'c', wide = wideTabs();
    const away = allRows().filter(r => r.group === 'blocked' && r.key !== m.name + '/' + id), on = agentsNow(), sh = shellsNow();
    // the list beside it says who else needs you
    if (away.length && !document.body.classList.contains('with-side')) add('away', '●', 'text-yellow', away.length === 1 ? `${away[0].name || away[0].id} needs you` : `${away.length} others need you`, away.length === 1 ? linkOf(away[0]) : '#/');
    if (working()) { const c = conv.running(); if (!chat || (!c && !live)) add('work', '✻', 'text-orange busy', c ? callWhat(c._call) || c._call.Name : live ? 'writing' : 'thinking', ''); }
    if (planNow?.length && (working() || planNow.some(t => t.Status !== 'completed'))) add('plan', '☐', '', `${planNow.filter(t => t.Status === 'completed').length}/${planNow.length} ${planNow.find(t => t.Status === 'in_progress')?.Label || ''}`, 'plan');
    if (on && !wide) add('agents', '⇉', '', plural(on, 'agent'), hash('agents'));
    if (sh && !wide) add('shells', '$', '', `${sh} in the background`, hash('shells'));
    $('#now').classList.toggle('hidden', !items.length);
    keyed($('#now'), items, x => x.k, () => el('<a><span class=m></span><span class=w></span></a>'), (e, x) => {
      if (x.href) e.setAttribute('href', x.href === 'plan' ? hash('c') : x.href); else e.removeAttribute('href');
      $('.m', e).className = 'm ' + x.cls; set(e, '.m', x.mark); set(e, '.w', x.what);
    });
    const count = (t, n) => set($(`[data-t=${t}]`, nav), 'small', n ? ' ' + n : '');
    count('changes', changed?.files); count('agents', on); count('shells', sh);
    diffs.classList.toggle('hidden', !changed?.files);
    if (changed?.files) set(diffs, '', counts(changed.a, changed.d) || plural(changed.files, 'file'), true);
  };
  $('#now').onclick = e => { if (e.target.closest('[data-key=plan]') && plan?.isConnected && tab === 'c') { e.preventDefault(); stick = false; plan.scrollIntoView({block: 'center'}); } };
  const nowSoon = () => { if (!nowTimer) nowTimer = setTimeout(() => { nowTimer = 0; if (sc.live) drawNow(); }, 150); };
  const changedSoon = () => { if (!changedTimer) changedTimer = setTimeout(async () => {
    changedTimer = 0;
    if (!info.cwd || document.hidden) return;
    try {
      const [n, u] = await Promise.all([git(['diff', 'HEAD', '--numstat', '--no-ext-diff']), git(['ls-files', '--others', '--exclude-standard'])]);
      if (!sc.live) return;
      const l = n.trim().split('\n').filter(Boolean).map(x => x.split('\t'));
      changed = {files: l.length + u.trim().split('\n').filter(Boolean).length, a: l.reduce((k, x) => k + (+x[0] || 0), 0), d: l.reduce((k, x) => k + (+x[1] || 0), 0)};
    } catch { changed = null; }
    if (sc.live) drawNow();
  }, 2000); };
  sc.on(() => { clearTimeout(nowTimer); clearTimeout(changedTimer); });
  hear(sc, phoneQ, 'change', () => { acts(); head(); drawNow(); });

  // ── changes: git's diff of its folder against HEAD ──
  const git = async args => {
    const r = await (await tell(m, '/git', {cwd: info.cwd, args})).json();
    if (r.error) throw new Refused(r.error, true);
    return new TextDecoder().decode(Uint8Array.from(atob(r.out || ''), c => c.charCodeAt(0)));
  };
  let changesGen = 0;
  const drawChanges = async () => {
    const gen = ++changesGen, ours = () => sc.live && tab === 'changes' && gen === changesGen;
    if (!pane.childElementCount) pane.innerHTML = '<div class="skeleton h-40"></div>';
    if (!info.cwd) return; // drawn once it's known where it works
    try {
      const [df, u] = await Promise.all([git(['diff', 'HEAD', '--no-color', '--no-ext-diff']), git(['ls-files', '--others', '--exclude-standard'])]);
      if (!ours()) return;
      const files = [];
      for (const l of df.split('\n')) {
        if (l.startsWith('diff --git ')) files.push({name: l.slice(l.lastIndexOf(' b/') + 3), lines: [], a: 0, d: 0});
        else if (files.length) {
          const f = files.at(-1);
          if (!f.on && !l.startsWith('@@')) { if (/^(new|deleted|rename|Binary)/.test(l)) f.note = l.replace(/ mode.*| files? .*/, '').replace('Binary', 'binary'); continue; }
          f.on = true; f.lines.push(l); if (l[0] === '+') f.a++; if (l[0] === '-') f.d++;
        }
      }
      const loose = u.trim().split('\n').filter(Boolean), MOST = 1500;
      pane.innerHTML = `<div class=pane-head><span class=text-dim title="${esc(info.cwd)}">${files.length ? plural(files.length, 'file') + ' changed' : 'Nothing changed'} in ${esc(project(info.cwd))}, not committed</span><button class="key key-plain" data-again>refresh</button></div>
        ${files.map((f, i) => `<details class=change${files.length <= 5 && f.lines.length < 300 ? ' open' : ''} data-i=${i}><summary><span class=what>${pathWords(f.name)}</span>${f.note ? `<span class=text-dim>${esc(f.note)}</span>` : ''}<span class=more>${counts(f.a, f.d)}</span></summary><div></div></details>`).join('')}
        ${loose.length ? `<details${loose.length <= 8 ? ' open' : ''}><summary class=pane-title>${plural(loose.length, 'new file')}, not added to git</summary>${loose.slice(0, 200).map(x => `<div class=loose>${pathWords(x)}</div>`).join('')}${loose.length > 200 ? `<p class=text-dim>and ${loose.length - 200} more</p>` : ''}</details>` : ''}
        ${files.length || loose.length ? '' : '<div class=empty>nothing changed since the last commit</div>'}`;
      const fill = d => { const f = files[d.dataset.i], b = d.lastElementChild; if (d.open && !b.childElementCount) b.innerHTML = diffLines(f.lines.slice(0, MOST)) + (f.lines.length > MOST ? `<p class=text-dim>${f.lines.length - MOST} more lines not shown</p>` : ''); };
      $$('.change', pane).forEach(d => { fill(d); d.addEventListener('toggle', () => fill(d)); });
      $('[data-again]', pane).onclick = drawChanges;
    } catch (e) { if (ours()) { if (e === 401) return signIn(); pane.innerHTML = `<div class=empty><p>couldn't read its changes: ${esc(e)}</p><p><button class=key data-again>try again</button></p></div>`; $('[data-again]', pane).onclick = () => { pane.innerHTML = ''; drawChanges(); }; } }
  };

  // ── its agents: those at work first, the finished folded ──
  let recorded = [], tabTimer = null, oldOpen = false;
  const agentRows = () => {
    const l = recorded.map(s => ({...s})), byId = new Map(l.map(s => [s.id, s])), byCall = new Map(l.filter(s => s.toolUseId).map(s => [s.toolUseId, s]));
    for (const t of tasks.values()) if (t.Kind === 1) {
      let r = byId.get(t.ID) || byCall.get(t.CallID);
      if (!r) l.push(r = {id: t.ID, toolUseId: t.CallID, pending: true});
      r.description ||= t.Label || t.Agent;
      r.state = !t.done ? 'working' : t.result === 'failed' ? 'failed' : t.result === 'killed' ? 'stopped' : 'done';
      if (t.status && (!t.done || !r.activity)) r.activity = t.status;
    }
    for (const r of l) {
      // one that's a session of its own is as the list has it; one the list
      // has let go is over
      const row = r.hosted && rowOf(m, r.hosted);
      if (r.hosted) { r.state = row ? row.st : 'done'; if (row) r.activity = row.needs ? 'needs ' + row.needs : row.detail || r.activity; }
      const c = r.toolUseId && conv.calls.get(r.toolUseId);
      r.state ||= c ? (!c._done ? 'working' : c._bad ? 'failed' : 'done') : 'done';
      r.on = atWork(r.state) || r.state === 'blocked';
      r.when = +new Date(r.modified || r.born || 0) || 0;
    }
    return l.sort((a, b) => b.on - a.on || b.when - a.when);
  };
  const agentWords = {working: '✻ working', starting: '✻ starting', failed: '<span class=text-red>✗ failed</span>', blocked: '<span class=text-yellow>● needs you</span>', done: '✓ done', stopped: '· stopped'};
  const drawAgents = () => {
    agentsChanged = false;
    const l = agentRows(), over = l.filter(r => !r.on), items = l.filter(r => r.on).map(r => ({k: r.id, r}));
    if (over.length) { items.push({k: ':over', n: over.length}); if (oldOpen || !items.some(x => x.r)) over.slice(0, 200).forEach(r => items.push({k: r.id, r})); }
    if (!l.length) { pane.innerHTML = '<div class=empty>no agents of its own</div>'; return; }
    $('.empty,.skeleton', pane)?.remove();
    keyed(pane, items, x => x.k, x => x.r ? el('<button class=row><div class=row-top><b></b><time></time></div><div class=row-sub><span class=why></span></div></button>') : el('<button class=rule data-over><b></b><span></span></button>'), (e, x) => {
      if (!x.r) { e.ariaExpanded = String(oldOpen); set(e, 'b', 'Finished'); set(e, 'span', String(x.n)); return; }
      const r = x.r, t = $('time', e);
      e._r = r; e.disabled = !!r.pending;
      set(e, 'b', r.description || r.type || r.id); set(e, '.why', [agentWords[r.state] || esc(r.state), r.model && esc(modelName(r.model)), r.activity && esc(r.activity)].filter(Boolean).join(' · '), true);
      if (r.when) { t.dataset.t = new Date(r.when).toISOString(); t.textContent = ago(t.dataset.t); }
    });
  };
  const openSub = async s => {
    if (s.hosted) return go(`#/s/${enc(m.name)}/${enc(s.hosted)}`);
    const d = sheet(s.description || s.id, '<div class=sublog><div class="skeleton h-40"></div></div>', 'subagent'), b = $('.sublog', d);
    try {
      const v = await askJson(m, `${at}/subagents/${enc(s.id)}/events?limit=400&slim=1`);
      if (!d.isConnected) return;
      b.replaceChildren();
      const c = conversation(b);
      (v.events || []).forEach((e, i) => c.event(e, i));
      if (!b.childElementCount) b.textContent = 'nothing said yet';
      d.scrollTop = d.scrollHeight;
    } catch (e) { if (e === 401) return signIn(); b.textContent = `couldn't load it: ${e}`; }
  };

  // ── its shells: what runs in the background, then what did ──
  const drawShells = () => {
    const l = [...tasks.values()].filter(t => !t.done && t.Kind !== 1).map(t => ({k: 't' + t.ID, t}));
    const cs = [...conv.calls.values()].filter(c => c._call.Kind === K.SHELL && c._call.Input?.Background && !l.some(x => x.t.CallID === c._call.ID)).reverse();
    const items = l.concat(cs.map(c => ({k: 'c' + c._call.ID, c})));
    if (!items.length) { pane.innerHTML = '<div class=empty>nothing in the background</div>'; return; }
    $('.empty', pane)?.remove();
    keyed(pane, items, x => x.k, x => el(`<div class=row><div class=row-top><b></b>${x.t ? `<button class="key key-plain key-bad" data-stop="${esc(x.t.ID)}">stop</button>` : '<button class="key key-plain" data-out>output</button>'}</div><div class=row-sub><span class=why></span></div></div>`), (e, x) => {
      e._c = x.c;
      set(e, 'b', x.t ? x.t.Label || x.t.ID : callWhat(x.c._call));
      set(e, '.why', x.t ? `✻ running ${esc(x.t.status || '')}` : x.c._bad ? '<span class=text-red>✗ failed</span>' : '✓ started', true);
    });
  };
  const drawOverview = async () => {
    pane.innerHTML = '<div class="skeleton h-40"></div>';
    let v = null;
    try { v = await askJson(m, at + '/overview'); } catch (e) { if (e === 401) return signIn(); if (sc.live && tab === 'overview') pane.innerHTML = `<div class=empty>couldn't read it: ${esc(e)}</div>`; return; }
    if (!sc.live || tab !== 'overview') return;
    if (!v.turns && !v.window) { pane.innerHTML = '<div class=empty>nothing to count yet</div>'; return; }
    const tok = n => n >= 1e6 ? (n / 1e6).toFixed(1) + 'M' : n >= 1e3 ? Math.round(n / 1e3) + 'k' : String(n || 0), mins = Math.round((v.workingMs || 0) / 6e4);
    const pct = v.window ? Math.min(100, Math.round(100 * (v.context || 0) / v.window)) : 0;
    // a history with no times in it (Claude Code's, read back) can't say how
    // many turns it had or how long they took: those are left out
    const timed = v.first > 0, stat = (k, x, more = '') => x ? `<div class=stat><small>${k}</small><b>${x}</b>${more}</div>` : '', models = Object.entries(v.models || {}).filter(([, c]) => c > 0);
    pane.innerHTML = `<div class=stats>${stat('Spent', money(v.cost))}${stat('Context', v.window ? pct + '%' : tok(v.context), v.window ? `<small>${tok(v.context)} of ${tok(v.window)}</small><meter min=0 max=100 value=${pct}></meter>` : '')}${timed ? stat('Turns', v.turns) + stat('Working', mins >= 60 ? `${Math.floor(mins / 60)}h ${mins % 60}m` : mins + 'm') : ''}${stat('Written', v.output ? tok(v.output) : '', '<small>tokens</small>')}${stat('Read from cache', v.cacheRead ? tok(v.cacheRead) : '', '<small>tokens</small>')}</div>
      ${models.length > 1 ? `<h3 class=pane-title>Models</h3><table class=ttable>${models.sort((a, b) => b[1] - a[1]).map(([k, c]) => `<tr><td>${esc(modelName(k))}</td><td>${money(c)}</td></tr>`).join('')}</table>` : ''}
      ${v.tools?.length ? `<h3 class=pane-title>Tools</h3><table class=ttable>${v.tools.map(t => `<tr><td>${esc(toolWords(t.name))}</td><td>${t.calls || 0}</td><td class=text-red>${t.failed ? `${t.failed} failed` : ''}</td></tr>`).join('')}</table>` : ''}`;
  };
  const drawMore = () => {
    const on = agentsNow(), sh = shellsNow();
    pane.innerHTML = [['changes', 'Changes', changed?.files ? `${plural(changed.files, 'file')} not committed` : 'what it did to the files'], ['agents', 'Agents', on ? `${on} running` : 'what it handed to others'], ['shells', 'Shells', sh ? `${sh} running` : 'what runs in the background'], ['overview', 'Overview', 'time, cost and context']].map(([t, w, n]) => `<a class="row menu-row" href="${hash(t)}"><b>${w}</b><small>${n}</small></a>`).join('') + '<button class="row menu-row" data-det><b>Settings</b><small>model, effort, permissions, away</small></button>';
  };
  pane.onclick = e => {
    if (e.target.closest('[data-over]')) { oldOpen = !oldOpen; return drawAgents(); }
    if (e.target.closest('[data-det]')) return details();
    const stop = e.target.closest('[data-stop]')?.dataset.stop, row = e.target.closest('.row');
    if (stop) return op({op: 'stop_task', id: stop});
    if (e.target.closest('[data-out]')) { const d = sheet('output', '<div class=sublog></div>'), n = row._c.cloneNode(true); n.open = true; $('.sublog', d).append(n); return; }
    if (tab === 'agents' && row?._r) openSub(row._r);
  };

  // ── its tabs: the conversation runs on under whichever is shown ──
  const places = {};
  const setTab = t => {
    if (t === tab) return;
    if (tab) places[tab] = scrollY;
    clearInterval(tabTimer); tab = t;
    $$('.tab', nav).forEach(b => { const on = b.dataset.t === t; b.classList.toggle('tab-on', on); on ? b.setAttribute('aria-current', 'page') : b.removeAttribute('aria-current'); });
    const c = t === 'c';
    for (const s of ['#log', '#outbox', '#composer']) $(s).classList.toggle('hidden', !c);
    $('#wait').classList.toggle('hidden', !c || !replaying);
    pane.classList.toggle('hidden', c); pane.replaceChildren();
    if (t === 'agents') {
      drawAgents();
      let asking = false;
      const poll = async () => { if (asking || document.hidden) return; asking = true; try { const v = await askJson(m, at + '/subagents'); if (sc.live && tab === 'agents') { recorded = v.subagents || []; drawAgents(); } } catch (e) { if (e === 401) signIn(); } finally { asking = false; } };
      poll(); tabTimer = setInterval(poll, 5000);
    }
    if (t === 'shells') drawShells();
    if (t === 'changes') drawChanges();
    if (t === 'overview') drawOverview();
    if (t === 'more') drawMore();
    if (c && stick) down(); else scrollTo(0, places[t] || 0);
    lastY = scrollY; paint(); acts(); head(); drawNow();
    if (c) toBox();
  };
  sc.on(() => clearInterval(tabTimer));
  nav.onclick = e => { const b = e.target.closest('[data-t]'); if (b?.dataset.t === tab) { e.preventDefault(); if (tab === 'c') { stick = true; down(); } } };

  // ── details: how it is, and what can be changed about it ──
  let open = null, was = '';
  const details = () => {
    open = sheet(info.name || id, '<div id=dt class=space-y-3></div>', 'details'); was = '';
    open.addEventListener('close', () => { open = null; });
    drawDetails();
    offersOf(m, info.kind || 'claude').then(() => { if (open) { was = ''; drawDetails(); } }, () => {});
  };
  const drawDetails = () => {
    if (!open || $('#dt', open).contains(document.activeElement) && document.activeElement.matches('select')) return;
    const v = offers.get(m.name + '/' + (info.kind || 'claude'))?.v, modes = info.permissionModes?.length ? info.permissionModes : v?.modes || [];
    const hm = d => new Date(d).toLocaleTimeString([], {hour: '2-digit', minute: '2-digit'}), lim = info.limit, away = info.away && !info.away.ended, held_ = info.away?.held?.length;
    const pick = (k, label, l, now) => l.length ? `<label class=ask-for>${label}<select class=field data-set=${k}>${(l.some(x => x.id === now) ? l : [{id: now || ''}, ...l]).map(x => `<option value="${esc(x.id)}"${x.id === (now || '') ? ' selected' : ''}>${esc(x.name || x.id || 'default')}</option>`).join('')}</select></label>` : '';
    const html = `<dl class=facts><dt>agent</dt><dd>${esc(agentName(info.kind))}</dd><dt>folder</dt><dd>${esc(home(info.cwd))}</dd><dt>machine</dt><dd>${esc(m.name)}</dd>${info.costUsd ? `<dt>spent</dt><dd>${money(info.costUsd)}</dd>` : ''}</dl>
      <div class=ask-for><span>model</span><button class="field pick" data-model>${esc(modelWords(v, info.model) || 'default')}</button></div>
      <div class=ask-for><span>account</span><button class="field pick" data-account>Switch account</button></div>
      ${pick('effort', 'effort', v?.efforts || [], info.effort)}${pick('mode', 'permissions', modes, info.permissionMode)}
      ${lim ? `<p>usage limit until ${hm(lim.resetsAt)}; it ${lim.continue ? 'carries on then' : 'waits for you'} <button class=key data-l=${lim.continue ? 0 : 1}>${lim.continue ? "don't carry on" : 'carry on then'}</button></p>` : ''}
      <div>${info.away ? `<p class=text-sub>${away ? "you're away" : 'your away is over'}${held_ ? ` · ${held_} held for you` : ''}</p><button class=key data-back>${away ? "I'm back" : 'ok'}</button>` : `<p class=text-dim>going away? it carries on without asking, for</p><div class="flex flex-wrap gap-1.5 pt-1">${[1, 2, 4, 8].map(h => `<button class=key data-h=${h}>${h}h</button>`).join('')}</div>`}</div>`;
    if (html === was) return;
    was = html;
    const b = $('#dt', open);
    b.innerHTML = html;
    b.onchange = async e => {
      const k = e.target.dataset.set, x = e.target.value;
      if (!k) return;
      if (k === 'mode' && /bypass|danger|full/i.test(x) && !await confirmSheet('no more questions', `${info.name || id} will run anything, on ${m.name}, without asking you.`, 'never ask', true)) { was = ''; e.target.blur(); return drawDetails(); }
      if (await op({op: k, [k]: x})) toast(`${k === 'mode' ? 'permissions' : k}: ${x}`);
    };
    b.onclick = async e => {
      const t = e.target.closest('button');
      if (!t) return;
      if (t.dataset.model !== undefined) { const got = await pickModel(m, info.kind || 'claude', info.model); if (got && got !== info.model && await op({op: 'model', model: got})) { usedModel(m, info.kind || 'claude', got); toast('model: ' + modelWords(v, got)); } }
      if (t.dataset.account !== undefined) { open?.close(); return accountSheet(m, info.kind || 'claude'); }
      if (t.dataset.l) op({op: 'limit', now: t.dataset.l === '1'});
      if (t.dataset.back !== undefined) op({op: 'away'});
      if (t.dataset.h) { const now = new Date(); if (await op({op: 'away', away: {from: now.toISOString(), until: new Date(+now + t.dataset.h * 3600e3).toISOString(), next: '0001-01-01T00:00:00Z'}})) toast(`away for ${t.dataset.h}h`); }
    };
  };

  // ── the stream: the conversation's end, then what happens ──
  // Its start is drawn out of sight and shown whole, already at its end.
  let es = null, timer = 0, heard = 0, tries = 0;
  const shown = () => { replaying = false; log.hidden = false; $('#wait').classList.add('hidden'); };
  const stream = () => {
    es?.close(); clearTimeout(timer); es = null;
    if (document.hidden) return;
    const source = es = new EventSource(`${baseOf(m)}/api${at}/events?resume=1&tail=1&slim=1&zip=1${last ? `&after=${enc(last)}` : ''}`);
    source.onmessage = x => {
      if (!sc.live || source !== es) return;
      heard = Date.now(); tries = 0;
      if (x.lastEventId) last = x.lastEventId;
      const e = JSON.parse(x.data);
      if (e.t === 'restart') { last = ''; return stream(); }
      if (e.t === 'reset') {
        generation++; busy = false; pending.clear(); conv.clear(); tasks.clear(); asks.forEach(a => { a._old = a._id === undefined; });
        live = plan = planNow = null; evts = []; lo = 0; cursor = null; more = false; seenIds.clear(); told = new Map(); $('#earlier').textContent = 'show earlier';
        replaying = !!e.e?.replay; log.hidden = replaying; stick = true;
        if (!replaying) shown();
        return;
      }
      if (e.t === 'resume') { if (live) live._again = true; return; }
      if (e.t === 'ready') {
        shown();
        asks.forEach((a, k) => { if (a._old) drop(k); });
        // told no more of it: the final answer has been drawn
        if (live?._again) { pending.delete(live); live.remove(); live = null; }
        trim(); down(); changedSoon(); nowSoon();
        return;
      }
      apply(e, evts.length);
      if (drawn.has(e.t) && !e.twice) { evts.push(e); trim(); }
    };
    source.onerror = async () => {
      if (source !== es || !sc.live || source.readyState !== 2) return;
      es = null; tries++;
      // refused outright: whether it's gone, or its machine is away
      try { await askJson(m, `${at}/events/before?limit=1`); } catch (err) {
        if (!sc.live) return;
        if (err === 401) return signIn();
        if (replaying) { $('#wait').innerHTML = `<div class=empty><p>couldn't open it: ${esc(err)}</p></div>`; }
        if (err.sure) return;
      }
      if (sc.live && !es) timer = setTimeout(stream, Math.min(30e3, 1500 * 2 ** Math.min(tries, 5)));
    };
  };
  let last = '';
  hear(sc, document, 'visibilitychange', () => { if (document.hidden) { es?.close(); es = null; } else stream(); });
  hear(sc, window, 'online', stream);
  sc.on(() => { es?.close(); clearTimeout(timer); });

  curTab = {m, id, set: setTab, get live() { return sc.live; }};
  sc.on(() => { if (curTab?.id === id && curTab.m === m) curTab = null; });
  // one you had open is shown as it was, and carries on from there
  const key = m.name + '/' + id, was_ = open_.get(key);
  if (was_) {
    ({evts, lo, cursor, more, told, planNow, last} = was_);
    was_.seen.forEach(x => seenIds.add(x)); was_.tasks.forEach((v, k) => tasks.set(k, v));
    info = {...was_.info, ...info};
    log.append(older(lo, evts.length));
    shown();
    was_.asked.forEach(([t, v]) => ask(t, v));
  }
  sc.on(() => {
    open_.delete(key);
    if (replaying || !last) return;
    open_.set(key, {evts, lo: Math.max(lo, evts.length - 150), cursor, more, told, planNow, last, info, seen: seenIds, tasks, asked: [...asks.values()].filter(a => a._told).map(a => a._told)});
    if (open_.size > 8) open_.delete(open_.keys().next().value);
  });
  grow(); setTab(init); stream();
  toBox();
}
const wideTabs = () => !phoneQ.matches;

// picture is an image file as a send carries it. A type an agent can't take
// (a phone's HEIC, say) or a big one is redrawn as a JPEG at most 2000px.
const takes = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
async function picture(f) {
  let blob = f;
  if (!takes.includes(f.type) || f.size > 4.5e6) {
    const bm = await createImageBitmap(f).catch(() => { throw "can't be read"; }), k = Math.min(1, 2000 / Math.max(bm.width, bm.height));
    const c = document.createElement('canvas'); c.width = Math.round(bm.width * k); c.height = Math.round(bm.height * k);
    c.getContext('2d').drawImage(bm, 0, 0, c.width, c.height);
    blob = await new Promise((ok, no) => c.toBlob(b => b ? ok(b) : no("can't be read"), 'image/jpeg', 0.85));
  }
  const url = await new Promise((ok, no) => { const r = new FileReader(); r.onload = () => ok(r.result); r.onerror = () => no(r.error); r.readAsDataURL(blob); });
  return {type: blob.type, data: url.slice(url.indexOf(',') + 1)};
}
