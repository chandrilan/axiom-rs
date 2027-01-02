// Resources (V-384): every curve of the server over one range, one cursor for
// all of them, and below what the containers or projects take of it.
'use strict';
// Everything of AXIOM is called the same way: 'AXIOM: what it does'. A job of
// the schedule runs in a unit with the time and the process behind its name.
const OWN = { tick: 'tick', web: 'web page', feed: 'live data', gate: 'second lock', count: 'traffic count', monitor: 'monitor' };
const unitName = name => {
  const own = name.match(/^axiom-(?:job-)?(.+?)(?:-\d+)*$/)?.[1];
  return !own ? name : 'AXIOM: ' + (OWN[own] ? AX.ui.tr(OWN[own]) : own);
};
{
const { h, s, put, $, num, fix, size, ram, clock, date, tr, sum, nice, stamp, long } = AX.ui;
const RANGES = [['m1', '1 min'], ['m10', '10 min'], ['m30', '30 min'], ['hour', '1 h'], ['h6', '6 h'], ['h12', '12 h'], ['day', '24 h'], ['week', '7 d'], ['month', '30 d'], ['quarter', '3 mo'], ['half', '6 mo'], ['year', '1 y'], ['all', 'All']];
const percent = v => fix(v, v < 10 ? 1 : 0) + ' %', rate = v => size(v) + '/s', degrees = v => fix(v, 0) + ' °C';
// What a container has: the unit, and the chart of the server it belongs on.
const KINDS = { cpu: ['Processor', percent, 'cpu'], mem: ['RAM', ram, 'mem'], swap: ['Swap', ram, 'swap'], io: ['Disk read and written', rate, 'disk'], net: ['Network', rate, 'netc'], psi: ['Waiting', percent, 'psi'] };
const per_volume = what => [[`vol.${what}.system`, 'System disk', '--line1'], [`vol.${what}.data`, 'Data disk', '--traffic'], [`vol.${what}.backup`, 'Backup disk', '--backup']];
const light = col => `color-mix(in srgb, var(${col}) 45%, var(--foam))`;
// Chart: title, unit, lines of [key, name, colour].
const CHARTS = [
  ['cpu', 'Processor', percent, [['cpu', 'Processor', '--line1'], ['iowait', 'Waiting for disks', '--backup']]],
  ['mem', 'RAM', ram, [['mem.used', 'Used', '--needs'], ['mem.cache', 'Files kept in RAM', '--line2']]],
  ['psi', 'Time spent waiting', percent, [['psi.cpu', 'For the processor', '--line1'], ['psi.mem', 'For RAM', '--needs'], ['psi.io', 'For disks', '--backup']]],
  ['swap', 'Swap', ram, [['swap.used', 'Swap used', '--rose']]],
  ['load', 'Load', v => fix(v, 2), [['load', 'Load', '--line1']]],
  ['disk', 'Disk read and written', rate, [['disk.read', 'Read', '--traffic'], ['disk.write', 'Written', '--backup']]],
  // One card per disk (V-723).
  ...[['system', 'System disk: read and written'], ['data', 'Data disk: read and written'], ['backup', 'Backup disk: read and written']].map(([d, title]) => ['io.' + d, title, rate, [['vol.read.' + d, 'Read', '--traffic'], ['vol.write.' + d, 'Written', '--backup']]]),
  ['use', 'Space used', percent, [['use.system', 'System disk', '--line1'], ['use.data', 'Data disk', '--traffic'], ['use.backup', 'Backup disk', '--backup']], 100],
  ['busy', 'Disk in use', percent, per_volume('busy'), 100],
  ['iotime', 'Time of reads and writes', percent, per_volume('time')],
  ['queue', 'Queue depth', v => fix(v, v < 10 ? 2 : 0), per_volume('queue')],
  ['wait', 'Time for one read or write', v => fix(v, v < 10 ? 1 : 0) + ' ms', per_volume('await')],
  // From the counting table of AXIOM in the firewall (V-674): the internet
  // and the home network apart (V-722). The VPN is in no sum: its packets are
  // already counted on the card they pass.
  ['net', 'Network: internet', rate, [['net.internet.in', 'Received', '--line2'], ['net.internet.out', 'Sent out', '--traffic']]],
  ['nethome', 'Network: home network', rate, [['net.home.in', 'Received', '--line2'], ['net.home.out', 'Sent out', '--traffic']]],
  // Where the two were not counted apart: no `nft`, or before it was.
  ['netall', 'Network: all network cards', rate, [['net.in', 'Received', '--line2'], ['net.out', 'Sent out', '--traffic']]],
  // What has added up in the time shown (V-713).
  ['netsum', 'Internet, added up', size, [['sum.net.internet.in', 'Received', '--line2'], ['sum.net.internet.out', 'Sent out', '--traffic']]],
  ['nethomesum', 'Home network, added up', size, [['sum.net.home.in', 'Received', '--line2'], ['sum.net.home.out', 'Sent out', '--traffic']]],
  // Only split by container or project: it has no line of the server, and it
  // holds traffic between containers, so it never stands under "Total" (V-727).
  ['netc', 'Network of the containers', rate, []],
  ['temp', 'Temperature', degrees, [['temp.cpu', 'Processor', '--bad'], ['temp.disk', 'Warmest disk', '--line1']]],
  ['sensors', 'All sensors', degrees, 'temp.'],
  ['fans', 'Fans', v => num(Math.round(v)) + ' rpm', 'fan.'],
  // Only the ranges up to a day have these two: at the end, so that no other chart moves.
  ['req', 'Requests', v => num(Math.round(v)), [['req', 'Requests', '--traffic'], ['req.bad', 'Failed', '--bad']]],
  ['slow', 'Slowest 5 % of answers', v => num(Math.round(v)) + ' ms', [['req.slow', 'Slowest 5 % of answers', '--needs']]],
];
// The page shows the main charts of each area (V-530); what belongs to it opens
// behind "Details". "All charts" lays every one out, by area. Under a split by
// container the disks are the chart of all of them, which can be split.
const AREAS = [
  ['Processor', ['cpu'], ['psi', 'load']],
  ['RAM', ['mem'], ['swap']],
  ['Network', ['net', 'netall'], ['netsum', 'nethome', 'nethomesum', 'netc', 'req', 'slow']],
  ['Disks', ['io.system', 'io.data', 'io.backup'], ['busy', 'wait', 'queue', 'iotime', 'disk']],
  ['Space used', ['use'], []],
  ['Temperature', ['temp'], ['sensors', 'fans']],
];
// Under a split by container the disks are the chart of all of them, which can be split.
const areas_of = () => show === 'total' ? AREAS : AREAS.map(a => a[0] === 'Disks' ? [a[0], ['disk'], [...a[1], ...a[2].filter(x => x !== 'disk')]] : a);
// The cards of the server that have a footer line for each of their two curves.
const PAIRS = ['net', 'nethome', 'netall', 'io.system', 'io.data', 'io.backup'];
let every_chart = false, detail = '';
// What a chart shows, behind its question mark.
const HELP = {
  cpu: 'How much of all processor cores is at work.',
  mem: 'RAM in use by programs.',
  psi: 'The share of the time in which at least one program had to wait: for a free core, for RAM, or for a disk. Near 0 % is good; steady high values mean that resource is too small or too slow.',
  swap: 'RAM contents moved out to disk. A little is normal; if it grows and waiting for RAM rises, there is too little RAM.',
  load: 'How many tasks run or wait for a core or a disk, on average. Above the number of cores, tasks queue up.',
  disk: 'What all disks together read and write per second.',
  netsum: 'Everything received from and sent to the internet since the left edge, added up: the curve rises with what goes through.',
  nethomesum: 'Everything received from and sent to devices in the home network since the left edge, added up.',
  net: 'What the server exchanges with the internet through its network cards, by the address at the other end. A dashed line is the speed of your line, if it is set.',
  nethome: 'What the server exchanges with devices in the home network.',
  netall: 'What goes through the network cards of the server, to the internet and the home network together: shown where the two were not counted apart.',
  ...Object.fromEntries(['io.system', 'io.data', 'io.backup'].map(id => [id, 'What this disk reads and writes per second. For a mirror both disks count: a write goes to both.'])),
  use: 'How full each disk is.',
  busy: 'The share of the time in which a disk had something to read or write. Near 100 % it is the bottleneck. Of a mirror the busier disk counts.',
  iotime: 'The time all reads and writes took together, against the time that passed. Above 100 % several ran at once. Of a mirror the busier disk counts.',
  queue: 'How many reads and writes were under way or waiting at once, on average. Of a mirror the busier disk counts.',
  wait: 'How long one read or write takes on average, with the queue before it. An SSD takes about 1 ms, a hard disk 10 to 20 ms; much more means it is overloaded or failing.',
  netc: 'Containers on the network of the host are missing here: they have no values of their own.',
  temp: 'The temperature of the processor as a whole and of the warmest disk. Single sensors inside them can be hotter: they are under "All sensors".',
  sensors: 'Every temperature sensor the hardware reports.',
  fans: 'Turns per minute of every fan the hardware reports.',
  req: 'Requests to the reverse proxy in five minutes, and how many of them failed.',
  slow: 'Within five minutes 95 of 100 answers were faster than this.',
};
// Added while the lines it speaks of are drawn: not under a split (V-726).
const HELP_TOTAL = {
  cpu: '"Waiting for disks" is time in which a core had nothing to do but wait for a disk.',
  mem: '"Files kept in RAM" speeds up reading and is given back as soon as a program needs it: it counts as free.',
};
// Both ways of the containers' network, or the one that is chosen.
const HELP_WAY = {
  net: 'What the containers receive and send, added up, also among each other: the same data counts at both ends, so the sum is far more than what leaves the server.',
  rx: 'What the containers receive, also from each other.',
  tx: 'What the containers send, also to each other.',
};
// Added to the explanation while the chart is split by container.
const HELP_SPLIT = {
  cpu: 'Stacked: what each container uses; "Host" is what runs outside of containers.',
  mem: 'Stacked: what each container holds; "Host" is what runs outside of containers.',
  swap: 'Stacked: what each container has swapped out; "Host" is what runs outside of containers.',
  psi: 'One line for each of the five that waited most, with the longest of its three waits.',
  disk: 'Stacked: read and written of each container, added up.',
};
const HELP_PROJECT = {
  cpu: 'Stacked: what each project uses; "Host" is what runs outside of containers.',
  mem: 'Stacked: what each project holds; "Host" is what runs outside of containers.',
  swap: 'Stacked: what each project has swapped out; "Host" is what runs outside of containers.',
  psi: 'One line for each of the five projects that waited most; of each the container with the longest wait counts.',
  disk: 'Stacked: read and written of each project, added up.',
};
const HELP_HOST = {
  ...Object.fromEntries(['cpu', 'mem', 'swap'].map(id => [id, 'Stacked: what each service of the host uses, all containers together on top.'])),
  psi: 'One line for each of the five that waited most, with the longest of its three waits.',
  disk: 'Stacked: read and written of each service of the host, added up, all containers together on top.',
};
// Added where the containers may leave the picture.
const HELP_SCALE = {
  host: 'The scale fits the host: the containers may reach beyond it.',
};
// The charts whose explanation is open.
const asked = new Set();
// The short ranges, in values of seconds.
const SHORT = { m1: 60, m10: 600, m30: 1800, hour: 3600 }; // seconds
// What a value of the stream holds behind its time, then every container.
const COLUMNS = ['cpu', 'mem.used', 'swap.used', 'disk.read', 'disk.write', 'load', 'net.in', 'net.out', 'psi.cpu', 'psi.mem', 'psi.io', 'iowait', 'mem.cache', 'net.internet.in', 'net.internet.out', 'net.home.in', 'net.home.out'];
const EACH = ['cpu', 'mem', 'swap', 'io', 'net', 'psi', 'rx', 'tx'];
const keep = (k, v) => { try { localStorage.setItem(k, v) } catch { /* only for this visit */ } };
const kept = (k, list, other) => { try { const v = localStorage.getItem(k); return list.includes(v) ? v : other } catch { return other } };
const SHOW = [['total', 'Total'], ['container', 'Containers'], ['project', 'Projects'], ['host', 'Host']];
// Every visit begins with the last hour.
let span = 'hour', kind = 'cpu';
// Whether the charts show the server, or what every container, project or
// service of the host takes.
let show = kept('axiom-show', SHOW.map(x => x[0]), kept('axiom-stacked', ['1'], '') ? 'container' : 'total');
// How far back the dashed line can lie, in seconds.
const DAY_ = [[86400, 'One day before'], [604800, 'One week before']];
// The ranges cut from the last day, with their steps of five minutes.
const OF_DAY = { h6: 72, h12: 144, day: 288 };
const BEFORE = { h6: DAY_, h12: DAY_, hour: [[86400, 'One day before'], [604800, 'One week before']], day: [[86400, 'One day before'], [604800, 'One week before']], week: [[604800, 'One week before']] };
let against = 0, pick = 0, pointed = '', live = [], near = null, far = null, fine = null, chosen = '', cursor = null, drawn = [], loading = false, zoom = 1, centre = 1;
// Whether the scales end at what there is instead of fitting the values.
let full_scale = kept('axiom-scale', ['full'], '') === 'full';
// Whose list stands below the charts: under "Total" that of the containers.
const group_ = () => show === 'total' ? 'container' : show;
// The kinds that are measured for each service of the host: no network.
const HOSTED = ['cpu', 'mem', 'swap', 'io', 'psi'];
// By what takes the most processor each name gets a colour far from those
// before it, light and dark by turns: neighbours are told apart, and a name
// has the same colour in every chart and list.
let hues = new Map(), ranks = new Map();
// The moment whose containers are listed below a chart, as { id, t, follow },
// and whether a narrow screen shows all of them (V-475). With `follow` the
// list wanders with the mouse until a click holds it (V-486).
let held = null, every = false;
const narrow = matchMedia('(max-width:640px)');
const heldAt = v => { const i = held ? Math.round((held.t - v.start) / v.step) : -1; return i >= 0 && i < v.n ? i : null };
const rank = v => {
  hues = new Map(); ranks = new Map();
  for (const group of ['container', 'project', 'host']) {
    const list = users(v, 'cpu', group);
    list.forEach((x, i) => { if (!hues.has(x.name)) { hues.set(x.name, Math.round(i * 137.5) % 360); ranks.set(x.name, i) } });
  }
};
const colour = name => `hsl(${hues.get(name) ?? [...name].reduce((a, c) => a + c.charCodeAt(0), 0) * 47 % 360} 70% ${(ranks.get(name) ?? 0) % 2 ? 42 : 60}%)`;

// Looking back (V-552): where the window of these ranges begins, null for the
// present one; its length and step in seconds.
const WINDOWS = { hour: [3600, 60], h6: [21600, 300], h12: [43200, 300], day: [86400, 300], week: [604800, 3600] };
let since = null, old = null, asking = '', gone = '';
const address_ = () => { const [whole, step] = WINDOWS[span]; return `/gate/live/past?from=${since}&step=${step}&n=${whole / step}` };
const lookBack = async () => {
  if (since === null || !WINDOWS[span]) return;
  // What was refused is asked for again only by `load`, not by every drawing.
  const url = address_(); if (old?.url === url || asking === url || gone === url) return;
  asking = url;
  try { const found = await read(url); old = { url, found }; gone = '' } catch { gone = url }
  if (asking === url) { asking = ''; paint() }
};
const moveTo = from => {
  const whole = WINDOWS[span][0], now = Date.now() / 1000;
  since = from === null || from + whole >= now ? null : Math.round(from);
  cursor = null; zoom = 1; gone = ''; paint();
};

// The chosen range as { start, step, n, avg, max }.
const view = () => added(ranged());
// So many seconds of a step have passed: the running one is not over, and its
// average does not stand for the rest of it. The newest moment is looked up
// once for a line: it goes through everything measured.
const lasting = v => {
  const now = Math.max(near?.at || 0, live.at(-1)?.[0] || 0, fineEnd());
  return i => now ? Math.max(0, Math.min(v.step, now - v.start - i * v.step)) : v.step;
};
const amount = (v, line) => { const lasted = lasting(v); return sum(line.map((x, i) => (x || 0) * lasted(i)), x => x) };
// The rates of the network, summed up from the first moment shown.
const added = v => {
  if (!v) return v;
  const lasted = lasting(v);
  for (const key of ['net.internet.in', 'net.internet.out', 'net.home.in', 'net.home.out']) {
    const line = v.avg[key]; if (!line || !known(line).length) continue;
    let all = 0;
    v.avg['sum.' + key] = line.map((x, i) => x === null || x === undefined ? null : all += x * lasted(i));
  }
  return v;
};
const ranged = () => {
  let v;
  if (since !== null && WINDOWS[span]) {
    if (old?.url !== address_()) return null;
    const { start, step, avg, max } = old.found, [whole] = WINDOWS[span];
    v = { start, step, n: whole / step, avg: { ...avg }, max: { ...max } };
    return coarse(zoom > 1 ? window_(v) : v);
  }
  if (SHORT[span]) {
    v = seconds(SHORT[span]);
    if (!v) return null;
    without(v);
    requests(v);
  } else {
    const whole = OF_DAY[span] ? near?.day : span === 'week' ? far?.week : far?.days;
    if (!whole) return null;
    const length = Math.max(0, ...Object.values(whole.avg).map(x => x.length));
    const most = OF_DAY[span] || (span === 'week' ? 168 : span === 'month' ? 30 : span === 'quarter' ? 91 : span === 'half' ? 182 : span === 'year' ? 365 : length);
    let from = Math.max(0, length - most), to = length;
    const picked = pick && periods()[pick - 1]; if (picked) [from, to] = [picked.from, picked.to];
    const cut = o => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, v.slice(from, to)]));
    v = { start: whole.start + from * whole.step, step: whole.step, n: to - from, avg: cut(whole.avg), max: cut(whole.max) };
    if (OF_DAY[span]) requests(v);
  }
  if (against && BEFORE[span]) compare(v, against);
  return coarse(zoom > 1 ? window_(v) : v);
};
// Values of seconds or minutes make a fur of a long range: so many are
// put together that about 150 points remain; of the highest values the highest.
// An hour of them gets one point a minute, on the full minute: load that comes
// back every minute then falls into every point alike (V-430).
const coarse = v => {
  const minute = v.step < 60 && v.n * v.step >= 3600;
  const by = minute ? Math.round(60 / v.step) : Math.ceil(v.n / 150);
  if (by < 2) return v;
  const lead = minute ? Math.round((v.start % 60) / v.step) : 0, n = Math.ceil((v.n + lead) / by);
  // What did not always run counts over every value of the server. Hundreds of
  // lines go through here at every choice of a range: plain loops.
  const cut = (o, highest) => {
    if (!o) return o;
    const over = Array(n).fill(0);
    o.cpu?.forEach((x, i) => { if (x !== null && x !== undefined) over[Math.floor((i + lead) / by)]++ });
    return Object.fromEntries(Object.entries(o).map(([k, line]) => {
      if (!line) return [k, line];
      const part = PART_TIME.test(k), into = Array(n).fill(null);
      for (let i = 0; i < n; i++) {
        let all = 0, many = 0, high = -Infinity;
        for (let j = Math.max(0, i * by - lead), end = Math.min(line.length, (i + 1) * by - lead); j < end; j++) { const x = line[j]; if (x !== null && x !== undefined) { all += x; many++; if (x > high) high = x } }
        if (many) into[i] = highest ? high : all / (part ? Math.max(over[i], many) : many);
      }
      return [k, into];
    }));
  };
  return { start: v.start - lead * v.step, step: v.step * by, n, avg: cut(v.avg), max: cut(v.max, true), before: cut(v.before), raw: v };
};
// Values of seconds: the last hour from the second lock, then what the stream
// brought. What neither has, comes from the values of one minute.
const length = o => Math.max(0, ...Object.values(o.avg).map(x => x.length));
// A line of the second lock is the average of the step before it (V-574).
const fineEnd = () => fine ? fine.start + (length(fine) - 1) * fine.step : 0;
// So far apart two values of the stream are still neighbours.
const NEAR = 15;
const seconds = whole => {
  const minute = near?.hour, step = whole > 60 ? 5 : 1, n = whole / step;
  const known_ = Math.max(fineEnd(), live.length ? live.at(-1)[0] : 0);
  const end = known_ ? Math.ceil(known_ / step) * step : minute ? minute.start + length(minute) * minute.step : 0;
  if (!end) return null;
  const start = end - n * step, avg = {}, max = {};
  const line = (into, k) => into[k] || (into[k] = Array(n).fill(null));
  const take = (from, to, part, offset) => {
    for (const [k, x] of Object.entries(from?.[part] || {})) {
      const into = line(to, k);
      for (let i = 0; i < n; i++) into[i] ??= x[Math.floor((start + i * step - offset.start) / offset.step)] ?? null;
    }
  };
  if (fine) { const before = { start: fine.start - fine.step, step: fine.step }; take(fine, avg, 'avg', before); take(fine, max, 'max', before) }
  // A value of the stream stands for the time since the one before; where
  // several share a step, each counts with its part of it. Up to an hour of
  // every second and every container goes through here: each name is looked up
  // once, not once for each value.
  const sums = new Map(), server = [], named = new Map();
  const sink = k => { let of = sums.get(k); if (!of) sums.set(k, of = { all: new Float64Array(n), part: new Float64Array(n), high: new Float64Array(n).fill(-Infinity) }); return of };
  const add = (of, i, value, part) => { of.all[i] += value * part; of.part[i] += part; if (value > of.high[i]) of.high[i] = value };
  let last = null;
  for (const r of live) {
    const t = r[0], from = last !== null && t - last <= NEAR ? last : t - 1; last = t;
    if (t <= start) continue;
    for (let i = Math.max(0, Math.floor((from - start) / step)); i < n && start + i * step < t; i++) {
      const part = Math.min(t, start + (i + 1) * step) - Math.max(from, start + i * step); if (part <= 0) continue;
      for (let c = 0; c < COLUMNS.length; c++) if (r[c + 1] !== null) add(server[c] ||= sink(COLUMNS[c]), i, r[c + 1], part);
      const each = r[COLUMNS.length + 1];
      for (const name in each) {
        // "@name" is a service of the host: as a container, without both ways
        // of the network.
        const of = each[name], unit = name[0] === '@', kinds = unit ? 6 : EACH.length;
        let own_ = named.get(name); if (!own_) named.set(name, own_ = []);
        for (let c = 0; c < kinds; c++) if (of[c] !== null) add(own_[c] ||= sink(unit ? `u.${EACH[c]}:${name.slice(1)}` : `c.${EACH[c]}:${name}`), i, of[c], part);
      }
    }
  }
  const cpu = sums.get('cpu');
  for (const [k, of] of sums) {
    const into = line(avg, k), most = COLUMNS.includes(k) ? line(max, k) : null, shared = PART_TIME.test(k) && cpu;
    for (let i = 0; i < n; i++) {
      if (!of.part[i]) continue;
      into[i] = of.all[i] / (shared ? Math.max(of.part[i], cpu.part[i]) : of.part[i]);
      if (most) most[i] = of.high[i];
    }
  }
  take(minute, avg, 'avg', minute); take(minute, max, 'max', minute);
  // What is measured once a minute holds until the next value is due (V-724):
  // without it the newest stretch, or the whole short view, would be empty.
  for (const lines of [avg, max]) for (const [k, into] of Object.entries(lines)) {
    if (sums.has(k) || PART_TIME.test(k) || !minute?.avg[k]) continue;
    const at = minute.avg[k].findLastIndex(x => x !== null), until = minute.start + (at + 1) * minute.step;
    if (at < 0) continue;
    for (let i = 0; i < n; i++) if (start + i * step >= until && start + i * step < until + 90) into[i] ??= minute[lines === avg ? 'avg' : 'max'][k][at];
  }
  return { start, step, n, avg, max };
};
// Values that were missed, while the page was away or just opened, are asked
// for again, until the second lock has them.
let missed = 0, asked_at = 0;
// So long the values of the stream are kept, a minute more than the second lock
// keeps them: what is older, its hour has, which comes anew every minute.
const LIVE = 660;
// A new value draws the short ranges again only as often as it can be seen: a
// point of the last hour is a minute. And never while a finger is on the screen
// or the page is being scrolled, which would stutter.
const EVERY = { m1: 1, m10: 5, m30: 10, hour: 10 };
let drawn_at = 0, fingers = false, moving = 0;
const due = now => Math.abs(now - drawn_at) >= EVERY[span] && !fingers && performance.now() - moving > 400;
addEventListener('touchstart', () => { fingers = true }, { passive: true });
for (const on of ['touchend', 'touchcancel']) addEventListener(on, e => { fingers = e.touches.length > 0 }, { passive: true });
addEventListener('scroll', () => { moving = performance.now() }, { passive: true, capture: true });
AX.second = row => {
  if (live.length && row[0] <= live.at(-1)[0]) return;
  const before = live.length ? live.at(-1)[0] : fineEnd();
  if (before && row[0] - before > NEAR) missed = row[0];
  live = [...live.filter(r => r[0] > row[0] - LIVE), row]; if (SHORT[span] && due(row[0])) { drawn_at = row[0]; paint() }
  if (SHORT[span] && missed > fineEnd() && row[0] - asked_at >= 10) {
    asked_at = row[0];
    read('/gate/live/seconds').then(found => { if (found) takeFine(found); paint() }).catch(() => { /* the next value asks again */ });
  }
};
// The second lock's answer: the hour, and the values of the stream it still
// keeps in memory, so that a page loaded again is as fine as before (V-575).
const takeFine = found => {
  fine = found; if (!found?.recent) return;
  const have = new Set(live.map(r => r[0]));
  live = [...found.recent.filter(r => !have.has(r[0])), ...live].sort((a, b) => a[0] - b[0]);
};
// AXIOM's own feed works harder while somebody looks: left out of the short
// curves, unless it is asked for (V-575).
let own = (() => { try { return localStorage.getItem('axiom-own') !== 'off' } catch { return true } })();
const without = v => {
  if (own) return v;
  for (const [unit, column, per] of [['u.cpu:axiom-feed', 'cpu', near?.cores || 1], ['u.mem:axiom-feed', 'mem.used', 1]]) {
    const line = v.avg[unit]; if (!line) continue;
    for (const part of [v.avg, v.max]) if (part[column]) part[column] = part[column].map((x, i) => x === null || !line[i] ? x : Math.max(0, x - line[i] / per));
    delete v.avg[unit];
  }
  return v;
};
// The page shows one minute: the server then reads every second (V-574).
AX.fine = () => AX.ui.view() === 'resources' && span === 'm1';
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
  // A value of five minutes counts for every finer step inside it.
  const each = (t, set) => { for (let i = Math.max(0, at(t)); i < v.n && v.start + i * v.step < t + 300; i++) set(i) };
  for (const b of T.bins) each(b[0], i => { n[i] = (n[i] || 0) + b[1]; bad[i] = (bad[i] || 0) + b[2] });
  for (const [t, q] of Object.entries(T.slow)) if (q[1] !== null) each(+t, i => { slow[i] = Math.max(slow[i] || 0, q[1]) });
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
    ...(T?.updates || []).filter(u => inside(u.at, u.at + 1)).map(u => [u.at, u.at, tr('Update'), 'var(--needs)']),
    ...(D?.server.falls || []).filter(f => inside(f[6], f[6] + 1)).map(f => [f[6], f[6], f[0] + ' ' + tr(f[2] === 'memory' ? 'ran out of memory' : 'was started again'), 'var(--warn)']),
  ];
};
// The work of the nights, shaded behind the curves of the short ranges.
const work = v => v.step > 3600 ? [] : (AX.ui.data()?.nights || []).filter(x => x[4] - x[3] >= 60 && x[4] > v.start && x[3] < v.start + v.n * v.step).map(x => [x[3], x[4], x[1]]);
const when = (v, i) => { const t = v.start + i * v.step; return v.step >= 86400 ? date(t) : v.step >= 3600 ? date(t) + ', ' + clock(t) : v.step < 60 ? new Date(t * 1000).toLocaleTimeString('de-DE') : clock(t) };
const known = list => list.filter(x => x !== null && x !== undefined);
// A moment stands for the time of its point: every number in its list is of
// that section.
const section = (v, i) => ({ from: Math.round(v.start + i * v.step), long: v.step });
// The charts of what is noted for each program, and its column in a minute.
const PROCS = { cpu: 0, mem: 1, swap: 2, disk: 3 };
// Whether the rows at 0.0 % are unfolded.
let idleOpen = false;
// Rows of a list whose programs are opened: all are shut until asked for.
const opened = new Set();
// The files with the programs: of each hour its minutes, kept 7 days, and of
// each day its sums, kept for good.
const files = new Map();
const file = (name, fresh) => {
  const had = files.get(name);
  // One that did not come is asked for again as well.
  if (!had || ((fresh || had.data === null) && Date.now() - had.at > 60000)) {
    const next = { at: Date.now(), data: had?.data }; files.set(name, next);
    fetch(name.startsWith('/') ? name : 'procs/' + name, { cache: 'no-store', redirect: 'error' }).then(r => r.ok ? r.json() : null).catch(() => null).then(d => { next.data = d; point(cursor, true) });
  }
  return files.get(name).data;
};
// The programs of a section as { day, list }, each with its means and highest
// values; undefined while a file is on its way.
const programs = asked_ => {
  let sec = asked_;
  const now = Date.now() / 1000, to = sec.from + sec.long, found = new Map();
  const add = (path, unit, count, means, most) => {
    const key = path + ' ' + unit, f = found.get(key) || { path, unit, count: 0, means: [0, 0, 0, 0], most: [0, 0, 0, 0] };
    f.count = Math.max(f.count, count); means.forEach((x, n) => { f.means[n] += x; f.most[n] = Math.max(f.most[n], most[n]) }); found.set(key, f);
  };
  // In the ranges of seconds the looks of the feed, if the second lock is
  // open and it was within the last hour; else the minute around it.
  if (sec.long < 60 && sec.from > now - 3900) {
    const looks = file(`/gate/live/programs?from=${sec.from}&to=${Math.ceil(sec.from + sec.long)}`, sec.from + sec.long > now - 20);
    if (looks === undefined) return;
    if (looks?.length) {
      const part = ([t, seconds]) => Math.max(0, Math.min(t, sec.from + sec.long) - Math.max(t - seconds, sec.from));
      const within = looks.filter(x => part(x) > 0), whole = sum(within, part) || 1;
      for (const look of within) for (const [path, cpu, mem, count, unit, swap, disk] of look[2]) {
        const all = [cpu, mem, swap, disk]; add(path, unit, count, all.map(x => x * part(look) / whole), all);
      }
      return { day: false, measured: sum(within, x => x[1]), list: [...found.values()] };
    }
  }
  if (sec.long < 60) sec = { from: sec.from - sec.from % 60, long: 60 };
  if (sec.long < 86400 && sec.from >= now - 7 * 86400) {
    const hours = [];
    for (let t = sec.from - sec.from % 3600; t < to; t += 3600) hours.push(file(t + '.json', t + 3600 > now - 120));
    if (hours.some(x => x === undefined)) return;
    const noted = hours.flatMap(x => x || []);
    let minutes = noted.filter(m => m[0] >= sec.from && m[0] < to);
    // I-15: the newest point can be there before its programs are: then the
    // minute noted last.
    if (!minutes.length && to > now - 60) minutes = noted.filter(m => m[0] >= sec.from - 120 && m[0] < sec.from).slice(-1);
    for (const [, list] of minutes) for (const [path, cpu, mem, count, unit, swap = 0, disk = 0] of list) {
      const all = [cpu, mem, swap, disk]; add(path, unit, count, all.map(x => x / minutes.length), all);
    }
    return { day: false, measured: sec.long, list: [...found.values()] };
  }
  // A point of a long range is several days: each counts with its minutes.
  const days = [];
  for (let t = sec.from - sec.from % 86400; t < Math.min(to, now); t += 86400) days.push(file(`day-${t}.json`, t + 86400 > now - 120));
  if (days.some(x => x === undefined)) return;
  const minutes = sum(days, x => x?.n || 0);
  for (const day of days) for (const [path, unit, count, sums, most] of day?.p || []) add(path, unit, count, sums.map(x => x / minutes), most);
  return { day: true, list: [...found.values()] };
};
const middle = list => { const k = known(list); return k.length ? sum(k, x => x) / k.length : null };

