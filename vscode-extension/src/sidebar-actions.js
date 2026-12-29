'use strict';

const path = require('node:path');
const { t } = require('./i18n');

const FILE_ACTIONS = new Set(['open', 'resolveConflict', 'openFile', 'reveal', 'copy', 'stage', 'unstage', 'discard', 'pinSubmodule', 'inspectSubmodule']);
const REPO_ACTIONS = new Set(['refreshRepo', 'createWorktree', 'removeWorkspaceWorktree', 'browseSubmodules', 'hideRepository', 'removeWorkspaceRepository', 'unpinSubmodule', 'reviewBranch', 'compareRepository', 'github', 'tasks', 'session', 'openTerminal', 'openLauncher', 'syncSubmodules', 'updateSubmodules', 'pullSubmodules', 'pullWithSubmodules', 'revealRepo', 'copyRepo', 'push', 'pull', 'pull_rebase']);
const WORKTREE_ACTIONS = new Set(['refreshWorktree', 'removeWorktree', 'pruneWorktree', 'openWorktreeGraph', 'compareWorktree', 'reviewWorktree', 'worktreeRepositoryActions', 'browseWorktreeSubmodules', 'hideWorktree', 'openExternalWorktree', 'inspectExternalWorktree']);

function fingerprint(item, kind) {
  if (!item || typeof item.repoPath !== 'string' || !path.isAbsolute(item.repoPath)) return undefined;
  const fields = [item.repoPath, item.commonDir, item.repoIdentity];
  if (kind === 'repo') fields.push(item.branch, item.head, item.worktreeRemoval, !!item.pinned, !!item.added, !!item.refreshOnly);
  if (kind === 'file') fields.push(item.path, item.group, item.status, !!item.external, !!item.isSubmodule, item.recordSignature);
  if (kind === 'worktree') fields.push(item.path, item.branch, !!item.available, !!item.external, item.externalIdentity, item.inspectable !== false, !!item.prunable, item.childRepoKey, item.childRepoId, item.childRepoIdentity);
  return JSON.stringify(fields);
}

