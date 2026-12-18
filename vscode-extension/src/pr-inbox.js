'use strict';

const fs = require('node:fs/promises');
const path = require('node:path');
const { BridgeClient } = require('./bridge-client');

const INBOX_REFRESH_COOLDOWN_MS = 60_000;
const SELECT_DEBOUNCE_MS = 400;
const VALID_SCOPES = new Set(['off', 'selected', 'local', 'global']);

function text(value) {
  return value.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, '');
}

function label(value) {
  return text(value).replace(/[\r\n\t]/g, ' ').replace(/\$\(/g, '＄(').slice(0, 400);
}

function validOwner(value) {
  return typeof value === 'string' && value.length <= 39 &&
    /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/i.test(value);
}

function validRepo(value) {
  return typeof value === 'string' && value.length <= 100 && value !== '.' && value !== '..' &&
    !value.startsWith('-') && /^[a-z0-9_.-]+$/i.test(value);
}

function validRepositorySlug(value) {
  if (typeof value !== 'string') return false;
  const parts = value.split('/');
  return parts.length === 2 && validOwner(parts[0]) && validRepo(parts[1]);
}

function validNumber(value) { return Number.isSafeInteger(value) && value > 0; }

class PrInbox {
  constructor(options = {}) {
    this.vscode = options.vscode || require('vscode');
    this.tree = options.tree;
    this.backend = options.backend;
    this.provider = options.provider;
    this.worktreeDisplay = options.worktreeDisplay;
    this.workspaceViews = options.workspaceViews;
    this.realpath = options.realpath || fs.realpath;
    this.createClient = options.createClient || (executable => new BridgeClient(executable, { timeoutMs: 60000 }));
    this.now = options.now || (() => Date.now());
    this.cooldownMs = options.cooldownMs ?? INBOX_REFRESH_COOLDOWN_MS;
    this.debounceMs = options.debounceMs ?? SELECT_DEBOUNCE_MS;
    this.pollIntervalMs = options.pollIntervalMs ?? INBOX_REFRESH_COOLDOWN_MS;

    this.configuredScope = 'native';
    this.lastDisabled = false;
    this.reviewCache = new Map();
    this.knownRepoKeys = new Set();
    this.inFlight = undefined;
    this.pendingRefresh = undefined;
    this.debounceTimer = undefined;
    this.pollTimer = undefined;
    this.openGeneration = 0;
    this.clients = new Set();
    this.disposed = false;
    this.disposables = [];

    if (this.provider) this.provider.prInbox = this;
    if (this.workspaceViews) {
      this.workspaceViews.onSelectionChange = () => this.selectionChanged();
      this.workspaceViews.onVisibilityChange = () => this.visibilityChanged();
    }
    if (this.vscode.commands?.registerCommand) {
      this.disposables.push(this.vscode.commands.registerCommand('gitpane.openInbox', () => this.open()));
    }
    if (this.worktreeDisplay?.onDidChange) {
      this.disposables.push(this.worktreeDisplay.onDidChange(() => this.configChanged()));
    }
    if (this.tree?.onDidChangeTreeData) {
      this.disposables.push(this.tree.onDidChangeTreeData(() => this.repositoriesChanged()));
    }
    if (this.backend?.onDidChange) {
      this.disposables.push(this.backend.onDidChange(state => {
        if (state.livenessChanged) return;
        if (state.status === 'ready') {
          this.syncPollTimer();
          void this.refreshReviews(false);
        } else {
          this.stopPollTimer();
        }
      }));
    }
    this.syncContextAndBadge();
  }

  effectiveScope() {
    if (VALID_SCOPES.has(this.configuredScope)) return this.configuredScope;
    if (this.worktreeDisplay?.githubEnabled === false) return 'off';
    const nativeScope = this.worktreeDisplay?.githubInbox;
    return VALID_SCOPES.has(nativeScope) ? nativeScope : 'selected';
  }

  get enabled() { return this.effectiveScope() !== 'off'; }

  isVisible() {
    if (this.workspaceViews) return this.workspaceViews.visible === true;
    return this.provider?.view?.visible === true;
  }

  canPoll() {
    return !this.disposed && this.enabled && this.isVisible() &&
      typeof this.backend?.mutationSnapshot === 'function' &&
      typeof this.backend?.isCurrentMutation === 'function' &&
      this.backend.state?.status === 'ready';
  }

  configureView({ githubInbox }) {
    if (githubInbox === undefined) return;
    if (this.configuredScope === githubInbox) return;
    this.configuredScope = githubInbox;
    this.configChanged();
  }

  configChanged() {
    if (this.disposed) return;
    this.syncContextAndBadge();
    this.syncPollTimer();
    if (this.enabled) void this.refreshReviews(false);
    else this.clearDebounce();
  }

  visibilityChanged() {
    if (this.disposed) return;
    this.syncContextAndBadge();
    this.syncPollTimer();
    if (this.canPoll()) void this.refreshReviews(false);
    else this.clearDebounce();
  }

  selectionChanged() {
    if (this.disposed) return;
    this.syncContextAndBadge();
    if (this.effectiveScope() === 'selected' && this.canPoll()) {
      this.scheduleDebouncedRefresh();
    }
  }

  repositoriesChanged() {
    if (this.disposed) return;
    const repos = this.topLevelRepositories();
    const currentKeys = new Set(repos.map(repo => repo.rootUri.toString()));
    let membershipChanged = currentKeys.size !== this.knownRepoKeys.size;
    if (!membershipChanged) {
      for (const key of currentKeys) {
        if (!this.knownRepoKeys.has(key)) { membershipChanged = true; break; }
      }
    }
    if (membershipChanged) {
      for (const key of [...this.reviewCache.keys()]) {
        if (key.startsWith('repo:') && !currentKeys.has(key.slice(5))) this.reviewCache.delete(key);
      }
      this.reviewCache.delete('local');
      this.knownRepoKeys = currentKeys;
    }
    this.syncContextAndBadge();
    if (membershipChanged && this.canPoll()) this.scheduleDebouncedRefresh();
  }

  refreshNow() {
    if (this.disposed || !this.enabled) return;
    this.clearDebounce();
    void this.refreshReviews(true);
  }

  topLevelRepositories() {
    if (!this.tree) return [];
    const seen = new Set();
    const result = [];
    const candidates = typeof this.tree.getChildren === 'function'
      ? this.tree.getChildren(undefined, this.tree.presentationView?.())
          .filter(node => node?.type === 'repo' && node.repo)
          .map(node => node.repo)
      : (this.tree.git?.repositories || []).filter(repo => this.tree.isVisible?.(repo) !== false);
    for (const repo of candidates) {
      const key = repo.rootUri?.toString();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push(repo);
    }
    return result;
  }

  selectedRepository() {
    const selectedId = this.workspaceViews?.selectedId;
    if (selectedId && this.provider?.currentRepository) {
      const entry = this.workspaceViews.owners?.get(selectedId);
      const rootId = entry?.rootId || entry?.parent || selectedId;
      const repo = this.provider.currentRepository(rootId);
      if (repo) return repo;
    }
    return this.topLevelRepositories()[0];
  }

  activeTarget() {
    const scope = this.effectiveScope();
    if (scope === 'off') return undefined;
    if (scope === 'selected') {
      const repo = this.selectedRepository();
      if (!repo) return undefined;
      const repoKey = repo.rootUri.toString();
      return {
        scope: 'selected',
        key: `repo:${repoKey}`,
        repoKey,
        repo,
        label: path.basename(repo.rootUri.fsPath)
      };
    }
    if (scope === 'local') return { scope: 'local', key: 'local', label: 'Workspace' };
    return { scope: 'global', key: 'global', label: '' };
  }

  reviewCount(target = this.activeTarget()) {
    if (!this.enabled || !target) return 0;
    const entry = this.reviewCache.get(target.key);
    if (!entry?.data || entry.data.not_github) return 0;
    return Array.isArray(entry.data.prs) ? entry.data.prs.length : 0;
  }

  isFresh(key) {
    const entry = this.reviewCache.get(key);
    return !!entry && (this.now() - entry.fetchedAt) < this.cooldownMs;
  }

  syncContextAndBadge() {
    const enabled = this.enabled;
    const disabled = !enabled;
    if (this.lastDisabled !== disabled) {
      this.lastDisabled = disabled;
      if (this.vscode.commands?.executeCommand) {
        void Promise.resolve(this.vscode.commands.executeCommand('setContext', 'gitpane.inboxDisabled', disabled)).catch(() => {});
      }
      this.provider?.publish?.();
    }
    const count = this.reviewCount();
    const badge = enabled && count > 0
      ? { value: count, tooltip: count === 1 ? '1 pull request awaiting review' : `${count} pull requests awaiting review` }
      : undefined;
    if (this.workspaceViews?.setBadge) this.workspaceViews.setBadge(badge);
    else if (this.provider?.view) this.provider.view.badge = badge;
  }

  clearDebounce() {
    if (this.debounceTimer !== undefined) {
      clearTimeout(this.debounceTimer);
      this.debounceTimer = undefined;
    }
  }

  scheduleDebouncedRefresh() {
    this.clearDebounce();
    if (this.disposed || !this.canPoll()) return;
    this.debounceTimer = setTimeout(() => {
      this.debounceTimer = undefined;
      if (this.canPoll()) void this.refreshReviews(false);
    }, this.debounceMs);
  }

  stopPollTimer() {
    if (this.pollTimer !== undefined) {
      clearInterval(this.pollTimer);
      this.pollTimer = undefined;
    }
  }

  syncPollTimer() {
    if (!this.canPoll() || this.pollIntervalMs <= 0) {
      this.stopPollTimer();
      return;
    }
    if (this.pollTimer !== undefined) return;
    this.pollTimer = setInterval(() => {
      if (!this.canPoll()) { this.stopPollTimer(); return; }
      void this.refreshReviews(false);
    }, this.pollIntervalMs);
  }

  async resolveRepoPaths(repos) {
    const resolved = [];
    const seen = new Set();
    for (const repo of repos) {
      try {
        const real = await this.realpath(repo.rootUri.fsPath);
        if (!seen.has(real)) {
          seen.add(real);
          resolved.push(real);
        }
      } catch {}
    }
    return resolved;
  }

  async request(method, params, guard = () => !this.disposed) {
    if (typeof this.backend?.mutationSnapshot !== 'function') {
      throw new Error('Gitpane backend is unavailable.');
    }
    const snapshot = await this.backend.mutationSnapshot();
    if (!guard() || this.disposed) throw new Error('Workspace changed; reopen PR inbox.');
    const client = this.createClient(snapshot.executable);
    this.clients.add(client);
    let dispatched = false;
    let timedOut = false;
    try {
      await client.initialize(snapshot.roots);
      if (!guard() || this.disposed) throw new Error('Workspace changed; reopen PR inbox.');
      const pending = client.call(method, params);
      dispatched = true;
      const value = await pending;
      if (!guard() || this.disposed) throw new Error('Workspace changed; reopen PR inbox.');
      return value;
    } catch (error) {
      timedOut = dispatched && error?.code === 'timeout';
      throw error;
    } finally {
      if (timedOut && client.child) {
        const child = client.child;
        child.once('close', () => { client.dispose(); this.clients.delete(client); });
        child.stdin.end();
      } else {
        client.dispose();
        this.clients.delete(client);
      }
    }
  }

  validateList(value) {
    if (!value || typeof value.not_github !== 'boolean' || !Array.isArray(value.prs)) {
      throw new Error('Gitpane returned an invalid PR inbox list.');
    }
    for (const pr of value.prs) {
      if (!pr || !validNumber(pr.number) || typeof pr.title !== 'string' || typeof pr.draft !== 'boolean' ||
          !validRepositorySlug(pr.repository) || !Number.isSafeInteger(pr.local_count) || pr.local_count < 0) {
        throw new Error('Gitpane returned an invalid pull request entry.');
      }
    }
    return value;
  }

  validateInspect(value, pr) {
    if (!value || value.repository !== pr.repository || value.number !== pr.number ||
        typeof value.title !== 'string' || typeof value.body !== 'string' ||
        !Array.isArray(value.targets) || !value.targets.every(target => typeof target === 'string' && target.length > 0)) {
      throw new Error('Gitpane returned an invalid pull request preview.');
    }
    return value;
  }

  async fetchList(target, reviews, guard = () => !this.disposed) {
    const topRepos = this.topLevelRepositories();
    const repos = await this.resolveRepoPaths(topRepos);
    const params = { scope: target.scope, repos, reviews };
    if (target.scope === 'selected') {
      params.repo = await this.realpath(target.repo.rootUri.fsPath);
    }
    const raw = await this.request('github_inbox_list', params, guard);
    return this.validateList(raw);
  }

  async refreshReviews(force = false) {
    if (this.disposed || !this.enabled) return;
    if (!force && !this.canPoll()) return;
    if (typeof this.backend?.mutationSnapshot !== 'function' || this.backend.state?.status !== 'ready') return;
    const target = this.activeTarget();
    if (!target) {
      this.syncContextAndBadge();
      return;
    }
    if (!force && this.isFresh(target.key)) {
      this.syncContextAndBadge();
      return;
    }
    if (this.inFlight) {
      if (this.inFlight !== target.key) this.pendingRefresh = { target, force };
      return;
    }
    this.inFlight = target.key;
    try {
      const data = await this.fetchList(target, true, () => !this.disposed);
      const stillExists = target.scope !== 'selected' ||
        this.topLevelRepositories().some(repo => repo.rootUri.toString() === target.repoKey);
      if (!this.disposed && stillExists) {
        this.reviewCache.set(target.key, { fetchedAt: this.now(), data });
      }
    } catch {
      if (!this.disposed) {
        const existing = this.reviewCache.get(target.key);
        this.reviewCache.set(target.key, { fetchedAt: this.now(), data: existing?.data });
      }
    } finally {
      this.inFlight = undefined;
      if (!this.disposed) this.syncContextAndBadge();
    }
    const next = this.pendingRefresh;
    this.pendingRefresh = undefined;
    if (!this.disposed && next && this.activeTarget()?.key === next.target.key) {
      void this.refreshReviews(next.force);
    }
  }

  async inspectPullRequest(pr, generation) {
    const guard = () => !this.disposed && generation === this.openGeneration;
    const repos = await this.resolveRepoPaths(this.topLevelRepositories());
    const raw = await this.request('github_inbox_inspect', { repository: pr.repository, number: pr.number, repos }, guard);
    const preview = this.validateInspect(raw, pr);
    const lines = [
      `${text(pr.repository)} #${pr.number}: ${text(preview.title)}`,
      '',
      text(preview.body || 'No description.')
    ];
    if (preview.targets.length) {
      lines.push('', 'Matching local worktrees:');
      for (const targetPath of preview.targets) lines.push(`- ${text(targetPath)}`);
    }
    if (!guard()) return;
    const document = await this.vscode.workspace.openTextDocument({ language: 'plaintext', content: lines.join('\n') });
    if (!guard()) return;
    await this.vscode.window.showTextDocument(document, { preview: false });
    if (!guard()) return;
    const choices = [
      { label: '$(link-external) Open on GitHub', action: 'browser' },
      ...preview.targets.map(targetPath => ({
        label: `$(folder-opened) Open worktree: ${label(path.basename(targetPath))}`,
        description: label(targetPath),
        action: 'worktree',
        targetPath
      })),
      { label: '$(arrow-left) Back to PR inbox', action: 'back' }
    ];
    const picked = await this.vscode.window.showQuickPick(choices, {
      placeHolder: `${label(pr.repository)} #${pr.number} actions`
    });
    if (!picked || !choices.includes(picked) || !guard()) return;
    if (picked.action === 'browser') {
      const url = `https://github.com/${pr.repository}/pull/${pr.number}`;
      await this.vscode.env.openExternal(this.vscode.Uri.parse(url));
    } else if (picked.action === 'worktree') {
      await this.vscode.commands.executeCommand('vscode.openFolder', this.vscode.Uri.file(picked.targetPath), true);
    }
  }

  async open() {
    if (this.disposed || !this.enabled) return;
    const generation = ++this.openGeneration;
    const guard = () => !this.disposed && generation === this.openGeneration && this.enabled;
    const target = this.activeTarget();
    if (!target) {
      await this.vscode.window.showQuickPick(
        [{ label: 'No repository selected', action: 'info' }],
        { placeHolder: 'PR inbox · Review requests' }
      );
      return;
    }
    let reviews = true;
    let data = this.isFresh(target.key) ? this.reviewCache.get(target.key)?.data : undefined;
    try {
      while (guard()) {
        if (!data) {
          data = await this.fetchList(target, reviews, guard);
          if (!guard()) return;
          if (reviews) {
            this.reviewCache.set(target.key, { fetchedAt: this.now(), data });
            this.syncContextAndBadge();
          }
        }
        const tabLabel = reviews ? 'Review requests' : 'My PRs';
        const title = target.label ? `PR inbox · ${label(target.label)} · ${tabLabel}` : `PR inbox · ${tabLabel}`;
        const choices = [
          { label: reviews ? '$(arrow-swap) Switch to My PRs' : '$(arrow-swap) Switch to Review requests', action: 'toggle' },
          { label: '$(refresh) Refresh', action: 'refresh' }
        ];
        if (data.not_github) {
          choices.push({
            label: target.scope === 'local'
              ? 'No workspace repository has a GitHub remote'
              : 'Selected repository has no GitHub remote',
            action: 'info'
          });
        } else if (!data.prs.length) {
          choices.push({ label: 'No open pull requests', action: 'info' });
        } else {
          for (const pr of data.prs) {
            const details = [pr.draft && 'draft', pr.local_count > 0 && 'local'].filter(Boolean).join(' · ');
            choices.push({
              action: 'pr',
              pr,
              label: `${label(pr.repository)} #${pr.number} ${label(pr.title)}`,
              ...(details ? { description: details } : {})
            });
          }
        }
        const selected = await this.vscode.window.showQuickPick(choices, {
          placeHolder: title,
          matchOnDescription: true
        });
        if (!selected || !choices.includes(selected) || !guard()) return;
        if (selected.action === 'toggle') {
          reviews = !reviews;
          data = reviews && this.isFresh(target.key) ? this.reviewCache.get(target.key)?.data : undefined;
        } else if (selected.action === 'refresh') {
          data = undefined;
        } else if (selected.action === 'pr') {
          await this.inspectPullRequest(selected.pr, generation);
        }
      }
    } catch (error) {
      if (!guard()) return;
      const message = error?.code === 'unsupported_method' || /unknown method/i.test(error?.message || '')
        ? 'The configured Gitpane backend does not support PR inbox. Update the backend and try again.'
        : error.message;
      await this.vscode.window.showErrorMessage(`Gitpane PR inbox: ${message}`);
    }
  }

  dispose() {
    this.disposed = true;
    this.openGeneration++;
    this.clearDebounce();
    this.stopPollTimer();
    if (this.workspaceViews?.setBadge) this.workspaceViews.setBadge(undefined);
    for (const client of this.clients) {
      try { client.child?.stdin?.end(); } catch {}
      try { client.dispose(); } catch {}
    }
    this.clients.clear();
    for (const disposable of this.disposables) disposable.dispose();
    this.disposables = [];
  }
}

module.exports = { PrInbox, INBOX_REFRESH_COOLDOWN_MS, SELECT_DEBOUNCE_MS };
