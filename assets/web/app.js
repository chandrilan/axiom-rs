// The page of the AXIOM web cockpit. Reads data.json, changes nothing.
// Every text from the data goes into the page as text, never as markup.
'use strict';
{
const { t: tr, loc } = AX;
const FORMAT = 6;
const $ = id => document.getElementById(id);
const make = ns => (tag, attrs, ...kids) => {
  const e = ns ? document.createElementNS('http://www.w3.org/2000/svg', tag) : document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === null || v === undefined || v === false) continue;
    if (k === 'on') for (const [n, f] of Object.entries(v)) e.addEventListener(n, f);
    else if (k === 'css') for (const [n, x] of Object.entries(v)) e.style.setProperty(n, x);
    else e.setAttribute(k, v === true ? '' : v);
  }
  e.append(...kids.flat(9).filter(k => k !== null && k !== undefined && k !== false).map(k => typeof k === 'string' ? tr(k) : k));
  return e;
};
const h = make(false), s = make(true);
const put = (id, ...kids) => {
  const key = document.activeElement?.dataset?.k;
  $(id).replaceChildren(...kids.flat(9).filter(Boolean));
  if (key && !document.activeElement?.dataset?.k) $(id).querySelector(`[data-k="${CSS.escape(key)}"]`)?.focus({ preventScroll: true });
};
const num = n => Math.round(n).toLocaleString(loc);
const fix = (v, d) => v.toLocaleString(loc, { minimumFractionDigits: d, maximumFractionDigits: d });
const unit = (b, base, names) => { let i = 0; while (b >= base && i < names.length - 1) { b /= base; i++ } return (b >= 100 || i === 0 ? Math.round(b) : fix(b, 1)) + ' ' + names[i] };
const size = b => unit(b, 1000, ['B', 'KB', 'MB', 'GB', 'TB']);
const ram = b => unit(b, 1024, ['B', 'KiB', 'MiB', 'GiB', 'TiB']);
const clock = t => new Date(t * 1000).toLocaleTimeString(loc === 'de-DE' ? loc : 'en-GB', { hour: '2-digit', minute: '2-digit' });
const date = t => new Date(t * 1000).toLocaleDateString(loc === 'de-DE' ? loc : 'en-GB', { day: 'numeric', month: 'short' });
const stamp = t => (D.at - t < 64800 && t <= D.at ? '' : date(t) + ', ') + clock(t);
const long = x => x >= 172800 ? tr`${Math.round(x / 86400)} days` : x >= 7200 ? Math.round(x / 3600) + ' h' : x >= 120 ? Math.round(x / 60) + ' min' : Math.round(x) + ' s';
const sum = (a, f) => a.reduce((t, x) => t + f(x), 0);
const middle = a => a.length ? [...a].sort((x, y) => x - y)[a.length >> 1] : 0;
const NAMES = { 'nextcloud-aio': 'Nextcloud', mas: 'MAS', searxng: 'SearXNG', mariadb: 'MariaDB', postgres: 'PostgreSQL', wordpress: 'WordPress', system: 'System disk', data: 'Data disk', backup: 'Backup disk', pi: 'Second copy', net: 'Internet', home: 'At home', self: 'Server itself' };
const nice = id => id.endsWith('/db') ? tr`${nice(id.slice(0, -3))} DB` : (NAMES[id] && tr(NAMES[id])) || id.split('-').map(w => NAMES[w] || w.charAt(0).toUpperCase() + w.slice(1)).join(' ');
const SRC = { server: 'Server itself', home: 'At home', device: 'Named devices', browser: 'Outside: browsers', app: 'Outside: apps', other: 'Outside: other programs', matrix: 'Matrix federation', bot: 'Bots', scanner: 'Attack attempts' };
const WHY = {
  server: 'Containers and AXIOM that call a service by its public name. This traffic never leaves the house.',
  home: 'Every device in the home network, whatever program, also with a public IPv6 address.',
  device: 'Addresses with a name in web.devices of config.toml.',
  browser: 'Not from home, and the program says that it is a browser.',
  app: 'Not from home, a known app such as Nextcloud, Immich, Element or Bitwarden.',
  other: 'Not from home, any other program.',
  matrix: 'Matrix servers of others that exchange messages with yours.',
  bot: 'Search engines and link previews, by their own words.',
  scanner: 'Asked for paths that only somebody looking for weak spots wants, such as /.env.',
};
const PEOPLE = ['device', 'home', 'app', 'browser'];
const VER = { ok: ['Answered', 'var(--traffic)'], login: ['Sent to login', 'var(--needs)'], missing: ['Not found', 'var(--gone)'], refused: ['Refused', 'var(--backup)'], aborted: ['Cancelled by the client', 'var(--gone2)'], failed: ['Failed', 'var(--bad)'] };
const CODE = { ok: '2xx, 3xx', login: '→ Authelia', missing: '404, 410', refused: '401, 403, 429', aborted: '0, 499', failed: '5xx' };
const STATE = { up: ['--good', 'Running'], part: ['--warn', 'Partly running'], down: ['--bad', 'Stopped'], sick: ['--bad', 'Unhealthy'], starting: ['--warn', 'Starting'], unknown: ['--dim', 'Unknown'] };
const ICON = {
  house: ['M4 11 12 4l8 7', 'M6 10v10h12V10M10 20v-6h4v6'],
  net: ['M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z', 'M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18'], proxy: ['M4 7h16M4 12h16M4 17h16M8 4v16'],
  lock: ['M6 11h12v9H6Z', 'M8 11V8a4 4 0 0 1 8 0v3'], cloud: ['M7 18a4 4 0 0 1 0-8 6 6 0 0 1 11-1 4.500 4.500 0 0 1 0 9Z'], photo: ['M3 5h18v14H3Z', 'm4 18 6-5 3 2 4-4 4 4'],
  chat: ['M4 5h16v11H11l-5 4v-4H4Z'], page: ['M3 4h18v16H3Z', 'M3 9h18'], key: ['M8 11a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z', 'm11 12 8-8M16 7l3 3'], search: ['M10 4a6 6 0 1 0 0 12 6 6 0 0 0 0-12Z', 'm15 15 5 5'],
  chart: ['M4 20V4M4 20h16M8 16v-4M12 16V8M16 16v-6'], db: ['M5 6c0-4 14-4 14 0s-14 4-14 0Z', 'M5 6v12c0 4 14 4 14 0V6M5 12c0 4 14 4 14 0'], disk: ['M4 4h16v16H4Z', 'M12 7a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z'], pi: ['M3 6h18v12H3Z', 'M7 6V3M11 6V3M15 6V3M8 12h4'], box: ['m12 3 8 4v10l-8 4-8-4V7Z', 'm4 7 8 4 8-4M12 11v10'],
};
// Where a request begins on the map (V-367).
const ORIGIN = { server: 'self', home: 'home', device: 'home' }, originOf = src => ORIGIN[src] || 'net';
const icon = n => n.kind || (Object.entries({ nextcloud: 'cloud', immich: 'photo', photo: 'photo', matrix: 'chat', element: 'chat', signal: 'chat', vault: 'key', signup: 'key', search: 'search', searx: 'search', beszel: 'chart', grafana: 'chart', word: 'page', web: 'page' }).find(([k]) => n.id.includes(k)) || [0, 'box'])[1];

let long_ = null, view = 'live', hide = false, svc = '';
const tech = AX.tech, both = (simple, exact) => tech ? exact : simple;
const color = n => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
const extra = {};
AX.on = (v, f) => (extra[v] ??= []).push(f);
AX.ui = { h, s, put, $, tr, num, fix, size, ram, clock, date, stamp, long, sum, middle, nice, both, tech, color, data: () => D, spark: (...a) => spark(...a), go: v => go(v), pick: (id, jump) => pick(id, jump), nodes: () => N, view: () => view, tail: () => tail(), follow: () => follow(), legend: () => legend(), history: () => history_(), area: (...a) => area(...a), age: () => age() };
const calmed = () => matchMedia('(prefers-reduced-motion:reduce)').matches;
const kept = k => { try { return localStorage.getItem(k) } catch { return null } };
let D = null, sel = null, layer = 'all', win = 'day', F = {}, at = 95, sim = null, playing = false, night = null;

