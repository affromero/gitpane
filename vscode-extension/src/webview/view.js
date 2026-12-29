function mountGitpaneView(document, window, api) {
'use strict';
const { t, tn } = window.GitpaneI18n;
const { GitpaneStatusClass: statusClass, GitpaneSubmoduleParts: submoduleParts,
  GitpaneStatusHelp: statusHelp, GitpaneGroupHelp: groupHelp,
  GitpaneAddGitStatus: addGitStatus, GitpaneAttentionHelp: attentionHelp,
  GitpaneRows: rows } = window;
const { summaryCountInfo, countInfo, countText } = rows;
const changesMode = document.body.dataset.view === 'changes';
const vscode = { getState: () => api.getState(), setState: state => api.setState(state),
  postMessage: message => api.postMessage(changesMode ?
    { ...message, ownerId: snapshot.selectedOwnerId, selectionEpoch: snapshot.selectionEpoch } : message) };
const tree = document.getElementById('repositories');
const messages = document.getElementById('messages');
const startSearchButton = document.getElementById('start-search');
const searchBox = document.getElementById('search-box');
const searchInput = document.getElementById('file-search');
const searchStatus = document.getElementById('search-status');
const searchPrev = document.getElementById('search-prev');
const searchNext = document.getElementById('search-next');
const saved = vscode.getState() || {};
const columns = changesMode ? undefined : window.GitpaneColumns(document, window, tree, saved.columnWidths, () => save());
const expanded = new Set((Array.isArray(saved.expanded) ? saved.expanded : []).slice(-1024));
const collapsedSubmodules = new Set((Array.isArray(saved.collapsedSubmodules) ? saved.collapsedSubmodules : []).slice(-1024));
const collapsedGroups = new Set((Array.isArray(saved.collapsedGroups) ? saved.collapsedGroups : []).slice(-1024));
const expandedStashes = new Set((Array.isArray(saved.expandedStashes) ? saved.expandedStashes : []).slice(-1024));
const expandedStashFiles = new Set((Array.isArray(saved.expandedStashFiles) ? saved.expandedStashFiles : []).slice(-1024));
const worktreeVisibility = new Map((Array.isArray(saved.worktreeVisibility) ? saved.worktreeVisibility : [])
  .filter(item => Array.isArray(item) && typeof item[0] === 'string' && /^[a-f0-9]{64}$/.test(item[0]) && typeof item[1] === 'boolean').slice(-1024));
const transientWorktreeVisibility = new Map();
const appliedWorktreeReveals = new Set((Array.isArray(saved.appliedWorktreeReveals) ? saved.appliedWorktreeReveals : [])
  .filter(id => typeof id === 'string' && id.length > 0 && id.length <= 128).slice(-128));
const encoder = new TextEncoder();
let selected = typeof saved.selected === 'string' ? saved.selected : undefined;
let snapshot = { repositories: [], errors: [], loading: true };
let lastSnapshotRender;
let lastSavedState;
let reportedWorktrees;
let changesOwner;
let hostSelectedOwner;
let visible = [];
let visibleByKey = new Map();
let ownerById = new Map();
const pendingLoads = new Map();
const pendingPages = new Map();
const pendingStashFiles = new Map();
function allRepositories(repos) { return repos.flatMap(repo => [repo, ...allRepositories(repo.submodules || []),
  ...(repo.worktrees || []).flatMap(worktree => allRepositories(worktree.submodules || []))]); }
let searchOwner;
let searchTimer;
const fileMenu = window.GitpaneFileMenu({ document, window, postMessage: message => vscode.postMessage(message),
  selection: () => JSON.stringify(changesMode ? [snapshot.selectedOwnerId, snapshot.selectionEpoch, selected] : [selected]) });

function save() {
  const next = {
    expanded: [...expanded].slice(-1024),
    collapsedSubmodules: [...collapsedSubmodules].slice(-1024),
    collapsedGroups: [...collapsedGroups].slice(-1024),
    expandedStashes: [...expandedStashes].slice(-1024),
    expandedStashFiles: [...expandedStashFiles].slice(-1024),
    worktreeVisibility: [...worktreeVisibility].slice(-1024),
    appliedWorktreeReveals: [...appliedWorktreeReveals].slice(-128),
    selected,
    columnWidths: columns?.widths()
  };
  const serialized = JSON.stringify(next);
  if (serialized === lastSavedState) return;
  lastSavedState = serialized;
  vscode.setState(next);
}

function worktreesVisible(repo) {
  const key = repo.worktreeStateKey;
  if (key && transientWorktreeVisibility.has(repo.id)) {
    setWorktreesVisible(repo, transientWorktreeVisibility.get(repo.id));
    transientWorktreeVisibility.delete(repo.id);
  }
  return (key && worktreeVisibility.has(key) ? worktreeVisibility.get(key) : transientWorktreeVisibility.get(repo.id))
    ?? snapshot.expandWorktrees === true;
}

function setWorktreesVisible(repo, show) {
  if (repo.worktreeStateKey) {
    worktreeVisibility.delete(repo.worktreeStateKey);
    worktreeVisibility.set(repo.worktreeStateKey, show);
    if (worktreeVisibility.size > 1024) worktreeVisibility.delete(worktreeVisibility.keys().next().value);
  } else transientWorktreeVisibility.set(repo.id, show);
}

function toggleWorktrees(repo) {
  if (!repo?.worktrees?.length) return;
  const show = !worktreesVisible(repo);
  const children = visible.filter(item => item.parent === `repo:${repo.id}` && item.worktreeId && item.isExpanded);
  setWorktreesVisible(repo, show);
  if (!show) {
    for (const item of children) releaseDescendants(item);
  }
  render();
}

function submodulesExpanded(owner) {
  return !collapsedSubmodules.has(owner.submoduleStateKey || owner.id);
}

function toggleSubmodules(key, owner) {
  const stateKey = owner.submoduleStateKey || owner.id;
  if (collapsedSubmodules.has(stateKey)) collapsedSubmodules.delete(stateKey);
  else {
    for (const child of visible.filter(item => item.parent === key && item.owner?.submodule)) releaseDescendants(child);
    collapsedSubmodules.add(stateKey);
  }
  save();
  render();
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = String(text);
  return node;
}

function add(parent, className, text, title) {
  const node = element('span', className, text);
  if (title) node.title = title;
  parent.appendChild(node);
  return node;
}

function menuButton(label, kind, id) {
  return window.GitpaneMenuButton(document, label, button => {
    const rect = button.getBoundingClientRect();
    const item = visibleByKey.get(button.closest('.treeitem')?.dataset.key);
    if (item) select(item);
    if (kind !== 'file') vscode.postMessage({ type: 'selectOwner', id });
    fileMenu.open(id, rect.right, rect.bottom, kind, button);
  });
}

const rowContext = {
  document, window, element, add, addGitStatus, submoduleParts, statusHelp, attentionHelp, statusClass, menuButton,
  snapshot: () => snapshot, expanded, expandedStashes, submodulesExpanded, toggleSubmodules, toggleWorktrees,
  requestChanges, render, postMessage: message => vscode.postMessage(message)
};
const repoRow = (repo, info, isExpanded, hasWorktrees, hasStashes, showWorktrees) =>
  rows.repoRow(rowContext, repo, info, isExpanded, hasWorktrees, hasStashes, showWorktrees);
const fileRow = file => rows.fileRow(rowContext, file);
const worktreeRow = (worktree, info) => rows.worktreeRow(rowContext, worktree, info);

function requestChanges(owner, force = false) {
  if (!owner?.changesPage || owner.changesPage.state === 'loading' || pendingLoads.has(owner.id)) return;
  if (!force && owner.changesPage.state !== 'idle') return;
  pendingLoads.set(owner.id, { state: owner.changesPage.state, acknowledged: false });
  vscode.postMessage({ type: 'loadChanges', id: owner.id });
}

function requestPage(ownerId, direction, page) {
  if (pendingPages.has(ownerId)) return;
  pendingPages.set(ownerId, { page, acknowledged: false });
  vscode.postMessage({ type: 'changesPage', id: ownerId, direction });
}

function reconcilePending(owner) {
  const page = owner.changesPage;
  if (!page) return;
  const load = pendingLoads.get(owner.id);
  if (load) {
    if (page.state === 'loading') load.acknowledged = true;
    else if ((page.state === 'ready' || page.state === 'error') &&
      (load.acknowledged || page.state !== load.state)) pendingLoads.delete(owner.id);
  }
  const pending = pendingPages.get(owner.id);
  if (!pending) return;
  if (page.state === 'loading') pending.acknowledged = true;
  else if (page.state === 'error' || (page.state === 'ready' &&
    (pending.acknowledged || page.page !== pending.page))) pendingPages.delete(owner.id);
}

function createItem(key, label, row, expandable, isExpanded, parent) {
  const item = element('div', 'treeitem');
  item.setAttribute('role', 'treeitem');
  item.setAttribute('aria-label', label);
  item.setAttribute('aria-selected', key === selected ? 'true' : 'false');
  item.setAttribute('tabindex', key === selected ? '0' : '-1');
  if (expandable) item.setAttribute('aria-expanded', isExpanded ? 'true' : 'false');
  item.dataset.key = key;
  item.appendChild(row);
  const data = { key, item, expandable, isExpanded, parent };
  visible.push(data);
  visibleByKey.set(key, data);
  return data;
}

function renderGroups(parentElement, groups, parentKey, ownerId, partial = false) {
  for (const group of groups) {
    const groupKey = `group:${JSON.stringify([ownerId, group.id])}`;
    const files = Array.isArray(group.files) ? group.files : [];
    const owner = changesMode ? changesOwner?.owner : ownerById.get(ownerId)?.owner;
    const match = owner?.changesPage?.search;
    if (searchOwner === ownerId && match?.phase === 'ready' && match.query === searchInput.value && match.group === group.id) {
      collapsedGroups.delete(groupKey);
    }
    const groupExpanded = !collapsedGroups.has(groupKey);
    const row = element('div', 'row group-row');
    add(row, 'subtree', groupExpanded ? '▾' : '▸', groupExpanded ? t('view.group.collapse', { label: group.label.toLowerCase() }) :
      t('view.group.expand', { label: group.label.toLowerCase() }));
    add(row, '', `${group.label} [${files.length}]`, groupHelp(group.id));
    const groupItem = createItem(groupKey, partial ? tn('view.group.summary_page', files.length, { label: group.label }) :
      tn('view.group.summary', files.length, { label: group.label }),
      row, files.length > 0, groupExpanded, parentKey);
    parentElement.appendChild(groupItem.item);
    if (!groupExpanded || !files.length) continue;
    const filesGroup = element('div', 'children');
    filesGroup.setAttribute('role', 'group');
    groupItem.item.appendChild(filesGroup);
    for (const file of files) {
      const fileKey = `file:${file.id}`;
      const row = fileRow(file);
      if (searchOwner === ownerId && searchInput.value && (file.path || '').toLowerCase().includes(searchInput.value.toLowerCase())) {
        row.classList.add('search-match');
      }
      const path = file.path || file.name;
      const name = group.id === 'attention' ? t('view.file.row_attention', { path }) :
        t('view.file.row', { status: file.status || t('view.file.changed'), path });
      const description = [name, ...(file.directory ? [t('view.file.untracked_directory')] : []),
        ...(file.submodule ? [t('view.state.submodule'), ...submoduleParts(file).map(part => part[2])] : [])];
      const fileItem = createItem(fileKey, description.join(t('view.list_separator')),
        row, false, false, groupKey);
      fileItem.searchOwner = ownerId;
      fileItem.searchPath = file.directory ? file.path.slice(0, -1) : file.path;
      fileItem.searchGroup = group.id;
      if (!file.directory) fileItem.fileId = file.id;
      filesGroup.appendChild(fileItem.item);
    }
  }
}

function renderPage(parentElement, owner, parentKey) {
  const page = owner.changesPage;
  if (!page) return;
  if (page.state === 'loading') {
    const status = element('div', 'page-status', t('view.page.loading'));
    status.setAttribute('role', 'status');
    parentElement.appendChild(status);
  } else if (page.state === 'error') {
    const error = element('div', 'page-status error', page.error || t('view.page.load_error'));
    error.setAttribute('role', 'alert');
    parentElement.appendChild(error);
  } else if (page.state === 'ready' && (page.previous || page.next)) {
    const count = (owner.groups || []).reduce((total, group) => total + (group.files?.length || 0), 0);
    const status = element('div', 'page-status', tn('view.page.status', count, { page: page.page + 1 }));
    status.setAttribute('role', 'status');
    parentElement.appendChild(status);
  } else if (page.state === 'ready' && !(owner.groups || []).some(group => group.files?.length)) {
    const status = element('div', 'page-status', t('view.page.empty'));
    status.setAttribute('role', 'status');
    parentElement.appendChild(status);
  }
  const directions = page.state === 'error' ? ['retry'] : [
    ...(page.previous ? ['previous'] : []), ...(page.next ? ['next'] : [])
  ];
  for (const direction of directions) {
    const label = direction === 'retry' ? t('view.page.retry') :
      direction === 'previous' ? t('view.page.previous') : t('view.page.next');
    const name = { name: owner.name || owner.branch };
    const description = direction === 'retry' ? t('view.page.retry_for', name) :
      direction === 'previous' ? t('view.page.previous_for', name) : t('view.page.next_for', name);
    const row = element('div', 'row page-row');
    add(row, '', label);
    const item = createItem(`page:${direction}:${owner.id}`, description,
      row, false, false, parentKey);
    item.pageOwner = owner.id;
    item.pageNumber = page.page;
    item.pageDirection = direction;
    if (page.state === 'loading' || pendingPages.has(owner.id) || pendingLoads.has(owner.id)) {
      item.item.setAttribute('aria-disabled', 'true');
      item.pageDisabled = true;
    }
    parentElement.appendChild(item.item);
  }
}

function renderMessages() {
  messages.replaceChildren();
  const errors = Array.isArray(snapshot.errors) ? snapshot.errors : [];
  for (const error of errors) {
    const message = element('div', 'message error', error);
    message.setAttribute('role', 'alert');
    messages.appendChild(message);
  }
  if (!changesMode) for (const repo of allRepositories(snapshot.repositories || [])) for (const owner of [repo, ...(repo.worktrees || [])]) {
    for (const relative of owner.incompleteSubmodules || []) messages.appendChild(element('div', 'message', t('view.tree.incomplete_submodule', { name: owner.name, path: relative })));
    if (owner.incompleteSubmodulesOmitted) messages.appendChild(element('div', 'message', t('view.tree.incomplete_submodules_omitted', { name: owner.name, count: owner.incompleteSubmodulesOmitted })));
  }
  if (errors.length) {
    const button = element('button', 'retry', t('view.tree.retry'));
    button.type = 'button';
    button.addEventListener('click', () => vscode.postMessage({ type: 'refresh' }));
    messages.appendChild(button);
  }
  if (!changesMode && !snapshot.repositories.length && !errors.length) {
    messages.appendChild(element('div', 'message', snapshot.loading ? t('view.tree.loading_repositories') :
      snapshot.emptyMessage || t('view.tree.no_repositories')));
  }
}

function renderSelectedChanges(owners) {
  const owner = snapshot.selectedOwner;
  changesOwner = undefined;
  startSearchButton.disabled = !owner || owner.available === false || owner.statusUnavailable;
  if (!owner) {
    messages.appendChild(element('div', 'message', t('view.tree.select_repository')));
    return;
  }
  owners.add(owner.id);
  if (owner.external && !owner.available) {
    if (owner.inspectable === false) {
      messages.appendChild(element('div', 'message error', owner.statusError || t('view.tree.worktree_unavailable')));
      if (owner.prunable) {
        const button = element('button', 'retry', t('view.tree.prune_worktree'));
        button.type = 'button';
        button.addEventListener('click', () => vscode.postMessage({ type: 'action', action: 'pruneWorktree', id: owner.id }));
        messages.appendChild(button);
      }
      return;
    }
    const message = element('div', 'message', t('view.tree.inspect_here'));
    const button = element('button', '', t('view.tree.inspect_changes'));
    button.type = 'button';
    button.addEventListener('click', () => vscode.postMessage({ type: 'action', action: 'inspectExternalWorktree', id: owner.id }));
    message.appendChild(button);
    messages.appendChild(message);
    return;
  }
  if (owner.available === false || owner.statusUnavailable) {
    messages.appendChild(element('div', 'message error', t('view.tree.status_unavailable')));
    return;
  }
  changesOwner = { key: `owner:${owner.id}`, owner, expandable: true, isExpanded: true,
    filesExpanded: true, fileExpandable: true, ...(snapshot.selectedKind === 'worktree' ? { worktreeId: owner.id } : {}) };
  reconcilePending(owner);
  requestChanges(owner);
  renderGroups(tree, owner.groups || [], changesOwner.key, owner.id, countInfo(owner).partial);
  renderPage(tree, owner, changesOwner.key);
}

function render() {
  const hadFocus = tree.contains(document.activeElement);
  const previousSelection = visibleByKey.get(selected);
  const focusedAction = document.activeElement.classList?.contains('submodule-action') ? 'submodule-action' :
    document.activeElement.classList?.contains('worktree-action') ? 'worktree-action' :
    document.activeElement.classList?.contains('stash-action') ? 'stash-action' :
    document.activeElement.classList?.contains('graph-action') ? 'graph-action' :
    document.activeElement.classList?.contains('menu-action') ? 'menu-action' : document.activeElement.classList?.contains('tail') ? 'tail' : undefined;
  const focusedActionKey = focusedAction ? document.activeElement.closest('.treeitem')?.dataset.key : undefined;
  visible = [];
  visibleByKey = new Map();
  ownerById = new Map();
  const owners = new Set();
  const stashIds = new Set();
  tree.replaceChildren();
  renderMessages();
  document.body.dataset.statusAlignment = snapshot.statusAlignment === 'right' ? 'right' : 'left';
  document.body.dataset.separateChanges = String(!changesMode && !!snapshot.separateChanges);
  if (changesMode) renderSelectedChanges(owners);
  function renderRepository(repo, container, parentKey, depth = 0) {
    owners.add(repo.id);
    reconcilePending(repo);
    const key = `repo:${repo.id}`;
    const info = snapshot.separateChanges ? summaryCountInfo(repo) : countInfo(repo);
    const groups = Array.isArray(repo.groups) ? repo.groups : [];
    const worktrees = !repo.statusUnavailable && Array.isArray(repo.worktrees) ? repo.worktrees : [];
    const stashes = !repo.statusUnavailable && Array.isArray(repo.stashes) ? repo.stashes : [];
    const filesExpanded = !snapshot.separateChanges && expanded.has(key);
    const showWorktrees = worktrees.length > 0 && worktreesVisible(repo);
    const stashOpen = stashes.length > 0 && expandedStashes.has(`stash-group:${repo.id}`);
    const hasPage = !!repo.changesPage && (repo.dirty || repo.hasUnpushedSubmodules || repo.changesPage.state === 'loading' ||
      repo.changesPage.state === 'error' || repo.changesPage.previous || repo.changesPage.next);
    const fileExpandable = groups.length > 0 || hasPage;
    const submodules = repo.submodules || [];
    const submodulesOpen = submodules.length > 0 && submodulesExpanded(repo);
    const hasChildren = (filesExpanded && (fileExpandable || stashes.length > 0)) || showWorktrees || stashOpen || submodulesOpen;
    const item = createItem(key, window.GitpaneRepositoryLabel(repo, countText(info)), repoRow(repo, info, filesExpanded, worktrees.length > 0, stashes.length > 0, showWorktrees),
      fileExpandable || worktrees.length > 0 || stashes.length > 0 || submodules.length > 0, hasChildren, parentKey);
    item.item.classList.add('repository-item');
    item.item.style.setProperty('--owner-depth', depth);
    item.owner = repo;
    ownerById.set(repo.id, item);
    item.filesExpanded = filesExpanded;
    item.fileExpandable = fileExpandable;
    item.showWorktrees = showWorktrees;
    item.stashOpen = stashOpen;
    item.submodulesOpen = submodulesOpen;
    container.appendChild(item.item);
    if (!hasChildren) return;
    const children = element('div', 'children repository-children');
    children.setAttribute('role', 'group');
    item.item.appendChild(children);
    if (filesExpanded && fileExpandable) {
      requestChanges(repo);
      renderGroups(children, groups, key, repo.id, info.partial);
      renderPage(children, repo, key);
    }
    if (stashes.length && (filesExpanded || stashOpen)) {
      const stashKey = `stash-group:${repo.id}`;
      const stashExpanded = expandedStashes.has(stashKey);
      const row = element('div', 'row group-row');
      add(row, 'stash', stashExpanded ? '▾' : '▸');
      add(row, 'stash', t('view.stash.group', { count: stashes.length }));
      const stashGroup = createItem(stashKey, tn('view.stash.summary', stashes.length),
        row, true, stashExpanded, key);
      children.appendChild(stashGroup.item);
      if (stashExpanded) {
        const stashChildren = element('div', 'children');
        stashChildren.setAttribute('role', 'group');
        stashGroup.item.appendChild(stashChildren);
        for (const stash of stashes) {
          const label = `stash@{${stash.index}}`;
          const itemKey = `stash:${stash.id}`;
          const open = expandedStashFiles.has(itemKey);
          const files = Array.isArray(stash.files) ? stash.files : [];
          const count = stash.fileState === 'ready' ? files.length : undefined;
          const stashRow = element('div', 'row stash-row');
          add(stashRow, 'stash', `$ ${label}`);
          add(stashRow, 'stash-message', stash.message, stash.message);
          if (stash.fileState === 'error') add(stashRow, 'stash-status error', '!', stash.fileError || t('view.stash.load_error_short'));
          else if (count !== undefined) add(stashRow, 'stash-status', `[${count}]`, tn('view.stash.saved_files', count));
          const description = [label, stash.message, ...(count === undefined ? [] : [tn('view.stash.saved_files', count)])];
          const stashItem = createItem(itemKey, description.join(t('view.list_separator')), stashRow, true, open, stashKey);
          stashItem.stashId = stash.id;
          stashIds.add(stash.id);
          stashChildren.appendChild(stashItem.item);
          if (!open) continue;
          const stashFiles = element('div', 'children stash-files');
          stashFiles.setAttribute('role', 'group');
          stashItem.item.appendChild(stashFiles);
          window.GitpaneStashFiles.render({ element, add, createItem, statusClass, container: stashFiles, stash,
            open: false, parentKey: itemKey, pending: pendingStashFiles, post: message => vscode.postMessage(message) });
        }
      }
    }
    if (submodulesOpen) for (const child of submodules) renderRepository(child, children, key, depth + 1);
    for (const worktree of showWorktrees ? worktrees : []) {
      owners.add(worktree.id);
      reconcilePending(worktree);
      const worktreeKey = `worktree:${worktree.id}`;
      const worktreeDetails = [worktree.name, t('view.state.worktree'), worktree.branch,
        worktree.external ? t('view.state.outside_workspace') : worktree.dirty ? t('view.state.has_changes') : t('view.state.clean')];
      if (worktree.statusUnavailable) worktreeDetails.push(worktree.statusError || t('view.state.status_unavailable'));
      const worktreeInfo = snapshot.separateChanges ? summaryCountInfo(worktree) : countInfo(worktree, true);
      if (worktreeInfo.count || worktreeInfo.unknown) worktreeDetails.push(countText(worktreeInfo));
      else if (!worktree.external && !worktree.changesPage && worktree.fileCount > 0) {
        worktreeDetails.push(tn('view.count.files', worktree.fileCount));
      }
      if (worktree.ahead > 0) worktreeDetails.push(t('view.state.ahead', { count: worktree.ahead }));
      if (worktree.behind > 0) worktreeDetails.push(t('view.state.behind', { count: worktree.behind }));
      worktreeDetails.push(...window.GitpaneBranchLagLabels(worktree));
      if (worktree.hasDirtySubmodules) worktreeDetails.push(t('view.state.dirty_submodules'));
      if (worktree.hasUnpushedSubmodules) worktreeDetails.push(t('view.state.submodules_attention'));
      const wtLive = window.GitpaneLiveIndicator?.(worktree);
      if (wtLive) worktreeDetails.push(wtLive.aria);
      else if (worktree.live) worktreeDetails.push(t('view.state.live_session'));
      if (!worktree.available && !worktree.external) worktreeDetails.push(t('view.state.repository_unavailable'));
      if (worktree.details) worktreeDetails.push(...window.GitpaneWorktreeDetails.describe(worktree.details).map(part => part.text));
      const worktreeLabel = worktreeDetails.filter(Boolean).join(t('view.list_separator'));
      const worktreeGroups = worktree.available && Array.isArray(worktree.groups) ? worktree.groups : [];
      const worktreeExpanded = !snapshot.separateChanges && expanded.has(worktreeKey);
      const worktreeHasPage = worktree.available && !!worktree.changesPage &&
        (worktree.dirty || worktree.hasUnpushedSubmodules || worktree.changesPage.state === 'loading' || worktree.changesPage.state === 'error' ||
          worktree.changesPage.previous || worktree.changesPage.next);
      const worktreeItem = createItem(worktreeKey, worktreeLabel, worktreeRow(worktree, worktreeInfo),
        worktreeGroups.length > 0 || worktreeHasPage || !!worktree.submodules?.length,
        worktreeExpanded || (!!worktree.submodules?.length && submodulesExpanded(worktree)), key);
      worktreeItem.item.classList.add('worktree-item');
      // The reasons behind a value are tooltips; this reaches them without a pointer.
      if (worktree.details) worktreeItem.item.setAttribute('aria-description',
        window.GitpaneWorktreeDetails.describe(worktree.details).map(part => part.title).join('\n'));
      worktreeItem.item.style.setProperty('--owner-depth', depth + 1);
      worktreeItem.worktreeId = worktree.id;
      worktreeItem.owner = worktree;
      ownerById.set(worktree.id, worktreeItem);
      worktreeItem.filesExpanded = worktreeExpanded;
      worktreeItem.fileExpandable = worktreeGroups.length > 0 || worktreeHasPage;
      worktreeItem.submodulesOpen = !!worktree.submodules?.length && submodulesExpanded(worktree);
      children.appendChild(worktreeItem.item);
      if (worktreeExpanded && (worktreeGroups.length || worktreeHasPage)) {
        requestChanges(worktree);
        const files = element('div', 'children worktree-files');
        files.setAttribute('role', 'group');
        worktreeItem.item.appendChild(files);
        renderGroups(files, worktreeGroups, worktreeKey, worktree.id, worktreeInfo.partial);
        renderPage(files, worktree, worktreeKey);
      }
      if (worktreeItem.submodulesOpen) {
        const nested = element('div', 'children repository-children');
        nested.setAttribute('role', 'group');
        worktreeItem.item.appendChild(nested);
        for (const child of worktree.submodules) renderRepository(child, nested, worktreeKey, depth + 2);
      }
    }
  }
  for (const repo of changesMode ? [] : snapshot.repositories) renderRepository(repo, tree, undefined);
  for (const id of pendingLoads.keys()) if (!owners.has(id)) pendingLoads.delete(id);
  for (const id of pendingPages.keys()) if (!owners.has(id)) pendingPages.delete(id);
  for (const id of pendingStashFiles.keys()) if (!stashIds.has(id)) pendingStashFiles.delete(id);
  for (const id of transientWorktreeVisibility.keys()) if (!owners.has(id)) transientWorktreeVisibility.delete(id);
  if (!changesMode) reportShownWorktrees();
  syncSearch();
  if (!changesMode && snapshot.selectedOwnerId !== hostSelectedOwner) {
    const owner = ownerById.get(snapshot.selectedOwnerId);
    if (owner) selected = owner.key;
    hostSelectedOwner = snapshot.selectedOwnerId;
  }
  if (!visibleByKey.has(selected)) {
    const alternate = previousSelection?.pageOwner && visible.find(item =>
      item.pageOwner === previousSelection.pageOwner && !item.pageDisabled);
    selected = alternate?.key || visibleByKey.get(previousSelection?.parent)?.key || visible[0]?.key;
  }
  for (const item of visible) {
    const active = item.key === selected;
    item.item.setAttribute('aria-selected', active ? 'true' : 'false');
    item.item.setAttribute('tabindex', active ? '0' : '-1');
  }
  syncFocusDimming();
  if (hadFocus) {
    const action = focusedAction && visibleByKey.get(focusedActionKey)?.item.querySelector(`.${focusedAction}`);
    if (action) action.focus();
    else visibleByKey.get(selected)?.item.focus();
  }
  save();
}

// Disk usage is only measured for worktree rows that are actually listed.
function reportShownWorktrees() {
  if (!snapshot.reportShownWorktrees) {
    reportedWorktrees = undefined;
    return;
  }
  const ids = visible.filter(item => item.worktreeId).map(item => item.worktreeId);
  const key = JSON.stringify(ids);
  if (key === reportedWorktrees) return;
  reportedWorktrees = key;
  vscode.postMessage({ type: 'shownWorktrees', ids });
}

function rootRepositoryItem(item) {
  let root;
  while (item) {
    if (item.key.startsWith('repo:')) root = item;
    item = visibleByKey.get(item.parent);
  }
  return root;
}

function syncFocusDimming() {
  const roots = [...tree.querySelectorAll(':scope > .repository-item')];
  const activeRoot = !changesMode && roots.length > 1 ? rootRepositoryItem(visibleByKey.get(selected))?.item : undefined;
  for (const node of roots) {
    if (activeRoot && node !== activeRoot) node.dataset.focusDimmed = 'true';
    else delete node.dataset.focusDimmed;
  }
}

function select(item, focus = true) {
  if (!item) return;
  const previous = visibleByKey.get(selected);
  if (previous) {
    previous.item.setAttribute('aria-selected', 'false');
    previous.item.setAttribute('tabindex', '-1');
  }
  selected = item.key;
  item.item.setAttribute('aria-selected', 'true');
  item.item.setAttribute('tabindex', '0');
  syncFocusDimming();
  fileMenu.closeIfChanged();
  if (focus) item.item.focus();
  save();
}

function searchOwnerItem(item) {
  if (changesMode) return changesOwner;
  while (item && !item.owner) item = visibleByKey.get(item.parent);
  return item;
}

function parentRepository(item) {
  while (item && !item.key.startsWith('repo:')) item = visibleByKey.get(item.parent);
  return item;
}

function sendSearch(direction = 'first') {
  if (!searchOwner) return;
  if (encoder.encode(searchInput.value).length > 512) {
    searchStatus.textContent = t('view.search.too_long');
    searchPrev.disabled = searchNext.disabled = true;
    return;
  }
  vscode.postMessage({ type: 'searchChanges', id: searchOwner, query: searchInput.value, direction });
}

function closeSearch() {
  if (searchTimer) clearTimeout(searchTimer);
  searchInput.value = '';
  sendSearch();
  searchOwner = undefined;
  searchBox.hidden = true;
  searchStatus.textContent = '';
  render();
}

function beginSearch() {
  const item = searchOwnerItem(visibleByKey.get(selected));
  if (!item?.owner?.changesPage || !item.expandable) return;
  if (item.key.startsWith('repo:') && !item.fileExpandable) return;
  if (searchOwner && searchOwner !== item.owner.id) closeSearch();
  searchOwner = item.owner.id;
  if (item.key.startsWith('repo:') ? !item.filesExpanded : !item.isExpanded) toggle(item);
  searchBox.hidden = false;
  searchInput.placeholder = t('view.search.placeholder_for', { name: item.owner.name || item.owner.branch });
  searchInput.focus();
}

function syncSearch() {
  if (!searchOwner) return;
  const item = changesMode ? changesOwner : ownerById.get(searchOwner);
  if (!item) {
    searchOwner = undefined;
    searchBox.hidden = true;
    searchInput.value = '';
    searchStatus.textContent = '';
    return;
  }
  const result = item.owner.changesPage?.search;
  if (encoder.encode(searchInput.value).length > 512) {
    searchStatus.textContent = t('view.search.too_long');
    searchPrev.disabled = searchNext.disabled = true;
    return;
  }
  const current = result?.query === searchInput.value;
  const ready = current && result.phase === 'ready';
  searchPrev.disabled = searchNext.disabled = !ready || !result.count;
  searchStatus.textContent = !searchInput.value ? '' : !current || result.phase === 'loading' ? t('view.search.searching') :
    result.phase === 'error' ? result.error : result.count ?
    t('view.search.position', { position: result.position + 1, total: result.count }) : t('view.search.none');
  if (!ready || !result.count) return;
  const match = visible.find(value => value.searchOwner === searchOwner && value.searchPath === result.path && value.searchGroup === result.group);
  if (match) selected = match.key;
}

startSearchButton.addEventListener('click', beginSearch);
searchInput.addEventListener('input', () => {
  if (searchTimer) clearTimeout(searchTimer);
  searchStatus.textContent = searchInput.value ? t('view.search.searching') : '';
  searchPrev.disabled = searchNext.disabled = true;
  if (!searchInput.value) sendSearch();
  else searchTimer = setTimeout(() => { searchTimer = undefined; sendSearch(); }, 100);
  render();
});
searchInput.addEventListener('keydown', event => {
  if (event.key === 'Escape') { closeSearch(); event.preventDefault(); }
  else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    if (!searchNext.disabled) sendSearch(event.key === 'ArrowDown' ? 'next' : 'previous');
    event.preventDefault();
  } else if (event.key === 'Enter') {
    const result = (changesMode ? changesOwner : ownerById.get(searchOwner))?.owner.changesPage?.search;
    const active = visibleByKey.get(selected);
    if (!searchNext.disabled && result?.query === searchInput.value && active &&
        active.searchOwner === searchOwner && active.searchPath === result.path && active.searchGroup === result.group) {
      activate(active);
    }
    event.preventDefault();
  }
});
searchPrev.addEventListener('click', () => sendSearch('previous'));
searchNext.addEventListener('click', () => sendSearch('next'));

