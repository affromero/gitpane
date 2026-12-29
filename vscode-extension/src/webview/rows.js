'use strict';

// Row builders and change-count formatting for the Explorer webview.
// Loaded before view.js; exposed as window.GitpaneRows.
(function () {
  const { t, tn } = window.GitpaneI18n;

  function fileCount(repo) {
    const paths = new Set();
    for (const group of repo.groups || []) {
      if (group.id === 'attention') continue;
      for (const file of group.files || []) paths.add(file.path);
    }
    return paths.size;
  }

  function changeCountLowerBound(owner) {
    return Number.isSafeInteger(owner.changeCountLowerBound) && owner.changeCountLowerBound >= 0
      ? owner.changeCountLowerBound : 0;
  }

  function summaryCountInfo(owner) {
    const count = changeCountLowerBound(owner);
    return { count, unknown: !count && !!owner.dirty, partial: count > 0 };
  }

  function countInfo(owner, worktree = false) {
    const page = owner.changesPage;
    const loaded = fileCount(owner);
    const state = page?.state || (worktree && owner.external && !owner.statusUnavailable ? 'idle' : undefined);
    const pending = !!state && state !== 'ready';
    const lower = changeCountLowerBound(owner);
    const paginated = !!page && (page.previous || page.next || page.page > 0);
    const hasDirectory = (owner.groups || []).some(group => group.id !== 'attention' &&
      (group.files || []).some(file => file.directory));
    const count = pending || paginated ? Math.max(loaded, lower) : loaded;
    return { count, unknown: pending && !count && !!owner.dirty, state,
      partial: (pending && count > 0) || paginated || (worktree && hasDirectory), hasDirectory };
  }

  function countText(info) {
    if (info.unknown) return t('view.count.changes_available');
    if (info.partial) return tn('view.count.at_least_changes', info.count);
    return info.hasDirectory ? tn('view.count.changes', info.count) : tn('view.count.files', info.count);
  }

  function repoRow(ctx, repo, info, isExpanded, hasWorktrees, hasStashes, showWorktrees) {
    const { document, window, element, add, addGitStatus, snapshot, expanded, expandedStashes,
      submodulesExpanded, toggleSubmodules, toggleWorktrees, requestChanges, render, postMessage } = ctx;
    const row = element('div', 'row repo-row');
    add(row, 'dirty', repo.dirty ? '*' : '\u00a0', repo.dirty ? t('view.row.dirty_repo') : undefined);
    const name = add(row, `name${repo.submodule ? ' submodule-name' : ''}`, '', repo.name);
    if (repo.pinned) add(name, 'pin', '⌖ ', t('view.row.pinned_help'));
    if (repo.submodule) add(name, 'submodule', '↳ ', t('view.row.submodule_help'));
    if (repo.worktree) add(name, 'worktree', '⎇ ', t('view.row.worktree_help'));
    name.appendChild(document.createTextNode(repo.name));
    const branch = repo.branch || '—';
    add(row, `branch${branch === 'main' || branch === 'master' ? ' default' : ''}`, branch, branch);
    const tail = element('span', 'tail');
    tail.tabIndex = 0; tail.setAttribute('aria-label', t('view.row.indicators'));
    if (repo.statusUnavailable) add(tail, 'behind', '!', t('view.row.status_unavailable'));
    else {
      if (repo.stashCount > 0) {
        if (hasStashes) {
          const key = `stash-group:${repo.id}`;
          const open = expandedStashes.has(key);
          const button = element('button', 'stash stash-action', `${open ? '▾' : '▸'}$${repo.stashCount}`);
          button.type = 'button';
          button.title = open ? t('view.row.collapse_stashes', { name: repo.name }) : t('view.row.expand_stashes', { name: repo.name });
          button.setAttribute('aria-label', button.title);
          button.setAttribute('aria-expanded', String(open));
          button.addEventListener('click', event => {
            event.stopPropagation();
            if (open) expandedStashes.delete(key);
            else { expanded.add(`repo:${repo.id}`); expandedStashes.add(key); if (!snapshot().separateChanges) requestChanges(repo); }
            render();
          });
          tail.appendChild(button);
        } else add(tail, 'stash', `$${repo.stashCount}`, t('view.row.stash_count', { count: repo.stashCount }));
      }
      if (repo.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, repo,
        submodulesExpanded(repo), () => toggleSubmodules(`repo:${repo.id}`, repo)));
      if (repo.worktreeCount > 0) {
        if (hasWorktrees) {
          const button = element('button', 'worktree worktree-action', `${showWorktrees ? '▾' : '▸'}⎇${repo.worktreeCount}`);
          button.type = 'button';
          button.title = showWorktrees ? t('view.row.collapse_worktrees', { name: repo.name }) : t('view.row.expand_worktrees', { name: repo.name });
          button.setAttribute('aria-label', button.title);
          button.setAttribute('aria-expanded', String(showWorktrees));
          button.addEventListener('click', event => { event.stopPropagation(); toggleWorktrees(repo); });
          tail.appendChild(button);
        } else add(tail, 'worktree', `⎇${repo.worktreeCount}`, t('view.row.worktree_count', { count: repo.worktreeCount }));
      }
    }
    if (repo.statusUnavailable && repo.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, repo,
      submodulesExpanded(repo), () => toggleSubmodules(`repo:${repo.id}`, repo)));
    const repoLive = window.GitpaneLiveIndicator?.(repo);
    if (repoLive) add(tail, repoLive.className, repoLive.glyph, repoLive.title);
    else if (repo.live) add(tail, 'live', '◉', t('view.live.title'));
    if (!repo.statusUnavailable) {
      addGitStatus(add, tail, repo);
      if (info.count || (info.unknown && repo.dirty)) {
        const value = info.unknown ? '?' : `${info.count}${info.partial ? '+' : ''}`;
        add(tail, 'count', `${snapshot().separateChanges ? '' : isExpanded ? '▾' : '▸'}[${value}]`, countText(info));
      }
    }
    const graphButton = element('button', 'graph-action', '●');
    graphButton.type = 'button';
    graphButton.title = t('view.row.open_graph', { name: repo.name });
    graphButton.setAttribute('aria-label', graphButton.title);
    graphButton.addEventListener('click', event => {
      event.stopPropagation();
      postMessage({ type: 'openGraph', id: repo.id });
    });
    tail.appendChild(graphButton);
    row.appendChild(tail);
    return row;
  }

  function fileRow(ctx, file) {
    const { element, add, submoduleParts, statusHelp, attentionHelp, statusClass, menuButton } = ctx;
    const row = element('div', `row file-row${file.directory ? ' directory-row' : ''}${file.submodule ? ' submodule-file-row' : ''}`);
    const parts = submoduleParts(file);
    const reasons = parts.map(part => part[3]).join('\n');
    const status = file.status === '!' ? (reasons || attentionHelp()) : statusHelp(file.status);
    add(row, statusClass(file.status), file.status || ' ', status);
    if (file.submodule) {
      const tag = element('span', 'submodule-tag');
      tag.title = reasons || t('view.row.submodule_tag');
      add(tag, 'submodule-bracket', parts.length ? t('view.submodule.tag_open') : t('view.submodule.tag_plain'));
      parts.forEach((part, index) => {
        if (index) add(tag, 'submodule-bracket', ' ');
        add(tag, part[1], part[0], part[3]);
      });
      if (parts.length) add(tag, 'submodule-bracket', ']');
      row.appendChild(tag);
    }
    add(row, `file-path${file.submodule ? ' submodule-path' : ''}`, file.path || file.name,
      [file.path || file.name, status, file.status !== '!' && reasons].filter(Boolean).join('\n'));
    if (file.directory) add(row, 'muted', t('view.row.directory'), t('view.row.directory_help'));
    else row.appendChild(menuButton(t('view.row.actions_for', { path: file.path || file.name }), 'file', file.id));
    return row;
  }

  function worktreeRow(ctx, worktree, info) {
    const { document, window, element, add, addGitStatus, submodulesExpanded, toggleSubmodules, postMessage } = ctx;
    const row = element('div', `row worktree-row${worktree.external ? ' external-worktree-row' : ''}`);
    const markers = element('span', 'worktree-markers');
    add(markers, 'subtree', '⎇', t('view.row.worktree_help'));
    add(markers, 'dirty', worktree.dirty ? '*' : '\u00a0', worktree.dirty ? t('view.row.dirty_worktree') : undefined);
    row.appendChild(markers);
    if (worktree.external) {
      add(row, 'name worktree', worktree.branch || worktree.name || t('view.state.unknown_branch'),
        [worktree.path || worktree.name, worktree.branch].filter(Boolean).join('\n'));
    } else {
      add(row, 'name', worktree.name || '', worktree.path || worktree.name);
      add(row, 'worktree branch', worktree.branch || t('view.state.unknown_branch'), worktree.branch);
    }
    const tail = element('span', 'tail');
    tail.tabIndex = 0; tail.setAttribute('aria-label', t('view.row.indicators'));
    if (worktree.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, worktree,
      submodulesExpanded(worktree), () => toggleSubmodules(`worktree:${worktree.id}`, worktree)));
    if (worktree.statusUnavailable) add(tail, 'behind', '!', worktree.statusError || t('view.row.worktree_status_unavailable'));
    const wtLive = window.GitpaneLiveIndicator?.(worktree);
    if (wtLive) add(tail, wtLive.className, wtLive.glyph, wtLive.title);
    else if (worktree.live) add(tail, 'live', '◉', t('view.live.title'));
    if (worktree.boundTaskId) add(tail, 'task-badge', `${worktree.taskGlyph || '◐'} ${worktree.boundTaskId}`, t('view.row.bound_task', { id: worktree.boundTaskId }));
    addGitStatus(add, tail, worktree);
    if (info.count || info.unknown) {
      const title = (info.unknown && {
        idle: () => t('view.row.changes_idle'),
        loading: () => t('view.row.changes_loading'),
        error: () => t('view.row.changes_error'),
      }[info.state]?.()) || countText(info);
      add(tail, 'count', `[${info.unknown ? '?' : `${info.count}${info.partial ? '+' : ''}`}]`, title);
    } else if (!worktree.external && !worktree.changesPage && worktree.fileCount > 0) {
      add(tail, 'count', `[${worktree.fileCount}]`, tn('view.row.changed_files', worktree.fileCount));
    }
    if (worktree.available && !worktree.external) {
      const graph = element('button', 'graph-action', '●');
      graph.type = 'button';
      graph.title = t('view.row.open_graph', { name: worktree.name || worktree.branch });
      graph.setAttribute('aria-label', graph.title);
      graph.addEventListener('click', event => {
        event.stopPropagation();
        postMessage({ type: 'openWorktreeGraph', id: worktree.id });
      });
      tail.appendChild(graph);
    } else if (worktree.external && !worktree.available && worktree.inspectable !== false) {
      const button = element('button', 'menu-action', '↗');
      button.type = 'button';
      button.title = t('view.row.inspect_worktree');
      button.setAttribute('aria-label', button.title);
      button.addEventListener('click', event => {
        event.stopPropagation();
        postMessage({ type: 'action', action: 'inspectExternalWorktree', id: worktree.id });
      });
      tail.appendChild(button);
    } else if (!worktree.available && !worktree.statusUnavailable) add(tail, 'behind', '!', t('view.row.worktree_repo_unavailable'));
    row.appendChild(tail);
    if (worktree.details) row.appendChild(window.GitpaneWorktreeDetails.line(document, worktree.details));
    return row;
  }

  window.GitpaneRows = { fileCount, changeCountLowerBound, summaryCountInfo, countInfo, countText, repoRow, fileRow, worktreeRow };
})();
