function mountGitpaneGraph(document, window, vscode) {
'use strict';
const { t, tn, language } = window.GitpaneI18n;
// English keeps the host locale's date format.
const dateLocale = language === 'en' ? undefined : language;
const graph = document.getElementById('graph');
const search = document.getElementById('search');
const searchStatus = document.getElementById('search-status');
const searchPrev = document.getElementById('search-prev');
const searchNext = document.getElementById('search-next');
const graphStatus = document.getElementById('graph-status');
const firstParent = document.getElementById('first-parent');
const filters = document.getElementById('filters');
const refresh = document.getElementById('refresh');
const collapse = document.getElementById('collapse');
const expandAll = document.getElementById('expand-all');
const commitActions = document.getElementById('commit-actions');
const commitMessage = document.getElementById('commit-message');
const commitMessageText = document.getElementById('commit-message-text');
const filesHeading = document.getElementById('files-heading');
const filesStatus = document.getElementById('files-status');
const files = document.getElementById('files');
const fileSearch = document.getElementById('file-search');
const state = vscode.getState() || {};
let rows = [];
let active = 0;
let selected;
let detail;
let pendingSegment;
let pendingCommitAction;
let labelMaxLen = 24;
let graphInteractive = false;
let graphGeneration;
let menuEpoch = 0;
let activeIndex = -1;
let selectedIndex = -1;
let timeEntries = [];
let timeTimer;
let fileRenderLimit = 500;
const FILE_RENDER_BATCH = 500;
const TIME_UNITS = [
  [31536000, count => t('view.graph.age_years', { count })], [2592000, count => t('view.graph.age_months', { count })],
  [604800, count => t('view.graph.age_weeks', { count })], [86400, count => t('view.graph.age_days', { count })],
  [3600, count => t('view.graph.age_hours', { count })], [60, count => t('view.graph.age_minutes', { count })],
  [1, count => t('view.graph.age_seconds', { count })]];
const commitMenu = window.GitpaneFileMenu({ document, window, postMessage: message => vscode.postMessage(message),
  selection: () => JSON.stringify([selected, graphInteractive, menuEpoch]) });
const comparison = window.GitpaneComparisonView?.({ document, post: message => vscode.postMessage(message),
  renderGraph, updateComparison });

if (typeof state.search === 'string') search.value = state.search;

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = String(text);
  return node;
}

function add(parent, className, text) {
  const node = element('span', className, text);
  parent.appendChild(node);
  return node;
}

const glyphs = {
  empty: ' ', straight: '│', commit: '●', merge_left: '╯', merge_right: '╰',
  fork_left: '╮', fork_right: '╭', horizontal: '─', cross_horizontal: '┼',
  right_tee: '├', left_tee: '┤'
};
const horizontal = new Set(['horizontal', 'cross_horizontal', 'right_tee', 'left_tee']);

function spanAt(row, column, includeEnd) {
  return (row.horizontal_spans || []).find(span =>
    span[0] <= column && (includeEnd ? column <= span[1] : column < span[1]));
}

// The service supplies lane segments and horizontal spans from GraphBuilder.
// This only maps those segments to the glyphs and palette used by the TUI.
function addLanes(container, row) {
  const lanes = Array.isArray(row.lanes) ? row.lanes : [];
  const laneGroup = element('span', 'lanes');
  laneGroup.setAttribute('aria-hidden', 'true');
  for (let column = 0; column < lanes.length; column++) {
    const segment = lanes[column];
    const crossing = horizontal.has(segment) ? spanAt(row, column, true) : undefined;
    const color = crossing ? crossing[2] : column;
    const lane = element('span', 'lane');
    const glyph = add(lane, `lane-${color % 6}`, glyphs[segment] || ' ');
    if (window.GitpaneTheme) glyph.style.color = window.GitpaneTheme.lane(color);
    const continuation = spanAt(row, column, false);
    const connector = add(lane, continuation ? `lane-${continuation[2] % 6}` : '', continuation ? '─' : ' ');
    if (continuation && window.GitpaneTheme) connector.style.color = window.GitpaneTheme.lane(continuation[2]);
    laneGroup.appendChild(lane);
  }
  container.appendChild(laneGroup);
}

