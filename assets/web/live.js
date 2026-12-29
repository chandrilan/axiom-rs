// The live logs at the top of Traffic (V-414): every request of the access
// logs as it comes, or what several containers say, merged by time. Only
// while it is looked at; nothing is kept.
'use strict';
{
const { h, put, $, tr } = AX.ui;
const text = x => document.createTextNode(x);
const MOST = 1000, CONTAINERS = 8;
// What the four groups of HTTP status codes mean, at the pointer.
const MEANING = { 2: '2xx: worked, for example 200 OK', 3: '3xx: sent elsewhere or unchanged, for example 302 to the login, 304 unchanged', 4: '4xx: refused or not found, for example 401 not logged in, 403 forbidden, 404 not there', 5: '5xx: the service failed, for example 502 not reachable, 503 not available just now' };
let mode = 'access', source = null, asked = '', paused = false, missed = 0;
let requests = [], said = {}, services = new Set(), classes = new Set(), picked = new Set(), find = '';
const box = () => $('lvbox');
// Lines a finger or the pointer has picked, to copy them.
const marked = new Set();
const copier = () => { $('lvcopy').hidden = !marked.size; $('lvcopy').textContent = tr`Copy ${marked.size} lines` };
const said_ = e => [...e.children].map(c => c.textContent).filter(Boolean).join(' ');
const atEnd = () => box().scrollHeight - box().scrollTop - box().clientHeight < 40;
const toEnd = () => { box().scrollTop = box().scrollHeight };
// The same name, the same colour, on every visit.
const hue = name => `hsl(${[...name].reduce((n, c) => (n * 31 + c.charCodeAt(0)) % 360, 7)} 65% 55%)`;
const clockOf = t => new Date(t).toLocaleTimeString('de-DE');

// ---- access logs
// [number, time, source, who, ip, verdict, service, line, status, ms, program, country, bytes, user]
const origin = r => [r[3] || r[4], !r[3] && r[11]].filter(Boolean).join(' ');
const fits = r => AX.shows(r[6]) && (!services.size || services.has(r[6])) && (!classes.size || classes.has(String(r[8])[0]))
  && (!find || `${r[6]} ${r[8]} ${r[7]} ${origin(r)} ${r[10]} ${r[13] || ''}`.toLowerCase().includes(find));
// Names with spaces or umlauts as they are written.
const readable = path => { try { return decodeURI(path) } catch { return path } };
const request = r => {
  const space = r[7].indexOf(' ');
  return h('div', { class: 'lvreq s' + String(r[8])[0], css: { '--s': hue(r[6]) } },
    h('time', {}, text(clockOf(r[1] * 1000))), h('b', {}, text(r[6])), h('em', {}, text(String(r[8]))),
    h('i', {}, text(r[7].slice(0, space))), h('span', {}, text(readable(r[7].slice(space + 1)))), h('u', { title: tr('User') }, text(r[13] || '')),
    h('small', { title: [r[10], r[9] === null ? '' : r[9] + ' ms'].filter(Boolean).join(', ') }, text(origin(r))));
};

// ---- containers
const merged = () => Object.entries(said).filter(([name]) => picked.has(name))
  .flatMap(([name, t]) => t.split('\n').filter(Boolean).map(line => {
    const at = line.indexOf(' '), time = Date.parse(line.slice(0, at));
    return Number.isNaN(time) ? [Infinity, name, line] : [time, name, line.slice(at + 1)];
  }))
  .sort((a, b) => a[0] - b[0]).filter(([, name, line]) => !find || `${name} ${line}`.toLowerCase().includes(find)).slice(-MOST * 2);
const entry = ([time, name, line]) => h('div', { class: 'lvline', css: { '--s': hue(name) } },
  h('time', {}, text(time === Infinity ? '' : clockOf(time))), h('b', {}, text(name)), h('span', {}, text(line)));

const state = () => {
  $('lvpause').textContent = paused ? (missed ? tr`Resume (${missed} new)` : tr('Resume')) : tr('Pause');
  const empty = mode === 'access' ? (requests.some(fits) ? '' : tr('No request yet.')) : !picked.size ? tr`Choose up to ${CONTAINERS} containers.` : merged().length ? '' : tr('One moment.');
  $('lvnote').textContent = empty;
};
// Everything anew, after a choice or a pause.
const paint = () => {
  put('lvbox', ...(mode === 'access' ? requests.filter(fits).map(request) : merged().map(entry)));
  for (const e of box().children) e.classList.toggle('picked', marked.has(said_(e)));
  chips(); state(); toEnd();
};
const add = rows => {
  const low = atEnd();
  requests.push(...rows);
  // Lines are taken away only at the end, so that what is being read stays.
  if (low || requests.length > MOST * 2) requests = requests.slice(-MOST);
  if (paused) { missed += rows.filter(fits).length; return state() }
  box().append(...rows.filter(fits).map(request));
  if (low) { while (box().childElementCount > MOST) box().firstChild.remove(); toEnd() }
  chips(); state();
};

const chip = (set, x, label, colour) => {
  const b = h('button', { 'aria-pressed': String(set.has(x)), 'data-k': 'lv:' + label, ...(colour && { css: { '--s': colour } }) }, colour && h('i'), text(label));
  b.addEventListener('click', () => { if (set.has(x)) set.delete(x); else if (set !== picked || set.size < CONTAINERS) set.add(x); paint(); open() });
  return b;
};
let drawn = '';
const chips = () => {
  const names = mode === 'access' ? [...new Set([...services, ...requests.map(r => r[6])])].filter(AX.shows).sort() : [...new Set(AX.ui.nodes().flatMap(n => (n.containers || []).map(c => c.name)))].sort();
  const chosen = mode === 'access' ? services : picked, key = [mode, ...names, '|', ...chosen, '|', ...classes, AX.lang].join();
  if (key === drawn) return; drawn = key;
  put('lvwhat', ...names.map(n => chip(chosen, n, n, hue(n))));
  put('lvstatus', ...(mode === 'access' ? ['2', '3', '4', '5'].map(c => Object.assign(chip(classes, c, c + 'xx'), { title: tr(MEANING[c]) })) : []));
};

const shut = () => { source?.close(); source = null; asked = '' };
const open = () => {
  const D = AX.ui.data(), here = D?.gate && AX.ui.view() === 'traffic' && !document.hidden;
  const url = !here ? '' : mode === 'access' ? '?all=1' : picked.size ? '?logs=' + encodeURIComponent([...picked].join()) : '';
  if (url === asked) return; shut(); asked = url; if (!url) return;
  // The server sends what it still holds again.
  requests = []; said = {}; put('lvbox'); state();
  source = new EventSource('/gate/live/stream' + url);
  source.addEventListener('requests', e => add(JSON.parse(e.data)));
  source.addEventListener('log', e => {
    const { n, t } = JSON.parse(e.data); const low = atEnd() || !box().childElementCount; said[n] = t;
    if (paused || !low) { missed++; return state() }
    paint();
  });
  source.onerror = () => { if (source?.readyState === 2) { shut(); $('lvnote').textContent = tr('No answer. The second lock has to be open.') } };
};

// Where the browser can, without its own bars too; the CSS alone covers the page.
const wide = on => {
  const panel = $('follow');
  if (panel.classList.contains('wide') === on) return;
  if (on) panel.requestFullscreen?.().catch(() => {}); else if (document.fullscreenElement === panel) document.exitFullscreen();
  $('follow').classList.toggle('wide', on); $('lvwide').setAttribute('aria-pressed', String(on)); $('lvwide').textContent = tr(on ? 'Leave full screen' : 'Full screen'); document.body.style.overflow = on ? 'hidden' : '';
};
// Left with Esc or the button of the browser.
document.addEventListener('fullscreenchange', () => { if (!document.fullscreenElement) wide(false) });
$('lvwide').addEventListener('click', () => { wide(!$('follow').classList.contains('wide')); toEnd() });
addEventListener('keydown', e => { if (e.key === 'Escape') wide(false) });
// A tap picks a line and holds the stream; a second tap lets it go.
$('lvbox').addEventListener('click', e => {
  const line = e.target.closest('#lvbox > div'); if (!line || !getSelection().isCollapsed) return;
  const text_ = said_(line); if (line.classList.toggle('picked')) marked.add(text_); else marked.delete(text_);
  if (marked.size && !paused) { paused = true; missed = 0; state() }
  copier();
});
$('lvcopy').addEventListener('click', async () => {
  try { await navigator.clipboard.writeText([...box().children].filter(e => e.classList.contains('picked')).map(said_).join('\n')) } catch { $('lvnote').textContent = tr('The browser did not allow copying.'); return }
  marked.clear(); copier(); paused = false; missed = 0; paint(); $('lvnote').textContent = tr('Copied.');
});
const draw = D => {
  // With the live logs the short list beside the graphic says the same twice.
  $('tail').hidden = !!D.gate; document.querySelector('.flowbox').classList.toggle('alone', !!D.gate);
  if (AX.ui.view() !== 'traffic') wide(false);
  $('follow').hidden = !D.gate || AX.ui.view() !== 'traffic';
  if (D.gate && AX.ui.view() === 'traffic') chips();
  open();
};
AX.on('*', draw);
AX.on('cockpit', () => { services.delete('cockpit'); paint() });
document.addEventListener('visibilitychange', () => open());
$('lvmode').addEventListener('click', e => {
  const to = e.target.dataset.mode; if (!to || to === mode) return;
  mode = to; paused = false; missed = 0; marked.clear(); copier();
  for (const b of $('lvmode').children) b.setAttribute('aria-pressed', String(b.dataset.mode === mode));
  put('lvbox'); paint(); open();
});
$('lvfind').addEventListener('input', e => { find = e.target.value.trim().toLowerCase(); paint() });
$('lvpause').addEventListener('click', () => { paused = !paused; missed = 0; if (paused) state(); else paint() });
// Back at the end, the containers go on.
$('lvbox').addEventListener('scroll', () => { if (mode === 'containers' && !paused && missed && atEnd()) { missed = 0; paint() } });
}
