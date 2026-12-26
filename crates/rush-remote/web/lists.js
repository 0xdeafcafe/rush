'use strict';
// Every machine's sessions in one list, a new session, the feed and the
// paired devices.

// ── the list ──
const groupNames = [['blocked', 'Needs you'], ['working', 'Working'], ['idle', 'Recent'], ['past', 'Earlier']];
// how many runs are listed under a session, as the terminal lists them
const RUNS_SHOWN = 3, PAST_SHOWN = 40;
// more than this many that are over are listed by project
const PAST_FLAT = 12;
// one attached from a machine whose own list has it is that machine's
const own = all => { const has = new Set(all.map(r => r.key)); return all.filter(r => !(r.remote && lists.get(r.remote)?.at && (has.has(r.remote + '/' + r.id) || [...lists.get(r.remote).rows.values()].some(x => x.sessionId && x.sessionId === r.sessionId)))); };
const byNewest = (a, b) => b.since - a.since || (a.key < b.key ? -1 : 1);

// arrange is the list as it's drawn: a rule a group, then each session with
// its runs at work under it. One that waits on you is always in Needs you,
// whosever run it is, saying whose. words and mach narrow it.
function arrange(all, {words = [], mach = '', folded = new Set(), more = {}} = {}) {
  all = own(all).filter(r => !mach || r.mach === mach);
  const by = new Map(all.map(r => [r.key, r]));
  const over = r => r.parent ? by.get(r.mach + '/' + r.parent) : undefined;
  const root = r => { const seen = new Set(); while (over(r) && !seen.has(r)) { seen.add(r); r = over(r); } return r; };
  const text = r => [r.name, r.id, r.sessionId, r.cwd, r.mach, r.kind, agentName(r.kind), r.account, r.model, r.detail, r.needs].join(' ').toLowerCase();
  const runs = new Map(), out = [], into = new Map(groupNames.map(([g]) => [g, []]));
  for (const r of all) {
    const p = over(r);
    if (words.length) { const t = text(r); if (words.every(w => t.includes(w))) into.get(r.group).push({r, under: p}); continue; }
    if (p && r.group === 'blocked') into.get('blocked').push({r, under: p});
    else if (p) { const k = root(r).key; if (!runs.has(k)) runs.set(k, []); runs.get(k).push(r); }
  }
  if (!words.length) for (const r of all) if (!over(r)) {
    // a run that has nothing to do has nothing to say here: its session's
    // Agents has it
    const mine = (runs.get(r.key) || []).filter(x => x.group === 'working');
    into.get(mine.length && r.group !== 'blocked' ? 'working' : r.group).push({r, mine});
  }
  for (const [g, name] of groupNames) {
    const in_ = into.get(g).sort((a, b) => byNewest(a.r, b.r));
    if (!in_.length) continue;
    // what waits on you is never folded away
    const closed = !words.length && g !== 'blocked' && folded.has(g);
    out.push({k: 'h:' + g, hdr: g, name, n: in_.length, closed});
    if (closed) continue;
    const rows = (l, g) => {
      const most = more[g] || PAST_SHOWN;
      for (const x of l.slice(0, most)) {
        out.push({k: x.r.key, r: x.r, under: x.under});
        const mine = (x.mine || []).sort(byNewest);
        mine.slice(0, RUNS_SHOWN).forEach(r => out.push({k: r.key, r, run: true}));
        if (mine.length > RUNS_SHOWN) out.push({k: x.r.key + ':more', more: mine.length - RUNS_SHOWN, of: x.r});
      }
      if (l.length > most) out.push({k: 'more:' + g, rest: l.length - most, g});
    };
    // what's long over is by project, each opened on its own
    const of = new Map();
    if (g === 'past' && !words.length && in_.length > PAST_FLAT) for (const x of in_) { const p = project(x.r.cwd) || 'elsewhere'; of.has(p) ? of.get(p).push(x) : of.set(p, [x]); }
    if (of.size < 2) { rows(in_, g); continue; }
    for (const [p, l] of of) {
      const key = 'past/' + p, open = folded.has(key);
      out.push({k: 'h:' + key, hdr: key, name: p, n: l.length, closed: !open, inner: true});
      if (open) rows(l, key);
    }
  }
  return out;
}
const linkOf = (r, tab) => `#/s/${enc(r.mach)}/${enc(r.id)}${tab ? '/' + tab : ''}`;
const itemEl = x => x.hdr ? el(`<button class=rule data-group="${x.hdr}"><b></b><span></span></button>`)
  : x.more ? el('<a class="row row-more"></a>')
  : x.rest ? el(`<button class="row row-more" data-rest="${x.g}"></button>`)
  : el('<a class=row><div class=row-top><span class=mark></span><b></b><span class=mach></span><time></time></div><div class=row-sub><span class=why></span></div></a>');
