'use strict';

window.GitpaneStatusClass = status =>
  ({ M: 'modified', A: 'added', D: 'deleted', R: 'renamed', '?': 'untracked', C: 'conflicted', '!': 'behind' })[status] || 'muted';

window.GitpaneStatusHelp = status => {
  const { t } = window.GitpaneI18n;
  return ({
    M: () => t('view.status_help.modified'),
    A: () => t('view.status_help.added'),
    D: () => t('view.status_help.deleted'),
    R: () => t('view.status_help.renamed'),
    '?': () => t('view.status_help.untracked'),
    C: () => t('view.status_help.conflict'),
    '!': () => t('view.status_help.attention'),
  }[status] || (() => t('view.status_help.changed')))();
};

window.GitpaneAttentionHelp = () => {
  const { t } = window.GitpaneI18n;
  return t('view.attention_help');
};

window.GitpaneGroupHelp = group => {
  const { t } = window.GitpaneI18n;
  return {
    merge: () => t('view.group_help.merge'),
    index: () => t('view.group_help.index'),
    working: () => t('view.group_help.working'),
    untracked: () => t('view.group_help.untracked'),
    attention: window.GitpaneAttentionHelp,
  }[group]?.();
};

const lagLabel = (lag, target) => lag?.behind > 0 ? target(lag.behind, { branch: lag.branch }) : '';

const branchLags = owner => {
  const { tn } = window.GitpaneI18n;
  return [
    [owner.defaultBranchLag, (count, params) => tn('view.lag.default_branch', count, params)],
    [owner.baseBranchLag, (count, params) => tn('view.lag.worktree_base', count, params)],
  ];
};
window.GitpaneBranchLagLabels = owner => branchLags(owner).map(([lag, target]) => lagLabel(lag, target));

window.GitpaneAddGitStatus = (add, tail, owner) => {
  const { t, tn } = window.GitpaneI18n;
  if (owner.ahead > 0) add(tail, 'ahead', `↑${owner.ahead}`, tn('view.upstream.ahead', owner.ahead));
  if (owner.behind > 0) add(tail, 'behind', `↓${owner.behind}`, tn('view.upstream.behind', owner.behind));
  for (const [lag, target] of branchLags(owner)) {
    const label = lagLabel(lag, target);
    if (label) add(tail, 'behind', `↓${lag.behind} ${lag.short_branch || lag.branch}`, label);
  }
  if (owner.hasDirtySubmodules) add(tail, 'dirty-submodule', '◈', t('view.dirty_submodules_help'));
  if (owner.hasUnpushedSubmodules) add(tail, 'unpushed-submodule', '⇡', `${window.GitpaneAttentionHelp()}\n${t('view.attention_details')}`);
};

window.GitpaneLiveIndicator = owner => {
  if (!owner?.live) return undefined;
  const { t } = window.GitpaneI18n;
  const status = owner.sessionStatus;
  const spec = {
    blocked: { glyph: '▲', className: 'live live-blocked', stateLabel: t('view.live.blocked') },
    error: { glyph: '✕', className: 'live live-error', stateLabel: t('view.live.error') },
    working: { glyph: '◐', className: 'live live-working', stateLabel: t('view.live.working') },
    done: { glyph: '✓', className: 'live live-done', stateLabel: t('view.live.done') },
  }[status?.state] || { glyph: '◉', className: 'live', stateLabel: t('view.state.live_session') };
  const details = [status?.app, status?.state ? spec.stateLabel : undefined, status?.message].filter(Boolean);
  const title = details.length ? details.join(' · ') : t('view.live.title');
  const aria = status?.state ? t('view.live.aria_state', { state: spec.stateLabel }) : t('view.state.live_session');
  return { ...spec, title, aria };
};

