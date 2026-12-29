'use strict';

const path = require('node:path');
const { relativeFile } = require('./change-pager');
const { isSha256Hex } = require('./shared');
const { t } = require('./i18n');

const MAX_BUSY_RETRIES = 4;
const BUSY_RETRY_DELAY_MS = 150;

// VS Code's metadata identifies candidates only. The backend verifies the
// registration, gitlink, repository identities, and workspace boundary.
class SubmoduleHierarchy {
  constructor(tree) {
    this.tree = tree;
    this.edges = new Map();
    this.generation = 0;
    this.error = undefined;
    this.timer = undefined;
    this.retryTimer = undefined;
    this.scheduled = false;
    this.reschedule = false;
    this.inFlight = undefined;
    this.busyRetries = 0;
  }

  clearRetryTimer() {
    if (this.retryTimer !== undefined) {
      clearTimeout(this.retryTimer);
      this.retryTimer = undefined;
    }
  }

  schedule() {
    if (this.tree.disposed) return;
    if (this.scheduled) {
      this.reschedule = true;
      return;
    }
    this.clearRetryTimer();
    if (this.timer !== undefined) return;
    this.timer = setTimeout(async () => {
      this.timer = undefined;
      this.clearRetryTimer();
      if (this.tree.disposed) return;
      this.scheduled = true;
      try {
        const discovered = await this.tree.submoduleDiscovery.refresh();
        const committed = await this.refresh();
        if (!this.tree.disposed && (discovered || committed)) this.tree.scheduleChanged();
      } catch (error) {
        if (!this.tree.disposed) {
          this.error = t('submodule.hierarchy_failed', { message: error.message });
          this.tree.scheduleChanged();
        }
      } finally {
        this.scheduled = false;
        if (this.reschedule && !this.tree.disposed) {
          this.reschedule = false;
          this.schedule();
        }
      }
    }, 100);
    this.timer.unref?.();
  }

  scheduleRetry() {
    if (this.tree.disposed || this.retryTimer !== undefined || this.timer !== undefined || this.reschedule) return;
    this.retryTimer = setTimeout(async () => {
      this.retryTimer = undefined;
      if (this.tree.disposed || this.timer !== undefined || this.scheduled) return;
      try {
        const committed = await this.refresh();
        if (!this.tree.disposed && committed) this.tree.scheduleChanged();
      } catch (error) {
        if (!this.tree.disposed) {
          this.error = t('submodule.hierarchy_failed', { message: error.message });
          this.tree.scheduleChanged();
        }
      }
    }, BUSY_RETRY_DELAY_MS);
    this.retryTimer.unref?.();
  }

  async refresh() {
    if (this.tree.disposed) return false;
    this.clearRetryTimer();
    const generation = ++this.generation;
    const previous = this.inFlight;
    const run = (async () => {
      try {
        if (previous) await previous.catch(() => {});
        if (this.tree.disposed || generation !== this.generation) return false;
        return await this.refreshGeneration(generation);
      } finally {
        if (this.inFlight === run) this.inFlight = undefined;
      }
    })();
    this.inFlight = run;
    return await run;
  }

  async refreshGeneration(generation) {
    const tree = this.tree;
    if (typeof tree.backend.validateSubmodulePin !== 'function') return false;
    const backendGeneration = tree.backendGeneration;
    const view = tree.workspaceView();
    const records = view.records;
    const identify = view.identify || (value => tree.directoryIdentity(value));
    const byIdentity = view.byIdentity || new Map(records.map(record => [
      `${record.identity.path}\0${record.identity.dev}\0${record.identity.ino}`, record
    ]));
    const candidates = [];
    for (const parent of records) {
      const paths = parent.repo.state?.submodules;
      const parentIdentity = parent.status?.repo_identity;
      if (!Array.isArray(paths) || !isSha256Hex(parentIdentity)) continue;
      for (const item of paths) {
        const relative = item?.path;
        if (!relativeFile(relative)) continue;
        const expected = identify(path.join(parent.identity.path, ...relative.split('/')));
        const child = expected && byIdentity.get(`${expected.path}\0${expected.dev}\0${expected.ino}`);
        if (!child || child.explicit || child === parent || !isSha256Hex(child.status?.repo_identity)) continue;
        candidates.push({ parent, parentIdentity, relative, child });
      }
    }
    const edges = new Map();
    let error;
    for (const { parent, parentIdentity, relative, child } of candidates) {
      if (generation !== this.generation || tree.disposed) return false;
      if (tree.backendGeneration !== backendGeneration) {
        this.busyRetries = 0;
        return false;
      }
      const parentToken = tree.repositoryToken(parent.repo);
      const childToken = tree.repositoryToken(child.repo);
      const parentRevision = tree.contentRevision(parent.repo);
      const childRevision = tree.contentRevision(child.repo);
      const current = () => !tree.disposed && tree.backendGeneration === backendGeneration &&
        tree.isCurrentRepository(parent.repo, parentToken) && tree.isCurrentRepository(child.repo, childToken) &&
        tree.backendStatuses.get(parent.key)?.repo_identity === parentIdentity &&
        tree.backendStatuses.get(child.key)?.repo_identity === child.status.repo_identity;
      const unchanged = () => current() && tree.contentRevision(parent.repo) === parentRevision &&
        tree.contentRevision(child.repo) === childRevision;
      try {
        const result = await tree.backend.validateSubmodulePin(parent.identity.path, [{ path: relative,
          parent_identity: parentIdentity, child_identity: child.status.repo_identity }]);
        if (tree.backendGeneration !== backendGeneration) { this.busyRetries = 0; return false; }
        if (generation !== this.generation || !unchanged()) return false;
        const roots = result?.repos;
        const actualParent = Array.isArray(roots) && roots.length === 2 && tree.directoryIdentity(roots[0]);
        const actualChild = Array.isArray(roots) && roots.length === 2 && tree.directoryIdentity(roots[1]);
        if (actualParent?.path !== parent.identity.path || actualChild?.path !== child.identity.path ||
            actualParent.dev !== parent.identity.dev || actualParent.ino !== parent.identity.ino ||
            actualChild.dev !== child.identity.dev || actualChild.ino !== child.identity.ino) {
          throw new Error('Gitpane returned invalid submodule hierarchy details.');
        }
        if (!edges.has(child.key)) edges.set(child.key, { parent: parent.key, current });
      } catch (failure) {
        if (tree.backendGeneration !== backendGeneration) { this.busyRetries = 0; return false; }
        if (generation !== this.generation || !unchanged()) return false;
        if (failure?.code === 'workspace_changed') {
          this.busyRetries = 0;
          return false;
        }
        if (failure?.code === 'busy') {
          if (this.busyRetries < MAX_BUSY_RETRIES) {
            this.busyRetries++;
            this.scheduleRetry();
            return false;
          }
          error = t('submodule.hierarchy_failed', { message: failure.message });
          break;
        }
        if (!['stale_target', 'outside_workspace', 'invalid_request'].includes(failure?.code)) {
          error = t('submodule.hierarchy_failed', { message: failure?.message || String(failure) });
        }
      }
    }
    if (generation !== this.generation || tree.disposed || tree.backendGeneration !== backendGeneration) return false;
    this.busyRetries = 0;
    this.edges = edges;
    this.error = error;
    return true;
  }

  dispose() {
    this.generation++;
    this.reschedule = false;
    this.busyRetries = 0;
    if (this.timer !== undefined) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }
    this.clearRetryTimer();
  }
}

module.exports = { SubmoduleHierarchy };