const itemSet = (e, x) => {
  if (x.hdr) {
    e.ariaExpanded = String(!x.closed);
    e.classList.toggle('rule-in', !!x.inner);
    set(e, 'b', x.name); set(e, 'span', String(x.n));
    return;
  }
  if (x.more) { e.href = linkOf(x.of, 'agents'); set(e, '', `⇉ ${plural(x.more, 'more agent')}`); return; }
  if (x.rest) { set(e, '', `↓ ${x.rest} more`); return; }
  const r = x.r, href = linkOf(r);
  if (e.getAttribute('href') !== href) e.setAttribute('href', href);
  if (e.dataset.state !== r.st) e.dataset.state = r.st;
  if (e.dataset.g !== r.group) e.dataset.g = r.group;
  e.classList.toggle('row-run', !!x.run);
  set(e, '.mark', r.failed && r.st !== 'blocked' && !atWork(r.st) ? '✗' : r.group === 'past' ? '·' : marks[r.st] || '·');
  e.classList.toggle('row-failed', !!r.failed);
  set(e, 'b', r.name || r.id);
  set(e, '.mach', machines.length > 1 && !x.run ? r.mach : '');
  const t = $('time', e), when = atWork(r.st) ? '' : r.updatedAt || '';
  if (t.dataset.t !== when) t.dataset.t = when;
  t.textContent = ago(when);
  const bits = [], of = !x.run && project(r.cwd);
  if (r.st === 'blocked') bits.push(`<span class=text-yellow>${esc(stateWords(r.st, r.needs))}</span>`);
  if (x.under) bits.push(`for ${esc(x.under.name || x.under.id)}`); else if (of) bits.push(`<span class=proj>${esc(of)}</span>`);
  if (r.st !== 'blocked') bits.push(atWork(r.st) ? esc(atWords(r.detail) || 'working') : r.failed ? `<span class=text-red>${esc(atWords(r.detail) || 'stopped with an error')}</span>` : esc(modelName(r.model) || agentName(r.kind)));
  set(e, '.why', bits.join(' <span class=dot>·</span> '), true);
};
// how many of the rows the list shows wait on you
const tally = (all, mach) => {
  all = own(all).filter(r => !mach || r.mach === mach);
  const n = all.filter(r => r.group === 'blocked').length;
  return n ? `<span class=text-yellow>● ${n} need${n > 1 ? '' : 's'} you</span>` : '';
};

// listView keeps box the list. While a pointer or the keyboard is on it,
// rows say what's new but none moves: a tap opens what it was on.
function listView(sc, box, {find = () => [], mach = () => '', cur = () => '', drawn = () => {}} = {}) {
  const more = {};
  let over = false, touching = false, still = 0, down = null;
  const held = () => touching || over || !!$('a:focus-visible', box);
  const draw = () => {
    if (!sc.live) return;
    const items = arrange(allRows(), {words: find(), mach: mach(), folded: new Set(kept.get('folded', ['past'])), more});
    keyed(box, items, x => x.k, itemEl, itemSet, held() && box.childElementCount > 0);
    $$('a.row', box).forEach(e => e.classList.toggle('row-cur', e.dataset.key === cur()));
    drawn(items);
  };
  const free = () => { clearTimeout(still); if (over || touching) { over = touching = false; draw(); } };
  const later = ms => { clearTimeout(still); still = setTimeout(free, ms); };
  hear(sc, box, 'pointermove', e => { if (e.pointerType === 'mouse') { over = true; later(4000); } });
  hear(sc, box, 'pointerleave', e => { if (e.pointerType === 'mouse') free(); });
  // From a press until its click is done nothing moves, however long it's
  // held; and a while longer on a phone, as the list is scrolled and read.
  hear(sc, box, 'pointerdown', e => { down = e.target.closest('[data-key]'); touching = true; clearTimeout(still); });
  hear(sc, window, 'pointerup', () => { if (touching) later(700); });
  hear(sc, window, 'pointercancel', () => { if (touching) later(1500); });
  hear(sc, window, 'scroll', () => { if (touching) later(700); }, {passive: true, capture: true});
  hear(sc, box, 'focusout', () => setTimeout(() => { if (sc.live && !held()) draw(); }));
  hear(sc, box, 'click', e => {
    const row = e.target.closest('[data-key]');
    // let go on another row than it was pressed on: it meant neither
    if (e.detail && down && row !== down) { e.preventDefault(); e.stopImmediatePropagation(); return; }
    const g = e.target.closest('[data-group]')?.dataset.group, rest = e.target.closest('[data-rest]');
    if (!g && !rest) return;
    if (g) { const f = new Set(kept.get('folded', ['past'])); f.has(g) ? f.delete(g) : f.add(g); kept.set('folded', [...f]); }
    const i = rest && [...box.children].indexOf(row);
    if (rest) more[rest.dataset.rest] = (more[rest.dataset.rest] || PAST_SHOWN) + 100;
    over = touching = false; draw();
    // the button is gone, the row it made way for is there
    if (rest && !e.detail) box.children[i]?.focus();
  }, true);
  sc.on(() => clearTimeout(still));
  onLists(sc, draw);
  return {draw};
}

// what of the machines can't be heard now, over the list they left
const troubles = () => [...lists.values()].filter(l => l.status === 'off' || l.status === 'stale' || (l.status === 'loading' && [...lists.values()].some(x => x.at))).map(l => l.status === 'off'
  ? `<p class=trouble><span>can't reach <b>${esc(l.m.name)}</b>${l.at ? ` · as it was ${ago(new Date(l.at).toISOString()) === 'now' ? 'just now' : ago(new Date(l.at).toISOString()) + ' ago'}` : ''}</span> <button class=key data-again="${esc(l.m.name)}">try again</button></p>`
  : `<p class=trouble>${l.at ? 'reconnecting' : 'connecting'} to <b>${esc(l.m.name)}</b>…</p>`).join('');

// the rest of the app, a press away
const moreMenu = () => menuSheet('more', [
  ['Accounts', 'switch what your agents run on, or sign in to another', () => go('#/accounts' + (curTab?.live ? '/' + enc(curTab.m.name) : ''))],
  ['The feed', "what your agents tell each other", () => go('#/feed')],
  ['Devices', 'the phones and browsers paired with ' + hub().name, () => go('#/devices')],
  ...('PushManager' in window ? [['Notify me here', 'when a session needs you or finishes, on any machine', subscribe]] : []),
]);
function homeScreen() {
  const sc = newScope();
  bar({actions: [action('new', icon('plus') + 'new', () => go('#/new')), action('more', icon('more'), moreMenu, 'More')]});
  listPane(sc, $('#main'), {drawn: () => set($('#sub'), '', tally(allRows(), pickedMach()), true)});
}

// the places, along the top of the list
const places = () => `<nav class=places aria-label=Places>${[['#/', 'Agents'], ['#/accounts', 'Accounts'], ['#/feed', 'Feed'], ['#/devices', 'Devices']].map(([h, w]) => `<a href="${h}">${w}</a>`).join('')}</nav>`;
const placed = () => { const at = ['#/accounts', '#/feed', '#/devices'].find(h => location.hash.startsWith(h)) || '#/'; $$('.places a').forEach(a => a.getAttribute('href') === at ? a.setAttribute('aria-current', 'page') : a.removeAttribute('aria-current')); };

