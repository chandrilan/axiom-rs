'use strict';
// Opens a view and says what is wrong with it in the attribute `data-probe` of
// its own page: in the width of a phone and in German how it looks (V-733),
// with `press=WIDTH` what its buttons do (V-736), with `back=open|closed` what
// looking back shows with the second lock in that state (V-775).
(() => {
  const asked = new URLSearchParams(location.search), view = asked.get('view'), press = +asked.get('press'), back = asked.get('back');
  // The service answers this page with a night that runs.
  document.cookie = asked.get('night') ? 'night=1' : 'night=; max-age=0';
  localStorage.clear();
  localStorage.setItem('axiom-lang', 'de');
  const frame = document.createElement('iframe');
  frame.width = press || 390; frame.height = 844;
  frame.src = `index.html#${view}`;
  document.body.append(frame);
  const wait = ms => new Promise(done => setTimeout(done, ms));
  const lies = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom - 3 && a.bottom > b.top + 3;
  // What a button can open over the view, and the button that closes it again.
  const OVER = [['#logdlg[open]', '#logshut'], ['#bigview:not([hidden])', '#bigshut'], ['#follow.wide', '#lvwide']];
  const clicks = async (doc, bad) => {
    const win = frame.contentWindow, seen = new Set();
    // A click made by a script may not do these; and no question is answered.
    win.Element.prototype.requestFullscreen = () => Promise.resolve();
    if (win.navigator.clipboard) win.navigator.clipboard.writeText = () => Promise.resolve();
    win.confirm = () => false;
    // The points of the databases never rest on the map; without a graphics
    // card its pictures would take minutes, so there are two a second.
    if (view === 'live') win.requestAnimationFrame = draw => win.setTimeout(() => draw(win.performance.now()), 500);
    const key = b => b.dataset.k || b.id || `${b.closest('[id]')?.id}:${b.textContent}`;
    const can = b => !b.disabled && b.checkVisibility() && !seen.has(key(b));
    let closing = 0;
    for (let n = 0; ; n++) {
      if (n === 1000) { bad.push('more than 1000 presses: not every button was tried'); break }
      if (frame.contentWindow !== win || !win.location.pathname.endsWith('/index.html')) { bad.push(`a button left the page: ${[...seen].at(-1)}`); break }
      if (win.location.hash.split('/')[0] !== `#${view}`) { win.location.hash = view; await wait(50) }
      const over = OVER.find(([open]) => doc.querySelector(open));
      const close = over && doc.querySelector(over[1]);
      const next = [...(over ? doc.querySelector(over[0]) : doc).querySelectorAll('button')].find(b => b !== close && can(b));
      if (next) { seen.add(key(next)); next.click() }
      else if (!over) break;
      else if (++closing > 30) { bad.push(`"${close.textContent}" does not close what was opened: ${over[0]}`); break }
      else close.click();
      if (!over) closing = 0;
      await wait(10);
    }
    if (view === 'resources' && seen.size < 20) bad.push(`only ${seen.size} buttons were pressed`);
  };
  // The map in space, and the flat one after the graphics card was lost.
  const map = async (doc, bad) => {
    const win = frame.contentWindow, box = doc.querySelector('#map'), canvas = box.querySelector('.gl');
    // Without WebGL the page is flat from the beginning.
    if (!canvas) return;
    const taken = (on, event) => { on.dispatchEvent(event); return event.defaultPrevented };
    const wheel = () => taken(box, new win.WheelEvent('wheel', { deltaY: 1, bubbles: true, cancelable: true }));
    if (!canvas.getAttribute('aria-label')) bad.push('the map has no name');
    if (taken(canvas, new win.KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true, cancelable: true }))) bad.push('the map takes the shortcuts of the browser');
    // A drag that begins on a name turns the map, and is no click on it.
    const name = box.querySelector('.labels .mark:not(.back, .gone, [aria-pressed="true"])');
    const panel = doc.querySelector('#panel'), shown = panel.querySelector('h2').textContent;
    // New data makes the names anew, also in the middle of a drag: it is
    // tried again on the name that is there then. On a busy machine the next
    // picture can take a while.
    let turned = false;
    for (let round = 0; round < 3 && !turned; round++) {
      const on = box.querySelector(`.labels .mark[data-n="${name.dataset.n}"]`), before = on.style.transform;
      const finger = (kind, x) => on.dispatchEvent(new win.PointerEvent(kind, { pointerId: 1, pointerType: 'touch', clientX: x, clientY: 300, bubbles: true }));
      finger('pointerdown', 100); finger('pointermove', 130); finger('pointermove', 190); finger('pointerup', 190);
      on.dispatchEvent(new win.MouseEvent('click', { detail: 1, bubbles: true }));
      for (let i = 0; i < 100 && on.isConnected && on.style.transform === before; i++) await wait(100);
      turned = on.style.transform !== before;
    }
    if (!turned) bad.push('a drag that begins on a name does not turn the map');
    if (panel.querySelector('h2').textContent !== shown) bad.push('the end of a drag counts as a click');
    // On a narrow page a tap leaves the map in view, the next one goes to the details (V-785).
    // New data makes the names anew.
    const own = () => box.querySelector(`.labels .mark[data-n="${name.dataset.n}"]`);
    // Whether the page goes to the details is asked of the panel: the browser
    // itself can still scroll to `#live` while the page loads.
    let led = 0;
    panel.scrollIntoView = () => led++;
    own().click();
    for (let i = 0; i < 100 && own().getAttribute('aria-pressed') !== 'true'; i++) await wait(100);
    if (own().getAttribute('aria-pressed') !== 'true') bad.push('a tap does not mark the service');
    if (!own().querySelector('.more').checkVisibility()) bad.push('the marked service does not show the way to its details');
    if (led) bad.push('a tap on the map scrolls away from it');
    await wait(500);
    own().click();
    if (led !== 1) bad.push('a second tap does not lead to the details');
    if (!wheel()) bad.push('the wheel does not zoom the map after a click');
    canvas.getContext('webgl2').getExtension('WEBGL_lose_context').loseContext();
    for (let i = 0; i < 50 && box.className !== 'flat'; i++) await wait(100);
    if (box.className !== 'flat') return bad.push('without its graphics the map does not become the flat one');
    if (wheel()) bad.push('the flat map swallows the wheel');
    const over = Math.max(...[...box.querySelectorAll('.zone')].map(z => z.getBoundingClientRect().bottom)) - box.getBoundingClientRect().bottom;
    if (over > 1) bad.push(`the flat map runs over what stands below it by ${Math.round(over)} px`);
    // At the next look the map in space is tried again (V-782).
    for (const page of ['#system', '#live']) { win.location.hash = page; await wait(500) }
    if (box.className !== 'space') bad.push('the map in space does not come back at the next look');
  };
  const look = async () => {
    await wait(3000);
    const doc = frame.contentDocument, bad = [];
    // On a busy machine the charts can take longer than that.
    for (let i = 0; view === 'resources' && i < 100 && !doc.querySelector('#rescharts .res'); i++) await wait(100);
    if (press) await clicks(doc, bad);
    else if (back) {
      doc.querySelector('[data-k="respick-back"]').click();
      await wait(2000);
      const drawn = doc.querySelectorAll('#rescharts .res').length, text = doc.querySelector('#rescharts').textContent;
      if (back === 'open' ? !drawn : drawn || text.length < 20) bad.push(`looked back with the lock ${back}: ${drawn} charts, "${text.slice(0, 80)}"`);
    }
    else if (view === 'resources') {
      doc.querySelector('#rescharts [data-every]')?.click();
      for (let i = 0; i < 60; i++) {
        const next = doc.querySelector('#rescharts [data-help][aria-expanded="false"]');
        if (!next) break;
        next.click();
        await wait(20);
      }
      const cards = [...doc.querySelectorAll('#rescharts .res')];
      if (!cards.length) bad.push('no chart is drawn');
      for (const card of cards) {
        const name = card.querySelector('h3').textContent, help = card.querySelector('.rhelp');
        if (!help?.textContent.trim()) { bad.push(`no explanation: ${name}`); continue }
        const range = doc.createRange(); range.selectNodeContents(help);
        for (const button of card.querySelectorAll('.rhead .rfull')) {
          const own = doc.createRange(); own.selectNodeContents(button);
          if ([...range.getClientRects()].some(line => lies(line, own.getBoundingClientRect()))) bad.push(`"${button.textContent}" lies over the explanation: ${name}`);
        }
      }
      // "⛶" in "Details" enlarges that chart, "Back" returns step by step.
      doc.querySelector('#rescharts [data-every]')?.click();
      const big = doc.querySelector('#bigview'), shown = () => big.hidden ? 0 : big.querySelectorAll('.res').length;
      // Full screen needs a real press; without one Chrome complains.
      big.requestFullscreen = null;
      for (const name of [...doc.querySelectorAll('#rescharts [data-detail]')].map(b => b.dataset.detail)) {
        doc.querySelector(`#rescharts [data-detail="${name}"]`).click();
        const all = shown();
        big.querySelector('[data-big]')?.click();
        if (shown() !== 1) bad.push(`"⛶" in the details does not enlarge: ${name}`);
        doc.querySelector('#bigshut').click();
        if (all > 1 && shown() !== all) bad.push(`"Back" does not return to the details: ${name}`);
        if (!big.hidden) doc.querySelector('#bigshut').click();
      }
    }
    else if (view === 'live' && asked.get('night')) card(doc, bad);
    else if (view === 'live') await map(doc, bad);
    const wide = doc.documentElement.scrollWidth - doc.documentElement.clientWidth;
    if (!press && wide > 1) bad.push(`the page scrolls sideways by ${wide} px`);
    for (const table of press ? [] : doc.querySelectorAll('table.cards')) {
      const over = table.parentElement.scrollWidth - table.parentElement.clientWidth;
      if (table.offsetParent && over > 1) bad.push(`a table is cut off by ${over} px`);
    }
    document.body.dataset.probe = JSON.stringify(bad);
  };
  // V-748: the card of the running night the service sends: its rows stand
  // one after the other on one scale, and the time offline is counted.
  function card(doc, bad) {
    const rows = [...doc.querySelectorAll('#runsteps li')];
    if (rows.length < 3) { bad.push(`the card of the running night has ${rows.length} rows`); return }
    const left = rows.map(li => li.querySelector('.track i')).filter(Boolean).map(i => parseFloat(i.style.left));
    if (left.length < 2 || left.some((x, n) => n && x < left[n - 1] - 0.01) || left.at(-1) <= left[0]) bad.push(`the bars of the running night do not follow each other: ${left}`);
    const offline = rows.find(li => /Services offline|Dienste offline/.test(li.firstChild.textContent));
    if (!offline || !/2 min/.test(offline.children[2].textContent)) bad.push(`the time offline is wrong: ${offline?.children[2].textContent}`);
  }
  frame.addEventListener('load', () => { look().catch(error => { document.body.dataset.probe = JSON.stringify([String(error)]) }) }, { once: true });
})();