// What has no value while it does not run: containers, programs, services.
const PART_TIME = /^[cpu]\./;
// Containers or projects with their line of one kind, the largest first.
const users = (v, k, group) => {
  const of = new Map(), prefix = group === 'host' ? `u.${k}:` : `c.${k}:`;
  for (const [key, line] of Object.entries(v.avg)) {
    if (!key.startsWith(prefix) || !known(line).length) continue;
    const container = key.slice(prefix.length), name = group === 'project' ? near.projects[container] || container : container, have = of.get(name);
    // Times spent waiting cannot be added up: of a project the longest counts.
    of.set(name, have ? have.map((x, i) => line[i] === null ? x : k === 'psi' ? Math.max(x || 0, line[i]) : (x || 0) + line[i]) : line);
  }
  // Processor of a container counts one core; of the server all of them.
  // What did not run used nothing then (V-665).
  for (const [name, line] of of) of.set(name, line.map((x, i) => x ?? (v.avg.cpu?.[i] != null ? 0 : null)));
  return [...of].map(([name, line]) => ({ name, line: k === 'cpu' ? line.map(x => x === null ? null : x / near.cores) : line }))
    .sort((a, b) => (middle(b.line) || 0) - (middle(a.line) || 0));
};
const label = (name, group = group_()) => group === 'project' ? nice(name) : group === 'host' ? unitName(name) : name;
// The words of the filter; a name fits if it contains one of them. With no
// word, every name fits.
const words = () => $('resq').value.toLowerCase().split(/\s+/).filter(Boolean);
const fits = (name, group = group_()) => { const w = words(), text = label(name, group).toLowerCase(); return !w.length || w.some(x => text.includes(x)) };
const tone = c => c.startsWith('--') ? `var(${c})` : c;