function addLabels(container, row) {
  if (!Array.isArray(row.labels) || !row.labels.length) return;
  const labels = element('span', 'labels');
  add(labels, 'parenthesis', '(');
  row.labels.forEach((label, index) => {
    if (index) add(labels, 'parenthesis', ', ');
    const kind = label.is_stash ? 'stash' : label.is_head ? 'head' : label.is_worktree ? 'worktree' :
      label.is_tag ? 'tag' : label.is_remote ? 'remote' : 'local';
    const prefix = label.is_stash ? '$ ' : label.is_head ? '* ' : label.is_worktree ? '⌂ ' : '';
    const name = Array.from(label.name);
    const displayed = name.length > labelMaxLen ? `${name.slice(0, labelMaxLen).join('')}…` : label.name;
    const node = add(labels, kind, `${prefix}${displayed}`);
    node.title = label.name;
    if (comparison?.enabled() && !label.is_stash) node.dataset.comparisonLabel = String(index);
  });
  add(labels, 'parenthesis', ')');
  container.appendChild(labels);
}

function matchRow(row, query) {
  if (!query) return true;
  if (row.collapsed) return false;
  const values = [row.short_id, row.oid, row.message, row.author,
    ...(Array.isArray(row.labels) ? row.labels.map(label => label.name) : [])];
  return values.some(value => String(value || '').toLocaleLowerCase().includes(query));
}

function accessibleRow(row) {
  if (row.collapsed) return t('view.graph.collapsed_row', { message: row.message, count: row.collapsed.count });
  const separator = t('view.list_separator');
  const labels = (row.labels || []).map(label => label.name).join(separator);
  return [row.short_id, row.is_merge ? t('view.graph.merge_commit') : t('view.graph.commit'), row.message,
    row.author, labels].filter(Boolean).join(separator);
}

function relativeTime(epochSecs, nowSecs) {
  const delta = Math.max(0, Math.floor(nowSecs - epochSecs));
  const [seconds, ago] = TIME_UNITS.find(([seconds]) => delta >= seconds) || TIME_UNITS[TIME_UNITS.length - 1];
  return ago(Math.floor(delta / seconds));
}

function syncAriaLabel(item) {
  const parts = [item.dataset.rowLabel];
  if (item.dataset.timeLabel) parts.push(item.dataset.timeLabel);
  if (item.dataset.comparisonLabelText) parts.push(item.dataset.comparisonLabelText);
  item.setAttribute('aria-label', parts.filter(Boolean).join(t('view.list_separator')));
}

function updateTimes() {
  if (document.hidden || !timeEntries.length) return;
  const now = Date.now() / 1000;
  for (const entry of timeEntries) {
    const age = relativeTime(entry.epoch, now);
    if (age === entry.age) continue;
    entry.age = age;
    entry.node.textContent = t('view.graph.time', { date: entry.dateText, age });
    entry.item.dataset.timeLabel = t('view.graph.time_label', { date: entry.dateText, age });
    syncAriaLabel(entry.item);
  }
}

function syncTimeTimer() {
  const shouldRun = !document.hidden && timeEntries.length > 0;
  if (shouldRun && !timeTimer) timeTimer = window.setInterval(updateTimes, 1000);
  else if (!shouldRun && timeTimer) {
    window.clearInterval(timeTimer);
    timeTimer = undefined;
  }
}

document.addEventListener('visibilitychange', () => {
  if (!document.hidden) updateTimes();
  syncTimeTimer();
});

function appendStats(item, value) {
  const stats = element('span', 'stats');
  add(stats, 'addition', `+${value.additions}`);
  stats.appendChild(document.createTextNode(' '));
  add(stats, 'deletion', `−${value.deletions}`);
  item.appendChild(stats);
}

