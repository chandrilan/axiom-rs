// Resources (V-384): every curve of the server over one range, one cursor for
// all of them, and below what the containers or projects take of it.
'use strict';
{
const { h, s, put, $, num, fix, size, ram, clock, date, tr, sum, nice } = AX.ui;
const RANGES = [['m1', '1 min'], ['m10', '10 min'], ['m30', '30 min'], ['fine', '1 h, 5 s'], ['hour', '1 h'], ['day', '24 h'], ['week', '7 d'], ['month', '30 d'], ['quarter', '3 mo'], ['half', '6 mo'], ['year', '1 y'], ['all', 'All']];
const percent = v => fix(v, v < 10 ? 1 : 0) + ' %', rate = v => size(v) + '/s', degrees = v => fix(v, 0) + ' °C';
// What a container has: the unit, and the chart of the server it belongs on.
const KINDS = { cpu: ['Processor', percent, 'cpu'], mem: ['RAM', ram, 'mem'], swap: ['Swap', ram, 'swap'], io: ['Disk read and written', rate, 'disk'], net: ['Network', rate, 'net'], psi: ['Waiting', percent, 'psi'] };
// Chart: title, unit, lines of [key, name, colour].
const CHARTS = [
  ['req', 'Requests', v => num(Math.round(v)), [['req', 'Requests', '--traffic'], ['req.bad', 'Failed', '--bad']]],
  ['slow', 'Slowest 5 % of answers', v => num(Math.round(v)) + ' ms', [['req.slow', 'Slowest 5 % of answers', '--needs']]],
  ['cpu', 'Processor', percent, [['cpu', 'Processor', '--line1'], ['iowait', 'Waiting for disks', '--backup']], 100],
  ['psi', 'Time spent waiting', percent, [['psi.cpu', 'For the processor', '--line1'], ['psi.mem', 'For RAM', '--needs'], ['psi.io', 'For disks', '--backup']]],
  ['mem', 'RAM', ram, [['mem.used', 'Used', '--needs'], ['mem.cache', 'Files kept in RAM', '--line2']]],
  ['swap', 'Swap', ram, [['swap.used', 'Swap used', '--rose']]],
  ['load', 'Load', v => fix(v, 2), [['load', 'Load', '--line1']]],
  ['disk', 'Disk read and written', rate, [['disk.read', 'Read', '--traffic'], ['disk.write', 'Written', '--backup']]],
  ['busy', 'Busiest disk', percent, [['disk.busy', 'Busiest disk', '--line2']], 100],
  ['wait', 'Slowest disk, time for one read or write', v => fix(v, v < 10 ? 1 : 0) + ' ms', [['disk.wait', 'Slowest disk', '--rose']]],
  ['net', 'Network', rate, [['net.in', 'Received', '--line2'], ['net.out', 'Sent out', '--traffic']]],
  ['temp', 'Temperature', degrees, [['temp.cpu', 'Processor', '--bad'], ['temp.disk', 'Warmest disk', '--backup']]],
  ['sensors', 'All sensors', degrees, 'temp.'],
  ['fans', 'Fans', v => num(Math.round(v)) + ' rpm', 'fan.'],
];
// The short ranges, in values of five seconds.
const SHORT = { m1: 12, m10: 120, m30: 360, fine: 720 };
const COLUMNS = ['cpu', 'mem.used', 'swap.used', 'disk.read', 'disk.write', 'load'];
const keep = (k, v) => { try { localStorage.setItem(k, v) } catch { /* only for this visit */ } };
const kept = (k, list, other) => { try { const v = localStorage.getItem(k); return list.includes(v) ? v : other } catch { return other } };
let span = kept('axiom-range', RANGES.map(r => r[0]), 'hour'), kind = 'cpu', by = kept('axiom-by', ['container', 'project', 'process'], 'container'), stacked = kept('axiom-stacked', ['1'], '') === '1';
// How far back the dashed line can lie, in seconds.
const BEFORE = { hour: [[86400, 'One day before'], [604800, 'One week before']], day: [[86400, 'One day before'], [604800, 'One week before']], week: [[604800, 'One week before']] };
let against = 0, pick = 0, pointed = '', live = [], near = null, far = null, fine = null, chosen = '', cursor = null, drawn = [], loading = false, zoom = 1, centre = 1;
const colour = name => `hsl(${[...name].reduce((a, c) => (a * 31 + c.charCodeAt(0)) % 360, 7)} 55% 58%)`;

// The chosen range as { start, step, n, avg, max }.
const view = () => {
  if (SHORT[span]) { const v = seconds(SHORT[span]); return v && zoom > 1 ? window_(v) : v }
  const whole = span === 'hour' ? near?.hour : span === 'day' ? near?.day : span === 'week' ? far?.week : far?.days;
  if (!whole) return null;
  const length = Math.max(0, ...Object.values(whole.avg).map(x => x.length));
  const most = span === 'week' ? 168 : span === 'month' ? 30 : span === 'quarter' ? 91 : span === 'half' ? 182 : span === 'year' ? 365 : length;
  let from = Math.max(0, length - most), to = length;
  const picked = pick && periods()[pick - 1]; if (picked) [from, to] = [picked.from, picked.to];
  const cut = o => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, v.slice(from, to)]));
  const v = { start: whole.start + from * whole.step, step: whole.step, n: to - from, avg: cut(whole.avg), max: cut(whole.max) };
  if (span === 'day') requests(v);
  if (against && BEFORE[span]) compare(v, against);
  return zoom > 1 ? window_(v) : v;
};
// The last values of five seconds: from the file of the last minute, and from
// the stream of an unlocked browser.
const seconds = n => {
  if (!fine) return null;
  const step = 5, length = Math.max(0, ...Object.values(fine.avg).map(x => x.length));
  const end = Math.max(fine.start + length * step, ...live.map(r => r[0] - r[0] % step + step)), start = end - n * step;
  const avg = {}, max = {};
  COLUMNS.forEach((k, c) => {
    const a = Array(n).fill(null), m = Array(n).fill(null);
    for (let i = 0; i < n; i++) { const j = Math.floor((start + i * step - fine.start) / step); a[i] = fine.avg[k]?.[j] ?? null; m[i] = fine.max[k]?.[j] ?? null }
    for (const r of live) { const i = Math.floor((r[0] - start) / step); if (i >= 0 && i < n && r[c + 1] !== null) a[i] = m[i] = r[c + 1] }
    avg[k] = a; max[k] = m;
  });
  return { start, step, n, avg, max };
};
AX.second = row => {
  if (live.length && row[0] <= live.at(-1)[0]) return;
  live = [...live.slice(-719), row]; if (SHORT[span]) paint();
};
// The calendar months or years that have days, the present one first.
const periods = () => {
  const W = far?.days, found = []; if (!W || (span !== 'month' && span !== 'year')) return found;
  const length = Math.max(0, ...Object.values(W.avg).map(x => x.length));
  for (let i = 0; i < length; i++) {
    const day = new Date((W.start + i * W.step + 43200) * 1000);
    const name = span === 'year' ? String(day.getFullYear()) : day.toLocaleDateString(document.documentElement.lang || 'en', { month: 'long', year: 'numeric' });
    if (found[0]?.name === name) found[0].to = i + 1; else found.unshift({ name, from: i, to: i + 1 });
  }
  return found;
};
// The part of the range that is zoomed in on.
const window_ = v => {
  const n = Math.max(12, Math.ceil(v.n / zoom)), from = Math.max(0, Math.min(v.n - n, Math.round(centre * v.n - n / 2)));
  const cut = o => o && Object.fromEntries(Object.entries(o).map(([k, x]) => [k, x.slice(from, from + n)]));
  return { start: v.start + from * v.step, step: v.step, n: Math.min(n, v.n), avg: cut(v.avg), max: cut(v.max), before: cut(v.before) };
};
// Zooms about the cursor, or about the middle of what is shown.
const closer = by => {
  const v = view(); if (!v) return;
  const whole = v.start + (cursor ?? v.n / 2) * v.step;
  const next = Math.max(1, Math.min(64, zoom * by)), all = (() => { const z = zoom; zoom = 1; const x = view(); zoom = z; return x })();
  centre = (whole - all.start) / (all.n * all.step); zoom = next; cursor = null; paint();
};
// The values that are shown, as a file.
const save = () => {
  const v = view(); if (!v) return;
  const keys = Object.keys(v.avg).sort(), cell = x => x === null || x === undefined ? '' : String(x);
  const lines = [['time', ...keys].map(k => '"' + k.replaceAll('"', '""') + '"').join(',')];
  for (let i = 0; i < v.n; i++) lines.push([new Date((v.start + i * v.step) * 1000).toISOString(), ...keys.map(k => cell(v.avg[k][i]))].join(','));
  const a = h('a', { href: URL.createObjectURL(new Blob([lines.join('\n') + '\n'], { type: 'text/csv' })), download: `axiom-${span}.csv` });
  a.click(); setTimeout(() => URL.revokeObjectURL(a.href), 1000);
};
// The requests of the last day lie in the data of the page, not in the measurements.
const requests = v => {
  const T = AX.ui.data()?.traffic; if (!T) return;
  const n = Array(v.n).fill(null), bad = Array(v.n).fill(null), slow = Array(v.n).fill(null), at = t => Math.floor((t - v.start) / v.step);
  for (const b of T.bins) { const i = at(b[0]); if (i >= 0 && i < v.n) { n[i] = (n[i] || 0) + b[1]; bad[i] = (bad[i] || 0) + b[2] } }
  for (const [t, q] of Object.entries(T.slow)) { const i = at(+t); if (i >= 0 && i < v.n && q[1] !== null) slow[i] = Math.max(slow[i] || 0, q[1]) }
  Object.assign(v.avg, { req: n, 'req.bad': bad, 'req.slow': slow });
};
// The same hours one day or one week earlier, from the hours of two weeks.
const compare = (v, back) => {
  const W = far?.week; if (!W) return;
  v.before = Object.fromEntries(Object.entries(W.avg).map(([k, line]) => [k, Array.from({ length: v.n }, (_, i) => line[Math.floor((v.start + i * v.step - back - W.start) / W.step)] ?? null)]));
};
// What happened, as lines and bands over the curves.
const events = v => {
  const D = AX.ui.data(), T = D?.trouble, end = v.start + v.n * v.step, inside = (a, b) => b > v.start && a < end;
  return [
    ...(T?.list || []).filter(r => r[4] === null && inside(r[1], r[2] ?? D.at)).map(r => [r[1], r[2] ?? D.at, r[3], 'var(--bad)']),
    ...(T?.updates || []).filter(u => inside(u.at, u.at + 1)).map(u => [u.at, u.at, tr('Update'), 'var(--needs)']),
    ...(D?.server.falls || []).filter(f => inside(f[6], f[6] + 1)).map(f => [f[6], f[6], f[0] + ' ' + tr(f[2] === 'memory' ? 'ran out of memory' : 'was started again'), 'var(--warn)']),
  ];
};
// The work of the nights, shaded behind the curves of the short ranges.
const work = v => v.step > 3600 ? [] : (AX.ui.data()?.nights || []).filter(x => x[4] - x[3] >= 60 && x[4] > v.start && x[3] < v.start + v.n * v.step).map(x => [x[3], x[4], x[1]]);
const when = (v, i) => { const t = v.start + i * v.step; return v.step >= 86400 ? date(t) : v.step >= 3600 ? date(t) + ', ' + clock(t) : v.step < 60 ? new Date(t * 1000).toLocaleTimeString('de-DE') : clock(t) };
const known = list => list.filter(x => x !== null && x !== undefined);
const middle = list => { const k = known(list); return k.length ? sum(k, x => x) / k.length : null };