// ---- the parts of the map
let N = [], L = [];
const ZONES = [['net', 'Origin'], ['proxy', 'Entrance'], ['auth', 'Login'], ['app', 'Services'], ['db', 'Databases'], ['disk', 'Disks'], ['off', 'Off-site']];
const GROW = { system: 'root', data: 'raid', backup: 'backup' };
const lastUse = id => { const g = D.growth[GROW[id]]; return g?.length ? g.at(-1)[1] / 10 : null };
const problems = () => D.problems.filter(p => !p.key.startsWith('versions:'));
const shape = () => {
  const stacks = D.map.stacks, proxy = D.map.proxy, isAuth = x => /authelia|authentik|keycloak/.test(x.id), T = D.traffic;
  const req = id => T ? sum(T.flows.filter(f => f[2] === id), f => f[3]) : 0, stateOf = c => c.every(x => x.state === 'up') ? 'up' : c.every(x => x.state === 'down') ? 'down' : 'part';
  const from = id => T ? sum(T.flows.filter(f => originOf(f[0]) === id), f => f[3]) : 0;
  N = [{ id: 'net', zone: 'net', kind: 'net', state: 'up', sub: T ? tr`${num(from('net'))} requests` : 'outside' }]; L = [['net', proxy, 'traffic']];
  if (from('home')) { N.push({ id: 'home', zone: 'net', kind: 'house', state: 'up', sub: tr`${num(from('home'))} requests` }); L.push(['home', proxy, 'traffic']) }
  if (from('self') || D.outside.now.some(o => o[0] === 'server')) { N.push({ id: 'self', zone: 'net', kind: 'pi', state: 'up', sub: tr`${num(from('self'))} requests` }); if (from('self')) L.push(['self', proxy, 'traffic']) }
  for (const x of stacks) {
    const auth = isAuth(x), own = x.containers.filter(c => c.store && !x.store), main = x.containers.filter(c => !own.includes(c)), gone = x.containers.filter(c => c.state !== 'up').length;
    N.push({ ...x, zone: x.id === proxy ? 'proxy' : auth ? 'auth' : x.store ? 'db' : 'app', load: x.id === proxy ? sum(T?.flows || [], f => f[3]) / 3 : req(x.id), kind: x.id === proxy ? 'proxy' : auth ? 'lock' : x.store ? 'db' : null, state: x.containers.length ? x.state : 'down',
      sub: x.state !== 'up' || !x.containers.length ? (x.containers.length ? tr`${gone} of ${x.containers.length} missing` : 'taken down') : x.id !== proxy && req(x.id) ? tr`${num(req(x.id))} requests` : x.containers.length === 1 ? 'running' : tr`${x.containers.length} containers` });
    const disk = (id, list) => { if (list.some(c => c.data)) L.push([id, 'data', 'needs']); else if (list.length && list.every(c => c.store)) L.push([id, 'system', 'needs']) };
    disk(x.id, main);
    // Databases a project brings itself get a node of their own.
    if (own.length) { const id = x.id + '/db'; N.push({ id, inner: x.id, zone: 'db', kind: 'db', containers: own, state: stateOf(own), sub: [...new Set(own.map(c => (['Postgres', 'MariaDB', 'MySQL', 'Valkey', 'Redis', 'Mongo', 'Memcached'].find(k => c.image.toLowerCase().includes(k.toLowerCase())) || 'DB')))].join(' + ') }); L.push([x.id, id, 'needs']); disk(id, own) }
  }
  for (const d of D.disks) N.push({ id: d.id, zone: 'disk', kind: 'disk', disk: d, state: d.all ? (d.used / d.all > .9 ? 'part' : 'up') : 'unknown', sub: d.all ? tr`${Math.round(d.used / d.all * 100)} % used` : lastUse(d.id) !== null ? tr`${Math.round(lastUse(d.id))} % last night` : 'not mounted' });
  N.push({ id: 'pi', zone: 'off', kind: 'pi', state: !D.copy.at ? 'unknown' : D.at - D.copy.at > 172800 ? 'part' : 'up', sub: D.copy.at ? stamp(D.copy.at) : 'none yet' });
  const auth = N.find(n => n.zone === 'auth')?.id;
  // Where the login stands before a service, the way goes through it: known
  // from Caddy, or else from requests that were sent to it.
  const sent = T && auth && !D.doors ? new Set(T.flows.filter(f => f[1] === 'login').map(f => f[2])) : [];
  const doors = D.doors || Object.fromEntries([...sent].filter(id => id !== auth && id !== proxy).map(id => [id, { login: auth, behind: [], open: true }]));
  for (const n of N) if (doors[n.id]) { n.door = doors[n.id]; L.push([n.door.login, n.id, 'traffic']) }
  L.push(...D.map.links.filter(l => !(l[0] === proxy && doors[l[1]] && !doors[l[1]].open)), ['system', 'backup', 'backup'], ['data', 'backup', 'backup'], ['backup', 'pi', 'backup']);
  for (const id of new Set(D.outside.now.map(o => o[0]))) L.push([id === 'server' ? 'self' : id, 'net', 'out']);
  const has = new Set(N.map(n => n.id)), seen = new Set();
  L = L.filter(l => has.has(l[0]) && has.has(l[1]) && !seen.has(l.slice(0, 2).join()) && seen.add(l.slice(0, 2).join()));
  if (!has.has(sel)) sel = (N.find(n => n.state === 'down' || n.state === 'part') || N.filter(n => n.zone === 'app').sort((a, b) => req(b.id) - req(a.id))[0] || N[0]).id;
  if (T) for (const l of L) if (l[2] === 'traffic') {
    // With two ways the logs do not say who took which; both are drawn thinner.
    l[3] = ['net', 'home', 'self'].includes(l[0]) ? from(l[0]) : req(l[1]) / (doors[l[1]]?.open ? 2 : 1);
  }
};
const symbol = n => s('svg', { viewBox: '0 0 24 24', 'aria-hidden': 'true' }, ICON[icon(n)].map(d => s('path', { d })));
// In space where the device can do it, flat otherwise or on request.
let scene = null, flat = calmed() || kept('axiom-flat') === '1', played = 0, lastPlayed = 0;
const nodeButton = n => h('button', { class: 'node', 'data-n': n.id, 'data-k': 'n:' + n.id }, h('span', { class: 'disc' }, symbol(n)), h('b', {}, nice(n.id)), h('em', {}, n.sub));
const away = n => sim !== null && awayAt(sim).includes(n.inner || n.id);
const look3 = {
  node: n => ({ selected: n.id === sel, off: layer !== 'all' && !L.some(l => l[2] === layer && (l[0] === n.id || l[1] === n.id)), down: n.state === 'down', away: away(n) || (sim === null && AX.away?.has(n.id)), color: `var(${STATE[n.state][0]})` }),
  link: l => ({ kind: l.kind, off: shownLink(l.kind, l.a, l.b) === false, hot: sim !== null ? /backup/.test(during()?.name) && l.b === 'backup' : l.a === sel || l.b === sel, dead: [l.a, l.b].some(i => N.find(n => n.id === i)?.state === 'down') }),
  state: x => `var(${(STATE[x] || STATE.unknown)[0]})`,
};
const shownLink = (k, a, b) => layer === 'all' ? k !== 'out' || a === sel || b === sel : layer === k;
const space = zones => {
  if (flat || !$('map').clientWidth) return false;
  if (!scene) {
    $('map').className = 'space';
    try { scene = AXScene.create($('map'), { label: nodeButton, pick: id => pick(id), calm: calmed(), force: kept('axiom-flat') === '0', busy: () => playing, weak: () => { scene = null; flat = true; drawMap() } }) } catch (e) { console.error(e) }
    if (!scene) { flat = true; return false }
    played = 0;
  }
  scene.set(zones.map(([z, t, l]) => [z, tr(t), l]), L.map(([a, b, kind, n]) => ({ a, b, kind, w: Math.sqrt(n || 0) / 26 })), look3);
  play(); return true;
};
// Every point is a real request, played as far apart as they came.
const routeOf = (src, verdict, stack) => {
  const from = originOf(src), proxy = D.map.proxy, door = D.doors?.[stack] || N.find(n => n.id === stack)?.door;
  if (verdict === 'login' && door) return [from, proxy, door.login];
  return [from, proxy, door && !door.open && door.login, stack !== proxy && stack].filter(id => id && N.some(n => n.id === id));
};
const send = (list, zero) => { for (const [t, src, verdict, stack] of list) { const path = routeOf(src, verdict, stack); if (path.length > 1) (scene || plain).send(path, verdict === 'ok' ? 'foam' : VER[verdict][1], performance.now() + Math.max(0, t - zero + Math.random()) * 1000) } };
AX.request = r => {
  if (document.hidden) return;
  if (view === 'live' && sim === null) { send([r], r[0]); (scene || plain).wake() }
  if (view === 'traffic') drop(r);
};
// The same on the flat map (V-364): a point runs along the lines. Who wants
// no motion sees the line light up instead.
let points = [], turning = false;
const plain = {
  send: (path, col, from) => { if (points.length < 300) points.push({ path, col: col.startsWith('var') ? col : `var(--${col})`, from, leg: -1 }) },
  clear: () => { for (const p of points) p.dot?.remove(); points = [] },
  wake: () => { if (!turning) { turning = true; requestAnimationFrame(turn) } },
};
const LEG = 900;
const straight = (svg, a, b) => {
  const name = a + '>' + b, old = svg.querySelector(`[data-way="${CSS.escape(name)}"]`); if (old) return old;
  const box = svg.getBoundingClientRect(), mid = id => { const r = $('map').querySelector(`[data-n="${CSS.escape(id)}"] .disc`)?.getBoundingClientRect(); return r && `${r.left - box.left + r.width / 2} ${r.top - box.top + r.height / 2}` }, from = mid(a), to = mid(b); if (!from || !to) return null;
  const way = s('path', { class: 'way', 'data-way': name, d: `M${from}L${to}` }); svg.append(way); return way;
};
const turn = t => {
  const svg = !scene && view === 'live' && !document.hidden && $('map').querySelector(':scope>svg');
  points = points.filter(p => {
    const leg = Math.floor((t - p.from) / LEG), end = () => { p.dot?.remove(); return false };
    if (!svg || leg >= p.path.length - 1) return end();
    if (leg < 0) return true;
    if (leg !== p.leg) {
      p.leg = leg; const [a, b] = [p.path[leg], p.path[leg + 1]], line = (x, y) => svg.querySelector(`[data-l="${CSS.escape(x + '|' + y)}"] .wire`), there = line(a, b);
      p.back = !there; p.wire = there || line(b, a); if (sim === null && p.wire?.classList.contains('off')) p.wire = null;
      // Not every way of the night has a line.
      if (!p.wire && sim !== null) p.wire = straight(svg, a, b); p.size = p.wire?.getTotalLength();
      if (p.wire && calm) { const w = p.wire; w.classList.add('lit'); clearTimeout(w.out); w.out = setTimeout(() => w.classList.remove('lit'), LEG) }
    }
    if (calm) return true;
    if (!p.wire?.isConnected) { p.dot?.remove(); p.dot = null; return true }
    if (!p.dot?.isConnected) { p.dot = s('circle', { class: 'point', r: 3.2, css: { fill: p.col } }); svg.append(p.dot) }
    const k = (t - p.from) / LEG - leg, e = k * k * (3 - 2 * k), at = p.wire.getPointAtLength(p.size * (p.back ? 1 - e : e));
    p.dot.setAttribute('cx', at.x); p.dot.setAttribute('cy', at.y); return true;
  });
  turning = points.length > 0; if (turning) requestAnimationFrame(turn);
};
// The databases (V-366): points between a service and its database, more the
// more it has to do. Their number grows slower than the work, or a busy one
// would hide everything else.
const rateAt = d => { if (sim === null) return d.rate; const r = (d.rates || []).findLast(r => r[0] <= sim); return r && sim - r[0] < 900 ? r[1] : null };
const owed = {};
const asking = seconds => {
  if (calm) return;
  for (const d of D.databases) {
    const rate = rateAt(d), node = rate > 0 && N.find(n => n.containers?.some(c => c.name === d.container)); if (!node || away(node)) continue;
    const users = L.filter(l => l[1] === node.id && l[2] === 'needs').map(l => l[0]).filter(id => !away({ id })); if (!users.length) continue;
    owed[d.container] = Math.min(9, (owed[d.container] || Math.random()) + Math.min(3, Math.log10(1 + rate)) * seconds);
    for (; owed[d.container] >= 1; owed[d.container]--) (scene || plain).send([users[Math.floor(Math.random() * users.length)], node.id], 'needs', performance.now() + Math.random() * 1000 * seconds, 'work');
  }
};
setInterval(() => { if (D && view === 'live' && sim === null && !document.hidden) { asking(1); (scene || plain).wake() } }, 1000);
const play = () => {
  if (!D.traffic || played === D.at || sim !== null || AX.streaming) return;
  played = D.at; const zero = D.at - 75, list = D.traffic.played.filter(r => r[0] > Math.max(lastPlayed, zero)); lastPlayed = Math.max(lastPlayed, ...list.map(r => r[0])); send(list, zero); (scene || plain).wake();
};
const tools = () => put('tools', scene && [['out', '−', 'Smaller'], ['in', '+', 'Larger'], ['home', '⟲', 'Whole map']].map(([k, t, l]) => h('button', { 'data-t': k, 'data-k': 't:' + k, title: tr(l), 'aria-label': tr(l) }, t)), h('button', { 'data-t': 'flat', 'data-k': 't:flat' }, flat ? 'In space' : 'Flat'), document.fullscreenEnabled && h('button', { 'data-t': 'full', 'data-k': 't:full' }, document.fullscreenElement ? 'Leave full screen' : 'Full screen'));
const legend = () => put('legend', D.traffic && [tr(sim !== null ? 'Brown points are the work of the night. The others stand for the requests of that time, not for single ones.' : AX.streaming ? 'Every point is a request, a moment ago.' : 'Every point is a request, a good minute ago.'), ...Object.values(VER).map(v => h('span', {}, h('i', { css: { background: v[0] === 'Answered' ? 'var(--foam)' : v[1] } }), v[0])), !calm && D.databases.some(d => d.rate > 0) && h('span', {}, 'Points between a service and its database show how much it is asked, not single queries.')], scene && h('span', {}, 'Drag to turn, two fingers or the right button to move, double click to go near.'));
const drawMap = () => {
  const zones = ZONES.map(([z, title]) => [z, title, N.filter(n => n.zone === z)]).filter(z => z[2].length);
  if (space(zones)) { tools(); legend(); return paint() }
  tools(); legend(); $('map').className = 'flat';
  const split = l => l.length > 7 ? [l.filter((_, i) => i % 2 === 0), l.filter((_, i) => i % 2)] : [l];
  $('map').style.setProperty('--cols', zones.map(z => `minmax(0,${split(z[2]).length}fr)`).join(' '));
  put('map', s('svg', { 'aria-hidden': 'true' }), zones.map(([z, title, list]) => h('div', { class: 'zone z-' + z }, h('h3', {}, title), h('div', { class: 'cols' }, split(list).map(c => h('div', { class: 'col' }, c.map(nodeButton)))))));
  wires(); play();
};
const wires = () => {
  if (scene || !$('map').clientWidth) return;
  const map = $('map'), svg = map.querySelector('svg');
  if (!svg) return;
  const r = map.getBoundingClientRect(), tall = innerWidth <= 860;
  const p = id => { const b = map.querySelector(`[data-n="${CSS.escape(id)}"] .disc`).getBoundingClientRect(); return [b.left - r.left + b.width / 2, b.top - r.top + b.height / 2] };
  svg.replaceChildren(...L.map(([a, b, k, n]) => {
    const [x, y] = p(a), [u, v] = p(b), same = Math.abs(tall ? y - v : x - u) < 30;
    const d = tall ? (same ? `M${x} ${y}Q${(x + u) / 2} ${Math.min(y, v) - 56} ${u} ${v}` : `M${x} ${y}C${x} ${(y + v) / 2} ${u} ${(y + v) / 2} ${u} ${v}`)
      : same ? `M${x} ${y}C${x + 84} ${y} ${u + 84} ${v} ${u} ${v}` : `M${x} ${y}C${(x + u) / 2} ${y} ${(x + u) / 2} ${v} ${u} ${v}`;
    const w = 1.3 + Math.min(7, Math.sqrt(n || 0) / 22);
    return s('g', { 'data-l': a + '|' + b, css: { '--c': `var(--${k})` } }, s('path', { class: 'wire', d, css: { 'stroke-width': w } }), s('path', { class: 'flow', d }));
  }));
  paint();
};
const awayAt = t => (D.away || []).filter(a => a[0] && t >= a[1] && t < a[2]).map(a => a[0]);
const during = () => sim === null || !night ? null : night.parts.find(x => sim >= x.start && sim < x.end) || null;
// The archive that is being written at a time, by its service.
const written = t => (D.backups?.services || []).filter(x => x.stack && x.nights.some(n => n[5] && t >= n[0] - n[5] && t < n[0])).map(x => x.stack);
const STEPS = { recovery: 'Put right what was left', pull: 'Fetch new images', backup: 'Backup', 'aio-backup': 'Backup of Nextcloud', timeshift: 'Snapshot of the system', updates: 'Updates', reboot: 'Restart if needed', offsite: 'The Pi fetches the copy' };
AX.STEPS = STEPS;
const stepName = x => tr(STEPS[x.name] || x.name);
const paint = () => {
  if (!$('map').childElementCount) return;
  const LAY = [['all', 'Everything'], ['traffic', 'Traffic'], ['needs', 'Dependencies'], ['backup', 'Backup and copies'], ['out', 'Outwards']];
  put('layers', LAY.map(([k, t]) => h('button', { 'data-y': k, 'data-k': 'y:' + k, 'aria-pressed': String(layer === k), css: { '--c': `var(--${k})` } }, k !== 'all' && h('i'), t)));
  legend(); $('film').hidden = !night; $('play').textContent = tr(playing ? 'Pause' : 'Play the night');
  if (scene) { scene.night(sim === null ? 0 : 1); scene.restyle(); return headline(during()) }
  for (const n of N) {
    const e = $('map').querySelector(`[data-n="${CSS.escape(n.id)}"]`);
    if (!e) continue;
    const on = layer === 'all' || L.some(l => l[2] === layer && (l[0] === n.id || l[1] === n.id));
    e.className = 'node' + (on ? '' : ' off') + (n.state === 'down' ? ' down' : '') + (away(n) || (sim === null && AX.away?.has(n.id)) ? ' down away' : '');
    e.style.setProperty('--s', `var(${STATE[n.state][0]})`);
    e.setAttribute('aria-pressed', String(n.id === sel));
  }
  if (sim === null) for (const w of $('map').querySelectorAll('.way')) w.remove();
  const step = during(), busy = step && /backup/.test(step.name);
  for (const [a, b, k] of L) {
    const g = $('map').querySelector(`[data-l="${CSS.escape(a + '|' + b)}"]`);
    if (!g) continue;
    const off = !shownLink(k, a, b), dead = [a, b].some(i => ['down'].includes(N.find(n => n.id === i).state));
    const hot = sim !== null ? busy && b === 'backup' : a === sel || b === sel;
    g.children[0].setAttribute('class', 'wire' + (off ? ' off' : '') + (hot ? ' hot' : '') + (dead ? ' dead' : ''));
    g.children[1].setAttribute('class', 'flow' + (off || (k === 'traffic' && D.traffic) || (k === 'backup' && !hot) ? ' off' : '') + (dead ? ' dead' : ''));
  }
  headline(step);
};
const headline = step => {
  const down = N.filter(n => n.containers && !n.inner && n.state !== 'up'), all = N.filter(n => n.containers && !n.inner).length, open = problems().length, stale = !D.backup || D.at - D.backup > 172800;
  if (sim !== null) {
    $('headline').textContent = `${chosen ? date(sim) + ', ' : ''}${clock(sim)}: ${step ? stepName(step) : tr('between two steps')}`;
    const gone = [...new Set(awayAt(sim))], now = written(sim), recorded = (D.away || []).some(a => a[1] < night.until && a[2] > night.start);
    $('subline').textContent = [step && (step.status ? tr`This step failed after ${long(step.end - step.start)}.` : tr`This step took ${long(step.end - step.start)}.`), now.length && tr`Being saved: ${now.map(nice).join(', ')}.`, gone.length ? tr`Stopped: ${gone.map(nice).join(', ')}.` : recorded ? tr('All services are running.') : tr('For this night nobody noted which services were stopped; 0.15.0 began with it.')].filter(Boolean).join(' ');
  } else {
    $('headline').textContent = D.map.problem ? tr('Docker gives no answer') : down.length ? down.length === 1 ? tr`${nice(down[0].id)} needs a look` : tr`${down.map(n => nice(n.id)).slice(0, 3).join(', ')} need a look` : stale ? (D.backup ? tr`The last backup is ${long(D.at - D.backup)} old` : tr('No backup is known yet')) : open ? open === 1 ? tr('Everything runs, one thing is open') : tr`Everything runs, ${open} things are open` : D.restart ? tr('Everything runs. A restart is waiting.') : tr('Everything runs. Nothing needs you.');
    $('subline').textContent = [D.map.problem, D.night && tr`The last night ended at ${clock(D.night.at || 0)}: ${D.night.status === 'ok' ? tr('good') : D.night.status}.`, D.restart && tr('An update becomes active with the next restart.')].filter(Boolean).join(' ');
  }
  const now = Object.fromEntries(D.measured.now);
  put('facts', [[tr`${all - down.length} of ${all}`, 'services up'], D.backup && [long(D.at - D.backup), 'since the last backup'], D.copy.at && [long(D.at - D.copy.at), 'since the second copy'], D.boot && [long(D.at - D.boot), 'since the last start'], now.cpu !== undefined && [Math.round(now.cpu) + ' %', 'processor']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  put('problems', problems().map(p => h('li', {}, h('span', {}, h('b', {}, p.key), h('small', {}, p.text)), p.since && h('small', {}, tr`since ${stamp(p.since)}`))));
};
// Every kind of database counts something else.
AX.WORK = d => /Postgre/.test(d.kind) ? 'Transactions per second' : /Redis|Valkey/.test(d.kind) ? 'Commands per second' : 'Queries per second';
const perSecond = v => fix(v, v < 10 ? 1 : 0);
const panel = () => {
  const n = N.find(x => x.id === sel), T = D.traffic, now = Object.fromEntries(D.measured.now), rows = [];
  if (n.door) rows.push([tr`Behind ${nice(n.door.login)}`, n.door.open ? tr('partly') + (n.door.behind.length ? ': ' + n.door.behind.join(', ') : '') : tr('completely')]);
  if (n.containers && T) {
    const f = T.flows.filter(x => x[2] === n.id), t = T.times[n.id];
    if (f.length) rows.push(['Requests, 24 h', num(sum(f, x => x[3]))], ['Failed', num(sum(f.filter(x => x[1] === 'failed'), x => x[3]))], ['Sent', size(sum(f, x => x[4]))]);
    if (t) rows.push(['Typical answer', t[0] + ' ms'], ['Slowest 5 %', t[1] + ' ms']);
  }
  if (now['cpu:' + n.id] !== undefined) rows.push(['Processor', tr`${fix(now['cpu:' + n.id], 1)} % of a core`]);
  if (now['mem:' + n.id] !== undefined) rows.push(['RAM', ram(now['mem:' + n.id])]);
  for (const d of D.databases.filter(d => n.containers?.some(c => c.name === d.container))) { const all = d.sizes.filter(x => x[1] === ''); if (d.rate !== null && d.rate !== undefined) rows.push([tr(AX.WORK(d)), perSecond(d.rate)]); if (d.connections) rows.push([tr`${d.kind}: connections`, d.connections[1] ? tr`${num(d.connections[0])} of ${num(d.connections[1])}` : num(d.connections[0])]); if (all.length) rows.push([d.kind, size(sum(all, x => x[2]))]) }
  for (const [kind, name] of [['restart', 'Restarts by itself, 7 days'], ['memory', 'Out of memory, 7 days']]) { const many = sum(D.server.falls.filter(f => f[1] === n.id && f[2] === kind), f => f[4]); if (many) rows.push([name, num(many)]) }
  const own = D.space?.services.find(x => x.id === n.id); if (own) rows.push(['Space', size(own.bytes)]);
  if (n.disk?.all) rows.push(['Used', size(n.disk.used)], ['Free', size(n.disk.all - n.disk.used)], ['Size', size(n.disk.all)]);
  if (n.id === 'pi') rows.push(['Last heard of', D.copy.seen ? stamp(D.copy.seen) : 'unknown'], ['Last copy', D.copy.at ? stamp(D.copy.at) : 'none yet'], ['Last session', D.copy.status || 'unknown'], ['AXIOM there', D.copy.version || 'unknown']);
  const outs = D.outside.now.filter(o => o[0] === (n.id === 'self' ? 'server' : n.id)); if (outs.length) rows.push(['Connections to the outside', num(sum(outs, o => o[3]))]);
  if (n.id === 'net' && T) rows.push(['Addresses, 24 h', num(T.addresses)], ['Scanners', num(sum(T.flows.filter(f => f[0] === 'scanner'), f => f[3]))]);
  const con = [...new Set(L.filter(l => l[0] === sel || l[1] === sel).map(l => l[0] === sel ? l[1] : l[0]))];
  put('panel', h('div', {}, h('h2', {}, nice(n.id)), h('span', { class: 'state', css: { '--s': `var(${STATE[n.state][0]})` } }, h('i'), n.disk && n.state === 'part' ? 'Nearly full' : n.disk && n.state === 'up' ? 'Mounted' : STATE[n.state][1])),
    rows.length > 0 && h('dl', {}, rows.map(r => [h('dt', {}, r[0]), h('dd', {}, r[1])])),
    con.length > 0 && h('div', {}, h('p', { class: 'dim' }, 'Connected with'), h('div', { class: 'links' }, con.map(c => h('button', { 'data-n': c, 'data-k': 'p:' + c }, nice(c))))),
    n.containers?.length > 0 && h('ul', { class: 'conts' }, n.containers.map(c => h('li', { css: { '--s': `var(${STATE[c.state][0]})` } }, h('i'), h('span', {}, c.name), h('small', {}, [tech ? c.image : c.version, c.status].filter(Boolean).join(', '))))));
};
const pick = (id, jump) => { sel = id; paint(); panel(); if (jump) go('live'); else if (innerWidth <= 1180) $('panel').scrollIntoView({ block: 'nearest' }) };

// ---- traffic
let G = null, dots = [], seen = false, last = 0;
const cv = $('river'), cx = cv.getContext('2d'), calm = calmed();
const flows = () => { const a = (win === 'day' ? D.traffic.flows : D.traffic.hour).filter(f => !hide || f[0] !== 'server'), big = Object.entries(a.reduce((m, f) => (m[f[2]] = (m[f[2]] || 0) + f[3], m), {})).sort((x, y) => y[1] - x[1]).slice(0, 11).map(x => x[0]); return a.map(f => ({ src: f[0], v: f[1], s: big.includes(f[2]) ? f[2] : '*', n: f[3], b: f[4] })) };
const fits = f => Object.keys(F).every(k => k === 'ip' || !F[k] || f[k] === F[k]);
let PAL = {};
const river = () => {
  if (!cv.clientWidth) return;
  PAL = Object.fromEntries([['foam', color('--foam')], ...Object.entries(VER).map(([k, v]) => [k, color(v[1].slice(4, -1))])]);
  const a = flows(), W = cv.clientWidth, H = cv.clientHeight, key = ['src', 'v', 's'], nodes = {}, ln = {};
  const order = [Object.keys(SRC), Object.keys(VER), [...new Set(a.map(f => f.s))].sort((x, y) => (x === '*') - (y === '*') || x.localeCompare(y))];
  order.forEach((ids, c) => {
    const l = ids.map(id => { const m = a.filter(f => f[key[c]] === id); return { id, c, n: sum(m, f => f.n), on: sum(m.filter(fits), f => f.n) } }).filter(x => x.n);
    const gap = Math.min(24, (H - 20) / l.length * .55), free = H - 20 - l.length * gap, tot = sum(l, x => Math.sqrt(x.n)) || 1;
    let y = 10 + gap / 2;
    for (const x of l) { x.h = Math.max(6, Math.sqrt(x.n) / tot * free); x.y = y; y += x.h + gap; x.x = c === 0 ? 0 : c === 1 ? W / 2 - 6 : W - 12; nodes[c + x.id] = x }
  });
  for (const f of a) for (const [p, q] of [['0' + f.src, '1' + f.v], ['1' + f.v, '2' + f.s]]) { const o = ln[p + '|' + q] ??= { a: p, b: q, v: f.v, n: 0, on: 0 }; o.n += f.n; if (fits(f)) o.on += f.n }
  const list = Object.values(ln), oa = {}, ob = {};
  for (const l of [...list].sort((x, y) => nodes[x.b].y - nodes[y.b].y)) { l.ta = nodes[l.a].h * l.n / nodes[l.a].n; l.ya = nodes[l.a].y + (oa[l.a] || 0); oa[l.a] = (oa[l.a] || 0) + l.ta }
  for (const l of [...list].sort((x, y) => nodes[x.a].y - nodes[y.a].y)) { l.tb = nodes[l.b].h * l.n / nodes[l.b].n; l.yb = nodes[l.b].y + (ob[l.b] || 0); ob[l.b] = (ob[l.b] || 0) + l.tb }
  G = { W, H, nodes, ln, list, pool: a.filter(fits), all: sum(a.filter(fits), f => Math.sqrt(f.n)) };
  const r = devicePixelRatio || 1; cv.width = W * r; cv.height = H * r; cx.setTransform(r, 0, 0, r, 0, 0);
  put('rlab', Object.values(nodes).map(x => h('button', { class: 'c' + x.c, 'data-f': key[x.c] + ':' + x.id, 'data-k': 'f:' + x.c + x.id, title: x.c === 0 && tr(WHY[x.id]), 'aria-pressed': String(F[key[x.c]] === x.id), css: { top: x.y + x.h / 2 + 'px' } }, x.c === 0 ? both(tr(SRC[x.id]), x.id) : x.c === 1 ? both(VER[x.id][0], CODE[x.id]) : x.id === '*' ? 'Other services' : nice(x.id), h('b', {}, num(x.on)))));
  draw();
};
const draw = () => {
  const { W, H, nodes, list } = G; cx.clearRect(0, 0, W, H);
  const band = (l, k) => { const x0 = nodes[l.a].x + 12, x1 = nodes[l.b].x, m = (x0 + x1) / 2, a = l.ya + l.ta * (1 - k) / 2, b = l.yb + l.tb * (1 - k) / 2; cx.beginPath(); cx.moveTo(x0, a); cx.bezierCurveTo(m, a, m, b, x1, b); cx.lineTo(x1, b + l.tb * k); cx.bezierCurveTo(m, b + l.tb * k, m, a + l.ta * k, x0, a + l.ta * k); cx.fill() };
  for (const l of list) { cx.fillStyle = PAL[l.v]; cx.globalAlpha = .1; band(l, 1); if (l.on) { cx.globalAlpha = .3; band(l, l.on / l.n) } }
  for (const x of Object.values(nodes)) { cx.globalAlpha = x.on ? 1 : .3; cx.fillStyle = x.c === 1 ? PAL[x.id] : PAL.foam; cx.fillRect(x.x, x.y, 12, x.h) }
  for (const d of dots) {
    const l = G.ln[d.leg ? `1${d.f.v}|2${d.f.s}` : `0${d.f.src}|1${d.f.v}`]; if (!l) continue;
    const e = d.t * d.t * (3 - 2 * d.t), x0 = nodes[l.a].x + 12, x1 = nodes[l.b].x;
    cx.globalAlpha = 1; cx.fillStyle = d.f.v === 'ok' ? PAL.foam : PAL[d.f.v];
    cx.beginPath(); cx.arc(x0 + (x1 - x0) * d.t, (l.ya + l.ta / 2) * (1 - e) + (l.yb + l.tb / 2) * e + d.o * Math.min(l.ta, l.tb) * .7, 2.4, 0, 7); cx.fill();
  }
  cx.globalAlpha = 1;
};
// With the stream every point is a request, otherwise they are drawn by lot.
const drop = r => { if (!seen || !G || dots.length > 300 || (hide && r[1] === 'server')) return; const f = { src: r[1], v: r[2], s: G.nodes['2' + r[3]] ? r[3] : '*' }; if (fits(f)) dots.push({ f, t: 0, leg: 0, o: Math.random() - .5, v: .35 + Math.random() * .3 }) };
const step = t => {
  if (!seen || !G) return;
  const dt = Math.min(.05, (t - last) / 1000); last = t;
  if (!AX.streaming && dots.length < 90 && Math.random() < .6 && G.pool.length) { let r = Math.random() * G.all; const f = G.pool.find(x => (r -= Math.sqrt(x.n)) <= 0) || G.pool[0]; dots.push({ f, t: 0, leg: 0, o: Math.random() - .5, v: .35 + Math.random() * .3 }) }
  dots = dots.filter(d => { d.t += dt * d.v; if (d.t < 1) return true; if (!d.leg) { d.leg = 1; d.t = 0; return true } return false });
  draw(); requestAnimationFrame(step);
};
const io = new IntersectionObserver(e => { const v = e[0].isIntersecting && !calm; if (v && !seen) { seen = true; last = performance.now(); requestAnimationFrame(step) } else seen = v }); io.observe(cv);
const said = (line, stack) => { const [m, p] = line.split(' '); return m === 'GET' || m === 'HEAD' ? tr`asked ${nice(stack)} for ${p}` : m === 'POST' || m === 'PUT' ? tr`sent to ${nice(stack)}: ${p}` : m === 'DELETE' ? tr`deleted in ${nice(stack)}: ${p}` : `${m} ${nice(stack)}: ${p}` };
const spark = (v, w, t, color) => { const lo = Math.min(...v), hi = Math.max(...v); return s('svg', { viewBox: `0 0 ${w} ${t}`, width: w, height: t, 'aria-hidden': 'true' }, s('path', { d: 'M' + v.map((y, i) => (i / Math.max(1, v.length - 1) * w).toFixed(1) + ' ' + (t - 2 - (y - lo) / ((hi - lo) || 1) * (t - 4)).toFixed(1)).join('L'), fill: 'none', stroke: color || 'var(--line1)', 'stroke-width': 1.8 })) };
// Against the same hours of yesterday and last week.
const change = (now, column) => {
  if (win !== 'day' || F.v || F.ip) return null;
  return ['day', 'week'].map(k => {
    const old = D.traffic.before[k]; if (!old) return null;
    const was = sum(old.filter(o => (!hide || o[0] !== 'server') && (!F.src || o[0] === F.src) && (!F.s || F.s === '*' || o[1] === F.s)), o => o[column]);
    if (!was || F.s === '*') return null;
    const p = Math.round((now / was - 1) * 100), much = p > 999 ? tr`${fix(now / was, 0)} times` : (p > 0 ? '+' : p < 0 ? '−' : '±') + Math.abs(p) + ' %';
    return h('small', {}, k === 'day' ? tr`${much} to yesterday` : tr`${much} to last week`);
  });
};
// The requests of the stream that data.json does not hold yet; the newest one
// in it tells how far its logs were read.
const later = r => { const last = D.traffic.tail[0]?.[0] || 0; return last >= D.at ? r[0] > last : r[0] >= D.at };
// Adds them to its sums (V-363); the next data.json replaces everything.
const count = rows => {
  const T = D?.traffic; if (!T) return;
  const add = (list, key, more) => { const x = list.find(y => key.every((k, i) => y[i] === k)); if (x) more.forEach((m, i) => { x[key.length + i] += m }); else list.push([...key, ...more]) };
  for (const [t, src, , ip, v, stack, line, status, , program, land, bytes = 0] of rows.filter(later)) {
    const bad = +(v === 'failed'), own = +PEOPLE.includes(src), self = +(src === 'server');
    add(T.bins, [t - t % T.bin], [1, bad, own, bad * own, bytes]); add(T.flows, [src, v, stack], [1, bytes]); add(T.hour, [src, v, stack], [1, bytes]); add(T.halves, [stack, Math.floor((t - T.start) / 1800)], [1]); add(T.days, [t - t % 3600], [1]);
    // Only the most frequent programs and addresses are known.
    const p = T.programs.find(x => x[0] === src && x[1] === program); if (p) p[2]++;
    const g = T.guests.find(x => x[0] === ip); if (g) { g[1]++; g[3] = t; g[5] += +(v === 'ok') }
    if (bad) { const e = T.errors.find(x => x[0] === stack && x[1] === line && x[2] === status && +x[6] === self); if (e) { e[3]++; e[5] = t } else T.errors.unshift([stack, line, status, 1, t, t, self]) }
    if (!self) for (const w of Object.values(T.world || {})) { const c = w[land] ??= [0, 0, 0, 0]; c[0]++; c[1] += bad; c[2] += +(src === 'scanner') }
  }
};
AX.count = count;
// Draws the page anew, but never under a pressed button or a selected text.
let held = false, waits = 0;
addEventListener('pointerdown', () => { held = true }, true);
for (const e of ['pointerup', 'pointercancel']) addEventListener(e, () => setTimeout(() => { held = false }), true);
const follow = () => {
  clearTimeout(waits); if (view !== 'traffic' || !D?.traffic || document.hidden) return;
  if (held || !getSelection().isCollapsed) { waits = setTimeout(follow, 500); return }
  traffic(); AX.world?.(D);
};
const tail = () => {
  const T = D?.traffic; if (!T) return;
  const rows = [...(AX.fresh || []).filter(later), ...T.tail].filter(r => (!hide || r[1] !== 'server') && (win === 'day' || r[0] > D.at - 3600) && (!F.src || r[1] === F.src) && (!F.v || r[4] === F.v) && (!F.s || r[5] === F.s || F.s === '*') && (!F.ip || r[3] === F.ip)).slice(0, 10);
  put('tail', rows.length ? rows.map(r => tech ? h('li', { class: 'exact', css: { '--s': VER[r[4]][1] } }, h('time', {}, new Date(r[0] * 1000).toLocaleTimeString('de-DE')), h('i'), h('span', {}, `${r[7]} ${r[6]}`, h('small', {}, [r[5], r[2] || r[3], r[1], r[9]].filter(Boolean).join(' · '))), h('small', {}, r[8] === null ? '–' : r[8] + ' ms')) : h('li', { css: { '--s': VER[r[4]][1] } }, h('time', {}, clock(r[0])), h('i'), h('span', { title: [r[3], r[9], r[6], r[7]].filter(Boolean).join(', ') }, `${r[2] || (['other', 'server', 'app'].includes(r[1]) && r[9] ? r[9] : tr({ server: 'The server', home: 'Someone at home', app: 'An app', browser: 'A browser', matrix: 'A Matrix server', bot: 'A bot', scanner: 'A scanner', other: 'Someone' }[r[1]] || 'A device of yours'))} ${said(r[6], r[5])}${r[4] === 'ok' ? '' : ' (' + (AX.lang === 'de' ? tr(VER[r[4]][0]) : VER[r[4]][0].toLowerCase()) + ')'}`), h('small', {}, r[8] === null ? 'open' : r[8] + ' ms'))) : h('li', {}, 'Nothing matches this choice.'));
};
const traffic = () => {
  const T = D.traffic; if (!T) { $('th').textContent = tr('No access logs are set up'); return }
  const seenBy = T.flows.filter(f => !hide || f[0] !== 'server'), a = flows().filter(fits), all = sum(seenBy, f => f[3]), own = sum(T.flows.filter(f => PEOPLE.includes(f[0])), f => f[3]);
  $('th').textContent = all ? tr`${num(all)} requests in a day, ${Math.round(own / all * 100)} % from people and their apps` : tr('No requests in the last day');
  const t = win === 'day' && !F.src && !F.v && F.s !== '*' ? T.times[F.s] || (!F.s && T.all.all) : null;
  put('tfacts', [[num(sum(a, f => f.n)), 'requests', change(sum(a, f => f.n), 2)], [size(sum(a, f => f.b)), 'sent out', change(sum(a, f => f.b), 4)], [num(sum(a.filter(f => f.v === 'failed'), f => f.n)), 'failed', change(sum(a.filter(f => f.v === 'failed'), f => f.n), 3)], t && [t[0] + ' ms', 'typical answer'], t && [t[1] + ' ms', 'slowest 5 %'], T.unread > 0 && [num(T.unread), 'unreadable lines']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]), f[2])));
  put('wins', [['day', '24 hours'], ['hour', 'Last hour']].map(([k, x]) => h('button', { 'data-w': k, 'data-k': 'w:' + k, 'aria-pressed': String(win === k) }, x)), T.flows.some(f => f[0] === 'server') && h('button', { 'data-w': 'hide', 'data-k': 'w:hide', 'aria-pressed': String(hide) }, 'Without the server itself'), Object.values(F).some(Boolean) && h('button', { 'data-w': 'clear', 'data-k': 'w:clear' }, 'Show all again'));
  river();
  tail();
  put('groups', Object.keys(SRC).filter(k => T.flows.some(f => f[0] === k)).map(k => h('li', {}, h('span', {}, h('b', {}, SRC[k]), h('small', {}, WHY[k])), h('small', { class: 'who' }, T.programs.filter(p => p[0] === k).map(p => `${p[1] || tr('unnamed')} ${num(p[2])}`).join(', ')))));
  const mine = l => (F.s && F.s !== '*' ? l.filter(x => x[0] === F.s) : l);
  const errs = mine(T.errors.filter(e => !hide || !e[6])), slows = mine(T.slowest.filter(e => !hide || !e[2]));
  put('errors', errs.length ? errs.slice(0, 12).map(e => h('li', {}, h('span', {}, h('b', {}, `${nice(e[0])}: ${e[1]}`), h('small', {}, (e[4] === e[5] ? tr`once, ${stamp(e[5])}` : tr`first ${stamp(e[4])}, last ${stamp(e[5])}`) + (e[6] ? ', ' + tr('asked by the server itself') : ''))), h('span', {}, h('b', { class: 'new' }, `${num(e[3])} ×`), h('small', {}, 'HTTP ' + e[2])))) : h('li', {}, 'No failed request in seven days.'));
  put('slowest', slows.length ? slows.slice(0, 12).map(e => h('li', {}, h('span', {}, h('b', {}, `${nice(e[0])}: ${e[1]}`), h('small', {}, tr`${num(e[3])} requests, slowest ${num(e[5])} ms`)), h('b', {}, num(e[4]) + ' ms'))) : h('li', {}, 'Nothing was asked for three times.'));
  const ids = [...new Set(seenBy.map(f => f[2]))].map(id => [id, sum(seenBy.filter(f => f[2] === id), f => f[3])]).sort((x, y) => y[1] - x[1]);
  put('svcs', ids.map(([id, n]) => { const f = seenBy.filter(x => x[2] === id), bad = sum(f.filter(x => x[1] === 'failed'), x => x[3]), v = Array(48).fill(0), q = T.times[id]; for (const x of T.halves) if (x[0] === id && x[1] < 48) v[x[1]] = x[2]; return h('tr', {}, h('td', {}, N.some(m => m.id === id) ? h('button', { 'data-go': id, 'data-k': 'g:' + id }, nice(id)) : id), h('td', {}, spark(v.slice(0, 47), 120, 30)), h('td', {}, num(n)), h('td', {}, q ? q[0] + ' ms' : ''), h('td', {}, q ? q[1] + ' ms' : ''), h('td', {}, `${num(bad)} (${fix(bad / n * 100, 1)} %)`), h('td', {}, size(sum(f, x => x[4])))) }));
  put('guests', T.guests.length ? T.guests.slice(0, 6).map(g => h('li', {}, h('span', {}, h('b', {}, g[0]), h('small', {}, tr`${num(g[1])} requests from ${stamp(g[2])} to ${stamp(g[3])}, ${num(g[5])} answered. Tried ${g[6].map(x => x.split(' ')[1]).join(', ')}.`)), h('button', { 'data-ip': g[0], 'data-k': 'i:' + g[0] }, 'Show'))) : h('li', {}, 'Nobody in the last 24 hours.'));
};

