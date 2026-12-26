// Muting alerts (V-325): pause all of them, accept the disk error counters,
// or quiet one open finding. The page only asks the second lock; AXIOM does
// it within a minute and says so by Matrix.
'use strict';
{
const { h, put, $, tr, clock } = AX.ui;
const say = text => { $('alsay').textContent = text };
const ask = async (what, more) => {
  say(tr('One moment.'));
  try {
    const r = await fetch('/gate/mute', { method: 'POST', body: JSON.stringify({ what, ...more }), redirect: 'error', cache: 'no-store' });
    say(r.status === 202 ? tr('Noted. AXIOM does it within a minute.') : tr('Refused. The second lock has to be open.'));
  } catch { say(tr('No answer. The second lock has to be open.')) }
};
const button = (label, what, more, sure) => {
  const b = h('button', { 'data-k': 'al:' + label }, label);
  b.addEventListener('click', () => { if (!sure || confirm(tr(sure))) ask(what, more) });
  return b;
};
AX.on('*', D => {
  $('alerts').hidden = !D.gate || AX.ui.view() !== 'live';
  if (!D.gate) return;
  const until = D.alerts.until;
  $('alsum').textContent = until ? tr`Alerts are paused until ${clock(until)}` : tr('Alerts');
  put('albuttons', ...(until ? [button('Resume alerts', 'release')] : [['1', 60], ['4', 240], ['24', 1440]].map(([n, m]) => button(tr`Pause ${n} h`, 'pause', { minutes: String(m) }))),
    button('Accept disk errors', 'accept', {}, 'Accept the error counters of the disks as they are now?'));
});
// The buttons of the open findings.
document.addEventListener('click', e => {
  const b = e.target.closest?.('[data-mute]'); if (!b) return;
  ask(b.dataset.how, { key: b.dataset.mute });
  b.disabled = true;
});
}