// listPane is the list with what narrows it: a phone's home, and the side of
// a wide screen, whatever is beside it.
let findSoon = null;
function listPane(sc, root, {cur, drawn = () => {}} = {}) {
  root.innerHTML = `${places()}<div class=find role=search><input type=search class=field aria-label="Find sessions" placeholder="${touchQ.matches ? 'Find a session' : `Find a session  ${/Mac/.test(navigator.platform) ? '⌘K' : 'Ctrl K'}`}" autocomplete=off autocapitalize=off spellcheck=false></div>
    <nav class=machs aria-label=Machines></nav>
    <div id=trouble></div><div id=list></div><div id=blank></div><div id=oth></div>`;
  const search = $('.find input', root);
  let words = [];
  const openFind = findSoon = () => { search.focus(); search.select(); };
  sc.on(() => { if (findSoon === openFind) findSoon = null; });
  const closeFind = () => { search.value = ''; words = []; view.draw(); others(); };
  search.oninput = () => { words = search.value.trim().toLowerCase().split(/\s+/).filter(Boolean); view.draw(); others(); };
  search.onkeydown = e => {
    if (e.isComposing) return;
    if (e.key === 'Escape') { e.preventDefault(); closeFind(); search.blur(); }
    // Enter goes to the first it found
    if (e.key === 'Enter' && words.length) { const a = $('#list a.row', root); if (a) { e.preventDefault(); closeFind(); search.blur(); location.hash = a.getAttribute('href'); } }
  };
  hear(sc, document, 'keydown', e => {
    if (e.isComposing || e.altKey || e.shiftKey || $('dialog[open]')) return;
    const k = e.key.toLowerCase() === 'k' && (e.metaKey || e.ctrlKey);
    // in a session / begins a command
    if (!k && (e.key !== '/' || e.metaKey || e.ctrlKey || curTab?.live || e.target.closest?.('input,textarea,select'))) return;
    e.preventDefault(); openFind();
  });
  // a machine that comes or goes has its button do so; one narrowed away
  // that needs you says how much
  const drawMachs = () => {
    const box = $('.machs');
    box.classList.toggle('hidden', machines.length < 2);
    keyed(box, machines.length < 2 ? [] : ['', ...machines.map(m => m.name)], n => 'm:' + n, n => el(`<button data-mach="${esc(n)}"><span></span><small class=text-yellow></small></button>`), (e, n) => {
      e.ariaPressed = String(n === pickedMach());
      set(e, 'span', n || 'All machines');
      const k = own(allRows()).filter(r => r.group === 'blocked' && (!n || r.mach === n)).length;
      set(e, 'small', k ? ' ● ' + k : '');
    });
  };
  const view = listView(sc, $('#list'), {cur, find: () => words, mach: pickedMach, drawn: items => {
    const l = [...lists.values()].filter(l => !pickedMach() || l.m.name === pickedMach()), waiting = l.some(l => l.status === 'loading'), off = l.length && l.every(l => l.status === 'off' && !l.at);
    drawMachs();
    drawn();
    set($('#trouble'), '', troubles(), true);
    set($('#blank'), '', items.length ? '' : words.length ? '<div class=empty role=status>nothing by that name</div>'
      : waiting ? `<div role=status aria-label=Loading>${'<div class=row><div class="skeleton h-4 w-2/3 my-0.5"></div><div class="skeleton h-3 w-1/3 ml-[2ch] mt-1.5"></div></div>'.repeat(3)}</div>`
      : off ? '' : `<div class=empty><div class="flex justify-center">${bottle('h-12 w-[29px] opacity-60')}</div><p>no sessions yet</p><p><a class="key key-on" href="#/new">start one</a></p></div>`, true);
    $('.find', root).classList.toggle('hidden', !items.length && !words.length);
  }});
  $('#trouble').onclick = e => { const n = e.target.closest('[data-again]')?.dataset.again; if (n && lists.has(n)) listen(lists.get(n)); };
  $('.machs').onclick = e => {
    const b = e.target.closest('[data-key]');
    if (b) { kept.set('mach', b.dataset.mach); view.draw(); drawOthers(); }
  };

  // the machines' other sessions, their agents' own that Rush didn't start:
  // asked for when you open them, or look for something
  let found = null, open = false, asking = 0, shown = 20, missed = [];
  const others = () => {
    if ((open || words.length) && !found) {
      found = [];
      for (const m of machines) {
        asking++;
        askJson(m, '/others').then(l => { found = found.concat((l || []).map(o => ({...o, m}))).sort((a, b) => (a.updatedAt < b.updatedAt ? 1 : -1)); }, () => { missed.push(m.name); }).then(() => { asking--; if (sc.live) drawOthers(); });
      }
    }
    drawOthers();
  };
  const drawOthers = () => {
    const box = $('#oth');
    if (!$('#othlist')) box.innerHTML = `<button class=rule id=othrule><b></b><span></span></button><div id=othlist></div>`;
    const show = open || words.length > 0;
    const l = (found || []).filter(o => (!pickedMach() || o.m.name === pickedMach()) && words.every(w => [o.name, o.sessionId, o.cwd, o.agent, o.account].join(' ').toLowerCase().includes(w)));
    box.classList.toggle('hidden', words.length > 0 && !l.length);
    $('#othrule').ariaExpanded = String(show);
    set($('#othrule'), 'b', 'Not started by Rush'); set($('#othrule'), 'span', !show ? '' : [String(l.length), asking ? 'still asking…' : '', missed.length ? `couldn't ask ${missed.join(', ')}` : ''].filter(Boolean).join(' · '));
    const items = show ? l.slice(0, shown).map(o => ({...o, k: o.m.name + '/' + o.sessionId})) : [];
    if (show && l.length > shown) items.push({k: 'more', n: l.length - shown});
    keyed($('#othlist'), items, o => o.k,
      o => o.n ? el('<button class="row row-more" data-rest></button>') : el('<button class=row data-state=stopped><div class=row-top><span class=mark></span><b></b><span class=mach></span><time></time></div><div class=row-sub><span class=why></span></div></button>'),
      (e, o) => {
        if (o.n) return set(e, '', `↓ ${o.n} more`);
        e._o = o;
        set(e, 'b', o.name || o.sessionId); set(e, '.mach', machines.length > 1 ? o.m.name : '');
        const t = $('time', e); t.dataset.t = o.updatedAt || ''; t.textContent = ago(o.updatedAt);
        set(e, '.why', `<span class=proj>${esc(project(o.cwd))}</span> · ${esc([agentName(o.agent), o.account].filter(Boolean).join(' · '))}${o.live ? ' · in a terminal' : ''}`, true);
      });
  };
  $('#oth').onclick = async e => {
    if (e.target.closest('#othrule')) { open = !open; return others(); }
    if (e.target.closest('[data-rest]')) { shown += 50; return drawOthers(); }
    const o = e.target.closest('.row')?._o;
    if (!o) return;
    if (o.live) return toast('It runs in a terminal there; it can be carried on in Rush once it ends.');
    if (!await confirmSheet('carry it on in Rush', `${o.name || o.sessionId} carries on as a Rush session on ${o.m.name}, with its own agent and folder.`, 'carry on')) return;
    try { const v = await (await tell(o.m, '/sessions', {resume: o.sessionId})).json(); if (sc.live) go(`#/s/${enc(o.m.name)}/${enc(v.id)}`); else toast(`${o.name || 'it'} is in Rush now`); }
    catch (err) { failed(err); }
  };
  view.draw(); drawOthers();
  return view;
}

