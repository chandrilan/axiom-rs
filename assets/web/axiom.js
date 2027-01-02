// What happens right now (V-343, V-354): the stream of the service, the run
// on the first page, AXIOM itself, and the search over all requests. Without
// the service everything here comes from data.json, once a minute.
'use strict';
{
const { h, put, $, num, fix, size, clock, date, long, tr, sum, middle, nice } = AX.ui;
const D = () => AX.ui.data();
let S = null, at = 0, got = 0, source = null, dead = 0;
// The time of the server, also between two events.
const now = () => S ? at + (performance.now() - got) / 1000 : Date.now() / 1000;
const span = x => { x = Math.max(0, Math.round(x)); const d = Math.floor(x / 86400), H = Math.floor(x / 3600) % 24, m = Math.floor(x / 60) % 60; return d ? tr`${d} d ${H} h` : H ? tr`${H} h ${m} min` : m >= 10 ? tr`${m} min` : m ? tr`${m} min ${x % 60} s` : tr`${x} s` };
const text = (id, x) => { const e = $(id); if (e.textContent !== x) e.textContent = x };

// ---- the stream
AX.fresh = [];
const take = state => {
  S = state; at = state.at || D()?.at || Date.now() / 1000; got = performance.now();
  const t = Math.round(at); past = past.filter(p => t - p[0] < 45); past.push([t, S.borg?.[0] ?? null, S.borg?.[1] ?? null, S.fetch?.[1] ?? null]);
  if (S.sec) AX.second?.(S.sec);
  if (S.io) AX.disks?.(S.io, at);
  const gone = String([...AX.away || []]) + !!AX.halting;
  AX.away = new Set(S.away);
  const live = (S.jobs || []).filter(j => j.live), doing = live.map(j => j.name === 'nightly' ? j.steps.find(x => x[1] && !x[2])?.[0] : STEP[j.name] || j.name);
  AX.saving = doing.some(x => x === 'backup' || x === 'aio-backup'); AX.halting = doing.includes('reboot'); AX.fetching = !!S.fetch;
  if (gone !== String([...AX.away]) + AX.halting) AX.repaint?.();
  paint();
};
let soon = 0;
const connect = () => {
  if (source || !D()?.gate || document.hidden) return;
  source = new EventSource('/gate/live/stream');
  source.addEventListener('state', e => { dead = 0; if (!AX.streaming) { AX.streaming = true; AX.ui.legend() } take(JSON.parse(e.data)); AX.ui.age() });
  source.addEventListener('requests', e => {
    const rows = JSON.parse(e.data).reverse(), news = rows.map(r => r.slice(1)); AX.fresh = [...news, ...AX.fresh].slice(0, 5000); AX.count(news);
    // On the map in the rhythm in which they came.
    if (AX.streaming) for (const r of rows.slice(0, 60)) setTimeout(() => AX.request([r[1], r[2], r[5], r[6], r[11]]), Math.random() * 900);
    if (!soon) soon = setTimeout(() => { soon = 0; AX.ui.follow() }, 900);
  });
  // The browser tries again by itself; a refusal (locked, or an older proxy) ends it.
  source.onerror = () => { if (AX.streaming) { AX.streaming = false; AX.ui.legend(); AX.ui.age() } if (source.readyState === 2) { source = null; if (++dead < 5) setTimeout(connect, 5000 * dead) } };
};
document.addEventListener('visibilitychange', () => { if (document.hidden) { source?.close(); source = null; AX.streaming = false } else { dead = 0; connect() } });

// ---- what a job says
let ear = null, heard = '', lines = null;
const MARK = { step: x => tr`Step ${x}`, done: x => x === '0' ? tr('Step done') : tr`Step failed (exit ${x})`, end: x => x === '0' ? tr('Finished') : tr`Failed (exit ${x})`, run: () => tr('Started') };
const line = l => {
  const m = /^#(\w+) (\d+) (\S+)/.exec(l); if (m) return h('p', { class: 'mark' }, h('time', {}, sec(+m[2])), h('span', {}, (MARK[m[1]] || (x => x))(m[3])));
  const [t, kind, ...rest] = l.split(' '); return h('p', { class: kind.toLowerCase() }, h('time', {}, sec(+t)), h('span', {}, document.createTextNode(l.slice(t.length + kind.length + 2))));
};
const sec = t => new Date(t * 1000).toLocaleTimeString('de-DE');
const add = (t, anew) => {
  if (!lines) return; const low = lines.scrollHeight - lines.scrollTop - lines.clientHeight < 40;
  if (anew) lines.replaceChildren();
  // V-747: a line of how far a call is takes the place of the one before.
  for (const l of t.split('\n').filter(l => l && !/^#(phase|svc) /.test(l)).slice(-1500)) {
    const far = /^#now (\d+) (.*)/.exec(l);
    if (far) lines.querySelector('.now')?.remove();
    lines.append(far ? h('p', { class: 'now' }, h('time', {}, sec(+far[1])), h('span', {}, document.createTextNode(far[2]))) : line(l));
  }
  while (lines.childElementCount > 1500) lines.firstChild.remove();
  if (low || anew) lines.scrollTop = lines.scrollHeight;
};
const deaf = () => { ear?.close(); ear = null; heard = ''; lines = null };
const listen = (job, box) => {
  if (heard === job && lines === box) return; deaf(); heard = job; lines = box; box.replaceChildren();
  if (!D()?.gate) return box.append(h('p', {}, h('span', {}, 'The output needs the service of the second lock.')));
  ear = new EventSource('/gate/live/stream?job=' + encodeURIComponent(job));
  ear.addEventListener('anew', e => add(JSON.parse(e.data), true)); ear.addEventListener('more', e => add(JSON.parse(e.data)));
};

// ---- a larger run on the first page
const BIG = /^(nightly|backup|aio-backup|updates|apps|restore|borg-check|snapshot|timeshift|reboot|storage)/;
const TITLE = { nightly: 'The night is running', 'backup-run': 'The backup is running', 'aio-backup': 'The backup of Nextcloud is running', 'borg-check': 'The backup is being checked', 'updates-run': 'Updates are running', 'updates-pull': 'New images are being fetched' };
const STEP = { 'backup-run': 'backup', 'updates-run': 'updates', 'updates-pull': 'pull' };
const STEPS = AX.STEPS;
const PHASE = { 'borg-create': 'data goes into the backup', 'borg-prune': 'old backups are cleaned out', 'borg-compact': 'the backup gives space back', 'stopping-services': 'services are being stopped', 'restoring-services': 'services are being started', 'backup-preflight': 'checks before the backup', 'final-sync': 'everything is written to the disk', sync: 'everything is written to the disk', 'aio-daily-backup': 'Nextcloud makes its backup', 'aio-preflight': 'checks before the backup', 'aio-stop': 'Nextcloud is being stopped', 'aio-update': 'Nextcloud is updated and started', 'borg-prune-disk-full': 'old backups are cleaned out', 'apt-install': 'system packages are installed', 'containers-up': 'containers get their new image', 'containers-check': 'containers are watched after the change', healthchecks: 'services are checked', 'image-prune': 'old images are removed', reporting: 'the result is written' };
let past = [];
// From the first number after the last one that was missing or fell (another program).
const rate = i => { let k = past.length - 1; while (k > 0 && past[k - 1][i] !== null && past[k][i] >= past[k - 1][i]) k--; const a = past[k], b = past.at(-1); return a && b[i] !== null && a[i] !== null && b[0] - a[0] >= 5 ? (b[i] - a[i]) / (b[0] - a[0]) : null };
// How long a step or job usually takes, from the last ten good times.
const usual = name => { const v = D().nights.filter(n => n[1] === name && !n[2]).slice(-10).map(n => n[4] - n[3]); return v.length ? middle(v) : null };
const planned = () => {
  const last = new Map(); for (const n of D().nights) last.set(n[0], [...(last.get(n[0]) || []), n[1]]);
  const all = [...last.values()], recent = all.slice(-7).flat();
  const full = [...all].sort((a, b) => b.length - a.length)[0] || [];
  return AX.nightSteps.filter(n => full.includes(n) && (n !== 'aio-backup' || recent.includes(n)));
};
// Recorded phases, and the one the run is in now.
const phases = () => {
  const now = S?.phases || [], from = now[0]?.[0] ?? Infinity;
  return [...(D().phases || []).filter(p => p[0] < from), ...now];
};
// When services went away and came back, recorded and in the run now.
const stops = () => {
  const now = S?.stops || [], from = now[0]?.[0] ?? Infinity;
  return [...(D().stops || []).filter(p => p[0] < from), ...now];
};
// V-749: "Services offline" lasts from the first stop to the last start.
const away = (from, to) => {
  const l = stops().filter(x => x[0] >= from && x[0] <= to);
  return [l.find(x => x[1] === 'stop')?.[0], l.filter(x => x[1] === 'start').at(-1)?.[0]];
};
const measured = (p, x) => {
  if (p.name !== 'offline' || p.a === undefined) return p;
  const [a, b] = away(x.a, p.b ?? Infinity);
  // Still before the first stop: it waits.
  if (a === undefined) return p.b ? p : { ...p, a: undefined };
  return p.b && b > a ? { ...p, a, b } : { ...p, a };
};
// V-569: the usual time of a part, from the nights that have it.
const usualPart = name => {
  if (name === 'offline') {
    const v = D().nights.filter(n => n[1] === 'backup' && !n[2]).map(n => away(n[3], n[4])).filter(([a, b]) => b > a).slice(-10).map(([a, b]) => b - a);
    return v.length ? middle(v) : null;
  }
  const of = name === 'apt' || name === 'containers' ? 'updates' : 'backup';
  const v = D().nights.filter(n => n[1] === of && !n[2]).flatMap(n => AX.split({ name: of, a: n[3], b: n[4] }, (D().phases || []).filter(p => p[0] >= n[3] && p[0] <= n[4])).filter(p => p.name === name && (D().phases || []).some(q => q[0] >= n[3] && q[0] <= n[4]))).slice(-10).map(p => p.b - p.a);
  return v.length ? middle(v) : null;
};
const parted = x => {
  if (x.name !== 'backup' && x.name !== 'updates') return [x];
  const list = AX.split(x, phases()).map(p => ({ ...measured(p, x), usual: usualPart(p.name) }));
  // What is still to come stands below what was reached.
  if (!x.b) for (const name of x.name === 'backup' ? ['offline', 'nextcloud', 'borg'] : ['apt']) {
    const usual = usualPart(name);
    if (!list.some(p => p.name === name) && (usual !== null || name !== 'nextcloud')) list.push({ name, usual });
  }
  return list.sort((a, b) => AX.PARTS.indexOf(a.name) - AX.PARTS.indexOf(b.name));
};
// V-754: in the card the seconds run at any length.
const exact = x => x < 600 ? span(x) : x < 3600 ? tr`${Math.floor(x / 60)} min ${Math.floor(x % 60)} s` : span(x) + ' ' + tr`${Math.floor(x % 60)} s`;
const big = () => { const J = S?.jobs || [], live = J.filter(j => j.live && BIG.test(j.name)); return live.find(j => j.name === 'nightly') || live.sort((a, b) => a.start - b.start)[0] || null };
const ended = () => { const j = (S?.jobs || []).filter(j => j.end && BIG.test(j.name) && now() - j.end < 7200 && j.end - j.start > 60).sort((a, b) => b.end - a.end)[0]; return j && seen !== j.name + j.start ? j : null };
let seen = ''; try { seen = localStorage.getItem('axiom-seen') || '' } catch { /* only for this visit */ }
const stepsOf = j => {
  const done = j.steps.map(([name, a, b, code]) => ({ name, a, b, code, usual: usual(name) }));
  if (j.live && j.name === 'nightly') for (const name of planned()) if (!done.some(x => x.name === name) && name !== 'recovery') done.push({ name, usual: usual(name) });
  // V-572: a snapshot of the system that takes no time gets no row.
  return done.flatMap(parted).filter(x => x.name !== 'snapshot' || x.code || x.usual === null || x.usual > 60);
};
// V-750: the rows of a run on one scale, the full width being the whole run:
// a bar stands where the step was and is as long as it took, a mark shows
// what is usual; what has not begun follows the one before.
const timeline = (steps, start, at) => {
  let cursor = start;
  const list = steps.map(x => {
    const a = x.a ?? cursor, b = x.a ? x.b ?? at : a;
    cursor = Math.max(cursor, x.b ?? Math.max(b, a + (x.usual || 0)));
    return { x, a, b };
  });
  const whole = Math.max(1, cursor - start), part = t => Math.max(0, Math.min(1, t / whole)) * 100 + '%';
  return list.map(({ x, a, b }) => {
    const left = part(a - start), anim = -(Date.now() % 1600) + 'ms';
    return h('div', { class: 'track' },
      x.a ? h('i', { css: { left, width: part(b - a), animationDelay: anim } }) : x.usual > 0 && h('i', { class: 'ghost', css: { left, width: part(x.usual) } }),
      x.usual > 0 && h('u', { css: { left: part(a + x.usual - start) } }));
  });
};
const rest = (j, steps) => {
  if (j.name !== 'nightly') { const u = usual(STEP[j.name] || j.name) ?? D().jobs.find(x => x.name === j.name)?.usual; return u ? Math.max(0, u - (now() - j.start)) : null }
  if (!steps.length || steps.every(x => x.usual === null)) return null;
  // A step past its usual time: nobody knows when it ends.
  if (steps.some(x => x.a && !x.b && x.usual !== null && now() - x.a > x.usual)) return 0;
  return sum(steps, x => x.b ? 0 : x.a ? Math.max(0, (x.usual || 0) - (now() - x.a)) : x.usual || 0);
};
const run = () => {
  const j = big(), e = j ? null : ended(), F = S?.fetch, box = $('run');
  // V-714: after a restart, how it went and what is still coming.
  const boot = D()?.boot, back = !j && !e && boot && now() - boot < 1800 && seen !== 'boot' + boot, show = j || e || F || back;
  box.hidden = !show; document.getElementById('live').classList.toggle('busy', !!j); if (!show) { if (lines === $('runout')) deaf(); return }
  const job = j || e;
  $('runmore').hidden = !job;
  if (back) {
    const missing = AX.missing || [], last = D().nights.reduce((a, n) => !a || n[3] > a[3] ? n : a, null);
    const night = last && boot - last[4] < 3600 ? D().nights.filter(n => n[0] === last[0]).map(([, name, code, a, b]) => [name, a, b, code]) : [];
    text('runh', tr(missing.length ? 'Coming back after the restart' : 'Back after the restart'));
    text('runs', [tr`Restarted at ${clock(boot)}`, night.length ? tr('The night before it:') : ''].filter(Boolean).join('. '));
    const rows = night.length ? stepsOf({ name: 'nightly', steps: night }) : [], bars = timeline(rows, Math.min(...rows.map(x => x.a).filter(Boolean)), boot);
    put('runsteps', rows.map((x, i) => h('li', { class: x.code ? 'bad' : 'done' }, h('span', {}, STEPS[x.name] || x.name), bars[i], h('span', {}, x.code ? tr('failed') : x.a && x.b ? exact(x.b - x.a) : ''), h('small', {}, ''))));
    put('runfacts'); text('runaway', missing.length ? tr`Not running yet: ${missing.join(', ')}.` : tr('Every service runs.'));
    $('runclose').hidden = false; $('runclose').dataset.seen = 'boot' + boot;
  }
  if (job) {
    const steps = stepsOf(job), left = j ? rest(j, steps) : null, bad = steps.filter(x => x.code);
    text('runh', j ? tr(TITLE[j.name] || '{0} is running').replace('{0}', j.name) : tr(e.code ? '{0} has failed' : '{0} is through').replace('{0}', tr(e.name === 'nightly' ? 'The night' : e.name)));
    const cur = steps.find(x => x.a && !x.b), phase = S.phase && PHASE[S.phase];
    text('runs', j ? [tr`for ${exact(now() - j.start)}`, phase && tr(phase), left !== null && (left > 0 ? tr`by the usual times done at about ${clock(now() + left)}` : tr('longer than usual'))].filter(Boolean).join(', ')
      : [tr`${clock(e.start)} to ${clock(e.end)}, ${exact(e.end - e.start)}`, bad.length ? tr`failed: ${bad.map(x => tr(STEPS[x.name] || x.name)).join(', ')}` : ''].filter(Boolean).join(', '));
    const bars = timeline(steps, job.start, j ? now() : e.end);
    put('runsteps', steps.map((x, i) => { const t = x.a ? (x.b || (j ? now() : x.a)) - x.a : 0, u = x.usual; return h('li', { class: x.code ? 'bad' : x.b ? 'done' : x.a ? 'live' : 'wait' }, h('span', {}, STEPS[x.name] || x.name), bars[i], h('span', {}, x.code ? tr('failed') : [x.a ? exact(t) : '', !x.b && u ? '~' + long(u) : ''].filter(Boolean).join(' / ')), h('small', {}, u === null ? '' : tr`usual ${long(u)}`)) }));
    const B = j && S.borg, r = rate(1), w = rate(2);
    put('runfacts', B && [[size(B[0]), 'read'], r !== null && [size(r) + '/s', 'reads now'], [size(B[1]), 'written'], w !== null && [size(w) + '/s', 'writes now']].filter(Boolean).map(([a, b]) => h('div', {}, h('b', {}, a), h('span', {}, b))), j && S.away.length > 0 && h('div', {}, h('b', {}, num(S.away.length)), h('span', { title: S.away.map(nice).join(', ') }, 'services away')));
    text('runaway', j && S.away.length ? tr`Away at the moment: ${S.away.map(nice).join(', ')}.` : '');
    $('runclose').hidden = !!j; $('runclose').dataset.seen = job.name + job.start;
    $('runout').hidden = !$('runmore').open; if (AX.ui.view() === 'live' && $('runmore').open) listen(job.name, $('runout'));
  }
  $('runjob').hidden = !job && !back; $('fetch').hidden = !F;
  if (F) {
    const [since, read, all] = F, r = rate(3), left = all && r > 1000 ? Math.max(0, all - read) / r : null, p = all ? Math.min(1, read / all) : null;
    text('fetchh', tr('The Pi is fetching the backup')); $('fetchbar').hidden = p === null; $('fetchbar').firstChild.style.setProperty('width', (p || 0) * 100 + '%');
    text('fetchs', [all ? tr`${size(Math.min(read, all))} of about ${size(all)}` : size(read), D().backups.fetch?.since > 0 && tr`about ${size(D().backups.fetch.since)} of it new data`, r !== null && size(r) + '/s', tr`for ${span(now() - since)}`, left !== null && tr`done in about ${span(left)}`].filter(Boolean).join(', '));
  }
};
$('runmore').addEventListener('toggle', () => { if (!$('runmore').open && lines === $('runout')) deaf(); run() });
$('runclose').onclick = e => { seen = e.target.dataset.seen; try { localStorage.setItem('axiom-seen', seen) } catch { /* only for this visit */ } run() };

// ---- AXIOM itself
const HOURS = 24;
let open = '';
const LOCK = { maintenance: 'Work on the system', nightly: 'The night', 'offsite-session': 'Fetch by the Pi', monitor: 'Monitor' };
const lock = n => n.startsWith('repository-') ? tr`Backup repository ${n.slice(11)}` : tr(LOCK[n] || n);
const line24 = () => {
  const J = D().jobs, t0 = now(), x = t => (t - t0) / (HOURS * 3600) * 100;
  const next = J.filter(j => !j.often && j.at > t0 && !j.paused).sort((a, b) => a.at - b.at)[0], live = (S?.jobs || []).filter(j => j.live && j.name !== 'web');
  text('axh', live.length ? tr`Running now: ${live.map(j => j.name).join(', ')}` : next ? tr`${next.name} comes in ${span(next.at - t0)}` : tr('Nothing is planned'));
  put('line24', J.length > 0 && h('li', { class: 'scale', 'aria-hidden': 'true' }, h('span'), h('div', {}, [0, 6, 12, 18].map(q => { const d = new Date((t0 + q * 3600) * 1000); d.setMinutes(0, 0); const at = d / 1000 + 3600; return h('i', { css: { left: x(at) + '%' } }, clock(at)) })), h('span')),
    [...J].sort((a, b) => a.often - b.often || a.at - b.at).map(j => {
      const mine = (S?.jobs || []).find(z => z.name === j.name), on = mine?.live, wide = Math.max(.35, x(t0 + (j.usual || 0)));
      return h('li', { class: on ? 'on' : '' }, h('span', {}, h('b', {}, j.name), h('small', {}, on ? tr`running for ${span(now() - mine.start)}` : j.paused ? tr('paused') : j.usual ? tr`usually ${long(j.usual)}` : j.when)),
        h('div', { class: 'track' }, j.often ? h('i', { class: 'often' }) : j.coming.map(t => h('i', { title: clock(t), css: { left: Math.max(0, x(t)) + '%', width: wide + '%' } })), on && h('i', { class: 'now', css: { left: 0, width: Math.max(.6, j.usual ? x(t0 + Math.max(0, j.usual - (now() - mine.start))) : .6) + '%' } })),
        h('span', {}, on ? h('b', {}, 'now') : span(j.at - t0), h('small', { class: j.ok === false ? 'new' : '' }, j.last ? tr(j.ok ? 'good' : 'failed') + ', ' + AX.ui.stamp(j.last) : 'no result yet')),
        h('span', {}, h('button', { 'data-say': j.name, 'data-k': 'say:' + j.name, 'aria-expanded': String(open === j.name), disabled: !mine }, 'Output'),
          D().gate && j.name !== 'web' && h('button', { 'data-act': 'job', 'data-key': j.name, 'data-k': 'run:' + j.name }, 'Run now')),
        j.ok === false && j.why && h('small', { class: 'why new' }, document.createTextNode(j.why)));
    }));
  const others = (S?.jobs || []).filter(z => !J.some(j => j.name === z.name)).sort((a, b) => b.start - a.start);
  $('byhandw').hidden = !others.length;
  put('byhand', others.map(z => h('li', {}, h('span', {}, h('b', {}, z.name), h('small', {}, z.live ? tr`running for ${span(now() - z.start)}` : z.end ? `${AX.ui.stamp(z.start)}, ${span(z.end - z.start)}, ${tr(z.code ? 'failed' : 'good')}` : tr('broken off'))), h('button', { 'data-say': z.name, 'data-k': 'say:' + z.name, 'aria-expanded': String(open === z.name) }, 'Output'))));
};
const slow = () => {
  const O = D().own, L = S?.locks || [], W = S?.waits || [];
  put('locks', !L.length && !W.length ? h('li', {}, 'Nothing is locked, nobody waits.') : [L.map(([n, who, alone, since]) => h('li', {}, h('span', {}, h('b', {}, lock(n)), h('small', {}, [who || tr('a process that is handing it on'), tr(alone ? 'alone' : 'reads along')].join(', '))), h('span', {}, since ? tr`for ${span(now() - since)}` : ''))), W.map(([n, who]) => h('li', {}, h('span', {}, h('b', { class: 'new' }, tr`${who || '?'} waits`), h('small', {}, lock(n)))))]);
  if (!O) return;
  const [tick, state, ms] = O.tick, [mon, hold] = O.monitor;
  put('pulses', [['Schedule looked at', tick && clock(tick), state && state !== 'ok' ? state : ms !== null ? ms + ' ms' : ''], ['Monitor', mon && clock(mon), hold ? tr`silent until ${clock(hold)}` : tr('every ten minutes')], ['Page written', clock(D().at), AX.streaming ? tr('and live every second') : tr('every minute')], ['AXIOM on the server', D().axiom, ''], ['AXIOM on the Pi', D().copy.version || tr('unknown'), D().copy.version && D().copy.version !== D().axiom ? tr('another version') : '']].map(([a, b, c]) => h('li', {}, h('span', {}, a), h('span', {}, h('b', {}, b || tr('never')), h('small', {}, c)))));
  put('held', O.waiting.map(x => h('li', {}, h('span', {}, h('b', { class: 'new' }, document.createTextNode(x)), h('small', {}, 'could not be delivered and waits')))), O.held.map(([x, n]) => h('li', {}, h('span', {}, h('b', {}, document.createTextNode(x)), h('small', {}, tr`held back ${num(n)} times, because it was said already`)))));
  put('sent', O.sent.length ? O.sent.slice(0, 15).map(([t, l, x, c]) => h('li', {}, h('time', {}, AX.ui.stamp(t)), h('span', { class: l === 'alert' ? 'new' : '' }, document.createTextNode(x)), h('small', { class: 'dim' }, c))) : h('li', {}, 'No message in seven days.'));
  const SIZES = { 'web.db': 'Requests and measurements', 'web-search': 'Files for the search', 'history.db': 'History of all runs', log: 'Log', incidents: 'Evidence of incidents' };
  put('sizes', O.sizes.map(([n, b]) => h('li', {}, h('span', {}, h('b', {}, AX.ui.tech ? n : tr(SIZES[n] || n))), h('span', {}, size(b)))));
};
document.addEventListener('click', e => {
  const b = e.target.closest?.('[data-say]'); if (!b) return; open = open === b.dataset.say ? '' : b.dataset.say; $('sayw').hidden = !open;
  if (open) { text('sayh', tr`Output of ${open}`); listen(open, $('say')); $('sayw').scrollIntoView({ block: 'nearest' }) } else deaf(); line24();
});

// V-760: everything a job has said, for pasting elsewhere.
document.addEventListener('click', async e => {
  const b = e.target.closest?.('[data-copy]'); if (!b) return;
  try { await navigator.clipboard.writeText([...$(b.dataset.copy).children].map(l => l.textContent).join('\n')); b.textContent = tr('Copied') } catch { b.textContent = tr('Not copied') }
  setTimeout(() => { b.textContent = tr('Copy') }, 2000);
});

// ---- the search
let asked = 0, found = [], next = null;
const day = v => v ? Math.round(new Date(v + 'T00:00:00') / 1000) : null;
const seek = async more => {
  const id = ++asked, q = new URLSearchParams({ q: $('sq').value.trim() }), a = day($('sfrom').value), b = day($('sto').value);
  if (a) q.set('from', a); if (b) q.set('to', b + 86399);
  if (!more) { found = []; next = null; put('sres') } else if (next) { q.set('day', next[0]); if (next[1] !== null) q.set('at', next[1]) }
  const want = found.length + 100;
  // Each question looks for a moment only; so it goes on until there is a page full.
  for (;;) {
    text('sinfo', next ? tr`Looking, back to ${date(next[0])}` : tr('Looking'));
    let A; try { const r = await fetch('/gate/live/search?' + q, { cache: 'no-store', redirect: 'error' }); if (!r.ok) throw 0; A = await r.json() } catch { return text('sinfo', tr('The service of the second lock does not answer. It runs from version 0.14.0 on.')) }
    if (id !== asked) return;
    found.push(...A.rows); next = A.next; list(); if (!next || found.length >= want) break;
    q.set('day', next[0]); if (next[1] === null) q.delete('at'); else q.set('at', next[1]);
  }
  text('sinfo', !found.length ? tr('No request fits.') : next ? tr`The newest ${num(found.length)}, back to ${date(found.at(-1)[0])}` : tr`All ${num(found.length)} that were ever kept`); $('smore').hidden = !next;
};
const list = () => put('sres', found.map(r => h('tr', {}, h('td', {}, date(r[0]) + ', ' + sec(r[0])), h('td', {}, document.createTextNode(nice(r[5]))), h('td', { class: r[4] === 'failed' ? 'new' : '' }, String(r[7])), h('td', { class: 'path' }, document.createTextNode(r[6])), h('td', {}, document.createTextNode(r[2] || r[3])), h('td', {}, document.createTextNode(r[9] || '')), h('td', {}, r[8] === null ? '' : num(r[8]) + ' ms'))));
$('sform').onsubmit = e => { e.preventDefault(); seek() }; $('smore').onclick = () => seek(true);

// ---- together
const paint = () => { if (!D()) return; const v = AX.ui.view(); if (v === 'live') run(); if (v === 'system') { line24(); slow() } if (v !== 'live' && lines === $('runout') || v !== 'system' && lines === $('say')) { deaf(); open = ''; $('sayw').hidden = true } };
AX.on('*', D => { if (!AX.streaming && D.live) take({ ...D.live, at: D.at }); else paint(); connect() });
setInterval(() => document.hidden || paint(), 1000);
}
