// The second lock of the AXIOM web cockpit: a code or a passkey.
'use strict';
{
const { t, loc } = AX, $ = id => document.getElementById(id);
const text = b => btoa(String.fromCharCode(...new Uint8Array(b))).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
const bytes = s => Uint8Array.from(atob(s.replaceAll('-', '+').replaceAll('_', '/')), c => c.charCodeAt(0));
const device = () => { const u = navigator.userAgent, f = l => (l.find(x => u.includes(x[0])) || [0, ''])[1]; return [f([['Firefox', 'Firefox'], ['Edg', 'Edge'], ['Chrome', 'Chrome'], ['Safari', 'Safari']]), f([['Android', 'Android'], ['iPhone', 'iPhone'], ['iPad', 'iPad'], ['Windows', 'Windows'], ['Mac', 'Mac'], ['Linux', 'Linux']])].filter(Boolean).join(', ') };
const say = m => { $('say').textContent = m || '' };
const post = async (what, body) => {
  const r = await fetch('/gate/' + what, { method: 'POST', body: JSON.stringify(body || {}), redirect: 'error', cache: 'no-store' });
  return { ok: r.ok, ...(r.headers.get('content-type') === 'application/json' ? await r.json() : {}) };
};
const refused = r => say(r.wait ? t`Not accepted. The next try is possible in ${r.wait} seconds.` : t('Not accepted. Every code works only once.'));
const state = async stay => {
  const r = await fetch('/gate/state', { redirect: 'error', cache: 'no-store' }); if (!r.ok) throw new Error(r.status);
  const s = await r.json(), able = !!window.PublicKeyCredential;
  const again = location.search === '?again';
  // Unlocked, there is nothing to do here: straight to the cockpit, also from
  // a home screen icon made on this page. "Lock" in the cockpit comes with
  // ?manage and stays.
  if (s.until && !stay && !again && location.search !== '?manage') return location.replace('/' + location.hash);
  $('locked').hidden = !!s.until && !again; $('open').hidden = !s.until || again; $('key').hidden = !able || !s.passkeys;
  $('how').textContent = t`This browser then stays unlocked for ${s.days} days.`;
  $('keys').replaceChildren(...(s.list || []).map(k => {
    const li = document.createElement('li'), text = document.createElement('span'), more = document.createElement('small'), del = document.createElement('button');
    text.append(k.name || t('Passkey'), more); more.textContent = t`added ${new Date(k.added * 1000).toLocaleDateString(loc, { dateStyle: 'medium' })}`; del.textContent = t('Delete'); li.append(text, del);
    // The second click deletes.
    del.onclick = async () => { if (!del.dataset.sure) { del.dataset.sure = '1'; del.textContent = t('Really delete'); return } const r = await post('forget', { id: k.id }); await state(true); say(r.ok ? t('Deleted. Browsers opened with it are locked. Remove it in the password manager of the device too.') : t('That did not work. Load the page again.')) };
    return li;
  }));
  if (s.until) { $('until').textContent = t`Until ${new Date(s.until * 1000).toLocaleString(loc, { dateStyle: 'full', timeStyle: 'short' })}, then it asks again.`; $('add').hidden = !able || !s.fresh; $('add').textContent = s.passkeys ? t('Add another passkey') : t('Add a passkey') }
  else if (!stay) ($('key').hidden ? $('code') : $('key')).focus();
};
const run = (button, job) => async e => { e.preventDefault(); $(button).disabled = true; say(); try { await job() } catch (x) { say(x.name === 'NotAllowedError' ? t('Cancelled.') : t('That did not work. Load the page again.')); if (x.name !== 'NotAllowedError') console.error(x) } finally { $(button).disabled = false } };
// First entry: offer the passkey here, otherwise straight on to the page.
const entered = async first => { if (first && window.PublicKeyCredential) { await state(); $('go').focus(); say(t('Tip: with a passkey the next time needs no code.')) } else location.replace('/' + location.hash) };
$('form').onsubmit = run('send', async () => { const s = await (await fetch('/gate/state', { cache: 'no-store' })).json(), r = await post('code', { code: $('code').value, name: device() }); $('code').value = ''; if (r.ok) await entered(!s.passkeys); else { refused(r); $('code').focus() } });
$('key').onclick = run('key', async () => {
  const c = await post('challenge');
  const p = (await navigator.credentials.get({ publicKey: { challenge: bytes(c.challenge), rpId: c.host, userVerification: 'required', allowCredentials: c.ids.map(i => ({ type: 'public-key', id: bytes(i) })) } }));
  const r = await post('passkey', { id: text(p.rawId), client: text(p.response.clientDataJSON), auth: text(p.response.authenticatorData), signature: text(p.response.signature), name: device() });
  if (r.ok) location.replace('/' + location.hash); else refused(r);
});
$('add').onclick = run('add', async () => {
  const c = await post('challenge');
  const p = await navigator.credentials.create({ publicKey: { challenge: bytes(c.challenge), rp: { id: c.host, name: 'AXIOM' }, user: { id: new TextEncoder().encode(c.user).slice(0, 64), name: c.user, displayName: c.user }, pubKeyCredParams: [{ type: 'public-key', alg: -7 }, { type: 'public-key', alg: -257 }], excludeCredentials: c.ids.map(i => ({ type: 'public-key', id: bytes(i) })), authenticatorSelection: { residentKey: 'preferred', userVerification: 'required' }, attestation: 'none' } });
  const r = await post('register', { id: text(p.rawId), key: text(p.response.getPublicKey()), client: text(p.response.clientDataJSON), name: device() });
  await state(true); say(r.ok ? t('The passkey is saved.') : t('The passkey was not accepted. Unlock again and add it within ten minutes.'));
});
$('go').onclick = () => location.replace('/' + location.hash);
$('lock').onclick = run('lock', async () => { await post('lock'); await state() });
state().catch(() => say(t('That did not work. Load the page again.')));
}