// ---- one day on one axis
let LN = [], EV = [], start = 0;
const lanes = () => {
  const M = D.measured, T = D.traffic; start = M.start;
  const line = (k, f) => { const v = Array(96).fill(null); for (const [n, i, x] of M.series) if (n === k && i < 96) v[i] = f ? f(x) : x; return v };
  const bins = (i, f = (a, b) => a + b) => { const v = Array(96).fill(0); for (const b of T.bins) { const q = Math.floor((b[0] - start) / 900); if (q >= 0 && q < 96) v[q] = f(v[q], b[i]) } return v };
  const slow = Array(96).fill(null); if (T) for (const [t, q] of Object.entries(T.slow)) { const i = Math.floor((t - start) / 900); if (i >= 0 && i < 96 && q[1] !== null) slow[i] = Math.max(slow[i] || 0, q[1]) }
  LN = [T && ['Requests', bins(1), 1, 'var(--traffic)', num], T && ['Failed', bins(2), 1, 'var(--bad)', num], T && ['Slowest 5 % of answers', slow, 0, 'var(--needs)', v => num(v) + ' ms'], ['Processor', line('cpu'), 0, 'var(--line1)', v => fix(v, 0) + ' %'], ['Warmest disk', line('temp.disk'), 0, 'var(--backup)', v => fix(v, 0) + ' °C'], ['Sent out', line('net.out'), 1, 'var(--line2)', v => size(v) + '/s']].filter(l => l && l[1].some(v => v !== null));
  EV = D.nights.filter(x => x[4] > start && x[4] - x[3] >= 60).map(x => [x[3], x[4], x[1]]);
};
const day = () => {
  if (!$('dayc').clientWidth) return;
  const c = $('dayc'), w = c.clientWidth, LH = 74, top = 58, H = top + LN.length * LH + 24, x = i => i / 96 * w; const used = [-9, -9, -9];
  c.style.height = H + 'px';
  const kids = EV.flatMap(([a, b, name]) => { const p = Math.max(0, x((a - start) / 900)), q = Math.max(3, x((b - a) / 900)); const len = name.length * 7 + 14, x0 = Math.min(p, w - len), row = used.findIndex(u => u < x0); if (row >= 0 && w > 600) used[row] = x0 + len; return [s('rect', { x: p, y: top - 6, width: q, height: H - top - 18, fill: 'var(--foam)', opacity: .09 }), w > 600 && row >= 0 && s('text', { x: x0, y: 14 + row * 17, class: 'ev' }, name)] }).filter(Boolean);
  LN.forEach(([name, v, bar, color], k) => {
    const y0 = top + k * LH, b = LH - 14, real = v.filter(z => z !== null), hi = Math.max(...real), lo = bar ? 0 : Math.min(...real) * .9, Y = z => y0 + b - (z - lo) / ((hi - lo) || 1) * (b - 22);
    kids.push(s('path', { d: `M0 ${y0 + b}H${w}`, stroke: 'var(--rule)' }));
    if (bar) v.forEach((z, i) => z && kids.push(s('rect', { x: x(i) + .5, y: Y(z), width: Math.max(1, w / 96 - 1.5), height: y0 + b - Y(z), rx: 1.5, fill: color })));
    else { let d = '', gap = true; v.forEach((z, i) => { if (z === null) gap = true; else { d += (gap ? 'M' : 'L') + x(i + .5).toFixed(1) + ' ' + Y(z).toFixed(1); gap = false } }); kids.push(s('path', { d, fill: 'none', stroke: color, 'stroke-width': 2, 'stroke-linecap': 'round' })) }
    kids.push(s('text', { x: 0, y: y0 + 12, class: 'ln' }, tr(name)));
  });
  for (const i of [0, 24, 48, 72]) kids.push(s('text', { x: x(i), y: H - 4 }, clock(start + i * 900)));
  kids.push(s('path', { d: `M${x(at + .5)} ${top - 6}V${H - 20}`, stroke: 'var(--ink)', 'stroke-width': 1.5 }));
  c.replaceChildren(...kids);
  const t = start + at * 900, ev = EV.filter(e => e[0] < t + 900 && e[1] > t).map(e => e[2]);
  put('dread', h('div', {}, h('b', {}, clock(t)), h('span', {}, ev.join(', ') || tr('no planned work'))), LN.map(l => h('div', {}, h('b', {}, l[1][at] === null ? 'none' : l[4](l[1][at])), h('span', {}, l[0]))));
  $('dayr').value = at;
};

