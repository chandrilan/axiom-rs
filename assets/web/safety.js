// Security (V-346): open ports seen from the Pi, unlocked browsers, blocked
// addresses, logins over SSH, and who changed something.
'use strict';
{
const { h, put, $, tr, num, date, clock, stamp, nice, sum, spark } = AX.ui;
const raw = x => document.createTextNode(x);
const text = (id, x) => { const e = $(id); if (e.textContent !== x) e.textContent = x };
const PORT = { 21: 'FTP', 22: 'SSH', 23: 'Telnet', 25: 'Mail', 53: 'DNS', 80: 'HTTP', 110: 'Mail (POP3)', 139: 'Windows shares', 143: 'Mail (IMAP)', 443: 'HTTPS', 445: 'Windows shares', 465: 'Mail', 587: 'Mail', 993: 'Mail (IMAP)', 1883: 'MQTT', 2375: 'Docker', 3306: 'MariaDB', 3389: 'Remote desktop', 5432: 'PostgreSQL', 5900: 'VNC', 6379: 'Redis', 8006: 'Proxmox', 8448: 'Matrix federation' };
let names = null;
const from = c => { if (!c) return ''; if (c === 'home') return tr('At home'); try { names ??= new Intl.DisplayNames([AX.lang], { type: 'region' }); return flag(c) + names.of(c) } catch { return c } };
// The flag of a country, made of the two letters of its code.
const flag = c => /^[A-Z]{2}$/.test(c) ? String.fromCodePoint(...[...c].map(x => 0x1f1a5 + x.charCodeAt(0))) + ' ' : '';
const place = (ip, c) => [ip, from(c)].filter(Boolean).join(', ');

// ---- ports
const ports = S => {
  const P = S.ports, W = S.wanted;
  if (!P) { text('ph', tr('Open ports')); text('pcap', tr('The Pi has not looked yet. It does so once a day, when there is nothing to fetch, and needs AXIOM 0.15.0.')); return put('plist') }
  const all = [...new Set([...(P.v4 || []), ...(P.v6 || []), ...(W || [])])].sort((a, b) => a - b), is = p => [P.v4?.includes(p) && 'IPv4', P.v6?.includes(p) && 'IPv6'].filter(Boolean);
  const open = all.filter(p => is(p).length), more = W ? open.filter(p => !W.includes(p)) : [];
  text('ph', !W ? tr`${num(open.length)} ports are open` : more.length === 1 ? tr('One open port is not wanted') : more.length ? tr`${num(more.length)} open ports are not wanted` : tr('Only wanted ports are open'));
  text('pcap', tr`Tried from the Pi, ${stamp(P.at)}: ${num(P.checked)} TCP ports, those the server listens on and well-known ones.` + (P.v6 ? '' : ' ' + tr('The Pi has no IPv6, so only IPv4 was tried.')) + (P.v4 ? '' : ' ' + tr('The Pi has no IPv4, so only IPv6 was tried.')) + (W ? '' : ' ' + tr('Which ones are wanted stands in web.ports of config.toml; nothing is set there yet.')));
  put('plist', all.map(p => { const on = is(p), bad = W && on.length && !W.includes(p); return h('li', {}, h('span', {}, h('b', {}, String(p)), h('small', {}, PORT[p] || '')), h('span', { class: bad ? 'new' : on.length ? '' : 'dim' }, !on.length ? tr('wanted, but closed') : [tr`open over ${on.join(', ')}`, W && tr(bad ? 'not wanted' : 'wanted')].filter(Boolean).join(', '))) }));
};

// ---- browsers
let list = null, sure = '';
const browsers = () => {
  text('bnote', !AX.ui.data()?.gate ? tr('The second lock is not in use.') : list ? '' : tr('The second lock does not answer.'));
  put('blist', (list || []).map(b => h('li', {}, h('span', {}, h('b', {}, b.name ? raw(b.name) : 'Browser'), b.here && ' ', b.here && h('span', { class: 'new' }, 'this one'), h('small', {}, [tr`${b.user}, since ${stamp(b.since)} with ${tr(b.passkey ? 'a passkey' : 'a code')}`, tr`last used about ${stamp(b.seen)}`, tr`open until ${date(b.until)}`].join(', '))),
    h('button', { 'data-lock': b.id, 'data-k': 'lock:' + b.id }, sure === b.id ? 'Really lock' : 'Lock'))));
};
const ask = async () => {
  if (!AX.ui.data()?.gate) return browsers();
  try { const r = await fetch('/gate/state', { cache: 'no-store', redirect: 'error' }); list = r.ok ? (await r.json()).browsers || null : null } catch { list = null }
  browsers();
};
document.addEventListener('click', async e => {
  const b = e.target.closest?.('[data-lock]'); if (!b) return; const id = b.dataset.lock;
  // The second click locks.
  if (sure !== id) { sure = id; return browsers() }
  sure = ''; b.disabled = true;
  try {
    const r = await fetch('/gate/lock', { method: 'POST', body: JSON.stringify({ id }), cache: 'no-store', redirect: 'error' });
    if (r.ok && list?.find(x => x.id === id)?.here) return location.replace('/gate/');
  } catch { /* the list shows whether it worked */ }
  ask();
});

// ---- blocked and noticed (V-706): one dense table of what CrowdSec, the login
// service and Nextcloud hold against somebody, the blocked ones first.
const WHYS = { 'ssh-bf': 'guessed SSH passwords', 'ssh-slow-bf': 'guessed SSH passwords slowly', 'http-probing': 'tried many paths', 'http-crawl-non_statics': 'read the pages like a robot', 'http-sensitive-files': 'looked for secret files', 'http-bad-user-agent': 'a known bad program', 'http-path-traversal-probing': 'tried to leave the web folder', 'http-cve-probing': 'tried known holes', 'iptables-scan-multi_ports': 'scanned the ports' };
const why = x => { const k = x.split('/').pop(); return !AX.tech && WHYS[k] ? tr(WHYS[k]) : k };
// Lifts a block; wish.js asks back and sends it.
const lift = (what, key, name) => AX.ui.data().gate && h('button', { 'data-act': what, 'data-key': key, 'data-name': name, 'data-k': what + ':' + key }, tr('Unblock'));
// One entry for each address or user. From S:
// bans [ip, why, since, until, kind, events, country]; noticed [ip, country,
// network, alerts, events, first, last, until, [[reason, count]], paths,
// programs, names]; blocked [kind, id, who, expires, source, reason, country];
// nextcloud [ip, tries, country].
const entries = S => {
  const all = new Map();
  const of = key => all.get(key) || all.set(key, { key, c: '', net: '', by: [], why: new Set(), n: 0, last: 0, more: [] }).get(key);
  for (const [ip, c, net, alerts, events, first, last, , reasons, paths, programs, hosts] of S.noticed || []) {
    const e = of(ip); Object.assign(e, { c, net, n: events, last });
    for (const [r] of reasons) e.why.add(why(r));
    e.more.push(['Asked for', paths.join('  ')], ['Names', hosts.join(', ')], ['Program', programs.join(', ')], ['Reported', tr`${num(alerts)} times, first ${stamp(first)}`]);
  }
  for (const [ip, reason, since, until, , events, c] of S.bans || []) {
    const e = of(ip); e.c ||= c; e.n ||= events; e.last ||= since; e.why.add(why(reason));
    e.by.push({ who: 'CrowdSec', since, until: stamp(until), act: ['unban', ip] });
  }
  for (const [kind, id, who, expires, source, reason, c] of S.blocked || []) {
    const e = of(who); e.c ||= kind === 'ip' ? c : ''; e.user = kind === 'user'; e.why.add(reason || source);
    e.by.push({ who: 'Login service', until: expires === 'never' ? tr('for good') : expires, act: ['unblock', kind + ':' + id] });
  }
  for (const [ip, tries, c] of S.nextcloud || []) {
    const e = of(ip); e.c ||= c; e.why.add(tr`${num(tries)} tries`);
    e.by.push({ who: 'Nextcloud', until: '', act: ['ncreset', ip] });
  }
  return [...all.values()].sort((a, b) => !a.by.length - !b.by.length || b.last - a.last);
};
// The city of an address, [English, German].
const town = (S, ip) => S.cities?.[ip]?.[AX.lang.startsWith('de') ? 1 : 0] || '';
let only = 'all', by = 'reason', every = false;
const open = new Set();
const HEAD = ['Address or user', 'From', 'Blocked by', 'Why', 'Requests', 'Last seen', 'Until', ''];
const locks = S => {
  const L = entries(S), blocked = L.filter(e => e.by.length);
  text('ch', blocked.length === 1 ? tr('One is blocked') : blocked.length ? tr`${num(blocked.length)} are blocked` : tr(S.bans ? 'Nobody is blocked' : 'Who is blocked is not known'));
  text('ccap', (S.bans ? '' : tr('CrowdSec does not answer') + '. ') + tr`${num(L.length)} noticed in 30 days. Tap an address for what it asked. The shared list of the community is not counted.`);
  put('csfilter', [['all', 'All'], ['blocked', 'Blocked']].map(([k, x]) => h('button', { 'data-only': k, 'data-k': 'on:' + k, 'aria-pressed': String(only === k) }, x)));
  const shown = only === 'blocked' ? blocked : L;
  put('cshead', h('tr', {}, HEAD.map(x => h('th', {}, x ? tr(x) : ''))));
  put('cslist', shown.length ? shown.slice(0, every ? 500 : 25).map(e => {
    const is = open.has(e.key), reasons = [...e.why].join(', ');
    return [h('tr', { class: e.by.length ? 'held' : '' },
      h('td', {}, e.more.length ? h('button', { 'data-cs': e.key, 'data-k': 'ip:' + e.key, 'aria-expanded': String(is) }, raw(e.key)) : raw(e.key), e.user && h('small', {}, ' ' + tr('User'))),
      h('td', {}, raw(from(e.c) + (town(S, e.key) ? ', ' + town(S, e.key) : '')), e.net && h('small', {}, raw(' ' + e.net))),
      h('td', {}, e.by.length ? e.by.map(b => h('div', {}, tr(b.who))) : '–'),
      h('td', { class: 'why', title: reasons }, raw(reasons)),
      h('td', {}, e.n ? num(e.n) : ''),
      h('td', {}, e.last ? stamp(e.last) : ''),
      h('td', {}, e.by.map(b => h('div', {}, b.until))),
      h('td', {}, e.by.map(b => h('div', {}, lift(b.act[0], b.act[1], e.key))))),
      is && h('tr', { class: 'more' }, h('td', { colspan: String(HEAD.length) }, e.more.filter(m => m[1]).map(([name, x]) => h('div', {}, h('small', {}, tr(name) + ': '), raw(x)))))];
  }) : h('tr', {}, h('td', { colspan: String(HEAD.length) }, tr('Nothing to show.'))));
  put('csall', shown.length > 25 && h('button', { class: 'rmore', 'data-every': '', 'data-k': 'csall' }, every ? tr('Fewer') : tr`All (${shown.length})`));
  const counts = new Map(), add = (key, n) => key && counts.set(key, (counts.get(key) || 0) + n);
  for (const a of S.noticed || []) { if (by === 'reason') for (const [r, n] of a[8]) add(why(r), n); else add(by === 'country' ? from(a[1]) : a[2], 1) }
  $('csw').hidden = !counts.size;
  put('csby', [['reason', 'Reason'], ['country', 'Country'], ['network', 'Network']].map(([k, x]) => h('button', { 'data-csby': k, 'data-k': 'cs:' + k, 'aria-pressed': String(by === k) }, x)));
  put('cssum', [...counts].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([key, n]) => h('li', {}, h('span', {}, raw(key)), h('b', {}, num(n)))));
};
$('security').addEventListener('click', e => {
  const b = e.target.closest?.('[data-cs],[data-csby],[data-only],[data-every]'); if (!b) return;
  const d = b.dataset;
  if (d.cs !== undefined) { if (!open.delete(d.cs)) open.add(d.cs) }
  else if (d.csby) by = d.csby; else if (d.only) { only = d.only; every = false } else every = !every;
  locks(AX.ui.data().safety);
});

