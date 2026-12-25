// Disturbances and updates (V-347): a calendar of what the monitor reported,
// every cause with what followed from it, and the updates of every night with
// what failed within a day after them.
'use strict';
{
const { h, put, $, tr, num, date, stamp, long, sum, nice } = AX.ui;
const raw = x => document.createTextNode(x);
const text = (id, x) => { const e = $(id); if (e.textContent !== x) e.textContent = x };
const DAY = 86400;
const KINDS = { container: 'Container', stack: 'Stack', http: 'Web address', tls: 'Certificate', mount: 'Mount', disk: 'Disk', inodes: 'Inodes', raid: 'RAID', health: 'Health', backup: 'Backup', borgcheck: 'Check of the backup', service: 'System service', job: 'Job', log: 'Log', res: 'Load', docker: 'Docker', run: 'Nightly run', offsite: 'Second copy', pi: 'Pi', systemd: 'systemd', trend: 'Trend', restarts: 'Starts again and again:', oom: 'Out of memory:' };
const WHOLE = { 'docker:daemon': 'Docker does not answer', 'run:missed': 'Nightly run missed', 'res:memory': 'Memory is short', 'res:load': 'High load', 'systemd:failed': 'Failed system services', 'job:nightly': 'The nightly run failed', 'offsite:pull': 'The second copy is old', 'ports:open': 'An open port nobody wants' };
const name = key => { const i = key.indexOf(':'), k = key.slice(0, i); return AX.tech ? key : WHOLE[key] ? tr(WHOLE[key]) : KINDS[k] ? `${tr(KINDS[k])} ${key.slice(i + 1)}` : key };
const lasts = (r, now) => (r[2] ?? now) - r[1];
const opened = new Set();
let day = null, all = false, more = false;

// ---- calendar
const start = t => { const d = new Date(t * 1000); return new Date(d.getFullYear(), d.getMonth(), d.getDate()) };
const calendar = (D, own) => {
  const T = D.trouble, today = start(D.at), weeks = innerWidth < 700 ? 13 : 26, back = (today.getDay() + 6) % 7 + (weeks - 1) * 7, cells = [];
  for (let i = back; i >= 0; i--) {
    const a = new Date(today.getFullYear(), today.getMonth(), today.getDate() - i), b = new Date(a.getFullYear(), a.getMonth(), a.getDate() + 1), from = a / 1000, to = b / 1000;
    if ((back - i) % 7 === 0) { const end = new Date(a.getFullYear(), a.getMonth(), a.getDate() + 6); cells.push(h('i', { 'aria-hidden': 'true' }, end.getDate() <= 7 ? raw(end.toLocaleDateString(AX.loc, { month: 'short' })) : '')) }
    const hit = own.filter(r => r[1] < to && (r[2] ?? D.at) >= from), secs = sum(hit, r => Math.min(r[2] ?? D.at, to) - Math.max(r[1], from)), known = T.from && to > T.from;
    const level = !hit.length ? known ? '' : 'none' : secs < 900 ? 'l1' : secs < 7200 ? 'l2' : 'l3';
    const say = `${date(from)}: ` + (hit.length ? tr`${num(hit.length)} disturbed, ${long(secs)}` : known ? tr('nothing') : tr('not recorded'));
    cells.push(h('button', { class: level + (day === from ? ' sel' : ''), 'data-day': from, 'data-k': 'day:' + from, title: say, 'aria-label': say, 'aria-pressed': String(day === from), disabled: !hit.length && '' }));
  }
  put('tcal', cells);
};

// ---- the list
const list = (D, own) => {
  const L = D.trouble.list, to = day && new Date(new Date(day * 1000).getFullYear(), new Date(day * 1000).getMonth(), new Date(day * 1000).getDate() + 1) / 1000;
  const shown = day ? own.filter(r => r[1] < to && (r[2] ?? D.at) >= day) : own, nodes = AX.ui.nodes();
  text('tlh', day ? tr`Disturbances on ${date(day)}` : tr('Every disturbance'));
  $('tall').hidden = !day; $('tmore').hidden = all || shown.length <= 15;
  put('tlist', shown.length ? shown.slice(0, all ? 600 : 15).map(r => {
    const i = L.indexOf(r), then = [...new Set(L.filter(x => x[4] === i).map(x => name(x[0])))], node = nodes.find(n => n.id === r[5]);
    return h('li', {}, h('time', {}, stamp(r[1])), h('span', { class: 'grow' }, h('b', {}, raw(name(r[0]))), h('small', {}, raw(r[3])), then.length > 0 && h('small', {}, raw(tr`Followed from it: ${then.join(', ')}`)), node && h('button', { 'data-go': r[5], 'data-k': 'tr:' + r[0] + r[1] }, tr`Show ${nice(r[5])}`)), h('span', { class: r[2] ? 'dim' : 'new' }, r[2] ? long(lasts(r, D.at)) : tr`open for ${long(lasts(r, D.at))}`));
  }) : h('li', {}, 'Nothing was disturbed since the recording began.'));
};

// ---- updates
const UNIT = { container: ['One container', c => tr`${c} containers`], package: ['One package', c => tr`${c} packages`], program: ['One program', c => tr`${c} programs`] };
const updates = D => {
  const T = D.trouble, U = T.updates, L = T.list;
  $('umore').hidden = more || U.length <= 10;
  put('ulist', U.length ? U.slice(0, more ? 200 : 10).map(u => {
    const of = k => u.items.filter(x => x[0] === k), nc = of('nextcloud').at(-1);
    const head = [...Object.entries(UNIT).map(([k, [one, many]]) => { const n = of(k).length; return n === 1 ? tr(one) : n ? many(num(n)) : '' }), nc && `Nextcloud ${nc[3]}`].filter(Boolean).join(', ');
    const same = r => r[5] && u.items.some(x => x[4] === r[5]);
    // Recorded only since the monitor's findings are kept.
    const known = T.from && u.at >= T.from;
    return h('li', {}, h('time', {}, date(u.at)), h('span', { class: 'grow' }, h('b', {}, head),
      u.after.length ? u.after.map(i => h('small', { class: same(L[i]) ? 'new' : '' }, raw(tr`${long(Math.max(0, L[i][1] - u.at))} later: ${name(L[i][0])}, ${L[i][2] ? long(lasts(L[i], D.at)) : tr('still open')}` + (same(L[i]) ? ', ' + tr('the same service') : '')))) : h('small', {}, known ? D.at - u.at < DAY ? 'Nothing failed since then.' : 'Nothing failed in the 24 hours after it.' : 'Whether something failed after it was not recorded yet.'),
      h('details', { 'data-up': u.at, open: opened.has(u.at) && '' }, h('summary', { 'data-k': 'up:' + u.at }, 'What changed'), h('ul', { class: 'plain' }, u.items.map(([k, n, a, b]) => h('li', {}, raw(`${k === 'nextcloud' ? 'Nextcloud' : n}${a && b ? ` ${a} → ${b}` : b ? ` ${b}` : ''}`)))))));
  }) : h('li', {}, 'No update in 90 days.'));
};

const draw = D => {
  const T = D.trouble, own = T.list.filter(r => r[4] === null), open = own.filter(r => !r[2]), month = own.filter(r => (r[2] ?? D.at) > D.at - 30 * DAY);
  text('trh', open.length === 1 ? tr('One disturbance is open') : open.length ? tr`${num(open.length)} disturbances are open` : tr('Nothing is disturbed'));
  text('tcap', T.from ? tr`What the monitor reported, recorded since ${date(T.from).replace(/\.$/, '')}. The stronger the colour of a day, the longer something was disturbed.` : '');
  put('trfacts', [[num(month.length), 'in 30 days'], month.length > 0 && [long(Math.max(...month.map(r => lasts(r, D.at)))), 'the longest']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  calendar(D, own); list(D, own); updates(D);
};
const again = () => draw(AX.ui.data());
document.addEventListener('click', e => { const b = e.target.closest?.('[data-day]'); if (b) { const d = +b.dataset.day; day = day === d ? null : d; again() } });
// The page is drawn anew every minute; what was opened stays open.
document.addEventListener('toggle', e => { const t = +e.target.dataset?.up; if (t) e.target.open ? opened.add(t) : opened.delete(t) }, true);
$('tall').onclick = () => { day = null; again() };
$('tmore').onclick = () => { all = true; again() };
$('umore').onclick = () => { more = true; again() };
AX.on('events', draw);
}