// ---- conclusions
// Days until a disk is full, from AXIOM: the same number that raises its alert.
const fullIn = id => D.disks.find(d => d.id === id)?.full_in ?? null;
const conclusions = () => {
  const T = D.traffic, out = [];
  if (T?.bins.length > 200) {
    const work = D.nights.filter(x => /backup/.test(x[1]) && x[4] > T.start && x[4] - x[3] > 60);
    if (work.length) {
      const a = Math.min(...work.map(x => x[3])), len = Math.max(...work.map(x => x[4])) - a, k = Math.max(1, Math.ceil(len / T.bin)), M = new Map(T.bins.map(b => [b[0], b]));
      const people = t => { let n = 0, bad = 0; for (let i = 0; i < k; i++) { const b = M.get(t + i * T.bin); if (b) { n += b[3]; bad += b[4] } } return [n, bad] }, from = a - a % T.bin, mine = people(from);
      const usualBad = sum(T.bins, b => b[4]) / (sum(T.bins, b => b[3]) || 1); let best = [Infinity, 0]; for (let i = 0; i + k <= 288; i++) { const t = T.start + i * T.bin, o = new Date(t * 1000).getHours(); if (o >= 7 && o < 22) continue; const n = people(t)[0]; if (n < best[0]) best = [n, t] }
      out.push([mine[1] / (mine[0] || 1) > 2 * usualBad && mine[1] > 5 ? tr`During the backup ${num(mine[1])} requests of people failed` : 'The backup disturbed nobody more than usual', tr`${num(mine[0])} requests of people and their apps fell into the ${long(len)} of the backup, ${fix(mine[1] / (mine[0] || 1) * 100, 1)} % of them failed (whole day ${fix(usualBad * 100, 1)} %).` + (best[0] < mine[0] * .7 ? ' ' + tr`The same time from ${clock(best[1])} had ${num(best[0])}.` : ' ' + tr('No time of the night was clearly quieter.')), 'Access logs and nightly run']);
    }
    const scans = sum(T.flows.filter(f => f[0] === 'scanner'), f => f[3]), g = T.guests[0];
    if (g && scans > 20) out.push([tr`${num(scans)} attempts to find a weak spot`, tr`${g[0]} alone sent ${num(g[1])} requests between ${stamp(g[2])} and ${stamp(g[3])}.` + ' ' + (g[5] ? tr`${num(g[5])} of them got a normal answer, worth a look.` : tr('None of them got a normal answer.')), 'Access logs']);
    const by = Object.entries(T.flows.reduce((m, f) => (m[f[2]] = (m[f[2]] || 0) + f[4], m), {})).sort((x, y) => y[1] - x[1])[0], tot = sum(T.flows, f => f[4]), hrs = Array(24).fill(0); for (const b of T.bins) hrs[new Date(b[0] * 1000).getHours()] += b[1];
    out.push([tr`${nice(by[0])} sends ${Math.round(by[1] / (tot || 1) * 100)} % of all data`, tr`${size(by[1])} of ${size(tot)} in 24 hours. The busiest hour began at ${String(hrs.indexOf(Math.max(...hrs))).padStart(2, '0')}:00.`, 'Access logs']);
  }
  const cpu = LN.find(l => l[0] === 'Processor')?.[1], slow = LN.find(l => l[0].startsWith('Slowest'))?.[1];
  if (cpu && slow) {
    const p = cpu.map((c, i) => [c, slow[i]]).filter(x => x[0] !== null && x[1] !== null), n = p.length;
    if (n >= 48) { const mx = sum(p, a => a[0]) / n, my = sum(p, a => a[1]) / n, r = sum(p, a => (a[0] - mx) * (a[1] - my)) / (Math.sqrt(sum(p, a => (a[0] - mx) ** 2) * sum(p, a => (a[1] - my) ** 2)) || 1); out.push([r > .5 ? 'A busy processor slows the answers' : 'Slow answers do not come from the processor', tr`Over the day the two move together with a correlation of ${fix(r, 2)} (1 is always, 0 is never).`, 'Access logs and processor']) }
  }
  const falls = D.server.falls.filter(f => f[3] >= 3).sort((x, y) => y[3] - x[3])[0];
  if (falls) out.push([falls[2] === 'memory' ? tr`${falls[0]} runs out of memory again and again` : tr`${falls[0]} starts again and again`, tr`${num(falls[3])} times in 24 hours. Its log says why: docker logs ${falls[0]}`, 'Docker']);
  const jump = (D.space?.services || []).filter(x => x.day >= 1e9 && x.day > 3 * Math.max(0, x.month || 0) / 30).sort((x, y) => y.day - x.day)[0];
  if (jump) out.push([tr`${nice(jump.id)} suddenly takes ${size(jump.day)} more`, jump.folder ? tr`Since the night before, most of it in ${jump.folder[0]}.` : tr('Since the night before, spread over several folders.'), 'Nightly measurements']);
  const soon = D.disks.filter(d => d.full_in !== null && d.all).sort((x, y) => x.full_in - y.full_in)[0];
  if (soon && soon.full_in < 1095) out.push([tr`${nice(soon.id)} is full in about ${num(soon.full_in)} days`, tr`It is ${Math.round(soon.used / soon.all * 100)} % full. Calculated from its growth since the last cleanup, at most 30 days.`, 'Nightly measurements']);
  else if (D.disks.some(d => d.all)) out.push([tr('No disk is filling up'), tr('None has grown steadily for a week or longer, or it would take more than three years.'), 'Nightly measurements']);
  const mem = D.measured.now.filter(x => x[0].startsWith('mem:')).sort((x, y) => y[1] - x[1]), total = Object.fromEntries(D.measured.now)['mem.all'];
  if (mem.length > 1 && total) out.push([tr`${nice(mem[0][0].slice(4))} uses the most RAM`, tr`${ram(mem[0][1])} of ${ram(total)} in the server, then ${nice(mem[1][0].slice(4))} with ${ram(mem[1][1])}. This is working memory, not space on the disks.`, 'Docker']);
  put('ins', out.length ? out.map(i => h('article', {}, h('h3', {}, i[0]), h('p', {}, i[1]), h('small', {}, i[2]))) : h('p', {}, 'There is not enough data yet. The first conclusions come after a day.'));
};

