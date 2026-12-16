// Flint password helper: runs in the main frame of every website. It tells Flint when
// the page has a login form and when a login is submitted, and lets Flint fill one in.
(() => {
  if (window.top !== window || window.__flintPw || location.protocol === 'flint:') return;
  const wv = window.chrome && window.chrome.webview;
  if (!wv) return;
  const post = (m) => { try { wv.postMessage(Object.assign({ flint: 'pw' }, m)); } catch (e) {} };

  const visible = (el) => {
    if (!el || el.disabled) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) return false;
    const s = getComputedStyle(el);
    return s.visibility !== 'hidden' && s.display !== 'none' && s.opacity !== '0';
  };
  const textLike = (i) => /^(text|email|tel|)$/i.test(i.getAttribute('type') || '');
  const passwordFields = () => Array.from(document.querySelectorAll('input[type=password]')).filter(visible);
  const isSignup = () => {
    const p = passwordFields();
    return p.length >= 2 || p.some((x) => /new-password/i.test(x.autocomplete || ''));
  };
  const userFieldFor = (pw) => {
    const scope = pw.form || document;
    const inputs = Array.from(scope.querySelectorAll('input')).filter((i) => textLike(i) && visible(i));
    const named = inputs.find((i) => /username|email/i.test(i.autocomplete || ''));
    if (named) return named;
    let best = null;
    for (const i of inputs) if (i.compareDocumentPosition(pw) & Node.DOCUMENT_POSITION_FOLLOWING) best = i;
    return best;
  };
  const setValue = (el, v) => {
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
    el.focus();
    desc.set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };

  let reported = false;
  const check = () => {
    if (!reported && passwordFields().length) {
      reported = true;
      post({ type: 'form', signup: isSignup() });
    }
  };

  let lastSent = '';
  const capture = () => {
    const pws = passwordFields().filter((p) => p.value);
    if (!pws.length) {
      // A username-only step (e.g. "Next" on a two-step sign-in): remember the name.
      const u = Array.from(document.querySelectorAll('input')).find((i) =>
        textLike(i) && visible(i) && i.value &&
        /user|email|login|identifier|account/i.test((i.name || '') + (i.id || '') + (i.autocomplete || '') + (i.type || '')));
      if (u) post({ type: 'username', value: u.value });
      return;
    }
    const user = userFieldFor(pws[0]);
    const msg = {
      type: 'submit',
      username: user ? user.value : '',
      password: pws[0].value,
      newPassword: pws.length > 1 ? pws[pws.length - 1].value : '',
    };
    const key = JSON.stringify(msg);
    if (key === lastSent) return;
    lastSent = key;
    post(msg);
  };
  document.addEventListener('submit', capture, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target && e.target.tagName === 'INPUT') capture();
  }, true);
  document.addEventListener('click', (e) => {
    const t = e.target && e.target.closest && e.target.closest('button, input[type=submit], input[type=button], [role=button]');
    if (t) capture();
  }, true);

  const fill = (username, password) => {
    const pws = passwordFields();
    if (!pws.length) return false;
    const user = userFieldFor(pws[0]);
    if (user && username && !user.value) setValue(user, username);
    if (!pws[0].value) setValue(pws[0], password);
    return true;
  };
  const generate = (password) => {
    const pws = passwordFields();
    const targets = isSignup() ? pws.filter((p) => !/current-password/i.test(p.autocomplete || '')) : pws;
    targets.forEach((p) => setValue(p, password));
    return targets.length > 0;
  };
  Object.defineProperty(window, '__flintPw', { value: Object.freeze({ fill, generate }), enumerable: false });

  const start = () => {
    check();
    let t = 0;
    new MutationObserver(() => {
      if (reported) return;
      clearTimeout(t);
      t = setTimeout(check, 300);
    }).observe(document.documentElement, { childList: true, subtree: true });
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
})();
