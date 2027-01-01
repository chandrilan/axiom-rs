// One page per service (V-384): what AXIOM knows about one Compose project,
// from the data of the other pages, and its curves of the last day.
'use strict';
{
const { h, put, $, num, fix, size, ram, date, stamp, long, tr, sum, nice, spark } = AX.ui;
const text = x => document.createTextNode(x);
let near = null, loading = false;

const chosen = () => { const [page, id] = location.hash.slice(1).split('/'); return page === 'services' && id ? decodeURIComponent(id) : '' };
// Everything that needs this one, also over others.
const dependents = (D, id) => {
  const found = new Set(), look = [id];
  while (look.length) { const to = look.pop(); for (const [a, b, kind] of D.map.links) if (b === to && kind === 'needs' && a !== id && !found.has(a)) { found.add(a); look.push(a) } }
  return [...found];
};
const links = list => list.map((id, i) => [i > 0 && text(', '), h('a', { href: '#services/' + id }, text(nice(id)))]);
const block = (title, rows) => rows.length > 0 && h('div', {}, h('h3', { class: 'gap' }, title), h('dl', {}, rows.map(([k, v]) => [h('dt', {}, k), h('dd', {}, v)])));

const curves = names => {
  if (!near) return [];
  return [['cpu', 'Processor', v => fix(v / near.cores, v / near.cores < 10 ? 1 : 0) + ' %'], ['mem', 'RAM', ram], ['io', 'Disk read and written', v => size(v) + '/s'], ['net', 'Network', v => size(v) + '/s']].map(([k, title, unit]) => {
    const lines = names.map(n => near.day.avg[`c.${k}:${n}`]).filter(Boolean); if (!lines.length) return null;
    const line = lines[0].map((_, i) => lines.some(l => l[i] !== null) ? sum(lines, l => l[i] || 0) : null), known = line.filter(x => x !== null); if (!known.length) return null;
    return h('div', { class: 'res' }, h('h3', {}, title), spark(known, 320, 60), h('p', { class: 'dim' }, text(`${tr('Now')} ${unit(known.at(-1))}, ${tr('peak')} ${unit(Math.max(...known))}`)));
  });
};

const draw = D => {
  const id = chosen(), n = id && AX.ui.nodes().find(x => x.id === id && x.containers);
  // The page of one service stands alone.
  $('services').hidden = $('falls').hidden = !!n || AX.ui.view() !== 'services';
  if (!n) return put('svcpage');
  const T = D.traffic, names = n.containers.map(c => c.name), now = Object.fromEntries(D.measured.now);
  const flows = T ? T.flows.filter(x => x[2] === id) : [], times = T?.times[id];
  const own = D.space?.services.find(x => x.id === id), bases = D.databases.filter(d => names.includes(d.container));
  const copies = D.backups.services.filter(s => s.stack === id), updates = D.versions.filter(v => v.new && names.includes(v.name));
  const trouble = D.trouble.list.filter(r => r[5] === id && r[4] === null).slice(0, 8), fails = dependents(D, id);
  const behind = Object.entries(D.doors || {}).filter(([, d]) => d.login === id).map(([other]) => other), domains = D.domains?.[id] || [];
  const falls = kind => sum(D.server.falls.filter(f => f[1] === id && f[2] === kind), f => f[4]);
  const use = [
    flows.length > 0 && ['Requests, 24 h', num(sum(flows, x => x[3]))],
    flows.length > 0 && ['Failed', num(sum(flows.filter(x => x[1] === 'failed'), x => x[3]))],
    times && ['Typical answer', times[0] + ' ms'], times && ['Slowest 5 %', times[1] + ' ms'],
    now['mem:' + id] !== undefined && ['RAM', ram(now['mem:' + id])],
    own && ['Space', size(own.bytes)],
    ['Restarts by itself, 7 days', num(falls('restart'))], ['Out of memory, 7 days', num(falls('memory'))],
    ...bases.map(d => [text(d.kind), [text(size(sum(d.sizes.filter(x => x[1] === ''), x => x[2]))), AX.support(d)]]),
    updates.length > 0 && ['Open update', updates.map(v => h('div', {}, text(`${v.name} → ${v.latest} `), v.notes && h('a', { href: v.notes, rel: 'noopener noreferrer', target: '_blank' }, 'notes')))],
  ].filter(Boolean);
  const safety = [
    domains.length > 0 && ['Domains', domains.map(d => h('div', {}, text(d)))],
    domains.length > 0 && ['Login', n.door ? (n.door.open ? tr('partly') : tr('completely')) + ' · ' + nice(n.door.login) : tr('none before it')],
    fails.length > 0 && ['Fails with it', links(fails)],
    behind.length > 0 && ['Protects', links(behind)],
    ...copies.map(s => ['Backup', [s.borg ? tr`Borg ${long(D.at - s.borg)} old` : tr('never'), s.pi && tr`second copy ${long(D.at - s.pi)} old`].filter(Boolean).join(', ')]),
    D.backups.services.length > 0 && !copies.length && ['Backup', tr('Not listed on its own')],
  ].filter(Boolean);
  const conts = n.containers.map(c => {
    const r = c.rights, may = r ? [r.privileged && tr('privileged: may do everything on the server'), r.host && tr('network of the server'), r.capabilities.length > 0 && tr`extra rights: ${r.capabilities.join(', ')}`, (c.mounts || []).includes('/var/run/docker.sock') && tr('controls Docker'), r.user ? tr`runs as ${r.user}` : tr('runs as the user of the image')].filter(Boolean) : [];
    return h('li', {}, h('span', {}, h('b', {}, text(c.name)), h('small', {}, text([c.image, c.version].filter(Boolean).join(', '))), D.gate && h('small', {}, h('button', { 'data-log': c.name, 'data-k': 'log:' + c.name }, 'Programs and logs')), may.length > 0 && h('small', {}, text(may.join(' · '))), c.mounts?.length > 0 && h('small', {}, text(tr('Mounts') + ': ' + c.mounts.join(', '))), c.networks?.length > 0 && h('small', {}, text(tr('Networks') + ': ' + c.networks.join(', ')))), h('span', { class: c.state === 'up' && !AX.ui.away(n) ? 'dim' : 'new' }, text(AX.ui.away(n) ? AX.ui.tr('stopped') : c.status)));
  });
  put('svcpage', h('div', { class: 'head' }, h('div', {}, h('h2', {}, AX.ui.symbol(n), text(' ' + nice(id))), h('p', {}, h('a', { href: '#services' }, 'All services'), text(' · '), h('button', { 'data-go': id, 'data-k': 'sp:' + id }, 'Show on the map')), D.gate && h('p', { class: 'chips' }, [['start', 'Start'], ['restart', 'Restart'], ['stop', 'Stop']].filter(([what]) => what !== 'stop' || (id !== D.map.proxy && !behind.length)).map(([what, label]) => h('button', { 'data-act': what, 'data-key': id, 'data-k': what + ':' + id }, label))))),
    h('div', { class: 'grid2' }, curves(names)),
    h('div', { class: 'grid2' }, block('In use', use), block('Protection and dependencies', safety)),
    trouble.length > 0 && h('div', {}, h('h3', { class: 'gap' }, 'Disturbances'), h('ul', { class: 'log' }, trouble.map(r => h('li', {}, h('time', {}, stamp(r[1])), h('span', {}, text(r[3])), h('span', { class: 'dim' }, r[2] ? long(r[2] - r[1]) : tr('still open')))))),
    h('h3', { class: 'gap' }, 'Containers'), h('ul', { class: 'rows' }, conts));
};

const load = async () => {
  if (loading || !chosen() || (near && Date.now() / 1000 - near.at < 60)) return; loading = true;
  try { const r = await fetch('res.json', { cache: 'no-store', redirect: 'error' }); if (r.ok) { near = await r.json(); draw(AX.ui.data()) } } catch { /* the next look asks again */ } finally { loading = false }
};
AX.on('services', D => { draw(D); load() });

// The live logs of one container, only while the window is open.
let tail = null;
const shut = () => { tail?.close(); tail = null };
let showing = '';
const show = name => {
  showing = name;
  shut(); const box = $('logtext'); $('logh').textContent = name; box.textContent = tr('One moment.');
  $('logrange').hidden = $('logtext').hidden = false;
  put('logprocs'); $('logcopy').textContent = tr('Copy');
  $('logdlg').showModal();
  tail = new EventSource('/gate/live/stream?logs=' + encodeURIComponent(name) + ($('logrange').value && '&since=' + $('logrange').value));
  tail.addEventListener('log', e => { const said = JSON.parse(e.data).t; const low = box.scrollHeight - box.scrollTop - box.clientHeight < 40 || box.dataset.of !== name; box.textContent = said || tr('No lines.'); box.dataset.of = name; if (low) box.scrollTop = box.scrollHeight });
  tail.addEventListener('procs', e => { const cores = near?.cores || 1; put('logprocs', h('ul', { class: 'rows' }, JSON.parse(e.data).p.map(([program, share, bytes]) => h('li', {}, h('span', {}, h('b', {}, text(program))), h('span', {}, [share === null ? '' : fix(share / cores, share / cores < 10 ? 1 : 0) + ' %', ram(bytes)].filter(Boolean).join(' · ')))))) });
  tail.onerror = () => { if (tail?.readyState === 2) box.textContent = tr('No answer. The second lock has to be open.') };
  delete box.dataset.of;
};
document.addEventListener('click', e => { const name = e.target.closest?.('[data-log]')?.dataset.log; if (name) show(name) });
// Everything the window shows, programs first, for pasting elsewhere.
$('logcopy').addEventListener('click', async () => {
  const text = [$('logh').textContent, [...$('logprocs').querySelectorAll('li')].map(li => [...li.children].map(c => c.textContent).join('  ')).join('\n'), $('logtext').textContent].filter(Boolean).join('\n\n');
  try { await navigator.clipboard.writeText(text); $('logcopy').textContent = tr('Copied') } catch { $('logcopy').textContent = tr('Not copied') }
});
// V-767: every process of the server, by what the chart looked at shows.
const processes = by => {
  shut();
  $('logh').textContent = tr('Processes on the server'); $('logrange').hidden = $('logtext').hidden = true; $('logtext').textContent = '';
  put('logprocs'); $('logcopy').textContent = tr('Copy');
  $('logdlg').showModal();
  tail = new EventSource('/gate/live/stream?logs=_host');
  // The load is the mean of the last 30 seconds, and the order holds for ten:
  // a list that sorts itself anew with every look cannot be read. Those that
  // do nothing stand folded below a line.
  const seen = new Map(); let order = [], sorted = 0, open = false;
  tail.addEventListener('procs', e => {
    const cores = near?.cores || 1, mem = by === 'mem', at = Date.now();
    const now = new Map(JSON.parse(e.data).p.map(p => [p[0] + ' ' + p[4], p]));
    for (const [key, p] of now) if (p[1] !== null) seen.set(key, [...seen.get(key) || [], [at, p[1]]].filter(x => at - x[0] <= 30000));
    const load = key => { const l = seen.get(key); return l?.length ? l.reduce((a, x) => a + x[1], 0) / l.length / cores : undefined };
    const weight = key => mem ? now.get(key)[2] : load(key) ?? 0;
    order = order.filter(key => now.has(key));
    order.push(...[...now.keys()].filter(key => !order.includes(key)));
    // The first two looks have no load yet.
    if (at - sorted > 10000 || !seen.size) { order.sort((a, b) => weight(b) - weight(a) || now.get(b)[2] - now.get(a)[2]); if (seen.size) sorted = at }
    const idle = key => !mem && load(key) !== undefined && load(key) < .05;
    const row = key => { const [path, , bytes, count, unit] = now.get(key), share = load(key); return h('li', {}, h('span', {}, h('b', {}, text(path)), h('small', { class: 'dim' }, text([unitName(unit), count > 1 && `× ${count}`].filter(Boolean).join(' ')))), h('span', {}, mem ? ram(bytes) : share === undefined ? '…' : fix(share, share < 10 ? 1 : 0) + ' %')) };
    const rows = keys => h('ul', { class: 'rows procs' }, keys.map(row)), still = order.filter(idle);
    put('logprocs', [!mem && h('p', { class: 'dim' }, tr('Processor: mean of the last 30 seconds.')), rows(order.filter(key => !idle(key))),
      still.length > 0 && h('details', { class: 'fold', open, on: { toggle: e => { open = e.target.open } } }, h('summary', {}, tr`${num(still.length)} at 0.0 %`), rows(still))].filter(Boolean));
  });
  tail.onerror = () => { if (tail?.readyState === 2) put('logprocs', h('p', {}, tr('No answer. The second lock has to be open.'))) };
};
document.addEventListener('click', e => { const b = e.target.closest?.('[data-procs]'); if (b) processes(b.dataset.procs) });
$('logrange').addEventListener('change', () => { if (showing) { $('logdlg').close(); show(showing) } });
$('logshut').addEventListener('click', () => $('logdlg').close());
$('logdlg').addEventListener('close', shut);
}
