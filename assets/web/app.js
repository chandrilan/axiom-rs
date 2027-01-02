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
const ram = b => unit(b, 1024, ['B', 'KB', 'MB', 'GB', 'TB']);
// Containers are measured in percent of one core; shown is the share of the
// whole processor.
const ofAll = v => fix(v / (D?.cores || 1), 1) + ' %';
const clock = t => new Date(t * 1000).toLocaleTimeString(loc === 'de-DE' ? loc : 'en-GB', { hour: '2-digit', minute: '2-digit' });
const date = t => new Date(t * 1000).toLocaleDateString(loc === 'de-DE' ? loc : 'en-GB', { day: 'numeric', month: 'short' }).replace(/ /g, '\u00a0');
const stamp = t => (D.at - t < 64800 && t <= D.at ? '' : date(t) + ', ') + clock(t);
const long = x => x >= 172800 ? tr`${Math.round(x / 86400)} days` : x >= 7200 ? Math.round(x / 3600) + ' h' : x >= 120 ? Math.round(x / 60) + ' min' : Math.round(x) + ' s';
const sum = (a, f) => a.reduce((t, x) => t + f(x), 0);
const middle = a => a.length ? [...a].sort((x, y) => x - y)[a.length >> 1] : 0;
const NAMES = { 'nextcloud-aio': 'Nextcloud', mas: 'MAS', searxng: 'SearXNG', mariadb: 'MariaDB', postgres: 'PostgreSQL', wordpress: 'WordPress', system: 'System disk', data: 'Data disk', backup: 'Backup disk', pi: 'Second copy', 'pi-disk': 'Backup disk of the Pi', net: 'Internet', home: 'At home', self: 'Server itself' };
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

let long_ = null, view = 'live', hide = false, cockpit = false, svc = '';
const tech = AX.tech, both = (simple, exact) => tech ? exact : simple;
const color = n => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
const extra = {};
AX.on = (v, f) => (extra[v] ??= []).push(f);
// The requests to the cockpit itself are left out unless asked for (V-468).
AX.shows = s => cockpit || s !== 'cockpit';
AX.ui = { h, s, put, $, tr, num, fix, size, ram, clock, date, stamp, long, sum, middle, nice, both, tech, color, data: () => D, spark: (...a) => spark(...a), decoded: x => { try { return decodeURIComponent(x) } catch { return '' } }, go: v => go(v), pick: (id, jump) => pick(id, jump), nodes: () => N, symbol: n => symbol(n), state: n => stateNow(n), away: n => away(n), view: () => view, tail: () => tail(), follow: () => follow(), legend: () => legend(), history: () => history_(), area: (...a) => area(...a), age: () => age() };
const calmed = () => matchMedia('(prefers-reduced-motion:reduce)').matches;
const kept = k => { try { return localStorage.getItem(k) } catch { return null } };
let D = null, sel = null, layer = 'all', win = 'day', F = {}, at = 95, night = null;