// ---- nights
let runs = [], chosen = null;
// The film needs the stops and fetches, which are here for 14 days (V-368).
const playable = () => runs.filter(r => r.end > r.start && r.start > D.at - 14 * 86400);
const choose = start => { const last = playable().at(-1); chosen = !last || start === last.start ? null : start; if (sim !== null || playing) { playing = false; sim = null; $('scrub').value = 1000 } nights(); if (view === 'live') drawMap() };
const nights = () => {
  const m = new Map(); for (const [run, name, status, a, b] of D.nights) { if (!m.has(run)) m.set(run, { steps: [] }); m.get(run).steps.push({ name, status, start: a, end: b }) }
  runs = [...m.values()].map(r => ({ ...r, start: Math.min(...r.steps.map(x => x.start)), end: Math.max(...r.steps.map(x => x.end)) })).sort((a, b) => a.start - b.start);
  const can = playable(); if (!can.some(r => r.start === chosen)) chosen = null;
  night = runs.find(r => r.start === chosen) || runs.at(-1) || null; $('replay').hidden = !night;
  put('which', [...can].reverse().map(r => h('option', { value: r.start, selected: r.start === night.start }, document.createTextNode(date(r.start) + (r.steps.some(x => x.status) ? ' ✕' : ''))))); $('which').hidden = can.length < 2;
  if (night) {
    // The Pi comes after the night; its fetch belongs to the film.
    const fetches = (D.fetches || []).filter(f => f[1] > night.start && f[0] < night.end + 21600).map(f => ({ name: 'offsite', status: 0, start: f[0], end: f[1] }));
    night.parts = [...night.steps, ...fetches].filter(x => x.end > x.start); night.until = Math.max(night.end, ...fetches.map(f => f.end)); reel();
  }
  if (!night) { $('nh').textContent = tr('No night yet'); return }
  const took = night.end - night.start, mid = middle(runs.map(r => r.end - r.start));
  $('nh').textContent = tr`The night of ${date(night.start)} took ${long(took)}`;
  $('ncap').textContent = runs.length > 4 ? tr`Usual are ${long(mid)}.` + ' ' + tr(took > mid * 1.5 ? 'This one was clearly longer.' : 'This one was as usual.') : '';
  bars(); durations();
  const names = []; for (const r of runs) for (const x of r.steps) if (!names.includes(x.name)) names.push(x.name);
  const show = runs.slice(-30);
  put('strip', names.map(n => h('div', { class: 'sr' }, h('span', {}, n), h('div', { class: 'cells' }, show.map((r, i) => { const x = r.steps.find(y => y.name === n); return h('button', { class: x ? (x.status ? 'bad' : '') : 'none', 'data-c': i, 'data-k': 'c:' + n + i, 'aria-label': `${date(r.start)}, ${n}: ${tr(x ? (x.status ? 'failed' : 'good') : 'not run')}` }) })))));
};
const durations = () => {
  const names = [...new Set(runs.flatMap(r => r.steps.map(x => x.name)))];
  put('durs', names.map(n => {
    const v = runs.map(r => r.steps.filter(x => x.name === n && !x.status)).filter(l => l.length).map(l => sum(l, x => x.end - x.start)); if (v.length < 2) return null;
    const mid = middle(v), l = v.at(-1), slow = v.length > 9 && middle(v.slice(-5)) > middle(v.slice(0, -5)) * 1.3 && mid > 30;
    return h('div', { class: 'dr' }, h('b', {}, n), spark(v, 220, 34, slow ? 'var(--warn)' : null), h('span', {}, long(l)), h('small', { class: slow ? 'new' : 'dim' }, slow ? tr`gets longer, usual were ${long(middle(v.slice(0, -5)))}` : tr`usual ${long(mid)}`));
  }));
};
const bars = () => { const t = Math.max(1, night.until - night.start); put('nrows', night.parts.map(x => h('div', { class: 'nr' }, h('span', {}, stepName(x)), h('div', { class: 'track' }, h('i', { class: (x.status ? 'bad ' : '') + (sim !== null && sim >= x.start && sim < x.end ? 'live' : ''), css: { left: (x.start - night.start) / t * 100 + '%', width: (x.end - x.start) / t * 100 + '%' } })), h('span', {}, x.status ? 'failed' : long(x.end - x.start))))) };
// The film gives short moments more room and long ones less: a service that
// is back after a minute would otherwise be one picture.
let warp = [[0, 0], [1000, 0]];
const reel = () => {
  const inside = t => t > night.start && t < night.until, marks = [...new Set([night.start, night.until, ...night.parts.flatMap(x => [x.start, x.end]), ...(D.away || []).flatMap(a => [a[1], a[2]])].filter(t => t === night.start || t === night.until || inside(t)))].sort((a, b) => a - b);
  const room = marks.slice(1).map((t, i) => Math.sqrt(t - marks[i]) + 3), all = sum(room, x => x) || 1; let p = 0; warp = marks.map((t, i) => { if (i) p += room[i - 1] / all * 1000; return [p, t] }); warp.at(-1)[0] = 1000;
  const at = t => { const i = Math.max(1, warp.findIndex(w => w[1] >= t)), [a, b] = [warp[i - 1], warp[i] || warp[i - 1]]; return a[0] + (b[0] - a[0]) * (t - a[1]) / Math.max(1, b[1] - a[1]) };
  put('reel', night.parts.map(x => h('i', { class: x.status ? 'bad' : x.name === 'offsite' ? 'pi' : '', title: `${stepName(x)}, ${clock(x.start)}, ${long(x.end - x.start)}`, css: { left: at(x.start) / 10 + '%', width: Math.max(.4, (at(x.end) - at(x.start)) / 10) + '%' } })),
    (D.away || []).filter(a => a[0] && a[2] > night.start && a[1] < night.until).map(a => h('b', { title: tr`${nice(a[0])} stopped for ${long(a[2] - a[1])}`, css: { left: at(Math.max(a[1], night.start)) / 10 + '%', width: Math.max(.4, (at(Math.min(a[2], night.until)) - at(Math.max(a[1], night.start))) / 10) + '%' } })));
};
const timeAt = p => { const i = Math.max(1, warp.findIndex(w => w[0] >= p)), [a, b] = [warp[i - 1], warp[i]]; return Math.round(a[1] + (b[1] - a[1]) * (p - a[0]) / Math.max(1e-6, b[0] - a[0])) };
const seek = p => { sim = p >= 1000 || !night ? null : timeAt(p); $('scrub').value = p; $('stime').textContent = sim === null ? tr('Now') : clock(sim); if (night && view === 'night') bars(); paint() };
// The night as a film: the light goes down, what a step moves travels, and
// the requests of that time pass as often as they did, as far as known.
const FLOWS = { backup: [['data', 'backup'], ['system', 'backup']], 'aio-backup': [['nextcloud-aio', 'data', 'backup']], timeshift: [['system', 'backup']], pull: [['net', 'system']], 'image-pull': [['net', 'system']], updates: [['net', 'system']], offsite: [['backup', 'pi']] };
const flowsOf = st => { const now = st.name === 'backup' ? written(sim) : []; return (now.length ? now.map(id => [id, D.disks.some(d => d.id === 'data' && d.all) ? 'data' : 'system', 'backup']) : FLOWS[st.name] || []).map(p => p.filter(id => N.some(n => n.id === id))).filter(p => p.length > 1) };
const film = async () => {
  if (playing) { playing = false; return paint() }
  if (!night) return; go('live', true); playing = true; scene?.clear(); plain.clear(); let p = sim === null ? 0 : +$('scrub').value, old = performance.now(), due = 0, share = 0, drawn = -1;
  const T = D.traffic, pool = T?.flows || [], all = sum(pool, f => f[3]), length = Math.max(1, night.until - night.start), bins = new Map((T?.bins || []).map(b => [b[0], b[1]])), hours = new Map((T?.days || []).map(b => [b[0], b[1] / 12]));
  while (playing && p < 1000) {
    const now = await new Promise(f => setTimeout(() => f(performance.now()), 50)), dt = Math.min(200, now - old); old = now; if (!playing) break; p += dt / 1000 * (1000 / 50);
    if (Math.floor(p) !== drawn) { drawn = Math.floor(p); seek(Math.min(1000, p)) }
    const map = scene || plain; if (sim === null) continue;
    const st = during(); due += dt;
    if (st && due > 160) { due = 0; for (const path of flowsOf(st)) map.send(path, st.status ? 'bad' : 'backup', now, 'work') }
    share += (bins.get(sim - sim % 300) ?? hours.get(sim - sim % 3600) ?? 0) / 300 * (length / 40) * dt / 1000 * .1;
    for (; share > 1 && all; share--) { let r = Math.random() * all; const f = pool.find(x => (r -= x[3]) <= 0) || pool[0], path = routeOf(f[0], f[1], f[2]); if (path.length > 1 && !path.some(id => awayAt(sim).includes(id))) map.send(path, f[1] === 'ok' ? 'foam' : VER[f[1]][1], now) }
    asking(dt / 1000); map.wake();
  }
  const done = playing; playing = false; if (done) { seek(1000); played = 0 } paint();
};

