// The world map of the requests, the connections to the outside, and the
// moving picture at the top (V-340).
'use strict';
{
const { h, s, put, num, nice, tr, $, sum, clock, date } = AX.ui;
let shapes = null, asked = false, told = null, picked = '', what = 0, span = 'day';
const names = new Intl.DisplayNames([AX.lang], { type: 'region' });
const land = c => { try { return c === 'home' ? tr('At home') : c ? names.of(c) : tr('Unknown') } catch { return c } };
AX.land = land;
const WHAT = [['Requests', 0, '--traffic'], ['Attack attempts', 2, '--bad'], ['Failed', 1, '--needs']];
const world = async D => {
  const W = D.traffic?.world; $('world').hidden = !W || !shapes; if (!W) return;
  if (!shapes && !asked) { asked = true; try { shapes = await (await fetch('world.json')).json() } catch { asked = false } }
  if (!shapes) return;
  $('world').hidden = AX.ui.view() !== 'traffic';
  const data = W[span], [, at, col] = WHAT[what], v = c => data[c]?.[at] || 0, top = Object.keys(data).filter(c => c && c !== 'home' && v(c)).sort((a, b) => v(b) - v(a)), most = v(top[0]) || 1;
  $('wh').textContent = top.length ? tr`${num(sum(top, c => v(c)))} from outside, most from ${land(top[0])}` : tr('Nobody from outside');
  put('wwhat', WHAT.map(([t], i) => h('button', { 'data-world': i, 'data-k': 'ww:' + i, 'aria-pressed': String(what === i) }, t)), [['day', '24 hours'], ['week', '7 days']].map(([k, t]) => h('button', { 'data-world': k, 'data-k': 'ww:' + k, 'aria-pressed': String(span === k) }, t)));
  const fill = c => v(c) ? `color-mix(in oklab, var(${col}) ${Math.round(22 + 78 * Math.sqrt(v(c) / most))}%, var(--lift))` : 'var(--lift)';
  const pick = c => () => { picked = picked === c ? '' : c; world(AX.ui.data()) };
  const tell = c => () => { told = c; $('wtip').textContent = `${land(c)}: ` + tr`${num(data[c]?.[0] || 0)} requests, ${num(data[c]?.[3] || 0)} addresses, ${num(data[c]?.[2] || 0)} attack attempts, ${num(data[c]?.[1] || 0)} failed` };
  $('wmap').replaceChildren(...Object.entries(shapes.c).filter(([c, x]) => x[2] || v(c)).map(([c, x]) => x[2] ? s('path', { d: x[2], class: picked === c && 'on', css: { fill: fill(c) }, on: { pointerenter: tell(c), click: pick(c) } }) : s('circle', { cx: x[0], cy: x[1], r: 9, class: picked === c && 'on', css: { fill: fill(c) }, on: { pointerenter: tell(c), click: pick(c) } })));
  $('wmap').setAttribute('viewBox', `0 0 ${shapes.w} ${shapes.h}`);
  if (data[told] || top[0]) tell(data[told] ? told : top[0])();
  put('wtop', top.slice(0, 12).map(c => h('li', {}, h('button', { 'data-k': 'wc:' + c, 'aria-pressed': String(picked === c), on: { click: pick(c) } }, land(c)), h('i', { css: { '--w': v(c) / most * 100 + '%', '--c': `var(${col})` } }), h('b', {}, num(v(c))))), data[''] && v('') > 0 && h('li', {}, h('span', { class: 'dim' }, 'Country unknown'), h('i', { css: { '--w': '0%' } }), h('b', {}, num(v('')))));
  detail(D, data);
};
// One country: how much of what, which services, when, and what was tried.
const detail = (D, data) => {
  const L = D.traffic.lands?.[span], x = L?.lands[picked], n = data[picked];
  if (!picked || !x || !n) return put('wland');
  const [, at, col] = WHAT[what], part = [0, 1, 2].indexOf(at), times = x.times.map(t => t[part]), top = Math.max(1, ...times);
  const when = i => (L.step < 86400 ? clock : date)(L.from + i * L.step);
  const best = times.indexOf(Math.max(...times));
  put('wland', h('div', { class: 'head' }, h('div', {}, h('h3', {}, land(picked)), h('p', { class: 'dim' }, tr`${num(n[0])} requests, ${num(n[3])} addresses, ${num(n[2])} attack attempts, ${num(n[1])} failed`)), h('button', { 'data-k': 'wc-close', on: { click: () => { picked = ''; world(AX.ui.data()) } } }, 'Close')),
    h('h3', { class: 'gap' }, 'When'),
    h('div', { class: 'wbars' }, times.map((t, i) => h('i', { title: `${when(i)}: ${num(t)}`, css: { height: Math.max(t ? 4 : 1, t / top * 100) + '%', background: `var(${col})` } }))),
    h('p', { class: 'dim wscale' }, h('span', {}, when(0)), times[best] > 0 && h('span', {}, tr`most ${num(times[best])} at ${when(best)}`), h('span', {}, when(times.length - 1))),
    h('div', { class: 'grid2' }, h('div', {}, h('h3', { class: 'gap' }, 'Services'), h('ul', { class: 'log' }, x.stacks.map(([id, c]) => h('li', {}, h('span', {}, nice(id)), h('span', { class: 'dim' }, tr`${num(c[0])} requests, ${num(c[2])} attack attempts, ${num(c[1])} failed`))))),
      x.tried.length > 0 && h('div', {}, h('h3', { class: 'gap' }, 'Tried most often'), h('ul', { class: 'log' }, x.tried.map(([line, c]) => h('li', {}, h('code', {}, document.createTextNode(line)), h('span', { class: 'dim' }, num(c))))))));
};
// The country '*' is the sum of all at one moment (V-784). Hours from before it
// was kept have none: then at least the highest of a single country is known.
const KINDS = { mail: 'Mail', dns: 'DNS', web: 'Web and package sources', matrix: 'Matrix federation', time: 'Time', ssh: 'SSH', other: 'Other ports' };
const outside = D => {
  const O = D.outside, by = new Map();
  for (const [stack, kind, c, most, hours] of O.day) { const x = by.get(stack) || by.set(stack, new Map()).get(stack), k = x.get(kind) || x.set(kind, { most: 0, hours: 0, now: 0, lands: [] }).get(kind); k.most = Math.max(k.most, most); k.hours = Math.max(k.hours, hours); if (c && c !== '*') k.lands.push(c) }
  for (const [stack, kind, , n] of O.now) { const k = by.get(stack)?.get(kind); if (k) k.now += n }
  $('onote').hidden = O.complete;
  put('olist', by.size ? [...by].map(([id, kinds]) => h('li', {}, h('b', {}, id === 'server' ? 'The server itself' : nice(id)), h('div', { class: 'outs' }, [...kinds].sort((a, b) => b[1].most - a[1].most).map(([k, x]) => h('span', { title: x.lands.map(land).join(', ') }, h('b', {}, KINDS[k]), ` ${num(x.now)}`, h('small', {}, tr`up to ${num(x.most)} in 24 h` + (x.lands.length ? ' · ' + x.lands.slice(0, 3).map(land).join(', ') + (x.lands.length > 3 ? ` +${x.lands.length - 3}` : '') : ''))))))) : h('li', {}, 'No connection was seen yet.'));
};
AX.world = world;
const UNUSUAL = { requests: n => tr`${num(n)} requests`, failed: n => tr`${num(n)} failed`, bytes: n => tr`${AX.ui.size(n)} sent` };
const unusual = D => {
  const U = D.traffic?.unusual; $('unusualw').hidden = !U; if (!U) return;
  $('unh').textContent = U.length ? tr`Unusual traffic: ${num(U.length)}` : tr('No unusual traffic');
  put('unlist', U.map(([id, kind, at, n, usual]) => h('li', {}, h('span', {}, h('b', {}, nice(id)), h('small', {}, AX.ui.stamp(at))), h('span', { class: 'new' }, UNUSUAL[kind](n) + ' · ' + tr`usually at most ${kind === 'bytes' ? AX.ui.size(usual) : num(usual)}`))));
};
AX.on('traffic', D => { world(D); outside(D); unusual(D) });
document.addEventListener('click', e => { const w = e.target.closest?.('[data-world]')?.dataset.world; if (w === undefined || !AX.ui.data()) return; if (w === 'day' || w === 'week') span = w; else what = +w; world(AX.ui.data()) });

}