// ---- the parts of the map
let N = [], L = [];
const ZONES = [['net', 'Origin'], ['proxy', 'Entrance'], ['auth', 'Login'], ['app', 'Services'], ['db', 'Databases'], ['disk', 'Disks'], ['off', 'Off-site']];
// A member of a mirror has a name of its own; everything else that of its id.
const called = id => N.find(n => n.id === id)?.name || nice(id);
const short = r => !r.active || (r.state || '').includes('_');
// What every disk of a mirror has read and written, and how fast now.
let counted = null, rates = {};
const speed = m => { const r = rates[m.kernel]; return r && (r[0] >= 1000 || r[1] >= 1000) ? [r[0] >= 1000 && '↓ ' + size(r[0]) + '/s', r[1] >= 1000 && '↑ ' + size(r[1]) + '/s'].filter(Boolean).join(' ') : '' };
const diskSub = m => m.gone ? tr('missing') : speed(m) || (m.errors ? tr`${num(m.errors)} errors` : tr('in step'));
// What the frame around the two disks of a mirror says, its colour, and
// whether data is being moved between them.
const frameOf = r => {
  const part = x => x === null || x === undefined ? '' : ` ${fix(x, 0)} %`, s = r.scrub, work = r.work;
  if (short(r)) return { tone: 'bad', say: tr('a disk is missing') };
  if (r.doing) return { tone: 'warn', busy: true, say: tr(r.doing) + part(r.progress) };
  if (work) return { tone: 'warn', busy: true, say: tr(WORKING[work[0]] || work[0]) + part(work[1]) };
  if (s?.state === 'running') return { tone: 'warn', busy: true, say: tr('scrub') + part(s.percent) };
  if (r.single) return { tone: 'warn', say: tr`${size(r.single)} on one disk only` };
  if (r.unmirrored) return { tone: 'warn', say: tr('part of the data is on one disk only') };
  if (r.pending) return { tone: 'warn', say: tr('balance and scrub after a rejoin') };
  // `errors` is what btrfs prints (`verify=404 csum=461`), no number.
  // What a scrub repaired is news for a day, not until the next one
  // (V-671); the details keep it.
  const old = s?.corrected && !s.uncorrectable && D.at - s.at > 86400;
  if (s?.errors && !old) return { tone: 'warn', say: s.uncorrectable ? tr`${num(s.uncorrectable)} not repairable` : s.corrected ? tr`${num(s.corrected)} repaired` : tr('Has errors') };
  return { tone: 'good' };
};
const WORKING = { resync: 'is being synchronised', recovery: 'is being rebuilt', check: 'is being checked', reshape: 'is being reshaped' };
// What one holds in the hand: the size of the case and, where it hangs on a
// cable, USB.
AX.build = r => r ? [r.inches && fix(+r.inches, 1) + '″', r.usb && 'USB'].filter(Boolean).join(' ') : '';
// `btrfs raid1` or `raid1` → `RAID 1 · btrfs`.
const level = r => { const found = /^(btrfs )?raid(\w+)/.exec(r.level || ''); return found ? 'RAID ' + found[2].toUpperCase() + (found[1] ? ' · btrfs' : '') : 'RAID' };
// What a Btrfs mirror is doing and when it was last checked (V-431).
AX.mirror = r => {
  const rows = [], part = x => x === null || x === undefined ? '' : ` (${fix(x, 1)} %)`, s = r.scrub;
  if (r.doing) rows.push(['Running now', r.doing + part(r.progress), false]);
  if (s?.state === 'running') rows.push(['Running now', tr('scrub') + part(s.percent) + (s.left ? ', ' + tr`${s.left} left` : ''), false]);
  else if (s) {
    const found = s.errors ? [s.errors, s.corrected ? tr`${num(s.corrected)} repaired` : '', s.uncorrectable ? tr`${num(s.uncorrectable)} not repairable` : ''].filter(Boolean).join(', ') : tr('no errors');
    // Red like the state (V-671): what was all repaired is news for a day.
    const old = s.corrected && !s.uncorrectable && D.at - s.at > 86400;
    rows.push(['Last scrub', [s.at ? stamp(s.at) : '', s.state === 'finished' ? '' : tr(s.state), found].filter(Boolean).join(', '), !!s.errors && !old || s.state !== 'finished']);
  } else if (r.scrub === null) rows.push(['Last scrub', tr('none yet'), false]);
  const next = s?.state !== 'running' && (D.jobs || []).find(j => j.name === 'storage-scrub');
  if (next && r.scrub !== undefined) rows.push(['Next scrub', stamp(next.at), false]);
  if (r.pending) rows.push(['Still to do', tr('balance and scrub after a rejoin'), true]);
  if (r.mirrored) rows.push(['On both disks', size(r.mirrored), false]);
  if (r.single) rows.push(['On one disk only', size(r.single), true]);
  else if (r.unmirrored) rows.push(['Mirroring', tr('part of the data is on one disk only'), true]);
  for (const [disk, bytes] of r.free || []) rows.push([tr`Unallocated on ${disk}`, size(bytes), false]);
  if (r.dropout) rows.push(['Last dropout', stamp(r.dropout[0]) + ', ' + r.dropout[1], false]);
  return rows;
};
// Says that the page is open and visible; `AX.fine` asks for every second.
AX.looking = () => { fetch('/gate/looking' + (AX.fine?.() ? '?fine=1' : ''), { method: 'POST', redirect: 'error', cache: 'no-store' }).catch(() => { /* then every ten minutes */ }) };
AX.disks = (io, at) => {
  if (counted && at <= counted.at) return;
  if (counted) rates = Object.fromEntries(Object.entries(io).filter(([k]) => counted.io[k]).map(([k, v]) => [k, v.map((x, i) => Math.max(0, x - counted.io[k][i]) / (at - counted.at))]));
  counted = { at, io };
  for (const n of N) if (n.part) { n.sub = diskSub(n.part); const e = $('map').querySelector(`[data-n="${CSS.escape(n.id)}"] em`); if (e) e.textContent = n.sub }
  if (view === 'live' && N.find(n => n.id === sel)?.part) panel();
};
const GROW = { system: 'root', data: 'raid', backup: 'backup', 'pi-disk': 'pi' };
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
  for (const d of D.disks.filter(d => d.id !== 'pi-disk')) N.push({ id: d.id, zone: 'disk', kind: 'disk', disk: d, state: d.all ? (d.used / d.all > .9 ? 'part' : 'up') : 'unknown', sub: d.all ? tr`${Math.round(d.used / d.all * 100)} % used` : lastUse(d.id) !== null ? tr`${Math.round(lastUse(d.id))} % last night` : 'not mounted' });
  // A mirror: the ways to its volume run apart into its disks, which are
  // bound to each other.
  for (const r of D.raid) {
    const volume = N.find(n => n.id === r.id && n.zone === 'disk');
    if (!volume || !(r.disks?.length > 1)) continue;
    const used = volume.disk.all ? tr`${Math.round(volume.disk.used / volume.disk.all * 100)} % used` : '';
    const frame = frameOf(r);
    Object.assign(volume, { frame: { ...frame, say: [nice(r.id), frame.say].filter(Boolean).join(' · ') }, mirror: r, state: short(r) ? 'part' : volume.state === 'unknown' ? 'up' : volume.state, sub: short(r) ? tr('a disk is missing') : [level(r), used].filter(Boolean).join(', ') });
    const ids = r.disks.map((m, i) => {
      const id = r.id + '~' + m.name;
      N.push({ id, of: r.id, name: [tr`Disk ${i + 1}`, AX.build(Object.values(D.roles || {}).find(x => x.dev === m.kernel))].filter(Boolean).join(' · '), part: m, zone: 'disk', kind: 'disk', state: m.gone ? 'down' : m.errors ? 'part' : 'up', sub: diskSub(m) });
      L.push([r.id, id, 'needs']);
      return id;
    });
    ids.slice(1).forEach((id, i) => L.push([ids[i], id, 'mirror']));
  }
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
let scene = null, flat = calmed(), played = 0, lastPlayed = 0;
// V-782: a lost graphics context (`gone`) is tried again at the next look at
// the page, twice per visit; a device that is too slow stays flat.
let gone = false, tries = 0;
const again = () => { if (gone && tries < 2 && view === 'live' && !document.hidden) { gone = false; tries++; flat = false; return true } return false };
const nodeButton = n => h('button', { class: n.mirror ? 'node fork' : 'node', 'data-n': n.id, 'data-k': 'n:' + n.id }, h('span', { class: 'disc' }, symbol(n)), h('b', {}, n.name || nice(n.id)), h('em', {}, n.sub), h('i', { class: 'more' }, 'Details ›'));
// Grey: stopped by a run, or the machine is about to go down.
const away = n => !!n.containers && (AX.halting || !!AX.away?.has(n.inner || n.id));
// The page is built once a minute, the stops come every second: they win.
const stateNow = n => away(n) ? 'down' : n.state;
const look3 = {
  node: n => ({ selected: n.id === sel, off: layer !== 'all' && !L.some(l => l[2] === layer && (l[0] === n.id || l[1] === n.id)), down: stateNow(n) === 'down', away: away(n), color: `var(${STATE[stateNow(n)][0]})` }),
  link: l => ({ kind: l.kind, off: shownLink(l.kind, l.a, l.b) === false, hot: l.kind === 'mirror' || busyWay(l.a, l.b) || l.a === sel || l.b === sel, dead: [l.a, l.b].some(i => { const n = N.find(n => n.id === i); return !!n && stateNow(n) === 'down' }) }),
  state: x => `var(${(STATE[x] || STATE.unknown)[0]})`,
};
// While a backup runs the ways to the backup disk are lit, and to the Pi
// while it fetches.
const busyWay = (a, b) => (AX.saving && b === 'backup') || (AX.fetching && a === 'backup' && b === 'pi');
const shownLink = (k, a, b) => k === 'mirror' ? layer === 'all' || layer === 'needs' : layer === 'all' ? k !== 'out' || a === sel || b === sel : layer === k;
const space = zones => {
  if (flat || !$('map').clientWidth) return false;
  if (!scene) {
    $('map').className = 'space';
    try { scene = AXScene.create($('map'), { name: tr('Map of the services. Arrow keys turn it, + and - zoom, W A S D walk, Home shows all of it.'), label: nodeButton, pick: id => tap(id), calm: calmed(), redraw: () => setTimeout(drawMap), weak: lost_ => { scene = null; flat = true; gone = !!lost_; drawMap(); if (gone && Date.now() - visible < 3000) setTimeout(() => { if (again()) drawMap() }, 1000) } }) } catch (e) { console.error(e) }
    if (!scene) { flat = true; return false }
    played = 0;
  }
  scene.set(zones.map(([z, t, l]) => [z, tr(t), l]), L.map(([a, b, kind, n]) => ({ a, b, kind, w: kind === 'mirror' ? 4 : Math.sqrt(n || 0) / 26 })), look3);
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
  if (view === 'live') { send([r], r[0]); (scene || plain).wake() }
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
const turn = t => {
  const svg = !scene && view === 'live' && !document.hidden && $('map').querySelector(':scope>svg');
  points = points.filter(p => {
    const leg = Math.floor((t - p.from) / LEG), end = () => { p.dot?.remove(); return false };
    if (!svg || leg >= p.path.length - 1) return end();
    if (leg < 0) return true;
    if (leg !== p.leg) {
      p.leg = leg; const [a, b] = [p.path[leg], p.path[leg + 1]], line = (x, y) => svg.querySelector(`[data-l="${CSS.escape(x + '|' + y)}"] .wire`), there = line(a, b);
      p.back = !there; p.wire = there || line(b, a); if (p.wire?.classList.contains('off') && !busyWay(a, b)) p.wire = null;p.size = p.wire?.getTotalLength();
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
const owed = {};
const asking = seconds => {
  if (calm) return;
  for (const d of D.databases) {
    const rate = d.rate, node = rate > 0 && N.find(n => n.containers?.some(c => c.name === d.container)); if (!node || away(node)) continue;
    const users = L.filter(l => l[1] === node.id && l[2] === 'needs').map(l => l[0]).filter(id => !away({ id })); if (!users.length) continue;
    owed[d.container] = Math.min(9, (owed[d.container] || Math.random()) + Math.min(3, Math.log10(1 + rate)) * seconds);
    for (; owed[d.container] >= 1; owed[d.container]--) (scene || plain).send([users[Math.floor(Math.random() * users.length)], node.id], 'needs', performance.now() + Math.random() * 1000 * seconds, 'work');
  }
};
// What a run moves to the disks, for as long as it runs.
const moving = () => {
  if (calm) return;
  const ways = [AX.saving && ['data', 'backup'], AX.saving && ['system', 'backup'], AX.fetching && ['backup', 'pi']];
  for (const way of ways) if (way && way.every(id => N.some(n => n.id === id))) (scene || plain).send(way, 'backup', performance.now() + Math.random() * 1000, 'work');
  // While a mirror works on itself, data passes between its disks.
  for (const n of N) if (n.frame?.busy) { const [a, b] = N.filter(m => m.of === n.id).map(m => m.id); if (b) for (const way of [[a, b], [b, a]]) (scene || plain).send(way, 'warn', performance.now() + Math.random() * 1000, 'work') }
  // To each disk of a mirror as much as it is busy, on a logarithmic scale.
  if (AX.streaming) for (const n of N) {
    const r = n.part && rates[n.part.kernel]; if (!r) continue;
    for (let i = Math.min(5, Math.floor(Math.log10((r[0] + r[1]) / 1e4 + 1) * 2)); i > 0; i--) (scene || plain).send([n.id.split('~')[0], n.id], 'backup', performance.now() + Math.random() * 1000, 'work');
  }
};
setInterval(() => { if (D && view === 'live' && !document.hidden) { asking(1); moving(); (scene || plain).wake() } }, 1000);
const play = () => {
  if (!D.traffic || played === D.at || AX.streaming) return;
  played = D.at; const zero = D.at - 75, list = D.traffic.played.filter(r => r[0] > Math.max(lastPlayed, zero)); lastPlayed = Math.max(lastPlayed, ...list.map(r => r[0])); send(list, zero); (scene || plain).wake();
};
const tools = () => put('tools', scene && [['out', '−', 'Smaller'], ['in', '+', 'Larger'], ['home', '⟲', 'Whole map']].map(([k, t, l]) => h('button', { 'data-t': k, 'data-k': 't:' + k, title: tr(l), 'aria-label': tr(l) }, t)), document.fullscreenEnabled && h('button', { 'data-t': 'full', 'data-k': 't:full' }, document.fullscreenElement ? 'Leave full screen' : 'Full screen'));
const legend = () => put('legend', D.traffic && [tr(AX.streaming ? 'Every point is a request, a moment ago.' : 'Every point is a request, a good minute ago.'), ...Object.values(VER).map(v => h('span', {}, h('i', { css: { background: v[0] === 'Answered' ? 'var(--foam)' : v[1] } }), v[0])), !calm && D.databases.some(d => d.rate > 0) && h('span', {}, 'Points between a service and its database show how much it is asked, not single queries.')], scene && h('span', {}, 'Drag to turn, two fingers or the right button to move, double click to go near.'), innerWidth <= 1180 && h('span', {}, 'Tap a service to mark it, then tap “Details ›”.'));
const drawMap = () => {
  const zones = ZONES.map(([z, title]) => [z, title, N.filter(n => n.zone === z)]).filter(z => z[2].length);
  if (space(zones)) { tools(); legend(); return paint() }
  tools(); legend(); $('map').className = 'flat';
  // The disks of a mirror stand in one frame with the fork to them.
  const cell = (n, list) => !n.mirror ? nodeButton(n) : h('div', { class: 'pair' }, nodeButton(n), h('div', { class: 'twins' }, list.filter(m => m.of === n.id).map(nodeButton)));
  const split = l => l.length > 7 ? [l.filter((_, i) => i % 2 === 0), l.filter((_, i) => i % 2)] : [l];
  $('map').style.setProperty('--cols', zones.map(z => `minmax(0,${split(z[2]).length + (z[2].some(n => n.mirror) ? 1 : 0)}fr)`).join(' '));
  put('map', s('svg', { 'aria-hidden': 'true' }), zones.map(([z, title, list]) => h('div', { class: 'zone z-' + z }, h('h3', {}, title), h('div', { class: 'cols' }, split(list.filter(n => !n.of)).map(c => h('div', { class: 'col' }, c.map(n => cell(n, list))))))));
  wires(); play();
};
const wires = () => {
  if (scene || !$('map').clientWidth) return;
  const map = $('map'), svg = map.querySelector('svg');
  if (!svg) return;
  const r = map.getBoundingClientRect(), tall = innerWidth <= 860;
  const p = id => { const b = map.querySelector(`[data-n="${CSS.escape(id)}"] .disc`).getBoundingClientRect(); return [b.left - r.left + b.width / 2, b.top - r.top + b.height / 2] };
  svg.replaceChildren(...L.map(([a, b, k, n]) => {
    const [x, y] = p(a), [u, v] = p(b);
    if (k === 'mirror') return s('g', { 'data-l': a + '|' + b, class: 'bond', css: { '--c': 'var(--needs)' } }, s('path', { class: 'wire', d: `M${x} ${y}L${u} ${v}` }), s('path', { class: 'flow off', d: `M${x} ${y}L${u} ${v}` }));
    const same = Math.abs(tall ? y - v : x - u) < 30;
    const d = tall ? (same ? `M${x} ${y}Q${(x + u) / 2} ${Math.min(y, v) - 56} ${u} ${v}` : `M${x} ${y}C${x} ${(y + v) / 2} ${u} ${(y + v) / 2} ${u} ${v}`)
      : same ? `M${x} ${y}C${x + 84} ${y} ${u + 84} ${v} ${u} ${v}` : `M${x} ${y}C${(x + u) / 2} ${y} ${(x + u) / 2} ${v} ${u} ${v}`;
    const w = 1.3 + Math.min(7, Math.sqrt(n || 0) / 22);
    return s('g', { 'data-l': a + '|' + b, css: { '--c': `var(--${k})` } }, s('path', { class: 'wire', d, css: { 'stroke-width': w } }), s('path', { class: 'flow', d }));
  }));
  paint();
};
const STEPS = { recovery: 'Put right what was left', pull: 'Load images', backup: 'Backup', 'aio-backup': 'Borg backup of Nextcloud', snapshot: 'System snapshot', timeshift: 'System snapshot', updates: 'System and container updates', apps: 'Nextcloud apps', reboot: 'Reboot', offsite: 'Pi copy', offline: 'Services offline', nextcloud: 'Nextcloud update', borg: 'Borg backup', apt: 'Package updates', containers: 'Container updates' };
AX.STEPS = STEPS;
// The stops changed: draw again what shows a state.
AX.repaint = () => { if (!D) return; if (view === 'live') { paint(); panel() } else if (view === 'services' || view === 'backup') paintView() };
const stepName = x => tr(STEPS[x.name] || x.name);
const paint = () => {
  if (!$('map').childElementCount) return;
  const LAY = [['all', 'Everything'], ['traffic', 'Traffic'], ['needs', 'Dependencies'], ['backup', 'Backup and copies'], ['out', 'Outwards']];
  put('layers', LAY.map(([k, t]) => h('button', { 'data-y': k, 'data-k': 'y:' + k, 'aria-pressed': String(layer === k), css: { '--c': `var(--${k})` } }, k !== 'all' && h('i'), t)));
  legend();
  for (const n of N) if (n.containers) { const e = $('map').querySelector(`[data-n="${CSS.escape(n.id)}"] em`); if (e) e.textContent = tr(away(n) ? 'stopped' : n.sub) }
  if (scene) { scene.restyle(); return headline() }
  for (const n of N) {
    const e = $('map').querySelector(`[data-n="${CSS.escape(n.id)}"]`);
    if (!e) continue;
    const on = layer === 'all' || L.some(l => l[2] === layer && (l[0] === n.id || l[1] === n.id));
    e.className = (n.mirror ? 'node fork' : 'node') + (on ? '' : ' off') + (stateNow(n) === 'down' ? ' down' : '') + (away(n) ? ' away' : '');
    e.style.setProperty('--s', `var(${STATE[stateNow(n)][0]})`);
    e.setAttribute('aria-pressed', String(n.id === sel));
  }
  for (const [a, b, k] of L) {
    const g = $('map').querySelector(`[data-l="${CSS.escape(a + '|' + b)}"]`);
    if (!g) continue;
    const off = !shownLink(k, a, b), dead = [a, b].some(i => stateNow(N.find(n => n.id === i)) === 'down');
    const hot = busyWay(a, b) || a === sel || b === sel;
    g.children[0].setAttribute('class', 'wire' + (off ? ' off' : '') + (hot ? ' hot' : '') + (dead ? ' dead' : ''));
    g.children[1].setAttribute('class', 'flow' + (off || (k === 'traffic' && D.traffic) || (k === 'backup' && !hot) ? ' off' : '') + (dead ? ' dead' : ''));
  }
  headline();
};
const headline = () => {
  const down = N.filter(n => n.containers && !n.inner && stateNow(n) !== 'up'), all = N.filter(n => n.containers && !n.inner).length, open = problems().length, stale = !D.backup || D.at - D.backup > 172800;
  AX.missing = down.map(n => nice(n.id));
  $('headline').textContent = D.map.problem ? tr('Docker gives no answer') : AX.halting ? tr('The machine is restarting') : down.length ? down.length === 1 ? tr`${nice(down[0].id)} needs a look` : tr`${down.map(n => nice(n.id)).slice(0, 3).join(', ')} need a look` : stale ? (D.backup ? tr`The last backup is ${long(D.at - D.backup)} old` : tr('No backup is known yet')) : open ? open === 1 ? tr('Everything runs, one thing is open') : tr`Everything runs, ${open} things are open` : D.restart ? tr('Everything runs. A restart is waiting.') : tr('Everything runs. Nothing needs you.');
  $('subline').textContent = [D.map.problem, D.night && tr`The last night ended at ${clock(D.night.at || 0)}: ${tr(D.night.status === 'ok' ? 'good' : D.night.status)}.`, D.restart && tr('An update becomes active with the next restart.')].filter(Boolean).join(' ');
  const now = Object.fromEntries(D.measured.now);
  put('facts', [[tr`${all - down.length} of ${all}`, 'services up'], D.backup && [long(D.at - D.backup), 'since the last backup'], D.copy.at && [long(D.at - D.copy.at), 'since the second copy'], D.boot && [long(D.at - D.boot), 'since the last start'], now.cpu !== undefined && [Math.round(now.cpu) + ' %', 'processor']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  // V-325: an open finding can be muted until it changes.
  const quiet = k => D.alerts?.muted.includes(k);
  put('problems', problems().map(p => h('li', {}, h('span', {}, h('b', {}, p.key), h('small', {}, p.text), quiet(p.key) && h('small', { class: 'dim' }, 'muted'), p.lines && behind(p)), p.since && h('small', {}, tr`since ${stamp(p.since)}`), D.gate && p.since && h('button', { class: 'quiet-btn', 'data-mute': p.key, 'data-how': quiet(p.key) ? 'unmute' : 'mute', 'data-k': 'mu:' + p.key }, quiet(p.key) ? 'Unmute' : 'Mute'), D.gate && p.since && h('button', { class: 'quiet-btn', 'data-mute': p.key, 'data-how': 'dismiss', 'data-k': 'di:' + p.key }, tr('Delete')))));
};
// The log lines behind a finding (V-545), to copy. A new look for data must
// not close what was opened.
const opened = new Set();
const behind = p => h('details', { open: opened.has(p.key), on: { toggle: e => { if (e.target.open) opened.add(p.key); else opened.delete(p.key) } } },
  h('summary', { 'data-k': 'ln:' + p.key }, tr('Log lines')), h('pre', { class: 'behind' }, p.lines.join('\n')),
  h('button', { class: 'quiet-btn', 'data-k': 'cp:' + p.key, on: { click: e => navigator.clipboard?.writeText(p.lines.join('\n')).then(() => { e.target.textContent = tr('Copied') }) } }, tr('Copy')));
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
  if (now['cpu:' + n.id] !== undefined) rows.push(['Processor', ofAll(now['cpu:' + n.id])]);
  if (now['mem:' + n.id] !== undefined) rows.push(['RAM', ram(now['mem:' + n.id])]);
  for (const d of D.databases.filter(d => n.containers?.some(c => c.name === d.container))) { const all = d.sizes.filter(x => x[1] === ''); if (d.rate !== null && d.rate !== undefined) rows.push([tr(AX.WORK(d)), perSecond(d.rate)]); if (d.connections) rows.push([tr`${d.kind}: connections`, d.connections[1] ? tr`${num(d.connections[0])} of ${num(d.connections[1])}` : num(d.connections[0])]); if (all.length) rows.push([d.kind, size(sum(all, x => x[2]))]) }
  for (const [kind, name] of [['restart', 'Restarts by itself, 7 days'], ['memory', 'Out of memory, 7 days']]) { const many = sum(D.server.falls.filter(f => f[1] === n.id && f[2] === kind), f => f[4]); if (many) rows.push([name, num(many)]) }
  const own = D.space?.services.find(x => x.id === n.id); if (own) rows.push(['Space', size(own.bytes)]);
  if (n.disk?.all) rows.push(['Used', size(n.disk.used)], ['Free', size(n.disk.all - n.disk.used)], ['Size', size(n.disk.all)]);
  if (n.id === 'pi') rows.push(['Last heard of', D.copy.seen ? stamp(D.copy.seen) : 'unknown'], ['Last copy', D.copy.at ? stamp(D.copy.at) : 'none yet'], ['Last session', D.copy.status || 'unknown'], ['AXIOM there', D.copy.version || 'unknown']);
  if (n.mirror) { const r = n.mirror; rows.push(['RAID', [r.level, short(r) ? tr('a disk is missing') : tr('all disks present')].filter(Boolean).join(', ')]); rows.push(...AX.mirror(r).map(x => x.slice(0, 2))) }
  if (n.part) { const m = n.part, r = rates[m.kernel]; rows.push(['Device', m.name]); if (m.model) rows.push(['Model', m.model]); if (m.errors !== null) rows.push(['Errors counted', num(m.errors)]); if (r) rows.push(['Read now', size(r[0]) + '/s'], ['Written now', size(r[1]) + '/s']) }
  const outs = D.outside.now.filter(o => o[0] === (n.id === 'self' ? 'server' : n.id)); if (outs.length) rows.push(['Connections to the outside', num(sum(outs, o => o[3]))]);
  if (n.id === 'net' && T) rows.push(['Addresses, 24 h', num(T.addresses)], ['Scanners', num(sum(T.flows.filter(f => f[0] === 'scanner'), f => f[3]))]);
  const con = [...new Set(L.filter(l => l[0] === sel || l[1] === sel).map(l => l[0] === sel ? l[1] : l[0]))];
  put('panel', h('div', {}, h('h2', {}, n.name || nice(n.id)), h('span', { class: 'state', css: { '--s': `var(${STATE[stateNow(n)][0]})` } }, h('i'), n.part && n.state !== 'up' ? (n.state === 'down' ? 'Missing' : 'Has errors') : n.part ? 'Present' : n.mirror && short(n.mirror) ? 'A disk is missing' : n.disk && n.state === 'part' ? 'Nearly full' : n.disk && n.state === 'up' ? 'Mounted' : STATE[stateNow(n)][1])),
    rows.length > 0 && h('dl', {}, rows.map(r => [h('dt', {}, r[0]), h('dd', {}, r[1])])),
    con.length > 0 && h('div', {}, h('p', { class: 'dim' }, 'Connected with'), h('div', { class: 'links' }, con.map(c => h('button', { 'data-n': c, 'data-k': 'p:' + c }, called(c))))),
    n.containers?.length > 0 && h('ul', { class: 'conts' }, n.containers.map(c => h('li', { css: { '--s': `var(${STATE[away(n) ? 'down' : c.state][0]})` } }, h('i'), h('span', {}, c.name), h('small', {}, [tech ? c.image : c.version, away(n) ? tr('stopped') : c.status].filter(Boolean).join(', '))))));
};
const pick = (id, jump) => { sel = id; paint(); panel(); if (jump) go('live'); else if (innerWidth <= 1180) $('panel').scrollIntoView({ block: 'nearest' }) };
// V-785: where the details stand below the map, a tap on a name only marks it
// and the map stays in view. The marked one then says "Details ›", and a tap on
// it leads there. Two quick taps are the double click that goes near.
let tappedAt = 0;
const tap = id => {
  const now = Date.now(), on = sel === id && now - tappedAt > 400; tappedAt = now;
  if (!on) { sel = id; paint(); panel() } else if (document.fullscreenElement && !$('panel').checkVisibility()) document.exitFullscreen().then(() => pick(id)); else pick(id);
};

// ---- traffic
let G = null, dots = [], seen = false, last = 0;
const cv = $('river'), cx = cv.getContext('2d'), calm = calmed();
const flows = () => { const a = (win === 'day' ? D.traffic.flows : D.traffic.hour).filter(f => (!hide || f[0] !== 'server') && AX.shows(f[2])), big = Object.entries(a.reduce((m, f) => (m[f[2]] = (m[f[2]] || 0) + f[3], m), {})).sort((x, y) => y[1] - x[1]).slice(0, 11).map(x => x[0]); return a.map(f => ({ src: f[0], v: f[1], s: big.includes(f[2]) ? f[2] : '*', n: f[3], b: f[4] })) };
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
const drop = r => { if (!seen || !G || dots.length > 300 || (hide && r[1] === 'server') || !AX.shows(r[3])) return; const f = { src: r[1], v: r[2], s: G.nodes['2' + r[3]] ? r[3] : '*' }; if (fits(f)) dots.push({ f, t: 0, leg: 0, o: Math.random() - .5, v: .35 + Math.random() * .3 }) };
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
    const was = sum(old.filter(o => (!hide || o[0] !== 'server') && AX.shows(o[1]) && (!F.src || o[0] === F.src) && (!F.s || F.s === '*' || o[1] === F.s)), o => o[column]);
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
  const rows = [...(AX.fresh || []).filter(later), ...T.tail].filter(r => (!hide || r[1] !== 'server') && AX.shows(r[5]) && (win === 'day' || r[0] > D.at - 3600) && (!F.src || r[1] === F.src) && (!F.v || r[4] === F.v) && (!F.s || r[5] === F.s || F.s === '*') && (!F.ip || r[3] === F.ip)).slice(0, 10);
  put('tail', rows.length ? rows.map(r => tech ? h('li', { class: 'exact', css: { '--s': VER[r[4]][1] } }, h('time', {}, new Date(r[0] * 1000).toLocaleTimeString('de-DE')), h('i'), h('span', {}, `${r[7]} ${r[6]}`, h('small', {}, [r[5], r[2] || r[3], r[1], r[9]].filter(Boolean).join(' · '))), h('small', {}, r[8] === null ? '–' : r[8] + ' ms')) : h('li', { css: { '--s': VER[r[4]][1] } }, h('time', {}, clock(r[0])), h('i'), h('span', { title: [r[3], r[9], r[6], r[7]].filter(Boolean).join(', ') }, `${r[2] || (['other', 'server', 'app'].includes(r[1]) && r[9] ? r[9] : tr({ server: 'The server', home: 'Someone at home', app: 'An app', browser: 'A browser', matrix: 'A Matrix server', bot: 'A bot', scanner: 'A scanner', other: 'Someone' }[r[1]] || 'A device of yours'))} ${said(r[6], r[5])}${r[4] === 'ok' ? '' : ' (' + (AX.lang === 'de' ? tr(VER[r[4]][0]) : VER[r[4]][0].toLowerCase()) + ')'}`), h('small', {}, r[8] === null ? 'open' : r[8] + ' ms'))) : h('li', {}, 'Nothing matches this choice.'));
};
// V-698: one fold "Volume" with a choice of what is counted.
let amount = 'service';
const AMOUNTS = [['service', 'By service', 'volwrap'], ['time', 'By day and month', 'movedwrap'], ['line', 'Use of the line', 'linewrap']];
const amounts = () => {
  const has = k => k !== 'line' || Object.keys(D.traffic?.line || {}).length;
  if (!has(amount)) amount = 'service';
  put('amview', AMOUNTS.filter(a => has(a[0])).map(([k, x]) => h('button', { 'data-amount': k, 'data-k': 'am:' + k, 'aria-pressed': String(amount === k) }, x)));
  for (const [k, , id] of AMOUNTS) $(id).hidden = amount !== k;
};
document.getElementById('amview').addEventListener('click', e => { const b = e.target.closest('button'); if (b) { amount = b.dataset.amount; amounts() } });
// V-672: what the proxy took in and gave out, by service.
let volDays = 0, volSide = '';
const volumes = () => {
  const rows = D.traffic.volume.filter(v => (!volSide || v[1] === volSide) && AX.shows(v[0])), by = new Map();
  for (const v of rows) { const s = by.get(v[0]) || [0, 0]; s[0] += v[2 + volDays * 2]; s[1] += v[3 + volDays * 2]; by.set(v[0], s) }
  const since = Math.min(...D.traffic.volume.map(v => v[8]));
  put('volcap', D.traffic.volume.length ? tr`From the access logs, counted since ${date(since)}: the bodies of requests and answers, without protocol overhead. What passes by the proxy is not in it.` : tr('Nothing counted yet.'));
  put('volspan', [tr('24 hours'), tr('7 days'), tr('30 days')].map((x, i) => h('button', { 'data-vol': i, 'data-k': 'vd:' + i, 'aria-pressed': String(volDays === i) }, x)));
  put('volside', [['', 'All'], ['internet', 'Internet'], ['home', 'At home']].map(([k, x]) => h('button', { 'data-side': k, 'data-k': 'vs:' + k, 'aria-pressed': String(volSide === k) }, x)));
  put('vols', [...by].sort((a, b) => b[1][0] + b[1][1] - a[1][0] - a[1][1]).map(([id, [got, sent]]) => h('tr', {}, h('td', {}, nice(id)), h('td', {}, size(got)), h('td', {}, size(sent)))));
};
document.getElementById('volwrap').addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b) return;
  if (b.dataset.vol !== undefined) volDays = +b.dataset.vol; else volSide = b.dataset.side;
  volumes();
});
// V-678: the minutes of each month by how busy the line was.
const lineUse = () => {
  const months = Object.entries(D.traffic.line).sort((a, b) => b[0].localeCompare(a[0]));
  put('linelist', months.slice(0, 24).map(([month, ways]) => ways.map((m, i) => { const all = m[0] + m[1] + m[2]; return all > 0 && h('tr', {}, h('td', {}, new Date(month + '-01T00:00:00Z').toLocaleDateString(loc === 'de-DE' ? loc : 'en-GB', { month: 'long', year: 'numeric', timeZone: 'UTC' })), h('td', {}, tr(i ? 'Sent out' : 'Received')), m.map(n => h('td', {}, fix(n / all * 100, 1) + ' %'))) })));
};
const traffic = () => {
  const T = D.traffic; if (!T) { $('th').textContent = tr('No access logs are set up'); return }
  const seenBy = T.flows.filter(f => (!hide || f[0] !== 'server') && AX.shows(f[2])), a = flows().filter(fits), all = sum(seenBy, f => f[3]), own = sum(seenBy.filter(f => PEOPLE.includes(f[0])), f => f[3]);
  $('th').textContent = all ? tr`${num(all)} requests in a day, ${Math.round(own / all * 100)} % from people and their apps` : tr('No requests in the last day');
  const t = win === 'day' && !F.src && !F.v && F.s !== '*' ? T.times[F.s] || (!F.s && T.all.all) : null;
  put('tfacts', [[num(sum(a, f => f.n)), 'requests', change(sum(a, f => f.n), 2)], [size(sum(a, f => f.b)), 'sent out', change(sum(a, f => f.b), 4)], [num(sum(a.filter(f => f.v === 'failed'), f => f.n)), 'failed', change(sum(a.filter(f => f.v === 'failed'), f => f.n), 3)], t && [t[0] + ' ms', 'typical answer'], t && [t[1] + ' ms', 'slowest 5 %'], T.unread > 0 && [num(T.unread), 'unreadable lines']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]), f[2])));
  put('wins', [['day', '24 hours'], ['hour', 'Last hour']].map(([k, x]) => h('button', { 'data-w': k, 'data-k': 'w:' + k, 'aria-pressed': String(win === k) }, x)), T.flows.some(f => f[0] === 'server') && h('button', { 'data-w': 'hide', 'data-k': 'w:hide', 'aria-pressed': String(hide) }, 'Without the server itself'), T.flows.some(f => f[2] === 'cockpit') && h('button', { 'data-w': 'cockpit', 'data-k': 'w:cockpit', 'aria-pressed': String(cockpit) }, 'With the cockpit itself'), Object.values(F).some(Boolean) && h('button', { 'data-w': 'clear', 'data-k': 'w:clear' }, 'Show all again'));
  river();
  tail();
  put('groups', Object.keys(SRC).filter(k => T.flows.some(f => f[0] === k && AX.shows(f[2]))).map(k => h('li', {}, h('span', {}, h('b', {}, SRC[k]), h('small', {}, WHY[k])), h('small', { class: 'who' }, T.programs.filter(p => p[0] === k).map(p => `${p[1] || tr('unnamed')} ${num(p[2])}`).join(', ')))));
  const mine = l => (F.s && F.s !== '*' ? l.filter(x => x[0] === F.s) : l);
  const errs = mine(T.errors.filter(e => (!hide || !e[6]) && AX.shows(e[0]))), slows = mine(T.slowest.filter(e => (!hide || !e[2]) && AX.shows(e[0])));
  put('errors', errs.length ? errs.slice(0, 12).map(e => h('li', {}, h('span', {}, h('b', {}, `${nice(e[0])}: ${e[1]}`), h('small', {}, (e[4] === e[5] ? tr`once, ${stamp(e[5])}` : tr`first ${stamp(e[4])}, last ${stamp(e[5])}`) + (e[6] ? ', ' + tr('asked by the server itself') : ''))), h('span', {}, h('b', { class: 'new' }, `${num(e[3])} ×`), h('small', {}, 'HTTP ' + e[2])))) : h('li', {}, 'No failed request in seven days.'));
  put('slowest', slows.length ? slows.slice(0, 12).map(e => h('li', {}, h('span', {}, h('b', {}, `${nice(e[0])}: ${e[1]}`), h('small', {}, tr`${num(e[3])} requests, slowest ${num(e[5])} ms`)), h('b', {}, num(e[4]) + ' ms'))) : h('li', {}, 'Nothing was asked for three times.'));
  const ids = [...new Set(seenBy.map(f => f[2]))].map(id => [id, sum(seenBy.filter(f => f[2] === id), f => f[3])]).sort((x, y) => y[1] - x[1]);
  put('svcs', ids.map(([id, n]) => { const f = seenBy.filter(x => x[2] === id), bad = sum(f.filter(x => x[1] === 'failed'), x => x[3]), v = Array(48).fill(0), q = T.times[id]; for (const x of T.halves) if (x[0] === id && x[1] < 48) v[x[1]] = x[2]; return h('tr', {}, h('td', {}, N.some(m => m.id === id) ? h('button', { 'data-go': id, 'data-k': 'g:' + id }, nice(id)) : id), h('td', {}, spark(v.slice(0, 47), 120, 30)), h('td', {}, num(n)), h('td', {}, q ? q[0] + ' ms' : ''), h('td', {}, q ? q[1] + ' ms' : ''), h('td', {}, `${num(bad)} (${fix(bad / n * 100, 1)} %)`), h('td', {}, size(sum(f, x => x[4])))) }));
  labelled('svcs');
  volumes();
  lineUse();
  amounts();
  put('guests', T.guests.length ? T.guests.slice(0, 6).map(g => h('li', {}, h('span', {}, h('b', {}, g[0]), h('small', {}, tr`${num(g[1])} requests from ${stamp(g[2])} to ${stamp(g[3])}, ${num(g[5])} answered. Tried ${g[6].map(x => x.split(' ')[1]).join(', ')}.`)), h('button', { 'data-ip': g[0], 'data-k': 'i:' + g[0] }, 'Show'))) : h('li', {}, 'Nobody in the last 24 hours.'));
};

