'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const i18nClient = require('./i18n-client');
const { spawnSync } = require('node:child_process');
const { pathToFileURL } = require('node:url');

const extension = path.resolve(__dirname, '../..');
const browser = process.env.CHROME_EXECUTABLE || (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'google-chrome');
const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-theme-contrast-'));
const css = fs.readFileSync(path.join(extension, 'src/webview/styles.css'), 'utf8');
const theme = fs.readFileSync(path.join(extension, 'src/theme-webview.js'), 'utf8');
const view = fs.readFileSync(path.join(extension, 'src/webview/view.js'), 'utf8');
const fileMenu = fs.readFileSync(path.join(extension, 'src/webview/file-menu.js'), 'utf8');
const stashFiles = fs.readFileSync(path.join(extension, 'src/webview/stash-files.js'), 'utf8');
const repositoryLabel = fs.readFileSync(path.join(extension, 'src/webview/repository-label.js'), 'utf8');
const rowsClient = fs.readFileSync(path.join(extension, 'src/webview/rows.js'), 'utf8');
const columnResize = fs.readFileSync(path.join(extension, 'src/webview/column-resize.js'), 'utf8');
const graphCss = fs.readFileSync(path.join(extension, 'src/graph/styles.css'), 'utf8');
const graphComparison = fs.readFileSync(path.join(extension, 'src/graph/comparison.js'), 'utf8');
const graphView = fs.readFileSync(path.join(extension, 'src/graph/view.js'), 'utf8');
const scenario = String.raw`
(async () => {
  const checks = [];
  const check = (name, condition) => { if (!condition) throw new Error(name); checks.push(name); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 30));
  const luminance = color => color.match(/\d+/g).slice(0, 3).map(Number).map(value => {
    const c = value / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }).reduce((sum, value, index) => sum + value * [0.2126, 0.7152, 0.0722][index], 0);
  const contrast = (a, b) => {
    const x = luminance(a), y = luminance(b);
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  };
  try {
    const forced = matchMedia('(forced-colors: active)').matches;
    check('forced colors mode matches requested environment', forced === EXPECT_FORCED);
    window.postMessage({ type: 'snapshot', errors: [], expandWorktrees: true, repositories: [{
      id: 'repo', name: 'repo', branch: 'feature', dirty: true, stashCount: 1, worktreeCount: 1,
      stashes: [{ id: 'stash', index: 0, message: 'saved' }], groups: [],
      worktrees: [{ id: 'child', name: 'child', branch: 'topic', dirty: false, available: true, groups: [] }]
    }], theme: { name: 'custom', values: {
      'repo-list-stash': 'rgb(240, 40, 120)', 'repo-list-branch': 'rgb(20, 180, 210)',
      'repo-list-dirty-marker': 'rgb(220, 180, 0)', 'repo-list-repo-name': 'rgb(140, 80, 240)'
    }, lanes: ['rgb(20, 180, 210)'], authors: ['rgb(220, 100, 0)'] } }, '*');
    await tick();
    const treeitem = document.querySelector('[role="treeitem"]');
    treeitem.focus();
    await tick();
    const row = treeitem.querySelector('.repo-row');
    const background = getComputedStyle(row).backgroundColor;
    for (const selector of ['.name', '.branch', '.dirty', '.stash-action', '.worktree-action', '.graph-action']) {
      const node = row.querySelector(selector);
      check('selected ' + selector + ' is readable', !!node && contrast(getComputedStyle(node).color, background) >= 4.5);
    }
    check('selected stash button uses selection foreground', getComputedStyle(row.querySelector('.stash-action')).color === getComputedStyle(row).color);
    if (!forced) check('VS Code high contrast uses inherited semantic color with nonempty palettes',
      window.GitpaneTheme.lane(0) === 'currentColor' && window.GitpaneTheme.author('Andres') === 'currentColor');
    window.postMessage({ type: 'snapshot', errors: [], expandWorktrees: true, repositories: [{
      id: 'hierarchy', name: 'parent', branch: 'main', groups: [], submodules: [{
        id: 'module', name: 'module', branch: 'main', submodule: true, groups: [], worktrees: [], submodules: []
      }], worktrees: [{ id: 'linked', name: 'linked', branch: 'topic', available: true, groups: [], submodules: [{
        id: 'linked-module', name: 'linked-module', branch: 'main', submodule: true, groups: [], worktrees: [], submodules: []
      }] }]
    }] }, '*');
    await tick();
    const parent = document.querySelector('[data-key="repo:hierarchy"]');
    const child = document.querySelector('[data-key="repo:module"]');
    const linked = document.querySelector('[data-key="worktree:linked"]');
    const linkedChild = document.querySelector('[data-key="repo:linked-module"]');
    check('submodule is a labeled child of its repository', !!child && child.getAttribute('aria-label').includes('submodule') &&
      child.parentElement.getAttribute('role') === 'group' && child.parentElement.parentElement === parent);
    check('worktree submodule is a labeled child of its worktree', !!linkedChild && linkedChild.getAttribute('aria-label').includes('submodule') &&
      linkedChild.parentElement.getAttribute('role') === 'group' && linkedChild.parentElement.parentElement === linked);
    linked.focus();
    linked.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    check('keyboard navigation reaches a worktree submodule', linkedChild.getAttribute('aria-selected') === 'true');
    linkedChild.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    linked.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    let currentLinked = document.querySelector('[data-key="worktree:linked"]');
    check('left arrow collapses worktree submodules', currentLinked.getAttribute('aria-expanded') === 'false' &&
      !document.querySelector('[data-key="repo:linked-module"]'));
    currentLinked.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    currentLinked = document.querySelector('[data-key="worktree:linked"]');
    check('right arrow expands worktree submodules', currentLinked.getAttribute('aria-expanded') === 'true' &&
      !!document.querySelector('[data-key="repo:linked-module"]'));
    currentLinked.querySelector('.submodule-action').click();
    check('submodule control collapses children', !document.querySelector('[data-key="repo:linked-module"]'));
    const searchable = { type: 'snapshot', errors: [], repositories: [{ id: 'repo', name: 'repo', branch: 'feature', dirty: true,
      groups: [{ id: 'working', label: 'Unstaged', files: [
        { id: 'file', path: 'match.txt', status: 'M' },
        { id: 'sub-dirty', path: 'vendor/dirty', status: 'M', submodule: true, submoduleDetails: {
          state: 'dirty', head: { branch: 'topic' }, warn: { unpushed_commits: 2, pointer_unreachable: false, needs_merge_to_default: true } } },
        { id: 'sub-unreachable', path: 'vendor/unreachable', status: 'M', submodule: true, submoduleDetails: {
          state: 'modified', head: { detached: true }, warn: { unpushed_commits: 0, pointer_unreachable: true, needs_merge_to_default: false } } }
      ] }], changesPage: { state: 'ready', page: 0, previous: false, next: false }, worktrees: [] }],
      theme: { name: 'custom', values: { 'file-list-submodule-bracket': 'rgb(200, 30, 140)',
        'file-list-submodule-branch': 'rgb(20, 180, 210)', 'file-list-submodule-unpushed': 'rgb(0, 170, 70)',
        'file-list-submodule-unreachable': 'rgb(210, 40, 40)', 'file-list-submodule-needs-merge': 'rgb(210, 170, 0)' },
      lanes: [], authors: [] } };
    window.postMessage(searchable, '*');
    await tick();
    document.querySelector('[role="treeitem"] .repo-row').click();
    const badges = [
      ['vendor/dirty', '[sub: ~dirty @topic ↑2 ↛merge]', ['.submodule-bracket', '.submodule-branch', '.submodule-unpushed', '.submodule-needs-merge']],
      ['vendor/unreachable', '[sub: +commit @detached ⚠unreach]', ['.submodule-bracket', '.submodule-branch', '.submodule-unreachable']]
    ];
    for (const [path, text, selectors] of badges) {
      const item = [...document.querySelectorAll('[role="treeitem"]')].find(node => node.getAttribute('aria-label').includes(path));
      const badge = item?.querySelector('.submodule-tag');
      check('submodule badge shows representative state for ' + path, !!badge && badge.textContent === text);
      check('submodule badge initially unselected for ' + path, item.getAttribute('aria-selected') === 'false');
      const background = getComputedStyle(document.body).backgroundColor;
      for (const selector of selectors) {
        const node = badge.querySelector(selector);
        check('unselected ' + path + ' ' + selector + ' is readable', !!node && contrast(getComputedStyle(node).color, background) >= 4.5);
      }
      item.focus();
      check('submodule badge is selected for ' + path, item.getAttribute('aria-selected') === 'true');
      const selectedBackground = getComputedStyle(item.querySelector('.file-row')).backgroundColor;
      for (const selector of selectors) {
        const node = badge.querySelector(selector);
        check('selected ' + path + ' ' + selector + ' is readable', contrast(getComputedStyle(node).color, selectedBackground) >= 4.5);
      }
    }
    const expanded = document.querySelector('[role="treeitem"]');
    expanded.dispatchEvent(new KeyboardEvent('keydown', { key: '/', bubbles: true }));
    const input = document.getElementById('file-search');
    input.value = 'match';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    searchable.repositories[0].changesPage.search = { query: 'match', phase: 'ready', count: 1,
      position: 0, path: 'match.txt', group: 'working' };
    window.postMessage(searchable, '*');
    await tick();
    const file = document.querySelector('.file-row.search-match');
    check('search selects the matching file', !!file && file.parentElement.getAttribute('aria-selected') === 'true');
    check('selected search match is readable', contrast(getComputedStyle(file.querySelector('.file-path')).color,
      getComputedStyle(file).backgroundColor) >= 4.5);
    document.body.dataset.result = btoa(JSON.stringify({ ok: true, checks, forced }));
  } catch (error) {
    document.body.dataset.result = btoa(JSON.stringify({ ok: false, checks, error: error.stack || String(error) }));
  }
})();`;