// A soft curve through every point that never swings above or below two
// neighbours (monotone cubic, Fritsch-Carlson): smoother, and no value changes.
const at = p => p[0].toFixed(1) + ' ' + p[1].toFixed(1);
const smooth = p => {
  if (p.length < 3) return p.slice(1).map(q => 'L' + at(q)).join('');
  const slope = p.slice(1).map((q, i) => (q[1] - p[i][1]) / (q[0] - p[i][0]));
  const t = p.map((_, i) => !i ? slope[0] : i === p.length - 1 ? slope[i - 1] : slope[i - 1] * slope[i] <= 0 ? 0 : 2 / (1 / slope[i - 1] + 1 / slope[i]));
  return p.slice(1).map((q, i) => {
    const d = (q[0] - p[i][0]) / 3;
    return 'C' + at([p[i][0] + d, p[i][1] + t[i] * d]) + ' ' + at([q[0] - d, q[1] - t[i + 1] * d]) + ' ' + at(q);
  }).join('');
};

// The next round number at or above; memory counts in 1024.
const round_ = (x, base) => {
  const unit = base === 1024 ? 1024 ** Math.floor(Math.log(x) / Math.log(1024)) : 1, m = x / unit, ten = 10 ** Math.floor(Math.log10(m));
  return [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].find(f => f * ten >= m * .999) * ten * unit;
};
const STEPS = [10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400, 172800, 604800, 1209600, 2592000, 7776000, 15552000, 31536000];
// Round times for the axis, in the time of the browser.
const times = (v, count) => {
  const whole = v.n * v.step, every = STEPS.find(x => x >= whole / count) || STEPS.at(-1), off = new Date(v.start * 1000).getTimezoneOffset() * 60;
  const list = []; for (let t = Math.ceil((v.start - off) / every) * every + off; t <= v.start + (v.n - 1) * v.step; t += every) list.push(t);
  const text = t => every >= 2592000 ? new Date(t * 1000).toLocaleDateString(document.documentElement.lang || 'en', { month: 'short', year: '2-digit' }) : every >= 86400 ? date(t) : every < 60 ? new Date(t * 1000).toLocaleTimeString('de-DE') : clock(t);
  return list.map(t => [t, text(t)]);
};

