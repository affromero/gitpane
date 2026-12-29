'use strict';

// Row builders and change-count formatting for the Explorer webview.
// Loaded before view.js; exposed as window.GitpaneRows.
(function () {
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
    if (info.unknown) return 'changes available';
    const changes = info.partial || info.hasDirectory;
    const noun = changes ? (info.count === 1 ? 'change' : 'changes') : (info.count === 1 ? 'file' : 'files');
    return `${info.partial ? 'at least ' : ''}${info.count} ${noun}`;
  }

  function repoRow(ctx, repo, info, isExpanded, hasWorktrees, hasStashes, showWorktrees) {
    const { document, window, element, add, addGitStatus, snapshot, expanded, expandedStashes,
      submodulesExpanded, toggleSubmodules, toggleWorktrees, requestChanges, render, postMessage } = ctx;
    const row = element('div', 'row repo-row');
    add(row, 'dirty', repo.dirty ? '*' : '\u00a0', repo.dirty ? 'Repository has uncommitted changes' : undefined);
    const name = add(row, `name${repo.submodule ? ' submodule-name' : ''}`, '', repo.name);
    if (repo.pinned) add(name, 'pin', '⌖ ', 'Pinned submodule. This workspace saves the pin so Gitpane can reopen the submodule.');
    if (repo.submodule) add(name, 'submodule', '↳ ', 'Submodule. A separate Git repository whose commit is recorded by a parent repository.');
    if (repo.worktree) add(name, 'worktree', '⎇ ', 'Linked worktree. An additional checkout of the same repository.');
    name.appendChild(document.createTextNode(repo.name));
    const branch = repo.branch || '—';
    add(row, `branch${branch === 'main' || branch === 'master' ? ' default' : ''}`, branch, branch);
    const tail = element('span', 'tail');
    tail.tabIndex = 0; tail.setAttribute('aria-label', 'Status indicators and actions');
    if (repo.statusUnavailable) add(tail, 'behind', '!', 'Status unavailable');
    else {
      if (repo.stashCount > 0) {
        if (hasStashes) {
          const key = `stash-group:${repo.id}`;
          const open = expandedStashes.has(key);
          const button = element('button', 'stash stash-action', `${open ? '▾' : '▸'}$${repo.stashCount}`);
          button.type = 'button';
          button.title = `${open ? 'Collapse' : 'Expand'} stashes for ${repo.name}`;
          button.setAttribute('aria-label', button.title);
          button.setAttribute('aria-expanded', String(open));
          button.addEventListener('click', event => {
            event.stopPropagation();
            if (open) expandedStashes.delete(key);
            else { expanded.add(`repo:${repo.id}`); expandedStashes.add(key); if (!snapshot().separateChanges) requestChanges(repo); }
            render();
          });
          tail.appendChild(button);
        } else add(tail, 'stash', `$${repo.stashCount}`, `${repo.stashCount} stashes`);
      }
      if (repo.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, repo,
        submodulesExpanded(repo), () => toggleSubmodules(`repo:${repo.id}`, repo)));
      if (repo.worktreeCount > 0) {
        if (hasWorktrees) {
          const button = element('button', 'worktree worktree-action', `${showWorktrees ? '▾' : '▸'}⎇${repo.worktreeCount}`);
          button.type = 'button';
          button.title = `${showWorktrees ? 'Collapse' : 'Expand'} worktrees for ${repo.name}`;
          button.setAttribute('aria-label', button.title);
          button.setAttribute('aria-expanded', String(showWorktrees));
          button.addEventListener('click', event => { event.stopPropagation(); toggleWorktrees(repo); });
          tail.appendChild(button);
        } else add(tail, 'worktree', `⎇${repo.worktreeCount}`, `${repo.worktreeCount} worktrees`);
      }
    }
    if (repo.statusUnavailable && repo.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, repo,
      submodulesExpanded(repo), () => toggleSubmodules(`repo:${repo.id}`, repo)));
    const repoLive = window.GitpaneLiveIndicator?.(repo);
    if (repoLive) add(tail, repoLive.className, repoLive.glyph, repoLive.title);
    else if (repo.live) add(tail, 'live', '◉', 'Live session');
    if (!repo.statusUnavailable) {
      addGitStatus(add, tail, repo);
      if (info.count || (info.unknown && repo.dirty)) {
        const value = info.unknown ? '?' : `${info.count}${info.partial ? '+' : ''}`;
        add(tail, 'count', `${snapshot().separateChanges ? '' : isExpanded ? '▾' : '▸'}[${value}]`, countText(info));
      }
    }
    const graphButton = element('button', 'graph-action', '●');
    graphButton.type = 'button';
    graphButton.title = `Open commit graph for ${repo.name}`;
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
    const status = file.status === '!' ? (reasons || attentionHelp) : statusHelp(file.status);
    add(row, statusClass(file.status), file.status || ' ', status);
    if (file.submodule) {
      const tag = element('span', 'submodule-tag');
      tag.title = reasons || 'Submodule';
      add(tag, 'submodule-bracket', parts.length ? '[sub: ' : '[submodule]');
      parts.forEach((part, index) => {
        if (index) add(tag, 'submodule-bracket', ' ');
        add(tag, part[1], part[0], part[3]);
      });
      if (parts.length) add(tag, 'submodule-bracket', ']');
      row.appendChild(tag);
    }
    add(row, `file-path${file.submodule ? ' submodule-path' : ''}`, file.path || file.name,
      [file.path || file.name, status, file.status !== '!' && reasons].filter(Boolean).join('\n'));
    if (file.directory) add(row, 'muted', 'directory', 'Untracked directory');
    else row.appendChild(menuButton(`Actions for ${file.path || file.name}`, 'file', file.id));
    return row;
  }

  function worktreeRow(ctx, worktree, info) {
    const { document, window, element, add, addGitStatus, submodulesExpanded, toggleSubmodules, postMessage } = ctx;
    const row = element('div', `row worktree-row${worktree.external ? ' external-worktree-row' : ''}`);
    const markers = element('span', 'worktree-markers');
    add(markers, 'subtree', '⎇', 'Linked worktree. An additional checkout of the same repository.');
    add(markers, 'dirty', worktree.dirty ? '*' : '\u00a0', worktree.dirty ? 'Worktree has uncommitted changes' : undefined);
    row.appendChild(markers);
    if (worktree.external) {
      add(row, 'name worktree', worktree.branch || worktree.name || 'unknown branch',
        [worktree.path || worktree.name, worktree.branch].filter(Boolean).join('\n'));
    } else {
      add(row, 'name', worktree.name || '', worktree.path || worktree.name);
      add(row, 'worktree branch', worktree.branch || 'unknown branch', worktree.branch);
    }
    const tail = element('span', 'tail');
    tail.tabIndex = 0; tail.setAttribute('aria-label', 'Status indicators and actions');
    if (worktree.submodules?.length) tail.appendChild(window.GitpaneSubmoduleToggle(document, worktree,
      submodulesExpanded(worktree), () => toggleSubmodules(`worktree:${worktree.id}`, worktree)));
    if (worktree.statusUnavailable) add(tail, 'behind', '!', worktree.statusError || 'Worktree status unavailable');
    const wtLive = window.GitpaneLiveIndicator?.(worktree);
    if (wtLive) add(tail, wtLive.className, wtLive.glyph, wtLive.title);
    else if (worktree.live) add(tail, 'live', '◉', 'Live session');
    if (worktree.boundTaskId) add(tail, 'task-badge', `${worktree.taskGlyph || '◐'} ${worktree.boundTaskId}`, `Bound task: ${worktree.boundTaskId}`);
    addGitStatus(add, tail, worktree);
    if (info.count || info.unknown) {
      const title = (info.unknown && {
        idle: 'Changes have not been loaded',
        loading: 'Loading worktree changes',
        error: 'Could not load worktree changes',
      }[info.state]) || countText(info);
      add(tail, 'count', `[${info.unknown ? '?' : `${info.count}${info.partial ? '+' : ''}`}]`, title);
    } else if (!worktree.external && !worktree.changesPage && worktree.fileCount > 0) {
      add(tail, 'count', `[${worktree.fileCount}]`, `${worktree.fileCount} changed ${worktree.fileCount === 1 ? 'file' : 'files'}`);
    }
    if (worktree.available && !worktree.external) {
      const graph = element('button', 'graph-action', '●');
      graph.type = 'button';
      graph.title = `Open commit graph for ${worktree.name || worktree.branch}`;
      graph.setAttribute('aria-label', graph.title);
      graph.addEventListener('click', event => {
        event.stopPropagation();
        postMessage({ type: 'openWorktreeGraph', id: worktree.id });
      });
      tail.appendChild(graph);
    } else if (worktree.external && !worktree.available && worktree.inspectable !== false) {
      const button = element('button', 'menu-action', '↗');
      button.type = 'button';
      button.title = 'Inspect worktree changes';
      button.setAttribute('aria-label', button.title);
      button.addEventListener('click', event => {
        event.stopPropagation();
        postMessage({ type: 'action', action: 'inspectExternalWorktree', id: worktree.id });
      });
      tail.appendChild(button);
    } else if (!worktree.available && !worktree.statusUnavailable) add(tail, 'behind', '!', 'Worktree repository unavailable');
    row.appendChild(tail);
    if (worktree.details) row.appendChild(window.GitpaneWorktreeDetails.line(document, worktree.details));
    return row;
  }

  window.GitpaneRows = { fileCount, changeCountLowerBound, summaryCountInfo, countInfo, countText, repoRow, fileRow, worktreeRow };
})();