const graphScenario = String.raw`
(async () => {
  const checks = [];
  const check = (name, condition) => { if (!condition) throw new Error(name); checks.push(name); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 30));
  const luminance = color => color.match(/\d+/g).slice(0, 3).map(Number).map(value => {
    const c = value / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }).reduce((sum, value, index) => sum + value * [0.2126, 0.7152, 0.0722][index], 0);
  const contrast = (a, b) => {
    const x = luminance(a), y = luminance(b);
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  };
  try {
    check('forced colors mode matches requested environment', matchMedia('(forced-colors: active)').matches === EXPECT_FORCED);
    window.postMessage({ type: 'theme', theme: { name: 'custom', values: {
      'graph-head-marker': 'rgb(230, 40, 120)', 'graph-commit-message': 'rgb(160, 80, 240)',
      'graph-commit-id': 'rgb(220, 180, 0)' }, lanes: ['rgb(20, 180, 210)'], authors: ['rgb(220, 100, 0)'] } }, '*');
    window.postMessage({ type: 'graph', loading: false, rows: [{ oid: 'abc', short_id: 'abc', message: 'commit',
      author: 'Andres', lanes: ['commit'], horizontal_spans: [], labels: [{ name: 'main', is_head: true }] }] }, '*');
    await tick();
    if (!EXPECT_FORCED) {
      const unselected = document.querySelector('.commit');
      const foreground = getComputedStyle(document.body).color;
      check('unselected graph lane uses high-contrast foreground', getComputedStyle(unselected.querySelector('.lane span')).color === foreground);
      check('unselected graph author uses high-contrast foreground', getComputedStyle(unselected.querySelector('.author')).color === foreground);
    }
    document.querySelector('.commit').click();
    const row = document.querySelector('.commit');
    const background = getComputedStyle(row).backgroundColor;
    for (const selector of ['.lane span', '.hash', '.head', '.summary', '.author']) {
      const node = row.querySelector(selector);
      check('selected graph ' + selector + ' is readable', !!node && contrast(getComputedStyle(node).color, background) >= 4.5);
    }
    document.body.dataset.result = btoa(JSON.stringify({ ok: true, checks }));
  } catch (error) {
    document.body.dataset.result = btoa(JSON.stringify({ ok: false, checks, error: error.stack || String(error) }));
  }
})();`;

