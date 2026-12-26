'use strict';
// The start: signing in, and which screen the hash says.

function route() {
  if (!machines.length) return;
  const h = location.hash, part = s => { try { return decodeURIComponent(s); } catch { return s; } };
  let m;
  // a keyboard and room for it: the terminal app itself, unless the pages
  // were asked for
  if (h === '#/pages' || h === '#/app') { kept.set('pages', h === '#/pages'); return location.replace('#/'); }
  m = h.match(/^#\/s\/([^/]+)\/([^/]+)/);
  const on = m ? machines.find(x => x.name === part(m[1])) : machines.find(x => x.name === pickedMach()) || hub();
  if (termWanted(on)) return termScreen(on, m ? part(m[2]) : '');
  if ((m = h.match(/^#\/s\/([^/]+)\/([^/]+)(?:\/(\w+))?$/))) {
    const name = part(m[1]), id = part(m[2]), at = machines.find(x => x.name === name), tab = tabNames.has(m[3]) ? m[3] : 'c';
    // never another machine's session in its place
    if (!at) return goneScreen(name);
    // another tab of the one that's open: its stream runs on
    if (curTab?.live && curTab.m.name === name && curTab.id === id) return curTab.set(tab);
    sessionScreen(at, id, tab);
    return sideShow(name + '/' + id);
  }
  sideShow();
  scrollTo(0, 0);
  if ((m = h.match(/^#\/new(?:\/([^/]+))?$/))) return newScreen(m[1] && part(m[1]));
  if ((m = h.match(/^#\/accounts(?:\/([^/]+))?$/))) return accountsScreen(m[1] && part(m[1]));
  if (h === '#/devices') return devicesScreen();
  if (h === '#/feed' || h === '#/fleet') return feedScreen();
  // the list is at the side of a wide screen: what's beside it starts one
  wideQ.matches ? newScreen() : homeScreen();
}
addEventListener('hashchange', () => { route(); placed(); });
// up one: from a phone's page of a session to its chat, by way of More
$('#back').onclick = () => {
  const [, , mach, id, tab] = location.hash.split('/');
  go(!curTab?.live || wideTabs() || !tab ? '#/' : `#/s/${mach}/${id}${['agents', 'shells', 'overview'].includes(tab) ? '/more' : ''}`);
};
wideQ.addEventListener('change', () => { if ($('#term')) return; if (curTab?.live) sideShow(curTab.m.name + '/' + curTab.id); else route(); placed(); });

function goneScreen(name) {
  sideOff(); newScope(); bar({title: esc(name), back: true});
  $('#main').innerHTML = `<div class=empty><p>there's no machine called <b>${esc(name)}</b> here now</p><p>It may have been renamed, or taken out of ${esc(hub().name)}'s machines.</p><p><a class=key href="#/">all sessions</a></p></div>`;
}
function offline() {
  sideOff(); newScope(); bar({});
  $('#main').innerHTML = `<div class=empty><p class=text-red>can't reach Rush</p><p>Check this device is on your tailnet, and that the machine is awake.</p><p><button class="key key-on" id=retry>try again</button></p></div>`;
  $('#retry').onclick = start;
}
function signIn() {
  if ($('#signin')) return;
  listenNone(); kept.forget('rows.'); open_.clear(); sideOff(); newScope(); machines = []; me = ''; offers.clear(); bar({});
  $('#main').innerHTML = `<div class="px-3 pt-10 pb-10 max-w-md mx-auto space-y-5">
    <section class=card><h2>pair this device</h2><p class=text-sub>In rush on your computer: <b>Settings › Remote › Pair a device</b>, then scan its code with this phone's camera.</p></section>
    <form id=signin class="card space-y-2"><h2>or sign in with a token</h2>
      <label class=ask-for><span>from <b>rush remote token</b></span><input id=tok class=field type=password autocomplete=current-password required></label>
      <div class="flex justify-end"><button class="key key-on">sign in</button></div></form></div>`;
  $('#signin').onsubmit = async e => {
    e.preventDefault();
    const r = await fetch('/api/login', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({token: $('#tok').value})}).catch(() => null);
    if (r && r.ok) { $('#signin').remove(); start(); } else toast(r ? "That isn't this machine's token." : "Can't reach Rush.", 'bad');
  };
}
async function subscribe() {
  try {
    const k = await askJson(hub(), '/push');
    if (await Notification.requestPermission() !== 'granted') return;
    const reg = await navigator.serviceWorker.ready;
    const sub = await reg.pushManager.subscribe({userVisibleOnly: true,
      applicationServerKey: Uint8Array.from(atob(k.key.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0))});
    await tell(hub(), '/push', sub.toJSON()); toast('notifications on');
  } catch (e) { toast('Notifications: ' + e, 'bad'); }
}
// One already told to notify says which device it is again, so unpairing
// this one ends its notifications. It asks nothing of you.
async function resubscribe() {
  try {
    if (!('PushManager' in window) || Notification.permission !== 'granted') return;
    const s = await (await navigator.serviceWorker.ready).pushManager.getSubscription();
    if (s) await tell(hub(), '/push', s.toJSON());
  } catch {}
}
async function start() {
  set($('#sidehome'), '', bottle() + '<b>rush</b>', true);
  // opened from rush's pairing QR code: trade the one-time code for the sign-in
  const pair = location.hash.match(/^#pair=([\w-]+)$/);
  if (pair) {
    history.replaceState(null, '', location.pathname + '#/');
    const r = await fetch('/api/login', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({code: pair[1]})}).catch(() => null);
    if (r && r.ok) toast('paired with ' + (await r.json()).name);
    else toast('That pairing code has been used or has run out. Show a new one in rush: Settings › Remote.', 'bad');
  }
  try {
    const r = await fetch('/api/machines');
    if (r.status === 401) throw 401;
    if (!r.ok) throw r.status;
    machines = await r.json();
  } catch (e) { return e === 401 ? signIn() : offline(); }
  listenAll();
  route();
  placed();
  resubscribe();
}
start();