function releaseChanges(item) {
  if (!item.owner?.changesPage) return;
  if (searchOwner === item.owner.id) closeSearch();
  pendingLoads.delete(item.owner.id);
  pendingPages.delete(item.owner.id);
  vscode.postMessage({ type: 'releaseChanges', id: item.owner.id });
}

function releaseDescendants(item) {
  for (const candidate of visible) {
    if (candidate.key === item.key) {
      releaseChanges(candidate);
      continue;
    }
    let parent = candidate.parent;
    while (parent && parent !== item.key) parent = visibleByKey.get(parent)?.parent;
    if (parent === item.key && candidate.isExpanded) releaseChanges(candidate);
  }
}

function toggle(item) {
  if (!item.expandable) return;
  if (item.key.startsWith('repo:')) {
    if (item.filesExpanded) {
      expanded.delete(item.key);
      releaseChanges(item);
      render();
      return;
    }
    if (!item.fileExpandable && item.owner.worktrees?.length) { toggleWorktrees(item.owner); return; }
    if (!item.fileExpandable && item.owner.stashes?.length) {
      const stashKey = `stash-group:${item.owner.id}`;
      if (expandedStashes.has(stashKey)) expandedStashes.delete(stashKey);
      else expandedStashes.add(stashKey);
      render();
      return;
    }
    expanded.add(item.key);
    requestChanges(item.owner, true);
  } else if (item.key.startsWith('worktree:')) {
    if (!item.fileExpandable) return;
    if (item.filesExpanded) {
      expanded.delete(item.key);
      releaseDescendants(item);
    }
    else {
      expanded.add(item.key);
      requestChanges(item.owner, true);
      for (const worktree of item.owner?.worktrees || []) {
        if (worktree.available && expanded.has(`worktree:${worktree.id}`)) requestChanges(worktree, true);
      }
    }
  } else if (item.key.startsWith('stash:')) {
    if (item.isExpanded) expandedStashFiles.delete(item.key);
    else {
      expandedStashFiles.add(item.key);
      const stash = allRepositories(snapshot.repositories || []).flatMap(repo => repo.stashes || []).find(value => value.id === item.stashId);
      window.GitpaneStashFiles.retry(message => vscode.postMessage(message), pendingStashFiles, stash);
    }
  } else if (item.key.startsWith('stash-group:')) {
    if (item.isExpanded) expandedStashes.delete(item.key);
    else expandedStashes.add(item.key);
  } else if (item.isExpanded) collapsedGroups.add(item.key);
  else collapsedGroups.delete(item.key);
  render();
}

