'use strict';

(() => {
  const vscode = acquireVsCodeApi();
  const root = document.getElementById('panes');
  const allPanes = [...root.querySelectorAll('.pane')];
  const allSplitters = [...root.querySelectorAll('.splitter')];
  let panes, splitters, sizes, sizeKey;
  const frames = Object.fromEntries([...root.querySelectorAll('iframe')].map(frame => [frame.dataset.surface, frame]));
  const surfaces = new Set(Object.keys(frames));

  function save(field, value) { vscode.setState({ ...(vscode.getState() || {}), [field]: value }); }
  const activity = window.GitpaneActivity(message => vscode.postMessage({ surface: 'activity', message }));
  function layout() {
    panes = allPanes.filter(pane => !pane.hidden);
    splitters = allSplitters.filter((splitter, index) => {
      splitter.hidden = allPanes[index + 1].hidden;
      return !splitter.hidden;
    });
    const key = panes.length === 3 ? 'paneSizes' : panes.map(pane => pane.id).join('.');
    if (sizeKey === key) return;
    sizeKey = key;
    const previous = vscode.getState()?.[key];
    const stored = vscode.getState()?.paneSizes;
    const original = Array.isArray(stored) && stored.length === 3 && stored.every(n => Number.isFinite(n) && n > 0)
      ? stored : [0.34, 0.33, 0.33];
    const weights = { 'repositories-pane': original[0], 'changes-pane': original[1],
      'activity-pane': 0.38, 'tasks-pane': 0.32, 'graph-pane': original[2] };
    const values = Array.isArray(previous) && previous.length === panes.length &&
      previous.every(n => Number.isFinite(n) && n > 0) ? previous : panes.map(pane => weights[pane.id]);
    const total = values.reduce((a,b) => a+b, 0);
    sizes = values.map(n => n / total);
    render();
  }
  window.GitpaneFrameApi = surface => {
    if (!surfaces.has(surface)) throw new Error('Unknown Gitpane view.');
    return {
      getState: () => (vscode.getState() || {}).views?.[surface],
      setState: value => { const state = vscode.getState() || {}; save('views', { ...(state.views || {}), [surface]: value }); },
      postMessage: message => vscode.postMessage({ surface, message })
    };
  };
  window.addEventListener('message', event => {
    const { surface, message } = event.data || {};
    if (surface === 'activity' && message && !Object.values(frames).some(frame => event.source === frame.contentWindow)) {
      activity(message);
      layout();
      return;
    }
    if (surfaces.has(surface) && message && !Object.values(frames).some(frame => event.source === frame.contentWindow)) {
      if (message.type === 'sectionTitle' && ['changes', 'graph'].includes(surface) && typeof message.title === 'string') {
        const heading = document.getElementById(`${surface}-title`);
        heading.textContent = message.title;
        heading.title = message.title;
        return;
      }
      if (surface === 'repositories' && message.type === 'snapshot') {
        if (Number.isInteger(message.fontSize) && message.fontSize >= 8 && message.fontSize <= 40)
          document.documentElement.style.setProperty('--gitpane-font-size', `${message.fontSize}px`);
        else document.documentElement.style.removeProperty('--gitpane-font-size');
      }
      frames[surface].contentWindow?.postMessage(message, '*');
    }
  });

  const frameCache = new WeakMap();
  function readHostTheme() {
    const styles = getComputedStyle(document.body);
    const vars = new Map();
    for (const key of styles) {
      if (key.startsWith('--vscode-')) vars.set(key, styles.getPropertyValue(key));
    }
    const fontSize = document.documentElement.style.getPropertyValue('--gitpane-font-size');
    const vscodeClasses = [...document.body.classList].filter(name => name.startsWith('vscode-'));
    return { vars, fontSize, vscodeClasses };
  }
  function syncTheme(frame, host = readHostTheme()) {
    const doc = frame.contentDocument;
    if (!doc?.body) return;
    let cache = frameCache.get(doc);
    if (!cache) {
      cache = { vars: new Map(), fontSize: undefined };
      frameCache.set(doc, cache);
    }
    const rootStyle = doc.documentElement.style;
    for (const [key, value] of host.vars) {
      if (cache.vars.get(key) !== value) {
        rootStyle.setProperty(key, value);
        cache.vars.set(key, value);
      }
    }
    for (const key of [...cache.vars.keys()]) {
      if (!host.vars.has(key)) {
        rootStyle.removeProperty(key);
        cache.vars.delete(key);
      }
    }
    if (cache.fontSize !== host.fontSize) {
      cache.fontSize = host.fontSize;
      if (host.fontSize) rootStyle.setProperty('--gitpane-font-size', host.fontSize);
      else rootStyle.removeProperty('--gitpane-font-size');
    }
    const keep = [...doc.body.classList].filter(name => !name.startsWith('vscode-'));
    const nextClass = [...keep, ...host.vscodeClasses].join(' ');
    if (doc.body.className !== nextClass) doc.body.className = nextClass;
  }
  let themeSyncQueued = false;
  function scheduleThemeSync() {
    if (themeSyncQueued) return;
    themeSyncQueued = true;
    queueMicrotask(() => {
      themeSyncQueued = false;
      const host = readHostTheme();
      for (const frame of Object.values(frames)) syncTheme(frame, host);
    });
  }
  for (const frame of Object.values(frames)) {
    frame.addEventListener('load', () => syncTheme(frame));
    frame.srcdoc = frame.dataset.document;
    delete frame.dataset.document;
  }
  const themeObserver = new MutationObserver(scheduleThemeSync);
  const themeAttributes = { attributes: true, attributeFilter: ['class', 'style', 'data-vscode-theme-id', 'data-vscode-theme-kind'] };
  themeObserver.observe(document.documentElement, themeAttributes);
  themeObserver.observe(document.body, themeAttributes);
  themeObserver.observe(document.head, { childList: true, characterData: true, subtree: true });

  function render() {
    panes.forEach((pane, index) => { pane.style.flex = `${sizes[index]} 1 0px`; });
    splitters.forEach((splitter, index) => {
      splitter.setAttribute('aria-controls', panes[index].id + ' ' + panes[index + 1].id);
      splitter.setAttribute('aria-valuemin', '0');
      splitter.setAttribute('aria-valuemax', '100');
      splitter.setAttribute('aria-valuenow', String(Math.round(sizes[index] * 100)));
    });
  }
  function resize(index, delta, persist = true) {
    if (index < 0) return;
    const height = panes.reduce((sum, pane) => sum + pane.getBoundingClientRect().height, 0);
    if (!height) return;
    const total = sizes[index] + sizes[index + 1];
    const minimum = Math.min(56 / height, total / 2);
    const next = Math.min(total - minimum, Math.max(minimum, sizes[index] + delta / height));
    sizes[index] = next;
    sizes[index + 1] = total - next;
    render();
    if (persist) save(sizeKey, sizes);
  }
  allSplitters.forEach(splitter => {
    splitter.addEventListener('pointerdown', event => {
      if (event.button !== 0) return;
      event.preventDefault();
      splitter.setPointerCapture(event.pointerId);
      let previous = event.clientY;
      let moved = false;
      const move = next => {
        if (next.clientY === previous) return;
        moved = true;
        resize(splitters.indexOf(splitter), next.clientY - previous, false);
        previous = next.clientY;
      };
      const stop = () => {
        splitter.removeEventListener('pointermove', move);
        splitter.removeEventListener('pointerup', stop);
        splitter.removeEventListener('pointercancel', stop);
        if (moved) save(sizeKey, sizes);
      };
      splitter.addEventListener('pointermove', move);
      splitter.addEventListener('pointerup', stop);
      splitter.addEventListener('pointercancel', stop);
    });
    splitter.addEventListener('keydown', event => {
      const delta = event.key === 'ArrowUp' ? -10 : event.key === 'ArrowDown' ? 10 : 0;
      if (!delta) return;
      event.preventDefault();
      resize(splitters.indexOf(splitter), delta);
    });
  });
  layout();
  vscode.postMessage({surface:'activity', message:{type:'activityReady'}});
})();