// Containers or projects with their line of one kind, the largest first.
const users = (v, k) => {
  const of = new Map(), prefix = by === 'process' ? `p.${k}:` : `c.${k}:`;
  for (const [key, line] of Object.entries(v.avg)) {
    if (!key.startsWith(prefix)) continue;
    const container = key.slice(prefix.length), name = by === 'project' ? near.projects[container] || container : container, have = of.get(name);
    of.set(name, have ? have.map((x, i) => line[i] === null ? x : (x || 0) + line[i]) : line);
  }
  // Processor of a container counts one core; of the server all of them.
  return [...of].map(([name, line]) => ({ name, line: k === 'cpu' ? line.map(x => x === null ? null : x / near.cores) : line }))
    .sort((a, b) => (middle(b.line) || 0) - (middle(a.line) || 0));
};
const label = name => by === 'project' ? nice(name) : name;

const chart = (v, [id, title, unit, lines, top]) => {
  if (typeof lines === 'string') {
    const all = Object.keys(v.avg).filter(k => k.startsWith(lines) && k !== 'temp.cpu' && k !== 'temp.disk').sort();
    lines = all.map(k => [k, k.slice(lines.length), colour(k)]);
  }
  lines = lines.filter(l => known(v.avg[l[0]] || []).length);
  if (!lines.length) return null;
  const k = Object.keys(KINDS).find(k => KINDS[k][2] === id);
  let areas = [], overlay = null;
  if (k) {
    const list = users(v, k);
    if (stacked && by !== 'process' && (id === 'cpu' || id === 'mem')) {
      const first = list.slice(0, 8), rest = list.slice(8);
      if (rest.length) first.push({ name: '', line: rest[0].line.map((_, i) => sum(rest, x => x.line[i] || 0)) });
      let floor = Array(v.n).fill(0);
      areas = first.map(x => { const low = floor; floor = floor.map((y, i) => y + (x.line[i] || 0)); return { low, high: floor, col: x.name ? colour(x.name) : 'var(--gone2)', title: x.name ? label(x.name) : tr('Everything else') } });
    }
    const one = chosen && list.find(x => x.name === chosen);
    if (one) overlay = [one.line, label(chosen)];
  }
  const shown = areas.length ? lines.slice(0, 1) : lines;
  const highest = top || Math.max(1e-9, ...shown.flatMap(l => known(v.max[l[0]] || v.avg[l[0]])), ...(areas.at(-1)?.high || []), ...known(overlay?.[0] || []), ...shown.flatMap(l => known(v.before?.[l[0]] || []))) * 1.05;
  const read = h('span', { class: 'dim' }), svg = s('svg', { class: 'rchart', role: 'img', 'aria-label': tr(title) });
  const tip = areas.length && h('div', { class: 'rtip', hidden: true });
  const box = h('div', { class: 'res' }, h('h3', {}, tr(title)), h('p', { class: 'legend' }, shown.map(l => h('span', {}, h('i', { css: { background: l[2].startsWith('--') ? `var(${l[2]})` : l[2] } }), l[2].startsWith('--') ? tr(l[1]) : l[1])), overlay && h('span', {}, h('i', { css: { background: 'var(--foam)' } }), overlay[1])), h('div', { class: 'rbox' }, svg, tip), read);
  const draw = () => {
    const w = svg.clientWidth || 320, H = 170, X = i => 4 + i / Math.max(1, v.n - 1) * (w - 8), Y = x => H - 18 - Math.min(1, x / highest) * (H - 34);
    // A gap in the measurements is a gap in the line.
    const path = line => line.map((x, i) => x === null || x === undefined ? '' : (i && line[i - 1] !== null && line[i - 1] !== undefined ? 'L' : 'M') + X(i).toFixed(1) + ' ' + Y(x).toFixed(1)).join('');
    const under = line => { const idx = line.map((x, i) => x === null ? null : i).filter(i => i !== null); return idx.length < 2 ? '' : `M${X(idx[0])} ${Y(0)}L` + idx.map(i => X(i).toFixed(1) + ' ' + Y(line[i]).toFixed(1)).join('L') + `L${X(idx.at(-1))} ${Y(0)}Z` };
    const mark = s('path', { class: 'cursor' });
    svg.setAttribute('viewBox', `0 0 ${w} ${H}`);
    const marks = work(v), happened = events(v), side = t => Math.max(4, Math.min(w - 4, X((t - v.start) / v.step)));
    svg.replaceChildren(
      ...marks.map(([a, b, name]) => s('rect', { x: side(a), y: 14, width: Math.max(2, side(b) - side(a)), height: H - 32, fill: 'var(--foam)', opacity: .09 }, s('title', {}, name))),
      ...happened.map(([a, b, name, col]) => s('rect', { x: side(a), y: H - 22, width: Math.max(2, side(b) - side(a)), height: 4, fill: col }, s('title', {}, name))),
      ...(v.before ? shown.map(l => v.before[l[0]] && s('path', { d: path(v.before[l[0]]), fill: 'none', stroke: l[2].startsWith('--') ? `var(${l[2]})` : l[2], 'stroke-width': 1, 'stroke-dasharray': '3 4', opacity: .7 })).filter(Boolean) : []),
      ...areas.map(a => s('path', { d: 'M' + a.high.map((x, i) => X(i).toFixed(1) + ' ' + Y(x).toFixed(1)).join('L') + 'L' + a.low.map((x, i) => X(i).toFixed(1) + ' ' + Y(x).toFixed(1)).reverse().join('L') + 'Z', fill: a.col, opacity: .75 }, s('title', {}, a.title))),
      ...shown.flatMap((l, at) => { const col = l[2].startsWith('--') ? `var(${l[2]})` : l[2]; return [!areas.length && at === 0 && v.max[l[0]] && s('path', { d: under(v.max[l[0]]), fill: col, opacity: .16 }), s('path', { d: path(v.avg[l[0]]), fill: 'none', stroke: col, 'stroke-width': 1.8 })].filter(Boolean) }),
      ...(overlay ? [s('path', { d: path(overlay[0]), fill: 'none', stroke: 'var(--foam)', 'stroke-width': 2 })] : []),
      mark, s('text', { x: 0, y: 11 }, unit(highest / (top ? 1 : 1.05))), s('text', { x: 0, y: H - 3 }, when(v, 0)), s('text', { x: w, y: H - 3, 'text-anchor': 'end' }, when(v, v.n - 1)));
    return i => {
      mark.setAttribute('d', i === null ? '' : `M${X(i)} 14V${H - 18}`);
      if (tip) { tip.hidden = i === null || pointed !== id; if (!tip.hidden) { tip.classList.toggle('left', i > v.n / 2); fill(tip, i) } }
      const at = i === null ? null : i, value = l => at === null ? middle(v.avg[l[0]]) : v.avg[l[0]][at];
      const now = at === null ? [] : [...marks, ...happened].filter(m => m[0] < v.start + (at + 1) * v.step && m[1] >= v.start + at * v.step).map(m => m[2]);
      read.textContent = (at === null ? tr('Average') : when(v, at) + (now.length ? ' (' + now.join(', ') + ')' : '')) + ': ' + [...shown.map(l => [l[2].startsWith('--') ? tr(l[1]) : l[1], value(l), at === null ? Math.max(...known(v.max[l[0]] || v.avg[l[0]])) : v.max[l[0]]?.[at]]), ...(overlay ? [[overlay[1], at === null ? middle(overlay[0]) : overlay[0][at], null]] : [])]
        .map(([name, x, peak]) => x === null || x === undefined ? `${name} –` : `${name} ${unit(x)}${peak !== null && peak !== undefined && peak > x * 1.1 ? ` (${tr('peak')} ${unit(peak)})` : ''}`).join(', ');
    };
  };
  // Every container at the moment under the pointer.
  const fill = (tip, i) => {
    const list = users(v, k).map(x => [x.name, x.line[i]]).filter(x => x[1] !== null && x[1] !== undefined && x[1] > 0).sort((a, b) => b[1] - a[1]);
    // Of the RAM of the server, or else of what the containers take together.
    const total = id === 'mem' ? v.avg['mem.all']?.[i] : null, all = sum(list, x => x[1]), of = total || all;
    tip.classList.toggle('many', list.length > 10);
    tip.replaceChildren(h('b', {}, when(v, i) + ' · ' + unit(all) + (total ? ` (${percent(all / total * 100)})` : '')),
      h('ul', {}, list.map(([name, x]) => h('li', {}, h('i', { css: { background: colour(name) } }), h('span', {}, document.createTextNode(label(name))), h('em', {}, unit(x)), h('small', {}, of ? percent(x / of * 100) : '')))));
  };
  const move = e => { pointed = id; const r = svg.getBoundingClientRect(); point(Math.max(0, Math.min(v.n - 1, Math.round((e.clientX - r.left - 4) / Math.max(1, r.width - 8) * (v.n - 1))))) };
  svg.addEventListener('pointermove', move); svg.addEventListener('pointerdown', move); svg.addEventListener('pointerup', address);
  svg.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') { pointed = ''; point(null) } });
  return { box, draw };
};

