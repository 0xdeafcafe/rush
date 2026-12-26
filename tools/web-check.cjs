// The web app's checks, in a real Chrome against fixtures: only the
// embedded files are served, no host or credentials needed. Each check has
// a page of its own, and they run at once.
//   NODE_PATH=<where playwright-core is> node tools/web-check.cjs [name…]
// With RUSH_KEEP set, screenshots are left there.
const {chromium} = require('playwright-core');
const assert = require('node:assert/strict');
const path = require('node:path');
const web = path.join(__dirname, '../crates/rush-remote/web');
const CSP = "default-src 'self'; img-src 'self' data: blob:; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
const started = Date.now(), ago = m => new Date(started - m * 6e4).toISOString();
const row = (id, o = {}) => ({id, sessionId: 's-' + id, name: id, cwd: '/Users/x/src/reader', kind: 'claude', model: 'claude-opus-5-6', state: 'idle', updatedAt: ago(5), alive: true, ...o});
const desk = [
  row('first', {name: 'Index the library', state: 'working', detail: 'Reading files'}),
  row('child', {name: 'Check imports', state: 'blocked', needs: 'approval', parent: 'first'}),
  row('busy', {name: 'Trace callers', state: 'working', parent: 'first'}),
  row('other', {name: 'Review layout', kind: 'kimi', updatedAt: ago(90)}),
  row('old', {name: 'Last week', alive: false, updatedAt: ago(9000)}),
];
const lab = [row('far', {name: 'Nightly build', state: 'blocked', needs: 'a decision'}), row('quiet', {name: 'Server tidy'})];
const PHONE = {viewport: {width: 390, height: 844}, hasTouch: true, isMobile: true}, WIDE = {viewport: {width: 1440, height: 900}};
const call = (ID, Kind, Input = {}, Name = 'Tool') => ({t: 'message', e: {ID: 'm' + ID, Role: 'assistant', Parts: [{Kind: 2, Call: {ID, Kind, Name, Input}}]}});
const out = (CallID, o = {}) => ({t: 'message', e: {ID: 'o' + CallID, Role: 'user', Parts: [{Kind: 3, Output: {CallID, Text: 'ok', ...o}}]}});
const says = (Text, ID = Text) => ({t: 'message', e: {ID, Role: 'assistant', Parts: [{Kind: 0, Text}]}});
const info = (o = {}) => ({t: 'info', e: {id: 'first', name: 'Index the library', kind: 'claude', state: 'working', cwd: '/Users/x/src/reader', model: 'claude-opus-5-6', ...o}});

async function open(browser, opts, at = '', over = {}, app = false) {
  const ctx = await browser.newContext({serviceWorkers: 'block', colorScheme: 'dark', ...opts}), page = await ctx.newPage();
  page.setDefaultTimeout(5000);
  const x = {page, posts: [], errors: []};
  page.on('pageerror', e => x.errors.push(e));
  await page.route('**/*', async route => {
    const req = route.request(), url = new URL(req.url()), p = url.pathname, send = (json, status = 200) => route.fulfill({json, status});
    if (url.host !== 'rush.test') return route.abort();
    if (['/', '/core.js', '/lists.js', '/session.js', '/term.js', '/app.js', '/app.css', '/icon.svg'].includes(p)) return route.fulfill({path: path.join(web, p === '/' ? 'index.html' : p), headers: {'Content-Security-Policy': CSP}});
    if (req.method() === 'POST') x.posts.push({p, ...req.postDataJSON()});
    for (const [k, f] of Object.entries(over)) if (p.endsWith(k)) return f(route, send, req);
    if (p === '/api/machines') return send([{name: 'desk', self: true}, {name: 'lab'}]);
    if (p.endsWith('/op')) return route.fulfill({status: 202});
    if (p.endsWith('/others')) return send([{sessionId: 'past', name: 'Past session', agent: 'kimi'}]);
    if (p.endsWith('/agents')) return send([{kind: 'claude', name: 'Claude', default: true}, {kind: 'kimi', name: 'Kimi'}]);
    if (p.endsWith('/agents/claude/choices')) return send({models: [{id: 'opus', name: 'Opus 5.6'}, {id: 'opus[1m]', name: 'Opus 5.6'}, {id: 'sonnet', name: 'Sonnet 5.6'}], efforts: ['low', 'high'], modes: [{id: 'default', note: 'asks'}, {id: 'bypassPermissions', note: 'never asks'}], defaults: {model: 'opus', effort: 'high'}});
    if (p.endsWith('/choices')) return send({models: [], efforts: [], modes: [], defaults: {}});
    if (p.endsWith('/sessions') && req.method() === 'POST') return send({id: 'first'});
    if (p.endsWith('/events/before')) return send({events: [], more: false});
    if (p.endsWith('/subagents')) return send({subagents: [{id: 'n1', description: 'Trace the issue', activity: 'Found it', modified: ago(4)}, {id: 'h1', hosted: 'busy', description: 'Trace callers'}, {id: 'h2', hosted: 'gone', description: 'Long over', state: 'working'}]});
    if (p.endsWith('/git')) { const a = req.postDataJSON().args; return send({out: Buffer.from(a[0] === 'ls-files' ? 'notes.md\n' : a.includes('--numstat') ? '3\t1\tsrc/page.rs\n' : 'diff --git a/src/page.rs b/src/page.rs\nindex 1..2 100644\n--- a/src/page.rs\n+++ b/src/page.rs\n@@ -1,2 +1,4 @@\n keep\n-old line\n+new line\n+another\n+third\n').toString('base64')}); }
    if (p.endsWith('/feed')) return send({on: false});
    return send({error: 'no fixture'}, 404);
  });
  // the pages, where the terminal app itself would be
  if (!app) await page.addInitScript(() => localStorage.setItem('rush.pages', 'true'));
  await page.addInitScript(([d, l]) => {
    window.streams = [];
    window.EventSource = class {
      constructor(url) {
        this.url = url; this.readyState = 1; streams.push(this);
        if (url.includes('rows=1')) queueMicrotask(() => { if (!window.holdLab || !url.includes('/m/lab')) this.emit({rows: url.includes('/m/lab') ? l : d}); });
      }
      close() { this.closed = true; this.readyState = 2; }
      emit(v, id) { this.onmessage?.({data: JSON.stringify(v), lastEventId: id || ''}); }
    };
    window.rowsOf = lab => streams.findLast(s => !s.closed && s.url.includes('rows=1') && s.url.includes('/m/lab') === lab);
    window.talk = (...es) => { const s = streams.findLast(s => !s.closed && s.url.includes('/events')); es.forEach(e => s.emit(e)); };
    window.frames = () => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
  }, [desk, lab]);
  x.talk = async (...es) => { await page.waitForFunction(() => streams.some(s => !s.closed && s.url.includes('/events'))); await page.evaluate(async es => { talk(...es); await frames(); }, es); };
  x.start = (...es) => x.talk({t: 'reset', e: {replay: true}}, ...es, {t: 'ready'}, info());
  x.shot = async name => { if (process.env.RUSH_KEEP) { await page.evaluate(() => frames()); await page.screenshot({path: path.join(process.env.RUSH_KEEP, 'web-' + name + '.png')}); } };
  x.fits = async () => assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'wider than the screen');
  x.focused = () => page.evaluate(() => document.activeElement.id);
  await page.goto('https://rush.test/' + at);
  return x;
}
const names = (page, sel = '#list .row:not(.row-more) b') => page.locator(sel).allTextContents();
const FIRST = '#/s/desk/first';