// ---- conclusions
// Days until a disk is full, from AXIOM: the same number that raises its alert.
const fullIn = id => D.disks.find(d => d.id === id)?.full_in ?? null;
// Nearly all is not all: 99.7 % is not said as 100 %.
const share = p => p < 99.5 || p >= 100 ? String(Math.round(p)) : fix(Math.min(99.9, p), 1);
// The backup disturbs while the services stand still, not for all it takes:
// from the first that went away to the last that came back.
const stood = (a, b) => {
  const moved = (D.stops || []).filter(x => x[0] >= a && x[0] <= b), down = moved.filter(x => x[1] === 'stop').map(x => x[0]), up = moved.filter(x => x[1] === 'start').map(x => x[0]);
  return down.length && up.length && Math.max(...up) > Math.min(...down) ? [Math.min(...down), Math.max(...up)] : null;
};
const conclusions = () => {
  const T = D.traffic, out = [];
  if (T?.bins.length > 200) {
    const work = D.nights.filter(x => /backup/.test(x[1]) && x[4] > T.start && x[4] - x[3] > 60);
    if (work.length) {
      const first = Math.min(...work.map(x => x[3])), last = Math.max(...work.map(x => x[4])), off = stood(first, last), [a, b] = off || [first, last], len = b - a, k = Math.max(1, Math.ceil((a % T.bin + len) / T.bin)), M = new Map(T.bins.map(b => [b[0], b]));
      const people = t => { let n = 0, bad = 0; for (let i = 0; i < k; i++) { const b = M.get(t + i * T.bin); if (b) { n += b[3]; bad += b[4] } } return [n, bad] }, from = a - a % T.bin, mine = people(from);
      const usualBad = sum(T.bins, b => b[4]) / (sum(T.bins, b => b[3]) || 1); let best = [Infinity, 0]; for (let i = 0; i + k <= 288; i++) { const t = T.start + i * T.bin, o = new Date(t * 1000).getHours(); if (o >= 7 && o < 22) continue; const n = people(t)[0]; if (n < best[0]) best = [n, t] }
      out.push([mine[1] / (mine[0] || 1) > 2 * usualBad && mine[1] > 5 ? tr`During the backup ${num(mine[1])} requests of people failed` : 'The backup disturbed nobody more than usual', (off ? tr`The services stood still for ${long(len)}. ${num(mine[0])} requests of people and their apps fell into the ${long(k * T.bin)} around that, ${fix(mine[1] / (mine[0] || 1) * 100, 1)} % of them failed (whole day ${fix(usualBad * 100, 1)} %).` : tr`${num(mine[0])} requests of people and their apps fell into the ${long(len)} of the backup, ${fix(mine[1] / (mine[0] || 1) * 100, 1)} % of them failed (whole day ${fix(usualBad * 100, 1)} %).`) + (best[0] < mine[0] * .7 ? ' ' + tr`The same time from ${clock(best[1])} had ${num(best[0])}.` : ' ' + tr('No time of the night was clearly quieter.')), 'Access logs and nightly run']);
    }
    const scans = sum(T.flows.filter(f => f[0] === 'scanner'), f => f[3]), g = T.guests[0];
    if (g && scans > 20) out.push([tr`${num(scans)} attempts to find a weak spot`, tr`${g[0]} alone sent ${num(g[1])} requests between ${stamp(g[2])} and ${stamp(g[3])}.` + ' ' + (g[5] ? tr`${num(g[5])} of them got a normal answer, worth a look.` : tr('None of them got a normal answer.')), 'Access logs']);
    const by = Object.entries(T.flows.reduce((m, f) => (m[f[2]] = (m[f[2]] || 0) + f[4], m), {})).sort((x, y) => y[1] - x[1])[0], tot = sum(T.flows, f => f[4]), hrs = Array(24).fill(0); for (const b of T.bins) hrs[new Date(b[0] * 1000).getHours()] += b[1];
    out.push([tr`${nice(by[0])} sends ${share(by[1] / (tot || 1) * 100)} % of all data`, tr`${size(by[1])} of ${size(tot)} in 24 hours. The busiest hour began at ${String(hrs.indexOf(Math.max(...hrs))).padStart(2, '0')}:00.`, 'Access logs']);
  }
  // Processor and slowest answers, quarter hour by quarter hour.
  if (T) {
    const M = D.measured, cpu = new Map(M.series.filter(x => x[0] === 'cpu').map(x => [x[1], x[2]])), slow = new Map();
    for (const [t, q] of Object.entries(T.slow)) { const i = Math.floor((t - M.start) / 900); if (q[1] !== null) slow.set(i, Math.max(slow.get(i) || 0, q[1])) }
    const p = [...cpu].filter(([i]) => slow.has(i)).map(([i, c]) => [c, slow.get(i)]), n = p.length;
    if (n >= 48) { const mx = sum(p, a => a[0]) / n, my = sum(p, a => a[1]) / n, r = sum(p, a => (a[0] - mx) * (a[1] - my)) / (Math.sqrt(sum(p, a => (a[0] - mx) ** 2) * sum(p, a => (a[1] - my) ** 2)) || 1); out.push([r > .5 ? 'A busy processor slows the answers' : 'Slow answers do not come from the processor', tr`Over the day the two move together with a correlation of ${fix(r, 2)} (1 is always, 0 is never).`, 'Access logs and processor']) }
  }
  const falls = D.server.falls.filter(f => f[3] >= 3).sort((x, y) => y[3] - x[3])[0];
  if (falls) out.push([falls[2] === 'memory' ? tr`${falls[0]} runs out of memory again and again` : tr`${falls[0]} starts again and again`, tr`${num(falls[3])} times in 24 hours. Its log says why: docker logs ${falls[0]}`, 'Docker']);
  const jump = (D.space?.services || []).filter(x => x.day >= 1e9 && x.day > 3 * Math.max(0, x.month || 0) / 30).sort((x, y) => y.day - x.day)[0];
  if (jump) out.push([tr`${nice(jump.id)} suddenly takes ${size(jump.day)} more`, jump.folder ? tr`Since the night before, most of it in ${jump.folder[0]}.` : tr('Since the night before, spread over several folders.'), 'Nightly measurements']);
  const soon = D.disks.filter(d => d.full_in !== null && d.all).sort((x, y) => x.full_in - y.full_in)[0];
  if (soon && soon.full_in < 1095) out.push([tr`${nice(soon.id)} is full in about ${num(soon.full_in)} days`, tr`It is ${Math.round(soon.used / soon.all * 100)} % full. Calculated from how it has grown so far.`, 'Nightly measurements']);
  else if (D.disks.some(d => d.all)) out.push([tr('No disk is filling up'), tr('None has grown steadily for a week or longer, or it would take more than three years.'), 'Nightly measurements']);
  const mem = D.measured.now.filter(x => x[0].startsWith('mem:')).sort((x, y) => y[1] - x[1]), total = Object.fromEntries(D.measured.now)['mem.all'];
  if (mem.length > 1 && total) out.push([tr`${nice(mem[0][0].slice(4))} uses the most RAM`, tr`${ram(mem[0][1])} of ${ram(total)} in the server, then ${nice(mem[1][0].slice(4))} with ${ram(mem[1][1])}. This is working memory, not space on the disks.`, 'Docker']);
  put('ins', out.length ? out.map(i => h('article', {}, h('h3', {}, i[0]), h('p', {}, i[1]), h('small', {}, i[2]))) : h('p', {}, 'There is not enough data yet. The first conclusions come after a day.'));
};