const ranking = v => {
  const q = $('resq').value.toLowerCase(), list = users(v, kind).filter(x => label(x.name).toLowerCase().includes(q)), at = cursor;
  const rows = list.map(x => [x.name, at === null ? middle(x.line) : x.line[at]]).filter(x => x[1] !== null && x[1] !== undefined).sort((a, b) => b[1] - a[1]);
  const top = rows[0]?.[1] || 1, unit = KINDS[kind][1];
  $('reswhen').textContent = at === null ? tr('On average over this range. Tap a name to lay its curve over the charts.') : when(v, at);
  put('resrank', rows.slice(0, q ? 100 : 25).map(([name, x]) => h('li', {}, h('button', { 'data-r': name, 'data-k': 'res:' + name, 'aria-pressed': String(chosen === name) }, h('span', {}, document.createTextNode(label(name))), h('i', { css: { '--w': x / top * 100 + '%', '--c': colour(name) } }), h('b', {}, unit(x))))), !rows.length && h('li', {}, tr('Nothing measured yet.')));
};
const point = i => { if (i === cursor && !stacked) return; cursor = i; const v = view(); for (const d of drawn) d(cursor); if (v) ranking(v) };
// The address holds range, moment and chosen name: a link to this look.
const address = () => { const v = view(), at = v && cursor !== null ? v.start + cursor * v.step : ''; history.replaceState(null, '', `#resources/${span}/${at}/${encodeURIComponent(chosen)}`) };
let wanted = null;
const arrive = () => {
  const [page, range, at, name] = location.hash.slice(1).split('/'); if (page !== 'resources' || !RANGES.some(r => r[0] === range)) return;
  span = range; wanted = +at || null; chosen = decodeURIComponent(name || '');
};
arrive(); addEventListener('hashchange', () => { arrive(); paint(); load() });

