// Shared by Flint's own pages: talking to Flint, and small helpers.
const flint = (() => {
  const wv = window.chrome && window.chrome.webview;
  let next = 1;
  const waiting = new Map();
  const listeners = [];
  if (wv) {
    wv.addEventListener('message', (e) => {
      const m = e.data || {};
      if (m.event) { listeners.forEach((f) => f(m)); return; }
      const w = waiting.get(m.id);
      if (w) { waiting.delete(m.id); w(m.data); }
    });
  }
  return {
    call(cmd, args) {
      return new Promise((resolve) => {
        if (!wv) return resolve(null);
        const id = next++;
        waiting.set(id, resolve);
        wv.postMessage({ id, cmd, args: args || {} });
      });
    },
    onEvent(f) { listeners.push(f); },
  };
})();

const $ = (sel, root) => (root || document).querySelector(sel);
const el = (tag, props, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (k === 'text') e.textContent = v;
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? '' : v);
  }
  // Any depth: a dialog passes [[label, input], ...].
  for (const kid of kids.flat(Infinity)) if (kid !== null && kid !== undefined && kid !== false) e.append(kid.nodeType ? kid : String(kid));
  return e;
};
const hostOf = (url) => { try { return new URL(url).host.replace(/^www\./, ''); } catch (e) { return url; } };
const favicon = (url) => {
  const box = el('span', { class: 'favicon' });
  try {
    const u = new URL(url);
    if (u.protocol === 'http:' || u.protocol === 'https:') {
      // Icons Flint saved while browsing (never fetched from the site by this page).
      const img = el('img', { width: 16, height: 16, alt: '', loading: 'lazy', src: 'flint://favicon/' + encodeURIComponent(u.host) });
      img.onerror = () => { img.remove(); box.textContent = '\uE774'; };
      box.append(img);
      return box;
    }
  } catch (e) {}
  box.textContent = '\uE774';
  return box;
};
let toastTimer = 0;
const toast = (text) => {
  let t = $('.toast');
  if (!t) { t = el('div', { class: 'toast' }); document.body.append(t); }
  t.textContent = text;
  t.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove('show'), Math.max(2200, text.length * 55));
};
const pagesNav = (current) => el('nav', { class: 'pages' },
  [['settings', 'Settings'], ['history', 'History'], ['bookmarks', 'Bookmarks'], ['passwords', 'Passwords'], ['extensions', 'Extensions']]
    .map(([p, n]) => el('a', { href: 'flint://' + p, class: p === current ? 'on' : '' , text: n })));
// A small form dialog. fields: [{name, label, value, type}]. Resolves to values or null.
const askDialog = (title, fields, okText) => new Promise((resolve) => {
  const inputs = fields.map((f) => el('input', { type: f.type || 'text', name: f.name, value: f.value || '', placeholder: f.placeholder || '', autocomplete: 'off', spellcheck: 'false' }));
  const d = el('dialog', {},
    el('form', { method: 'dialog' },
      el('h3', { text: title }),
      fields.map((f, i) => [el('label', { text: f.label }), inputs[i]]),
      el('div', { class: 'actions' },
        el('button', { type: 'button', text: 'Cancel', onclick: () => { d.close(); } }),
        el('button', { class: 'primary', value: 'ok', text: okText || 'Save' }))));
  d.addEventListener('close', () => {
    const ok = d.returnValue === 'ok';
    d.remove();
    resolve(ok ? Object.fromEntries(fields.map((f, i) => [f.name, inputs[i].value])) : null);
  });
  document.body.append(d);
  d.showModal();
  if (inputs[0]) inputs[0].select();
});
const fmtDate = (secs) => {
  const d = new Date(secs * 1000);
  const today = new Date(); today.setHours(0, 0, 0, 0);
  const day = new Date(d); day.setHours(0, 0, 0, 0);
  const diff = Math.round((today - day) / 86400000);
  if (diff === 0) return 'Today';
  if (diff === 1) return 'Yesterday';
  return d.toLocaleDateString(undefined, { weekday: diff < 7 ? 'long' : undefined, year: diff > 300 ? 'numeric' : undefined, month: 'long', day: 'numeric' });
};
