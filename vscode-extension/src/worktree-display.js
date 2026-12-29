'use strict';

const { t } = require('./i18n');

class WorktreeDisplay {
  constructor(backend) {
    this.backend = backend;
    this.listeners = new Set();
    this.generation = undefined;
    this.epoch = 0;
    this.value = undefined;
    this.launcherKeys = [];
    this.reviewConfigured = false;
    this.githubEnabled = true;
    this.githubInbox = 'selected';
    this.diskUsage = undefined;
    this.error = undefined;
    this.disposed = false;
    this.subscription = backend.onDidChange(state => {
      if (state.livenessChanged) return;
      if (state.status === 'ready') { this.load(); return; }
      if (state.status !== 'initializing' && state.status !== 'error') return;
      this.epoch++;
      this.generation = undefined;
      this.value = undefined;
      this.launcherKeys = [];
      this.reviewConfigured = false;
      this.githubEnabled = true;
      this.githubInbox = 'selected';
      this.diskUsage = undefined;
      this.error = undefined;
      this.notify();
    });
    if (backend.state?.status === 'ready') this.load();
  }

  onDidChange(handler) { this.listeners.add(handler); return { dispose: () => this.listeners.delete(handler) }; }
  notify() { for (const listener of this.listeners) listener(); }

  async retry() {
    if (this.disposed) return;
    this.generation = undefined;
    await this.load();
  }

  async load() {
    const generation = this.backend.generation;
    if (this.disposed || this.generation === generation) return;
    this.generation = generation;
    const epoch = ++this.epoch;
    try {
      const config = await this.backend.uiConfig();
      if (!config || typeof config.expand_worktrees !== 'boolean') throw new Error('Gitpane returned invalid worktree display settings.');
      if ((config.launcher_keys !== undefined && (!Array.isArray(config.launcher_keys) ||
          !config.launcher_keys.every(key => typeof key === 'string' && [...key].length === 1 && !/[\x00-\x1f\x7f]/.test(key)))) ||
          (config.review_configured !== undefined && typeof config.review_configured !== 'boolean') ||
          (config.github_enabled !== undefined && typeof config.github_enabled !== 'boolean') ||
          (config.github_inbox !== undefined && !['off', 'selected', 'local', 'global'].includes(config.github_inbox))) throw new Error('Gitpane returned invalid launcher settings.');
      const disk = config.disk_usage;
      if (disk !== undefined && (typeof disk?.auto_measure !== 'boolean' || !Number.isSafeInteger(disk.max_concurrent) ||
          disk.max_concurrent < 0 || !(disk.invalid_key === null || typeof disk.invalid_key === 'string'))) {
        throw new Error('Gitpane returned invalid disk usage settings.');
      }
      if (this.disposed || this.backend.generation !== generation || this.epoch !== epoch) return;
      this.value = config.expand_worktrees;
      this.diskUsage = disk;
      this.launcherKeys = config.launcher_keys || [];
      this.reviewConfigured = config.review_configured === true;
      this.githubEnabled = config.github_enabled !== false;
      this.githubInbox = config.github_inbox || 'selected';
      this.error = undefined;
    } catch (error) {
      if (this.disposed || this.backend.generation !== generation || this.epoch !== epoch) return;
      this.value = undefined;
      this.launcherKeys = [];
      this.reviewConfigured = false;
      this.githubEnabled = true;
      this.githubInbox = 'selected';
      this.diskUsage = undefined;
      if (this.backend.state?.status === 'error') {
        this.error = undefined;
        this.generation = undefined;
      } else {
        this.error = t('worktree.display_failed', { message: error.message });
      }
    }
    this.notify();
  }

  dispose() { this.disposed = true; this.epoch++; this.subscription.dispose(); this.listeners.clear(); }
}

module.exports = { WorktreeDisplay };