// ---- storage, machine, values
const storage = () => {
  const list = D.disks.filter(d => d.all);
  const full = [...list].sort((a, b) => b.used / b.all - a.used / a.all)[0];
  $('sh').textContent = full ? tr`${nice(full.id)} is the fullest, ${Math.round(full.used / full.all * 100)} %` : tr('No disk can be read');
  put('disks', list.map(d => h('div', {}, h('h3', {}, nice(d.id)), h('p', { class: 'dim' }, tr`${size(d.used)} of ${size(d.all)}` + ', ' + (d.full_in === null ? tr('no steady growth, so no forecast') : tr`full in about ${num(d.full_in)} days`)), s('svg', { class: 'chart', 'data-d': d.id, role: 'img', 'aria-label': tr`Use of ${nice(d.id)}` }))));
  for (const c of document.querySelectorAll('.chart')) {
    const id = c.dataset.d, p = (D.growth[GROW[id]] || []).map(x => [x[0], x[1] / 10]), w = c.clientWidth || 320, H = 220;
    if (p.length < 2) { c.replaceChildren(s('text', { x: 0, y: 20 }, 'The first line needs two nights.')); continue }
    const t0 = p[0][0], span = Math.max(p.at(-1)[0] - t0, 30 * 86400), t1 = p.at(-1)[0] + span * .4, lo = Math.max(0, Math.floor(Math.min(...p.map(x => x[1])) / 10) * 10 - 10), X = t => 38 + (t - t0) / (t1 - t0) * (w - 44), Y = v => H - 28 - (v - lo) / (100 - lo) * (H - 44), e = p.at(-1), left = fullIn(id), v1 = left === null ? null : Math.min(100, e[1] + (100 - e[1]) * span * .4 / 86400 / Math.max(1, left));
    c.replaceChildren(...[lo, (lo + 100) / 2, 100].flatMap(v => [s('path', { d: `M38 ${Y(v)}H${w}`, stroke: v === 100 ? 'var(--bad)' : 'var(--rule)' }), s('text', { x: 0, y: Y(v) + 4 }, Math.round(v) + '')]), s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: 'var(--line1)', 'stroke-width': 2.5 }), ...(v1 === null ? [] : [s('path', { d: `M${X(e[0])} ${Y(e[1])}L${X(t1)} ${Y(v1)}`, stroke: 'var(--line1)', 'stroke-width': 2, 'stroke-dasharray': '3 6', 'stroke-linecap': 'round' })]), s('circle', { cx: X(e[0]), cy: Y(e[1]), r: 5, fill: 'var(--foam)' }), s('text', { x: 38, y: H - 6 }, date(t0)), s('text', { x: X(e[0]), y: H - 6, 'text-anchor': 'middle' }, 'today'));
  }
};
const PARTS = ['--traffic', '--needs', '--backup', '--line1', '--line2', '--good'];
const memory = () => {
  const now = Object.fromEntries(D.measured.now), all = now['mem.all']; $('ramw').hidden = !all || view !== 'machine'; if (!all) return;
  const list = D.measured.now.filter(x => x[0].startsWith('mem:')).map(x => [nice(x[0].slice(4)), x[1]]).sort((a, b) => b[1] - a[1]), top = list.slice(0, 6), rest = sum(list.slice(6), x => x[1]), used = now['mem.used'];
  const parts = [...top.map((x, i) => [x[0], x[1], PARTS[i]]), rest && ['Other containers', rest, '--gone'], ['System and AXIOM', Math.max(0, used - sum(list, x => x[1])), '--gone2'], now['mem.cache'] && ['Files kept in RAM, free at once', Math.min(now['mem.cache'], all - used), '--lift']].filter(Boolean);
  parts.push(['Empty', Math.max(0, all - sum(parts, p => p[1])), '--deep']);
  $('rh').textContent = tr`${ram(used)} of ${ram(all)} RAM are really used`;
  put('rbar', parts.map(p => h('i', { title: `${tr(p[0])}: ${ram(p[1])}`, css: { width: p[1] / all * 100 + '%', background: `var(${p[2]})` } })));
  put('rlist', parts.map(p => h('li', {}, h('span', {}, h('i', { class: 'key', css: { background: `var(${p[2]})` } }), p[0]), h('b', {}, ram(p[1])))), now['swap.used'] > 0 && h('li', {}, h('span', {}, 'Moved to the disk (swap)'), h('b', {}, ram(now['swap.used']))));
};
// ---- since the beginning
const area = (id, p, col, show, bar) => {
  const c = $(id), w = c.clientWidth, H = c.clientHeight; if (!w) return;
  if (p.length < 2) { c.replaceChildren(s('text', { x: 0, y: 20 }, 'The first line needs two days.')); return }
  const t0 = p[0][0], t1 = p.at(-1)[0], hi = Math.max(...p.map(x => x[3] ?? x[1])) || 1, X = t => 4 + (t - t0) / (t1 - t0) * (w - 8), Y = v => H - 22 - v / hi * (H - 44), wide = Math.max(1, (w - 8) / p.length - 1.5);
  c.replaceChildren(...[p[0][3] !== undefined && s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[3]).toFixed(1)).join('L') + 'L' + [...p].reverse().map(x => X(x[0]).toFixed(1) + ' ' + Y(x[2]).toFixed(1)).join('L') + 'Z', fill: col, opacity: .18 }),
    ...(bar ? p.map(x => s('rect', { x: Math.min(w - wide, Math.max(0, X(x[0]) - wide / 2)), y: Y(x[1]), width: wide, height: H - 22 - Y(x[1]), rx: Math.min(2, wide / 3), fill: col }, s('title', {}, `${date(x[0])}: ${show(x[1])}`))) : [s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: col, 'stroke-width': 2 })]),
    s('text', { x: 0, y: 14 }, tr`highest ${show(hi)}`), s('text', { x: 0, y: H - 4 }, date(t0)), s('text', { x: w, y: H - 4, 'text-anchor': 'end' }, date(t1))].filter(Boolean));
};
const LINES = { cpu: ['Processor', '--line1', v => fix(v, 0) + ' %'], 'mem.used': ['RAM used', '--needs', ram], 'temp.cpu': ['Processor temperature', '--bad', v => fix(v, 0) + ' °C'], 'temp.disk': ['Warmest disk', '--backup', v => fix(v, 0) + ' °C'], 'net.in': ['Received', '--line2', v => size(v) + '/s'], 'net.out': ['Sent out', '--traffic', v => size(v) + '/s'], 'power.cpu': ['Power of the processor', '--backup', v => fix(v, 1) + ' W'] };
const months = () => {
  if (!long_) return;
  if (view === 'traffic') {
    const mine = long_.days.filter(d => (!hide || !d[2]) && (!svc || d[1] === svc)), by = new Map(); for (const d of mine) by.set(d[0], (by.get(d[0]) || 0) + d[3]);
    put('lts', ['', ...new Set(long_.days.map(d => d[1]))].map(x => h('button', { 'data-svc': x, 'data-k': 'l:' + x, 'aria-pressed': String(svc === x) }, x ? nice(x) : 'All')));
    $('ltcap').textContent = tr`${num(sum(mine, d => d[3]))} requests so far. Nothing is deleted, old days are packed; all data together take ${size(long_.bytes)}.`;
    area('ltc', [...by].sort((a, b) => a[0] - b[0]), 'var(--traffic)', num, true);
  }
  if (view === 'machine') {
    const list = Object.entries(LINES).filter(([k]) => long_.lines[k]?.length);
    put('lms', list.map(([k, l]) => h('div', {}, h('h3', {}, both(l[0], k)), s('svg', { id: 'lm-' + k, class: 'lchart', role: 'img', 'aria-label': tr(l[0]) }))));
    for (const [k, l] of list) area('lm-' + k, long_.lines[k], `var(${l[1]})`, l[2]);
  }
};
const history_ = async () => { if (long_ && Date.now() / 1000 - long_.at < 1000) { months(); return long_ } try { const r = await fetch('long.json', { cache: 'no-store', redirect: 'error' }); if (r.ok) { long_ = await r.json(); months() } } catch { /* the next visit asks again */ } return long_ };
const machine = () => {
  put('versions', D.versions.length ? [...D.versions].sort((a, b) => b.new - a.new).map(v => h('li', {}, h('span', {}, h('b', {}, v.name)), h('span', { class: v.new ? 'new' : 'dim' }, v.running || 'unknown', v.new && ' → ' + v.latest, v.new && v.notes && [' ', h('a', { href: v.notes, rel: 'noopener noreferrer', target: '_blank' }, 'notes')]))) : h('li', {}, 'No software is watched.'));
  put('journal', D.journal.slice(0, 25).map(j => h('li', {}, h('time', {}, stamp(j[0])), h('span', {}, j[2].replace(/ \(run [^)]*\)$/, '')))));
};
const KEYS = { 'mem.cache': ['Files kept in RAM', ram], 'mem.free': ['Empty RAM', ram], 'mem.all': ['RAM in the server', ram], cpu: ['Processor', v => fix(v, 0) + ' %'], iowait: ['Waiting for disks', v => fix(v, 1) + ' %'], load: ['Load', v => fix(v, 2)], 'mem.used': ['Memory used', ram], 'swap.used': ['Swap used', ram], 'net.in': ['Received', v => size(v) + '/s'], 'net.out': ['Sent', v => size(v) + '/s'], ...Object.fromEntries(['system', 'data', 'backup'].flatMap(d => [['r', 'read'], ['w', 'written']].map(([k, n]) => [`io.${k}.${d}`, [nice(d) + ': ' + tr(n), v => size(v) + '/s']]))), 'power.cpu': ['Power of the processor', v => fix(v, 1) + ' W'], 'power.ram': ['Power of the RAM', v => fix(v, 1) + ' W'], 'power.board': ['Power of the whole board', v => fix(v, 1) + ' W'], 'disk.busy': ['Busiest disk', v => fix(v, 0) + ' %'], 'temp.cpu': ['Processor temperature', v => fix(v, 0) + ' °C'], 'temp.disk': ['Warmest disk', v => fix(v, 0) + ' °C'] };
const values = () => {
  const M = D.measured, usual = Object.fromEntries(M.usual.map(u => [u[0], u])), line = {}; for (const [k, i, v] of M.series) (line[k] ??= [])[i] = v;
  const list = M.now.map(([k, v]) => { const [kind, id] = k.split(':'), def = id ? [`${nice(id)}: ${tr(kind === 'cpu' ? 'processor' : 'memory')}`, kind === 'cpu' ? x => fix(x, 1) + ' %' : ram] : KEYS[k]; if (!def) return null; const u = usual[k], ok = u && u[3] >= 288, wide = ok ? (u[2] - u[1]) * .25 : 0; return { name: tech ? k : tr(def[0]), shown: def[1](v), line: Object.values(line[k] || [v]), out: ok && (v > u[2] + wide + Math.abs(u[2]) * .05 || v < u[1] - wide - Math.abs(u[1]) * .05), text: ok ? tr`usual ${def[1](u[1])} to ${def[1](u[2])}` : 'still learning', area: id ? 'Containers' : 'Machine' } }).filter(Boolean);
  const T = D.traffic; if (T) for (const [n, v] of [['Requests, 24 h', num(sum(T.flows, f => f[3]))], ['Failed requests, 24 h', num(sum(T.flows.filter(f => f[1] === 'failed'), f => f[3]))], ['Addresses, 24 h', num(T.addresses)], ['Access logs read', num(T.logs)]]) list.push({ name: tr(n), shown: v, line: [0, 0], text: '', area: 'Traffic' });
  for (const [n, v] of [['Containers', num(sum(D.map.stacks, x => x.containers.length))], ['Compose projects', num(D.map.stacks.length)], ['Open findings', num(problems().length)], ['Watched versions', num(D.versions.length)]]) list.push({ name: tr(n), shown: v, line: [0, 0], text: '', area: 'AXIOM' });
  const out = list.filter(x => x.out).length, w = $('mq').value.toLowerCase();
  $('mh').textContent = out ? tr`${list.length} values, ${out} unusual` : tr`${list.length} values, all as usual`;
  put('ml', list.filter(x => (x.name + ' ' + x.area).toLowerCase().includes(w)).sort((a, b) => !!b.out - !!a.out).map(x => h('div', { class: x.out ? 'out' : '' }, h('span', {}, h('b', {}, x.name), h('small', {}, x.area)), x.line.length > 2 ? spark(x.line, 60, 26, x.out ? 'var(--warn)' : null) : h('span'), h('span', { class: 'v' }, h('b', {}, x.shown), h('small', {}, x.text)))));
};

