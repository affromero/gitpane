'use strict';

// Connects the two optional worktree detail lines to the sidebar: the switches,
// the commands, the snapshot rows and the disk usage scheduler. Rows carry raw
// values; the webview words them in the viewer's locale and time zone.

const { UsageScheduler } = require('./worktree-usage');

const CHOICES = [
  { setting: 'worktrees.showCreationTime', label: 'Creation time',
    description: 'When each linked worktree was added' },
  { setting: 'worktrees.showDiskUsage', label: 'Disk usage',
    description: 'Estimated size of each linked worktree' }
];

class WorktreeDetails {
  constructor(vscode, provider, backend, display, output) {
    this.vscode = vscode;
    this.provider = provider;
    this.backend = backend;
    this.display = display;
    this.showCreationTime = false;
    this.showDiskUsage = false;
    // Row ids the webview has rendered; only those are measured.
    this.shownIds = new Set();
    this.scheduler = new UsageScheduler(backend, {
      config: () => display.diskUsage,
      enabled: () => this.showDiskUsage,
      onChange: () => provider.publish(),
      onStderr: chunk => output?.append(chunk)
    });
    this.subscriptions = [
      backend.onDidChange(state => { if (state.status === 'initializing') this.scheduler.cancelAll(); }),
      vscode.commands.registerCommand('gitpane.worktreeDetails', () => this.choose()),
      vscode.commands.registerCommand('gitpane.recalculateDiskUsage', () => this.recalculate())
    ];
    provider.worktreeDetails = this;
  }

  configure({ showCreationTime, showDiskUsage }) {
    this.showCreationTime = showCreationTime;
    this.showDiskUsage = showDiskUsage;
    if (!showDiskUsage) {
      // The view stops reporting while this is off, so what it listed before
      // says nothing about what it lists when switched on again.
      this.shownIds.clear();
      this.scheduler.cancelAll();
    }
  }

  shown(ids) {
    if (!Array.isArray(ids) || !ids.every(id => typeof id === 'string')) return;
    if (ids.length === this.shownIds.size && ids.every(id => this.shownIds.has(id))) return;
    this.shownIds = new Set(ids);
    this.provider.publish();
  }

  hold(path) { return this.scheduler.hold(path); }

  /**
   * Add `details` to the linked worktree rows of a snapshot and return the
   * extra snapshot fields. With both switches off nothing is touched.
   */
  annotate(repositories) {
    if (!this.showCreationTime && !this.showDiskUsage) return undefined;
    const rows = this.rows(repositories, []);
    if (this.showDiskUsage) {
      const anchors = this.provider.tree.git.repositories.map(repo => repo.rootUri.fsPath);
      this.scheduler.sync(rows, new Set(anchors));
    }
    for (const row of rows) {
      row.view.details = {
        ...(this.showCreationTime ? { created: row.created ?? { state: 'backend_update' } } : {}),
        ...(this.showDiskUsage ? { disk: this.disk(row.path) } : {})
      };
    }
    return this.showDiskUsage ? { reportShownWorktrees: true } : undefined;
  }

  rows(repositories, found) {
    const tree = this.provider.tree;
    for (const repo of repositories) {
      this.rows(repo.submodules || [], found);
      for (const view of repo.worktrees || []) {
        this.rows(view.submodules || [], found);
        const link = this.provider.worktrees.get(view.id);
        const status = link && tree.backendStatuses.get(link.repoKey);
        const item = (link?.external ? status?.external_worktrees : status?.worktrees)
          ?.find(value => value.path === link.path);
        const anchor = item && tree.git.repositories.find(value => value.rootUri.toString() === link.repoKey);
        // A current backend leaves `created` off the main checkout only.
        if (!anchor || (link.external && item.created === undefined && this.backend.usageWorker === true)) continue;
        found.push({ view, path: item.path, repo: anchor.rootUri.fsPath, created: item.created,
          kind: link.external ? 'external' : 'internal',
          identity: (link.external ? item.identity : item.repo_identity) || undefined,
          shown: this.shownIds.has(view.id) });
      }
    }
    return found;
  }

  disk(path) {
    if (this.backend.usageWorker === false) return { state: 'backend_update' };
    const invalid = this.display.diskUsage?.invalid_key;
    if (invalid) return { state: 'invalid_config', key: invalid };
    const { pending, result, failure } = this.scheduler.view(path);
    if (pending) return { state: pending, ...(result?.value ? { previous: result.value } : {}) };
    if (!result) return { state: 'not_measured' };
    return { ...result, ...(failure ? { failure } : {}) };
  }

  async choose() {
    try {
      const configuration = this.vscode.workspace.getConfiguration('gitpane');
      const items = CHOICES.map(choice => ({ ...choice,
        picked: configuration.get(choice.setting, false) === true }));
      const selected = await this.vscode.window.showQuickPick(items, { canPickMany: true,
        title: 'Gitpane: Worktree Details', placeHolder: 'Choose what to show under each linked worktree' });
      if (!selected) return;
      const chosen = new Set(selected.map(item => item.setting));
      for (const item of items) {
        const value = chosen.has(item.setting);
        if (value === item.picked) continue;
        // Keep writing where the value already lives, otherwise to user settings.
        const target = configuration.inspect(item.setting)?.workspaceValue !== undefined
          ? this.vscode.ConfigurationTarget.Workspace : this.vscode.ConfigurationTarget.Global;
        await configuration.update(item.setting, value, target);
      }
    } catch (error) {
      await this.vscode.window.showErrorMessage(`Gitpane could not save the worktree details: ${error.message}`);
    }
  }

  async recalculate() {
    const window = this.vscode.window;
    if (!this.showDiskUsage) {
      return window.showInformationMessage('Turn on disk usage with Gitpane: Worktree Details… first.');
    }
    if (this.backend.usageWorker === false) {
      return window.showErrorMessage('The configured Gitpane backend cannot measure disk usage. Update the backend and try again.');
    }
    const invalid = this.display.diskUsage?.invalid_key;
    if (invalid) return window.showErrorMessage(`Gitpane cannot measure disk usage: fix ${invalid} in Gitpane's configuration.`);
    if (!this.scheduler.recalculate()) {
      return window.showInformationMessage('No worktree rows are shown in Gitpane to measure.');
    }
    return undefined;
  }

  dispose() {
    for (const subscription of this.subscriptions) subscription.dispose();
    this.scheduler.dispose();
  }
}

module.exports = { WorktreeDetails };