function updateToolbar() {
  const selectedRow = selectedIndex >= 0 ? rows[selectedIndex] : rows.find(row => row.oid === selected);
  collapse.disabled = !graphInteractive || !selectedRow?.segment_id;
  commitActions.disabled = !graphInteractive || !selectedRow || !!selectedRow.collapsed || detail?.oid !== selected;
  collapse.textContent = selectedRow?.collapsed ? t('view.graph.expand_branch') : t('view.graph.collapse_branch');
}

function updateSearch() {
  const query = search.value.trim().toLocaleLowerCase();
  let matchCount = 0;
  const items = graph.children;
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index];
    const matched = matchRow(row, query);
    if (!row.collapsed && matched) matchCount++;
    items[index]?.classList.toggle('nonmatch', !matched);
  }
  searchPrev.disabled = searchNext.disabled = !graphInteractive || !query || !matchCount;
  searchStatus.textContent = query ? tn('view.graph.matches', matchCount) : '';
}

function updateComparison() {
  if (!comparison) return;
  const items = graph.children;
  for (let index = 0; index < rows.length; index++) {
    const item = items[index];
    if (!item) continue;
    item.querySelectorAll('.comparison-from, .comparison-to').forEach(node => node.remove());
    delete item.dataset.comparisonLabelText;
    comparison.decorate(item, rows[index]);
    syncAriaLabel(item);
  }
}

function renderGraph() {
  const query = search.value.trim().toLocaleLowerCase();
  let matchCount = 0;
  selectedIndex = rows.findIndex(row => row.oid === selected);
  activeIndex = rows.length ? active : -1;
  updateToolbar();
  graph.replaceChildren();
  timeEntries = [];
  const now = Date.now() / 1000;
  const fragment = document.createDocumentFragment();
  rows.forEach((row, index) => {
    const matched = matchRow(row, query);
    if (!row.collapsed && matched) matchCount++;
    const item = element('div', `commit${index === active ? ' active' : ''}${matched ? '' : ' nonmatch'}`);
    item.id = `commit-${index}`;
    item.dataset.index = String(index);
    item.setAttribute('role', 'option');
    item.dataset.rowLabel = accessibleRow(row);
    item.setAttribute('aria-selected', row.oid === selected ? 'true' : 'false');
    addLanes(item, row);
    if (row.segment_id) add(item, 'branch-toggle', row.collapsed ? '▸' : '▾');
    add(item, 'hash', row.short_id);
    addLabels(item, row);
    add(item, row.is_merge ? 'summary merge' : 'summary', row.message);
    if (row.author) {
      const author = add(item, 'author', `· ${row.author}`);
      if (window.GitpaneTheme) author.style.color = window.GitpaneTheme.author(row.author);
    }
    if (Number.isFinite(row.time)) {
      const time = new Date(row.time * 1000);
      if (!Number.isNaN(time.valueOf())) {
        const dateText = time.toLocaleDateString(dateLocale);
        const age = relativeTime(row.time, now);
        const timeNode = add(item, 'time', t('view.graph.time', { date: dateText, age }));
        timeNode.dataset.epoch = String(row.time);
        timeNode.title = time.toLocaleString(dateLocale);
        item.dataset.timeLabel = t('view.graph.time_label', { date: dateText, age });
        timeEntries.push({ node: timeNode, item, epoch: row.time, dateText, age });
      }
    }
    if (row.diff_stat) appendStats(item, row.diff_stat);
    comparison?.decorate(item, row);
    syncAriaLabel(item);
    fragment.appendChild(item);
  });
  graph.appendChild(fragment);
  searchPrev.disabled = searchNext.disabled = !graphInteractive || !query || !matchCount;
  searchStatus.textContent = query ? tn('view.graph.matches', matchCount) : '';
  if (rows.length) graph.setAttribute('aria-activedescendant', `commit-${active}`);
  else graph.removeAttribute('aria-activedescendant');
  syncTimeTimer();
}

