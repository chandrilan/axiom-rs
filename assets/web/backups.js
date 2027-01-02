// Every service and its copies (V-345): original, Borg, Pi with their ages,
// what the last night added, how long a service was away, and how long
// reading everything back would take.
'use strict';
{
const { h, put, $, num, size, date, stamp, long, tr, sum, middle, nice } = AX.ui;
// Until a full check has measured the repository.
const GUESS = 1e8, OLD = 172800;
const name = s => s.stack ? nice(s.stack) : s.name === 'night' && !('pi' in s) ? tr(s.others ? 'All others together' : 'All together') : s.name === 'rest' ? tr('Everything else') : s.name ? nice(s.name) : tr('Everything');
const signed = (d, f) => d === 0 ? '±0' : (d < 0 ? '−' : '+') + f(Math.abs(d));
// A night from its first to its last step; what comes back after a restart belongs to it.
const windows = D => { const m = new Map(); for (const [run, , , a, b] of D.nights) { const w = m.get(run) || m.set(run, [a, b]).get(run); w[0] = Math.min(w[0], a); w[1] = Math.max(w[1], b) } return [...m.values()].sort((a, b) => a[0] - b[0]).slice(-14) };
AX.on('backup', D => {
  const B = D.backups, list = B.services; $('copies').hidden = !list.length; if (!list.length) return;
  const nights = windows(D), last = nights.at(-1) || [D.at - 86400, D.at];
  const gone = (id, [a, b]) => sum(B.away.filter(x => x[0] === id && x[1] >= a - 60 && x[1] <= b + 3600), x => x[2] - x[1]);
  const [rate, measured] = B.speed || [GUESS, null], packed = s => { const n = s.nights.at(-1); return n ? n[2] ?? n[1] : null };
  // One archive holds all services: its sizes are a line of their own.
  // I-6: a service with an archive of its own (AIO) is not in that line.
  const own = list.filter(s => s.nights.length), night = B.night?.length ? { name: 'night', nights: B.night, borg: B.night.at(-1)[0], others: own.length > 0 } : null, sized = night ? [night, ...list] : list;
  const all = sum(sized, s => packed(s) || 0), known = sized.filter(s => packed(s) !== null).length;
  const none = list.filter(s => !s.borg), old = list.filter(s => s.borg && D.at - s.borg > OLD).sort((a, b) => a.borg - b.borg), open = D.copy.at ? list.filter(s => s.borg && !s.pi) : [];
  const hollow = list.find(s => s.empty?.length);
  $('coh').textContent = hollow ? tr`${name(hollow)}: ${hollow.empty.join(', ')} is empty or missing, so it does not count as backed up` : none.length ? tr`${name(none[0])} was never backed up` : old.length ? tr`The backup of ${name(old[0])} is ${long(D.at - old[0].borg)} old` : open.length ? tr`${name(open[0])} is not in the second copy yet` : D.copy.at ? tr`All ${num(list.length)} lie in both copies` : tr`All ${num(list.length)} are in the backup`;
  const fresh = sum(sized, s => { const n = s.nights.at(-1); return n && n[0] > D.at - OLD ? n[3] || 0 : 0 });
  put('cofacts', [known > 0 && [long(all / rate), 'to read everything back'], known > 0 && [size(fresh), 'new in the last night']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  const F = B.fetch;
  $('cofetch').textContent = F?.moved ? [tr`The last fetch of the Pi moved ${size(F.moved)}: ${size(Math.min(F.new, F.moved))} of it is new data of the backups.`,
    F.moved > F.new && tr`The rest, ${size(F.moved - F.new)}, is not new: probably mostly data that "compact" wrote into new files, and the indexes Borg writes anew.`,
    F.net !== null && (F.net < 0 ? tr`The repository shrank by ${size(-F.net)} in that time.` : tr`The repository grew by ${size(F.net)} in that time.`)].filter(Boolean).join(' ') : '';
  $('conote').textContent = !known ? tr('Sizes and times come with the next backup.') : (measured ? tr`Reading back is estimated at ${size(rate)} per second, as fast as the full check of ${date(measured)} read the repository.` : tr`Reading back is estimated at ${size(rate)} per second, an assumption until the first full check measures it.`) + ' ' + tr('Installing the system and starting the services come on top.') + (night ? ' ' + (own.length ? tr`Sizes are known per archive, not per service: ${own.map(name).join(', ')} has its own, all other services share one.` : tr('Sizes are known per archive, not per service: all services share one.')) : '');
  const step = (t, what) => h('span', { class: t ? D.at - t > OLD ? 'old' : '' : 'none', title: t && stamp(t) }, h('i'), what, h('b', {}, t ? long(D.at - t) : tr('none yet')));
  const rows = [...(night ? [night] : []), ...[...list].sort((a, b) => !!a.borg - !!b.borg || (packed(b) || 0) - (packed(a) || 0))].map(s => {
    const [was, now] = [s.nights.at(-2), s.nights.at(-1)], id = s.stack, away = id ? gone(id, last) : 0, usual = id ? nights.slice(0, -1).map(w => gone(id, w)).filter(Boolean) : [];
    const node = id && AX.ui.nodes().find(n => n.id === id);
    return h('tr', {}, h('td', {}, node ? h('button', { 'data-go': id, 'data-k': 'co:' + id }, name(s)) : name(s)),
      h('td', { class: 'chain' }, s !== night && h('div', {}, h('span', { class: node && AX.ui.state(node) === 'down' ? 'old' : '' }, h('i'), 'Original', h('b', {}, node && AX.ui.state(node) === 'down' ? 'stopped' : 'now')), step(s.borg, 'Borg'), step(s.pi, 'Pi'))),
      h('td', {}, now ? size(now[1]) : ''), h('td', {}, now ? size(now[3]) : ''),
      h('td', {}, was && now ? [signed(now[1] - was[1], size), now[4] !== null && was[4] !== null && h('small', {}, tr`${signed(now[4] - was[4], num)} files`)] : ''),
      h('td', {}, away ? long(away) : '–', usual.length > 2 && h('small', {}, tr`usual ${long(middle(usual))}`)),
      h('td', {}, now ? long((packed(s) || 0) / rate) : ''));
  });
  put('colist', rows);
});
}