function activate(item) {
  if (!item) return;
  if (item.owner?.external && !item.owner.available && item.owner.inspectable !== false) {
    if (snapshot.separateChanges) vscode.postMessage({ type: 'selectOwner', id: item.owner.id });
    else expanded.add(item.key);
    vscode.postMessage({ type: 'action', action: 'inspectExternalWorktree', id: item.owner.id });
    render();
    return;
  }
  if (snapshot.separateChanges && item.owner) {
    vscode.postMessage({ type: 'selectOwner', id: item.owner.id });
    return;
  }
  if (item.expandable) toggle(item);
  else if (item.pageOwner && !item.pageDisabled) {
    if (item.pageDirection === 'retry') {
      const owner = changesMode ? changesOwner?.owner : visibleByKey.get(item.parent)?.owner;
      requestChanges(owner, true);
    } else requestPage(item.pageOwner, item.pageDirection, item.pageNumber);
    render();
  }
  else if (item.stashFileId !== undefined) vscode.postMessage({ type: 'openStashFile', id: item.stashId, fileId: item.stashFileId });
  else if (item.fileId !== undefined) vscode.postMessage({ type: 'openChange', id: item.fileId });
  else if (item.worktreeId !== undefined) vscode.postMessage({ type: 'menu', kind: 'worktree', id: item.worktreeId });
}