// ── the sidebar: a wide screen has the list beside whatever is open ──
const side = {sc: null, cur: ''};
function sideShow(cur = '') {
  side.cur = cur;
  document.body.classList.toggle('with-side', wideQ.matches);
  if (!wideQ.matches) return sideEnd();
  if (side.sc) return side.view.draw();
  const ends = [];
  side.sc = {live: true, on: f => ends.push(f), end() { this.live = false; ends.forEach(f => f()); }};
  side.view = listPane(side.sc, $('#sidelist'), {cur: () => side.cur, drawn: () => set($('#sidesub'), '', tally(allRows(), pickedMach()), true)});
}
function sideEnd() { side.sc?.end(); side.sc = null; $('#sidelist').replaceChildren(); }
function sideOff() { sideEnd(); side.cur = ''; document.body.classList.remove('with-side'); }
$('#sidemore').innerHTML = icon('more');
$('#sidemore').onclick = moreMenu;

// ── a new session ──
const modeWords = {default: 'asks first', acceptEdits: 'edits without asking', plan: 'plans first', bypassPermissions: 'never asks'};
function newScreen(on) {
  const sc = newScope();
  bar({title: 'New session', back: true});
  const draftOf = m => kept.get('new.' + m.name, {});
  let m = machines.find(x => x.name === on) || machines.find(x => x.name === (pickedMach() || kept.get('newon', ''))) || hub();
  $('#main').innerHTML = `<form id=mkform class=space-y-3><h1>What should it do?</h1>
    <textarea id=pr class=field rows=4 aria-label="First message" placeholder="Describe the work"></textarea>
    <div class=opts><label class=ask-for>Folder<input id=cwd class=field list=dirs required placeholder="~/src/project" autocapitalize=off autocorrect=off autocomplete=off spellcheck=false></label><datalist id=dirs></datalist>
    ${machines.length > 1 ? `<label class=ask-for>Machine<select id=mm class=field>${machines.map(x => `<option>${esc(x.name)}</option>`).join('')}</select></label>` : ''}</div>
    <div id=recent class=machs aria-label="Recent folders"></div>
    <button type=button id=how class="row how" aria-expanded=false><b></b><small></small></button>
    <div id=opts class="opts hidden">
      <label class=ask-for>agent<select id=ag class=field></select></label>
      <input id=customAgent class="field hidden" aria-label="Agent ID" placeholder="agent id" autocapitalize=off autocomplete=off spellcheck=false>
      <div class=ask-for><span>model</span><button type=button class="field pick" id=model></button></div>
      <div class="ask-for hidden" id=acctw><span>account</span><button type=button class="field pick" id=acct></button></div>
      <label class=ask-for id=effortw>effort<select id=effort class=field></select></label>
      <label class=ask-for id=modew>permissions<select id=mode class=field></select><small id=modenote class=text-dim></small></label></div>
    <p id=mknote class=text-dim role=status></p>
    <div class="flex justify-end"><button class="key key-on" id=mk>Start</button></div></form>`;
  const cwd = $('#cwd'), pr = $('#pr'), agent = $('#ag'), custom = $('#customAgent'), effort = $('#effort'), mode = $('#mode'), start = $('#mk'), note = $('#mknote');
  let agents = [], v = null, model = '', rev = 0, accts = [];
  // whose account it would run on
  const acctOf = () => accts.find(a => a.kind === kind())?.accounts.find(a => a.current)?.name || '';
  const readAccts = () => { const at = m; accts = []; askAccounts(at).then(l => { if (sc.live && at === m) { accts = l; sum(); } }, () => {}); };
  const kind = () => agent.value === '*' ? custom.value.trim() : agent.value || agents.find(a => a.default)?.kind || '';
  const save = () => kept.set('new.' + m.name, {cwd: cwd.value, prompt: pr.value});
  const sum = () => {
    const d = v?.defaults || {}, k = kind();
    const name = agents.find(a => a.kind === k)?.name || agentName(k);
    const mw = model || d.model ? modelWords(v, model || d.model) : 'its own model', ef = effort.value || d.effort, mo = mode.value || d.mode;
    set($('#how'), 'b', [k ? name : 'default agent', mw].join(' · '));
    set($('#acct'), '', acctOf() || 'Pick an account'); $('#acctw').classList.toggle('hidden', !accts.some(a => a.kind === k));
    set($('#how'), 'small', [acctOf() ? 'on ' + acctOf() : '', ef ? ef + ' effort' : '', mo ? modeWords[mo] || mo + ' permissions' : ''].filter(Boolean).join(' · ') || 'change the agent, model or permissions');
    set($('#model'), '', model ? modelWords(v, model) : d.model ? `Default · ${modelWords(v, d.model)}` : 'Default');
    set($('#modenote'), '', (v?.modes || []).find(x => x.id === mo)?.note || '');
    $('#modenote').classList.toggle('text-red', /bypass|danger/i.test(mo || ''));
  };
  const fill = (s, l, d) => s.replaceChildren(new Option(d ? `Default · ${d}` : 'Default', ''), ...l.map(x => new Option(x.id ?? x, x.id ?? x)));
  const pickAgent = async () => {
    const mine = ++rev, k = kind();
    custom.classList.toggle('hidden', agent.value !== '*'); custom.required = agent.value === '*';
    v = null; model = ''; fill(effort, []); fill(mode, []);
    $('#effortw').classList.add('hidden'); $('#modew').classList.add('hidden');
    note.textContent = ''; sum();
    if (!k || agent.value === '*') return;
    try {
      const got = await offersOf(m, k);
      if (!sc.live || mine !== rev) return;
      v = got;
      fill(effort, got.efforts || [], got.defaults?.effort); fill(mode, got.modes || [], got.defaults?.mode);
      $('#effortw').classList.toggle('hidden', !got.efforts?.length); $('#modew').classList.toggle('hidden', !got.modes?.length);
      sum();
    } catch (err) { if (sc.live && mine === rev) { if (err === 401) return signIn(); note.textContent = `couldn't ask what ${agentName(k)} offers: ${err}`; } }
  };
  // the projects last worked in, the first of them till you say another
  const folders = () => {
    const dirs = [...new Set([...(lists.get(m.name)?.rows.values() || [])].sort((a, b) => (a.updatedAt < b.updatedAt ? 1 : -1)).map(r => repo(r.cwd)).filter(Boolean))].slice(0, 30);
    $('#dirs').replaceChildren(...dirs.map(d => new Option('', d)));
    if (!cwd.value && document.activeElement !== cwd) cwd.value = dirs[0] || '';
    keyed($('#recent'), dirs.slice(0, 6), d => d, () => el('<button type=button></button>'), (e, d) => { e._d = d; e.ariaPressed = String(d === cwd.value.trim()); set(e, '', d === '~' ? 'home' : d.split('/').pop()); });
  };
  $('#recent').onclick = e => { const b = e.target.closest('button'); if (b) { cwd.value = b._d; save(); folders(); pr.focus(); } };
  onLists(sc, folders);
  const pickMachine = async () => {
    const at = m, was = draftOf(m);
    kept.set('newon', m.name);
    // what one machine offers says nothing of another's
    rev++; v = null; model = ''; custom.value = ''; custom.classList.add('hidden'); custom.required = false;
    fill(effort, []); fill(mode, []); $('#effortw').classList.add('hidden'); $('#modew').classList.add('hidden'); note.textContent = '';
    pr.value = was.prompt || '';
    cwd.value = was.cwd || ''; folders();
    readAccts();
    agents = []; agent.replaceChildren(new Option('Default', ''), new Option('Another, by its id…', '*'));
    sum();
    try {
      const got = await askJson(m, '/agents');
      if (!sc.live || at !== m) return;
      agents = got;
      const d = got.find(a => a.default);
      agent.replaceChildren(new Option(d ? `Default · ${d.name}` : 'Default', ''), ...got.map(a => new Option(a.name, a.kind)), new Option('Another, by its id…', '*'));
      pickAgent();
    } catch (err) { if (sc.live && at === m) { if (err === 401) return signIn(); note.textContent = `couldn't ask ${m.name} for its agents: ${err}`; } }
  };
  if ($('#mm')) { $('#mm').value = m.name; $('#mm').onchange = () => { save(); m = machines.find(x => x.name === $('#mm').value); pickMachine(); }; }
  $('#how').onclick = () => { const o = $('#opts').classList.toggle('hidden'); $('#how').ariaExpanded = String(!o); };
  agent.onchange = custom.onchange = pickAgent; effort.onchange = mode.onchange = sum;
  $('#model').onclick = async () => { const k = kind(); if (!k) return toast('pick an agent first'); const id = await pickModel(m, k, model); if (sc.live && id !== null) { model = id; v = offers.get(m.name + '/' + k)?.v || v; sum(); } };
  $('#acct').onclick = () => accountSheet(m, kind(), null, readAccts);
  pr.oninput = save; cwd.oninput = () => { save(); folders(); };
  const send = async () => {
    if (start.disabled || !$('#mkform').reportValidity()) return;
    start.disabled = true; note.textContent = `starting on ${m.name}…`;
    const to = m, k = kind(), sent = pr.value;
    try {
      const r = await (await tell(to, '/sessions', {cwd: cwd.value.trim(), agent: agent.value ? k : '', model, effort: effort.value, mode: mode.value, prompt: pr.value})).json();
      usedModel(to, k, model);
      // only the draft that was sent: another may have been begun since
      const d = draftOf(to); if (d.prompt === sent) kept.set('new.' + to.name, {cwd: d.cwd});
      if (sc.live) go(`#/s/${enc(to.name)}/${enc(r.id)}`);
    } catch (err) { if (sc.live) { start.disabled = false; note.textContent = ''; failed(err); } }
  };
  $('#mkform').onsubmit = e => { e.preventDefault(); if (e.submitter) send(); };
  // Enter in a one-line field goes on to the next; it starts nothing
  cwd.onkeydown = custom.onkeydown = e => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); pr.focus(); } };
  pr.onkeydown = e => enterSends(e, send);
  pickMachine().then(() => {});
  if (!touchQ.matches) pr.focus();
}
// Enter in a message box sends it; with ⌘, ctrl or shift it's a new line.
// Never the Enter that ends a composition (an input method, dictation), nor
// one held down.
const newLine = box => { box.focus({preventScroll: true}); box.setRangeText('\n', box.selectionStart, box.selectionEnd, 'end'); box.dispatchEvent(new Event('input')); };
const enterSends = (e, send) => {
  if (e.key !== 'Enter' || e.isComposing || e.keyCode === 229) return;
  if (e.shiftKey && !e.metaKey && !e.ctrlKey && e.target.tagName === 'TEXTAREA') return;
  e.preventDefault();
  if (e.repeat) return;
  if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) { if (e.target.tagName === 'TEXTAREA') newLine(e.target); } else send();
};

