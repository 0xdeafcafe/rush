// Run with playwright-core on NODE_PATH and Chrome installed. Only the
// embedded files and fixtures are served. No host or credentials needed.
const {chromium} = require('playwright-core');
const assert = require('node:assert/strict');
const path = require('node:path');
const web = path.join(__dirname, '../crates/rush-remote/web');
const sessions = [
  {id:'first', name:'Index the library', kind:'codex', model:'gpt-astra', state:'working', cwd:'/src/reader', detail:'Reading files'},
  {id:'child', name:'Check imports', kind:'glm-pi', model:'glm-5.3', state:'blocked', needs:'approval', meta:{spawnedBy:'first'}},
  {id:'other', name:'Review layout', kind:'kimi', model:'kimi-code/k3', state:'idle', cwd:'/src/layout'},
];

async function check(browser) {
  const page = await browser.newPage({serviceWorkers:'block', viewport:{width:1280, height:780}});
  page.setDefaultTimeout(5000);
  const errors = [], posts = [];
  let kimiReads = 0, pages = [];
  page.on('pageerror', e => { errors.push(e); console.error(e); });
  let release;
  const delayed = new Promise(resolve => { release = resolve; });
  await page.route('**/*', async route => {
    const req = route.request(), url = new URL(req.url());
    const p = url.pathname;
    if (url.host !== 'rush.test') return route.abort();
    if (['/', '/app.js', '/app.css', '/icon.svg'].includes(p)) {
      return route.fulfill({path:path.join(web, p === '/' ? 'index.html' : p), headers:{
        'Content-Security-Policy': "default-src 'self'; img-src 'self' data: blob:; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
      }});
    }
    const send = json => route.fulfill({json});
    if (p === '/api/machines') return send([{name:'desk',self:true},{name:'lab'}]);
    if (p === '/api/others') return send([{sessionId:'past',name:'Past session',agent:'kimi'}]);
    if (p === '/api/agents') return send([{kind:'codex',name:'Codex'}, {kind:'kimi',name:'Kimi'}, {kind:'glm-pi',name:'GLM in Pi'}]);
    if (p === '/api/agents/codex/choices') {
      await delayed;
      return send({models:[{id:'gpt-astra'}], efforts:['medium']});
    }
    if (p === '/api/agents/kimi/choices') {
      kimiReads++;
      return send({models:[{id:'kimi-code/k3',note:'K3',context:262144}], efforts:['low','max']});
    }
    if (p === '/api/agents/glm-pi/choices') return send({models:[{id:'glm-5.3'}], efforts:[]});
    if (p === '/api/sessions' && req.method() === 'POST') { posts.push(req.postDataJSON()); return send({id:'first'}); }
    if (p === '/api/sessions') return send(sessions);
    if (p === '/api/sessions/first/events/before') {
      pages.push(url.searchParams.get('cursor'));
      return send({events:[{t:'sent',e:{Text:'Older prompt'}}],more:false});
    }
    if (p === '/api/sessions/first/subagents') return send({subagents:[
      {id:'native', description:'Trace the issue', model:'gpt-test', activity:'Reading code'},
      {id:'host-child', hosted:'child', description:'Check imports', model:'glm-5.3', state:'blocked'}
    ]});
    if (p === '/api/sessions/first/subagents/native/events') return send({events:[
      {t:'message', e:{Role:'assistant',Parts:[{Kind:0,Text:'**Found the cause**'}]}}
    ]});
    if (p === '/m/lab/api/sessions') return send([{...sessions[0], name:'Remote job'}]);
    if (p === '/api/feed') return send({on:false});
    return route.fulfill({status:404});
  });
  await page.addInitScript(data => {
    window.streams = [];
    window.EventSource = class {
      constructor(url) {
        this.url = url;
        streams.push(this);
        if (url.endsWith('/stream')) queueMicrotask(() => this.emit({sessions:data}));
      }
      close() { this.closed = true; }
      emit(value) { this.onmessage({data:JSON.stringify(value)}); }
    };
  }, sessions);
  const shot = async name => {
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    if (process.env.RUSH_KEEP) await page.screenshot({path:path.join(process.env.RUSH_KEEP, name+'.png')});
  };
  await page.goto('https://rush.test/');
  await page.waitForSelector('#list .row-run');
  await shot('sessions');
  const mutations = await page.evaluate(data => {
    const obs = new MutationObserver(() => {});
    obs.observe(document.querySelector('#list'), {subtree:true, attributes:true, childList:true});
    streams.at(-1).emit({sessions:data});
    return obs.takeRecords().length;
  }, sessions);
  assert.equal(mutations, 0);
  await page.click('[data-group=working]');
  assert.equal(await page.locator('#list .row').count(), 1);
  await page.evaluate(data => streams.at(-1).emit({sessions:data}), sessions);
  assert.equal(await page.getAttribute('[data-group=working]', 'aria-expanded'), 'false');
  await page.keyboard.press('/');
  assert.equal(await page.evaluate(() => document.activeElement.type), 'search');
  await page.keyboard.type('GLM imports');
  assert.deepEqual(await page.locator('#list .row b').allTextContents(), ['Check imports']);
  await page.selectOption('.session-filter select', 'idle');
  assert.match(await page.innerText('#list'), /No matching/);
  await page.click('.session-filter button');
  assert.equal(await page.locator('#list .row').count(), 3);
  await page.fill('.session-filter input', 'Past session');
  await page.waitForSelector('#othlist .row');
  assert.equal(await page.isVisible('#list [role=status]'), false);
  await page.click('#new');
  await page.waitForSelector('#ag option[value=kimi]', {state:'attached'});
  await page.selectOption('#ag', 'codex');
  await page.selectOption('#ag', 'kimi');
  await page.waitForSelector('#effort');
  const done = page.waitForResponse('**/agents/codex/choices');
  release();
  await (await done).finished();
  await page.selectOption('#effort', 'max');
  await page.fill('#model', 'kimi-code/k3');
  assert.match(await page.innerText('#modelNote'), /K3/);
  await page.selectOption('#ag', 'glm-pi');
  await page.waitForSelector('#models option[value="glm-5.3"]', {state:'attached'});
  assert.equal(await page.inputValue('#model'), '');
  assert.equal(await page.isVisible('#effort'), false);
  await page.selectOption('#ag', 'kimi');
  await page.waitForSelector('#effort');
  assert.equal(kimiReads, 1);
  await page.fill('#cwd','/src/reader');
  await page.fill('#model','kimi-code/k3');
  await page.selectOption('#effort','max');
  await page.fill('#pr','Summarize the test results.');
  await page.setViewportSize({width:375,height:740});
  await shot('new-mobile');
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.click('#mk');
  await page.waitForSelector('#log', {state:'attached'});
  assert.deepEqual(posts,[{cwd:'/src/reader',agent:'kimi',model:'kimi-code/k3',effort:'max',prompt:'Summarize the test results.'}]);
  const writes = await page.evaluate(async () => {
    const es = streams.at(-1);
    let writes = 0;
    new MutationObserver(records => {
      writes += records.filter(x => x.target.className === 'say').length;
    }).observe(document.querySelector('#log'),{subtree:true, childList:true});
    for (let i=0; i<300; i++) es.emit({t:'delta',e:{Kind:0,Text:'word '}});
    await new Promise(requestAnimationFrame);
    return writes;
  });
  assert.equal(writes, 1);
  assert.equal((await page.innerText('.say')).split(' ').length, 300);
  await page.evaluate(() => {
    const es = streams.at(-1);
    es.emit({t:'delta',e:{Kind:0,Text:'discard'}});
    es.emit({t:'message',e:{Role:'assistant',Parts:[{Kind:0,Text:'**Final**'}]}});
  });
  await page.waitForSelector('.say b');
  assert.equal(await page.innerText('.say'), 'Final');
  await page.evaluate(() => {
    const es = streams.at(-1);
    es.emit({t:'reset',e:{replay:true}});
    es.emit({t:'message',e:{Role:'assistant',Parts:[{Kind:0,Text:'Kept'}]}});
  });
  assert.equal(await page.isVisible('#log'), false);
  await page.evaluate(() => {
    const es = streams.at(-1);
    es.emit({t:'ready'});
    window.kept = document.querySelector('.say');
    es.emit({t:'delta',e:{Kind:0,Text:'Partial'}});
    es.emit({t:'resume'});
    es.emit({t:'delta',e:{Kind:0,Text:'Partial reply'}});
    es.emit({t:'ready'});
  });
  await page.getByText('Partial reply', {exact:true}).waitFor();
  assert(await page.evaluate(() => kept === document.querySelector('.say')));
  assert.deepEqual(await page.locator('#log .say').allTextContents(), ['Kept','Partial reply']);
  await page.evaluate(() => {
    const old = streams.at(-1);
    old.emit({t:'restart'});
    const es = streams.at(-1);
    if (!old.closed || es === old || !es.url.endsWith('?resume=1&tail=1')) throw Error('stale stream');
    es.emit({t:'reset',e:{replay:true}});
    old.emit({t:'delta',e:{Kind:0,Text:'stale'}});
    es.emit({t:'message',e:{Role:'assistant',Parts:[{Kind:0,Text:'Rewritten'}]}});
    es.emit({t:'ready'});
  });
  assert.equal(await page.innerText('#log'), 'Rewritten');
  await page.evaluate(() => {
    const es = streams.at(-1);
    es.emit({t:'reset',e:{replay:true}});
    es.emit({t:'cut',e:{cursor:'replay-first'}});
    for (let n = 420; n < 500; n++)
      es.emit({t:'message',e:{Role:'assistant',Parts:[{Kind:0,Text:'Line '+n}]}});
    es.emit({t:'ready'});
  });
  await page.waitForFunction(() => scrollY > 0 && innerHeight + scrollY >= document.body.scrollHeight - 2);
  assert.deepEqual(pages, []);
  await page.evaluate(() => scrollTo(0,0));
  await page.getByText('Older prompt',{exact:true}).waitFor();
  assert.deepEqual(pages, ['replay-first']);
  assert.equal(await page.locator('#log .say').count(), 80);
  await page.fill('#txt', 'draft');
  await page.click('#tabs [data-t=agents]');
  await page.waitForSelector('[data-sub=native]');
  await page.evaluate(() => {
    const es = streams.at(-1);
    es.emit({t:'task_started', e:{Kind:1,ID:'native',CallID:'spawn',Label:'Trace the issue'}});
    es.emit({t:'task_started', e:{Kind:1,ID:'early',Label:'Before first write'}});
  });
  await page.waitForSelector('[data-sub=early]:disabled');
  assert.equal(await page.locator('#tabpane .row').count(), 3);
  assert.match(await page.innerText('[data-sub=native]'), /running/);
  await shot('agents-mobile');
  await page.evaluate(() => streams.at(-1).emit({t:'task_done',e:{ID:'native',Status:'completed'}}));
  await page.waitForSelector('[data-sub=native] .st-idle');
  await page.click('[data-sub=native]');
  assert.equal(await page.innerText('#sublog b'), 'Found the cause');
  await page.keyboard.press('Escape');
  await page.click('#tabs [data-t=shells]');
  await page.waitForSelector('#tabs [data-t=shells].tab-on');
  assert.doesNotMatch(await page.innerText('#tabpane'), /Before first write/);
  await page.click('#tabs [data-t=c]');
  await page.waitForSelector('#txt');
  assert.equal(await page.inputValue('#txt'), 'draft');
  await page.click('#tabs [data-t=agents]');
  await page.click('[data-sub=host-child]');
  await page.waitForFunction(() => streams.at(-1).url.includes('/sessions/child/events'));
  await page.setViewportSize({width:1280,height:780});
  await page.waitForSelector('#sidelist .row');
  await page.evaluate(() => { location.hash = '#/s/lab/first'; });
  await page.waitForFunction(() => streams.at(-1).url.startsWith('/m/lab/api/sessions/first/events'));
  await page.click('#back');
  await page.waitForSelector('#list .row');
  assert.deepEqual(await page.evaluate(() => streams.filter(s => !s.closed).map(s => s.url)), ['/m/lab/api/sessions/stream']);
  await page.setViewportSize({width:375,height:740});
  await shot('sessions-mobile');
  for (const width of [320, 375, 430]) {
    await page.setViewportSize({width,height:740});
    assert(await page.evaluate(() => document.querySelector('#new').getBoundingClientRect().right <= innerWidth &&
      document.documentElement.scrollWidth <= innerWidth));
  }
  await page.click('#fleet');
  await page.waitForSelector('#fsess .row');
  await page.fill('.session-filter input','lab');
  assert.deepEqual(await page.locator('#fsess .row b').allTextContents(), ['Remote job']);
  assert.deepEqual(errors, []);
  console.log('Passed: filters, provider choices, start, streaming, reconnect, agents, navigation, fleet.');
  console.log('Identical snapshot: %d row mutations. 300 deltas: %d markdown write.', mutations, writes);
}
(async () => {
  const browser = await chromium.launch({channel:'chrome',headless:true});
  try { await check(browser); } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exitCode = 1; });
