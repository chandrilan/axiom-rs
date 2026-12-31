'use strict';
// V-733: opens a view in the width of a phone, in German, and says what is
// wrong with it in the attribute `data-probe` of its own page.
(() => {
  const view = new URLSearchParams(location.search).get('view');
  localStorage.setItem('axiom-lang', 'de');
  const frame = document.createElement('iframe');
  frame.width = 390; frame.height = 844;
  frame.src = `index.html#${view}`;
  document.body.append(frame);
  const wait = ms => new Promise(done => setTimeout(done, ms));
  const lies = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom - 3 && a.bottom > b.top + 3;
  const look = async () => {
    await wait(3000);
    const doc = frame.contentDocument, bad = [];
    if (view === 'resources') {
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
    const wide = doc.documentElement.scrollWidth - doc.documentElement.clientWidth;
    if (wide > 1) bad.push(`the page scrolls sideways by ${wide} px`);
    for (const table of doc.querySelectorAll('table.cards')) {
      const over = table.parentElement.scrollWidth - table.parentElement.clientWidth;
      if (table.offsetParent && over > 1) bad.push(`a table is cut off by ${over} px`);
    }
    document.body.dataset.probe = JSON.stringify(bad);
  };
  frame.addEventListener('load', () => { look().catch(error => { document.body.dataset.probe = JSON.stringify([String(error)]) }) }, { once: true });
})();
