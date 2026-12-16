// Flint's extension compatibility layer. Flint adds it in front of an extension's own code:
// in its background script, and in the pages Flint opens under its toolbar button (popup,
// side panel, and the hidden page that "clicks" the button).
//
// In the WebView2 engine every page (and every popup) is its own one-tab window, so
// questions like "the active tab in the current window" get the popup itself or nothing.
// This answers them with the tab the person is looking at in Flint: the page shown most
// recently. It also lets Flint "click" the toolbar button of extensions without a popup,
// and run the extension's keyboard shortcuts (chrome.commands).
// (Flint refreshes installed extensions whenever this file changes.)
(() => {
  'use strict';
  const g = globalThis;
  if (g.__flintShim || typeof chrome === 'undefined' || !chrome.tabs || !chrome.runtime) return;
  g.__flintShim = true;
  const isWorker = typeof document === 'undefined';
  const isBackgroundPage = () => {
    try { return !!(chrome.extension && chrome.extension.getBackgroundPage && chrome.extension.getBackgroundPage() === g); } catch { return false; }
  };
  const isBackground = isWorker || !!g.__flintBackground || isBackgroundPage();
  const inPage = !isBackground; // A popup, side panel or button page.

  const call = (fn, ...args) => new Promise((resolve, reject) => {
    try {
      fn(...args, (r) => {
        const e = chrome.runtime.lastError;
        e ? reject(new Error(e.message)) : resolve(r);
      });
    } catch (e) { reject(e); }
  });
  const orig = {
    query: chrome.tabs.query.bind(chrome.tabs),
    getCurrentWindow: chrome.windows && chrome.windows.getCurrent && chrome.windows.getCurrent.bind(chrome.windows),
    getWindow: chrome.windows && chrome.windows.get && chrome.windows.get.bind(chrome.windows),
    getAllWindows: chrome.windows && chrome.windows.getAll && chrome.windows.getAll.bind(chrome.windows),
  };
  // A function that also takes a trailing callback, like the chrome.* API.
  const api = (impl) => function (...args) {
    const cb = typeof args[args.length - 1] === 'function' ? args.pop() : null;
    const p = impl(...args);
    if (!cb) return p;
    p.then((r) => cb(r), (e) => { console.warn('[flint]', e); cb(undefined); });
  };
  const replace = (obj, name, fn) => {
    try { obj[name] = fn; } catch {}
    if (obj[name] !== fn) { try { Object.defineProperty(obj, name, { value: fn, configurable: true, writable: true }); } catch {} }
  };

  // Windows holding this extension's own pages (popups), which are never the answer.
  const pageWindows = new Set();
  const myWindow = inPage && orig.getCurrentWindow
    ? call(orig.getCurrentWindow).then((w) => w.id).catch(() => null)
    : Promise.resolve(null);
  // Tell the background first (messages arrive in order), before the page's own code asks it
  // anything.
  if (inPage) { try { chrome.runtime.sendMessage({ __flint: 'page' }, () => void chrome.runtime.lastError); } catch {} }

  const skipSet = async () => {
    const mine = await myWindow;
    const skip = new Set(pageWindows);
    if (mine != null) skip.add(mine);
    return skip;
  };
  const isOwnPage = (t) => (t.url || t.pendingUrl || '').startsWith('chrome-extension://');

  // The tab the person is looking at in Flint: the page shown most recently.
  async function target() {
    const [tabs, skip] = await Promise.all([call(orig.query, {}), skipSet()]);
    const ok = tabs.filter((t) => !skip.has(t.windowId) && !isOwnPage(t));
    ok.sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0));
    return ok[0] || null;
  }

  replace(chrome.tabs, 'query', api(async (q = {}) => {
    q = { ...q };
    if (q.windowId === -2) { delete q.windowId; q.currentWindow = true; } // WINDOW_ID_CURRENT
    // "The current window" (from a popup: the one it was opened from; in the background:
    // the last focused one) is Flint's active tab. Every window has just one tab, so
    // "active tabs" anywhere means that one too.
    const wantsCurrent = q.currentWindow === true || q.lastFocusedWindow === true
      || (q.windowId === undefined && (q.active === true || q.highlighted === true) && q.currentWindow !== false);
    delete q.windowType; // Window types mean nothing here.
    if (wantsCurrent && q.windowId === undefined) {
      delete q.currentWindow;
      delete q.lastFocusedWindow;
      const t = await target();
      if (t) q.windowId = t.windowId;
    }
    const [tabs, skip] = await Promise.all([call(orig.query, q), skipSet()]);
    return tabs.filter((t) => !skip.has(t.windowId));
  }));

  if (chrome.windows && orig.getWindow) {
    const normal = (w) => (w ? { ...w, type: 'normal' } : w);
    const targetWindow = async (info) => {
      const t = await target();
      return t ? normal(await call(orig.getWindow, t.windowId, info || {})) : undefined;
    };
    replace(chrome.windows, 'getLastFocused', api(targetWindow));
    replace(chrome.windows, 'getAll', api(async (info = {}) => {
      const rest = { ...info };
      delete rest.windowTypes;
      const [all, skip] = await Promise.all([call(orig.getAllWindows, rest), skipSet()]);
      return all.filter((w) => !skip.has(w.id)).map(normal);
    }));
    // A popup belongs to the browser window it was opened from.
    if (inPage) replace(chrome.windows, 'getCurrent', api(targetWindow));
  }
  // Popups aren't tabs.
  if (inPage) replace(chrome.tabs, 'getCurrent', api(async () => undefined));

  // No side panels in the engine: Flint shows the panel's page as a tall panel under the
  // extension's toolbar button. The background remembers which page to show.
  const panel = { paths: {}, behavior: false, opened: null };
  let manifest = {};
  try { manifest = chrome.runtime.getManifest(); } catch {}
  const panelPath = (tabId) => panel.paths[tabId] || panel.paths.all || (manifest.side_panel && manifest.side_panel.default_path) || null;
  // The engine may have the API without showing anything: take it over either way.
  if (!chrome.sidePanel) { try { chrome.sidePanel = {}; } catch {} }
  if (chrome.sidePanel) {
    const sp = chrome.sidePanel;
    replace(sp, 'setOptions', api(async (o = {}) => { if (o.path) panel.paths[o.tabId != null ? o.tabId : 'all'] = o.path; }));
    replace(sp, 'getOptions', api(async (o = {}) => ({ enabled: true, path: panelPath(o.tabId) || undefined })));
    replace(sp, 'setPanelBehavior', api(async (b = {}) => { panel.behavior = !!b.openPanelOnActionClick; }));
    replace(sp, 'getPanelBehavior', api(async () => ({ openPanelOnActionClick: panel.behavior })));
    replace(sp, 'open', api(async (o = {}) => { panel.opened = panelPath(o.tabId) || ''; }));
    replace(sp, 'close', api(async () => {}));
  }

  // Keyboard shortcuts: Flint catches the keys and asks the background to run them.
  const commandListeners = [];
  if (!chrome.commands) { try { chrome.commands = {}; } catch {} }
  const cmds = chrome.commands;
  // The engine has the event (and fires it through its dispatch), but never for keys. If
  // it has no event at all, this one stands in.
  if (cmds && !cmds.onCommand) {
    replace(cmds, 'onCommand', {
      addListener: (f) => { if (!commandListeners.includes(f)) commandListeners.push(f); },
      removeListener: (f) => { const i = commandListeners.indexOf(f); if (i >= 0) commandListeners.splice(i, 1); },
      hasListener: (f) => commandListeners.includes(f),
      hasListeners: () => commandListeners.length > 0,
    });
  }
  if (cmds && !cmds.getAll) {
    // What Flint listens for: the manifest's suggested keys (Windows' first).
    replace(cmds, 'getAll', api(async () => Object.entries(manifest.commands || {}).map(([name, c]) => {
      const k = (c && c.suggested_key) || {};
      return { name, description: (c && c.description) || '', shortcut: k.windows || k.default || '' };
    })));
  }

  if (!isBackground) return;

  // Toolbar button clicks for extensions without a popup: Flint opens a hidden page that
  // asks for one.
  const action = chrome.action || chrome.browserAction;
  const clicked = [];
  if (action && action.onClicked) {
    const add = action.onClicked.addListener.bind(action.onClicked);
    replace(action.onClicked, 'addListener', (f) => { clicked.push(f); try { add(f); } catch {} });
  }
  chrome.runtime.onMessage.addListener((m, sender, reply) => {
    if (!m || typeof m.__flint !== 'string') return;
    if (sender.tab && sender.tab.windowId != null) pageWindows.add(sender.tab.windowId);
    if (m.__flint === 'command') {
      (async () => {
        const t = await target();
        panel.opened = null;
        let settled = false;
        const ev = chrome.commands && chrome.commands.onCommand;
        if (ev && typeof ev.dispatch === 'function') {
          try { ev.dispatch(m.name, t); } catch (e) { console.error(e); }
          // Give its listeners a moment to ask for a side panel.
          setTimeout(() => { settled = true; }, 300);
        } else {
          Promise.allSettled(commandListeners.map((f) => { try { return f(m.name, t); } catch (e) { console.error(e); } }))
            .then(() => { settled = true; });
        }
        const start = Date.now();
        while (panel.opened === null && !settled && Date.now() - start < 2000) await new Promise((r) => setTimeout(r, 25));
        reply({ panel: panel.opened || null });
      })();
      return true;
    }
    if (m.__flint === 'action') {
      (async () => {
        const t = await target();
        // "Open the side panel when the button is clicked" skips the click event.
        if (panel.behavior && panelPath(t && t.id)) return reply({ panel: panelPath(t && t.id) });
        panel.opened = null;
        let settled = false;
        Promise.allSettled(clicked.map((f) => { try { return f(t); } catch (e) { console.error(e); } }))
          .then(() => { settled = true; });
        // Wait for the handler to ask for its panel (or finish without one).
        const start = Date.now();
        while (panel.opened === null && !settled && Date.now() - start < 2000) await new Promise((r) => setTimeout(r, 25));
        reply({ handled: clicked.length > 0, panel: panel.opened || null });
      })();
      return true;
    }
    reply(true);
  });
})();