// ── devices: the hub's, whichever machine's sessions you look at ──
// ── accounts ──
// What a machine's agents run on. accountsIn draws them in box, each a press
// away from being the one in use; done hears which was switched to.
const until = ms => { const h = (ms - Date.now()) / 36e5; return !ms || h <= 0 ? '' : h < 1 ? 'resets within the hour' : h < 24 ? `resets in ${Math.round(h)}h` : `resets in ${plural(Math.round(h / 24), 'day')}`; };
const askAccounts = m => askJson(m, '/accounts').catch(e => { throw e?.words === 'Not Found' ? new Refused(`the Rush on ${m.name} is too old to switch accounts from here; update it there first`, true) : e; });
function accountsIn(sc, box, m, {kind, done = () => {}} = {}) {
  let busy = false;
  const alive = () => sc.live && box.isConnected;
  box.innerHTML = '<div role=status aria-label=Loading><div class="skeleton h-4 w-2/3 my-3"></div><div class="skeleton h-4 w-1/3 my-3"></div></div>';
  const load = () => askAccounts(m).then(l => {
    if (!alive()) return;
    l = l.filter(a => !kind || a.kind === kind);
    box.innerHTML = l.map(a => `<section class=accts><h2>${esc(a.name)}</h2>${a.accounts.map(x => {
      const full = x.limits.find(w => w.percent >= 99.5);
      return `<div class=acct${x.current ? ' data-on' : ''}><button class=acct-pick data-kind="${esc(a.kind)}" data-id="${esc(x.id)}" aria-pressed=${x.current}>
        <b>${esc(x.name)}</b>${x.email && x.email !== x.name ? `<small>${esc(x.email)}</small>` : ''}<span class=acct-on>${x.current ? 'in use' : 'use'}</span>
        ${x.problem ? `<small class=text-red>${esc(x.problem)}</small>` : full ? `<small class=text-red>${esc(full.name)} limit reached${until(full.resets) ? ', ' + until(full.resets) : ''}</small>` : ''}
        ${x.limits.map(w => `<span class=acct-lim><small>${esc(w.name)} · ${Math.round(w.percent)}% used${until(w.resets) ? ' · ' + until(w.resets) : ''}</small><meter min=0 max=100 high=80 value=${+w.percent}></meter></span>`).join('')}</button>
        ${x.current || kind ? '' : `<button class="key key-plain acct-x" data-forget="${esc(x.id)}" data-kind="${esc(a.kind)}" data-name="${esc(x.name)}" aria-label="Remove ${esc(x.name)}">remove</button>`}</div>`;
    }).join('') || '<p class=text-dim>No account is saved here yet.</p>'}
      <button class=key data-add="${esc(a.kind)}" data-name="${esc(a.name)}">${icon('plus')} Sign in to another</button></section>`).join('')
      || `<p class=text-dim>No agent on ${esc(m.name)} has accounts to switch.</p>`;
  }, e => { if (!alive()) return; if (e === 401) return signIn(); box.innerHTML = `<p class=text-red role=alert>${esc(e)}</p><button class=key data-reload>try again</button>`; });
  box.onclick = async e => {
    const b = e.target.closest('button');
    if (!b || busy) return;
    if (b.dataset.reload !== undefined) return load();
    if (b.dataset.add) return signInSheet(m, b.dataset.add, b.dataset.name, load);
    if (b.dataset.forget) {
      if (!await confirmSheet(`remove ${b.dataset.name}`, `Rush on ${m.name} drops its saved sign-in. Sessions already on it keep going.`, 'remove', true)) return;
      try { await tell(m, '/accounts/forget', {kind: b.dataset.kind, id: b.dataset.forget}); toast(`removed ${b.dataset.name}`); } catch (err) { failed(err); }
      return alive() && load();
    }
    if (!b.dataset.id || b.ariaPressed === 'true') return;
    busy = true; $('.acct-on', b).textContent = 'switching…';
    try {
      const v = await (await tell(m, '/accounts/use', {kind: b.dataset.kind, id: b.dataset.id})).json();
      if (v.problem) toast(`On ${v.name}, but its sign-in couldn't be renewed: ${v.problem}`, 'bad');
      else toast(`On ${v.name} now${v.waiting ? ` · ${plural(v.waiting, 'session')} at work ${v.waiting === 1 ? 'moves' : 'move'} when the turn ends` : ''}`);
      done(v);
    } catch (err) { failed(err); }
    busy = false;
    if (alive()) load();
  };
  load();
}
function accountsScreen(on) {
  const sc = newScope(), m = machines.find(x => x.name === on) || machines.find(x => x.name === pickedMach()) || hub();
  bar({title: 'Accounts', sub: 'on ' + esc(m.name), back: true});
  $('#main').innerHTML = `<div class=accounts>${machines.length > 1 ? `<nav class=machs aria-label=Machines>${machines.map(x => `<button aria-pressed=${x === m} data-m="${esc(x.name)}">${esc(x.name)}</button>`).join('')}</nav>` : ''}<div id=accts></div></div>`;
  $('#main').onclick = e => { const b = e.target.closest('[data-m]'); if (b) go('#/accounts/' + enc(b.dataset.m)); };
  sc.on(() => { $('#main').onclick = null; });
  accountsIn(sc, $('#accts'), m);
}
// The accounts over a session that needs another: again sends what failed
// once it's on the one picked.
function accountSheet(m, kind, again, then) {
  const d = sheet('Switch account', `${again ? '<p class=text-sub>Pick one and your last message is sent again on it.</p>' : ''}<div class=accts-box></div>`, 'accounts');
  accountsIn({get live() { return d.open; }}, $('.accts-box', d), m, {kind, done: () => { d.close(); (again || then)?.(); }});
}
// Signing in runs on the machine: its page opens here, and the code that
// page shows goes back.
async function signInSheet(m, kind, agent, then) {
  const d = sheet(`Sign in to ${agent}`, '<div id=si class=space-y-3 role=status><p class=text-sub>starting…</p></div>', 'signinto');
  const box = $('#si', d);
  let run = null, was = '', t = 0;
  const over = e => { clearTimeout(t); run = null; if (e === 401) { d.close(); return signIn(); } box.innerHTML = `<p class=text-red role=alert>${esc(e)}</p><div class="flex justify-end"><button class="key key-on" data-again>Start again</button></div>`; };
  const draw = v => {
    if (v.ended) { if (v.error) return over(v.error); run = null; d.close(); toast(`signed in to ${v.name}`); return then(); }
    const url = /^https:\/\//.test(v.url) ? v.url : '', now = [url, v.code, v.asks].join();
    if (now !== was) {
      was = now;
      box.innerHTML = !url ? `<p class=text-sub>asking ${esc(agent)} for its sign-in page…</p>` : `${v.code ? `<p>Type this code there:</p><p class=onecode>${esc(v.code)}</p>` : ''}
        <p><a class="key key-on" href="${esc(url)}" target=_blank rel=noopener>Open the sign-in page</a></p>
        ${v.code ? '<p class=text-dim>This closes by itself once you have.</p>' : '<form class=space-y-2><label class=ask-for>Then paste the code it gives you<input class=field name=code autocomplete=off autocapitalize=off autocorrect=off spellcheck=false required></label><div class="flex justify-end"><button class=key>Finish</button></div></form>'}`;
    }
    t = setTimeout(step, 1500);
  };
  const step = async () => { const id = run; if (!id || !d.open) return; try { const v = await askJson(m, '/accounts/signin/' + id); if (run === id && d.open) draw(v); } catch (e) { if (run === id && d.open) e.sure || e === 401 ? over(e) : t = setTimeout(step, 3000); } };
  const begin = async () => { was = ''; try { const v = await (await tell(m, '/accounts/signin', {kind})).json(); run = v.id; if (!d.open) return stop(); draw(v); } catch (e) { over(e); } };
  const stop = () => { clearTimeout(t); if (run) tell(m, '/accounts/signin/' + run, {cancel: true}).catch(() => {}); run = null; };
  d.addEventListener('close', stop);
  box.onclick = e => { if (e.target.closest('[data-again]')) begin(); };
  box.onsubmit = async e => {
    e.preventDefault();
    const b = $('form .key', box), code = e.target.code.value.trim();
    b.disabled = true; b.textContent = 'checking…';
    try { await tell(m, '/accounts/signin/' + run, {code}); } catch (err) { b.disabled = false; b.textContent = 'Finish'; toast(String(err), 'bad'); }
  };
  begin();
}