tree.addEventListener('focusin', event => {
  if (event.target.closest('button')) return;
  const key = event.target.closest('.treeitem')?.dataset.key;
  const item = visibleByKey.get(key);
  if (item && selected !== key) select(item, false);
});

tree.addEventListener('click', event => {
  const row = event.target.closest('.row');
  const key = row?.parentElement?.dataset.key;
  const item = visibleByKey.get(key);
  if (!item) return;
  select(item);
  if (!changesMode && !snapshot.separateChanges && item.owner) vscode.postMessage({ type: 'selectOwner', id: item.owner.id });
  activate(item);
});

tree.addEventListener('contextmenu', event => {
  const row = event.target.closest('.row');
  const item = visibleByKey.get(row?.parentElement?.dataset.key);
  if (!item) return;
  const kind = row.classList.contains('repo-row') ? 'repo' :
    row.classList.contains('worktree-row') ? 'worktree' : undefined;
  if (item.fileId === undefined && !kind) return;
  event.preventDefault();
  select(item);
  if (kind) vscode.postMessage({ type: 'selectOwner', id: kind === 'repo' ? item.owner.id : item.worktreeId });
  if (item.fileId !== undefined) fileMenu.open(item.fileId, event.clientX, event.clientY);
  else fileMenu.open(kind === 'repo' ? item.owner.id : item.worktreeId, event.clientX, event.clientY, kind);
});

