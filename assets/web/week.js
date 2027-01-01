// The last seven days in a few lines (V-388), worked out from the data of
// this page. Nothing is sent anywhere.
'use strict';
{
const { h, put, num, size, long, date, tr, sum, nice, fix } = AX.ui;
const WEEK = 7 * 86400;
const line = (what, said, bad) => h('li', {}, h('span', {}, what), h('span', { class: bad ? 'new' : 'dim' }, said));

AX.on('live', D => {
  const since = D.at - WEEK;
  const own = D.trouble.list.filter(r => r[4] === null && (r[2] ?? D.at) > since), worst = [...own].sort((a, b) => ((b[2] ?? D.at) - b[1]) - ((a[2] ?? D.at) - a[1]))[0];
  // A night is a day, however often something was started in it.
  const nights = new Map(); for (const [, , status, from] of D.nights) if (from > since) { const day = date(from); nights.set(day, (nights.get(day) ?? true) && status === 0) }
  const failed = [...nights.values()].filter(ok => !ok).length;
  const updates = D.trouble.updates.filter(u => u.at > since), changed = sum(updates, u => u.items.length);
  const restarts = sum(D.server.falls, f => f[4]);
  const grown = [['root', 'System disk'], ['raid', 'Data disk'], ['backup', 'Backup disk']].map(([key, name]) => { const all = D.growth[key] || [], past = all.filter(x => x[0] <= since).at(-1) || all[0], last = all.at(-1); return past && last && past !== last ? `${tr(name)} ${(last[1] - past[1] >= 0 ? '+' : '−') + fix(Math.abs((last[1] - past[1]) / 10), 1)} %` : '' }).filter(Boolean);
  put('wklist',
    line('Disturbances', own.length ? tr`${num(own.length)}, the longest ${long((worst[2] ?? D.at) - worst[1])}: ${worst[3]}` : tr('none'), own.length > 0),
    line('Nights', nights.size ? failed ? tr`${num(failed)} of ${num(nights.size)} with a failed step` : tr`all ${num(nights.size)} went well` : tr('none recorded'), failed > 0),
    line('Updates', updates.length ? tr`${num(changed)} changes in ${num(updates.length)} nights` : tr('none')),
    line('Restarts and out of memory', restarts ? num(restarts) : tr('none'), restarts > 0),
    line('Backup', D.backup ? tr`${long(D.at - D.backup)} old` : tr('never'), !D.backup || D.at - D.backup > 2 * 86400),
    line('Second copy', D.copy.at ? tr`${long(D.at - D.copy.at)} old` : tr('none yet'), D.copy.at && D.at - D.copy.at > WEEK),
    grown.length > 0 && line('Disks', grown.join(', ')));
});
}
