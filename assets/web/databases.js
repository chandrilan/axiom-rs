// The databases (V-342): size of each with its ten largest tables, growth,
// connections and their limit.
'use strict';
{
const { h, put, $, num, fix, size, ram, date, tr, sum, nice, spark } = AX.ui;
const WHY = { password: 'It asks for a password that its container does not name.', tool: 'Its container has no program to ask with.', silent: 'It gives no answer.' };
const SILENT = { password: 'Password unknown: {0}', tool: 'No program to ask with: {0}', silent: 'No answer: {0}' };
const opened = new Set(); let long = null;
// One that gives nothing to show shares a line with the others (V-763).
const mute = d => d.problem && !d.sizes.length && (d.connections || [null])[0] === null;
const whole = d => d.sizes.filter(x => x[1] === ''), memory = d => /Redis|Valkey/.test(d.kind);
// Bytes a month, from the last 30 days and at least one week.
const growth = (d, x) => { const o = d.old.find(o => o[0] === x[0] && o[1] === x[1]), days = o ? (x[3] - o[3]) / 86400 : 0; return days >= 6.5 ? (x[2] - o[2]) / days * 30 : null };
const month = g => g === null ? '' : Math.abs(g) < 1e5 ? tr('steady') : tr`${(g < 0 ? '−' : '+') + size(Math.abs(g))} a month`;
const title = (d, all) => { const own = nice(d.stack), twins = all.filter(o => o.stack === d.stack).length > 1; return own + (own.includes(d.kind) ? '' : ' · ' + d.kind) + (twins && all.filter(o => o.stack === d.stack && o.kind === d.kind).length > 1 ? ` (${d.container})` : '') };
// What the maker still fixes; half a year before the end it is pointed out.
const support = d => {
  const day = d.support && Date.parse(d.support) / 1000, now = AX.ui.data().at; if (!day) return null;
  const on = new Date(day * 1000).toLocaleDateString(AX.loc === 'de-DE' ? AX.loc : 'en-GB', { day: 'numeric', month: 'long', year: 'numeric' });
  return h('p', { class: day - now < 182 * 86400 ? 'new' : 'dim' }, day < now ? tr`Support of this version ended on ${on}.` : tr`Support of this version ends on ${on}.`);
};
AX.support = support;
const one = (d, all) => {
  const [n, most] = d.connections || [null, null], full = n !== null && most ? n / most : 0, list = whole(d), series = d.series.map(x => x[1]);
  return h('div', { class: 'dbbox' }, h('h3', {}, title(d, all)), h('p', { class: 'dim' }, [d.version, d.problem ? tr(WHY[d.problem] || WHY.silent) : null].filter(Boolean).join(' · ')), support(d),
    n !== null && h('div', { class: 'conn' }, h('span', {}, most ? tr`${num(n)} of ${num(most)} connections` : tr`${num(n)} connections`), h('div', { class: 'track' }, h('i', { class: full > .8 ? 'bad' : '', css: { left: 0, width: Math.min(100, full * 100) + '%' } })), h('small', {}, d.peak ? tr`at most ${num(d.peak)} in 30 days` : ''), series.length > 2 ? spark(series, 90, 26) : h('span')),
    d.rate !== null && h('div', { class: 'conn' }, h('span', {}, tr(AX.WORK(d))), h('b', {}, fix(d.rate, d.rate < 10 ? 1 : 0)), h('small', {}, ''), d.rates.length > 2 ? spark(d.rates.map(x => x[1]), 90, 26) : h('span')),
    memory(d) ? list.map(x => h('p', {}, tr`${ram(x[2])} in the RAM`)) : list.map(x => {
      const key = d.container + '/' + x[0], tables = d.sizes.filter(t => t[1] !== '' && t[0] === x[0]), top = tables[0]?.[2] || 1, line = (long?.[key] || []).map(p => p[1]);
      return h('details', { class: 'db', open: opened.has(key), on: { toggle: e => e.target.open ? opened.add(key) : opened.delete(key) } },
        h('summary', { 'data-k': 'db:' + key }, h('b', {}, document.createTextNode(x[0])), line.length > 2 ? spark(line, 90, 26) : h('span'), h('small', {}, month(growth(d, x))), h('span', {}, size(x[2]))),
        h('ul', { class: 'ranks' }, tables.length ? tables.map(t => h('li', { title: month(growth(d, t)) }, h('span', {}, document.createTextNode(t[1])), h('i', { css: { '--w': t[2] / top * 100 + '%', '--c': 'var(--needs)' } }), h('b', {}, size(t[2])))) : h('li', {}, h('span', {}, 'No tables.'))));
    }));
};
const draw = D => {
  const all = [...D.databases].sort((a, b) => memory(a) - memory(b) || sum(whole(b), x => x[2]) - sum(whole(a), x => x[2])), disk = all.filter(d => !memory(d)), lists = disk.flatMap(whole);
  $('dbs').hidden = !all.length; if (!all.length) return;
  const at = Math.max(0, ...lists.map(x => x[3]));
  $('dbh').textContent = lists.length ? tr`${num(lists.length)} databases take ${size(sum(lists, x => x[2]))}` : tr('Databases');
  $('dbcap').textContent = tr('Sizes are measured once a day, connections every 15 minutes. Open a database to see its ten largest tables.') + (at ? ' ' + tr`Last measured on ${date(at)}.` : '');
  const silent = Object.entries(SILENT).map(([why, said]) => {
    const names = all.filter(d => mute(d) && (SILENT[d.problem] ? d.problem : 'silent') === why).map(d => title(d, all));
    return names.length > 0 && h('p', { class: 'dim' }, document.createTextNode(AX.ui.tr(said).replace('{0}', names.join(', '))));
  });
  put('dblist', [all.filter(d => !mute(d)).map(d => one(d, all)), silent]);
};
AX.on('storage', async D => { draw(D); const L = await AX.ui.history(); if (L?.databases && L.databases !== long) { long = L.databases; if (AX.ui.view() === 'storage') draw(AX.ui.data()) } });
}