function statusClass(status) {
  return ({ M: 'modified', A: 'added', D: 'deleted', R: 'renamed', '?': 'untracked', C: 'conflicted' })[status] || 'untracked';
}

function renderFiles() {
  document.body.classList.toggle('has-commit-detail', !!detail);
  const message = detail?.oid === selected && !detail?.loading && !detail?.error && typeof detail?.message === 'string'
    ? detail.message : '';
  commitMessage.hidden = !message;
  commitMessageText.textContent = message;
  files.replaceChildren();
  fileSearch.disabled = true;
  const selectedRow = rows.find(row => row.oid === selected);
  filesHeading.textContent = selectedRow ? t('view.graph.files_for', { id: selectedRow.short_id }) : t('view.graph.commit_files');
  filesStatus.className = 'message';
  if (selectedRow?.collapsed) {
    filesHeading.textContent = t('view.graph.commit_files');
    filesStatus.textContent = t('view.graph.expand_to_select');
    return;
  }
  if (!selectedRow) {
    filesStatus.textContent = t('view.graph.select_commit');
    return;
  }
  if (!detail || detail.oid !== selected || detail.loading) {
    filesStatus.textContent = t('view.graph.loading_files');
    return;
  }
  if (detail.error) {
    filesStatus.className = 'message error';
    filesStatus.textContent = detail.error;
    return;
  }
  const entries = Array.isArray(detail.files) ? detail.files : [];
  fileSearch.disabled = !entries.length;
  const query = fileSearch.value.trim().toLocaleLowerCase();
  const matches = entries.filter(entry => String(entry.path || '').toLocaleLowerCase().includes(query));
  filesStatus.textContent = !entries.length ? t('view.graph.no_files_changed') : !query ? '' :
    matches.length ? tn('view.graph.file_matches', matches.length) : t('view.graph.no_matching_files');
  const fragment = document.createDocumentFragment();
  const limit = Math.min(matches.length, fileRenderLimit);
  for (let index = 0; index < limit; index++) {
    const entry = matches[index];
    const listItem = element('li');
    const button = element('button', 'file');
    button.type = 'button';
    button.dataset.fileId = entry.id;
    button.setAttribute('aria-label', t('view.graph.file_label', { status: entry.status || t('view.graph.changed'), path: entry.path }));
    add(button, `file-status ${statusClass(entry.status)}`, entry.status || '?');
    const filePath = add(button, 'file-path', entry.path);
    filePath.title = entry.path;
    listItem.appendChild(button);
    fragment.appendChild(listItem);
  }
  if (matches.length > limit) {
    const moreItem = element('li');
    const moreButton = element('button', 'more-files', t('view.graph.more_files', { count: matches.length - limit }));
    moreButton.type = 'button';
    moreButton.addEventListener('click', () => { fileRenderLimit += FILE_RENDER_BATCH; renderFiles(); });
    moreItem.appendChild(moreButton);
    fragment.appendChild(moreItem);
  }
  files.appendChild(fragment);
}

function select(index, focus = true) {
  if (!graphInteractive || !rows[index]) return;
  commitMenu.close();
  if (selected !== rows[index].oid) {
    fileSearch.value = '';
    fileRenderLimit = FILE_RENDER_BATCH;
    commitMessage.closest('.details').scrollTop = 0;
  }
  pendingCommitAction = undefined;
  const previousActive = activeIndex >= 0 ? graph.children[activeIndex] : undefined;
  const previousSelected = selectedIndex >= 0 ? graph.children[selectedIndex] : undefined;
  active = index;
  activeIndex = index;
  selectedIndex = index;
  selected = rows[index].oid;
  detail = undefined;
  if (previousActive) previousActive.classList.remove('active');
  if (previousSelected) previousSelected.setAttribute('aria-selected', 'false');
  const nextItem = graph.children[index];
  if (nextItem) {
    nextItem.classList.add('active');
    nextItem.setAttribute('aria-selected', 'true');
  }
  graph.setAttribute('aria-activedescendant', `commit-${active}`);
  updateToolbar();
  renderFiles();
  if (focus) graph.focus();
  nextItem?.scrollIntoView({ block: 'nearest' });
  if (rows[index].collapsed) vscode.postMessage({ type: 'selectCollapsed', oid: selected });
  else vscode.postMessage({ type: 'selectCommit', oid: selected });
}