// ---- together
const keep = (k, v) => { try { localStorage.setItem(k, v) } catch { /* only for this visit */ } };
const VIEWS = ['live', 'traffic', 'storage', 'machine', 'night', 'trouble', 'security', 'axiom', 'measured'];
// Only what is seen is drawn: hidden parts have no size.
const paintView = () => { if (view === 'live') { drawMap(); panel(); conclusions() } if (view === 'traffic') { traffic(); history_() } if (view === 'machine') { memory(); day(); machine(); history_() } if (view === 'night') nights(); if (view === 'storage') storage(); if (view === 'measured') values(); for (const f of [...(extra[view] || []), ...(extra['*'] || [])]) f(D, view) };
const show = () => {
  // #live/nextcloud opens the overview with this service.
  const [v, id] = location.hash.slice(1).split('/'); view = VIEWS.includes(v) ? v : 'live';
  for (const e of document.querySelectorAll('[data-v]')) e.hidden = e.dataset.v !== view;
  for (const a of document.querySelectorAll('nav a')) if (a.hash === '#' + view) { a.setAttribute('aria-current', 'page'); a.scrollIntoView({ block: 'nearest', inline: 'nearest' }) } else a.removeAttribute('aria-current');
  if (D) { if (id && N.some(n => n.id === id)) sel = id; headline(during()); paintView() }
};
const go = (v, stay) => { if (view !== v) { history.pushState(null, '', '#' + v); show() } if (!stay) scrollTo(0, 0) };
addEventListener('hashchange', () => { show(); scrollTo(0, 0) });
addEventListener('popstate', show);
const render = () => { shape(); lanes(); nights(); show() };
try { hide = localStorage.getItem('axiom-hide') === '1' } catch { /* no storage */ }
document.addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b || !D) return; const d = b.dataset;
  if (d.n) pick(d.n); else if (d.t) tool(d.t); else if (d.go) pick(d.go, true); else if (d.svc !== undefined) { svc = d.svc; months() } else if (d.y) { layer = d.y; paint() }
  else if (d.w) { if (d.w === 'clear') F = {}; else if (d.w === 'hide') { hide = !hide; keep('axiom-hide', hide ? '1' : ''); if (hide && F.src === 'server') F = {} } else win = d.w; traffic() }
  else if (d.f) { const i = d.f.indexOf(':'), k = d.f.slice(0, i), v = d.f.slice(i + 1); F = { ...F, [k]: F[k] === v ? '' : v, ip: '' }; traffic() }
  else if (d.ip) { F = { src: 'scanner', ip: d.ip }; win = 'day'; traffic(); $('tail').scrollIntoView({ block: 'center' }) }
  else if (d.c !== undefined) { const r = runs.slice(-30)[d.c]; if (playable().includes(r)) choose(r.start); document.querySelectorAll('#strip .sel').forEach(x => x.classList.remove('sel')); document.querySelectorAll(`#strip [data-c="${d.c}"]`).forEach(x => x.classList.add('sel')); $('cell').textContent = `${date(r.start)}, ${clock(r.start)} – ${clock(r.end)}: ` + r.steps.map(x => x.status ? tr`${x.name} failed (exit ${x.status})` : `${x.name} ${long(x.end - x.start)}`).join(', ') + '.' }
});
$('scrub').oninput = e => { playing = false; seek(+e.target.value) };
$('which').onchange = e => choose(+e.target.value);
$('tonow').onclick = () => { playing = false; seek(1000) };
$('replay').onclick = () => { playing = false; sim = null; film() }; $('play').onclick = film;
document.addEventListener('fullscreenchange', () => { if (D) { tools(); scene?.remeasure() } });
const tool = k => {
  if (k === 'in' || k === 'out') scene.zoom(k === 'in' ? .8 : 1.25); else if (k === 'home') scene.reset();
  else if (k === 'flat') { flat = !flat; keep('axiom-flat', flat ? '1' : '0'); if (flat && scene) { scene.stop(); scene = null } $('map').replaceChildren(); drawMap() }
  else if (document.fullscreenElement) document.exitFullscreen(); else $('stage').requestFullscreen();
};
$('dayc').onpointermove = e => { if (!D) return; const r = $('dayc').getBoundingClientRect(); at = Math.max(0, Math.min(95, Math.floor((e.clientX - r.left) / r.width * 96))); day() };
$('dayr').oninput = e => { if (D) { at = +e.target.value; day() } };
$('mq').oninput = () => D && values();
let wide = 0; const ro = new ResizeObserver(() => { if (D && innerWidth !== wide) { wide = innerWidth; paintView() } }); ro.observe(document.body);
document.fonts.ready.then(() => D && wires());