function validFile(item) {
  if (!item || typeof item.path !== 'string' || !item.path || path.isAbsolute(item.path)) return false;
  const parts = item.path.split(process.platform === 'win32' ? /[\\/]/ : /\//);
  return !parts.some(part => part === '..' || part === '.' || part === '');
}

function fileOptions(item) {
  if (!validFile(item)) return [];
  const compare = { label: item.group === 'merge' ? t('menu.compare_sides') : t('menu.open_changes'), action: 'open' };
  if (item.external) return [compare, { label: t('menu.copy_path'), action: 'copy' }];
  const choices = [
    ...(item.group === 'merge' && !item.isSubmodule ? [{ label: t('menu.resolve_conflict'), action: 'resolveConflict' }] : []),
    compare,
    { label: t('menu.open_file'), action: 'openFile' },
    { label: t('menu.reveal'), action: 'reveal' },
    { label: t('menu.copy_path'), action: 'copy' }
  ];
  if (item.isSubmodule) return [...choices, { label: t('menu.inspect_submodule'), action: 'inspectSubmodule' }, { label: t('menu.pin_submodule'), action: 'pinSubmodule' }];
  if (item.group === 'index') choices.push({ label: t('menu.unstage'), action: 'unstage' });
  if (['working', 'untracked', 'merge'].includes(item.group)) choices.push({ label: t('menu.stage'), action: 'stage' });
  if (['index', 'working', 'untracked'].includes(item.group)) choices.push({
    label: item.group === 'untracked' ? t('menu.delete_untracked') : t('menu.discard_changes'), action: 'discard'
  });
  return choices;
}

function menuOptions(kind, item) {
  if (kind === 'file') return fileOptions(item);
  if (kind === 'repo' && item.refreshOnly) return [{ label: t('menu.refresh'), action: 'refreshRepo' }];
  if (kind === 'repo') return [
    { label: t('menu.refresh'), action: 'refreshRepo' }, { label: t('menu.create_worktree'), action: 'createWorktree' },
    { label: t('menu.pin_submodule_browse'), action: 'browseSubmodules' }, { label: t('menu.hide'), action: 'hideRepository' },
    ...(item.added ? [{ label: t('menu.stop_restoring'), action: 'removeWorkspaceRepository' }] : []),
    ...(item.worktreeRemoval ? [{ label: t('menu.remove_worktree'), action: 'removeWorkspaceWorktree' }] : []),
    ...(item.pinned ? [{ label: t('menu.unpin_submodule'), action: 'unpinSubmodule' }] : []),
    { label: t('menu.review_branch'), action: 'reviewBranch' }, { label: t('menu.compare_revisions'), action: 'compareRepository' },
    { label: t('menu.github'), action: 'github' },
    { label: t('menu.tasks'), action: 'tasks' },
    { label: t('menu.sessions'), action: 'session' }, { label: t('menu.open_terminal'), action: 'openTerminal' },
    { label: t('menu.launchers'), action: 'openLauncher' }, { label: t('menu.sync_submodules'), action: 'syncSubmodules' },
    { label: t('menu.update_submodules'), action: 'updateSubmodules' }, { label: t('menu.pull_submodules'), action: 'pullSubmodules' },
    { label: t('menu.pull_with_submodules'), action: 'pullWithSubmodules' }, { label: t('menu.reveal'), action: 'revealRepo' },
    { label: t('menu.copy_path'), action: 'copyRepo' }, { label: t('menu.push'), action: 'push' }, { label: t('menu.pull'), action: 'pull' },
    { label: t('menu.pull_rebase'), action: 'pull_rebase' }
  ];
  if (kind === 'worktree' && item.external) {
    if (item.inspectable === false) return [
      ...(item.prunable ? [{ label: t('menu.prune_worktree'), action: 'pruneWorktree' }] : []),
      { label: t('menu.refresh'), action: 'refreshWorktree' }
    ];
    return [
      { label: t('menu.inspect_changes'), action: 'inspectExternalWorktree' },
      { label: t('menu.compare_revisions'), action: 'compareWorktree' },
      { label: t('menu.open_new_window'), action: 'openExternalWorktree' }
    ];
  }
  if (kind === 'worktree') return [
    { label: t('menu.refresh'), action: 'refreshWorktree' }, { label: t('menu.hide'), action: 'hideWorktree' },
    ...(item.available ? [{ label: t('menu.open_graph'), action: 'openWorktreeGraph' }, { label: t('menu.compare_revisions'), action: 'compareWorktree' },
      { label: t('menu.review_branch'), action: 'reviewWorktree' },
      { label: t('menu.pin_submodule_browse'), action: 'browseWorktreeSubmodules' }, { label: t('menu.repository_actions'), action: 'worktreeRepositoryActions' }] : []),
    { label: t('menu.remove_worktree'), action: 'removeWorktree' }
  ];
  return [];
}

class SidebarActions {
  constructor(options) {
    this.vscode = options.vscode;
    this.mutations = options.mutations;
    this.resolveRepository = options.resolveRepository;
    this.resolveChange = options.resolveChange;
    this.waitForChange = options.waitForChange;
    this.resolveWorktree = options.resolveWorktree;
    this.refresh = options.refresh;
    this.refreshRepository = options.refreshRepository;
    this.onWorktreeCreated = options.onWorktreeCreated;
    this.captureWorktreeReveal = options.captureWorktreeReveal;
    this.reviewBranch = options.reviewBranch;
    this.compareRepository = options.compareRepository;
    this.compareWorktree = options.compareWorktree;
    this.openGithub = options.openGithub;
    this.openTasks = options.openTasks;
    this.openSession = options.openSession;
    this.openTerminal = options.openTerminal;
    this.openLauncher = options.openLauncher;
    this.openWorktreeGraph = options.openWorktreeGraph;
    this.reviewWorktree = options.reviewWorktree;
    this.pinSubmodule = options.pinSubmodule;
    this.inspectSubmodule = options.inspectSubmodule;
    this.browseSubmodules = options.browseSubmodules;
    this.hideRepository = options.hideRepository;
    this.removeWorkspaceRepository = options.removeWorkspaceRepository;
    this.unpinSubmodule = options.unpinSubmodule;
    this.previewFileAction = options.previewFileAction;
    this.previewWorktreeRemoval = options.previewWorktreeRemoval;
    this.holdWorktree = options.holdWorktree;
    this.planWorktree = options.planWorktree;
    this.validateExternalWorktree = options.validateExternalWorktree;
    this.inspectExternalWorktree = options.inspectExternalWorktree;
    this.revalidateChange = options.revalidateChange;
    this.validateChangePath = options.validateChangePath;
    this.pendingFileMenu = undefined;
    this.fileMenuGeneration = 0;
    this.rowMenuGeneration = 0;
    this.pendingRowMenu = undefined;
  }

  resolve(kind, id) {
    if (typeof id !== 'string') return undefined;
    if (kind === 'repo') return this.resolveRepository(id);
    if (kind === 'file') return this.resolveChange(id);
    if (kind === 'worktree') return this.resolveWorktree(id);
    return undefined;
  }

  current(kind, id, expected) {
    return !!expected && fingerprint(this.resolve(kind, id), kind) === expected;
  }

  async fileMenu(id, guard = () => true) {
    const generation = ++this.fileMenuGeneration;
    this.pendingFileMenu = undefined;
    if (!guard() || (this.waitForChange && !await this.waitForChange(id)) || !guard() || generation !== this.fileMenuGeneration) return undefined;
    const item = this.resolve('file', id);
    const expected = fingerprint(item, 'file');
    const choices = fileOptions(item);
    if (!expected || !choices.length) return undefined;
    const token = require('node:crypto').randomUUID();
    this.pendingFileMenu = { id, expected, token, guard, choices };
    return { token, choices };
  }

  async fileMenuAction(id, token, action, guard = () => true) {
    this.fileMenuGeneration++;
    const pending = this.pendingFileMenu;
    this.pendingFileMenu = undefined;
    if (!pending || pending.id !== id || pending.token !== token || !pending.guard() || !guard() ||
        !pending.choices.some(choice => choice.action === action) || !this.current('file', id, pending.expected)) return;
    await this.handle({ type: 'action', id, action }, pending.expected, () => pending.guard() && guard());
  }

  async rowMenu(kind, id, guard = () => true) {
    const generation = ++this.rowMenuGeneration;
    this.pendingRowMenu = undefined;
    if (!['repo', 'worktree'].includes(kind) || !guard()) return undefined;
    const item = this.resolve(kind, id);
    const expected = fingerprint(item, kind);
    if (!expected || generation !== this.rowMenuGeneration) return undefined;
    let choices = menuOptions(kind, item);
    let child;
    if (kind === 'worktree' && item.available && typeof item.childRepoId === 'string') {
      child = { id: item.childRepoId, expected: fingerprint(this.resolve('repo', item.childRepoId), 'repo') };
      if (child.expected) choices = choices.flatMap(choice => choice.action === 'worktreeRepositoryActions' ?
        menuOptions('repo', this.resolve('repo', child.id)).filter(option => option.action !== 'compareRepository')
          .map(option => ({ label: t('menu.repository_prefixed', { label: option.label }), action: `repo:${option.action}` })) : [choice]);
    }
    if (kind === 'worktree' && !child?.expected) choices = choices.filter(choice => choice.action !== 'worktreeRepositoryActions');
    if (!choices.length) return undefined;
    const token = require('node:crypto').randomUUID();
    this.pendingRowMenu = { kind, id, expected, token, guard, choices, child };
    return { token, choices };
  }

  async rowMenuAction(kind, id, token, action, guard = () => true) {
    this.rowMenuGeneration++;
    const pending = this.pendingRowMenu;
    this.pendingRowMenu = undefined;
    if (!pending || pending.kind !== kind || pending.id !== id || pending.token !== token ||
        !pending.guard() || !guard() || !pending.choices.some(choice => choice.action === action) ||
        !this.current(kind, id, pending.expected)) return;
    if (action.startsWith('repo:')) {
      if (!pending.child || !this.current('repo', pending.child.id, pending.child.expected)) return;
      await this.handle({ type: 'action', id: pending.child.id, action: action.slice(5) }, pending.child.expected,
        () => pending.guard() && guard() && this.current(kind, id, pending.expected));
    } else await this.handle({ type: 'action', id, action }, pending.expected, () => pending.guard() && guard());
  }

  async showMenu(kind, id, guard = () => true, nested = false) {
    try {
      if (!guard() || (kind === 'file' && this.waitForChange && !await this.waitForChange(id)) || !guard()) return;
      const item = this.resolve(kind, id);
      const expected = fingerprint(item, kind);
      if (!expected) return;
      const choices = menuOptions(kind, item).filter(choice => !nested || choice.action !== 'compareRepository');
      if (!choices.length) return;
      const selected = await this.vscode.window.showQuickPick(choices, { placeHolder: t('menu.choose_action') });
      if (selected && kind === 'file' && this.waitForChange && !await this.waitForChange(id)) return;
      if (!selected || !choices.includes(selected) || !guard() || !this.current(kind, id, expected)) return;
      await this.handle({ type: 'action', action: selected.action, id }, expected, guard);
    } catch (error) {
      await this.report(error);
    }
  }

  async report(error) {
    const message = error?.message || String(error);
    await this.vscode.window.showErrorMessage(error?.code === 'outcome_unknown'
      ? t('mutation.outcome_unknown', { message }) : t('mutation.failed', { message }));
  }

  async handle(message, expected, guard = () => true) {
    const action = message?.action;
    const kind = FILE_ACTIONS.has(action) ? 'file' : REPO_ACTIONS.has(action) ? 'repo' : WORKTREE_ACTIONS.has(action) ? 'worktree' : undefined;
    if (message?.type !== 'action' || !kind || typeof message.id !== 'string') return;
    try {
      if (kind === 'file' && this.waitForChange && !await this.waitForChange(message.id)) return;
      const item = this.resolve(kind, message.id);
      const original = fingerprint(item, kind);
      if (!original || (expected && original !== expected) || !guard()) return;
      const externalComparison = kind === 'worktree' && item.external && action === 'compareWorktree';
      const stableExternal = externalComparison ? fingerprint({ ...item, available: false }, kind) : undefined;
      const current = () => {
        if (!guard()) return false;
        if (!externalComparison) return this.current(kind, message.id, original);
        const latest = this.resolve(kind, message.id);
        return !!latest && fingerprint({ ...latest, available: false }, kind) === stableExternal;
      };
      if (item.refreshOnly && action !== 'refreshRepo') return;
      if (kind === 'file' && !fileOptions(item).some(choice => choice.action === action)) return;
      if (kind === 'file' && action !== 'open' && this.revalidateChange) {
        if (!await this.revalidateChange(message.id) ||
            (this.waitForChange && !await this.waitForChange(message.id)) || !current()) return;
        if (this.validateChangePath) this.validateChangePath(item);
      }
      if (kind === 'worktree' && item.external && !['openExternalWorktree', 'inspectExternalWorktree', 'compareWorktree', 'pruneWorktree', 'refreshWorktree'].includes(action)) return;
      if (kind === 'worktree' && item.external && item.inspectable === false && ['openExternalWorktree', 'inspectExternalWorktree', 'compareWorktree'].includes(action)) return;
      if (action === 'inspectExternalWorktree') {
        if (item.external && this.inspectExternalWorktree) await this.inspectExternalWorktree(message.id, current);
        return;
      }
      if (action === 'openExternalWorktree') {
        if (!item.external || !/^[a-f0-9]{64}$/.test(item.repoIdentity || '') ||
            !/^[a-f0-9]{64}$/.test(item.externalIdentity || '') || typeof this.validateExternalWorktree !== 'function') return;
        const result = await this.validateExternalWorktree(item.repoPath, item.path, item.repoIdentity, item.externalIdentity);
        if (!current()) return;
        if (!result || typeof result.path !== 'string' || !path.isAbsolute(result.path)) throw new Error('Gitpane returned an invalid worktree path.');
        await this.vscode.commands.executeCommand('vscode.openFolder', this.vscode.Uri.file(result.path), { forceNewWindow: true });
        return;
      }
      if (kind === 'worktree' && !externalComparison && !['removeWorktree', 'hideWorktree', 'refreshWorktree', 'pruneWorktree'].includes(action) && !item.available) return;
      if (action === 'refreshRepo' || action === 'refreshWorktree') {
        if (this.refreshRepository) await this.refreshRepository(message.id, kind, current);
        return;
      }
      if (action === 'worktreeRepositoryActions') {
        if (typeof item.childRepoId === 'string') await this.showMenu('repo', item.childRepoId, current, true);
        return;
      }
      if (action === 'openWorktreeGraph') {
        if (this.openWorktreeGraph) await this.openWorktreeGraph(message.id, current);
        return;
      }
      if (action === 'compareRepository' || action === 'compareWorktree') {
        const compare = action === 'compareRepository' ? this.compareRepository : this.compareWorktree;
        if (compare) await compare(message.id, current);
        return;
      }
      if (action === 'reviewWorktree') {
        if (this.reviewWorktree) await this.reviewWorktree(message.id, current);
        return;
      }
      if (action === 'open') {
        await this.vscode.commands.executeCommand('gitpane.openChange', item.node, current);
        return;
      }
      if (action === 'resolveConflict') {
        const stat = await this.vscode.workspace.fs.stat(item.uri);
        if (!current()) return;
        if (stat.type !== this.vscode.FileType.File) throw new Error(t('mutation.merge_editor_regular'));
        await this.vscode.commands.executeCommand('git.openMergeEditor', item.uri);
        return;
      }
      if (action === 'pinSubmodule') {
        if (this.pinSubmodule) await this.pinSubmodule(message.id, current);
        return;
      }
      if (action === 'inspectSubmodule') {
        if (this.inspectSubmodule) await this.inspectSubmodule(message.id, current);
        return;
      }
      if (action === 'browseSubmodules' || action === 'browseWorktreeSubmodules') {
        if (this.browseSubmodules) await this.browseSubmodules(message.id, kind, current, item);
        return;
      }
      if (action === 'hideRepository' || action === 'hideWorktree') {
        if (this.hideRepository) await this.hideRepository(item, kind, current);
        return;
      }
      if (action === 'removeWorkspaceRepository') {
        if (item.added && this.removeWorkspaceRepository) await this.removeWorkspaceRepository(message.id, current);
        return;
      }
      if (action === 'unpinSubmodule') {
        if (item.pinned && this.unpinSubmodule) await this.unpinSubmodule(message.id, current);
        return;
      }
      if (action === 'openFile') {
        try { await this.vscode.workspace.fs.stat(item.uri); }
        catch (error) { throw new Error(t('mutation.file_unavailable', { message: error.message })); }
        if (!current()) return;
        await this.vscode.commands.executeCommand('vscode.open', item.uri);
        return;
      }
      if (action === 'reveal') {
        await this.vscode.commands.executeCommand('revealInExplorer', item.uri);
        return;
      }
      if (action === 'copy') {
        await this.vscode.env.clipboard.writeText(path.join(item.repoPath, item.path));
        return;
      }
      if (action === 'reviewBranch') {
        if (this.reviewBranch) await this.reviewBranch(message.id, current);
        return;
      }
      if (action === 'github') {
        if (this.openGithub) await this.openGithub(message.id, current);
        return;
      }
      if (action === 'tasks') {
        if (this.openTasks) await this.openTasks(message.id, current);
        return;
      }
      if (action === 'session') {
        if (this.openSession) await this.openSession(message.id, current);
        return;
      }
      if (action === 'openTerminal') {
        if (this.openTerminal) await this.openTerminal(message.id, current);
        return;
      }
      if (action === 'openLauncher') {
        if (this.openLauncher) await this.openLauncher(message.id, current);
        return;
      }
      if (action === 'revealRepo') {
        await this.vscode.commands.executeCommand('revealInExplorer', this.vscode.Uri.file(item.repoPath));
        return;
      }
      if (action === 'copyRepo') {
        await this.vscode.env.clipboard.writeText(item.repoPath);
        return;
      }
      let method;
      let params;
      let lockKey = item.commonDir;
      if (kind === 'file') {
        let operation = action;
        let token;
        if (action === 'discard') {
          operation = item.group === 'untracked' ? 'delete_untracked' : 'discard';
          if (typeof this.previewFileAction !== 'function') throw new Error(t('mutation.confirmation_unavailable'));
          const preview = await this.previewFileAction(item.repoPath, item.path, operation);
          if (!preview || typeof preview.token !== 'string' || !/^[a-f0-9]{64}$/.test(preview.token)) {
            throw new Error('Gitpane returned an invalid file confirmation.');
          }
          if (!current()) return;
          token = preview.token;
          const detail = operation === 'delete_untracked'
            ? t('mutation.delete_confirm', { path: item.path })
            : t('mutation.discard_confirm', { path: item.path });
          const discard = t('mutation.discard_button');
          if (await this.vscode.window.showWarningMessage(detail, { modal: true }, discard) !== discard) return;
        }
        method = 'file_action';
        params = { repo: item.repoPath, path: item.path, operation,
          ...(token ? { expected_token: token } : {}) };
      } else if (action === 'pruneWorktree') {
        if (!item.external || item.inspectable !== false || !item.prunable ||
            typeof item.path !== 'string' || !path.isAbsolute(item.path) ||
            !/^[a-f0-9]{64}$/.test(item.repoIdentity || '')) return;
        const detail = t('worktree.prune_confirm', { path: item.path });
        const prune = t('worktree.prune_button');
        if (await this.vscode.window.showWarningMessage(detail, { modal: true }, prune) !== prune) return;
        method = 'worktree_prune';
        params = { repo: item.repoPath, path: item.path, expected_repo_identity: item.repoIdentity };
        lockKey = item.commonDir;
      } else if (action === 'removeWorkspaceWorktree' || action === 'removeWorktree') {
        const target = action === 'removeWorkspaceWorktree' ? item.worktreeRemoval : item;
        if (!target || typeof target.path !== 'string' || !path.isAbsolute(target.path)) return;
        if (typeof this.previewWorktreeRemoval !== 'function') throw new Error(t('worktree.removal_unavailable'));
        let preview;
        try { preview = await this.previewWorktreeRemoval(target.repoPath, target.path); }
        catch (error) { if (!current()) return; throw error; }
        if (!current()) return;
        if (!preview || typeof preview.repo_identity !== 'string' || !/^[a-f0-9]{64}$/.test(preview.repo_identity) ||
          typeof preview.worktree_identity !== 'string' || !/^[a-f0-9]{64}$/.test(preview.worktree_identity)) {
          throw new Error('Gitpane returned an invalid worktree confirmation. Update the backend and try again.');
        }
        if (target.selfRemoval && (preview.self_removal !== true || preview.repo_identity !== target.repoIdentity ||
            preview.worktree_identity !== target.repoIdentity)) {
          throw new Error(t('worktree.linked_changed'));
        }
        const detail = target.workspaceFolder
          ? t('worktree.remove_workspace_confirm', { path: target.path })
          : t('worktree.remove_confirm', { path: target.path });
        const remove = t('worktree.remove_button');
        if (await this.vscode.window.showWarningMessage(detail, { modal: true }, remove) !== remove) return;
        method = 'worktree_remove';
        params = { repo: target.repoPath, path: target.path, expected_repo_identity: preview.repo_identity,
          expected_worktree_identity: preview.worktree_identity };
        lockKey = target.commonDir;
      } else if (kind === 'repo' && action !== 'createWorktree') {
        const submodules = ['syncSubmodules', 'updateSubmodules', 'pullSubmodules', 'pullWithSubmodules'].includes(action);
        method = submodules ? 'submodule_action' : 'repo_sync';
        if (typeof item.head !== 'string' || !/^[a-f0-9]{40,64}$/i.test(item.head)) {
          throw new Error(t('mutation.no_head'));
        }
        const submoduleOperations = { syncSubmodules: 'sync', updateSubmodules: 'update', pullSubmodules: 'pull_latest', pullWithSubmodules: 'pull_with_submodules' };
        params = { repo: item.repoPath, operation: submodules ? submoduleOperations[action] : action,
          expected_branch: item.branch ?? null, expected_head: item.head };
      } else if (action === 'createWorktree') {
        const branch = await this.vscode.window.showInputBox({ prompt: t('worktree.branch_prompt') });
        if (!branch || !current()) return;
        if (typeof this.planWorktree !== 'function') throw new Error(t('worktree.planning_unavailable'));
        let plan;
        try { plan = await this.planWorktree(item.repoPath, branch); }
        catch (error) {
          if (!current()) return;
          if (error?.code === 'invalid_request' && error.message === 'unknown bridge method') {
            throw new Error(t('worktree.planning_unsupported'));
          }
          throw error;
        }
        if (!current()) return;
        if (!plan || typeof plan.path !== 'string' || !path.isAbsolute(plan.path) || plan.path.includes('\0') ||
          !(plan.problem === null || (typeof plan.problem === 'string' && plan.problem.length > 0))) {
          throw new Error('Gitpane returned an invalid worktree plan.');
        }
        const validateTarget = value => {
          if (!path.isAbsolute(value)) return t('worktree.absolute_path_required');
          if (plan.problem && value === plan.path) return plan.problem;
          return undefined;
        };
        const target = await this.vscode.window.showInputBox({
          prompt: plan.problem ? t('worktree.path_problem_prompt', { problem: plan.problem }) :
            t('worktree.path_prompt'),
          value: plan.path,
          validateInput: validateTarget
        });
        if (!target) return;
        if (!current()) return;
        const targetProblem = validateTarget(target);
        if (targetProblem) throw new Error(targetProblem);
        method = 'worktree_create';
        params = { repo: item.repoPath, branch, path: target };
      } else return;
      if (!current()) return;
      const reveal = method === 'worktree_create' ? this.captureWorktreeReveal?.(message.id) : undefined;
      let actionError;
      // Nothing may keep reading a worktree while it is being removed.
      const release = method === 'worktree_remove' ? this.holdWorktree?.(params.path) : undefined;
      try {
        const result = await this.mutations.execute(method, params, {
          lockKey,
          validateTarget: current
        });
        if (method === 'submodule_action') {
          if (!result || !Array.isArray(result.completed) || !Array.isArray(result.skipped) ||
            result.completed.length > 128 || result.skipped.length > 128 ||
            ![...result.completed, ...result.skipped].every(value => typeof value === 'string')) {
            throw new Error('Gitpane returned an invalid submodule result.');
          }
          if (params.operation === 'pull_with_submodules' && result.parent_pulled !== true) throw new Error('Gitpane returned an invalid parent pull result.');
          const count = { count: result.completed.length };
          const summary = params.operation === 'sync' ? t('submodule.result_synced', count) :
            params.operation === 'pull_latest' ? t('submodule.result_pulled', count) :
              params.operation === 'update' ? t('submodule.result_updated', count) : t('submodule.result_parent_updated', count);
          await this.vscode.window.showInformationMessage(result.skipped.length
            ? t('submodule.result_skipped', { result: summary, names: result.skipped.join(t('view.list_separator')) }) : summary);
        }
        if (method === 'worktree_create' && this.onWorktreeCreated) {
          await this.onWorktreeCreated(params.path, reveal);
        }
      } catch (error) {
        if (method === 'worktree_prune' && error?.code === 'invalid_request' &&
            ['unknown bridge method', 'expected a mutation request'].includes(error.message)) {
          actionError = new Error(t('worktree.prune_unsupported'));
        } else {
          actionError = error;
        }
      }
      try {
        await this.refresh();
      } catch (error) {
        if (!actionError) throw error;
      } finally { await release?.(); }
      if (actionError) throw actionError;
    } catch (error) {
      await this.report(error);
    }
  }
}

module.exports = { SidebarActions };
