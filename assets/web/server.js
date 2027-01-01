// The server (V-344): containers that fell over, the last system start step
// by step, open packages, power of the processor.
'use strict';
{
const { h, put, $, num, fix, date, stamp, long, tr, sum, middle, nice } = AX.ui;
const text = x => document.createTextNode(x), go = id => AX.ui.nodes().some(n => n.id === id) ? h('button', { 'data-go': id, 'data-k': 'se:' + id }, nice(id)) : h('b', {}, nice(id));
const watt = v => fix(v, v < 100 ? 1 : 0) + ' W';

const falls = D => {
  const S = D.server, by = new Map(); for (const f of S.falls) (by.get(f[0]) || by.set(f[0], []).get(f[0])).push(f);
  const list = [...by].map(([name, l]) => ({ name, stack: l[0][1], day: Math.max(...l.map(f => f[3])), last: Math.max(...l.map(f => f[6])), l })).sort((a, b) => b.day - a.day || b.last - a.last), bad = list.filter(x => x.day >= 3);
  $('fah').textContent = bad.length ? tr`${bad[0].name} falls over again and again` : list.length ? list.length === 1 ? tr`${list[0].name} fell over in the last 30 days` : tr`${num(list.length)} containers fell over in the last 30 days` : tr('No container fell over');
  $('facap').textContent = tr('Started again by Docker because it had ended, or a process ended by the kernel because the memory was used up. Updates and the backup do not count.') + (S.since && D.at - S.since < 30 * 86400 ? ' ' + tr`Watched since ${date(S.since)}.` : '');
  put('falist', list.map(x => h('li', {}, h('span', {}, h('b', {}, text(x.name)), h('small', {}, x.l.map(f => (f[2] === 'memory' ? tr`Out of memory: ${num(f[3])} in 24 hours, ${num(f[4])} in 7 days, ${num(f[5])} in 30 days` : tr`Started again: ${num(f[3])} in 24 hours, ${num(f[4])} in 7 days, ${num(f[5])} in 30 days`)).map((t, i) => [i > 0 && h('br'), text(t)]))), h('span', { class: x.day >= 3 ? 'lost' : 'dim' }, stamp(x.last)))));
};

const start = D => {
  const B = D.server.boot, all = B && [...B.services].sort((a, b) => a[1] - b[1] || (a[2] ?? 0) - (b[2] ?? 0)); $('bootw').hidden = !B || (!all.length && !B.phases.length); if ($('bootw').hidden) return;
  const before = B.phases.filter(p => /firmware|loader/.test(p[0])), own = B.phases.filter(p => !/firmware|loader/.test(p[0])); let t = 0;
  const steps = own.map(([name, ms]) => { const from = t; t += ms / 1000; return [name === 'userspace' ? tr('System services') : name === 'kernel' ? tr('Kernel') : text(name).data, from, t, null] });
  const rows = [...steps, ...all.map(([id, a, b]) => [null, a, b, id])], end = Math.max(1, ...rows.map(r => r[2] ?? r[1])), done = Math.max(0, ...all.map(r => r[2] ?? r[1])), usual = B.earlier.map(e => e[1]);
  $('boh').textContent = all.length ? all.every(r => r[2] !== null) ? tr`After the last start all services were back in ${long(done)}` : tr`After the last start the services started within ${long(done)}` : tr('The last system start');
  $('bocap').textContent = [tr`${stamp(B.at) || date(B.at)}.`, before.length && tr`Before it the board needed ${long(sum(before, p => p[1]) / 1000)}.`, usual.length > 1 && tr`Usual are ${long(middle(usual))}.`, all.length && tr('A bar goes from the start of the first container to the minute in which all were ready.')].filter(Boolean).join(' ');
  put('bolist', rows.map(([name, a, b, id]) => h('li', {}, id ? go(id) : h('span', { class: 'dim' }, text(name)), h('div', { class: 'track' }, h('i', { css: { left: a / end * 100 + '%', width: Math.max(.6, ((b ?? a) - a) / end * 100) + '%', background: id ? 'var(--traffic)' : 'var(--gone)' } })), h('span', {}, id && b === null ? [long(a), h('small', {}, 'start only')] : long(b ?? a)))));
};

const HOW = { planned: 'planned by AXIOM', ordered: 'shut down properly, not by AXIOM', unexpected: 'unexpected: crash or power cut', '': 'not known' };
const starts = D => {
  const list = D.server.starts || []; $('rsh').hidden = $('rslist').hidden = !list.length;
  put('rslist', ...list.map(([at, how]) => h('li', {}, h('span', {}, stamp(at) || date(at)), h('span', { class: how === 'unexpected' ? 'late' : 'dim' }, tr(HOW[how])))));
};

const packages = D => {
  const P = D.server.packages, wait = D.server.pending; $('pkgs').hidden = !P; if (!P) return;
  const open = P.open || [], safe = open.filter(p => p[3]).length;
  $('pkh').textContent = !P.open ? tr('The open packages are not known') : !open.length ? tr('All packages are up to date') : (open.length === 1 ? tr('1 package is open') : tr`${num(open.length)} packages are open`) + (safe ? ', ' + tr`${num(safe)} for security` : '');
  $('pkcap').textContent = [P.open ? '' : tr('apt gave no usable answer. The nightly report says more.'), P.lists && tr`apt fetched its lists ${long(D.at - P.lists)} ago.`, open.length && tr('The next night installs them.'), (wait.length || D.restart) && tr('Packages that need a restart are installed:') + ' ' + (wait.slice(0, 8).join(', ') || tr('not named')) + '.'].filter(Boolean).join(' ');
  put('pklist', [...open].sort((a, b) => b[3] - a[3] || a[0].localeCompare(b[0])).slice(0, 60).map(p => h('li', {}, h('span', {}, h('b', {}, text(p[0])), (p[3] || p[4]) && h('small', {}, [p[3] && tr('Security'), p[4] && tr('Docker, needs all services stopped')].filter(Boolean).join(', '))), h('span', { class: p[3] ? 'new' : 'dim' }, text((p[1] || tr('new')) + ' → ' + p[2])))));
};

const units = D => {
  const all = D.units || []; $('svcw').hidden = !all.length; if (!all.length) return;
  const failed = all.filter(u => u[1] === 'failed'), up = all.filter(u => u[1] === 'failed' || u[2] === 'running'), off = all.filter(u => !up.includes(u));
  const row = u => h('li', {}, h('span', {}, h('b', {}, text(u[0].replace(/^axiom-job-(.+?)(?:-\d+)+$/, '$1'))), h('small', {}, text(u[3]))), h('span', { class: u[1] === 'failed' ? 'lost' : 'dim' }, u[1] === 'failed' ? '✕ ' + tr('failed') : text(u[2])));
  $('svch').textContent = failed.length ? tr`${num(failed.length)} system services have failed` : tr`${num(up.length)} system services run`;
  put('svclist', up.map(row));
  $('svcrest').hidden = !off.length; $('svcrest').firstElementChild.textContent = tr`${num(off.length)} services do not run`;
  put('svcoff', off.map(row));
};

const power = D => {
  const M = D.measured, now = Object.fromEntries(M.now), key = now['power.board'] === undefined ? 'power.cpu' : 'power.board', p = M.series.filter(x => x[0] === key).map(x => [M.start + x[1] * M.bin, x[2]]).sort((a, b) => a[0] - b[0]);
  $('power').hidden = now[key] === undefined && !p.length; if ($('power').hidden) return;
  const mean = p.length ? sum(p, x => x[1]) / p.length : now[key];
  $('poh').textContent = watt(now[key] ?? mean);
  put('pofacts', [[watt(mean), 'on average in 24 hours'], [fix(mean * .024, 2) + ' kWh', 'a day'], [num(mean * 8.766) + ' kWh', 'a year at this rate'], now['power.ram'] !== undefined && [watt(now['power.ram']), 'the RAM']].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  AX.ui.area('poc', p, 'var(--backup)', watt);
  // Folded, the chart has no width: it is drawn when it is opened.
  $('powfold').ontoggle = () => AX.ui.area('poc', p, 'var(--backup)', watt);
};

AX.on('services', falls);
AX.on('system', D => { start(D); starts(D); packages(D); units(D) });
AX.on('resources', power);
}