window.GitpaneRepositoryLabel = (repo, count) => {
  const { t, tn } = window.GitpaneI18n;
  const details = [repo.name, repo.submodule ? t('view.state.submodule') : '', repo.worktree ? t('view.state.worktree') : '', repo.branch || t('view.state.unknown_branch'),
    repo.statusUnavailable ? t('view.state.status_unavailable') : repo.dirty ? t('view.state.has_changes') : t('view.state.clean'),
    repo.statusUnavailable ? '' : count];
  if (!repo.statusUnavailable) {
    if (repo.stashCount > 0) details.push(tn('view.count.stashes', repo.stashCount));
    if (repo.worktreeCount > 0) details.push(tn('view.count.worktrees', repo.worktreeCount));
    if (repo.ahead > 0) details.push(t('view.state.ahead', { count: repo.ahead }));
    if (repo.behind > 0) details.push(t('view.state.behind', { count: repo.behind }));
    details.push(...window.GitpaneBranchLagLabels(repo));
    if (repo.hasDirtySubmodules) details.push(t('view.state.dirty_submodules'));
    if (repo.hasUnpushedSubmodules) details.push(t('view.state.submodules_attention'));
  }
  const liveBadge = window.GitpaneLiveIndicator(repo);
  if (liveBadge) details.push(liveBadge.aria);
  if (repo.pinned) details.push(t('view.state.pinned'));
  return details.filter(Boolean).join(t('view.list_separator'));
};

window.GitpaneSubmoduleParts = file => {
  if (!file.submodule || !file.submoduleDetails) return [];
  const { t, tn } = window.GitpaneI18n;
  const info = file.submoduleDetails;
  const parts = [];
  const state = {
    modified: () => [t('view.submodule.tag_commit'), t('view.submodule.commit_changed'), t('view.submodule.commit_changed_help')],
    uninitialized: () => [t('view.submodule.tag_uninitialized'), t('view.submodule.uninitialized'), t('view.submodule.uninitialized_help')],
    dirty: () => [t('view.submodule.tag_dirty'), t('view.submodule.dirty'), t('view.submodule.dirty_help')],
  }[info.state]?.();
  if (state) parts.push([state[0], 'submodule-bracket', state[1], state[2]]);
  if (info.state === 'uninitialized') return parts;
  if (info.head) {
    const branch = info.head.detached ? t('view.submodule.tag_detached') : info.head.branch.replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, ' ');
    parts.push([`@${branch}`, 'submodule-branch', t('view.submodule.branch', { branch }),
      info.head.detached ? t('view.submodule.detached_help') : t('view.submodule.branch_help', { branch })]);
  }
  if (info.warn.pointer_unreachable) parts.push([t('view.submodule.tag_unreachable'), 'submodule-unreachable', t('view.submodule.unreachable'),
    t('view.submodule.unreachable_help')]);
  else {
    if (info.warn.unpushed_commits > 0) parts.push([`↑${info.warn.unpushed_commits}`, 'submodule-unpushed', t('view.submodule.unpushed', { count: info.warn.unpushed_commits }),
      tn('view.submodule.unpushed_help', info.warn.unpushed_commits)]);
    if (info.warn.needs_merge_to_default) parts.push([t('view.submodule.tag_needs_merge'), 'submodule-needs-merge', t('view.submodule.needs_merge'),
      t('view.submodule.needs_merge_help')]);
  }
  return parts;
};

window.GitpaneSubmoduleToggle = (document, owner, open, toggle) => {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'worktree submodule-action';
  button.textContent = `${open ? '▾' : '▸'}◈${owner.submodules.length}`;
  const { t, tn } = window.GitpaneI18n;
  button.title = open ? tn('view.submodule.collapse_all', owner.submodules.length) : tn('view.submodule.expand_all', owner.submodules.length);
  button.setAttribute('aria-label', open ? t('view.submodule.collapse_for', { name: owner.name }) : t('view.submodule.expand_for', { name: owner.name }));
  button.setAttribute('aria-expanded', String(open));
  button.addEventListener('click', event => { event.stopPropagation(); toggle(); });
  return button;
};