// ---- nights
let runs = [], chosen = null;
const choose = start => { chosen = start === runs.at(-1)?.start ? null : start; nights() };
// V-550: the steps of a night, "snapshot" also under its old name.
const MAIN = ['pull', 'backup', 'snapshot', 'updates', 'reboot', 'offsite'];
// Every step a night has today; what only earlier versions ran is not shown.
AX.nightSteps = [...MAIN, 'recovery', 'aio-backup'];
// V-572: what the rows of a night are, in their order. The backup and the
// updates are told apart by the phases they enter.
// V-568: names too long for the narrow rows.
const SHORT = { snapshot: 'Snapshot', recovery: 'Recovery', 'aio-backup': 'Nextcloud' };
const PARTS = ['pull', 'offline', 'nextcloud', 'borg', 'snapshot', 'apt', 'containers', 'reboot', 'offsite'];
// The parts of a step that were reached; a failure belongs to the last one.
const split = (step, phases) => {
  const { name, a, b, code } = step;
  if (a === undefined) return name === 'backup' || name === 'updates' ? [] : [step];
  if (name !== 'backup' && name !== 'updates') return [step];
  const own = phases.filter(p => p[0] >= a && p[0] <= (b ?? Infinity)), at = n => own.find(p => p[1] === n)?.[0];
  let list;
  // A night from before the phases were recorded counts as a whole.
  if (!own.length) list = [{ name: name === 'updates' ? 'apt' : b ? 'borg' : 'offline', a, b }];
  else if (name === 'backup') {
    const nc = at('aio-update'), borg = at('borg-create'), after = nc === undefined ? undefined : own.find(p => p[0] > nc)?.[0];
    list = [{ name: 'offline', a, b: nc ?? borg ?? b }];
    if (nc !== undefined) list.push({ name: 'nextcloud', a: nc, b: after ?? b });
    if (borg !== undefined) list.push({ name: 'borg', a: borg, b: nc > borg ? nc : b });
  // V-752: new images start with the backup; here are apt and the checks.
  } else list = [{ name: 'apt', a, b }];
  const last = list.reduce((x, y) => y.a >= x.a ? y : x);
  return list.map(p => ({ ...p, code: p === last ? code : 0 }));
};
AX.split = split;
AX.PARTS = PARTS;
const PHASES = { 'stopping-services': 'Stop services', 'aio-preflight': 'Nextcloud: fetch images, check', 'aio-stop': 'Stop Nextcloud', snapshots: 'Btrfs snapshots', 'starting-services': 'Start services', 'aio-update': 'Nextcloud: update and start', 'borg-create': 'Borg: create archives', sync: 'Write to disk', 'borg-prune': 'Borg prune', 'borg-compact': 'Borg compact', 'final-sync': 'Write to disk', 'apt-refresh': 'apt: fetch lists', 'apt-security': 'apt: security updates', 'apt-install': 'apt: install', 'apt-cleanup': 'apt: clean up', 'docker-stop': 'Docker update: stop everything', 'docker-install': 'Docker update: install', 'docker-restore': 'Docker update: start again', 'containers-up': 'Start containers with new images', 'containers-check': 'Check containers', 'containers-rollback': 'Go back to the old images', crowdsec: 'CrowdSec', 'image-prune': 'Remove old images', healthchecks: 'Health checks' };
// From the first service that stops to the last that is back.
const offline = step => {
  const within = (D.stops || []).filter(x => x[0] >= step.start && x[0] <= step.end);
  const from = within.find(x => x[1] === 'stop')?.[0], to = within.filter(x => x[1] === 'start').at(-1)?.[0];
  return from !== undefined && to > from ? [from, to] : null;
};
// The phases between two moments, each until the next one.
// The same phase again and again (one per service) is one line (V-716).
const phasesIn = (from, to) => { const l = (D.phases || []).filter(x => x[0] >= from && x[0] <= to).filter((x, i, all) => !i || all[i - 1][1] !== x[1]); return l.map((x, i) => ({ name: PHASES[x[1]], start: x[0], end: l[i + 1]?.[0] ?? to })).filter(x => x.name && x.end > x.start) };
const partsOf = step => split({ name: step.name, a: step.start, b: step.end, code: step.status }, D.phases || []).map(p => ({ name: p.name, status: p.code ?? step.status, start: p.a, end: p.b }));
// The bars of one step, each with its phases.
const rowsOf = step => partsOf(step).map(x => {
  const away = x.name === 'offline' && offline(step), start = away ? away[0] : x.start;
  return { ...x, start, subs: phasesIn(start, x.end) };
});
const nights = () => {
  const m = new Map(); for (const [run, name, status, a, b] of D.nights.filter(x => AX.nightSteps.includes(x[1] === 'timeshift' ? 'snapshot' : x[1]))) { if (!m.has(run)) m.set(run, { steps: [] }); m.get(run).steps.push({ name: name === 'timeshift' ? 'snapshot' : name, status, start: a, end: b }) }
  runs = [...m.values()].map(r => ({ ...r, start: Math.min(...r.steps.map(x => x.start)), end: Math.max(...r.steps.map(x => x.end)) })).sort((a, b) => a.start - b.start);
  // The Pi comes after the night; its fetch belongs to the picture of it.
  for (const r of runs) {
    const fetches = (D.fetches || []).filter(f => f[1] > r.start && f[0] < r.end + 21600);
    if (fetches.length) r.steps.push({ name: 'offsite', status: 0, start: fetches[0][0], end: Math.max(...fetches.map(f => f[1])), apart: fetches });
  }
  // I-10: a session that found nothing says nothing beside a real one; where
  // several stay, each row says when.
  const fetchRows = all => { const real = all.filter(f => f[2] !== 'ok' || f[1] - f[0] > 60), l = real.length ? real : all.slice(-1); return l.map(f => ({ name: 'offsite', status: 0, start: f[0], end: f[1], subs: [], at: l.length > 1 && clock(f[0]) })) };
  if (!runs.some(r => r.start === chosen)) chosen = null;
  night = runs.find(r => r.start === chosen) || runs.at(-1) || null;
  if (night) {
    night.parts = night.steps.flatMap(x => x.apart ? fetchRows(x.apart) : rowsOf(x)).filter(x => x.end > x.start && (x.name !== 'snapshot' || x.status || x.end - x.start > 60));
    night.until = Math.max(night.end, ...night.parts.map(x => x.end));
  }
  if (!night) { $('nh').textContent = tr('No night yet'); return }
  // V-573: a night that still runs is not measured against the others.
  const running = D.live?.jobs?.find(j => j.live && j.name === 'nightly'), open = r => running && r.end >= running.start;
  const took = night.end - night.start, done = runs.filter(r => !open(r)), mid = middle(done.map(r => r.end - r.start)), away = night.parts.find(x => x.name === 'offline');
  if (running && chosen === null) {
    $('nh').textContent = tr`The night is running since ${clock(running.start)}`;
    $('ncap').textContent = tr(open(night) ? 'What is finished stands below.' : 'Below stands the night before.');
  } else {
    $('nh').textContent = tr`The night of ${date(night.start)} took ${long(took)}` + (away ? ', ' + tr`services offline ${long(away.end - away.start)}` : '');
    $('ncap').textContent = done.length > 4 ? tr`Usual are ${long(mid)}.` + ' ' + tr(took > mid * 1.5 ? 'This one was clearly longer.' : 'This one was as usual.') : '';
  }
  bars(); durations();
  const show = runs.slice(-30), cells = show.map(r => r.steps.flatMap(x => x.apart ? [{ name: x.name, status: 0 }] : partsOf(x)));
  // The snapshot of the system takes no time: a row only where it failed.
  const has = n => cells.some(l => l.some(x => x.name === n && (n !== 'snapshot' || x.status)));
  const line = (n, rare) => h('div', { class: 'sr' }, h('span', {}, tr(SHORT[n] || STEPS[n] || n)), h('div', { class: 'cells' }, show.map((r, i) => { const x = cells[i].find(y => y.name === n); return h('button', { class: x ? (x.status ? 'bad' : '') : rare ? 'off' : 'none', 'data-c': i, 'data-k': 'c:' + n + i, 'aria-label': `${date(r.start)}, ${tr(STEPS[n] || n)}: ${tr(x ? (x.status ? 'failed' : 'good') : 'not run')}` }) })));
  // What runs only when needed stands apart and leaves no gaps that look
  // like something missing.
  const recent = runs.slice(-7).flatMap(r => r.steps.map(x => x.name));
  const rare = ['recovery', 'aio-backup'].filter(n => has(n) && (n !== 'aio-backup' || recent.includes(n)));
  put('strip', PARTS.filter(has).map(n => line(n)), rare.length && h('details', { open: rareOpen, on: { toggle: e => { rareOpen = e.target.open } } }, h('summary', { 'data-k': 'rare' }, tr('Only when needed')), rare.map(n => line(n, true))));
};
let rareOpen = false;
const durations = () => {
  // Only what still runs.
  const all = runs.map(r => r.steps.flatMap(x => x.apart ? [{ name: x.name, status: 0, start: x.start, end: x.end }] : partsOf(x)));
  const names = PARTS.filter(n => n !== 'snapshot' && all.slice(-7).some(l => l.some(x => x.name === n)));
  const of = (i, n) => n !== 'offline' ? all[i].filter(x => x.name === n && !x.status) : runs[i].steps.filter(x => x.name === 'backup' && !x.status).map(x => offline(x)).filter(Boolean).map(([start, end]) => ({ start, end }));
  put('durs', names.map(n => {
    const v = runs.map((r, i) => of(i, n)).filter(l => l.length).map(l => sum(l, x => x.end - x.start)); if (v.length < 2) return null;
    const mid = middle(v), l = v.at(-1), slow = v.length > 9 && middle(v.slice(-5)) > middle(v.slice(0, -5)) * 1.3 && mid > 30;
    return h('div', { class: 'dr' }, h('b', {}, tr(STEPS[n] || n)), spark(v, 220, 34, slow ? 'var(--warn)' : null), h('span', {}, long(l)), h('small', { class: slow ? 'new' : 'dim' }, slow ? tr`gets longer, usual were ${long(middle(v.slice(0, -5)))}` : tr`usual ${long(mid)}`));
  }));
};
// A row with its parts opens; the times of each stand at the pointer too.
const openRows = new Set();
const bars = () => {
  const t = Math.max(1, night.until - night.start);
  const line = (x, of, part) => h(part ? 'div' : 'span', { class: 'nr' + (part ? ' part' : ''), title: `${clock(x.start)} – ${clock(x.end)}, ${long(x.end - x.start)}` }, h('span', {}, part ? tr(x.name) : x.at ? `${stepName(x)} ${x.at}` : stepName(x)), h('span', { class: 'track' }, h('i', { class: of.status && !part ? 'bad' : '', css: { left: (x.start - night.start) / t * 100 + '%', width: (x.end - x.start) / t * 100 + '%' } })), h('span', {}, of.status && !part ? tr`failed (status ${of.status})` : long(x.end - x.start)));
  put('nrows', night.parts.map(x => !x.subs?.length ? h('div', {}, line(x, x)) : h('details', { open: openRows.has(x.name), on: { toggle: e => e.target.open ? openRows.add(x.name) : openRows.delete(x.name) } }, h('summary', { 'data-k': 'n:' + x.name }, line(x, x)), x.subs.map(p => line(p, x, true)))));
};
// ---- storage, machine, values
const unfolded = new Set(), picked = new Map();
// One colour for each way, in the curves and the forecast lines.
const WAY_COLS = ['var(--line1)', 'var(--needs)', 'var(--warn)'];
const storage = () => {
  const list = D.disks.filter(d => d.all);
  const full = [...list].sort((a, b) => b.used / b.all - a.used / a.all)[0];
  $('sh').textContent = full ? tr`${nice(full.id)} is the fullest, ${Math.round(full.used / full.all * 100)} %` : tr('No disk can be read');
  const far = n => n > 3650 ? '> ' + num(3650) : num(n);
  // The days until full, or that there is no date and why.
  const forecast = d => {
    if (!d.trend) return tr('forecast after two days of data');
    const [per_day, days] = d.trend, [least, most] = d.range;
    const rate = (per_day < 0 ? '−' : '+') + size(Math.abs(per_day));
    const basis = tr`${rate} a day, from ${num(days)} days of data` + (days < 7 ? ', ' + tr('still rough') : '');
    if (d.full_in === null) return tr('not growing') + ' (' + basis + ')' + (least !== null ? ', ' + tr`at the earliest full in ${far(least)} days` : '');
    const range = least !== null && most !== null && least < most ? ' ' + tr`(between ${far(least)} and ${far(most)})` : least !== null && least < d.full_in ? ' ' + tr`(at the earliest in ${far(least)} days)` : '';
    const [limit, until] = d.limit, mark = until > 0 ? ', ' + tr`${num(limit)} % full in about ${far(until)} days` : '';
    return tr`full in about ${far(d.full_in)} days` + range + mark + ', ' + basis;
  };
  // The forecast (V-617) and Theil-Sen beside it: what they are, and how
  // close each came when the past is replayed.
  const WAYS = { average: 'Average', theilsen: 'Theil-Sen' };
  // While the ways are compared, the chart shows each of them.
  const fold = (key, cls, head, ...inside) => h('details', { class: cls, open: unfolded.has(key), on: { toggle: e => { if (e.target.open === unfolded.has(key)) return; e.target.open ? unfolded.add(key) : unfolded.delete(key); if (cls === 'ways') storage() } } }, h('summary', { 'data-k': key, title: cls === 'whatis' ? tr('What is this?') : null }, head), ...inside);
  // One column per way: two fit beside each other on a phone. The first is
  // the forecast, the other is for comparison.
  const compare = d => {
    const { all } = d.ways, open = picked.get(d.id) ?? 0;
    const span = n => n === null ? '–' : tr`${far(n)} days`, signed = n => (n < 0 ? '−' : '+') + size(Math.abs(n));
    const rows = [['Full in', w => w.days === null && w.per_day < 0 ? tr('never') : span(w.days)], ['At least', w => span(w.at_least)], ['A day', w => signed(w.per_day)], ['Typical month', w => w.typical === null ? '–' : signed(w.typical)], ['Missed by', w => w.missed === null ? '–' : size(w.missed)], ['Held', w => w.inside === null ? '–' : num(w.inside) + ' %']];
    const cell = (tag, i, ...x) => h(tag, { class: i === 0 ? 'used' : 'aside' }, ...x);
    const head = (w, i) => cell('th', i, h('button', { class: 'pickway', 'data-k': 'way:' + d.id + i, 'aria-pressed': String(i === open), on: { click: () => { picked.set(d.id, i); storage() } } }, tr(WAYS[w.method])), i === 0 && h('small', {}, tr('in use')));
    const [week, month] = all[0].judged;
    return [h('table', { class: 'byway' }, h('tr', {}, h('th'), all.map(head)), rows.map(([name, of]) => h('tr', {}, h('td', {}, tr(name)), all.map((w, i) => cell('td', i, of(w)))))),
      h('p', { class: 'dim' }, tr`Judged so far: ${num(week)} forecasts for 7 days and ${num(month)} for 30 days.`), missed(d), services(d, open)];
  };
  // How the miss of each way moved as more nights could be judged.
  const missed = d => {
    const lines = d.ways.course || [], most = Math.max(1, ...lines.flat().map(x => x[1])), times = lines.flat().map(x => x[0]);
    const from = Math.min(...times), to = Math.max(...times);
    if (!(to > from)) return h('p', { class: 'dim' }, tr('How far each way misses is shown from the second judged night on.'));
    const X = t => 4 + (t - from) / (to - from) * 292, Y = v => 66 - v / most * 52, COLS = WAY_COLS;
    return h('figure', { class: 'course' }, h('figcaption', { class: 'dim' }, tr`"Missed by", night by night, from ${num(Math.max(...lines.map(l => l.length)))} judged nights; lower is better`),
      s('svg', { viewBox: '0 0 300 84', role: 'img', 'aria-label': tr('Missed by') }, s('text', { x: 0, y: 11 }, size(most)), lines.map((l, i) => s('path', { d: 'M' + l.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: COLS[i], 'stroke-width': 2 })), s('text', { x: 0, y: 82 }, date(from)), s('text', { x: 300, y: 82, 'text-anchor': 'end' }, date(to))),
      h('p', { class: 'legend' }, d.ways.all.map((w, i) => h('span', {}, h('i', { css: { background: COLS[i] } }), document.createTextNode(tr(WAYS[w.method]))))));
  };
  // Who adds it, by the way tapped above; what belongs to no service is the rest.
  const services = (d, way) => {
    if (!d.services?.length) return null;
    const total = d.nights?.[way] ?? d.ways.all[way].per_day, list = d.services.map(([id, by]) => [nice(id), by[way]]).filter(x => Math.abs(x[1]) >= 1e5).sort((a, b) => b[1] - a[1]);
    const rest = total - list.reduce((a, x) => a + x[1], 0), rate = v => (v < 0 ? '−' : '+') + size(Math.abs(v));
    return h('table', {}, h('caption', {}, tr`Per service, by ${tr(WAYS[d.ways.all[way].method])}`), h('tr', {}, ['Service', 'A day', 'Share'].map(x => h('th', {}, tr(x)))),
      [...list, [tr('Rest'), rest]].sort((a, b) => b[1] - a[1]).map(([name, by]) => h('tr', {}, h('td', {}, name), h('td', {}, rate(by)), h('td', {}, total > 0 && by >= 0 ? num(Math.min(100, by / total * 100)) + ' %' : '–'))));
  };
  const ways = d => d.ways && [
    fold('what:' + d.id, 'whatis', '?',
      h('p', {}, h('b', {}, tr('Average')), ' ', tr('Everything that was added, divided by the time that passed. 30 GB more in 30 days are 1 GB a day. Newer days count more.')),
      h('p', {}, tr('"At least": the coming days are drawn at random from the measured ones, a thousand times over, and in 9 of 10 cases the disk lasts this long. "Typical month" is the middle one of these: rare large uploads hardly show in it.')),
      h('p', {}, tr('Everything counts: what was deleted is taken from what was added.')),
      h('p', { class: 'dim' }, h('b', {}, tr('Theil-Sen')), ' ', tr('For comparison only, never used: the pace between every two nights a week or more apart, and of all these the middle one. Single jumps hardly move it, but growth that comes rarely can look like a jump to it, then it says too little.'))),
    fold('ways:' + d.id, 'ways', tr('Compare the ways'), compare(d),
      h('p', { class: 'dim' }, tr('"Missed by": how far off the replayed forecasts for 7 and 30 days were, on average. "Held": how often the disk did not grow more than in the worst case of 10.'))),
  ];
  put('disks', list.map(d => h('div', {}, h('h3', {}, nice(d.id)), h('p', { class: 'dim' }, tr`${size(d.used)} of ${size(d.all)}` + (d.told ? ' (' + tr`as of ${date(d.told)}` + ')' : '') + ', ' + forecast(d) + (d.inodes != null && d.inodes > 0 ? ', ' + tr`${num(d.inodes)} % of the files used` : '')), ways(d), s('svg', { class: 'chart', 'data-d': d.id, role: 'img', 'aria-label': tr`Use of ${nice(d.id)}` }))));
  for (const c of document.querySelectorAll('.chart')) {
    const id = c.dataset.d, p = (D.growth[GROW[id]] || []).map(x => [x[0], x[1] / 10]), w = c.clientWidth || 320, H = 220;
    if (p.length < 2) { c.replaceChildren(s('text', { x: 0, y: 20 }, 'The first line needs two nights.')); continue }
    // V-663: the line ends with what is used now, not with what the last night saw.
    const bytes = (D.growth[GROW[id]] || []).map(x => x[2]), d = D.disks.find(x => x.id === id);
    if (id !== 'pi-disk' && d?.all && D.at > p.at(-1)[0]) { p.push([D.at, d.used / d.all * 100]); bytes.push(d.used) }
    const t0 = p[0][0], span = Math.max(p.at(-1)[0] - t0, 30 * 86400), t1 = p.at(-1)[0] + span * .4, lo = Math.max(0, Math.floor(Math.min(...p.map(x => x[1])) / 10) * 10 - 10), X = t => 38 + (t - t0) / (t1 - t0) * (w - 44), Y = v => H - 28 - (v - lo) / (100 - lo) * (H - 44), e = p.at(-1), left = fullIn(id);
    // Where the line of a forecast ends at the right edge.
    const reach = n => n === null ? null : Math.min(100, e[1] + (100 - e[1]) * span * .4 / 86400 / Math.max(1, n));
    const all = unfolded.has('ways:' + id) && d?.ways?.all, shown = all ? picked.get(id) ?? 0 : null;
    const v1 = reach(all ? all[shown].days : left);
    // A reset forecast (V-660): what lies before is shown, but does not count.
    const from = d?.since > t0 ? Math.min(d.since, t1) : null;
    const before = from === null ? [] : [s('rect', { x: 38, y: 16, width: X(from) - 38, height: H - 44, fill: 'var(--rule)', 'fill-opacity': .35 }), s('path', { d: `M${X(from)} 16V${H - 28}`, stroke: 'var(--foam)', 'stroke-dasharray': '2 3' }), s('text', { x: X(from) + (X(from) < w / 2 ? 4 : -4), y: 28, 'text-anchor': X(from) < w / 2 ? 'start' : 'end' }, tr('forecast from here'))];
    const ahead_ = (to, col, width, opacity) => to === null ? [] : [s('path', { d: `M${X(e[0])} ${Y(e[1])}L${X(t1)} ${Y(to)}`, stroke: col, 'stroke-width': width, 'stroke-opacity': opacity, 'stroke-dasharray': '3 6', 'stroke-linecap': 'round', fill: 'none' })];
    const forecasts = all ? all.flatMap((w_, i) => ahead_(reach(w_.days), WAY_COLS[i], i === shown ? 3 : 1.5, i === shown ? 1 : .6)) : ahead_(v1, 'var(--line1)', 2, 1);
    c.onpointermove = c.onpointerdown = c.onpointerleave = null;
    c.replaceChildren(...before, ...[lo, (lo + 100) / 2, 100].flatMap(v => [s('path', { d: `M38 ${Y(v)}H${w}`, stroke: v === 100 ? 'var(--bad)' : 'var(--rule)' }), s('text', { x: 0, y: Y(v) + 4 }, Math.round(v) + '')]), s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: 'var(--line1)', 'stroke-width': 2.5 }), ...forecasts, s('circle', { cx: X(e[0]), cy: Y(e[1]), r: 5, fill: 'var(--foam)' }), ...(X(e[0]) > 110 ? [s('text', { x: 38, y: H - 6 }, date(t0))] : []), s('text', { x: X(e[0]), y: H - 6, 'text-anchor': X(e[0]) > 110 ? 'middle' : 'start' }, 'today'));
    // Under the pointer or finger: the day and how full, measured or forecast.
    const mark = s('path', { class: 'cursor' }), said = s('text', { x: w, y: 12, 'text-anchor': 'end' });
    c.append(mark, said);
    c.onpointerleave = ev => { if (ev.pointerType === 'mouse') { mark.setAttribute('d', ''); said.textContent = '' } };
    c.onpointermove = c.onpointerdown = ev => {
      const m = c.getScreenCTM(); if (!m) return;
      const t = t0 + (Math.max(38, Math.min(w - 6, (ev.clientX - m.e) / m.a)) - 38) / (w - 44) * (t1 - t0);
      const ahead = v1 !== null && t > e[0];
      const i = p.reduce((best, q, n) => Math.abs(q[0] - t) < Math.abs(p[best][0] - t) ? n : best, 0);
      const at = ahead ? t : p[i][0], v = ahead ? e[1] + (v1 - e[1]) * (t - e[0]) / (t1 - e[0]) : p[i][1];
      mark.setAttribute('d', `M${X(at)} 16V${H - 28}`);
      said.textContent = `${date(at)} · ${Math.round(v)} %` + (ahead ? ' · ' + tr('forecast') : ' · ' + size(bytes[i]));
    };
  }
};
// ---- since the beginning
const area = (id, p, col, show, bar) => {
  const c = $(id), w = c.clientWidth, H = c.clientHeight; if (!w) return;
  if (p.length < 2) { c.replaceChildren(s('text', { x: 0, y: 20 }, 'The first line needs two days.')); return }
  const t0 = p[0][0], t1 = p.at(-1)[0], hi = Math.max(...p.map(x => x[3] ?? x[1])) || 1, X = t => 4 + (t - t0) / (t1 - t0) * (w - 8), Y = v => H - 22 - v / hi * (H - 44), wide = Math.max(1, (w - 8) / p.length - 1.5);
  c.replaceChildren(...[p[0][3] !== undefined && s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[3]).toFixed(1)).join('L') + 'L' + [...p].reverse().map(x => X(x[0]).toFixed(1) + ' ' + Y(x[2]).toFixed(1)).join('L') + 'Z', fill: col, opacity: .18 }),
    ...(bar ? p.map(x => s('rect', { x: Math.min(w - wide, Math.max(0, X(x[0]) - wide / 2)), y: Y(x[1]), width: wide, height: H - 22 - Y(x[1]), rx: Math.min(2, wide / 3), fill: col }, s('title', {}, `${date(x[0])}: ${show(x[1])}`))) : [s('path', { d: 'M' + p.map(x => X(x[0]).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: col, 'stroke-width': 2 })]),
    s('text', { x: 0, y: 14 }, tr`highest ${show(hi)}`), s('text', { x: 0, y: H - 4 }, date(t0)), s('text', { x: w, y: H - 4, 'text-anchor': 'end' }, date(t1))].filter(Boolean));
  if (bar) return;
  // Under the pointer: the moment and its value.
  const short = t1 - t0 < 172800, mark = s('path', { class: 'cursor' }), said = s('text', { x: w, y: 14, 'text-anchor': 'end' });
  c.append(mark, said);
  c.onpointermove = c.onpointerdown = e => {
    const m = c.getScreenCTM(), at = t0 + ((e.clientX - m.e) / m.a - 4) / (w - 8) * (t1 - t0), x = p.reduce((best, q) => Math.abs(q[0] - at) < Math.abs(best[0] - at) ? q : best);
    mark.setAttribute('d', `M${X(x[0])} 20V${H - 22}`); said.textContent = `${short ? stamp(x[0]) : date(x[0])} · ${show(x[1])}`;
  };
};
// V-675: a day's average rate times its seconds; today only as far as it is.
let movedMonths = false;
const moved = () => {
  const SPLIT = ['net.internet.in', 'net.internet.out', 'net.home.in', 'net.home.out'];
  const line = key => long_.lines[key] || [], when = t => { const day = new Date(t * 1000); return movedMonths ? Date.UTC(day.getUTCFullYear(), day.getUTCMonth()) / 1000 : t };
  // V-729: the day the counting began is a part of a day only: it has the sum.
  const first = line('net.internet.in')[0]?.[0] ?? Infinity, by = new Map(), split = new Set(line('net.internet.in').map(x => x[0]).filter(t => t > first));
  for (const [at, key] of ['net.in', 'net.out', ...SPLIT].entries()) for (const [t, avg] of line(key)) {
    if (at > 1 && !split.has(t)) continue;
    const row = by.get(when(t)) || { sums: [0, 0, 0, 0, 0, 0], whole: true }; row.sums[at] += avg * Math.min(86400, Math.max(0, long_.at - t)); by.set(when(t), row);
    if (!at && !split.has(t)) row.whole = false;
  }
  const name = t => new Date(t * 1000).toLocaleDateString(loc === 'de-DE' ? loc : 'en-GB', movedMonths ? { month: 'long', year: 'numeric', timeZone: 'UTC' } : { day: 'numeric', month: 'short', timeZone: 'UTC' });
  put('movedby', [['Days', false], ['Months', true]].map(([x, m]) => h('button', { 'data-months': String(m), 'data-k': 'mv:' + x, 'aria-pressed': String(movedMonths === m) }, x)));
  const cell = x => h('td', {}, size(x));
  put('moved', [...by].sort((a, b) => b[0] - a[0]).slice(0, movedMonths ? 120 : 31).map(([t, r]) => h('tr', {}, h('td', {}, name(t)),
    r.whole ? r.sums.slice(2).map(cell) : h('td', { colspan: '4', class: 'dim' }, tr`Not counted apart: received ${size(r.sums[0])} · sent out ${size(r.sums[1])}`))));
};
document.getElementById('movedwrap').addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b || !long_) return;
  movedMonths = b.dataset.months === 'true'; moved();
});
const months = () => {
  if (!long_) return;
  if (view === 'traffic') {
    const mine = long_.days.filter(d => (!hide || !d[2]) && AX.shows(d[1]) && (!svc || d[1] === svc)), by = new Map(); for (const d of mine) by.set(d[0], (by.get(d[0]) || 0) + d[3]);
    put('lts', ['', ...new Set(long_.days.map(d => d[1]).filter(AX.shows))].map(x => h('button', { 'data-svc': x, 'data-k': 'l:' + x, 'aria-pressed': String(svc === x) }, x ? nice(x) : 'All')));
    $('ltcap').textContent = tr`${num(sum(mine, d => d[3]))} requests so far. Nothing is deleted, old days are packed; all data together take ${size(long_.bytes)}.`;
    area('ltc', [...by].sort((a, b) => a[0] - b[0]), 'var(--traffic)', num, true);
    moved();
  }
};
const history_ = async () => { if (long_ && Date.now() / 1000 - long_.at < 1000) { months(); return long_ } try { const r = await fetch('long.json', { cache: 'no-store', redirect: 'error' }); if (r.ok) { long_ = await r.json(); months() } } catch { /* the next visit asks again */ } return long_ };
const system = () => {
  // AXIOM itself first.
  put('versions', h('li', {}, h('span', {}, h('b', {}, 'AXIOM')), h('span', { class: 'dim' }, D.axiom)), D.versions.length ? [...D.versions].sort((a, b) => b.new - a.new).map(v => h('li', {}, h('span', {}, h('b', {}, v.name)), h('span', { class: v.new ? 'new' : 'dim' }, v.running || 'unknown', v.new && ' → ' + v.latest, v.new && v.notes && [' ', h('a', { href: v.notes, rel: 'noopener noreferrer', target: '_blank' }, 'notes')]))) : h('li', {}, 'No software is watched.'));
};
// On a phone a row of these tables is a card: every value says what it is (V-732).
const labelled = id => { const names = [...$(id).parentNode.tHead.rows[0].cells].map(c => c.textContent); for (const row of $(id).rows) [...row.cells].forEach((c, i) => { c.dataset.l = names[i] }) };
// ---- the services
const services = () => {
  const now = Object.fromEntries(D.measured.now), falls = (id, kind) => sum(D.server.falls.filter(f => f[1] === id && f[2] === kind), f => f[4]);
  const list = N.filter(n => n.containers && !n.inner).sort((a, b) => (stateNow(a) === 'up') - (stateNow(b) === 'up') || nice(a.id).localeCompare(nice(b.id)));
  $('seh').textContent = tr`${num(list.length)} services`;
  put('selist', list.map(n => {
    const names = n.containers.map(c => c.name), update = D.versions.filter(v => v.new && names.includes(v.name)), restarts = falls(n.id, 'restart'), memory = falls(n.id, 'memory');
    return h('tr', {}, h('td', {}, symbol(n), ' ', h('a', { href: '#services/' + n.id, 'data-k': 'sv:' + n.id }, nice(n.id))), h('td', {}, h('span', { class: 'state', css: { '--s': `var(${STATE[stateNow(n)][0]})` } }, h('i'), STATE[stateNow(n)][1])),
      h('td', { class: now['cpu:' + n.id] === undefined ? 'nil' : '' }, now['cpu:' + n.id] === undefined ? '–' : ofAll(now['cpu:' + n.id])), h('td', { class: now['mem:' + n.id] === undefined ? 'nil' : '' }, now['mem:' + n.id] === undefined ? '–' : ram(now['mem:' + n.id])),
      h('td', { class: restarts ? 'new' : 'dim nil' }, num(restarts)), h('td', { class: memory ? 'new' : 'dim nil' }, num(memory)), h('td', { class: update.length ? '' : 'nil' }, update.length ? document.createTextNode(update.map(v => `${v.name} → ${v.latest}`).join(', ')) : '–'));
  }));
  labelled('selist');
};