const chips = (id, list, on, set) => put(id, list.map(([k, t]) => h('button', { 'data-k': id + k, 'aria-pressed': String(on === k), on: { click: () => { set(k); paint() } } }, t)));
const paint = () => {
  if (AX.ui.view() !== 'resources') return;
  chips('resrange', RANGES.map(([k, t]) => [k, tr(t)]), span, k => { span = k; cursor = null; zoom = 1; pick = 0; keep('axiom-range', k) });
  const list = periods(), go = i => { pick = Math.max(0, Math.min(list.length, i)); cursor = null; zoom = 1; paint() };
  const last = span === 'year' ? tr('The last 365 days') : tr('The last 30 days');
  put('respick', list.length > 0 && [
    h('button', { 'data-k': 'respick-back', 'aria-label': tr('Earlier'), disabled: pick >= list.length ? '' : null, on: { click: () => go(pick + 1) } }, '‹'),
    h('select', { 'data-k': 'respick', 'aria-label': tr('Month or year'), on: { change: e => go(+e.target.value) } }, [{ name: last }, ...list].map((x, i) => h('option', { value: i, selected: i === pick ? '' : null }, x.name))),
    h('button', { 'data-k': 'respick-on', 'aria-label': tr('Later'), disabled: pick ? null : '', on: { click: () => go(pick - 1) } }, '›'),
  ]);
  chips('resmode', [['', tr('Curves')], ['1', tr('One area per container')]], stacked ? '1' : '', k => { stacked = k === '1'; keep('axiom-stacked', k) });
  const kinds = by === 'process' ? ['cpu', 'mem'] : Object.keys(KINDS);
  if (!kinds.includes(kind)) kind = 'cpu';
  chips('reskind', kinds.map(k => [k, tr(KINDS[k][0])]), kind, k => { kind = k });
  chips('resby', [['container', tr('Containers')], ['project', tr('Projects')], ['process', tr('Programs')]], by, k => { by = k; chosen = ''; keep('axiom-by', k) });
  put('reszoom', [['Zoom in', () => closer(2)], zoom > 1 && ['Zoom out', () => closer(.5)], ['Save as CSV', save]].filter(Boolean).map(([t, f]) => h('button', { 'data-k': 'reszoom' + t, on: { click: f } }, tr(t))));
  put('resback', BEFORE[span] ? [[0, 'No comparison'], ...BEFORE[span]].map(([k, t]) => h('button', { 'data-k': 'resback' + k, 'aria-pressed': String(against === k), on: { click: () => { against = k; paint(); load() } } }, tr(t))) : []);
  const v = view();
  if (!v || !near) return put('rescharts', h('p', { class: 'dim' }, tr('The first measurements come within a minute.')));
  if (wanted) { const i = Math.round((wanted - v.start) / v.step); cursor = i >= 0 && i < v.n ? i : null; wanted = null }
  if (cursor !== null && cursor >= v.n) cursor = null;
  const made = CHARTS.map(c => chart(v, c)).filter(Boolean);
  put('rescharts', made.map(c => c.box));
  drawn = made.map(c => c.draw());
  for (const d of drawn) d(cursor);
  ranking(v);
};

const read = async name => { const r = await fetch(name, { cache: 'no-store', redirect: 'error' }); if (!r.ok) throw new Error(r.status); return r.json() };
const load = async () => {
  if (loading) return; loading = true;
  try {
    near = await read('res.json');
    if ((against || !SHORT[span] && !['hour', 'day'].includes(span)) && (!far || near.at - far.at > 900)) far = await read('res-long.json');
    if (SHORT[span]) fine = await read('sec.json');
    paint();
  } catch { /* the next look asks again */ } finally { loading = false }
};
AX.on('resources', () => { paint(); load() });
$('resrank').addEventListener('click', e => { const b = e.target.closest('button[data-r]'); if (!b) return; chosen = chosen === b.dataset.r ? '' : b.dataset.r; paint(); address() });
$('resrange').addEventListener('click', () => { load(); address() });
// A finger beside the charts takes the list away.
addEventListener('pointerdown', e => { if (pointed && !e.target.closest?.('.rchart')) { pointed = ''; point(null) } });
$('resq').addEventListener('input', () => { const v = view(); if (v && near) ranking(v) });
}
