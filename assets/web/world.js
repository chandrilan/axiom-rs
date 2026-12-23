// The world map of the requests, the connections to the outside, and the
// moving picture at the top (V-340).
'use strict';
{
const { h, s, put, num, fix, nice, tr, $, sum, color } = AX.ui;
let shapes = null, asked = false, told = '', what = 0, span = 'day';
const names = new Intl.DisplayNames([AX.lang], { type: 'region' });
const land = c => { try { return c === 'home' ? tr('At home') : c ? names.of(c) : tr('Unknown') } catch { return c } };
AX.land = land;
const WHAT = [['Requests', 0, '--traffic'], ['Attack attempts', 2, '--bad'], ['Failed', 1, '--needs']];
const world = async D => {
  const W = D.traffic?.world; $('world').hidden = !W; if (!W) return;
  if (!shapes && !asked) { asked = true; try { shapes = await (await fetch('world.json')).json() } catch { asked = false } }
  if (!shapes) return;
  const data = W[span], [, at, col] = WHAT[what], v = c => data[c]?.[at] || 0, top = Object.keys(data).filter(c => c && c !== 'home' && v(c)).sort((a, b) => v(b) - v(a)), most = v(top[0]) || 1;
  $('wh').textContent = top.length ? tr`${num(sum(top, c => v(c)))} from outside, most from ${land(top[0])}` : tr('Nobody from outside');
  put('wwhat', WHAT.map(([t], i) => h('button', { 'data-world': i, 'data-k': 'ww:' + i, 'aria-pressed': String(what === i) }, t)), [['day', '24 hours'], ['week', '7 days']].map(([k, t]) => h('button', { 'data-world': k, 'data-k': 'ww:' + k, 'aria-pressed': String(span === k) }, t)));
  const fill = c => v(c) ? `color-mix(in oklab, var(${col}) ${Math.round(22 + 78 * Math.sqrt(v(c) / most))}%, var(--lift))` : 'var(--lift)';
  const tell = c => () => { told = c; $('wtip').textContent = `${land(c)}: ` + tr`${num(data[c]?.[0] || 0)} requests, ${num(data[c]?.[3] || 0)} addresses, ${num(data[c]?.[2] || 0)} attack attempts, ${num(data[c]?.[1] || 0)} failed` };
  $('wmap').replaceChildren(...Object.entries(shapes.c).filter(([c, x]) => x[2] || v(c)).map(([c, x]) => x[2] ? s('path', { d: x[2], css: { fill: fill(c) }, on: { pointerenter: tell(c) } }) : s('circle', { cx: x[0], cy: x[1], r: 9, css: { fill: fill(c) }, on: { pointerenter: tell(c) } })));
  $('wmap').setAttribute('viewBox', `0 0 ${shapes.w} ${shapes.h}`);
  if (data[told] || top[0]) tell(data[told] ? told : top[0])();
  put('wtop', top.slice(0, 12).map(c => h('li', {}, h('span', {}, land(c)), h('i', { css: { '--w': v(c) / most * 100 + '%', '--c': `var(${col})` } }), h('b', {}, num(v(c))))), data[''] && v('') > 0 && h('li', {}, h('span', { class: 'dim' }, 'Country unknown'), h('i', { css: { '--w': '0%' } }), h('b', {}, num(v('')))));
};
const KINDS = { mail: 'Mail', dns: 'DNS', web: 'Web and package sources', matrix: 'Matrix federation', time: 'Time', ssh: 'SSH', other: 'Other ports' };
const outside = D => {
  const O = D.outside, by = new Map();
  for (const [stack, kind, c, most, hours] of O.day) { const x = by.get(stack) || by.set(stack, new Map()).get(stack), k = x.get(kind) || x.set(kind, { most: 0, hours: 0, now: 0, lands: [] }).get(kind); k.most += most; k.hours = Math.max(k.hours, hours); if (c) k.lands.push(c) }
  for (const [stack, kind, , n] of O.now) { const k = by.get(stack)?.get(kind); if (k) k.now += n }
  $('onote').hidden = O.complete;
  put('olist', by.size ? [...by].map(([id, kinds]) => h('li', {}, h('b', {}, id === 'server' ? 'The server itself' : nice(id)), h('div', { class: 'outs' }, [...kinds].sort((a, b) => b[1].most - a[1].most).map(([k, x]) => h('span', { title: x.lands.map(land).join(', ') }, h('b', {}, KINDS[k]), ` ${num(x.now)}`, h('small', {}, tr`up to ${num(x.most)} in 24 h` + (x.lands.length ? ' · ' + x.lands.slice(0, 3).map(land).join(', ') + (x.lands.length > 3 ? ` +${x.lands.length - 3}` : '') : ''))))))) : h('li', {}, 'No connection was seen yet.'));
};
AX.world = world;
AX.on('traffic', D => { world(D); outside(D) });
document.addEventListener('click', e => { const w = e.target.closest?.('[data-world]')?.dataset.world; if (w === undefined || !AX.ui.data()) return; if (w === 'day' || w === 'week') span = w; else what = +w; world(AX.ui.data()) });

// ---- the last hour, moving
const cv = $('pulse'), cx = cv.getContext('2d'); let P = null, got = 0, seen = false, hover = null, timer = 0;
const calm = matchMedia('(prefers-reduced-motion:reduce)').matches;
const pulse = D => { const p = D.pulse, at = (list, i) => { const v = Array(62).fill(null); for (const r of list) if (r[0] >= 0 && r[0] < 62) v[r[0]] = r[i]; return v };
  P = { from: p.from, at: D.at, n: at(p.requests, 1), bad: at(p.requests, 2), cpu: at(p.lines.filter(l => l[0] === 'cpu').map(l => l.slice(1)), 1), temp: at(p.lines.filter(l => l[0] === 'temp.cpu').map(l => l.slice(1)), 1) }; got = performance.now(); picture() };
const heat = t => t < 45 ? '--line1' : t < 65 ? '--good' : t < 80 ? '--warn' : '--bad';
const picture = () => {
  if (!P || !cv.clientWidth) return;
  const W = cv.clientWidth, H = cv.clientHeight, r = Math.min(2, devicePixelRatio || 1); if (cv.width !== Math.round(W * r)) { cv.width = Math.round(W * r); cv.height = Math.round(H * r) }
  cx.setTransform(r, 0, 0, r, 0, 0); cx.clearRect(0, 0, W, H);
  const step = W / 60, now = (P.at - P.from + (calm ? 0 : Math.min(90, (performance.now() - got) / 1000))) / 60, X = i => W - (now - i) * step, last = Math.floor((P.at - P.from) / 60), a = H * .56, mid = a / 2, top = Math.max(1, ...P.n.map(Number));
  const [traffic, bad, line] = ['--traffic', '--bad', '--line2'].map(color);
  P.n.forEach((n, i) => { if (!n) return; const k = Math.max(2, Math.sqrt(n / top) * (a - 6)), b = Math.sqrt(P.bad[i] / n) * k, x = X(i), g = cx.createLinearGradient(0, mid - k / 2, 0, mid + k / 2); g.addColorStop(0, traffic); g.addColorStop(1, traffic + '55'); cx.fillStyle = i === hover ? color('--foam') : g; cx.beginPath(); cx.roundRect(x + 1, mid - k / 2, Math.max(1, step - 2), k, Math.min(4, step / 3)); cx.fill(); if (b > 1) { cx.fillStyle = bad; cx.beginPath(); cx.roundRect(x + 1, mid - b / 2, Math.max(1, step - 2), b, 2); cx.fill() } });
  const y0 = H - 12, tall = H * .3; let open = false; cx.beginPath();
  P.cpu.forEach((v, i) => { if (v === null) return; const x = X(i) + step / 2, y = y0 - v / 100 * tall; if (open) cx.lineTo(x, y); else { cx.moveTo(x, y0); cx.lineTo(x, y); open = true } P.end = x });
  if (open) { cx.lineTo(P.end, y0); cx.fillStyle = line + '40'; cx.fill(); cx.strokeStyle = line; cx.lineWidth = 1.6; cx.beginPath(); open = false; P.cpu.forEach((v, i) => { if (v === null) return; const x = X(i) + step / 2, y = y0 - v / 100 * tall; open ? cx.lineTo(x, y) : cx.moveTo(x, y); open = true }); cx.stroke() }
  P.temp.forEach((v, i) => { if (v === null) return; cx.fillStyle = color(heat(v)); cx.globalAlpha = i === hover ? 1 : .75; cx.fillRect(X(i), H - 6, step + .5, 4); cx.globalAlpha = 1 });
  const i = hover ?? Math.max(0, last - 1), t = new Date((P.from + i * 60) * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' });
  $('pread').replaceChildren(...[[t, ''], [num(P.n[i] || 0), 'requests a minute'], P.bad[i] > 0 && [num(P.bad[i]), 'failed'], P.cpu[i] !== null && [fix(P.cpu[i], 0) + ' %', 'processor'], P.temp[i] !== null && [fix(P.temp[i], 0) + ' °C', 'temperature']].filter(Boolean).map(f => h('span', {}, h('b', {}, f[0]), ' ', f[1])));
};
const tick = () => { timer = 0; if (!seen) return; picture(); if (!calm) timer = setTimeout(() => requestAnimationFrame(tick), 90) };
new IntersectionObserver(e => { seen = e[0].isIntersecting; if (seen && !timer) tick() }).observe(cv);
cv.addEventListener('pointermove', e => { if (!P) return; const r = cv.getBoundingClientRect(), now = (P.at - P.from + (calm ? 0 : (performance.now() - got) / 1000)) / 60; hover = Math.max(0, Math.min(60, Math.floor(now - (r.right - e.clientX) / r.width * 60))); picture() });
cv.addEventListener('pointerleave', () => { hover = null; picture() });
new ResizeObserver(picture).observe(cv);
AX.on('live', pulse);
}