// ---- SSH
const ssh = S => {
  const tries = sum(S.refused, x => x[1]), days = new Map(S.days.map(d => [d[0], d[1]])), t0 = Math.floor(AX.ui.data().at / 86400) * 86400, line = Array.from({ length: 31 }, (_, i) => days.get(t0 - (30 - i) * 86400) || 0);
  put('slist', S.logins.length ? S.logins.map(([user, ip, how, n, first, last, c]) => h('li', {}, h('span', {}, h('b', {}, raw(user)), h('small', {}, raw(place(ip, c)))), h('span', {}, h('b', {}, tr`${num(n)} ×`), h('small', {}, (n > 1 ? tr`first ${stamp(first)}, last ${stamp(last)}` : stamp(last)) + ', ' + tr(how === 'publickey' ? 'with a key' : how === 'password' ? 'with a password' : how))))) : h('li', {}, 'No login in 30 days.'));
  text('rcap', S.days.length ? tr`${num(sum(S.days, d => d[1]))} refused tries in 30 days. The names they tried are not kept.` : tr('No refused try in 30 days.'));
  put('rline', tries > 0 && spark(line, 300, 40, 'var(--backup)'));
  put('slrefused', S.refused.map(([ip, n, , last, c]) => h('li', {}, h('span', {}, h('b', {}, raw(ip)), h('small', {}, from(c))), h('span', {}, tr`${num(n)} tries`, h('small', {}, tr`last ${stamp(last)}`)))));
};

