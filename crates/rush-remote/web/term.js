'use strict';
// The terminal app itself: rush runs on the machine and this draws its
// screen, cell for cell, and sends back keys and the mouse. It knows what
// rush writes (rush-draw): text, colours, moves and clears, not a whole
// terminal's worth.

const FONT = '"SF Mono", ui-monospace, Menlo, "JetBrains Mono", "Fira Code", Consolas, "DejaVu Sans Mono", monospace';
const rgbOf = v => { const c = getComputedStyle(document.documentElement).getPropertyValue('--' + v).trim().split(/\s+/).map(Number); return '#' + c.map(n => n.toString(16).padStart(2, '0')).join(''); };
const wideCh = c => { const n = c.codePointAt(0); return n >= 0x1100 && (n <= 0x115f || (n >= 0x2e80 && n <= 0xa4cf) || (n >= 0xac00 && n <= 0xd7a3) || (n >= 0xf900 && n <= 0xfaff) || (n >= 0xfe30 && n <= 0xfe6f) || (n >= 0xff00 && n <= 0xff60) || (n >= 0xffe0 && n <= 0xffe6) || (n >= 0x1f300 && n <= 0x1faff) || (n >= 0x20000 && n <= 0x3fffd)); };
const joins = c => /^[\p{Mn}\p{Me}\u200d\ufe0f]$/u.test(c);
// the 256 colours of a terminal that has no more
const indexed = n => { const b = ['#000000', '#cd3131', '#0dbc79', '#e5e510', '#2472c8', '#bc3fbc', '#11a8cd', '#e5e5e5', '#666666', '#f14c4c', '#23d18b', '#f5f543', '#3b8eea', '#d670d6', '#29b8db', '#ffffff']; if (n < 16) return b[n]; if (n > 231) { const g = 8 + (n - 232) * 10; return `rgb(${g},${g},${g})`; } n -= 16; const s = x => x ? 55 + x * 40 : 0; return `rgb(${s(n / 36 | 0)},${s((n / 6 | 0) % 6)},${s(n % 6)})`; };