let lost = 0;
const age = () => {
  if (!D) return; const old = Date.now() / 1000 - D.at, e = $('age'); e.className = old > 240 || lost > 2 ? 'late' : '';
  if (lost > 2) e.replaceChildren(tr('No connection, or locked'), h('button', { on: { click: () => location.reload() } }, 'Load again'));
  else e.textContent = AX.streaming && old <= 240 ? tr('Live') : old > 240 ? tr`Data stands still since ${clock(D.at)}` : tr`As of ${clock(D.at)}`;
};
const load = async () => {
  try {
    const r = await fetch('data.json', { cache: 'no-store', redirect: 'error' }); if (!r.ok) throw new Error(r.status);
    const next = await r.json(); lost = 0;
    if (D && (next.format !== FORMAT || next.axiom !== D.axiom)) return location.reload();
    if (!D || next.at !== D.at) { const first = !D; D = next; count(AX.fresh || []); $('lock').hidden = !D.gate; if (D.source) { $('source').href = D.source; $('source').hidden = false; $('source').textContent = tr`Source code of AXIOM ${D.axiom}` } render(); if (first) scrollTo({ top: 0, behavior: 'instant' }) }
  } catch (e) { lost++; if (!D) { $('headline').textContent = tr('The data cannot be read'); $('subline').textContent = tr('Does the job web run? See sudo axiom schedule web on the server.') } if (e instanceof TypeError === false) console.error(e) }
  age();
};
load(); setInterval(() => document.hidden || load(), 15000); setInterval(age, 5000);
document.addEventListener('visibilitychange', () => document.hidden || load());
}
