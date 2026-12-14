'use strict';

(() => {
  let source;
  let signature;
  let lanes = [];
  let authors = [];
  const encoder = new TextEncoder();
  const allowed = value => typeof value === 'string' && (/^var\(--vscode-terminal-ansi(?:Bright)?(?:Black|Red|Green|Yellow|Blue|Magenta|Cyan|White)\)$/.test(value) ||
    (/^rgb\((?:\d{1,3}, ){2}\d{1,3}\)$/.test(value) && value.match(/\d+/g).every(channel => Number(channel) <= 255)) || value === 'currentColor');
  const rgb = value => {
    const match = /^rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(value);
    return match ? match.slice(1).map(Number) : undefined;
  };
  const luminance = values => values.map(value => {
    const c = value / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }).reduce((total, value, index) => total + value * [0.2126, 0.7152, 0.0722][index], 0);
  const contrast = (a, b) => {
    const x = luminance(a), y = luminance(b);
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  };
  const MUTED_SLOTS = new Set([
    'repo-list-branch-default', 'repo-list-worktree-subtree-icon',
    'graph-merge-message', 'graph-time', 'graph-dimmed'
  ]);
  function adjustTarget(target, fallback, background, foreground, minContrast = 4.5) {
    if (!target || !background || !foreground) return fallback;
    for (let amount = 0; amount <= 100; amount++) {
      const mixed = target.map((channel, index) => Math.round(channel + (foreground[index] - channel) * amount / 100));
      if (contrast(mixed, background) >= minContrast) return `rgb(${mixed.join(', ')})`;
    }
    return `rgb(${foreground.join(', ')})`;
  }
  function resolveProbeColors(values) {
    const resolved = new Map();
    const pending = [];
    for (const value of values) {
      if (resolved.has(value) || value === 'currentColor') continue;
      const direct = rgb(value);
      if (direct) resolved.set(value, direct);
      else pending.push(value);
    }
    if (!pending.length) return resolved;
    const container = document.createElement('span');
    container.style.display = 'none';
    const probes = pending.map(value => {
      const probe = document.createElement('span');
      probe.style.color = value;
      container.appendChild(probe);
      return [value, probe];
    });
    document.body.appendChild(container);
    for (const [value, probe] of probes) resolved.set(value, rgb(getComputedStyle(probe).color));
    container.remove();
    return resolved;
  }
  function readSelectionProbes() {
    const container = document.createElement('span');
    container.style.display = 'none';
    const subProbe = document.createElement('span');
    subProbe.style.color = 'var(--submodule)';
    const stateProbes = ['active', 'inactive'].map(state => {
      const probe = document.createElement('span');
      probe.style.color = `var(--vscode-list-${state}SelectionForeground, var(--text))`;
      probe.style.backgroundColor = `var(--vscode-list-${state}SelectionBackground)`;
      return [state, probe];
    });
    container.append(subProbe, ...stateProbes.map(([, probe]) => probe));
    document.body.appendChild(container);
    const body = getComputedStyle(document.body);
    const sidebar = rgb(body.backgroundColor);
    const bodyFg = rgb(body.color);
    const submodule = rgb(getComputedStyle(subProbe).color);
    const states = stateProbes.map(([state, probe]) => {
      const style = getComputedStyle(probe);
      return {
        state,
        foreground: rgb(style.color),
        background: rgb(style.backgroundColor),
        alpha: Number(style.backgroundColor.match(/^rgba\([^,]+,[^,]+,[^,]+,\s*([\d.]+)\)$/)?.[1] ?? 1)
      };
    });
    container.remove();
    return { sidebar, bodyFg, submodule, states };
  }
  function apply() {
    const highContrast = document.body.classList.contains('vscode-high-contrast') ||
      document.body.classList.contains('vscode-high-contrast-light');
    // Batch all style reads before mutating :root custom properties to avoid layout/style thrashing.
    const { sidebar, bodyFg, submodule, states } = readSelectionProbes();
    const resolvedTheme = source && !highContrast
      ? resolveProbeColors([...Object.values(source.values), ...source.lanes, ...source.authors])
      : undefined;
    const writes = [];
    for (const entry of states) {
      let { foreground } = entry;
      const { state, background, alpha } = entry;
      if (!sidebar || !submodule || !foreground || !background) continue;
      const effective = background.map((channel, index) => channel * alpha + sidebar[index] * (1 - alpha));
      if (contrast(foreground, effective) < 4.5) {
        const black = [0, 0, 0], white = [255, 255, 255];
        foreground = contrast(black, effective) > contrast(white, effective) ? black : white;
      }
      const softened = submodule.map((channel, index) => Math.round(channel * 0.6 + foreground[index] * 0.4));
      const value = adjustTarget(softened, `rgb(${softened.join(', ')})`, effective, foreground);
      writes.push([`--gitpane-submodule-${state}-selection`, value]);
    }
    if (source) {
      const convert = (value, minContrast = 4.5) => {
        if (highContrast || value === 'currentColor') return 'currentColor';
        return adjustTarget(resolvedTheme.get(value), value, sidebar, bodyFg, minContrast);
      };
      for (const [key, value] of Object.entries(source.values)) {
        writes.push([`--gitpane-${key}`, convert(value, MUTED_SLOTS.has(key) ? 3.0 : 4.5)]);
      }
      lanes = source.lanes.map(value => convert(value));
      authors = source.authors.map(value => convert(value));
    }
    const rootStyle = document.documentElement.style;
    for (const [prop, value] of writes) rootStyle.setProperty(prop, value);
    if (source) window.dispatchEvent(new Event('gitpane-theme'));
  }
  function set(value) {
    if (!value || !value.values || typeof value.values !== 'object' || Array.isArray(value.values) ||
        !Array.isArray(value.lanes) || !Array.isArray(value.authors) ||
        !Object.entries(value.values).every(([key, color]) => /^[a-z][a-z0-9-]*$/.test(key) && allowed(color)) ||
        !value.lanes.every(allowed) || !value.authors.every(allowed)) return false;
    const nextSignature = JSON.stringify(value);
    if (nextSignature === signature) return true;
    source = value;
    signature = nextSignature;
    apply();
    return true;
  }
  function clear() {
    if (source) for (const key of Object.keys(source.values)) document.documentElement.style.removeProperty(`--gitpane-${key}`);
    source = undefined;
    signature = undefined;
    lanes = [];
    authors = [];
    window.dispatchEvent(new Event('gitpane-theme'));
  }
  function author(name) {
    if (!authors.length) return 'currentColor';
    let hash = 2166136261;
    for (const byte of encoder.encode(name)) hash = Math.imul(hash ^ byte, 16777619) >>> 0;
    return authors[hash % authors.length];
  }
  window.GitpaneTheme = { set, clear, lane: index => lanes.length ? lanes[(index % 6) % lanes.length] : 'currentColor', author };
  new MutationObserver(apply).observe(document.body, {
    attributes: true, attributeFilter: ['class', 'data-vscode-theme-id', 'data-vscode-theme-kind']
  });
  apply();
})();