// screen keeps the cells. feed takes what rush wrote; out gets the few
// things it asks of the terminal that aren't its screen.
function screen(cols, rows, out) {
  const blank = () => ({c: ' ', s: plain});
  const plain = {fg: '', bg: '', b: false, i: false, d: false, u: false, k: false, r: false, link: ''};
  const s = {cols, rows, x: 0, y: 0, cursor: false, dirty: new Set(), cells: []};
  let at = plain, rest = '';
  const row = () => Array.from({length: s.cols}, blank);
  const all = () => { for (let y = 0; y < s.rows; y++) s.dirty.add(y); };
  s.size = (c, r) => { s.cols = c; s.rows = r; s.cells = Array.from({length: r}, row); s.x = s.y = 0; all(); };
  const put = ch => {
    if (joins(ch)) { const p = s.cells[s.y]?.[s.x - 1]; if (p && s.x) { p.c += ch; s.dirty.add(s.y); } return; }
    const w = wideCh(ch) ? 2 : 1;
    if (s.y >= s.rows || s.x + w > s.cols) return;
    s.cells[s.y][s.x] = {c: ch, s: at}; if (w === 2) s.cells[s.y][s.x + 1] = {c: '', s: at};
    s.x += w; s.dirty.add(s.y);
  };
  const colour = (p, i) => p[i + 1] === 2 ? [`rgb(${p[i + 2] | 0},${p[i + 3] | 0},${p[i + 4] | 0})`, 4] : p[i + 1] === 5 ? [indexed(p[i + 2] | 0), 2] : ['', 1];
  const sgr = p => {
    const n = {...at};
    for (let i = 0; i < p.length; i++) {
      const v = p[i];
      if (v === 0) Object.assign(n, {...plain, link: n.link});
      else if (v === 1) n.b = true; else if (v === 2) n.d = true; else if (v === 3) n.i = true; else if (v === 4) n.u = true; else if (v === 7) n.r = true; else if (v === 9) n.k = true;
      else if (v === 22) n.b = n.d = false; else if (v === 23) n.i = false; else if (v === 24) n.u = false; else if (v === 27) n.r = false; else if (v === 29) n.k = false;
      else if (v === 38 || v === 48) { const [c, k] = colour(p, i); n[v === 38 ? 'fg' : 'bg'] = c; i += k; }
      else if (v === 39) n.fg = ''; else if (v === 49) n.bg = '';
      else if (v >= 30 && v < 38) n.fg = indexed(v - 30); else if (v >= 40 && v < 48) n.bg = indexed(v - 40);
      else if (v >= 90 && v < 98) n.fg = indexed(v - 82); else if (v >= 100 && v < 108) n.bg = indexed(v - 92);
    }
    at = n;
  };
  const clear = (y, a, b) => { if (!s.cells[y]) return; for (let x = Math.max(0, a); x < Math.min(b, s.cols); x++) s.cells[y][x] = {c: ' ', s: {...plain, bg: at.bg}}; s.dirty.add(y); };
  const csi = (kind, args, end) => {
    const p = args.split(/[;:]/).map(Number), n = p[0] || 1, last = s.rows - 1;
    if (kind === '?') { if (args === '25') { s.cursor = end === 'h'; s.dirty.add(s.y); } return; }
    if (kind) return;
    s.dirty.add(s.y);
    if (end === 'm') return sgr(p);
    if (end === 'H' || end === 'f') { s.y = Math.min(last, (p[0] || 1) - 1); s.x = Math.min(s.cols - 1, (p[1] || 1) - 1); }
    else if (end === 'A') s.y = Math.max(0, s.y - n); else if (end === 'B') s.y = Math.min(last, s.y + n);
    else if (end === 'C') s.x = Math.min(s.cols - 1, s.x + n); else if (end === 'D') s.x = Math.max(0, s.x - n);
    else if (end === 'G') s.x = Math.min(s.cols - 1, n - 1); else if (end === 'd') s.y = Math.min(last, n - 1);
    else if (end === 'X') clear(s.y, s.x, s.x + n);
    else if (end === 'K') clear(s.y, p[0] ? 0 : s.x, p[0] === 1 ? s.x + 1 : s.cols);
    else if (end === 'J') {
      if (p[0] >= 2) for (let y = 0; y < s.rows; y++) clear(y, 0, s.cols);
      else if (p[0] === 1) { for (let y = 0; y < s.y; y++) clear(y, 0, s.cols); clear(s.y, 0, s.x + 1); }
      else { clear(s.y, s.x, s.cols); for (let y = s.y + 1; y < s.rows; y++) clear(y, 0, s.cols); }
    }
    s.dirty.add(s.y);
  };
  const osc = t => {
    if (t.startsWith('8;')) at = {...at, link: t.slice(t.indexOf(';', 2) + 1)};
    else if (t.startsWith('2;') || t.startsWith('0;')) out.title(t.slice(2));
    else if (t.startsWith('52;')) { try { out.copy(new TextDecoder().decode(Uint8Array.from(atob(t.slice(t.lastIndexOf(';') + 1)), c => c.charCodeAt(0)))); } catch {} }
  };
  const ESC = /\x1b(?:\[([<>?=]?)([0-9;:]*)[ -/]*([@-~])|\]([^\x07\x1b]*)(?:\x07|\x1b\\)|[_P^X][^\x1b]*\x1b\\|[ -/]*[0-Z\\^`-~])/y;
  s.feed = text => {
    text = rest + text; rest = '';
    for (let i = 0; i < text.length;) {
      const c = text.codePointAt(i);
      if (c === 27) {
        ESC.lastIndex = i;
        const m = ESC.exec(text);
        // cut short: with what comes next
        if (!m) { if (text.length - i < 1 << 20) { rest = text.slice(i); return; } i++; continue; }
        if (m[3]) csi(m[1], m[2], m[3]); else if (m[4] !== undefined) osc(m[4]);
        i = ESC.lastIndex; continue;
      }
      if (c === 13) s.x = 0; else if (c === 10) s.y = Math.min(s.rows - 1, s.y + 1); else if (c === 8) s.x = Math.max(0, s.x - 1);
      else if (c >= 32 && c !== 127) put(String.fromCodePoint(c));
      i += c > 0xffff ? 2 : 1;
    }
  };
  s.all = all;
  s.size(cols, rows);
  return s;
}

// Lines and blocks are drawn, not written, so they meet: [left, up, right,
// down] of a cell's middle.
const LINES = {'─': [1, 0, 1, 0], '│': [0, 1, 0, 1], '┌': [0, 0, 1, 1], '╭': [0, 0, 1, 1], '┐': [1, 0, 0, 1], '╮': [1, 0, 0, 1], '└': [0, 1, 1, 0], '╰': [0, 1, 1, 0], '┘': [1, 1, 0, 0], '╯': [1, 1, 0, 0], '├': [0, 1, 1, 1], '┤': [1, 1, 0, 1], '┬': [1, 0, 1, 1], '┴': [1, 1, 1, 0], '┼': [1, 1, 1, 1], '╴': [1, 0, 0, 0], '╵': [0, 1, 0, 0], '╶': [0, 0, 1, 0], '╷': [0, 0, 0, 1], '━': [2, 0, 2, 0], '┃': [0, 2, 0, 2]};
// x, y, w, h in eighths
const BLOCKS = {'█': [0, 0, 8, 8], '▀': [0, 0, 8, 4], '▄': [0, 4, 8, 4], '▌': [0, 0, 4, 8], '▐': [4, 0, 4, 8], '▏': [0, 0, 1, 8], '▎': [0, 0, 2, 8], '▍': [0, 0, 3, 8], '▋': [0, 0, 5, 8], '▊': [0, 0, 6, 8], '▉': [0, 0, 7, 8], '▁': [0, 7, 8, 1], '▂': [0, 6, 8, 2], '▃': [0, 5, 8, 3], '▅': [0, 3, 8, 5], '▆': [0, 2, 8, 6], '▇': [0, 1, 8, 7], '▔': [0, 0, 8, 1], '▕': [7, 0, 1, 8], '▘': [0, 0, 4, 4], '▝': [4, 0, 4, 4], '▖': [0, 4, 4, 4], '▗': [4, 4, 4, 4]};

// what a terminal sends for a key; '' leaves it to the browser
const NAMED = {ArrowUp: 'A', ArrowDown: 'B', ArrowRight: 'C', ArrowLeft: 'D', Home: 'H', End: 'F', F1: 'P', F2: 'Q', F3: 'R', F4: 'S'};
const TILDE = {Insert: 2, Delete: 3, PageUp: 5, PageDown: 6, F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24};
const CODES = {Enter: 13, Tab: 9, Backspace: 127, Escape: 27};
const mac = /Mac|iPhone|iPad/.test(navigator.platform);
function keyBytes(e) {
  const mod = 1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0), k = e.key;
  // the browser's own: copying, a new tab, zooming
  if (e.metaKey || ['Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'Dead', 'Process', 'Unidentified'].includes(k)) return '';
  if (!mac && e.ctrlKey && (/^[-+=0]$/.test(k) || (e.shiftKey && /^[ci]$/i.test(k)))) return '';
  if (NAMED[k]) return mod === 1 ? (k[0] === 'F' ? '\x1bO' : '\x1b[') + NAMED[k] : `\x1b[1;${mod}${NAMED[k]}`;
  if (TILDE[k]) return `\x1b[${TILDE[k]}${mod === 1 ? '' : ';' + mod}~`;
  if (k === 'Tab' && mod === 2) return '\x1b[Z';
  if (CODES[k]) return mod === 1 ? {Enter: '\r', Tab: '\t', Backspace: '\x7f', Escape: '\x1b[27u'}[k] : `\x1b[${CODES[k]};${mod}u`;
  if ([...k].length !== 1) return '';
  if (!e.ctrlKey && !e.altKey) return k;
  // AltGr writes a character of its own
  if (!mac && e.getModifierState('AltGraph')) return k;
  // option on a Mac writes another letter: the key it's on is what's meant
  const of = e.altKey && /^(Key|Digit)(.)$/.exec(e.code), c = of ? of[2].toLowerCase() : k.toLowerCase();
  return `\x1b[${c.codePointAt(0)};${mod}u`;
}

// ── the screen ──
// Only a keyboard and a screen wide enough have it; a phone, and a machine
// that can't give one, have the pages.
const noTerm = new Set();
const termWanted = m => m && !noTerm.has(m.name) && !touchQ.matches && innerWidth >= 760 && !kept.get('pages', false);
function termScreen(m, open = '') {
  sideOff();
  const sc = newScope();
  bar({title: 'Rush'});
  document.body.classList.add('term');
  sc.on(() => document.body.classList.remove('term'));
  $('#main').innerHTML = `${machines.length > 1 ? `<nav class="places term-machs" aria-label=Machines>${machines.map(x => `<button data-m="${esc(x.name)}"${x === m ? ' aria-current=page' : ''}>${esc(x.name)}</button>`).join('')}</nav>` : ''}<div id=term><canvas></canvas><textarea id=keys aria-label="Rush, in ${esc(m.name)}" autocapitalize=off autocomplete=off autocorrect=off spellcheck=false></textarea><p id=termnote role=status>starting rush on ${esc(m.name)}…</p></div>`;
  const box = $('#term'), cv = $('canvas', box), g = cv.getContext('2d', {alpha: false}), keys = $('#keys'), note = $('#termnote');
  $('.term-machs')?.addEventListener('click', e => { const b = e.target.closest('[data-m]'); if (b) { kept.set('mach', b.dataset.m); termScreen(machines.find(x => x.name === b.dataset.m)); } });
  let id = '', one = false, es = null, tries = 0, timer = 0, frame = 0, dpr = 1, cw = 8, ch = 17, size = 13, ground = rgbOf('ground'), text = rgbOf('text');
  const say = (t, act) => { note.replaceChildren(t); note.hidden = !t; if (act) { const b = el(`<button class="key key-on">${esc(act[0])}</button>`); b.onclick = act[1]; note.append(' ', b); } };

  const fit = () => {
    dpr = devicePixelRatio || 1;
    size = Math.round(13 * dpr); g.font = `${size}px ${FONT}`;
    cw = Math.max(1, Math.round(g.measureText('M'.repeat(20)).width / 20)); ch = Math.round(size * 17 / 13);
    return {cols: Math.max(20, Math.floor(box.clientWidth * dpr / cw)), rows: Math.max(8, Math.floor(box.clientHeight * dpr / ch))};
  };
  const first = fit();
  const scr = screen(first.cols, first.rows, {
    title: t => { document.title = t || 'Rush'; },
    copy: t => navigator.clipboard?.writeText(t).then(() => toast('copied'), () => toast("This browser wouldn't let Rush copy that.", 'bad')),
  });
  sc.on(() => { document.title = 'Rush'; });
  const paper = () => { cv.width = scr.cols * cw; cv.height = scr.rows * ch; cv.style.width = cv.width / dpr + 'px'; cv.style.height = cv.height / dpr + 'px'; g.textBaseline = 'alphabetic'; };
  const drawRow = y => {
    const row = scr.cells[y], top = y * ch, base = top + Math.round((ch - size) / 2 + size * .82);
    const look = c => { let f = c.s.fg || text, b = c.s.bg || ground; return c.s.r ? [b, f] : [f, b]; };
    for (let x = 0; x < row.length;) {
      let n = x + 1; const [, b] = look(row[x]);
      while (n < row.length && look(row[n])[1] === b) n++;
      g.fillStyle = b; g.fillRect(x * cw, top, (n - x) * cw, ch); x = n;
    }
    for (let x = 0; x < row.length; x++) {
      const c = row[x], [f] = look(c), l = x * cw;
      if (c.c === '') continue;
      g.fillStyle = f; g.globalAlpha = c.s.d ? .6 : 1;
      const line = LINES[c.c], block = BLOCKS[c.c], shade = '░▒▓'.indexOf(c.c);
      if (block) { const [a, t, w, h] = block, X = Math.round(l + cw * a / 8), Y = Math.round(top + ch * t / 8); g.fillRect(X, Y, Math.round(l + cw * (a + w) / 8) - X, Math.round(top + ch * (t + h) / 8) - Y); }
      else if (shade >= 0 && c.c !== '') { g.globalAlpha = (shade + 1) / 4; g.fillRect(l, top, cw, ch); }
      else if (line) {
        const t = Math.max(1, Math.round(dpr)) * Math.max(...line), mx = l + ((cw - t) >> 1), my = top + ((ch - t) >> 1);
        if (line[0]) g.fillRect(l, my, mx + t - l, t); if (line[2]) g.fillRect(mx, my, l + cw - mx, t);
        if (line[1]) g.fillRect(mx, top, t, my + t - top); if (line[3]) g.fillRect(mx, my, t, top + ch - my);
      } else if (c.c !== ' ') { g.font = `${c.s.i ? 'italic ' : ''}${c.s.b ? '600 ' : ''}${size}px ${FONT}`; g.fillText(c.c, l, base); }
      const under = Math.max(1, Math.round(dpr));
      if (c.s.u) g.fillRect(l, base + 2 * under, cw, under);
      if (c.s.k) g.fillRect(l, base - Math.round(size * .3), cw, under);
      g.globalAlpha = 1;
    }
    if (scr.cursor && scr.y === y) { g.fillStyle = text; g.globalAlpha = .7; g.fillRect(scr.x * cw, top, cw, ch); g.globalAlpha = 1; }
  };
  const draw = () => { frame ||= requestAnimationFrame(() => { frame = 0; if (!sc.live) return; for (const y of scr.dirty) if (y < scr.rows) drawRow(y); scr.dirty.clear(); }); };

  // Keys go one request at a time, in order; what's typed meanwhile goes
  // together, and of the mouse's moves only the last.
  let waiting = '', move = '', newSize = null, sending = false;
  const flush = async () => {
    if (sending || !id) return;
    sending = true;
    while (sc.live && id && (waiting || move || newSize)) {
      const b = {}; if (waiting || move) b.keys = waiting + move; if (newSize) b.size = newSize;
      waiting = move = ''; newSize = null;
      try { await tell(m, '/term/' + id, b); }
      catch (e) { if (e === 401) { sending = false; return signIn(); } if (!e.sure) toast('Not sent: ' + e, 'bad'); break; }
    }
    sending = false;
  };
  const send = b => { waiting += move + b; move = ''; flush(); };

  const stream = () => {
    es?.close(); clearTimeout(timer);
    if (!sc.live || !id) return;
    const s = es = new EventSource(`${baseOf(m)}/api/term/${id}`);
    s.onmessage = x => {
      if (s !== es || !sc.live) return;
      const v = JSON.parse(x.data);
      if (v.end) { s.close(); id = ''; if (one) return whole(); return say('rush was closed. ', ['open it again', () => begin('')]); }
      tries = 0; say(''); scr.feed(v.o); draw();
    };
    s.onerror = () => {
      if (s !== es) return;
      s.close();
      // gone, or only out of reach: a new one starts where the last was
      if (++tries > 2) { id = ''; begin(''); } else timer = setTimeout(stream, 500 * tries);
    };
  };
  // a session that's gone, or was left: all of rush, and the address with it
  const whole = () => { history.replaceState(null, '', '#/'); begin(''); };
  const begin = async at => {
    one = !!at;
    clearTimeout(timer);
    const dim = fit(); scr.size(dim.cols, dim.rows); paper(); draw();
    try {
      const v = await (await tell(m, '/term', {...dim, open: at, text, ground})).json();
      if (!sc.live) return;
      id = v.id; stream(); keys.focus();
    } catch (e) {
      if (!sc.live) return;
      if (e === 401) return signIn();
      // an older rush, or one that keeps remote devices to some folders
      if (e.sure) { if (at && /no such session/.test(e)) return whole(); noTerm.add(m.name); return route(); }
      say(`can't reach rush on ${m.name}; trying again…`); timer = setTimeout(() => begin(at), 3000);
    }
  };
  sc.on(() => { clearTimeout(timer); es?.close(); });

  const resized = () => {
    if (!sc.live) return;
    const d = fit();
    if (d.cols === scr.cols && d.rows === scr.rows && cv.width === d.cols * cw) return;
    scr.size(d.cols, d.rows); paper(); draw(); newSize = d; flush();
  };
  const ro = new ResizeObserver(() => { clearTimeout(ro.t); ro.t = setTimeout(resized, 80); });
  ro.observe(box); sc.on(() => ro.disconnect());
  document.fonts?.ready.then(resized);

  // ── keys ──
  let composing = false;
  hear(sc, window, 'keydown', e => {
    if ($('dialog[open]')) return;
    if (document.activeElement !== keys) { if (e.target.closest?.('.term-machs')) return; keys.focus(); }
    if (composing || e.isComposing) return;
    const b = keyBytes(e);
    if (b) { e.preventDefault(); send(b); }
  });
  keys.addEventListener('compositionstart', () => { composing = true; });
  keys.addEventListener('compositionend', e => { composing = false; if (e.data) send(e.data); keys.value = ''; });
  keys.addEventListener('input', e => { if (!composing && !e.isComposing) { if (keys.value) send(keys.value); keys.value = ''; } });
  keys.addEventListener('paste', e => { e.preventDefault(); const t = e.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n').replace(/\x1b/g, ''); if (t) send(`\x1b[200~${t}\x1b[201~`); });
  hear(sc, window, 'focus', () => send('\x1b[I')); hear(sc, window, 'blur', () => send('\x1b[O'));

  // ── the mouse ──
  let held = 3, lastAt = '', rolled = 0;
  const cell = e => { const r = cv.getBoundingClientRect(); return [Math.max(0, Math.min(scr.cols - 1, Math.floor((e.clientX - r.left) * dpr / cw))), Math.max(0, Math.min(scr.rows - 1, Math.floor((e.clientY - r.top) * dpr / ch)))]; };
  const mods = e => (e.shiftKey ? 4 : 0) + (e.altKey ? 8 : 0) + (e.ctrlKey ? 16 : 0);
  const mouse = (b, [x, y], up) => `\x1b[<${b};${x + 1};${y + 1}${up ? 'm' : 'M'}`;
  cv.onpointerdown = e => {
    e.preventDefault(); keys.focus(); cv.setPointerCapture(e.pointerId);
    const at = cell(e), link = scr.cells[at[1]][at[0]].s.link;
    if (link && (e.metaKey || e.ctrlKey) && /^https?:/.test(link)) return void open_link(link);
    held = e.button; send(mouse(held + mods(e), at));
  };
  const open_link = u => window.open(u, '_blank', 'noopener');
  cv.onpointerup = cv.onpointercancel = e => { if (held === 3) return; send(mouse(held + mods(e), cell(e), true)); held = 3; };
  cv.onpointermove = e => { const at = cell(e), k = at.join() + held; if (k === lastAt) return; lastAt = k; move = mouse(32 + held + mods(e), at); flush(); };
  cv.oncontextmenu = e => e.preventDefault();
  cv.addEventListener('wheel', e => {
    if (e.ctrlKey) return; // zooming
    e.preventDefault();
    rolled += e.deltaMode ? e.deltaY * 17 : e.deltaY;
    const n = Math.trunc(rolled / 17); if (!n) return;
    rolled -= n * 17; send(mouse((n < 0 ? 64 : 65) + mods(e), cell(e)).repeat(Math.min(12, Math.abs(n))));
  }, {passive: false});
  begin(open);
}
