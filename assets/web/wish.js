// What the cockpit can ask for (V-325): mute alerts, start, stop and restart a
// stack, run a job or the backup now, restart the server. The page only asks
// the second lock; AXIOM does it within a minute and says so by Matrix.
'use strict';
{
const { h, put, $, tr, clock } = AX.ui;
const say = text => { $('alsay').textContent = text };
const ask = async (what, more) => {
  say(tr('One moment.'));
  try {
    const r = await fetch('/gate/wish', { method: 'POST', body: JSON.stringify({ what, ...more }), redirect: 'error', cache: 'no-store' });
    say(r.status === 202 ? tr('Noted. AXIOM does it within a minute.') : tr('Refused. The second lock has to be open.'));
  } catch { say(tr('No answer. The second lock has to be open.')) }
};
const button = (label, what, more, sure) => {
  const b = h('button', { 'data-k': 'al:' + label }, label);
  b.addEventListener('click', () => { if (!sure || confirm(tr(sure))) ask(what, more) });
  return b;
};
// What was asked for here and failed within the last hour (V-773), on every page.
const DID = { start: 'Start', stop: 'Stop', restart: 'Restart', job: 'Run now', backup: 'Back up now', reboot: 'Restart now', unban: 'Unblock', unblock: 'Unblock', ncreset: 'Unblock' };
AX.on('*', D => {
  const list = D.failed || []; $('invain').hidden = !list.length;
  put('invainlist', ...list.map(([at, what, key, why]) => h('li', {}, h('span', {}, h('b', {}, document.createTextNode((what === 'reboot' && key ? key === 'off' ? [tr('Cancel the planned restart')] : [tr('Restart at'), key] : [tr(DID[what] || 'Alerts'), key]).filter(Boolean).join(' '))), h('small', {}, document.createTextNode(why))), h('small', { class: 'new' }, tr`failed at ${clock(at)}`))));
});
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
// The buttons of actions, on any page. The service wants a fresh unlock.
const SURE = { stop: 'Stop {0}? Whatever needs it stops working.', restart: 'Restart {0}? It is away for a moment.', job: 'Run {0} now?', backup: 'Back up now? The services stand still meanwhile.', reboot: 'Restart the server now?', unban: 'Unblock {0} at CrowdSec? It can try again at once.', unblock: 'Unblock {0} at the login service? It can try again at once.', ncreset: 'Forget the failed tries of {0} in Nextcloud? It can try again at once.' };
// What waits for an unlock (V-705): done once when the browser comes back.
const WAITS = 'axiom-wish';
const act = async (what, key, button, again) => {
  const label = button.textContent; button.disabled = true;
  let said = 'No answer. The second lock has to be open.';
  try {
    const r = await fetch('/gate/wish', { method: 'POST', body: JSON.stringify({ what, key }), redirect: 'error', cache: 'no-store' });
    if (r.status === 202) said = 'Noted. AXIOM does it within a minute.';
    else if (r.status === 403 && (await r.json().catch(() => ({}))).fresh === false) {
      // Straight to the unlock, once: a second refusal is only said.
      if (!again) { sessionStorage.setItem(WAITS, JSON.stringify({ what, key, at: Date.now() })); location.href = '/gate/?again' + location.hash; return }
      said = 'Refused. The second lock has to be open.';
    }
    else said = 'Refused. The second lock has to be open.';
  } catch { /* said already */ }
  button.textContent = said ? tr(said) : label;
  setTimeout(() => { button.textContent = label; button.disabled = false }, 4000);
};
document.addEventListener('click', e => {
  const b = e.target.closest?.('[data-act]'); if (!b) return;
  const what = b.dataset.act; let key = b.dataset.key || '';
  if (what === 'reboot' && b.dataset.at) { key = $(b.dataset.at).value; if (!key) return }
  const sure = SURE[what] && (what !== 'reboot' || !key);
  if (!sure || confirm(tr(SURE[what]).replace('{0}', b.dataset.name || key))) act(what, key, b);
});
AX.on('*', D => {
  $('acts').hidden = !D.gate;
  const kept = sessionStorage.getItem(WAITS); if (!kept || !D.gate) return;
  sessionStorage.removeItem(WAITS);
  const { what, key, at } = JSON.parse(kept); if (Date.now() - at > 180000) return;
  // After the views have drawn their buttons.
  setTimeout(() => act(what, key, document.querySelector(`[data-act="${CSS.escape(what)}"][data-key="${CSS.escape(key)}"]`) || h('button', {}), true), 500);
});
}
