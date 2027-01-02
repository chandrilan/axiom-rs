// The copies (V-345, V-786): per archive original, Borg and Pi with their
// ages, what the last night added and how long reading it back would take;
// below, how long each service was away and what it holds.
'use strict';
{
const { h, put, $, num, size, date, stamp, long, tr, sum, middle, nice } = AX.ui;
// Until a full check has measured the repository.
const GUESS = 1e8, OLD = 172800;
const name = s => s.stack ? nice(s.stack) : s.name === 'rest' ? tr('Everything else') : s.name ? nice(s.name) : tr('Everything');
const signed = (d, f) => d === 0 ? '±0' : (d < 0 ? '−' : '+') + f(Math.abs(d));
// A night from its first to its last step; what comes back after a restart belongs to it.
const windows = D => { const m = new Map(); for (const [run, , , a, b] of D.nights) { const w = m.get(run) || m.set(run, [a, b]).get(run); w[0] = Math.min(w[0], a); w[1] = Math.max(w[1], b) } return [...m.values()].sort((a, b) => a[0] - b[0]).slice(-14) };
AX.on('backup', D => {
  const B = D.backups, list = B.services; $('copies').hidden = !list.length; if (!list.length) return;
  const nights = windows(D), last = nights.at(-1) || [D.at - 86400, D.at];
  // I-13: what a restart of the night stopped is told apart from the backup.
  const boots = D.nights.filter(n => n[1] === 'reboot').map(n => n[3]);
  const gone = (id, [a, b], restart = false) => { const boot = boots.find(t => t >= a && t <= b) ?? Infinity; return sum(B.away.filter(x => x[0] === id && x[1] >= a - 60 && x[1] <= b + 3600 && (x[1] >= boot) === restart), x => x[2] - x[1]) };
  const [rate, measured] = B.speed || [GUESS, null], packed = a => { const n = a.nights.at(-1); return n ? n[2] ?? n[1] : null };
  // V-786: the copies are shown per archive, as that is what is written and
  // read back. A service with an archive of its own (AIO) has its block; all
  // others share one.
  const own = list.filter(s => s.nights.length), members = list.filter(s => !s.nights.length);
  const newest = values => Math.max(0, ...values.filter(Boolean)) || null;
  const shared = (members.length || B.night.length) && { nights: B.night, members, borg: newest([B.night.at(-1)?.[0], ...members.map(s => s.borg)]), pi: newest(members.map(s => s.pi)) };
  const archives = [shared, ...own].filter(Boolean);
  const all = sum(archives, a => packed(a) || 0), known = archives.filter(a => packed(a) !== null).length;
  const none = list.filter(s => !s.borg), old = list.filter(s => s.borg && D.at - s.borg > OLD).sort((a, b) => a.borg - b.borg), open = D.copy.at ? list.filter(s => s.borg && !s.pi) : [];
  const hollow = list.find(s => s.empty?.length);
  $('coh').textContent = hollow ? tr`${name(hollow)}: ${hollow.empty.join(', ')} is empty or missing, so it does not count as backed up` : none.length ? tr`${name(none[0])} was never backed up` : old.length ? tr`The backup of ${name(old[0])} is ${long(D.at - old[0].borg)} old` : open.length ? tr`${name(open[0])} is not in the second copy yet` : D.copy.at ? tr`All ${num(list.length)} lie in both copies` : tr`All ${num(list.length)} are in the backup`;
  const fresh = sum(archives, a => { const n = a.nights.at(-1); return n && n[0] > D.at - OLD ? n[3] || 0 : 0 });
  put('cofacts', [known > 0 && [long(all / rate), 'to read everything back'], known > 0 && [size(fresh), 'new in the last night']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  const F = B.fetch;
  $('cofetch').textContent = F?.moved ? [tr`The last fetch of the Pi moved ${size(F.moved)}: ${size(Math.min(F.new, F.moved))} of it is new data of the backups.`,
    F.moved - F.new > 1e8 && tr`The rest, ${size(F.moved - F.new)}, is not new: probably mostly data that "compact" wrote into new files, and the indexes Borg writes anew.`,
    F.net !== null && (F.net < 0 ? tr`The repository shrank by ${size(-F.net)} in that time.` : tr`The repository grew by ${size(F.net)} in that time.`)].filter(Boolean).join(' ') : '';
  $('conote').textContent = !known ? tr('Sizes and times come with the next backup.') : (measured ? tr`Reading back is estimated at ${size(rate)} per second, as fast as the full check of ${date(measured)} read the repository.` : tr`Reading back is estimated at ${size(rate)} per second, an assumption until the first full check measures it.`) + ' ' + tr('Installing the system and starting the services come on top.');
  const node = s => s.stack && AX.ui.nodes().find(n => n.id === s.stack), down = s => { const n = node(s); return n && AX.ui.state(n) === 'down' };
  const title = (s, text) => node(s) ? h('button', { 'data-go': s.stack, 'data-k': 'co:' + s.stack }, text) : h('span', {}, text);
  const step = (t, what) => h('span', { class: t ? D.at - t > OLD ? 'old' : '' : 'none', title: t && stamp(t) }, h('i'), what, h('b', {}, t ? long(D.at - t) : tr('none yet')), t && h('small', {}, stamp(t)));
  // Only a service that differs from its archive says so.
  const odd = s => s.empty?.length ? tr('empty') : !s.borg ? tr('none yet') : D.at - s.borg > OLD ? tr`${long(D.at - s.borg)} old` : D.copy.at && !s.pi ? tr('not in the second copy') : down(s) ? tr('stopped') : '';
  const figure = (label, value, note) => h('div', {}, h('dt', {}, label), h('dd', {}, value, note && h('small', {}, note)));
  put('coarch', archives.map(a => {
    const [was, now] = [a.nights.at(-2), a.nights.at(-1)], services = a.members?.filter(s => s.name && s.name !== 'rest');
    const stopped = !a.members && down(a);
    return h('article', {},
      h('h3', {}, a.members ? own.length ? tr('The server') : tr('Everything') : title(a, name(a))),
      h('p', {}, !a.members ? tr('An archive of its own') : services.length ? tr`The system and ${num(services.length)} services in one archive` : tr('The system in one archive')),
      h('div', { class: 'chain' }, h('div', {}, h('span', { class: stopped ? 'old' : '' }, h('i'), 'Original', h('b', {}, stopped ? 'stopped' : 'now')), step(a.borg, 'Borg'), step(a.pi, 'Pi'))),
      now && h('dl', {},
        figure(tr('Size'), size(now[1])),
        figure(tr('New'), size(now[3]), tr('stored in addition, compressed')),
        was && figure(tr('Since the night before'), signed(now[1] - was[1], size), now[4] !== null && was[4] !== null && tr`${signed(now[4] - was[4], num)} files`),
        figure(tr('Read back'), long(packed(a) / rate))),
      services?.length > 0 && h('ul', {}, services.map(s => h('li', { class: odd(s) ? 'old' : '' }, title(s, name(s)), odd(s) && h('small', {}, odd(s))))));
  }));
  // What the night cost each service, and what it holds.
  const rows = list.filter(s => s.stack).map(s => {
    const usual = nights.slice(0, -1).map(w => gone(s.stack, w)).filter(Boolean);
    return { s, away: gone(s.stack, last), boot: gone(s.stack, last, true), usual: usual.length > 2 ? middle(usual) : 0, disk: D.space?.services.find(x => x.id === s.stack)?.bytes };
  }).sort((a, b) => b.away - a.away || (b.disk || 0) - (a.disk || 0));
  const most = Math.max(1, ...rows.flatMap(r => [r.away, r.usual])), part = x => x / most * 100 + '%';
  $('coaway').hidden = !rows.some(r => r.away || r.usual);
  put('colist', rows.map(r => h('li', { class: r.usual && r.away > 2 * r.usual && r.away - r.usual > 60 ? 'long' : '' },
    title(r.s, name(r.s)),
    h('span', { class: 'track' }, r.away > 0 && h('i', { css: { width: part(r.away) } }), r.usual > 0 && h('u', { css: { left: part(r.usual) } })),
    h('b', {}, r.away ? long(r.away) : '–', r.usual > 0 && h('small', {}, tr`usual ${long(r.usual)}`), r.boot > 0 && h('small', {}, tr`restart ${long(r.boot)} more`)),
    h('span', {}, r.disk ? size(r.disk) : '', r.disk ? h('small', {}, tr('on disk')) : ''))));
});
}