// ---- together
const keep = (k, v) => { try { localStorage.setItem(k, v) } catch { /* only for this visit */ } };
const VIEWS = ['live', 'resources', 'services', 'traffic', 'storage', 'backup', 'security', 'system'];
// Addresses of earlier versions, which old messages still hold.
const OLD = { machine: 'system', night: 'backup', trouble: 'system', events: 'system', axiom: 'system', measured: 'resources' };
// Only what is seen is drawn: hidden parts have no size.
const paintView = () => { if (view === 'live') { drawMap(); panel(); conclusions() } if (view === 'services') services(); if (view === 'traffic') { traffic(); history_() } if (view === 'backup') nights(); if (view === 'storage') storage(); if (view === 'system') system(); for (const f of [...(extra[view] || []), ...(extra['*'] || [])]) f(D, view) };
// On a phone the pages hide behind the name of the open one (V-433).
const pages = open => { document.querySelector('header').classList.toggle('open', open); $('navbtn').setAttribute('aria-expanded', String(open)) };
$('navbtn').addEventListener('click', () => pages(!document.querySelector('header').classList.contains('open')));
document.querySelector('nav').addEventListener('click', e => { if (e.target.closest('a')) pages(false) });
addEventListener('keydown', e => { if (e.key === 'Escape') pages(false) });
// The page that opens without one in the address (V-434): one for all devices,
// this browser keeps a copy to open it before the data is there.
for (const a of document.querySelectorAll('nav a')) $('start').append(h('option', { value: a.hash.slice(1) }, a.textContent));
try { $('start').value = localStorage.getItem('axiom-start') || 'live' } catch { $('start').value = 'live' }
// What was chosen here and AXIOM has not taken over yet.
let chosenStart = null;
$('start').addEventListener('change', e => {
  chosenStart = e.target.value; keep('axiom-start', chosenStart);
  if (D?.gate) fetch('/gate/wish', { method: 'POST', body: JSON.stringify({ what: 'startpage', key: chosenStart }), redirect: 'error', cache: 'no-store' }).catch(() => { /* kept here only */ });
});
const startPage = () => {
  if (D.start === chosenStart) chosenStart = null;
  if (D.start && !chosenStart) { $('start').value = D.start; keep('axiom-start', D.start) }
};
const show = () => {
  const was = view;
  // #live/nextcloud opens the overview with this service.
  const [asked, id] = location.hash.slice(1).split('/'), v = OLD[asked] || asked || $('start').value; view = VIEWS.includes(v) ? v : 'live'; if (was !== view) again();
  for (const e of document.querySelectorAll('[data-v]')) e.hidden = e.dataset.v !== view;
  for (const a of document.querySelectorAll('nav a')) if (a.hash === '#' + view) { a.setAttribute('aria-current', 'page'); $('navbtn').textContent = a.textContent; pages(false); a.scrollIntoView({ block: 'nearest', inline: 'nearest' }) } else a.removeAttribute('aria-current');
  if (D) { if (id && N.some(n => n.id === id)) sel = id; headline(); paintView() }
};
const go = (v, stay) => { if (view !== v) { history.pushState(null, '', '#' + v); show() } if (!stay) scrollTo(0, 0) };
addEventListener('hashchange', () => { show(); scrollTo(0, 0) });
addEventListener('popstate', show);
const render = () => { startPage(); shape(); nights(); show() };
try { hide = localStorage.getItem('axiom-hide') === '1'; cockpit = localStorage.getItem('axiom-cockpit') === '1' } catch { /* no storage */ }
document.addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b || !D) return; const d = b.dataset;
  if (d.n) (b.closest('#map') && !b.matches('.head') ? tap : pick)(d.n); else if (d.t) tool(d.t); else if (d.go) pick(d.go, true); else if (d.svc !== undefined) { svc = d.svc; months() } else if (d.y) { layer = d.y; paint() }
  else if (d.w) { if (d.w === 'clear') F = {}; else if (d.w === 'cockpit') { cockpit = !cockpit; keep('axiom-cockpit', cockpit ? '1' : ''); if (!cockpit) { if (F.s === 'cockpit') F = {}; if (svc === 'cockpit') svc = '' } for (const f of extra.cockpit || []) f(); history_() } else if (d.w === 'hide') { hide = !hide; keep('axiom-hide', hide ? '1' : ''); if (hide && F.src === 'server') F = {} } else win = d.w; traffic() }
  else if (d.f) { const i = d.f.indexOf(':'), k = d.f.slice(0, i), v = d.f.slice(i + 1); F = { ...F, [k]: F[k] === v ? '' : v, ip: '' }; traffic() }
  else if (d.ip) { F = { src: 'scanner', ip: d.ip }; win = 'day'; traffic(); $('tail').scrollIntoView({ block: 'center' }) }
  else if (d.c !== undefined) { const r = runs.slice(-30)[d.c]; choose(r.start); document.querySelectorAll('#strip .sel').forEach(x => x.classList.remove('sel')); document.querySelectorAll(`#strip [data-c="${d.c}"]`).forEach(x => x.classList.add('sel')); $('cell').textContent = `${date(r.start)}, ${clock(r.start)} – ${clock(r.end)}: ` + r.steps.map(x => x.status ? tr`${stepName(x)} failed (exit ${x.status})` : `${stepName(x)} ${long(x.end - x.start)}`).join(', ') + '.' }
});
document.addEventListener('fullscreenchange', () => { if (D) { tools(); scene?.restyle(); scene?.remeasure() } });
const tool = k => {
  if (k === 'in' || k === 'out') scene.zoom(k === 'in' ? .8 : 1.25); else if (k === 'home') scene.reset();
  else if (document.fullscreenElement) document.exitFullscreen(); else $('stage').requestFullscreen();
};
let wide = 0; const ro = new ResizeObserver(() => { if (D && innerWidth !== wide) { wide = innerWidth; paintView() } }); ro.observe(document.body);
document.fonts.ready.then(() => D && wires());