// What a split chart adds up, where the server has two lines.
const BOTH = { disk: 'Read and written together', netc: 'Received and sent together, counted at both ends' };

// V-677: the containers' network together or one way only.
let way = 'net';
const WAYS = [['net', 'Both'], ['rx', 'Received'], ['tx', 'Sent out']];
const chart = (v, [id, title, unit, lines, top], large) => {
  if (typeof lines === 'string') {
    const all = Object.keys(v.avg).filter(k => k.startsWith(lines) && k !== 'temp.cpu' && k !== 'temp.disk').sort();
    lines = all.map(k => [k, k.slice(lines.length), colour(k)]);
  } else lines = lines.map(([k, name, col]) => [k, tr(name), col]);
  lines = lines.filter(l => known(v.avg[l[0]] || []).length);
  const k = Object.keys(KINDS).find(k => KINDS[k][2] === id);
  // A filter needs the single ones: under "Total" it shows the containers.
  const q = words().length > 0, mode = show === 'total' && q ? 'container' : show === 'host' && !HOSTED.includes(k) ? 'total' : show;
  const server_only = show !== 'total' && (mode === 'total' || !k) ? tr('Server only') : '';
  let shown = lines, areas = [], overlay = null, peak = null, highs = null, host_top = 0, note = server_only;
  // A choice without values in this range is not offered, and the chart stays.
  const ways = id === 'netc' ? WAYS.filter(w => w[0] === 'net' || users(v, w[0], mode === 'total' ? 'container' : mode).length) : [], shownWay = ways.some(w => w[0] === way) ? way : 'net';
  const split = mode !== 'total' && k ? users(v, id === 'netc' ? shownWay : k, mode) : [];
  if (split.length && id === 'psi') {
    // Times spent waiting cannot be added up: a line for each of the worst.
    const found = split.filter(x => fits(x.name, mode));
    shown = (found.length ? found : split).slice(0, 5).map(x => { const key = 'of:' + x.name; v.avg[key] = x.line; return [key, label(x.name, mode), colour(x.name), !found.length] });
    note = tr('The five that waited most');
  } else if (split.length) {
    // Where nothing was measured, the areas have a gap.
    const some = Array.from({ length: v.n }, (_, i) => split.some(x => x.line[i] !== null && x.line[i] !== undefined));
    let floor = Array(v.n).fill(0);
    // What does not fit the filter stays in the stack, but faded.
    const stack = (line, col, title, other, dim) => { const low = floor; floor = floor.map((y, i) => y + (line[i] || 0)); areas.push({ low, high: floor, some, line, col, title, other, dim }) };
    // The server, and what the other half of it takes: beside containers the
    // host, beside the services of the host all containers together.
    const server = !BOTH[id] && lines[0] && v.avg[lines[0][0]];
    const added_ = of => Array.from({ length: v.n }, (_, i) => sum(of, x => x.line[i] || 0));
    const others = mode === 'host' ? users(v, id === 'netc' ? shownWay : k, 'container') : [];
    const inside = added_(others), used = added_(split);
    const left = server && server.map((x, i) => x === null || x === undefined || !some[i] ? null : Math.max(0, x - used[i] - inside[i]));
    // At the bottom what no service accounts for, the kernel's part.
    if (left) stack(left, mode === 'host' ? 'color-mix(in srgb, var(--gone) 55%, var(--needs))' : 'var(--gone)', tr(mode === 'host' ? 'Kernel and unassigned' : 'Host'), mode === 'host' ? 'kernel' : 'host', !fits(tr(mode === 'host' ? 'Kernel and unassigned' : 'Host'), mode));
    // What hardly uses anything is drawn together, then the rest, the largest
    // on top.
    const total = sum(split, x => middle(x.line) || 0), small = split.filter(x => (middle(x.line) || 0) < total * .02 && !(q && fits(x.name, mode)));
    const rest = small.length > 1 ? small : [];
    if (rest.length) stack(added_(rest), 'var(--gone2)', tr('Rest'), '', q);
    for (const x of split.filter(x => !rest.includes(x)).sort((a, b) => (ranks.get(b.name) ?? 0) - (ranks.get(a.name) ?? 0))) stack(x.line, colour(x.name), label(x.name, mode), '', !fits(x.name, mode));
    // V-770: the containers lie on top of the services and may leave the
    // picture: the scale is that of the host.
    if (mode === 'host' && others.length) {
      host_top = Math.max(0, ...known(floor.filter((_, i) => some[i])));
      stack(inside, 'var(--gone)', tr('Containers'), 'containers', false);
    }
    // The highest value inside a point is not drawn behind the stack (V-436):
    // the box at a moment, "peak" and for the processor a strip below say it.
    if (server) { highs = v.max[lines[0][0]]; peak = Math.max(...known(highs)) }
    else if (v.raw) { const each = users(v.raw, k, mode); peak = Math.max(0, ...Array.from({ length: v.raw.n }, (_, i) => sum(each, x => x.line[i] || 0))) }
    shown = [];
    note = id === 'netc' && shownWay !== 'net' ? tr(shownWay === 'rx' ? 'Received' : 'Sent out') : BOTH[id] ? tr(BOTH[id]) : '';
  }
  if (!shown.length && !areas.length) return null;
  // What moved in the time shown, where the chart is of rates (V-712).
  if ((!note || note === server_only) && unit === rate) {
    const moved = shown.map(l => { const of = (v.raw || v).avg[l[0]], some = of && known(of); return some?.length && `${tr(l[1])} ${size(amount(v.raw || v, of))}` }).filter(Boolean).join(' · ').replace(/^./, x => tr('In the time shown') + ': ' + x);
    note = [server_only, moved].filter(Boolean).join(' · ');
  }
  if (k && chosen) { const one = users(v, k, group_()).find(x => x.name === chosen); if (one) overlay = [one.line, label(chosen)]; }
  // The scale follows the areas and lines alone: a higher dashed peak leaves
  // the picture at the top (V-487).
  // The speed of the internet line, down and up, in bytes a second (V-676).
  const limits = id === 'net' ? (near?.line || []).map((mbit, n) => mbit && { rate: mbit * 125000, col: n ? 'var(--traffic)' : 'var(--line2)', text: n ? tr`Line up ${mbit} Mbit/s` : tr`Line down ${mbit} Mbit/s` }).filter(Boolean) : [];
  const most = Math.max(1e-9, ...limits.map(l => l.rate), ...shown.flatMap(l => known(v.avg[l[0]] || [])), ...(host_top && !full_scale ? [host_top] : areas.at(-1)?.high || []), ...known(overlay?.[0] || []), ...shown.flatMap(l => known(v.before?.[l[0]] || [])));
  // Percentages fit the values, or always go up to 100: chosen under "⋯".
  // "100 %": the scale ends at what there is, where there is such a thing.
  const there = !full_scale ? 0 : unit === percent ? 100 : ['mem', 'swap'].includes(id) ? Math.max(0, ...known(v.avg[id + '.all'] || [])) : 0;
  const fitted = there ? 0 : host_top;
  const highest = there && most <= there * 1.005 ? there : !fitted && top || (unit === percent && most <= 100.5 ? Math.min(100, round_(most * 1.02, 1000)) : round_(most * 1.02, unit === ram ? 1024 : 1000));
  // At the full scale what is free of RAM or swap is part of the picture.
  const all_of = there && ['mem', 'swap'].includes(id) ? v.avg[id + '.all'] : null;
  const taken = all_of && (areas.length ? areas.at(-1).high.map((y, i) => areas.at(-1).some[i] ? y : null) : v.avg[id + '.used']);
  const free = i => all_of && taken?.[i] != null && all_of[i] != null ? Math.max(0, all_of[i] - taken[i]) : null;
  const single = shown.length === 1 && !areas.length && !overlay;
  // The grey parts of a list; under "Total" the two halves of the server.
  let parts = areas.filter(a => a.other && !a.dim).map(a => ({ other: a.other === 'host' || a.other === 'containers' ? a.other : a.other, title: a.title, line: a.line, col: a.col }));
  if (!areas.length && mode === 'total' && ['cpu', 'mem', 'swap'].includes(id)) {
    const inside = users(v, k, 'container'), server = v.avg[id === 'cpu' ? 'cpu' : id + '.used'];
    if (inside.length && server) {
      const boxes = server.map((x, i) => x == null ? null : sum(inside, y => y.line[i] || 0));
      parts = [{ other: 'containers', title: tr('Containers'), line: boxes, col: 'var(--gone)' }, { other: 'host', title: tr('Host'), line: server.map((x, i) => x == null ? null : Math.max(0, x - boxes[i])), col: 'var(--gone2)' }];
    }
  }
  const listable = areas.length > 0 || parts.length > 0;
  const now = h('b', {}), foot = h('p', { class: 'rfoot' }), values = [];
  const entry = (name, col) => { const value = h('em', {}); values.push(value); return h('span', {}, h('i', { css: { background: col } }), document.createTextNode(name), value) };
  const legend = !single && !areas.length && h('p', { class: 'legend' }, shown.map(l => entry(l[1], tone(l[2]))), areas.map(a => entry(a.title, a.col)), overlay && entry(overlay[1], 'var(--foam)'));
  const svg = s('svg', { class: 'rchart', role: 'img', 'aria-label': tr(title) });
  // On a narrow screen nothing floats over the chart: the list below is all.
  const tip = areas.length > 0 && !narrow.matches && h('div', { class: 'rtip', hidden: true });
  const listed = listable && h('div', { class: 'rall', hidden: true });
  const why = h('button', { class: 'rfull', 'data-help': id, 'data-k': 'help:' + id, title: tr('What is this?'), 'aria-label': tr('What is this?'), 'aria-expanded': String(asked.has(id)) }, '?');
  const full = h('button', { class: 'rfull', 'data-big': id, 'data-k': 'big:' + id, title: tr('Enlarge'), 'aria-label': tr('Enlarge') }, '⛶');
  const box = h('div', { class: 'res' }, h('div', { class: 'rhead' }, h('h3', {}, tr(title)), note && h('small', {}, document.createTextNode(note)), why, full, now), ways.length > 1 && h('div', { class: 'chips' }, ways.map(([w, x]) => h('button', { 'data-way': w, 'data-k': 'way:' + w, 'aria-pressed': String(shownWay === w) }, x))), asked.has(id) && HELP[id] && h('p', { class: 'rhelp' }, [id === 'netc' && HELP_WAY[shownWay], HELP[id], (!split.length ? HELP_TOTAL : { container: HELP_SPLIT, project: HELP_PROJECT, host: HELP_HOST }[mode])[id], host_top > 0 && !full_scale && HELP_SCALE.host].filter(Boolean).map(x => tr(x)).join(' ')), legend, h('div', { class: 'rbox' }, svg, tip), listed, foot);
  const draw = () => {
    const w = svg.clientWidth || 320, H = Math.max(170, svg.clientHeight), X = i => 4 + i / Math.max(1, v.n - 1) * (w - 8), Y = x => H - 18 - Math.min(1, x / highest) * (H - 34);
    const known_ = x => x !== null && x !== undefined;
    // The stretches without a gap, as points on the screen.
    const runs = (line, there) => {
      const found = [];
      for (let i = 0; i < v.n; i++) if (there(i)) { if (!i || !there(i - 1)) found.push([]); found.at(-1).push([X(i), Y(line[i] || 0)]) }
      return found;
    };
    // A gap in the measurements is a gap in the line.
    const path = line => runs(line, i => known_(line[i])).map(p => 'M' + at(p[0]) + smooth(p)).join('');
    const under = line => runs(line, i => known_(line[i])).map(p => `M${p[0][0].toFixed(1)} ${Y(0)}L` + at(p[0]) + smooth(p) + `L${p.at(-1)[0].toFixed(1)} ${Y(0)}Z`).join('');
    const area = a => {
      const low = runs(a.low, i => a.some[i]);
      return runs(a.high, i => a.some[i]).map((p, k) => { const back = low[k].reverse(); return 'M' + at(p[0]) + smooth(p) + 'L' + at(back[0]) + smooth(back) + 'Z' }).join('');
    };
    const mark = s('path', { class: 'cursor' }), pin = s('path', { class: 'pin' }), band = s('rect', { class: 'band', y: 14, height: H - 32 });
    const rest_of = all_of && area({ low: taken.map(y => y || 0), high: all_of, some: Array.from({ length: v.n }, (_, i) => free(i) !== null) });
    svg.setAttribute('viewBox', `0 0 ${w} ${H}`);
    const marks = work(v), happened = events(v), side = t => Math.max(4, Math.min(w - 4, X((t - v.start) / v.step)));
    const ticks = times(v, Math.max(2, Math.floor(w / 100)));
    svg.replaceChildren(
      ...marks.map(([a, b, name]) => s('rect', { x: side(a), y: 14, width: Math.max(2, side(b) - side(a)), height: H - 32, fill: 'var(--foam)', opacity: .09 }, s('title', {}, name))),
      ...rest_of ? [s('path', { d: rest_of, fill: 'var(--traffic)', 'fill-opacity': .12 }, s('title', {}, tr('Free'))), s('text', { x: w - 8, y: Y(highest) + 14, 'text-anchor': 'end' }, tr('Free'))] : [],
      ...[0, .5, 1].map(f => s('path', { class: 'grid', d: `M0 ${Y(highest * f)}H${w}` })),
      ...happened.map(([a, b, name, col]) => s('rect', { x: side(a), y: H - 22, width: Math.max(2, side(b) - side(a)), height: 4, fill: col }, s('title', {}, name))),
      ...(v.before ? shown.map(l => v.before[l[0]] && s('path', { d: path(v.before[l[0]]), fill: 'none', stroke: tone(l[2]), 'stroke-width': 1, 'stroke-dasharray': '3 4', opacity: .7 })).filter(Boolean) : []),
      // Each with a light filling and a line of its own on top, so that one can
      // follow every single one through the gradient.
      ...limits.map(l => s('path', { d: `M0 ${Y(l.rate)}H${w}`, fill: 'none', stroke: l.col, 'stroke-width': 1, 'stroke-dasharray': '6 4' }, s('title', {}, l.text))),
      ...limits.map(l => s('text', { x: w, y: Y(l.rate) - 4, 'text-anchor': 'end' }, l.text)),
      ...areas.map(a => s('path', { d: area(a), fill: a.col, 'fill-opacity': a.dim ? .05 : q ? .55 : .34 }, s('title', {}, a.title))),
      ...areas.map(a => s('path', { d: path(a.high.map((y, i) => a.some[i] ? y : null)), fill: 'none', stroke: a.col, 'stroke-width': 1.3, 'stroke-opacity': a.dim ? .15 : 1 })),
      ...($('peaks').value !== 'off' && (highs || (shown.length === 1 && v.max[shown[0][0]])) ? [s('path', { class: 'rpeak', d: path(highs || v.max[shown[0][0]]) }, s('title', {}, tr('Peaks')))] : []),
      ...shown.flatMap((l, at) => { const col = tone(l[2]); return [!areas.length && s('path', { d: under(v.avg[l[0]]), fill: col, opacity: shown.length > 2 ? .1 : .22 }), s('path', { d: path(v.avg[l[0]]), fill: 'none', stroke: col, 'stroke-width': 1.8, 'stroke-opacity': l[3] ? .15 : 1 })].filter(Boolean) }),
      ...(overlay ? [s('path', { d: path(overlay[0]), fill: 'none', stroke: 'var(--foam)', 'stroke-width': 2 })] : []),
      band, pin, mark,
      ...[.5, 1].map(f => s('text', { x: 0, y: Y(highest * f) - 4 }, unit(highest * f))),
      ...ticks.map(([t, text]) => { const x = X((t - v.start) / v.step); return s('text', { x, y: H - 3, 'text-anchor': x < 30 ? 'start' : x > w - 30 ? 'end' : 'middle' }, text) }));
    return i => {
      // Where the pointer is, the line stands under it; the values are those of the nearest point.
      // A finger has one line only: on the point, the held one where they meet.
      const kept_ = held?.id === id && !held.follow ? heldAt(v) : null;
      mark.setAttribute('d', i === null || (!mouse && kept_ === i) ? '' : `M${mouse && pointed === id && exact !== null ? exact : X(i)} 14V${H - 18}`);
      // The held moment keeps its mark while the pointer goes on.
      pin.setAttribute('d', kept_ === null ? '' : `M${X(kept_)} 14V${H - 18}`);
      // The section of the list that is open, as wide as it is.
      const shown_ = listable && held?.id === id ? heldAt(v) : null;
      if (shown_ === null) band.setAttribute('width', 0);
      else {
        const left = Math.max(0, X(shown_ - .5)), right = Math.min(w, X(shown_ + .5));
        band.setAttribute('x', left); band.setAttribute('width', Math.max(3, right - left));
      }
      // Never a second box while a list is open: the two would lie over each other.
      if (tip) { tip.hidden = i === null || pointed !== id || held !== null; if (!tip.hidden) { tip.classList.toggle('left', i > v.n / 2); fill(tip, i); const top = highs?.[i]; if (!q && top !== null && top !== undefined) tip.firstChild.append(' · max. ' + unit(top)) } }
      if (listed) {
        const n = held?.id === id ? heldAt(v) : null; listed.hidden = n === null;
        foot.hidden = n !== null;
        if (n !== null) { fill(listed, n, true); listed.style.top = svg.parentNode.offsetTop + svg.parentNode.offsetHeight + 'px' }
      }
      // Under the pointer the value of that moment, else the newest.
      const value = line => i === null ? known(line).at(-1) : line[i];
      const all = [...shown.map(l => v.avg[l[0]]), ...areas.map(a => a.line), ...(overlay ? [overlay[0]] : [])];
      const text = x => x === null || x === undefined ? '–' : unit(x);
      values.forEach((e, n) => { e.textContent = text(value(all[n])) });
      // Without a legend the top of the areas is the sum.
      const whole = areas.length ? value(areas[0].some.map((y, j) => y ? areas.at(-1).high[j] : null)) : null;
      // A sum of its own beside the title, where there is no legend for it.
      const at_ = x => i === null && x !== '' && x !== '–' ? tr(since === null ? 'now' : 'at the end') + ' ' + x : x;
      now.textContent = at_(single ? text(value(all[0])) : areas.length ? text(whole) : '');
      if (id === 'mem') {
        const size = value(v.avg['mem.all'] || []), used = value(v.avg['mem.used'] || []);
        now.classList.toggle('wide', !!(size && used !== null && used !== undefined));
        if (size && used !== null && used !== undefined) now.textContent = tr`${ram(used)} of ${ram(size)} used · ${ram(size - used)} free`;
      }
      const at = i === null ? [] : [...marks, ...happened].filter(m => m[0] < v.start + (i + 1) * v.step && m[1] >= v.start + i * v.step).map(m => m[2]);
      const main = shown[0], peaks = main ? known(v.max[main[0]] || v.avg[main[0]]) : peak === null ? areas.at(-1).high : [peak];
      const average = main ? middle(v.avg[main[0]]) : middle(areas[0].some.map((y, j) => y ? areas.at(-1).high[j] : null));
      foot.textContent = i !== null ? when(v, i) + (at.length ? ' · ' + at.join(', ') : '') : PAIRS.includes(id) && !areas.length
        // Enlarged, a disk also says what moved since the start (V-520).
        ? [...shown.map(l => `${tr(l[1])}: ${tr`${size(amount(v, v.avg[l[0]]))} in all`} · ${tr('Average')} ${text(middle(v.avg[l[0]]))} · ${tr('peak')} ${text(Math.max(...known(v.max[l[0]] || v.avg[l[0]])))}${large && near?.boot?.[l[0]] !== undefined && id.startsWith('io.') ? ' · ' + tr`since the start of the server ${size(near.boot[l[0]])}` : ''}`), id === 'net' && vpn(v)].filter(Boolean).join('\n')
        : `${tr('Average')} ${text(average)} · ${tr('peak')} ${text(Math.max(...peaks))}`;
    };
  };
  // A moment: short in the box beside the pointer; in full in the list, whose
  // section stays: every name with its programs below it. The grey parts
  // change to the view they stand for.
  const fill = (into, i, all) => {
    const sec = section(v, i), of = line => line?.[i] ?? null;
    const grey = parts.map(a => ({ name: a.other, title: a.title, value: of(a.line), col: a.col }));
    const rows = [...split.filter(x => fits(x.name, mode)).map(x => ({ name: x.name, title: label(x.name, mode), value: of(x.line), col: colour(x.name) })), ...grey]
      .filter(x => x.value !== null && x.value > 0).sort((a, b) => b.value - a.value);
    // Of the RAM of the server the share of the sum.
    const total = id === 'mem' ? of(v.avg['mem.all']) : null, added = sum(rows, x => x.value), top = rows[0]?.value || 1;
    const room = all_of ? of(all_of) : null, used = all_of ? of(taken) : null;
    const spare = room !== null && used !== null ? Math.max(0, room - used) : null;
    const notes = all && id in PROCS && (mode !== 'total') ? programs(sec) : null;
    const per = id === 'cpu' ? near?.cores || 1 : 1, column = PROCS[id];
    const boxed = mode === 'project' ? new Set([...users(v, 'cpu', 'container').map(x => x.name), ...Object.keys(near.projects || {})]) : null;
    const belongs = name => name === 'kernel' ? u => u === '' : mode === 'project' ? u => boxed.has(u) && (near.projects[u] || u) === name : u => u === name;
    // The programs of a name; what they do not add up to stands below them.
    const below = x => {
      const own_ = belongs(x.name), each = notes.list.filter(f => own_(f.unit)).map(f => ({ ...f, value: f.means[column] / per })).filter(f => f.value > 0).sort((a, b) => b.value - a.value);
      // The small ones are one line, unless nothing else is there.
      const big = each.filter(f => f.value >= least), found = big.length ? big : each.slice(0, 5), small = each.slice(found.length);
      const left = x.value - sum(each, f => f.value), most = found[0]?.value || 1;
      const line = (name, small, value, share) => h('li', {}, h('span', {}, document.createTextNode(name), small && h('small', { class: 'dim' }, document.createTextNode(small))), h('em', {}, unit(value)), share !== null && h('i', { css: { '--w': share + '%', '--c': x.col } }));
      return h('ul', { class: 'procs' }, found.map(f => line(f.path, [f.count > 1 && `× ${f.count}`, notes.day && tr`peak ${unit(f.most[column] / per)}`].filter(Boolean).join(' · '), f.value, f.value / most * 100)),
        small.length > 0 && line(tr`${small.length} more`, '', sum(small, f => f.value), null),
        notes.list.length > 0 && left > x.value * .05 && line(tr(id === 'cpu' ? 'Short-lived processes' : id === 'mem' ? 'Shared memory and kernel' : 'Not assigned to a program'), '', left, null),
        !notes.list.length && h('li', { class: 'dim' }, tr('No programs were noted for this time.')));
    };
    // Below so much a program is not worth a line of its own.
    const least = id === 'cpu' ? .5 : id === 'disk' ? 1024 : 20 * 1048576;
    const pick_ = name => { show = name === 'host' ? 'host' : 'container'; keep('axiom-show', show); chosen = ''; opened.clear(); paint() };
    const li = x => {
      const inside = [h('i', x.col ? { css: { background: x.col } } : {}), h('span', {}, document.createTextNode(x.title)), h('em', {}, unit(x.value))];
      if (!all) return h('li', {}, inside);
      const view = x.name === 'host' || x.name === 'containers', has = !view && !x.plain && notes;
      const open = !!has && opened.has(x.name);
      const tap = view ? () => pick_(x.name) : has ? () => { if (!opened.delete(x.name)) opened.add(x.name); point(cursor, true) } : null;
      const bar = h('b', { css: { '--w': Math.max(0, x.value) / top * 100 + '%', '--c': x.col || 'var(--gone)' } });
      return h('li', {}, tap ? h('button', { 'data-k': `row:${id}:${x.name}`, 'aria-expanded': has ? String(open) : null, on: { click: tap } }, inside, h('u', {}, view ? '›' : open ? '▾' : '▸')) : inside, bar, open && below(x));
    };
    const idle = all && id === 'cpu' ? rows.filter(x => x.value < .05) : [], busy = rows.slice(0, rows.length - idle.length);
    const count = !all ? 15 : narrow.matches && !every ? 10 : busy.length, rest = busy.slice(count);
    const span_ = sec.long >= 86400 ? date(sec.from) : sec.long < 60 ? new Date(sec.from * 1000).toLocaleTimeString('de-DE') : (sec.long >= 3600 ? date(sec.from) + ', ' : '') + clock(sec.from);
    // Where the programs were measured over a longer time than the point, the
    // list says so.
    const about = sec.long > 86400 ? tr`average over ${long(sec.long)}` : sec.long === 86400 ? tr('average of the day') : tr`average over ${sec.long === 60 ? tr`${1} min` : long(sec.long)}` + (notes && notes.measured > sec.long * 1.5 ? ' · ' + tr`programs over ${long(notes.measured)}` : '');
    const head = h('b', {}, `${span_} · ${unit(added)}` + (total ? ` (${percent(added / total * 100)})` : ''), h('small', { class: 'dim' }, document.createTextNode(about)));
    const step_ = (to, sign, text) => h('button', { class: 'rfull', 'data-k': `step:${id}:${sign}`, title: tr(text), 'aria-label': tr(text), disabled: to < v.start || to >= v.start + v.n * v.step, on: { click: () => { pointed = ''; hold({ id, t: to }) } } }, sign);
    into.replaceChildren(...[
      all ? h('div', { class: 'rtop' }, step_(sec.from - sec.long, '‹', 'Earlier'), head, step_(sec.from + sec.long, '›', 'Later'), h('button', { class: 'rfull', 'data-k': 'shut:' + id, title: tr('Close'), 'aria-label': tr('Close'), on: { click: () => { pointed = ''; hold(null) } } }, '✕')) : head,
      h('ul', {}, busy.slice(0, count).map(li), !all && rest.length > 0 && li({ plain: true, name: 'Rest', title: tr`${rest.length} more`, value: sum(rest, x => x.value) }), spare !== null && li({ plain: true, name: 'free', title: tr('Free'), value: spare, col: 'color-mix(in srgb, var(--traffic) 30%, transparent)' })),
      all && !every && rest.length > 0 && h('button', { class: 'rmore', 'data-k': 'all:' + id, on: { click: () => { every = true; point(cursor, true) } } }, tr`All (${busy.length})`),
      idle.length > 0 && h('details', { class: 'fold', open: idleOpen, on: { toggle: e => { idleOpen = e.target.open } } }, h('summary', {}, tr`${num(idle.length)} at 0.0 %`), h('ul', {}, idle.map(li))),
      all && notes?.day && h('p', { class: 'dim' }, tr('Programs: the average and the highest value of whole days (UTC).')),
      all && id in PROCS && mode !== 'total' && notes === undefined && h('p', { class: 'dim' }, tr('One moment.')),
    ].filter(Boolean));
  };
  // Where the finger went down: a drag sideways lists the moment, scrolling does not.
  let down = 0;
  const move = e => {
    const same = pointed === id;
    pointed = id;
    // By the matrix of the picture, so that no scaling puts it beside the pointer.
    const m = svg.getScreenCTM(); if (!m) return;
    const w = svg.viewBox.baseVal.width; exact = Math.max(4, Math.min(w - 4, (e.clientX - m.e) / m.a));
    const i = Math.max(0, Math.min(v.n - 1, Math.round((exact - 4) / Math.max(1, w - 8) * (v.n - 1))));
    if (e.type === 'pointerdown') down = e.clientX;
    if (e.type === 'pointerdown') mouse = e.pointerType === 'mouse';
    if (listable && e.type === 'pointermove' && e.pointerType !== 'mouse' && Math.abs(e.clientX - down) > 8) held = { id, t: v.start + i * v.step };
    if (e.type === 'pointermove' && e.pointerType === 'mouse' && held?.id === id && held.follow) held.t = v.start + i * v.step;
    if (e.type !== 'pointermove') return point(i, true);
    // A finger on the same point changes nothing; lists are slow to rebuild.
    if (!mouse && same && i === cursor) return;
    moved_to = i;
    frame ||= requestAnimationFrame(() => { frame = 0; if (pointed) point(moved_to, true) });
  };
  // With the mouse the first click opens the list, which follows; the next
  // holds the moment, another lets it follow again. A finger keeps the moment
  // and, on a wide screen, lets it go with a second tap on it.
  svg.addEventListener('click', e => {
    if (!listable) return;
    move(e);
    // A click holds the moment the list shows, not one a pixel beside it.
    const following = mouse && held?.id === id && held.follow;
    const t = following ? held.t : v.start + cursor * v.step;
    if (mouse && !narrow.matches) hold({ id, t, follow: !following });
    else hold(!narrow.matches && held?.id === id && held.t === t ? null : { id, t });
  });
  svg.addEventListener('pointermove', move); svg.addEventListener('pointerdown', move); svg.addEventListener('pointerup', address);
  svg.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') { pointed = ''; point(null) } });
  return { box, draw };
};