function run(mode) {
  const forced = mode === 'forced';
  const light = mode === 'high-contrast-light';
  const bodyClass = forced ? 'vscode-dark' : `vscode-${mode}`;
  const bg = light ? '#fff' : '#000';
  const fg = light ? '#000' : '#fff';
  const colors = `--vscode-sideBar-background:${bg};--vscode-sideBar-foreground:${fg};` +
    '--vscode-list-activeSelectionBackground:#173a72;--vscode-list-activeSelectionForeground:#fff;' +
    '--vscode-list-inactiveSelectionBackground:#173a72;--vscode-list-inactiveSelectionForeground:#fff;--vscode-focusBorder:#fff;';
  const html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-test'; script-src 'nonce-test'">
<style nonce="test">:root {${colors}}\n${css}</style></head><body class="${bodyClass}">
<div id="messages" aria-live="polite"></div><div class="search-toolbar"><button id="start-search" type="button">⌕</button><div id="search-box" hidden><input id="file-search" type="search"><button id="search-prev" type="button" disabled>↑</button><button id="search-next" type="button" disabled>↓</button><div id="search-status" role="status"></div></div></div><div id="repositories" role="tree" aria-label="Gitpane repositories"></div>
<script nonce="test">window.acquireVsCodeApi=()=>({postMessage(){},getState(){return {}},setState(){}});</script>
${i18nClient('test')}<script nonce="test">${theme}</script><script nonce="test">${fileMenu}</script><script nonce="test">${stashFiles}</script><script nonce="test">${repositoryLabel}</script><script nonce="test">${rowsClient}</script><script nonce="test">${columnResize}</script><script nonce="test">${view}</script>
<script nonce="test">${scenario.replace('EXPECT_FORCED', String(forced))}</script></body></html>`;
  const fixture = path.join(temporary, `${mode}.html`);
  fs.writeFileSync(fixture, html);
  const args = ['--headless', '--disable-gpu', '--disable-background-networking', '--no-first-run', '--disable-extensions',
    `--user-data-dir=${path.join(temporary, `profile-${mode}`)}`, '--window-size=500,650', '--virtual-time-budget=4000',
    ...(forced ? ['--force-high-contrast'] : []), '--dump-dom', pathToFileURL(fixture).href];
  const result = spawnSync(browser, args, { encoding: 'utf8', timeout: 30000 });
  if (result.error || result.status !== 0) throw new Error(`Chrome ${mode} failed: ${result.error?.stack || result.stderr}`);
  const encoded = result.stdout.match(/data-result="([^"]+)"/)?.[1];
  if (!encoded) throw new Error(`Chrome ${mode} did not report results:\n${result.stdout}\n${result.stderr}`);
  const reported = JSON.parse(Buffer.from(encoded, 'base64').toString('utf8'));
  if (!reported.ok) throw new Error(`Chrome ${mode} contrast failed: ${reported.error}`);
  console.log(`${mode}: ${reported.checks.length} contrast checks passed`);
}

function runGraph(mode) {
  const forced = mode === 'forced';
  const light = mode === 'high-contrast-light';
  const bodyClass = forced ? 'vscode-dark' : `vscode-${mode}`;
  const colors = `--vscode-editor-background:${light ? '#fff' : '#000'};--vscode-editor-foreground:${light ? '#000' : '#fff'};` +
    '--vscode-list-inactiveSelectionBackground:#173a72;--vscode-list-inactiveSelectionForeground:#fff;--vscode-focusBorder:#fff;';
  const html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-test'; script-src 'nonce-test'">
<style nonce="test">:root {${colors}}\n${graphCss}</style></head><body class="${bodyClass}">
<input id="search"><span id="search-status"></span><button id="search-prev"></button><button id="search-next"></button>
<span id="graph-status"></span><div id="theme-status"></div><input id="first-parent" type="checkbox"><button id="filters"></button>
<button id="refresh"></button><button id="collapse"></button><button id="expand-all"></button><button id="commit-actions"></button>
<div id="graph" role="listbox" tabindex="0"></div>
<section class="details"><section id="commit-message" hidden><div id="commit-message-text"></div></section>
<h2 id="files-heading"></h2><div id="files-status"></div><ul id="files"></ul><input id="file-search"></section>
<script nonce="test">window.acquireVsCodeApi=()=>({postMessage(){},getState(){return {}},setState(){}});</script>
${i18nClient('test')}<script nonce="test">${theme}</script><script nonce="test">${fileMenu}</script><script nonce="test">${graphComparison}</script><script nonce="test">${graphView}</script>
<script nonce="test">${graphScenario.replaceAll('EXPECT_FORCED', String(forced))}</script></body></html>`;
  const fixture = path.join(temporary, `graph-${mode}.html`);
  fs.writeFileSync(fixture, html);
  const args = ['--headless', '--disable-gpu', '--disable-background-networking', '--no-first-run', '--disable-extensions',
    `--user-data-dir=${path.join(temporary, `graph-profile-${mode}`)}`, '--window-size=700,650', '--virtual-time-budget=4000',
    ...(forced ? ['--force-high-contrast'] : []), '--dump-dom', pathToFileURL(fixture).href];
  const result = spawnSync(browser, args, { encoding: 'utf8', timeout: 30000 });
  if (result.error || result.status !== 0) throw new Error(`Chrome graph ${mode} failed: ${result.error?.stack || result.stderr}`);
  const encoded = result.stdout.match(/data-result="([^"]+)"/)?.[1];
  if (!encoded) throw new Error(`Chrome graph ${mode} did not report results:\n${result.stdout}\n${result.stderr}`);
  const reported = JSON.parse(Buffer.from(encoded, 'base64').toString('utf8'));
  if (!reported.ok) throw new Error(`Chrome graph ${mode} contrast failed: ${reported.error}`);
  console.log(`graph ${mode}: ${reported.checks.length} contrast checks passed`);
}

try {
  for (const mode of ['high-contrast', 'high-contrast-light', 'forced']) { run(mode); runGraph(mode); }
} catch (error) {
  console.error(error.stack || String(error));
  process.exitCode = 1;
} finally {
  fs.rmSync(temporary, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