const checks = {
  async list(b) {
    const x = await open(b, WIDE), {page} = x;
    await page.waitForFunction(() => document.querySelectorAll('#list .row').length > 5);
    // both machines in one list; a run that waits on you is with what needs you
    assert.deepEqual(await names(page), ['Check imports', 'Nightly build', 'Index the library', 'Trace callers', 'Server tidy', 'Review layout']);
    assert.match(await page.innerText('#sidesub'), /2 need you/);
    assert.match(await page.innerText('#list .row >> nth=0'), /for Index the library/);
    await x.shot('home-wide');
    assert.equal(await page.evaluate(async () => { const o = new MutationObserver(() => {}); o.observe(document.querySelector('#list'), {subtree: true, attributes: true, childList: true}); rowsOf(false).emit({}); await frames(); return o.takeRecords().length; }), 0);
    // a finished run goes, and nothing else changes
    await page.evaluate(async () => { rowsOf(false).emit({changed: [], gone: ['busy']}); await frames(); });
    assert(!(await names(page)).includes('Trace callers'));
    await page.click('[data-group=past]');
    assert((await names(page)).includes('Last week'));
    // narrowed to a machine, the count is what's shown
    await page.click('[data-mach=lab]');
    assert.deepEqual(await names(page), ['Nightly build', 'Server tidy']);
    assert.match(await page.innerText('#sidesub'), /1 needs you/);
    await page.click('[data-mach=""]');
    await page.keyboard.press('/');
    await page.keyboard.type('imports');
    assert.deepEqual(await names(page), ['Check imports']);
    // beside the list, what starts another: in the project last worked in
    assert.equal(await page.inputValue('#cwd'), '~/src/reader');
    await page.keyboard.press('Escape');
    // a machine that goes quiet says so and keeps its rows
    await page.evaluate(async () => { const s = rowsOf(true); window.holdLab = true; s.onerror(); await frames(); });
    assert.match(await page.innerText('#trouble'), /lab/);
    assert((await names(page)).includes('Nightly build'));
    return x;
  },
  // many that are over are by project, a worktree's its repository's; an
  // idle run isn't listed under what's at work
  async projects(b) {
    const x = await open(b, PHONE), {page} = x;
    await page.waitForSelector('#list .row');
    const past = [...Array.from({length: 9}, (_, i) => row('p' + i, {name: 'Page ' + i, alive: false, updatedAt: ago(9000 + i), cwd: '/Users/x/src/reader/.claude/worktrees/ab12cd' + i})), ...Array.from({length: 6}, (_, i) => row('w' + i, {name: 'Wire ' + i, alive: false, updatedAt: ago(9100 + i), cwd: '/Users/x/src/wires'}))];
    await page.evaluate(async l => { rowsOf(false).emit({changed: l}); await frames(); }, [...past, row('done', {name: 'Resting helper', parent: 'first', updatedAt: ago(0)})]);
    assert(!(await names(page)).includes('Resting helper'));
    assert.match(await page.innerText('#list .row:has(b:text-is("Index the library")) .why'), /^reader/);
    await page.tap('[data-group=past]');
    assert.deepEqual(await page.locator('.rule-in').allInnerTexts().then(l => l.map(t => t.replace(/\s+/g, ' '))), ['reader 10', 'wires 6']);
    assert(!(await names(page)).includes('Wire 0'));
    await page.tap('.rule-in:has-text("wires")');
    assert.deepEqual((await names(page)).filter(n => /Wire|Page/.test(n)), ['Wire 0', 'Wire 1', 'Wire 2', 'Wire 3', 'Wire 4', 'Wire 5']);
    await x.fits();
    return x;
  },
  // a plan that ended: its error is said once, another account is a press
  // away, and what failed is sent again on it
  async accounts(b) {
    const ended = "Claude Code can't use your Claude subscription, usually because your plan has ended · Pay or renew at https://claude.ai/settings/billing (if you just paid, try again shortly)";
    let now = 'a', steps = 0;
    const acct = (id, name, o = {}) => ({id, name, email: name + '@example.com', plan: 'max', current: id === now, problem: '', limits: [], ...o});
    const x = await open(b, PHONE, FIRST, {
      '/accounts': (r, send) => send([{kind: 'claude', name: 'Claude Code', accounts: [acct('a', 'home', {problem: 'plan ended'}), acct('b', 'work', {limits: [{name: 'weekly', percent: 29, resets: Date.now() + 2 * 864e5}]})]}, {kind: 'codex', name: 'Codex', accounts: []}]),
      '/accounts/use': (r, send, req) => { now = req.postDataJSON().id; return send({name: 'work', resumed: 0, waiting: 0, problem: ''}); },
      '/accounts/signin': (r, send) => send({id: 'run', url: '', asks: false, code: '', ended: false, name: '', error: ''}),
      '/accounts/signin/run': (r, send, req) => { if (req.method() === 'POST') steps = 1; return send({id: 'run', url: 'https://claude.ai/oauth', asks: true, code: '', ended: !!steps, name: steps ? 'third' : '', error: ''}); },
    }), {page} = x;
    await x.start({t: 'sent', e: {Text: 'look for unfinished work'}}, says(ended), {t: 'turn_end', e: {Err: ended}});
    assert.equal((await page.innerText('#log')).split('usually because').length - 1, 1, 'the error is said once');
    await x.shot('account-error');
    await page.tap('[data-switch]');
    await page.waitForSelector('#accounts .acct');
    assert.equal(await page.locator('#accounts .accts').count(), 1, "only this session's agent");
    await x.shot('account-pick');
    await page.tap('.acct-pick:has-text("work")');
    await page.waitForFunction(() => !document.querySelector('#accounts'));
    await page.waitForTimeout(50);
    assert.deepEqual(x.posts.slice(-2).map(({p, ...q}) => q), [{kind: 'claude', id: 'b'}, {op: 'send', text: 'look for unfinished work'}]);
    await page.evaluate(() => { location.hash = '#/accounts'; });
    await page.waitForSelector('#accts [data-add=claude]');
    assert.equal(await page.locator('#accts .acct-pick[aria-pressed=true] b').innerText(), 'work');
    await x.fits(); await x.shot('accounts');
    await page.evaluate(() => { location.hash = '#/new'; });
    await page.waitForFunction(() => /on work/.test(document.querySelector('#how small')?.textContent));
    await page.tap('#how'); await page.tap('#acct');
    await page.tap('#accounts .acct-pick:has-text("home")');
    await page.waitForFunction(() => /on home/.test(document.querySelector('#how small').textContent));
    await page.evaluate(() => { location.hash = '#/accounts'; });
    await page.tap('[data-add=claude]');
    await page.waitForSelector('#signinto a[href="https://claude.ai/oauth"]');
    await x.shot('account-signin');
    await page.fill('#signinto [name=code]', ' abc#def '); await page.tap('#signinto form .key');
    await page.waitForFunction(() => !document.querySelector('#signinto'));
    assert.equal(x.posts.at(-1).code, 'abc#def');
    return x;
  },
  // what an agent is told is drawn as whoever's it is, once
  async said(b) {
    const x = await open(b, PHONE, FIRST), {page} = x;
    const mine = (Text, ID) => ({t: 'message', e: {ID, Role: 'user', Parts: [{Kind: 0, Text}]}});
    const task = {ID: 'x1', Direction: 'received', Phase: 'message', Text: 'Port the **menus**', Sender: {SessionID: 'lead', Name: 'The lead'}};
    await x.start({t: 'sent', e: {Text: 'go'}}, mine('go', 'u1'), {t: 'sent', e: {Text: 'go'}}, mine('go', 'u2'),
      mine('2 messages, queued while you worked. Each is its own message; take them in order.\n\n[Message 1 of 2]\nfix it\n\n[Message 2 of 2]\nClaude Code (agent 48dd3f28) finished:\n\nAll **done**', 'u3'),
      says('Right. [The notes](/Users/me/a_b/notes.md) and [docs](https://example.com/x)'), mine('Codex (agent child) finished:\n\nImports are fine', 'u4'), says('Good.'),
      mine('Port the **menus**', 'u5'), {t: 'exchange', e: task}, {t: 'sent', e: {Text: task.Text, Exchange: task}}, says('On it.'),
      mine('This session is being continued from a previous conversation that ran out of context.\n' + 'word '.repeat(4000), 'u6'),
      mine(Array.from({length: 40}, (_, i) => 'line ' + i).join('\n'), 'u7'));
    assert.deepEqual(await page.locator('#log .you .t').allInnerTexts().then(l => l.map(t => t.split('\n')[0])), ['go', 'go', 'fix it', 'line 0']);
    assert.deepEqual(await page.locator('#log .exch .what').allInnerTexts(), ['Claude Code result All done', 'Check imports result Imports are fine', 'The lead message Port the menus']);
    assert.deepEqual(await page.locator('#log span.path').evaluateAll(l => l.map(e => [e.textContent, e.title])), [['The notes', '/Users/me/a_b/notes.md']], 'a file link is its words');
    assert.equal(await page.locator('#log .note').count(), 1);
    const long = page.locator('#log .you').last();
    assert((await long.boundingBox()).height < 260, 'a long one is cut');
    await long.locator('button').tap();
    assert((await long.boundingBox()).height > 600);
    await page.tap('#log .exch >> nth=0'); await page.waitForSelector('#log .exch .step-body p'); assert.equal(await page.innerHTML('#log .exch .step-body >> nth=0'), '<p>All <b>done</b></p>');
    await x.shot('said-phone'); await x.fits();
    return x;
  },
  // one you had open is there at once, and asks only for what's new
  async back(b) {
    const x = await open(b, PHONE, FIRST), {page} = x;
    await x.start();
    await page.evaluate(async es => { const s = streams.findLast(s => !s.closed && s.url.includes('/events')); es.forEach((e, i) => s.emit(e, 'at' + i)); await frames(); }, [says('Here before.'), says('And this.')]);
    await page.tap('#back'); await page.waitForSelector('#list .row');
    await page.tap('#list .row:has(b:text-is("Index the library"))'); await page.waitForSelector('#log .say');
    assert.deepEqual(await page.locator('#log .say').allInnerTexts(), ['Here before.', 'And this.']);
    assert.match(await page.evaluate(() => streams.at(-1).url), /after=at1/);
    await x.talk({t: 'resume'}, says('New since.'), {t: 'ready'});
    assert.deepEqual(await page.locator('#log .say').allInnerTexts(), ['Here before.', 'And this.', 'New since.']);
    return x;
  },
  // opened at its changes, before anything is known of it
  async changes(b) {
    const x = await open(b, PHONE, '#/s/desk/unlisted/changes', {'/git': (r, send, req) => req.postDataJSON().cwd ? send({out: ''}) : send({error: "that git command isn't available remotely"}, 400)}), {page} = x;
    await page.waitForSelector('#tabpane .skeleton');
    assert.equal(x.posts.length, 0);
    await x.start();
    await page.waitForFunction(() => /nothing changed/.test(document.querySelector('#tabpane').textContent));
    return x;
  },
  // one button: it stops what's at work, till there's something to send
  async stops(b) {
    const x = await open(b, PHONE, FIRST), {page} = x;
    await x.start(says('Working on it.'));
    const is = () => page.getAttribute('#send', 'aria-label');
    assert.equal(await is(), 'Stop');
    await page.tap('#txt'); await page.keyboard.type('more'); assert.equal(await is(), 'Send');
    assert(await page.isVisible('#steer'));
    await page.evaluate(() => { const b = document.querySelector('#send'); b.click(); b.click(); }); assert.equal(await is(), 'Stop');
    assert.equal(x.posts.filter(p => p.op === 'interrupt').length, 0, 'a second tap meant for send stops nothing');
    await page.waitForTimeout(800); await page.tap('#send');
    await page.waitForFunction(() => true); assert.equal(x.posts.filter(p => p.op === 'interrupt').length, 1);
    await x.talk(info({state: 'idle'})); assert.equal(await is(), 'Send'); assert(await page.isDisabled('#send'));
    return x;
  },
  // serve moved onto a newer rush: the page loads the new app, but never
  // over what you're writing, and only once
  async update(b) {
    const x = await open(b, WIDE, FIRST), {page} = x;
    await x.start(says('hello'));
    let loads = 0;
    page.on('load', () => loads++);
    const news = v => page.evaluate(v => rowsOf(false).emit({app: v}), v);
    await news('dev');
    await page.fill('#txt', 'half a thought');
    await news('newer');
    await page.waitForTimeout(9000);
    assert.equal(loads, 0, 'not while the box has words');
    assert.equal(await page.inputValue('#txt'), 'half a thought');
    await page.fill('#txt', '');
    await page.waitForEvent('load', {timeout: 12000});
    await page.waitForFunction(() => window.streams?.some(s => s.url.includes('rows=1')));
    await news('newer');
    await page.waitForTimeout(7000);
    assert.equal(loads, 1, 'once');
    // back from another tab: at once, the draft kept
    const y = await open(b, WIDE, FIRST), p2 = y.page;
    await y.start(says('hello'));
    await p2.fill('#txt', 'kept words');
    await p2.evaluate(() => { document.dispatchEvent(new Event('visibilitychange')); rowsOf(false).emit({app: 'newer'}); }).catch(() => {});
    await p2.waitForEvent('load', {timeout: 3000}).catch(() => {});
    await p2.waitForFunction(() => sessionStorage.getItem('rush.app') === 'newer' && document.querySelector('#txt')?.value === 'kept words');
    return x;
  },
  async sidebar(b) {
    const x = await open(b, WIDE, FIRST), {page} = x;
    for (let i = 0; i < 3; i++) { await page.evaluate(() => { location.hash = '#/'; }); await page.waitForSelector('#list .row'); await page.evaluate(h => { location.hash = h; }, FIRST); await page.waitForSelector('#sidelist .row-cur'); }
    await page.click('#sidelist [data-group=past]');
    assert((await names(page, '#sidelist .row b')).includes('Last week'), 'one press, one fold');
    await page.click('#sidelist .row:has-text("Nightly build")');
    await page.waitForFunction(() => location.hash === '#/s/lab/far');
    return x;
  },
  async taps(b) {
    const x = await open(b, PHONE), {page} = x;
    // the moment it's drawn
    await page.waitForSelector('#list .row');
    await x.fits(); await x.shot('home-phone');
    const r = page.locator('#list .row', {hasText: 'Review layout'}), at = await r.boundingBox();
    // one that starts to work while you press another moves nothing under it
    await page.evaluate(() => { const l = document.querySelector('#list'); l.querySelector('.row').dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, pointerType: 'touch'})); });
    await page.evaluate(async d => { rowsOf(false).emit({changed: [d]}); await frames(); }, row('new', {name: 'Brand new', state: 'blocked', needs: 'approval'}));
    assert.deepEqual(await r.boundingBox(), at);
    await page.evaluate(() => window.dispatchEvent(new PointerEvent('pointerup', {pointerType: 'touch'})));
    await page.waitForFunction(() => document.querySelector('#list').textContent.includes('Brand new'));
    await r.tap();
    await page.waitForFunction(() => location.hash === '#/s/desk/other');
    return x;
  },
  async typing(b) {
    const x = await open(b, WIDE, FIRST), {page} = x;
    await x.start(says('Ready.'));
    assert.equal(await x.focused(), 'txt', 'ready to type');
    await page.keyboard.type('one'); await page.keyboard.press('Shift+Enter'); await page.keyboard.type('two'); await page.keyboard.press('Meta+Enter'); await page.keyboard.type('three');
    assert.equal(await page.inputValue('#txt'), 'one\ntwo\nthree');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('#txt').value === '');
    assert.deepEqual(x.posts.filter(p => p.op === 'send').map(p => p.text), ['one\ntwo\nthree']);
    // an input method's Enter picks a word, and sends nothing
    await page.keyboard.type('half');
    await page.evaluate(() => document.querySelector('#txt').dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', isComposing: true, bubbles: true, cancelable: true})));
    assert.equal(await page.inputValue('#txt'), 'half');
    // wherever you clicked, typing is for the box
    await page.click('.say'); await page.evaluate(() => document.activeElement.blur());
    await page.keyboard.type(' done');
    assert.equal(await page.inputValue('#txt'), 'half done');
    await page.evaluate(() => { document.activeElement.blur(); const d = new DataTransfer(); d.setData('text/plain', ' and said'); document.body.dispatchEvent(new ClipboardEvent('paste', {clipboardData: d, bubbles: true, cancelable: true})); });
    assert.equal(await page.inputValue('#txt'), 'half done and said');
    // kept while you look elsewhere
    await page.evaluate(() => { location.hash = '#/s/desk/other'; }); await page.waitForFunction(() => document.querySelector('#txt').value === '');
    await page.evaluate(h => { location.hash = h; }, FIRST); await page.waitForFunction(() => document.querySelector('#txt').value === 'half done and said');
    return x;
  },
  async refused(b) {
    let answer = 409;
    const x = await open(b, WIDE, FIRST, {'/op': (r, send) => answer === 0 ? r.abort() : send({error: 'it is over'}, answer)}), {page} = x;
    await x.start();
    await page.keyboard.type('first try'); await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('#txt').value === 'first try');
    assert.equal(await page.locator('.waits').count(), 0);
    // no answer isn't a no: it's said, and never put back to be sent twice
    answer = 0;
    await page.keyboard.press('Enter');
    await page.waitForSelector('.waits [data-o=back]');
    assert.equal(await page.inputValue('#txt'), '');
    await x.talk({t: 'sent', e: {Text: 'first try'}});
    assert.equal(await page.locator('.waits').count(), 0, 'it had arrived');
    return x;
  },
  async phone(b) {
    const x = await open(b, PHONE, FIRST), {page} = x;
    await x.start({t: 'sent', e: {Text: 'Fix the duplicate entries.'}}, ...Array.from({length: 30}, (_, i) => says('Line ' + i)),
      ...['a', 'b', 'c'].flatMap(i => [call(i, 2, {Path: `/src/${i}.rs`}), out(i)]), call('g', 7, {Pattern: 'cursor'}), out('g'),
      call('bad', 1, {Command: 'cargo test'}), out('bad', {IsError: true, Exit: 101, Text: 'x'.repeat(4000) + 'the end'}), call('d', 2, {Path: '/src/d.rs'}), out('d'),
      call('e', 3, {Path: '/src/page.rs', Edits: [{Old: 'same\nold', New: 'same\nnew\nmore'}]}), out('e'),
      ...Array.from({length: 24}, (_, i) => ({t: 'exchange', e: {ID: 'x' + i, Direction: 'received', Phase: 'result', Text: 'Result ' + i, Sender: {SessionID: 's' + i % 4, Name: 'agent ' + i % 4}}})),
      says('The cursor reused page one.'), {t: 'plan', e: {Todos: [{Label: 'Read', Status: 'completed'}, {Label: 'Update reader', Status: 'in_progress'}]}});
    const lines = await page.locator('#log > .steps > summary .what, #log > .step > summary .what').allTextContents();
    assert.deepEqual(lines, ['3 reads, 1 search', 'cargo test', 'd.rs /src', 'page.rs /src', '24 results from 4 agents']);
    assert.equal(await page.innerText('#log > [data-kind=edit] .more'), '+2 −1');
    await page.locator('#log > [data-err] > summary').click();
    assert.match(await page.innerText('#log > [data-err] .out'), /the end$/);
    assert.equal(await page.locator('.tab:visible').count(), 0, 'a phone has its room for the chat');
    assert.notEqual(await x.focused(), 'txt', 'no keyboard till you tap');
    await page.waitForFunction(() => /\+3 −1/.test(document.querySelector('#diffs').textContent));
    assert.match(await page.innerText('#now'), /1\/2 Update reader/);
    await x.fits(); await x.shot('chat-phone');
    for (const t of ['#dock .key:visible', '#actions .key:visible']) for (const k of await page.locator(t).all()) assert((await k.boundingBox()).height >= 43.5, 'big enough to tap');
    // the phone's own return key
    await page.tap('#txt'); await page.keyboard.type('go on'); await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('#txt').value === '');
    assert.equal(x.posts.filter(p => p.op === 'send').at(-1).text, 'go on');
    await page.keyboard.type('a'); await page.tap('#nl'); await page.keyboard.type('b');
    assert.equal(await page.inputValue('#txt'), 'a\nb');
    await page.tap('#diffs'); await page.waitForSelector('#tabpane .dl.add');
    assert.match(await page.innerText('#tabpane'), /page\.rs[\s\S]*\+3 −1[\s\S]*notes\.md/);
    await x.shot('changes-phone'); await x.fits();
    await page.tap('#back'); await page.tap('#info'); await page.waitForSelector('#tabpane .menu-row'); await x.shot('more-phone');
    await page.tap('#tabpane .menu-row >> nth=1'); await page.waitForSelector('[data-over]');
    assert.deepEqual(await names(page, '#tabpane .row b'), ['Trace callers'], 'the finished are folded');
    await page.tap('#back'); await page.waitForSelector('#tabpane .menu-row'); await page.tap('#back'); await page.waitForSelector('#composer:visible');
    return x;
  },
  async asks(b) {
    const x = await open(b, PHONE, FIRST), {page} = x;
    const blocked = info({state: 'blocked', needs: 'approval'});
    await x.talk({t: 'reset', e: {replay: true}}, says('I can push it now.'), {t: 'approval', e: {ID: 'ap', Call: {ID: 'c1', Kind: 1, Name: 'Bash', Input: {Command: 'git push origin main'}}}}, {t: 'ready'}, blocked);
    await page.tap('#info');
    assert(await page.isVisible('.ask'), 'on every page');
    await page.tap('#back'); await x.shot('approval-phone');
    await page.tap('[data-k=al]'); await page.waitForSelector('#cancel');
    assert.equal(await x.focused(), 'cancel');
    await page.tap('#cancel');
    assert.equal(x.posts.filter(p => p.op === 'allow').length, 0);
    await page.tap('[data-k=a]'); await page.waitForSelector('.ask', {state: 'detached'});
    assert.deepEqual(x.posts.filter(p => p.op === 'allow').map(p => [p.id, p.always]), [['ap', false]]);
    await x.talk({t: 'question', e: {ID: 'q', Title: 'Pick', Asks: [{Text: 'Which?', Options: [{Label: 'A', Description: 'the first'}, {Label: 'B'}]}, {Text: 'Any of?', Multi: true, Options: [{Label: 'C'}, {Label: 'D'}, {Label: 'E'}]}]}});
    await page.tap('.ask [data-k=ok]');
    assert.equal(await page.locator('.miss:not(:empty)').count(), 2, 'says what is missing');
    await page.locator('.opt', {hasText: 'B'}).tap(); await page.locator('.opt', {hasText: 'C'}).tap(); await page.locator('.opt', {hasText: 'D'}).tap(); await page.locator('.opt', {hasText: 'C'}).tap();
    await x.shot('question-phone');
    // a reconnect tells of it again, and what you'd picked stays
    await x.talk({t: 'reset', e: {replay: true}}, {t: 'question', e: {ID: 'q', Title: 'Pick', Asks: []}}, {t: 'ready'}, blocked);
    await page.tap('.ask [data-k=ok]'); await page.waitForSelector('.ask', {state: 'detached'});
    assert.deepEqual(x.posts.filter(p => p.op === 'allow').at(-1).input.answers, {'Which?': 'B', 'Any of?': 'D'});
    return x;
  },
  async stream(b) {
    const x = await open(b, WIDE, FIRST), {page} = x;
    const many = Array.from({length: 60}, (_, i) => says(`Reply ${i}\n\n  ## An indented heading\n| not a table\n- item`, 'r' + i));
    await x.start(...many);
    const end = () => page.evaluate(() => document.documentElement.scrollHeight - innerHeight - scrollY);
    assert(await end() < 2, 'opens at its end');
    await x.talk(...Array.from({length: 300}, () => ({t: 'delta', e: {Kind: 0, Text: 'word '}})));
    assert(await end() < 2, 'keeps to its end');
    await page.mouse.move(700, 300); await page.mouse.wheel(0, -60);
    await page.waitForSelector('#jump:not(.hidden)');
    const y = await page.evaluate(() => scrollY);
    await x.talk(...Array.from({length: 300}, () => ({t: 'delta', e: {Kind: 0, Text: 'word '}})));
    assert.equal(await page.evaluate(() => scrollY), y, 'stays where you scrolled');
    // a reconnect partway through a reply doesn't take away what's there
    await x.talk({t: 'resume'}); assert.match(await page.locator('.say').last().innerText(), /word word/);
    await x.talk({t: 'delta', e: {Kind: 0, Text: 'whole again'}}, {t: 'ready'});
    assert.equal(await page.locator('.say').last().innerText(), 'whole again');
    // what it was reading shrank: it may be at the end already
    if (await page.isVisible('#jump')) await page.click('#jump'); await page.evaluate(() => frames()); assert(await end() < 2);
    await x.talk({t: 'message', e: {ID: 'fin', Role: 'assistant', Parts: [{Kind: 0, Text: 'whole again.'}]}}, call('w', 1, {Command: 'cargo test --all'}), {t: 'task_started', e: {ID: 't1', Kind: 1, Label: 'helper'}});
    await page.waitForFunction(() => /Agents 1/.test(document.querySelector('#tabs').textContent));
    await x.shot('chat-wide'); await x.fits();
    return x;
  },
  async history(b) {
    const page1 = Array.from({length: 40}, (_, i) => says('Old ' + i, 'old' + i)).concat([call('p', 2, {Path: '/src/p.rs'})]);
    const x = await open(b, WIDE, FIRST, {'/events/before': (r, send) => send({events: page1, more: false})}), {page} = x;
    await x.talk({t: 'reset', e: {replay: true}}, {t: 'cut', e: {cursor: 'replay-z'}}, out('p'), call('q', 2, {Path: '/src/q.rs'}), out('q'), ...Array.from({length: 40}, (_, i) => says('New ' + i, 'new' + i)), {t: 'ready'});
    await page.evaluate(() => scrollTo(0, 0));
    await page.waitForFunction(() => document.querySelector('#log').textContent.includes('Old 0'));
    // a run across the seam is one, its first half's output not lost
    assert.equal(await page.innerText('#log > .steps .what >> nth=0'), '2 reads');
    assert.equal(await page.locator('#log .run-body .ok').count(), 2);
    assert(await page.evaluate(() => scrollY) > 300, 'what you were reading stayed');
    return x;
  },
  async fresh(b) {
    let hold = null;
    const x = await open(b, PHONE, '#/new', {'/m/lab/api/agents': (r, send) => { hold = () => send([{kind: 'kimi', name: 'Kimi', default: true}]); }}), {page} = x;
    await page.waitForFunction(() => /Opus 5\.6/.test(document.querySelector('#how').textContent));
    await page.fill('#cwd', '/src/reader'); await page.fill('#pr', 'Desk work');
    await page.tap('#how'); await page.tap('#model'); await page.waitForSelector('#mlist [data-i]'); await page.waitForTimeout(350); await x.shot('models-phone');
    await page.fill('#mq', 'opus'); await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('#model').textContent === 'Opus 5.6');
    await page.selectOption('#mode', 'bypassPermissions');
    await x.fits(); await x.shot('new-phone');
    // another machine is sent nothing picked for this one
    await page.selectOption('#mm', 'lab');
    assert.equal(await page.inputValue('#pr'), '', 'a draft a machine');
    await page.fill('#cwd', '/srv/app'); await page.fill('#pr', 'Lab work');
    await page.press('#cwd', 'Enter'); assert.equal(x.posts.length, 0, 'the folder starts nothing');
    await page.press('#pr', 'Enter');
    await page.waitForFunction(() => location.hash === '#/s/lab/first');
    assert.deepEqual(x.posts[0], {p: '/m/lab/api/sessions', cwd: '/srv/app', agent: '', model: '', effort: '', mode: '', prompt: 'Lab work'});
    await page.evaluate(() => { location.hash = '#/new/desk'; }); await page.waitForFunction(() => document.querySelector('#pr')?.value === 'Desk work');
    hold?.();
    return x;
  },
  async light(b) {
    const x = await open(b, {...PHONE, colorScheme: 'light'}, FIRST), {page} = x;
    await x.start({t: 'sent', e: {Text: 'Fix the duplicate entries.'}}, call('a', 2, {Path: '/src/a.rs'}), out('a'), call('g', 7, {Pattern: 'cursor'}), out('g'), call('bad', 1, {Command: 'cargo test'}), out('bad', {IsError: true, Exit: 101}), call('e', 3, {Path: '/src/page.rs', Edits: [{Old: 'a', New: 'b'}]}), out('e'), says('The cursor **reused** page one. See `page.rs`.'));
    await x.shot('chat-light');
    // everything on it is readable: 4.5 to 1, against what it's on
    const low = await page.evaluate(() => {
      const rgb = c => (c.match(/[\d.]+/g) || []).map(Number), lum = c => { const [r, g, b] = c.map(v => { v /= 255; return v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; }); return .2126 * r + .7152 * g + .0722 * b; };
      const on = e => { for (; e; e = e.parentElement) { const c = rgb(getComputedStyle(e).backgroundColor); if (c.length === 3 || c[3] === 1) return c.slice(0, 3); } return [255, 255, 255]; };
      return [...document.querySelectorAll('body *')].filter(e => e.offsetParent && [...e.childNodes].some(n => n.nodeType === 3 && n.data.trim())).map(e => { const a = lum(rgb(getComputedStyle(e).color).slice(0, 3)), b = lum(on(e)); return [e.className || e.tagName, e.textContent.slice(0, 20), +((Math.max(a, b) + .05) / (Math.min(a, b) + .05)).toFixed(2)]; }).filter(x => x[2] < 4.5);
    });
    assert.deepEqual(low, []);
    await page.tap('#info'); await page.tap('[data-det]'); await page.waitForSelector('[data-set=mode]'); await page.waitForTimeout(350); await x.shot('settings-light');
    return x;
  },
  async signin(b) {
    let ok = false;
    const x = await open(b, PHONE, '', {'/api/machines': (r, send) => ok ? send([{name: 'desk', self: true}]) : send({error: 'sign in'}, 401), '/api/login': (r, send, req) => { ok = req.postDataJSON().token === 'right'; return send({}, ok ? 200 : 401); }}), {page} = x;
    await page.fill('#tok', 'wrong'); await page.press('#tok', 'Enter');
    await page.waitForSelector('.toast[data-kind=bad]');
    await page.fill('#tok', 'right'); await page.press('#tok', 'Enter');
    await page.waitForSelector('#list .row');
    assert.equal(await page.isVisible('.machs'), false, 'one machine needs no picking');
    return x;
  },
  // a keyboard and room: the terminal app itself, drawn as it's written,
  // with keys, a paste and the mouse sent back as a terminal sends them
  async terminal(b) {
    const x = await open(b, WIDE, '#/s/desk/first', {'/term': (r, send) => send({id: 'x'}), '/term/x': r => r.fulfill({status: 204})}, true), {page} = x;
    await page.waitForFunction(() => streams.some(s => s.url.endsWith('/term/x')));
    const first = x.posts.find(p => p.p === '/api/term');
    assert.equal(first.open, 'first'); assert(first.cols > 100 && first.rows > 40); assert.match(first.ground, /^#[0-9a-f]{6}$/);
    const put = o => page.evaluate(async o => { streams.findLast(s => s.url.endsWith('/term/x')).emit(o); await frames(); }, o);
    // cut inside a code, as a read of a pty may be
    await put({o: '\x1b[?1049h\x1b[2J\x1b[1;1H\x1b[48;2;255;0;0m  \x1b[0m\x1b[3;1H\x1b[38;2;0;255;0m████\x1b[4;1H\x1b[48;2;0;'});
    await put({o: '0;255m    \x1b]2;Index\x07\x1b[0m\x1b[6;1H日本\x1b[48;2;255;0;0m  '});
    const at = (c, r) => page.evaluate(([c, r, first]) => { const v = document.querySelector('#term canvas'), w = v.width / first.cols, h = v.height / first.rows; return [...v.getContext('2d').getImageData((c + .5) * w, (r + .5) * h, 1, 1).data].slice(0, 3).join(); }, [c, r, first]);
    assert.equal(await at(1, 0), '255,0,0'); assert.equal(await at(3, 2), '0,255,0'); assert.equal(await at(2, 3), '0,0,255');
    assert.equal(await at(5, 5), '255,0,0', 'a wide character takes two cells');
    assert.equal(await page.title(), 'Index');
    const typed = () => x.posts.filter(p => p.p.endsWith('/term/x')).map(p => p.keys || '').join('');
    await page.keyboard.type('hé'); await page.keyboard.press('Enter'); await page.keyboard.press('ArrowUp'); await page.keyboard.press('Shift+Enter'); await page.keyboard.press('Control+k'); await page.keyboard.press('Escape');
    await page.evaluate(() => { const d = new DataTransfer(); d.setData('text/plain', 'a\r\nb\x1b[201~'); document.querySelector('#keys').dispatchEvent(new ClipboardEvent('paste', {clipboardData: d, cancelable: true})); });
    for (let i = 0; i < 40 && !typed().includes('\x1b[201~'); i++) await page.waitForTimeout(50);
    assert(typed().includes('hé\r\x1b[A\x1b[13;2u\x1b[107;5u\x1b[27u\x1b[200~a\nb[201~\x1b[201~'), JSON.stringify(typed()));
    const box = await page.locator('#term canvas').boundingBox();
    await page.mouse.click(box.x + 2, box.y + 2); await page.mouse.wheel(0, 40);
    for (let i = 0; i < 40 && !typed().includes('\x1b[<65'); i++) await page.waitForTimeout(50);
    assert(typed().includes('\x1b[<0;1;1M\x1b[<0;1;1m')); assert.match(typed(), /\x1b\[<65;1;1M/);
    await page.setViewportSize({width: 1000, height: 700});
    for (let i = 0; i < 40 && !x.posts.some(p => p.size && p.size.cols < first.cols && p.size.rows < first.rows); i++) await page.waitForTimeout(50);
    assert(x.posts.some(p => p.size && p.size.cols < first.cols && p.size.rows < first.rows), JSON.stringify([first, x.posts.filter(p => p.size)]));
    // left, a session goes back to all of rush; closed, it's opened again
    await put({end: true});
    for (let i = 0; i < 40 && x.posts.filter(p => p.p === '/api/term').length < 2; i++) await page.waitForTimeout(50);
    await page.waitForFunction(() => streams.filter(s => s.url.endsWith('/term/x')).length > 1);
    assert.equal(x.posts.filter(p => p.p === '/api/term').at(-1).open, ''); assert.equal(await page.evaluate(() => location.hash), '#/');
    await put({end: true}); await page.click('#termnote button'); await page.waitForFunction(() => streams.filter(s => s.url.endsWith('/term/x')).length > 2);
    assert.equal(x.posts.filter(p => p.p === '/api/term').length, 3);
    // and the pages are there for who wants them
    await page.evaluate(() => { location.hash = '#/pages'; }); await page.waitForSelector('#list .row');
    return x;
  },
  // a machine with an older rush has no terminal to give: the pages
  async older(b) {
    const x = await open(b, WIDE, FIRST, {}, true), {page} = x;
    await page.waitForFunction(() => streams.some(s => s.url.includes('/events')));
    assert.equal(await page.evaluate(() => location.hash), FIRST);
    await x.start(says('Read it.')); assert.match(await page.innerText('#log'), /Read it/);
    return x;
  },
  async gone(b) {
    const x = await open(b, PHONE, '#/s/laptop/first'), {page} = x;
    assert.match(await page.innerText('#main'), /no machine called laptop/);
    assert.equal(await page.evaluate(() => streams.some(s => s.url.includes('/events'))), false, "never another machine's");
    return x;
  },
};

(async () => {
  const browser = await chromium.launch({channel: 'chrome'}), want = process.argv.slice(2);
  let bad = 0;
  await Promise.all(Object.entries(checks).filter(([n]) => !want.length || want.includes(n)).map(async ([n, f]) => {
    try { const x = await f(browser); assert.deepEqual(x.errors, []); console.log('ok   ' + n); } catch (e) { bad++; console.log(`FAIL ${n}\n${String(e.stack).split('\n').slice(0, 14).join('\n')}`); }
  }));
  await browser.close();
  process.exit(bad ? 1 : 0);
})();
