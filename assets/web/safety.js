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

// ---- CrowdSec
const WHYS = { 'ssh-bf': 'guessed SSH passwords', 'ssh-slow-bf': 'guessed SSH passwords slowly', 'http-probing': 'tried many paths', 'http-crawl-non_statics': 'read the pages like a robot', 'http-sensitive-files': 'looked for secret files', 'http-bad-user-agent': 'a known bad program', 'http-path-traversal-probing': 'tried to leave the web folder', 'http-cve-probing': 'tried known holes', 'iptables-scan-multi_ports': 'scanned the ports' };
const why = x => { const k = x.split('/').pop(); return !AX.tech && WHYS[k] ? tr(WHYS[k]) : x };
const crowd = S => {
  const B = S.bans, n = sum(S.banned, x => x[2]);
  text('ch', !B ? tr('CrowdSec does not answer') : B.length === 1 ? tr('One address is blocked') : tr`${num(B.length)} addresses are blocked`);
  text('ccap', B ? tr`${num(n)} decisions of its own in 30 days. The shared list of the community is not counted.` : tr('Without the program cscli on the server there is nothing to show.'));
};
// ---- what CrowdSec noticed (V-681): [address, country, network, alerts,
// events, first, last, blocked until, [[reason, count]], paths, programs, names]
let by = 'reason';
const open = new Set();
const noticed = S => {
  const L = S.noticed || [];
  $('csw').hidden = !S.noticed;
  text('cscap', L.length ? tr`${num(L.length)} addresses in 30 days, the latest first.` : tr('Nothing noticed in 30 days.'));
  const counts = new Map(), add = (key, n) => key && counts.set(key, (counts.get(key) || 0) + n);
  for (const a of L) { if (by === 'reason') for (const [r, n] of a[8]) add(why(r), n); else add(by === 'country' ? from(a[1]) : a[2], 1) }
  put('csby', [['reason', 'Reason'], ['country', 'Country'], ['network', 'Network']].map(([k, x]) => h('button', { 'data-csby': k, 'data-k': 'cs:' + k, 'aria-pressed': String(by === k) }, x)));
  put('cssum', [...counts].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([key, n]) => h('li', {}, h('span', {}, raw(key)), h('b', {}, num(n)))));
  const line = (name, list) => list.length > 0 && h('p', {}, h('small', {}, tr(name) + ': '), h('small', {}, raw(list.join(', '))));
  // Every address once (V-703): the blocked ones in the open list, the rest
  // in the fold below.
  const bans = new Map((S.bans || []).map(b => [b[0], b])), known = new Map(L.map(a => [a[0], a]));
  const row = (ip, a, ban) => {
    const c = a ? a[1] : ban[6], reasons = a ? a[8].map(r => why(r[0])).join(', ') : why(ban[1]), until = ban ? ban[3] : 0;
    const fold = h('details', { 'data-cs': ip }, h('summary', {}, h('b', {}, raw(ip)), raw(' ' + [from(c), reasons].filter(Boolean).join(', ')), ban && h('span', { class: 'new' }, ' ' + tr`until ${stamp(until)}`)),
      a ? [h('p', {}, h('small', {}, (a[5] < a[6] ? tr`first ${stamp(a[5])}, last ${stamp(a[6])}` : stamp(a[6])) + '. ' + tr`${num(a[4])} requests, reported ${num(a[3])} times.`)), line('Network', a[2] ? [a[2]] : []), line('Asked for', a[9]), line('Names', a[11]), line('Program', a[10])] : h('p', {}, h('small', {}, tr`since ${stamp(ban[2])}, until ${stamp(until)}`)),
      ban && lift('unban', ip, ip));
    fold.open = open.has(ip);
    return h('li', {}, fold);
  };
  put('clist', [...bans.values()].slice(0, 50).map(b => row(b[0], known.get(b[0]), b)));
  put('cslist', L.filter(a => !bans.has(a[0])).slice(0, 100).map(a => row(a[0], a)));
};
document.addEventListener('toggle', e => { const ip = e.target.dataset?.cs; if (ip) e.target.open ? open.add(ip) : open.delete(ip) }, true);
document.addEventListener('click', e => { const b = e.target.closest?.('[data-csby]'); if (b) { by = b.dataset.csby; noticed(AX.ui.data().safety) } });
// Lifts a block; wish.js asks back and sends it.
const lift = (what, key, name) => AX.ui.data().gate && h('button', { 'data-act': what, 'data-key': key, 'data-name': name, 'data-k': what + ':' + key }, tr('Unblock'));

// ---- Nextcloud's count of failed tries (V-681): [address, tries, country]
const cloud = S => {
  const L = S.nextcloud; $('ncw').hidden = !L?.length; if (!L?.length) return;
  put('nclist', L.map(([ip, n, c]) => h('li', {}, h('span', {}, h('b', {}, raw(ip)), h('small', {}, from(c))), h('small', {}, tr`${num(n)} tries`), lift('ncreset', ip, ip))));
};

// ---- blocks of the login service (V-684): [kind, id, who, expires, source, reason, country]
const blocks = S => {
  const L = S.blocked; $('auw').hidden = !L; if (!L) return;
  text('auh', L.length === 1 ? tr('The login service blocks one') : tr`The login service blocks ${num(L.length)}`);
  put('aulist', L.map(([kind, id, who, expires, source, reason, c]) => h('li', {}, h('span', {}, h('b', {}, raw(who)), h('small', {}, raw([tr(kind === 'ip' ? 'Address' : 'User'), kind === 'ip' && from(c), reason || source].filter(Boolean).join(', ')))), h('small', {}, expires === 'never' ? tr('for good') : tr`until ${expires}`), lift('unblock', kind + ':' + id, who))));
};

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

AX.on('security', D => { const S = D.safety; ports(S); crowd(S); noticed(S); blocks(S); cloud(S); ssh(S); service(S); browsers(); ask() });
}