graph.addEventListener('click', event => {
  const item = event.target.closest('.commit');
  if (!item || !graph.contains(item)) return;
  const index = Number(item.dataset.index);
  const row = rows[index];
  if (!row) return;
  if (comparison?.enabled() && (event.ctrlKey || event.metaKey) && !row.collapsed) {
    event.preventDefault();
    vscode.postMessage({ type: 'comparisonSelect', oid: row.oid, anchor: selected });
  } else select(index);
});

graph.addEventListener('contextmenu', event => {
  const item = event.target.closest('.commit');
  if (!item || !graph.contains(item)) return;
  event.preventDefault();
  const index = Number(item.dataset.index);
  const row = rows[index];
  if (!graphInteractive || !row || row.collapsed) return;
  const label = event.target.closest('[data-comparison-label]');
  const labelIndex = label ? Number(label.dataset.comparisonLabel) : undefined;
  if (selected !== row.oid) select(index);
  requestCommitAction('commitActions', { x: event.clientX, y: event.clientY }, labelIndex);
});

files.addEventListener('click', event => {
  const button = event.target.closest('.file');
  if (!button || !files.contains(button) || !button.dataset.fileId) return;
  vscode.postMessage({ type: 'openCommitFile', id: button.dataset.fileId });
});

files.addEventListener('keydown', event => {
  if (event.ctrlKey || event.altKey || event.metaKey) return;
  if (event.key === 'ArrowRight' || event.key === 'l') {
    if (files.scrollWidth > files.clientWidth) {
      files.scrollLeft += 48;
      event.preventDefault();
    }
    return;
  }
  if (event.key === 'ArrowLeft' || event.key === 'h') {
    if (files.scrollLeft > 0) {
      files.scrollLeft = Math.max(0, files.scrollLeft - 48);
      event.preventDefault();
    }
    return;
  }
  if (event.key !== 'y') return;
  const button = event.target.closest('.file');
  if (!button || !files.contains(button) || !button.dataset.fileId) return;
  event.preventDefault();
  vscode.postMessage({ type: 'copyCommitFile', id: button.dataset.fileId });
});

function requestCommitAction(type, position, labelIndex) {
  const row = rows.find(item => item.oid === selected);
  if (!graphInteractive || !row || row.collapsed) return;
  const rect = (position ? undefined : document.getElementById(`commit-${active}`)?.getBoundingClientRect()) || graph.getBoundingClientRect();
  const point = position || { x: rect.left, y: rect.bottom };
  if (detail?.oid === selected) {
    if (type === 'commitActions') commitMenu.open(selected, point.x, point.y, 'commit', undefined, { labelIndex });
    else vscode.postMessage({ type, oid: selected });
  } else pendingCommitAction = { type, oid: selected, point, labelIndex };
}

document.addEventListener('pointerdown', () => { pendingCommitAction = undefined; });
document.addEventListener('keydown', event => { if (event.key === 'Escape') pendingCommitAction = undefined; });

function navigateMatches(direction) {
  const query = search.value.trim().toLocaleLowerCase();
  if (!query) return;
  const matches = rows.map((row, index) => !row.collapsed && matchRow(row, query) ? index : -1).filter(index => index >= 0);
  if (!matches.length) return;
  const current = matches.findIndex(index => rows[index].oid === selected);
  const position = current < 0 ? (direction > 0 ? 0 : matches.length - 1) :
    (current + direction + matches.length) % matches.length;
  select(matches[position], false);
}