function devicesScreen() {
  const sc = newScope(), m = hub();
  bar({title: 'Devices', sub: 'paired with ' + esc(m.name), back: true});
  $('#main').innerHTML = `<p id=devnote class="px-3 text-red" role=status></p><div id=devlist></div>
    <p class="px-3 py-3 text-dim">Pair another in rush on ${esc(m.name)}: Settings › Remote › Pair a device. A phone scans its code; an SSH app types it when asked.</p>
    <div class="px-3 pb-10"><button class="key key-bad" id=signout>sign out of this device</button></div>`;
  const load = () => askJson(m, '/devices').then(l => {
    if (!sc.live) return;
    keyed($('#devlist'), l, d => d.id,
      d => el(`<div class="row dev"><div class=row-top><span class="mark text-dim">${d.kind === 'ssh' ? '❯' : '◰'}</span><b></b><button class="key key-plain key-bad" data-revoke="${esc(d.id)}" aria-label="Unpair ${esc(d.name)}">unpair</button></div><div class=row-sub><span class=why></span></div></div>`),
      (e, d) => {
        set(e, 'b', d.name); $('[data-revoke]', e).classList.toggle('hidden', d.id === me);
        const seen = ago(d.lastSeen);
        set(e, '.why', [d.id === me ? '<span class=text-orange>this device</span>' : '', d.live ? '<span class=text-green>● connected</span>' : `seen ${esc(seen === 'now' ? 'just now' : seen ? seen + ' ago' : 'never')}`,
          d.kind === 'ssh' ? 'SSH key' : 'browser', 'paired ' + esc(new Date(d.created).toLocaleDateString([], {day: 'numeric', month: 'short'}))].filter(Boolean).join(' · '), true);
      });
    $('#devnote').textContent = '';
  }, e => { if (!sc.live) return; if (e === 401) return signIn(); $('#devnote').textContent = `couldn't read them: ${e}`; });
  load();
  onLists(sc, load);
  const t = setInterval(() => { if (!document.hidden) load(); }, 10e3);
  sc.on(() => clearInterval(t));
  $('#devlist').onclick = async e => {
    const b = e.target.closest('[data-revoke]');
    if (!b) return;
    const name = $('b', b.closest('.row')).textContent;
    if (!await confirmSheet('unpair ' + name, 'It is signed out at once, and anything it has open ends.', 'unpair', true)) return;
    try { await tell(m, `/devices/${enc(b.dataset.revoke)}/revoke`, {}); toast('unpaired ' + name); if (sc.live) load(); }
    catch (err) { failed(err); }
  };
  $('#signout').onclick = async () => {
    if (!await confirmSheet('sign out', "You'll need a new pairing code, or the token, to sign in again. Drafts kept on this device are deleted.", 'sign out', true)) return;
    try {
      const reg = await navigator.serviceWorker?.getRegistration(); await (await reg?.pushManager?.getSubscription())?.unsubscribe();
    } catch {}
    let out = false;
    if (me) await tell(m, `/devices/${enc(me)}/revoke`, {}).then(() => { out = true; }, e => { out = e === 401; });
    await fetch('/api/logout', {method: 'POST'}).then(r => { out = out || r.ok; }, () => {});
    if (!out) return toast(`Not signed out: can't reach ${m.name}. Try again when you can.`, 'bad');
    kept.forget('d.'); kept.forget('new'); kept.forget('chirp');
    location.replace(location.pathname);
  };
}

