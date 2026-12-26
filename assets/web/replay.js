// The last 24 hours under the map (V-441): slide to a moment and the map shows
// which services stood then, what ran and how much was asked; play shows the
// last night in 20 seconds. All of it from the data of this page.
'use strict';
{
const { put, $, tr, clock, num, sum, nice, s } = AX.ui;
const DAY = 86400, NIGHT = 20000;
let D = null, at = null, playing = null, tick = 0;

const covers = (a, b, t) => t >= a && t <= b;
const state = t => {
  const steps = D.nights.filter(n => covers(n[3], n[4], t)).map(n => n[1]);
  return {
    away: new Set((D.backups?.away || []).filter(x => covers(x[1], x[2], t)).map(x => x[0])),
    saving: steps.some(x => x === 'backup' || x === 'aio-backup'),
    updating: steps.includes('updates'),
    fetching: (D.fetches || []).some(f => covers(f[0], f[1], t)),
  };
};
// The requests of the half hour of a moment, per service.
const asked = t => {
  const T = D.traffic; if (!T) return [];
  const half = Math.floor((t - T.start) / 1800);
  return T.halves.filter(x => x[1] === half);
};
const say = (t, past) => {
  const n = sum(asked(t), x => x[2]), stood = [...past.away].map(nice);
  return [
    past.saving ? tr('Backup: services stand, data goes to the backup disk.') : past.updating ? tr('Updates: the services start again one after the other.') : past.fetching ? tr('The second copy is fetched.') : '',
    stood.length ? tr`Stopped: ${stood.join(', ')}` : '',
    tr`${num(n)} requests in this half hour`,
  ].filter(Boolean).join(' · ');
};
const show = t => {
  at = t !== null && t < D.at - 60 ? t : null;
  const past = at === null ? null : state(at);
  $('rpat').value = Math.round(((at ?? D.at) - (D.at - DAY)) / 60);
  $('rpknob').style.setProperty('left', `calc(${$('rpat').value / 14.4}% - 1px)`);
  $('rpclock').textContent = at === null ? tr('now') : clock(at);
  $('rpwhat').textContent = at === null ? tr('Slide to see the server as it was at that time.') : say(at, past);
  AX.ui.past(past);
};
const stop = () => { cancelAnimationFrame(playing); playing = null; $('rpplay').textContent = '▶' };
// The last night with a little before and after; without one the whole day.
const span = () => {
  const work = D.nights.filter(n => n[4] > D.at - DAY && n[4] - n[3] > 30);
  if (!work.length) return [D.at - DAY, D.at];
  const last = Math.max(...work.map(n => n[0])), own = work.filter(n => n[0] === last);
  return [Math.min(...own.map(n => n[3])) - 300, Math.min(D.at, Math.max(...own.map(n => n[4])) + 900)];
};
const play = () => {
  if (playing) { stop(); return }
  const [from, to] = span(), began = performance.now(); $('rpplay').textContent = '❚❚';
  const step = now => {
    const part = Math.min(1, (now - began) / NIGHT); show(from + (to - from) * part);
    if (part < 1) playing = requestAnimationFrame(step); else { stop(); show(null) }
  };
  playing = requestAnimationFrame(step);
};
// The requests of the moment as points, more of them the more there were.
setInterval(() => {
  if (at === null || !D || document.hidden || AX.ui.view() !== 'live') return;
  const past = state(at);
  AX.ui.flows(asked(at).filter(x => !past.away.has(x[0])).map(x => [x[0], Math.min(5, Math.ceil(Math.log10(1 + x[2]) * 2))]), past);
  tick++;
}, 1000);
const curve = () => {
  const bins = D.traffic?.bins || [], top = Math.max(1, ...bins.map(b => b[1])), x = t => (t - (D.at - DAY)) / DAY * 288;
  const work = D.nights.filter(n => n[4] > D.at - DAY && n[4] - n[3] > 30);
  const line = bins.filter(b => b[0] >= D.at - DAY).map(b => `L${x(b[0]).toFixed(1)} ${(32 - b[1] / top * 28).toFixed(1)}`).join('');
  put('rpcurve', work.map(n => s('rect', { x: x(n[3]), y: 0, width: Math.max(1.2, x(n[4]) - x(n[3])), height: 34, class: 'work' }, s('title', {}, n[1]))), s('path', { d: `M0 34${line}L288 34Z` }));
};
const draw = data => {
  D = data; $('replay').hidden = !D.traffic; if (!D.traffic) return;
  curve(); if (at === null) show(null);
};
$('rpat').addEventListener('input', e => { stop(); show(D.at - DAY + e.target.value * 60) });
$('rpplay').addEventListener('click', play);
AX.on('live', draw);
}