// The VPN in the time shown, as a line of its own that enters no sum (V-722).
const vpn = v => {
  const [got, sent] = ['net.vpn.in', 'net.vpn.out'].map(k => amount(v, v.avg[k] || []));
  return (got || sent) && tr`VPN, already counted here or in the home network: received ${size(got)} · sent out ${size(sent)}`;
};

const ranking = v => {
  const q = words().length > 0, list = users(v, kind, group_()).filter(x => fits(x.name)), at = cursor;
  const rows = list.map(x => [x.name, at === null ? middle(x.line) : x.line[at]]).filter(x => x[1] !== null && x[1] !== undefined).sort((a, b) => b[1] - a[1]);
  const top = rows[0]?.[1] || 1, unit = KINDS[kind][1];
  $('reswhen').textContent = at === null ? tr('On average over this range. Tap a name to lay its curve over the charts.') : when(v, at);
  put('resrank', rows.slice(0, q ? 100 : 25).map(([name, x]) => h('li', {}, h('button', { 'data-r': name, 'data-k': 'res:' + name, 'aria-pressed': String(chosen === name) }, h('span', {}, document.createTextNode(label(name))), h('i', { css: { '--w': x / top * 100 + '%', '--c': colour(name) } }), h('b', {}, unit(x))))), !rows.length && h('li', {}, tr('Nothing measured yet.')));
};
// The range as it was last drawn: a moving pointer reads it, and does not
// gather it from every value again.
let painted = null;
// Where the pointer is within its chart, in the units of that picture.
let exact = null;
// The next drawing of a moving pointer.
let frame = 0, moved_to = null;
// Whether the last press on a chart was made with a mouse.
let mouse = false;
const point = (i, moved) => { if (i === cursor && show === 'total' && !moved) return; const v = painted; cursor = i ?? (v ? heldAt(v) : null); for (const d of drawn) d(cursor); if (v) ranking(v) };
// Lists the containers of a moment below a chart, or takes the list away.
const hold = x => { held = x; if (!x) every = false; point(pointed ? cursor : null, true) };
// The address holds range, moment and chosen name: a link to this look.
const address = () => { const v = painted, at = v && cursor !== null ? v.start + cursor * v.step : ''; history.replaceState(null, '', `#resources/${span}/${at}/${encodeURIComponent(chosen)}`) };
let wanted = null;
const arrive = () => {
  const [page, range, at, name] = location.hash.slice(1).split('/'); if (page !== 'resources' || !RANGES.some(r => r[0] === range)) return;
  span = range; wanted = +at || null; chosen = AX.ui.decoded(name || '');
};
arrive(); addEventListener('hashchange', () => { arrive(); paint(); load() });

