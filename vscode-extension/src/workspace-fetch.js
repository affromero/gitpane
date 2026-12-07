'use strict';

const path = require('node:path');

class WorkspaceFetch {
  constructor(options) {
    this.tree = options.tree;
    this.backend = options.backend;
    this.mutations = options.mutations;
    this.vscode = options.vscode;
    this.output = options.output;
    this.refresh = options.refresh;
    this.active = false;
    this.visible = false;
    this.interval = 0;
    this.cycle = 0;
    this.disposed = false;
  }

  configureView({ fetchInterval }) {
    if (this.interval === fetchInterval) return;
    this.interval = fetchInterval;
    this.resetSchedule();
  }

  setVisible(visible) {
    if (this.visible === visible) return;
    this.visible = visible;
    this.resetSchedule();
  }

  resetSchedule() {
    this.cycle++;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.schedule();
  }

  canFetchAutomatically() {
    return !this.disposed && this.visible && this.interval > 0 &&
      process.platform !== 'win32' && this.vscode.workspace.isTrusted === true;
  }

  schedule() {
    if (!this.canFetchAutomatically() || this.active || this.timer !== undefined) return;
    const cycle = this.cycle;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.run(() => this.cycle === cycle && this.canFetchAutomatically()).catch(error => {
        this.output.appendLine(`Gitpane automatic fetch failed: ${error.message}`);
      });
    }, this.interval);
  }

  dispose() {
    this.disposed = true;
    this.resetSchedule();
  }

  current(target) {
    if (this.backend.generation !== target.scopeGeneration) return false;
    if (typeof this.tree.isFetchTargetCurrent === 'function') return this.tree.isFetchTargetCurrent(target);
    return this.tree.fetchTargets().some(item => item.path === target.path && item.guard === target.guard &&
      item.commonIdentity === target.commonIdentity && item.commonDir === target.commonDir && item.repoIdentity === target.repoIdentity);
  }

  async run(automaticGuard) {
    if (this.disposed || (automaticGuard && !automaticGuard())) return;
    if (this.active) {
      if (!automaticGuard) await this.vscode.window.showInformationMessage('Gitpane is already fetching the workspace.');
      return;
    }
    this.active = true;
    clearTimeout(this.timer);
    this.timer = undefined;
    try {
      const targets = this.tree.fetchTargets().map(target => ({ ...target, scopeGeneration: this.backend.generation }));
      if (!targets.length) {
        if (!automaticGuard) await this.vscode.window.showInformationMessage('No repositories found in the workspace.');
        return;
      }
      const result = automaticGuard ? await this.fetch(targets, undefined, automaticGuard) : await this.vscode.window.withProgress({
        location: this.vscode.ProgressLocation.Notification, title: 'Gitpane: Fetch Workspace', cancellable: false
      }, progress => this.fetch(targets, progress));
      let refreshFailure;
      try { if (!automaticGuard || automaticGuard()) await this.refresh(); }
      catch (error) { refreshFailure = error?.message || String(error); }
      for (const failure of result.failures) this.output.appendLine(`Gitpane fetch failed for ${failure.path}: ${failure.message}`);
      if (refreshFailure) this.output.appendLine(`Gitpane could not refresh after fetch: ${refreshFailure}`);
      if (automaticGuard) return;
      if (!result.failures.length && !refreshFailure) {
        await this.vscode.window.showInformationMessage(`Fetched ${result.fetched} ${result.fetched === 1 ? 'repository' : 'repositories'}.`);
        return;
      }
      const sample = result.failures.slice(0, 3).map(failure => `${failure.path}: ${failure.message}`).join('\n');
      const more = result.failures.length > 3 ? `\n${result.failures.length - 3} more in Gitpane output.` : '';
      const refreshMessage = refreshFailure ? `\nCould not refresh after fetch: ${refreshFailure}` : '';
      const selected = await this.vscode.window.showWarningMessage(
        `Fetched ${result.fetched} of ${targets.length} repositories. ${result.failures.length} failed.${sample ? `\n${sample}` : ''}${more}${refreshMessage}`, 'Show Details');
      if (selected === 'Show Details') this.output.show();
    } finally {
      this.active = false;
      this.schedule();
    }
  }

  async fetch(targets, progress, guard = () => true) {
    const failures = [];
    let fetched = 0;
    let next = 0;
    const prepared = new Array(targets.length);
    const recordFailure = (target, error) => {
      const prefix = error?.code === 'outcome_unknown' ? 'Fetch outcome is unknown. Inspect the repository before retrying: ' : '';
      failures.push({ path: target.path, message: prefix + (error?.message || String(error)) });
      progress?.report({ increment: 100 / targets.length, message: target.path });
    };
    const prepare = async () => {
      let session;
      const canPool = typeof this.backend.openPreviewFetchSession === 'function';
      try {
        while (next < targets.length && guard()) {
          const index = next++;
          const target = targets[index];
          try {
            if (!this.current(target)) throw new Error('Repository or workspace changed before fetch.');
            if (!target.commonIdentity || typeof target.commonDir !== 'string' || !path.isAbsolute(target.commonDir)) {
              throw new Error('Git common directory is unavailable. Refresh and try again.');
            }
            if (typeof target.repoIdentity !== 'string' || !/^[a-f0-9]{64}$/.test(target.repoIdentity)) {
              throw new Error('Repository identity is unavailable. Update the backend and refresh before fetching.');
            }
            let preview;
            if (canPool) {
              if (!session) session = await this.backend.openPreviewFetchSession();
              try { preview = await session.preview(target.path); }
              catch (error) {
                if (['service_exited', 'io_error', 'protocol_error', 'timeout', 'disposed'].includes(error?.code)) {
                  await session.close().catch(() => {});
                  session = undefined;
                }
                throw error;
              }
            } else {
              preview = await this.backend.previewFetch(target.path);
            }
            if (!preview || typeof preview.repo_identity !== 'string' || !/^[a-f0-9]{64}$/.test(preview.repo_identity) ||
              typeof preview.fetch_token !== 'string' || !/^[a-f0-9]{64}$/.test(preview.fetch_token)) {
              throw new Error('Gitpane returned an invalid fetch preview. Update the backend and try again.');
            }
            if (preview.repo_identity !== target.repoIdentity || !this.current(target)) {
              throw new Error('Repository or workspace changed before fetch.');
            }
            prepared[index] = { target, preview };
          } catch (error) { recordFailure(target, error); }
        }
      } finally {
        if (session) await session.close().catch(() => {});
      }
    };
    await Promise.all(Array.from({ length: Math.min(3, targets.length) }, prepare));
    const groups = new Map();
    for (const entry of prepared) {
      if (!entry) continue;
      const key = entry.target.commonIdentity;
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(entry);
    }
    const pending = [...groups.values()];
    next = 0;
    const worker = async () => {
      while (next < pending.length) {
        for (const { target, preview } of pending[next++]) {
          if (!guard()) return;
          try {
            if (!this.current(target)) throw new Error('Repository or workspace changed before fetch.');
            await this.mutations.execute('repo_fetch', { repo: target.path, expected_repo_identity: preview.repo_identity,
              expected_fetch_token: preview.fetch_token }, {
              lockKey: target.commonDir, validateTarget: () => guard() && this.current(target), waitForClose: true
            });
            fetched++;
          } catch (error) {
            recordFailure(target, error);
            continue;
          }
          progress?.report({ increment: 100 / targets.length, message: target.path });
        }
      }
    };
    await Promise.all(Array.from({ length: Math.min(3, pending.length) }, worker));
    return { fetched, failures };
  }
}

module.exports = { WorkspaceFetch };