tree.addEventListener('keydown', event => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.target.closest('input, textarea, [contenteditable="true"]')) return;
  if (!changesMode && ['A', 'T'].includes(event.key) && !snapshot.launcherKeys?.includes(event.key)) {
    event.preventDefault();
    if (!event.repeat) vscode.postMessage({ type: event.key === 'T' ? 'toggleActivity' : 'nextAttention' });
    return;
  }
  if (event.key === 'F6' && !event.shiftKey && snapshot.inboxEnabled === true) {
    event.preventDefault();
    if (!event.repeat) vscode.postMessage({ type: 'openInbox' });
    return;
  }
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    const key = event.target.closest('.treeitem')?.dataset.key;
    const item = visibleByKey.get(key);
    if (item) select(item, false);
    if (item && fileMenu.openItem(item)) event.preventDefault();
    return;
  }
  if (event.target.classList?.contains('tail')) return;
  if ((event.target.classList?.contains('graph-action') || event.target.classList?.contains('menu-action') ||
      event.target.classList?.contains('stash-action') || event.target.classList?.contains('worktree-action') || event.target.classList?.contains('submodule-action')) &&
      (event.key === 'Enter' || event.key === ' ')) return;
  const current = visibleByKey.get(selected);
  if (!current) return;
  const globals = ['p', 'P', 'o', 'v', 'G', 'y', 'g', 'r', 'R', 't', 'a', 's', 'd'];
  if (['q', '=', '?'].includes(event.key)) return;
  if (globals.includes(event.key) || (Array.isArray(snapshot.launcherKeys) && snapshot.launcherKeys.includes(event.key))) {
    event.preventDefault();
    if (event.repeat) return;
    const owner = searchOwnerItem(current);
    if (owner?.owner?.id) vscode.postMessage({ type: 'shortcut', id: owner.owner.id, key: event.key,
      ...(event.key === 'y' && current.fileId !== undefined ? { fileId: current.fileId } : {}) });
    return;
  }
  const index = visible.indexOf(current);
  let handled = true;
  switch (event.key) {
    case '/': beginSearch(); break;
    case 'w': {
      const repo = parentRepository(current);
      if (!repo?.owner?.worktrees?.length) { handled = false; break; }
      let child = current;
      while (child && child.parent !== repo.key) child = visibleByKey.get(child.parent);
      if (repo.showWorktrees && child?.worktreeId) select(repo);
      toggleWorktrees(repo.owner);
      break;
    }
    case 'S': {
      const button = parentRepository(current)?.item.querySelector('.stash-action');
      if (button) button.click();
      else handled = false;
      break;
    }
    case 'j':
    case 'ArrowDown': select(visible[Math.min(index + 1, visible.length - 1)]); break;
    case 'k':
    case 'ArrowUp': select(visible[Math.max(index - 1, 0)]); break;
    case 'Home': select(visible[0]); break;
    case 'End': select(visible[visible.length - 1]); break;
    case 'l':
    case 'ArrowRight': {
      const child = changesMode ? null : current.item?.closest('.children');
      const scroller = changesMode ? tree : (child && child.scrollWidth > child.clientWidth ? child : document.getElementById('column-layout') || tree);
      if (current.owner?.submodules?.length && !current.submodulesOpen) toggleSubmodules(current.key, current.owner);
      else if ((current.key.startsWith('repo:') || current.key.startsWith('worktree:')) && current.fileExpandable && !current.filesExpanded) toggle(current);
      else if (current.expandable && !current.isExpanded) toggle(current);
      else if (visible[index + 1]?.parent === current.key) select(visible[index + 1]);
      else if (scroller && scroller.scrollWidth > scroller.clientWidth) scroller.scrollLeft += 48;
      break;
    }
    case 'h':
    case 'ArrowLeft': {
      const child = changesMode ? null : current.item?.closest('.children');
      const scroller = changesMode ? tree : (child && child.scrollLeft > 0 ? child : document.getElementById('column-layout') || tree);
      if (scroller && scroller.scrollLeft > 0) scroller.scrollLeft = Math.max(0, scroller.scrollLeft - 48);
      else if (current.key.startsWith('repo:') && current.filesExpanded) toggle(current);
      else if (current.key.startsWith('repo:') && current.showWorktrees) toggleWorktrees(current.owner);
      else if (current.key.startsWith('repo:') && current.stashOpen) {
        expandedStashes.delete(`stash-group:${current.owner.id}`);
        render();
      }
      else if (current.submodulesOpen) toggleSubmodules(current.key, current.owner);
      else if (current.expandable && current.isExpanded) toggle(current);
      else select(visibleByKey.get(current.parent));
      break;
    }
    case 'Enter':
    case ' ': activate(current); break;
    default: handled = false;
  }
  if (handled) {
    event.preventDefault();
    const owner = visibleByKey.get(selected);
    if (!changesMode && owner?.owner && owner !== current) vscode.postMessage({ type: 'selectOwner', id: owner.owner.id });
  }
});