// The controls are only built anew when they change: an open list stays open.
const built = new Map();
const once = (id, state, make) => { if (built.get(id) !== state) { built.set(id, state); put(id, make()) } };
const chips = (id, list, on, set) => once(id, JSON.stringify([list, on]), () => list.map(([k, t]) => h('button', { 'data-k': id + k, 'aria-pressed': String(on === k), on: { click: () => { set(k); paint() } } }, t)));
const choose = k => { span = k; cursor = null; zoom = 1; pick = 0; since = null; gone = '' };
// V-567: a button in the look of the others opens the browser's own picker.
const dayButton = (value, day, label = date(day.getTime() / 1000)) => {
  const input = h('input', { type: 'date', tabindex: '-1', 'aria-hidden': 'true', value, on: { change: e => e.target.value && moveTo(new Date(e.target.value + 'T00:00:00').getTime() / 1000) } });
  const open = () => { try { input.showPicker() } catch { input.focus() } };
  return h('span', { class: 'pick' }, h('button', { 'data-k': 'respick', 'aria-label': `${tr('Day')}: ${label}`, on: { click: open } }, label), input);
};
// ‹ day › for the short ranges: one window back or on, or from a chosen day.
const pager = () => {
  const [whole] = WINDOWS[span], start = since ?? Date.now() / 1000 - whole, day = new Date(start * 1000);
  const two = x => String(x).padStart(2, '0'), value = `${day.getFullYear()}-${two(day.getMonth() + 1)}-${two(day.getDate())}`;
  // Under a day the arrows step by the length of the range, so what stands
  // between them is the time it ends at, not a day.
  const end = since === null ? null : since + whole;
  const label = whole >= 86400 ? undefined : end === null ? tr('Now') : new Date(end * 1000).toDateString() === new Date().toDateString() ? clock(end) : `${date(end)}, ${clock(end)}`;
  once('respick', JSON.stringify([span, since, value]), () => [
    h('button', { 'data-k': 'respick-back', 'aria-label': tr('Earlier'), on: { click: () => moveTo((since ?? Date.now() / 1000 - whole) - whole) } }, '‹'),
    dayButton(value, day, label),
    h('button', { 'data-k': 'respick-on', 'aria-label': tr('Later'), disabled: since === null ? '' : null, on: { click: () => moveTo(since + whole) } }, '›'),
    since !== null && h('button', { 'data-k': 'respick-now', on: { click: () => moveTo(null) } }, tr('Now')),
  ]);
};
// How much is shown, and from when to when.
const shownSpan = v => {
  const end = v && v.start + v.n * v.step, whole = SHORT[span] && zoom === 1 ? tr(RANGES.find(r => r[0] === span)[1]) : v && long(v.n * v.step), moment = t => since === null ? stamp(t) : `${date(t)}, ${clock(t)}`;
  $('resspan').textContent = !v ? '' : v.step >= 86400 ? `${long(v.n * v.step)}: ${date(v.start)} – ${date(end - v.step)}` : `${whole}: ${moment(SHORT[span] && zoom === 1 ? end - SHORT[span] : v.start)} – ${moment(end)}`;
  if (v && SHORT[span] && !own) $('resspan').textContent += ' · ' + tr('without AXIOM’s own feed');
  const compared = $('resback');
  if (v && !$('rescmp').hidden && compared.selectedIndex > 0) $('resspan').textContent += ' · ' + tr('Compare with') + ': ' + compared.selectedOptions[0].text;
};
// Enlarged charts fit the screen: what is too tall is taken from the curves,
// down to a height that can still be read.
const fit = charts => {
  const curves = charts.map(c => c.box.querySelector('.rchart'));
  // In full screen the view scrolls by itself, else the page.
  const scrolled = document.fullscreenElement ? $('bigview').scrollTop : scrollY;
  const over = $('bigbody').getBoundingClientRect().bottom + scrolled - innerHeight + 10;
  if (!curves.length || over <= 0) return;
  for (const svg of curves) svg.style.height = Math.max(220, svg.clientHeight - over / curves.length) + 'px';
  charts.forEach((c, n) => { drawn[drawn.length - charts.length + n] = c.draw(); drawn[drawn.length - charts.length + n](cursor) });
};
// The charts shown as a page of their own inside the view, so that the
// navigation stays (V-721); a single one may have a second beside it.
let big = [];
const paint = () => {
  if (AX.ui.view() !== 'resources') return;
  document.documentElement.style.setProperty('--head-h', document.querySelector('header').offsetHeight + 'px');
  chips('resrange', RANGES.map(([k, t]) => [k, tr(t)]), span, choose);
  chips('resshow', SHOW.map(([k, t]) => [k, tr(t)]), show, k => { show = k; keep('axiom-show', k); chosen = ''; opened.clear() });
  const list = periods(), go = i => { pick = Math.max(0, Math.min(list.length, i)); cursor = null; zoom = 1; paint() };
  const last = span === 'year' ? tr('The last 365 days') : tr('The last 30 days');
  if (WINDOWS[span]) pager(); else once('respick', JSON.stringify([list.map(x => x.name), pick, span]), () => list.length > 0 && [
    h('button', { 'data-k': 'respick-back', 'aria-label': tr('Earlier'), disabled: pick >= list.length ? '' : null, on: { click: () => go(pick + 1) } }, '‹'),
    h('select', { 'data-k': 'respick', 'aria-label': tr('Month or year'), on: { change: e => go(+e.target.value) } }, [{ name: last }, ...list].map((x, i) => h('option', { value: i, selected: i === pick ? '' : null }, x.name))),
    h('button', { 'data-k': 'respick-on', 'aria-label': tr('Later'), disabled: pick ? null : '', on: { click: () => go(pick - 1) } }, '›'),
  ]);
  const kinds = show === 'host' ? HOSTED : Object.keys(KINDS);
  if (!kinds.includes(kind)) kind = 'cpu';
  chips('reskind', kinds.map(k => [k, tr(KINDS[k][0])]), kind, k => { kind = k });
  $('rescmp').hidden = !BEFORE[span] || since !== null;
  once('resback', span, () => [[0, 'No comparison'], ...BEFORE[span] || []].map(([k, t]) => h('option', { value: k }, tr(t))));
  $('resback').value = BEFORE[span]?.some(x => x[0] === against) ? against : 0;
  $('resfull').setAttribute('aria-pressed', String(full_scale));
  $('reszin').disabled = zoom >= 64; $('reszout').disabled = zoom <= 1;
  lookBack();
  const v = painted = view();
  shownSpan(v);
  if (v && near) rank(v);
  if (!v || !near) return put('rescharts', h('p', { class: 'dim' }, tr(since === null || !WINDOWS[span] ? 'The first measurements come within a minute.' : gone === address_() ? 'Looking back needs the second lock to be open.' : 'One moment.')));
  if (wanted) { const i = Math.round((wanted - v.start) / v.step); cursor = i >= 0 && i < v.n ? i : null; wanted = null }
  if (cursor !== null && cursor >= v.n) cursor = null;
  // A listed moment that left the range takes its list along.
  if (held && heldAt(v) === null) { held = null; every = false }
  if (held && !pointed) cursor = heldAt(v);
  // Every value builds the charts anew: the page and the lists stay where they
  // were scrolled to.
  const scrolled = [scrollY, $('bigview').scrollTop, [...document.querySelectorAll('.rall:not([hidden])')].map(e => e.scrollTop)];
  // I-16: until a chart is drawn, some of its lines are still empty and it is
  // lower. The place keeps its height that long, else a page scrolled to its
  // end jumps with every value.
  const held_open = [$('rescharts'), $('bigbody')];
  for (const e of held_open) e.style.minHeight = e.offsetHeight + 'px';
  const built = new Map(CHARTS.filter(c => show === 'container' || show === 'project' || c[0] !== 'netc').map(c => [c[0], chart(v, c)]).filter(x => x[1]));
  if (built.has('net') || built.has('nethome')) built.delete('netall');
  const areas = areas_of(), made = [];
  const take = id => { const c = built.get(id); if (c) made.push(c); return c?.box };
  const kids = every_chart
    ? areas.flatMap(([name, main, more]) => { const boxes = [...main, ...more].map(take).filter(Boolean); return boxes.length ? [h('h3', { class: 'rarea' }, tr(name)), ...boxes] : [] })
    : areas.flatMap(([name, main, more]) => {
      const boxes = main.map(take).filter(Boolean);
      if (boxes.length && more.some(id => built.has(id))) boxes.at(-1).append(h('button', { class: 'rmore', 'data-detail': name, 'data-k': 'detail:' + name }, tr('Details') + ' ›'));
      return boxes;
    });
  // Paged to where nothing was measured, the page says so instead of being bare.
  put('rescharts', !built.size && h('p', { class: 'dim' }, tr('Nothing was recorded at this time.')), kids.filter(Boolean), h('button', { class: 'rswitch', 'data-every': '', 'data-k': 'every' }, tr(every_chart ? 'Only the main charts' : 'All charts at once')));
  // The charts shown large are drawn a second time.
  const open = big.length > 0, large = open ? big.filter(id => built.has(id)).map(id => CHARTS.find(c => c[0] === id)).map(c => chart(v, c, true)).filter(Boolean) : [];
  $('bigview').hidden = !open;
  $('rescharts').hidden = open;
  document.body.classList.toggle('bigopen', open);
  if (open) {
    $('bigtwo').hidden = !!detail;
    const titles = CHARTS.filter(c => built.has(c[0]) && c[0] !== big[0]);
    once('bigtwo', JSON.stringify([big, titles.map(c => c[0])]), () => [['', 'No second chart'], ...titles.map(c => [c[0], c[1]])].map(([k, t]) => h('option', { value: k, selected: k === (big[1] || '') ? '' : null }, tr(t))));
    put('bigbody', large.map(c => c.box));
  }
  drawn = [...made, ...large].map(c => c.draw());
  for (const d of drawn) d(cursor);
  for (const e of held_open) e.style.minHeight = '';
  if (open && !detail) fit(large);
  ranking(v);
  document.querySelectorAll('.rall:not([hidden])').forEach((e, n) => { e.scrollTop = scrolled[2][n] || 0 });
  $('bigview').scrollTop = scrolled[1];
  if (Math.abs(scrollY - scrolled[0]) > 1) scrollTo(scrollX, scrolled[0]);
};

