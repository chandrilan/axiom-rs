// Who uses the space (V-341): every service with all it has, the disks as
// areas to click into, what is read and written by whom, RAID and SMART.
'use strict';
{
const { h, s, put, $, num, fix, size, date, stamp, tr, sum, nice, spark } = AX.ui;
// What it is; where it lies is said in words below (V-446).
const KIND = { files: ['Files', '--traffic'], db: ['Database', '--needs'], image: ['Image', '--backup'], own: ['Inside the container, and its log', '--gone'] };
const ON = { system: 'System disk', data: 'Data disk', backup: 'Backup disk' };
const whole = (x, k) => k === 'files' ? (x.kinds.data || 0) + (x.kinds.folders || 0) : x.kinds[k] || 0;
const named = x => x.used_by ? x.id : nice(x.id);
const signed = g => (g < 0 ? '−' : '+') + size(Math.abs(g)), text = x => document.createTextNode(x);
const last = p => p.slice(p.lastIndexOf('/') + 1) || '/';
let map = null, asked = 0, disk = '', at = '', span = 'day', long = null, more = false;

// ---- services
const services = D => {
  const S = D.space; $('spcap').textContent = S ? tr`Measured on ${date(S.at)}. An image that several services use counts in equal parts; layers that different images have in common count in each.` : tr('The first measurement comes in the next night at 05:30.');
  $('splegend').hidden = !S; if (!S) { $('sph').textContent = tr('Who uses the space'); put('splist'); put('spfacts'); return }
  const list = [...S.services].sort((a, b) => b.bytes - a.bytes), all = sum(list, x => x.bytes), top = list[0]?.bytes || 1, grown = list.filter(x => x.month > 1e8).sort((a, b) => b.month - a.month)[0];
  $('sph').textContent = list.length ? tr`${named(list[0])} uses the most space, ${size(list[0].bytes)}` : tr('Who uses the space');
  put('spfacts', [[size(all), 'of all services together'], grown && [tr`${signed(grown.month)} a month`, tr`grows ${named(grown)}, the most`]].filter(Boolean).map(f => h('div', {}, h('b', {}, f[0]), h('span', {}, f[1]))));
  put('splegend', Object.values(KIND).map(k => h('span', {}, h('i', { css: { background: `var(${k[1]})` } }), k[0])));
  put('splist', list.slice(0, more ? 999 : 12).map(x => {
    const line = (long?.[x.id] || []).map(p => p[1]), notes = [x.day >= 1e8 && (x.folder ? [tr`${signed(x.day)} since the night before, of it ${signed(x.folder[1])} in` + ' ', h('code', {}, text(x.folder[0]))] : tr`${signed(x.day)} since the night before`), x.kinds.shared && tr`and ${size(x.kinds.shared)} together with other services`, x.used_by && tr`a shared folder, used by ${x.used_by.map(nice).join(', ')}`, x.on && Object.entries(x.on).filter(o => o[1] >= 1e7).sort((a, b) => b[1] - a[1]).map(o => size(o[1]) + ' ' + tr(ON[o[0]])).join(' · ')].filter(Boolean);
    return h('li', {}, !x.used_by && AX.ui.nodes().some(n => n.id === x.id) ? h('button', { 'data-go': x.id, 'data-k': 'sp:' + x.id }, nice(x.id)) : h('b', {}, text(named(x))),
      h('div', { class: 'stack', css: { width: Math.max(1, x.bytes / top * 100) + '%' } }, Object.entries(KIND).filter(([k]) => whole(x, k)).map(([k, d]) => h('i', { title: `${tr(d[0])}: ${size(whole(x, k))}`, css: { flex: whole(x, k) / 1e6 + ' 1 0', background: `var(${d[1]})` } }))),
      h('span', {}, size(x.bytes)), h('small', {}, x.month === null ? '' : Math.abs(x.month) < 1e8 ? 'steady' : tr`${signed(x.month)} a month`), line.length > 2 ? spark(line, 90, 26) : h('span'),
      notes.length > 0 && h('p', {}, notes.map((n, i) => [i ? ' · ' : '', n])));
  }), list.length > 12 && h('li', {}, h('button', { 'data-k': 'spmore', on: { click: () => { more = !more; services(D) } } }, more ? 'Show less' : tr`Show all ${num(list.length)}`)));
};

// ---- which night grew (V-747, V-753)
const OTHER = { snapshots: 'Held only by snapshots', images: 'Images nobody runs', rest: 'The rest of the system disk' };
let night = 0;
const moved = n => [...n.services.map(x => ({ name: nice(x[0]), by: x[1], folder: x[2] })), ...Object.entries(n.other).filter(o => Math.abs(o[1]) >= 1e7).map(([k, by]) => ({ name: tr(OTHER[k]), by }))].sort((a, b) => Math.abs(b.by) - Math.abs(a.by));
const grew = () => {
  const all = map?.nights || []; $('grew').hidden = !all.length; if (!all.length) return;
  const totals = all.map(n => sum(moved(n), x => x.by)), top = Math.max(1e8, ...totals.map(Math.abs));
  const at = Math.max(0, all.findIndex(n => n.at === night)), chosen = night && all[at].at === night ? at : all.length - 1, n = all[chosen];
  $('grh').textContent = tr`${signed(totals[chosen])} in the night of ${date(n.at)}`;
  put('grbars', all.map((x, i) => h('button', { 'data-k': 'gr:' + x.at, 'aria-pressed': String(i === chosen), title: `${date(x.at)}: ${signed(totals[i])}`, 'aria-label': `${date(x.at)}: ${signed(totals[i])}`, on: { click: () => { night = x.at; grew() } } },
    h('i', { class: totals[i] < 0 ? 'down' : '', css: { height: Math.max(1, Math.abs(totals[i]) / top * 50) + '%' } }))));
  const list = moved(n);
  put('grlist', list.length ? list.map(x => h('li', {}, h('span', {}, h('b', {}, text(x.name)), x.folder && h('small', {}, tr('Most of it in'), ' ', h('code', {}, text(x.folder[0])), ' ' + signed(x.folder[1]))), h('span', {}, signed(x.by)))) : h('li', {}, h('span', {}, tr('Nothing moved by more than 10 MB.'))));
};

// ---- what nobody uses (V-356)
let everything = false;
const idle = D => {
  const U = D.unused, list = U ? [...U.volumes.map(([name, project, bytes]) => ({ name, note: project ? tr`Volume, made by ${nice(project)}` : tr('Volume'), bytes, run: 'sudo docker volume rm ' + name })), ...U.images.map(([tags, id, bytes]) => ({ name: tags[0] || id.slice(7, 19), note: tr('Image'), bytes, run: 'sudo docker image rm ' + (tags.length ? tags.join(' ') : id.slice(7, 19)) }))].sort((a, b) => b.bytes - a.bytes) : [];
  $('idle').hidden = !U; if (!U) return;
  $('idh').textContent = list.length ? tr`${size(sum(list, x => x.bytes))} that nobody uses` : tr('No volume and no image lies around unused');
  put('idlist', list.slice(0, everything ? 999 : 8).map(x => h('li', {}, h('span', {}, h('b', {}, text(x.name)), h('small', {}, text(x.note)), h('code', {}, text(x.run))), h('span', {}, size(x.bytes)))),
    list.length > 8 && h('li', {}, h('button', { 'data-k': 'idmore', on: { click: () => { everything = !everything; idle(D) } } }, everything ? 'Show less' : tr`Show all ${num(list.length)}`)));
};

// ---- where the space of a Btrfs went (V-649)
const where = D => {
  const list = D.btrfsuse || [];
  $('wherew').hidden = !list.length;
  const row = (name, bytes) => h('li', {}, h('span', {}, h('b', {}, name)), h('span', {}, bytes));
  put('wherelist', list.map(x => h('div', {}, h('h3', {}, text(x.mount)), h('p', { class: 'dim' }, tr`${size(x.used)} of data in use`),
    h('ul', { class: 'rows' }, x.live.map(([name, bytes]) => row(text(name), size(bytes))), row(tr('Held only by snapshots'), size(x.snapshots)), row(tr('Allocated but in no file'), x.compressed ? tr`at least ${size(x.unreferenced)}` : size(x.unreferenced))))));
};

// ---- the disks as areas
// Squarified: rows whose tiles are as close to squares as they get.
const tiles = (list, w, hh) => {
  const all = sum(list, x => x.bytes) || 1, out = [], rest = list.map(x => ({ x, a: x.bytes / all * w * hh })); let X = 0, Y = 0, W = w, H = hh;
  while (rest.length) {
    const side = Math.max(1, Math.min(W, H)), row = [], bad = r => { const t = sum(r, x => x.a), d = t / side; return Math.max(...r.map(x => Math.max(d * d / x.a, x.a / (d * d)))) };
    do row.push(rest.shift()); while (rest.length && bad([...row, rest[0]]) <= bad(row));
    const d = sum(row, x => x.a) / side; let p = 0;
    for (const r of row) { const l = r.a / d; out.push(W >= H ? [r.x, X, Y + p, d, l] : [r.x, X + p, Y, l, d]); p += l }
    if (W >= H) { X += d; W -= d } else { Y += d; H -= d }
  }
  return out;
};
const owner = path => { let best = null; for (const a of map.areas) if ((path === a[0] || path.startsWith(a[0] + '/')) && (!best || a[0].length > best[0].length)) best = a; return best };
const who = a => a[1].map(nice).join(', ');
const areas = () => {
  $('areas').hidden = !map?.disks.length; if (!map?.disks.length) return;
  const d = map.disks.find(x => x.id === disk) || [...map.disks].sort((a, b) => (b.id === 'data') - (a.id === 'data'))[0]; disk = d.id;
  if (!d.folders.some(f => f[0] === at)) at = d.root;
  const here = d.folders.find(f => f[0] === at), front = at === '/' ? '/' : at + '/', inside = d.folders.filter(f => f[0] !== at && f[1] > here[1] / 1000 && f[0].startsWith(front) && !f[0].slice(front.length).includes('/')), left = here[1] - sum(inside, f => f[1]);
  put('ardisks', map.disks.map(x => h('button', { 'data-k': 'ar:' + x.id, 'aria-pressed': String(x.id === disk), on: { click: () => { disk = x.id; at = ''; areas() } } }, nice(x.id))));
  const steps = [d.root]; for (const p of at.slice(d.root.length).split('/').filter(Boolean)) steps.push((steps.at(-1) === '/' ? '' : steps.at(-1)) + '/' + p);
  put('arpath', steps.map((p, i) => [i > 0 && h('span', {}, '›'), p === at ? h('b', {}, i ? text(last(p)) : nice(d.id)) : h('button', { 'data-k': 'as:' + p, on: { click: () => { at = p; areas() } } }, i ? text(last(p)) : nice(d.id))]), h('span', { class: 'dim' }, at === d.root ? tr`${size(d.used)} of ${size(d.all)} are used` : size(here[1]), here[3] !== null && Math.abs(here[3]) >= 1e8 && ', ' + tr`${signed(here[3])} since ${date(map.month)}`));
  const box = $('armap'), W = box.clientWidth || 900, H = box.clientHeight || 420, list = inside.map(f => ({ f, bytes: f[1] })); if (left > here[1] / 200) list.push({ f: null, bytes: left });
  list.sort((a, b) => b.bytes - a.bytes);
  put('armap', tiles(list, W, H).map(([x, l, t, w, hh]) => {
    const f = x.f, a = f && owner(f[0]), open = f && d.folders.some(o => o[0].startsWith(f[0] + '/')), name = f ? last(f[0]) : tr('Everything else'), grew = f && f[2] >= 1e8 ? tr`${signed(f[2])} since the night before` : '';
    const tip = [f ? f[0] : name, size(x.bytes), a && who(a), grew].filter(Boolean).join('\n'), wide = w > 74 && hh > 40;
    return h(open ? 'button' : 'div', { class: 'tile' + (a ? ' own' : '') + (f ? '' : ' rest'), title: tip, 'aria-label': tip.replaceAll('\n', ', '), 'data-k': f && 'at:' + f[0], css: { left: l + 1 + 'px', top: t + 1 + 'px', width: Math.max(1, w - 2) + 'px', height: Math.max(1, hh - 2) + 'px' }, on: open ? { click: () => { at = f[0]; areas() } } : {} },
      wide && [h('b', {}, text(name)), h('span', {}, size(x.bytes)), hh > 78 && a && h('small', {}, text(who(a))), hh > 100 && grew && h('small', { class: 'more' }, text(grew))]);
  }));
};
const fetchMap = async D => {
  if (!D.space || (map && map.at === D.space.at) || Date.now() - asked < 5000) return;
  asked = Date.now();
  try { const r = await fetch('space.json', { cache: 'no-store', redirect: 'error' }); if (r.ok) { map = await r.json(); grew(); if (AX.ui.view() === 'storage') areas() } } catch { /* the next minute asks again */ }
};

// ---- read and written
// Under the pointer or finger a line stands where one is, with the time and
// both rates of that quarter of an hour.
const lines = (id, series, start) => {
  const p = ['r', 'w'].map(k => series.filter(x => x[0] === `io.${k}.${id}`).map(x => [x[1], x[2]])), hi = Math.max(1, ...p.flat().map(x => x[1])), W = 600, H = 120, Y = v => H - 4 - Math.sqrt(v / hi) * (H - 12);
  const c = s('svg', { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: 'none', class: 'rw', role: 'img', 'aria-label': tr`Read and written on ${nice(id)} in 24 hours` }, p.map((l, i) => l.length > 1 && s('path', { d: 'M' + l.map(x => (x[0] / 95 * W).toFixed(1) + ' ' + Y(x[1]).toFixed(1)).join('L'), fill: 'none', stroke: i ? 'var(--backup)' : 'var(--traffic)', 'stroke-width': 2, 'vector-effect': 'non-scaling-stroke' })));
  const mark = s('path', { class: 'cursor', 'vector-effect': 'non-scaling-stroke' }), said = h('p', { class: 'dim at' }, '\u00a0');
  c.append(mark);
  c.onpointermove = c.onpointerdown = e => {
    const m = c.getScreenCTM(); if (!m) return;
    const x = (e.clientX - m.e) / m.a, i = Math.max(0, Math.min(95, Math.round(x / W * 95))), at = k => p[k].find(q => q[0] === i)?.[1];
    mark.setAttribute('d', `M${i / 95 * W} 0V${H}`);
    said.textContent = `${stamp(start + i * 900)} · ` + [at(0) === undefined ? '–' : tr`${size(at(0))}/s read`, at(1) === undefined ? '–' : tr`${size(at(1))}/s written`].join(', ');
  };
  c.onpointerleave = e => { if (e.pointerType === 'mouse') { mark.setAttribute('d', ''); said.textContent = '\u00a0' } };
  return [c, said];
};
const loads = D => {
  const L = D.load, ids = D.disks.map(d => d.id).filter(id => L.day.some(x => x[0] === id)); $('loads').hidden = !ids.length; if (!ids.length) return;
  const all = ids.flatMap(id => L[span].filter(x => x[0] === id && x[1])).sort((a, b) => b[2] + b[3] - a[2] - a[3]), first = all[0];
  $('loh').textContent = first ? tr`${nice(first[1])} moves the most on ${nice(first[0])}` : tr('Read and written');
  put('lospan', [['day', '24 hours'], ['month', '30 days']].map(([k, n]) => h('button', { 'data-k': 'lo:' + k, 'aria-pressed': String(span === k), on: { click: () => { span = k; loads(D) } } }, n)));
  put('lolist', ids.map(id => {
    const list = L[span].filter(x => x[0] === id), whole = list.find(x => !x[1]) || [id, '', 0, 0], own = list.filter(x => x[1]).sort((a, b) => b[2] + b[3] - a[2] - a[3]), rest = ['', '', Math.max(0, whole[2] - sum(own, x => x[2])), Math.max(0, whole[3] - sum(own, x => x[3]))];
    const shown = own.slice(0, 6), other = own.slice(6), rows = [...shown.map(x => [nice(x[1]), x[2], x[3]]), other.length > 0 && [tr('Other services'), sum(other, x => x[2]), sum(other, x => x[3])], [tr('System and AXIOM'), rest[2], rest[3]]].filter(x => x && x[1] + x[2] > 0), top = Math.max(1, ...rows.map(x => x[1] + x[2]));
    return h('div', {}, h('h3', {}, nice(id)), h('p', { class: 'legend' }, h('span', {}, h('i', { css: { background: 'var(--traffic)' } }), tr`${size(whole[2])} read`), h('span', {}, h('i', { css: { background: 'var(--backup)' } }), tr`${size(whole[3])} written`)), ...lines(id, D.measured.series, D.measured.start),
      h('ul', { class: 'moved' }, rows.map(x => h('li', { title: tr`${size(x[1])} read` + ', ' + tr`${size(x[2])} written` }, h('span', {}, text(x[0])), h('div', { class: 'stack', css: { width: Math.max(1, (x[1] + x[2]) / top * 100) + '%' } }, x[1] > 0 && h('i', { css: { flex: x[1] + ' 1 0', background: 'var(--traffic)' } }), x[2] > 0 && h('i', { css: { flex: x[2] + ' 1 0', background: 'var(--backup)' } })), h('b', {}, size(x[1] + x[2]))))));
  }));
};

// ---- the disks themselves
const ROLE = { system: 'System disk', data: 'Data disk', backup: 'Backup disk' };
const WORK = { resync: 'is being synchronised', recovery: 'is being rebuilt', check: 'is being checked', reshape: 'is being reshaped' };
// One line per pool (V-521); a tap opens its disks.
const BUSY = { balance: 'Balance', 'device replace': 'Disk being replaced', 'device add': 'Disk being added', 'device remove': 'Disk being removed', resize: 'Resize', scrub: 'Scrub' };
// The signs of the column heads, drawn on a grid of 16.
const SIGNS = {
  Pool: 'M3 4a5 2 0 1 0 10 0a5 2 0 1 0-10 0v8a5 2 0 0 0 10 0V4M3 8a5 2 0 0 0 10 0',
  Type: 'M3 2v11h4M3 6h4M9 4h5v4H9zM9 11h5v4H9z',
  State: 'M1 8h3l2-5 4 10 2-5h3',
  Size: 'M2 5h12v6H2zM5 5v3M8 5v2M11 5v3',
  Used: 'M8 2a6 6 0 1 0 6 6H8z',
  Free: 'M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0',
  'Last scrub': 'M13 8a5 5 0 1 1-2-4M11 1v3.5H7.5',
};
const sign = d => s('svg', { viewBox: '0 0 16 16', 'aria-hidden': 'true' }, s('path', { d }));
const openPools = new Set();
// Which disk is which: the serial number printed on it first, then model,
// device and USB port; of a missing one what was last in its place.
const diskName = (d, id, called) => {
  const seen = d.serial ? d : d.last, port = seen?.port && `USB ${seen.port}`;
  const title = seen?.serial ? tr`Serial ${seen.serial}` : id ? called(id) : d.name;
  const rest = [seen?.label || d.model, d.dev, port].filter(Boolean).join(' · ');
  return [h('b', {}, text(title)), h('small', { class: 'dim' }, text(d.serial || !d.last ? rest : tr('last seen here') + ': ' + rest))];
};
const pools = (D, smart, called, by_dev) => {
  const list = D.pools || [];
  $('poolsw').hidden = !list.length; if (!list.length) return;
  const count = x => x === null || x === undefined ? '–' : String(x);
  // What runs on the pool now, with how much is done.
  const running = p => [[p.doing, p.progress], [p.scrub?.state === 'running' && 'scrub', p.scrub?.percent]].filter(x => x[0]).map(([what, done]) => h('span', { class: 'pill doing' }, text((BUSY[what] ? tr(BUSY[what]) : what) + (done === null || done === undefined ? '' : ` ${fix(done, 0)} %`))));
  const scrubbed = c => !c ? tr('never') : c.state === 'running' ? tr('running') + (c.percent !== null ? ` ${fix(c.percent, 0)} %` : '') : (c.at ? date(c.at) : tr(c.state)) + (c.uncorrectable ? ' ✕' : c.errors ? ' ⚠' : '');
  put('pools', h('div', { class: 'pool cols' }, Object.entries(SIGNS).map(([x, d]) => h('span', {}, sign(d), tr(x)))), list.map(p => {
    const lost = p.disks.some(d => d.gone), wrong = p.disks.some(d => d.read || d.write || d.checksum) || p.scrub?.uncorrectable;
    // The usable space as `df` sees it; of a pool that is no volume only what lies on the disks.
    const vol = D.disks.find(d => d.id === p.id && d.all), used = vol ? vol.used : p.used, all = vol ? vol.all : p.size, raw = !vol && p.disks.length > 1;
    const bytes = x => x === null || x === undefined ? '–' : size(x) + (raw ? ' ' + tr('(raw)') : '');
    const share = all ? (used || 0) / all : 0;
    return h('details', { open: openPools.has(p.name), on: { toggle: e => e.target.open ? openPools.add(p.name) : openPools.delete(p.name) } },
      h('summary', { class: 'pool', 'data-k': 'pool:' + p.name }, h('b', {}, text(p.id ? nice(p.id) : p.name), h('small', {}, text(p.name))), h('span', {}, h('span', { class: 'pill type' }, text('Btrfs' + (p.level ? ' ' + p.level : '')))),
        h('span', { class: 'pills' }, h('span', { class: 'pill ' + (lost || wrong ? 'lost' : p.unmirrored ? 'type' : 'up') }, lost ? tr('a disk is missing') : wrong ? tr('errors counted') : p.unmirrored ? tr('not all mirrored') : 'ONLINE'), running(p)), h('span', {}, bytes(all)),
        h('span', { class: 'fill' }, h('span', {}, bytes(used)), h('span', { class: 'track' }, h('i', { class: share > .9 ? 'bad' : '', css: { left: 0, width: Math.min(100, share * 100) + '%' } }))),
        h('span', {}, bytes(all ? all - (used || 0) : null)), h('span', { class: p.scrub?.uncorrectable ? 'lost' : 'dim' }, scrubbed(p.scrub))),
      h('div', { class: 'scroll' }, h('table', {}, h('tr', {}, ['Disk', 'State', 'Size', 'Temperature', 'Read errors', 'Write errors', 'Checksum errors'].map(x => h('th', {}, tr(x)))),
        p.disks.map(d => { const id = by_dev(d.dev || d.name), temp = smart?.[id]?.at(-1)?.[1]; return h('tr', {}, h('td', {}, diskName(d, id, called)), h('td', { class: d.gone ? 'lost' : '' }, d.gone ? tr('missing') : 'ONLINE'), h('td', {}, d.size ? size(d.size) : '–'), h('td', {}, temp > 0 ? num(temp) + ' °C' : '–'), [d.read, d.write, d.checksum].map(x => h('td', { class: x ? 'lost' : '' }, count(x)))) }))),
      p.scrub?.errors && h('p', { class: 'dim' }, text(tr`The last scrub found: ${p.scrub.errors}` + (p.scrub.corrected ? ', ' + tr`${num(p.scrub.corrected)} corrected` : '') + (p.scrub.uncorrectable ? ', ' + tr`${num(p.scrub.uncorrectable)} uncorrectable` : ''))));
  }));
};
const health = (D, smart) => {
  // A disk is called by what it is for; its model stands below (V-448).
  const role = id => D.roles?.[id], called = id => { const r = role(id); return r ? tr(ROLE[r.role]) + (r.of > 1 ? ' ' + tr`${r.n} of ${r.of}` : '') : id.replaceAll('_', ' ') };
  const by_dev = dev => Object.keys(D.roles || {}).find(id => D.roles[id].dev === dev);
  pools(D, smart, called, by_dev);
  const disks = Object.entries(smart || {}).map(([name, l]) => [name, l, l.at(-1)]).filter(x => D.at - x[2][0] < 30 * 86400), // The headline is for news: sectors that wait, or more replaced ones than
  // 30 days ago. A count that stays is only on the disk's card.
  waiting = disks.filter(x => x[2][3] > 0), grown = disks.filter(x => x[2][2] > (x[1].find(v => D.at - v[0] < 30 * 86400)?.[2] ?? x[2][2])), broken = D.raid.filter(r => !r.active || (r.state || '').includes('_'));
  $('healthw').hidden = !disks.length && !D.raid.length; if ($('healthw').hidden) return;
  $('heh').textContent = broken.length ? tr`The RAID ${broken[0].name} is missing a disk` : waiting.length ? tr`${called(waiting[0][0])} has sectors that wait for a check` : grown.length ? tr`${called(grown[0][0])} has new replaced sectors`: tr('The disks are in good health');
  put('raids', D.raid.map(r => { const lost = !r.active || (r.state || '').includes('_'); return h('li', {}, h('span', {}, h('b', {}, tr`RAID ${r.name}`), h('small', {}, [r.level, r.members.map(m => by_dev(m) ? `${called(by_dev(m))} (${m})` : m).join(' + ')].filter(Boolean).join(', '))), h('span', { class: lost ? 'lost' : 'dim' }, (lost ? '✕ ' : '✓ ') + (!r.active ? tr('stopped') : lost ? tr('a disk is missing') : tr('all disks present')) + (r.work ? ', ' + tr(WORK[r.work[0]] || r.work[0]) + ` (${fix(r.work[1], 1)} %)` : '')), AX.mirror(r).length > 0 && h('dl', { css: { flexBasis: '100%' } }, AX.mirror(r).map(([t, x, bad]) => [h('dt', {}, t), h('dd', { class: bad ? 'lost' : '' }, x)]))) }));
  put('smarts', disks.map(([name, l, n]) => h('div', {}, h('h3', {}, text(called(name))), h('p', { class: 'dim' }, text([role(name)?.size && size(role(name).size), AX.build(role(name)), name.replaceAll('_', ' ')].filter(Boolean).join(' · '))), h('dl', {},
    n[1] > 0 && [h('dt', {}, 'Temperature'), h('dd', {}, l.length > 2 && spark(l.slice(-180).map(x => x[1]), 90, 26), num(n[1]) + ' °C')],
    n[4] > 0 && [h('dt', {}, 'Has been running'), h('dd', {}, n[4] >= 8766 ? tr`${fix(n[4] / 8766, 1)} years` : tr`${num(n[4] / 24)} days`)],
    [['Replaced sectors', 2], ['Sectors that wait for a check', 3]].map(([t, i]) => [h('dt', {}, t), h('dd', { class: n[i] > 0 ? 'lost' : '' }, num(n[i] || 0) + (n[i] > (l[0][i] || 0) ? ` (${tr`${num(l[0][i] || 0)} on ${date(l[0][0])}`})` : ''))])))));
};

let smart = null;
AX.on('storage', async D => {
  services(D); idle(D); where(D); areas(); grew(); loads(D); health(D, smart); fetchMap(D);
  const L = await AX.ui.history();
  if (L && (L.space !== long || L.smart !== smart)) { long = L.space; smart = L.smart; if (AX.ui.view() === 'storage') { services(AX.ui.data()); health(AX.ui.data(), smart) } }
});
addEventListener('resize', () => { if (map && AX.ui.view() === 'storage') areas() });
}