window.addEventListener('message', event => {
  if (!changesMode && event.data?.type === 'revealOwner') {
    const id = event.data.id;
    function reveal(owner) {
      if (owner.id === id) return true;
      if (owner.worktrees?.some(reveal)) setWorktreesVisible(owner, true);
      else if (owner.submodules?.some(reveal)) collapsedSubmodules.delete(owner.submoduleStateKey || owner.id);
      else return false;
      return true;
    }
    if (snapshot.repositories.some(reveal)) {
      hostSelectedOwner = undefined;
      snapshot.selectedOwnerId = id;
      save();
      render();
      visibleByKey.get(selected)?.item.scrollIntoView({ block: 'nearest' });
    }
    return;
  }
  if (event.data?.type !== 'snapshot') return;
  if (event.data.themeClear) window.GitpaneTheme?.clear();
  if (event.data.theme && !window.GitpaneTheme?.set(event.data.theme)) {
    event.data.errors = [...(event.data.errors || []), 'Gitpane returned an invalid theme.'];
  }
  if (changesMode && event.data.selectedOwnerId !== snapshot.selectedOwnerId) {
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = undefined;
    searchOwner = undefined;
    searchInput.value = '';
    searchBox.hidden = true;
    searchStatus.textContent = '';
    pendingLoads.clear();
    pendingPages.clear();
    selected = undefined;
  }
  snapshot = { ...event.data, repositories: Array.isArray(event.data.repositories) ? event.data.repositories : [] };
  fileMenu.closeIfChanged();
  let revealed = false;
  for (const reveal of !changesMode && Array.isArray(snapshot.revealWorktrees) ? snapshot.revealWorktrees.slice(0, 128) : []) {
    if (!reveal || typeof reveal.id !== 'string' || reveal.id.length > 128 ||
        typeof reveal.identity !== 'string' || !/^[a-f0-9]{64}$/.test(reveal.identity)) continue;
    const repo = allRepositories(snapshot.repositories).find(item => item.worktreeStateKey === reveal.identity);
    if (!repo) continue;
    if (!appliedWorktreeReveals.has(reveal.id)) {
      setWorktreesVisible(repo, true);
      revealed = true;
      appliedWorktreeReveals.add(reveal.id);
      if (appliedWorktreeReveals.size > 128) appliedWorktreeReveals.delete(appliedWorktreeReveals.values().next().value);
    }
    save();
    vscode.postMessage({ type: 'ackWorktreeReveal', id: reveal.id });
  }
  const display = { ...snapshot, theme: undefined, themeClear: undefined, revealWorktrees: undefined };
  if (changesMode) display.repositories = [];
  if (changesMode || display.repositories.length) display.loading = false;
  const renderKey = JSON.stringify(display);
  if (revealed || renderKey !== lastSnapshotRender) {
    lastSnapshotRender = renderKey;
    render(); fileMenu.closeIfChanged();
  }
});

render();
vscode.postMessage({ type: 'ready' });
}

if (window.GitpaneUnified) window.GitpaneMountView = mountGitpaneView;
else mountGitpaneView(document, window, acquireVsCodeApi());