graph.addEventListener('keydown', event => {
  if (!graphInteractive || !rows.length) return;
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    event.preventDefault();
    requestCommitAction('commitActions');
    return;
  }
  if (event.key === 'y' && !event.ctrlKey && !event.altKey && !event.metaKey) {
    event.preventDefault();
    requestCommitAction('copyCommitSummary');
    return;
  }
  if (!event.ctrlKey && !event.altKey && !event.metaKey) {
    if (event.key === 'ArrowRight' || event.key === 'l') {
      graph.scrollLeft += 48;
      event.preventDefault();
      return;
    }
    if (event.key === 'ArrowLeft' || event.key === 'h') {
      graph.scrollLeft = Math.max(0, graph.scrollLeft - 48);
      event.preventDefault();
      return;
    }
  }
  let index;
  if (event.key === 'ArrowDown' || event.key === 'j') index = Math.min(active + 1, rows.length - 1);
  else if (event.key === 'ArrowUp' || event.key === 'k') index = Math.max(active - 1, 0);
  else if (event.key === 'Home') index = 0;
  else if (event.key === 'End') index = rows.length - 1;
  else if (event.key === 'Enter' || event.key === ' ') index = active;
  else return;
  event.preventDefault();
  select(index);
});

search.addEventListener('input', () => {
  vscode.setState({ ...vscode.getState(), search: search.value });
  updateSearch();
});
search.addEventListener('keydown', event => {
  if (event.key !== 'Enter') return;
  event.preventDefault();
  navigateMatches(event.shiftKey ? -1 : 1);
});
searchPrev.addEventListener('click', () => navigateMatches(-1));
searchNext.addEventListener('click', () => navigateMatches(1));
fileSearch.addEventListener('input', () => { fileRenderLimit = FILE_RENDER_BATCH; renderFiles(); });
fileSearch.addEventListener('keydown', event => {
  if (event.key !== 'Enter' && event.key !== 'ArrowDown') return;
  const first = files.querySelector('.file');
  if (!first) return;
  event.preventDefault();
  first.focus();
});

firstParent.addEventListener('change', () => {
  vscode.postMessage({ type: 'firstParent', value: firstParent.checked });
});

refresh.addEventListener('click', () => vscode.postMessage({ type: 'refresh' }));
filters.addEventListener('click', () => vscode.postMessage({ type: 'openFilters' }));
commitActions.addEventListener('click', () => { const rect = commitActions.getBoundingClientRect(); requestCommitAction('commitActions', { x: rect.left, y: rect.bottom }); });
collapse.addEventListener('click', () => {
  if (!graphInteractive) return;
  const row = rows.find(item => item.oid === selected);
  if (!row?.segment_id) return;
  pendingSegment = { id: row.segment_id, expand: Boolean(row.collapsed) };
  vscode.postMessage({ type: 'toggleCollapse', id: row.segment_id });
});
expandAll.addEventListener('click', () => {
  if (!graphInteractive) return;
  const row = rows.find(item => item.oid === selected);
  pendingSegment = row?.segment_id ? { id: row.segment_id, expand: Boolean(row.collapsed) } : undefined;
  vscode.postMessage({ type: 'expandAll' });
});