let lost = 0;
let visible = Date.now();
// V-570: opened after a pause, the new data is asked for until it is there.
const FRESH = 75;
let waiting = 0;
const hurry = () => {
  let left = 120;
  clearInterval(waiting);
  waiting = setInterval(() => { if (!D || document.hidden || lost > 2 || Date.now() / 1000 - D.at <= FRESH || --left < 0) { clearInterval(waiting); waiting = 0; age() } else load() }, 1000);
  age();
};
// V-629: says at once that the page is looked at, before the data is here.
const wake = () => { if (kept('axiom-gate') === '1' && !document.hidden) AX.looking() };
const age = () => {
  // Just opened, the data may be some minutes old: the new one is on its way.
  if (!D) return; const old = Date.now() / 1000 - D.at, due = old > (D.gate ? 660 : 240) || old > 240 && Date.now() - visible > 90000, busy = waiting && old > FRESH && lost <= 2, e = $('age'); e.className = busy ? 'busy' : due || lost > 2 ? 'late' : '';
  if (lost > 2) e.replaceChildren(tr('No connection, or locked'), h('button', { on: { click: () => location.reload() } }, 'Load again'));
  else e.textContent = busy ? (matchMedia('(max-width:640px)').matches ? tr`${long(old)} old` : tr`Loading new data (${long(old)} old)`) : due ? tr`Data stands still since ${clock(D.at)}` : AX.streaming && old <= 240 ? tr('Live') : tr`As of ${clock(D.at)}`;
  uptime(!busy && (due || lost > 2)); $('up').classList.toggle('still', !!busy);
};
// Since when the server runs, on every page; not while the data is old.
const uptime = old => {
  const e = $('up'); e.hidden = old || !D.boot; if (e.hidden) return;
  const min = Math.max(0, Math.floor((Date.now() / 1000 - D.boot) / 60)), h_ = Math.floor(min / 60), days = Math.floor(h_ / 24);
  // Always the two largest units: days and hours, hours and minutes, minutes.
  e.textContent = days ? tr`up ${days} d ${h_ % 24} h` : h_ ? tr`up ${h_} h ${min % 60} min` : tr`up ${min} min`;
  e.title = tr`Running since ${date(D.boot)}, ${clock(D.boot)} (${days} days, ${h_ % 24} hours)`;
};
// One look at a time: every second is faster than a slow line.
let asking_ = null;
const load = () => asking_ ||= fetchData().finally(() => { asking_ = null });
const fetchData = async () => {
  try {
    const r = await fetch('data.json', { cache: 'no-store', redirect: 'error' }); if (!r.ok) throw new Error(r.status);
    const next = await r.json(); lost = 0;
    if (D && (next.format !== FORMAT || next.axiom !== D.axiom)) return location.reload();
    // V-536: AXIOM makes the page every minute only while one is looked at.
    if (next.gate) keep('axiom-gate', '1');
    if (next.gate && !document.hidden) AX.looking();
    if (!D || next.at !== D.at) { const first = !D; D = next; $('ver').textContent = 'AXIOM ' + D.axiom; count(AX.fresh || []); $('lock').hidden = !D.gate; if (D.source) { $('source').href = D.source; $('source').hidden = false; $('source').textContent = tr`Source code of AXIOM ${D.axiom}` } render(); if (first) scrollTo({ top: 0, behavior: 'instant' }) }
  } catch (e) { lost++; if (!D) { $('headline').textContent = tr('The data cannot be read'); $('subline').textContent = tr('Does the job web run? See sudo axiom schedule web on the server.') } if (e instanceof TypeError === false) console.error(e) }
  age();
};
wake(); load().then(hurry); setInterval(() => document.hidden || load(), 15000); setInterval(age, 5000);
document.addEventListener('visibilitychange', () => { if (!document.hidden) { visible = Date.now(); if (again() && D) drawMap(); wake(); load().then(hurry) } });
}