// ---- the login service (V-388): [time, right, user, how, address, country]
const HOW = { '1FA': 'with a password', Passkey: 'with a passkey', TOTP: 'with a code', WebAuthn: 'with a security key', Duo: 'with Duo', Password: 'with a password', Recovery: 'with a recovery code' };
const service = S => {
  const L = S.service; $('lsw').hidden = !L; if (!L) return;
  const wrong = sum(L.days, d => d[2]), days = new Map(L.days.map(d => [d[0], d[2]])), t0 = Math.floor(AX.ui.data().at / 86400) * 86400;
  text('lcap', tr`${num(sum(L.days, d => d[1]))} right and ${num(wrong)} wrong tries in 30 days.`);
  put('lline', wrong > 0 && spark(Array.from({ length: 31 }, (_, i) => days.get(t0 - (30 - i) * 86400) || 0), 300, 40, 'var(--backup)'));
  put('lslist', L.rows.length ? L.rows.map(([at, right, user, how, ip, c]) => h('li', {}, h('span', {}, h('b', {}, raw(user)), h('small', {}, raw(place(ip, c)))), h('span', { class: right ? '' : 'new' }, tr(right ? 'right' : 'wrong') + ' ' + tr(HOW[how] || how), h('small', {}, at ? stamp(at) : '')))) : h('li', {}, 'No try yet.'));
};

AX.on('security', D => { const S = D.safety; ports(S); locks(S); ssh(S); service(S); browsers(); ask() });
}
