'use strict';

const { t } = require('./i18n');

const AGENT_STATES = new Set(['blocked', 'error', 'working', 'done', 'idle']);

function sameLiveMap(first, second) {
  if (first.size !== second.size) return false;
  for (const [key, value] of first) if (second.get(key) !== value) return false;
  return true;
}

function sameStatusMap(first, second) {
  if (first.size !== second.size) return false;
  for (const [key, value] of first) {
    const other = second.get(key);
    if (!other || other.state !== value.state || other.app !== value.app || other.message !== value.message) return false;
  }
  return true;
}

function validOptionalAgent(entry) {
  if (entry.agent_state !== undefined && (typeof entry.agent_state !== 'string' || !AGENT_STATES.has(entry.agent_state))) return false;
  if (entry.agent_app !== undefined && typeof entry.agent_app !== 'string') return false;
  if (entry.agent_message !== undefined && typeof entry.agent_message !== 'string') return false;
  return true;
}

function sessionSnapshotFields(tree, value, identity) {
  const live = tree.sessionLive?.(value, identity) || false;
  const sessionStatus = live ? tree.sessionStatus?.(value, identity) : undefined;
  return sessionStatus ? { live, sessionStatus } : { live };
}

class SessionLiveness {
  constructor(tree, backend) {
    this.tree = tree;
    this.backend = backend;
    this.visible = false;
    this.disposed = false;
    this.epoch = 0;
    this.timer = undefined;
    this.pending = undefined;
    this.signature = undefined;
    this.live = new Map();
    this.status = new Map();
    this.failure = undefined;
  }

  get error() {
    return this.failure === undefined ? undefined : t('live.sessions_error', { error: this.failure });
  }

  setVisible(visible) {
    if (this.visible === visible || this.disposed) return;
    this.visible = visible;
    this.epoch++;
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    if (!visible) {
      this.backend.cancelSessionLiveness();
      this.live.clear();
      this.status.clear();
      this.failure = undefined;
      this.signature = undefined;
      this.lastProbe = undefined;
      return;
    }
    this.signature = JSON.stringify(this.tree.sessionTargets());
    this.schedule(0);
  }

  changed() {
    if (!this.visible || this.disposed) return;
    const signature = JSON.stringify(this.tree.sessionTargets());
    if (signature === this.signature) return;
    this.signature = signature;
    this.epoch++;
    this.live.clear();
    this.status.clear();
    this.failure = undefined;
    if (this.pending) this.backend.cancelSessionLiveness();
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    this.schedule(0);
  }

  restart() {
    if (!this.visible || this.disposed) return;
    this.epoch++;
    this.backend.cancelSessionLiveness();
    this.live.clear();
    this.status.clear();
    this.failure = undefined;
    this.lastProbe = undefined;
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    this.schedule(0);
  }

  schedule(delay) {
    if (!this.visible || this.disposed || this.pending || this.timer !== undefined) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      const pending = this.probe();
      this.pending = pending;
      pending.finally(() => {
        if (this.pending !== pending) return;
        this.pending = undefined;
        this.schedule(this.signature === this.lastProbe ? 5000 : 0);
      });
    }, delay);
  }

  async probe() {
    const targets = this.tree.sessionTargets();
    const signature = JSON.stringify(targets);
    const epoch = this.epoch;
    const generation = this.backend.generation;
    this.lastProbe = signature;
    if (!targets.length) {
      const changed = this.live.size > 0 || this.status.size > 0 || this.failure !== undefined;
      this.live.clear();
      this.status.clear();
      this.failure = undefined;
      if (changed) this.tree.changed();
      return;
    }
    const previousLive = this.live;
    const previousStatus = this.status;
    const previousError = this.failure;
    try {
      const paths = targets.map(target => target.path);
      const result = await this.backend.sessionLiveness(paths);
      if (!this.visible || this.disposed || epoch !== this.epoch || generation !== this.backend.generation ||
          signature !== JSON.stringify(this.tree.sessionTargets())) {
        if (this.lastProbe === signature) this.lastProbe = undefined;
        return;
      }
      if (!result || typeof result.enabled !== 'boolean' || !Array.isArray(result.repos) ||
          (result.enabled ? result.reason !== null || result.repos.length !== paths.length :
            !['disabled', 'unsupported'].includes(result.reason) || result.repos.length !== 0) ||
          result.repos.some((entry, index) => !entry || entry.repo !== paths[index] || typeof entry.live !== 'boolean' || !validOptionalAgent(entry))) {
        throw new Error('Gitpane returned an invalid session liveness result.');
      }
      this.live = new Map(result.repos.map(entry => [entry.repo, entry.live]));
      const nextStatus = new Map();
      for (const entry of result.repos) {
        if (!entry.live || !entry.agent_state) continue;
        nextStatus.set(entry.repo, {
          state: entry.agent_state,
          ...(entry.agent_app ? { app: entry.agent_app } : {}),
          ...(entry.agent_message ? { message: entry.agent_message } : {})
        });
      }
      this.status = nextStatus;
      this.failure = undefined;
    } catch (error) {
      if (!this.visible || this.disposed || epoch !== this.epoch || generation !== this.backend.generation ||
          signature !== JSON.stringify(this.tree.sessionTargets())) {
        if (this.lastProbe === signature) this.lastProbe = undefined;
        return;
      }
      this.live = new Map();
      this.status = new Map();
      this.failure = error?.message || String(error);
    }
    if (this.failure !== previousError || !sameLiveMap(previousLive, this.live) || !sameStatusMap(previousStatus, this.status)) {
      this.tree.changed();
    }
  }

  dispose() {
    if (this.disposed) return;
    this.setVisible(false);
    this.disposed = true;
  }
}

module.exports = { SessionLiveness, sessionSnapshotFields };