window.addEventListener('message', event => {
  const message = event.data;
  if (comparison?.receive(message)) return;
  if (message?.type === 'theme') {
    const error = document.getElementById('theme-status');
    if (error) error.textContent = window.GitpaneTheme?.set(message.theme) ? '' : 'Gitpane returned an invalid theme.';
    return;
  }
  if (message?.type === 'themeError' || message?.type === 'themeReset') {
    window.GitpaneTheme?.clear();
    const error = document.getElementById('theme-status');
    if (error) error.textContent = message.error || '';
    return;
  }
  if (message?.type === 'graph') {
    graphGeneration = message.generation;
    menuEpoch++; commitMenu.close();
    graphInteractive = !message.loading && !message.error && !message.emptyMessage;
    if (message.loading || message.error) { detail = undefined; pendingCommitAction = undefined; }
    rows = Array.isArray(message.rows) ? message.rows : [];
    labelMaxLen = Number.isSafeInteger(message.labelMaxLen) && message.labelMaxLen >= 0 ? message.labelMaxLen : 24;
    expandAll.disabled = !message.collapsedCount || !graphInteractive;
    firstParent.checked = Boolean(message.firstParent);
    const activeFilters = (Array.isArray(message.filters?.branches) ? 1 : 0) +
      (Array.isArray(message.filters?.authors) ? 1 : 0) +
      Object.values(message.filters?.refs || {}).filter(value => value === false).length;
    filters.textContent = activeFilters ? t('view.graph.filters_active', { count: activeFilters }) : t('view.graph.filters');
    filters.setAttribute('aria-label', activeFilters ? t('view.graph.filter_label_active', { count: activeFilters }) : t('view.graph.filter_label'));
    let openExpandedCommit = false;
    if (!message.loading && pendingSegment) {
      const replacement = rows.find(row => row.segment_id === pendingSegment.id);
      if (replacement) selected = replacement.oid;
      openExpandedCommit = Boolean(replacement && !replacement.collapsed && pendingSegment.expand);
      pendingSegment = undefined;
    }
    if (!rows.some(row => row.oid === selected)) {
      selected = undefined;
      detail = undefined;
    }
    active = Math.max(0, rows.findIndex(row => row.oid === selected));
    graphStatus.className = message.error ? 'message error' : 'message';
    const limitReached = Number.isSafeInteger(message.limit) && message.limit > 0 && rows.length >= message.limit;
    graphStatus.textContent = message.error || message.emptyMessage || (message.loading ? t('view.graph.loading') : !rows.length ? t('view.graph.no_commits') :
      limitReached ? t('view.graph.limit', { limit: message.limit }) : '');
    graph.setAttribute('aria-busy', message.loading ? 'true' : 'false');
    graph.setAttribute('aria-disabled', graphInteractive ? 'false' : 'true');
    renderGraph();
    renderFiles();
    if (openExpandedCommit) {
      detail = undefined;
      renderFiles();
      vscode.postMessage({ type: 'selectCommit', oid: selected });
    }
  } else if (message?.type === 'graphStats' && graphInteractive && graphGeneration === message.generation) {
    if (message.error) {
      graphStatus.className = 'message error';
      graphStatus.textContent = t('view.graph.stats_error', { error: message.error });
      return;
    }
    rows.forEach((row, index) => {
      const stats = message.stats[row.oid];
      if (!stats) return;
      row.diff_stat = stats;
      const item = graph.children[index];
      item.querySelector('.stats')?.remove();
      appendStats(item, stats);
    });
  } else if (message?.type === 'commitFiles' && message.oid === selected) {
    detail = message;
    fileRenderLimit = FILE_RENDER_BATCH;
    updateToolbar();
    renderFiles();
    if (!message.loading && pendingCommitAction?.oid === selected && graphInteractive) {
      if (pendingCommitAction.type === 'commitActions') commitMenu.open(selected, pendingCommitAction.point.x, pendingCommitAction.point.y, 'commit', undefined,
        { labelIndex: pendingCommitAction.labelIndex });
      else vscode.postMessage({ type: pendingCommitAction.type, oid: selected });
      pendingCommitAction = undefined;
    }
  }
});

window.addEventListener('gitpane-theme', renderGraph);

renderGraph();
renderFiles();
vscode.postMessage({ type: 'ready' });
}

if (window.GitpaneUnified) window.GitpaneMountGraph = mountGitpaneGraph;
else mountGitpaneGraph(document, window, acquireVsCodeApi());