const read = async name => { const r = await fetch(name, { cache: 'no-store', redirect: 'error' }); if (!r.ok) throw new Error(r.status); return r.json() };
const load = async () => {
  if (loading) return; loading = true;
  const had = [near?.at, far?.at, gone].join(); gone = '';
  try {
    near = await read('res.json');
    if ((against || !SHORT[span] && !OF_DAY[span]) && (!far || near.at - far.at > 900)) far = await read('res-long.json');
    // Without the second lock the short ranges have the values of each minute.
    if (SHORT[span]) takeFine(await read('/gate/live/seconds').catch(() => null));
    // The choice itself was drawn at the click: again only with new values.
    if (SHORT[span] || since !== null || had !== [near.at, far?.at, ''].join()) paint();
  } catch { /* the next look asks again */ } finally { loading = false }
};
AX.on('resources', () => { paint(); load() });
$('resrank').addEventListener('click', e => { const b = e.target.closest('button[data-r]'); if (!b) return; chosen = chosen === b.dataset.r ? '' : b.dataset.r; paint(); address() });
$('resrange').addEventListener('click', () => { load(); address(); if (AX.fine()) AX.looking() });
for (const id of ['rescharts', 'bigbody']) $(id).addEventListener('click', e => { const b = e.target.closest('button[data-help]'); if (b) { if (!asked.delete(b.dataset.help)) asked.add(b.dataset.help); paint() } });
// Shows the details of an area, or else one chart, as a page of its own.
const enlarge = (name, id) => {
  detail = name;
  const area = areas_of().find(a => a[0] === detail);
  big = area ? [...area[1], ...area[2]] : [id];
  $('bigview').classList.toggle('details', !!area);
  paint();
  // To the first chart, not up to the heading and the choice of the range;
  // where the bar stays on screen, the chart begins below it.
  const bar = $('resbar');
  $('bigview').style.scrollMarginTop = getComputedStyle(bar).position === 'sticky' ? bar.offsetHeight + 'px' : '';
  $('bigview').scrollIntoView();
  // On a phone one chart takes the whole screen, without the bars of the browser.
  if (!area && matchMedia('(max-width:860px),(pointer:coarse)').matches) $('bigview').requestFullscreen?.().then(() => { filled = true }).catch(() => {});
};
// Where one was in all charts, and in the details a chart was enlarged from.
let left = 0, from = null;
$('rescharts').addEventListener('click', e => {
  const b = e.target.closest('button[data-big], button[data-detail], button[data-every]'); if (!b) return;
  if (b.dataset.every !== undefined) { every_chart = !every_chart; paint(); return }
  left = scrollY; from = null; enlarge(b.dataset.detail || '', b.dataset.big);
});
// Drawn anew at the new size; leaving full screen goes one step back.
let filled = false;
document.addEventListener('fullscreenchange', () => {
  if (document.fullscreenElement === $('bigview')) paint();
  else if (filled) { filled = false; shut() }
  else paint();
});
// One step back, at the place where one left: to the details, or to all charts.
const shut = () => {
  if (!big.length) return;
  if (document.fullscreenElement === $('bigview')) { filled = false; document.exitFullscreen() }
  if (from) { const { name, at } = from; from = null; enlarge(name); scrollTo(0, at); return }
  big = []; detail = ''; put('bigbody'); paint(); scrollTo(0, left);
};
$('resfull').addEventListener('click', () => { full_scale = !full_scale; keep('axiom-scale', full_scale ? 'full' : 'fit'); paint() });
try { $('peaks').value = localStorage.getItem('axiom-peaks') === 'on' ? 'on' : 'off' } catch { $('peaks').value = 'off' }
$('peaks').addEventListener('change', e => { keep('axiom-peaks', e.target.value); paint() });
$('bigtwo').addEventListener('change', e => { big = [big[0], e.target.value].filter(Boolean); paint() });
for (const id of ['rescharts', 'bigbody']) $(id).addEventListener('click', e => { const b = e.target.closest('button[data-way]'); if (b) { way = b.dataset.way; paint() } });
$('bigshut').addEventListener('click', shut);
document.querySelector('header a[href="#resources"]')?.addEventListener('click', () => { from = null; shut() });
addEventListener('keydown', e => { if (!held && e.key === 'Escape' && AX.ui.view() === 'resources') shut() });
// "⛶" in the details enlarges that chart, on an enlarged one it goes back.
$('bigbody').addEventListener('click', e => {
  const b = e.target.closest('button[data-big]'); if (!b) return;
  if (!detail) return shut();
  from = { name: detail, at: scrollY }; enlarge('', b.dataset.big);
});
// A finger beside the charts takes the list away.
addEventListener('pointerdown', e => { if (pointed && !e.target.closest?.('.rchart, .rall')) { pointed = ''; point(null) } });
// A click or tap beside the charts and the list closes it, and so does Escape.
addEventListener('click', e => { if (held && !e.composedPath().some(x => x.matches?.('.rchart, .rall'))) hold(null) });
addEventListener('keydown', e => { if (held && e.key === 'Escape' && AX.ui.view() === 'resources') { e.preventDefault(); hold(null) } });
narrow.addEventListener('change', () => paint());
// A chart that changes its width is drawn anew, or the pointer would be off.
let width = 0;
new ResizeObserver(() => { const w = $('rescharts').clientWidth; if (w && w !== width) { width = w; paint() } }).observe($('rescharts'));
$('reszin').addEventListener('click', () => closer(2));
$('reszout').addEventListener('click', () => closer(.5));
$('rescsv').addEventListener('click', () => { $('resmore').open = false; save() });
$('resown').value = own ? 'on' : 'off';
$('resown').addEventListener('change', e => { own = e.target.value === 'on'; keep('axiom-own', e.target.value); paint() });
$('resback').addEventListener('change', e => { against = +e.target.value; paint(); load() });
addEventListener('pointerdown', e => { if (!e.target.closest?.('#resmore')) $('resmore').open = false });
// One filter for every chart, the full screen and the list below.
$('resq').addEventListener('input', paint);
// On a phone the filter is behind its sign; with words in it it stays.
$('resfind').addEventListener('click', () => { const open = $('resbar').classList.toggle('find'); $('resfind').setAttribute('aria-pressed', String(open)); if (open) $('resq').focus(); else if ($('resq').value) { $('resq').value = ''; paint() } });
}