// ── the feed: the hub's board (rush feed), read and posted to ──
function feedScreen() {
  const sc = newScope(), m = hub();
  bar({title: 'The feed', sub: esc(m.name), back: true});
  $('#main').innerHTML = `<form id=fsay class="p-3 hidden"><label class=ask-for>chirp as you<textarea id=ftxt class=field rows=2 placeholder="what's happening; #hashtags sort it"></textarea></label>
    <div class="flex justify-end pt-2"><button class="key key-on">post</button></div></form><p id=fnote class="px-3 py-2 text-dim" role=status>loading…</p><div id=ffeed></div>`;
  const txt = $('#ftxt'), box = $('#ffeed');
  txt.value = kept.get('chirp', ''); txt.oninput = () => kept.set('chirp', txt.value);
  const who = a => esc(a.name || a.handle || (a.sessionId ? '@' + a.sessionId : 'someone'));
  const tags = s => esc(s).replace(/(^|\s)(#[\p{L}\p{N}][\p{L}\p{N}-]*)/gu, '$1<span class=text-orange>$2</span>');
  let gen = 0, later = false;
  hear(sc, box, 'focusout', () => { if (later) { later = false; setTimeout(() => sc.live && load(), 300); } });
  const load = async () => {
    const mine = ++gen;
    let v;
    try { v = await askJson(m, '/feed'); } catch (e) { if (sc.live && mine === gen) { if (e === 401) return signIn(); $('#fnote').textContent = `couldn't read the feed: ${e}`; } return; }
    if (!sc.live || mine !== gen) return;
    // you're writing in one: it stays where it is till you're done
    if (box.contains(document.activeElement) && document.activeElement.matches('input')) { later = true; return; }
    const threads = v.threads || [];
    $('#fsay').classList.toggle('hidden', !v.on);
    $('#fnote').textContent = !v.on ? 'The feed is off. In rush, #feed on turns it on.' : threads.length ? '' : 'no chirps yet';
    // a thread's reply box is kept as it is: only its words are drawn again
    keyed(box, threads, t => t.id, t => el(`<details class=chirp data-id="${esc(t.id)}"><summary><span class=who></span><time></time><span class=what></span></summary><div class=msgs></div>
      <form class=actions><input class=field aria-label=Reply placeholder=reply enterkeyhint=send><button class="key key-on">reply</button><button type=button class=key data-resolve></button></form></details>`), (e, t) => {
      e.toggleAttribute('data-resolved', !!t.resolved);
      set(e, '.who', `${who(t.author)}${t.to ? ` → ${who(t.to)}` : ''}${t.author.project ? ` <span class=text-dim>#${esc(t.author.project.split('/').pop().toLowerCase().replace(/[^a-z0-9]+/g, '-'))}</span>` : ''}`, true);
      set(e, '.what', tags(t.title), true);
      const w = $('time', e); w.dataset.t = t.updatedAt; w.textContent = ago(t.updatedAt);
      set(e, '.msgs', (t.messages || []).map(x => `<div class=msg><span class=who>${who(x.author)}</span><div class=body>${tags(x.text)}</div></div>`).join(''), true);
      $('.actions', e).classList.toggle('hidden', !v.on);
      set(e, '[data-resolve]', t.resolved ? 'unresolve' : 'resolve');
    });
  };
  // one at a time an editor, and what's typed meanwhile stays
  const say = async (field, o, clear) => {
    const sent = field.value;
    if (field._busy || !sent.trim()) return;
    field._busy = true;
    try { await tell(m, '/feed', o); if (field.value === sent) { field.value = ''; clear?.(); } if (sc.live) load(); }
    catch (e) { failed(e); } finally { field._busy = false; }
  };
  $('#fsay').onsubmit = e => { e.preventDefault(); say(txt, {op: 'post', text: txt.value.trim()}, () => kept.set('chirp', '')); };
  txt.onkeydown = e => enterSends(e, () => $('#fsay').requestSubmit());
  box.addEventListener('submit', e => { e.preventDefault(); const d = e.target.closest('[data-id]'), i = $('input', d); say(i, {op: 'reply', id: d.dataset.id, text: i.value.trim()}); });
  box.addEventListener('keydown', e => { if (e.key === 'Enter' && (e.isComposing || e.repeat)) e.preventDefault(); });
  box.onclick = async e => {
    const b = e.target.closest('[data-resolve]');
    if (!b) return;
    const d = b.closest('[data-id]');
    b.disabled = true;
    try { await tell(m, '/feed', {op: 'resolve', id: d.dataset.id, resolve: !d.hasAttribute('data-resolved')}); if (sc.live) await load(); } catch (err) { failed(err); } finally { b.disabled = false; }
  };
  load();
  const t = setInterval(() => { if (!document.hidden) load(); }, 15000);
  sc.on(() => clearInterval(t));
}
