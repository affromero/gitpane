'use strict';

// Disk usage measurement of linked worktrees: one short-lived backend process
// per job. It never goes through the shared backend connection, so a slow or
// failed scan cannot mark the main backend as failed.

const fs = require('node:fs/promises');
const { BridgeError } = require('./bridge-client');

const WORKER_ARGS = ['serve', '--usage-worker'];
// Node timers cannot wait longer than this.
const MAX_TIMER_MS = 2 ** 31 - 1;

const isCount = value => Number.isSafeInteger(value) && value >= 0;

async function existsOnDisk(path) {
  try {
    await fs.access(path);
    return true;
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ENOTDIR') return false;
    throw error;
  }
}

/** How long a job may take, from the limits the worker itself reported. */
function workerTimeout(hello, fallback) {
  const budget = hello?.limits?.time_budget_ms;
  const grace = hello?.limits?.response_grace_ms;
  if (!isCount(budget) || !isCount(grace)) {
    throw new BridgeError('protocol_error', 'The Gitpane usage worker did not report its time limits.');
  }
  // Both zero is invalid configuration, which the worker answers immediately.
  return budget + grace > 0 ? Math.min(budget + grace, MAX_TIMER_MS) : fallback;
}

function validMeasurement(value) {
  return ['allocated', 'file_length'].includes(value.metric) && typeof value.partial === 'boolean' &&
    isCount(value.working_bytes) && (value.admin_bytes === null || isCount(value.admin_bytes)) &&
    isCount(value.linked_elsewhere_bytes) && isCount(value.other_volume) && !!value.issues &&
    typeof value.issues === 'object' && Array.isArray(value.nested_worktrees) &&
    value.nested_worktrees.every(item => typeof item === 'string');
}

/** A malformed reply is an error, never a zero. */
function readUsage(value) {
  if (value?.state === 'measured' && validMeasurement(value)) return { state: 'measured', value };
  if (value?.state === 'unavailable' && typeof value.reason === 'string') {
    return { state: 'unavailable', reason: value.reason,
      ...(typeof value.key === 'string' ? { key: value.key } : {}) };
  }
  throw new BridgeError('protocol_error', 'Gitpane returned an invalid disk usage result.');
}

// The creation times change when a worktree is removed and added again.
const creationTimes = created => created?.registration ??
  JSON.stringify([created?.at, created?.log_at, created?.file_at, created?.folder_at]);

/**
 * Which worktrees wait for, run or hold a measurement. A worktree is measured
 * automatically at most once; only `recalculate` measures it again.
 */
class UsageScheduler {
  /**
   * `config` returns the backend's `disk_usage` settings (or undefined until
   * loaded), `enabled` the user's switch.
   */
  constructor(backend, { config, enabled, onChange, onStderr = () => {}, exists = existsOnDisk }) {
    this.backend = backend;
    this.config = config;
    this.enabled = enabled;
    this.onChange = onChange;
    this.onStderr = onStderr;
    this.exists = exists;
    this.entries = new Map();
    this.holds = new Map();
    this.queue = [];
    // Includes cancelled jobs: a slot is free only once its process is gone.
    this.active = new Set();
    this.disposed = false;
  }

  usable() {
    const config = this.config();
    return !this.disposed && this.enabled() && this.backend.usageWorker === true && !!config &&
      !config.invalid_key && config.max_concurrent > 0;
  }

  /**
   * Reconcile with the worktree rows of one snapshot. Each row is
   * `{ path, repo, kind, identity, created, shown }`. Never calls `onChange`.
   */
  sync(rows, anchors) {
    if (this.disposed) return;
    const present = new Set();
    for (const entry of this.entries.values()) entry.shown = false;
    for (const row of rows) {
      present.add(row.path);
      const times = creationTimes(row.created);
      let entry = this.entries.get(row.path);
      // Identities are only comparable between rows of the same kind.
      const replaced = entry && (entry.times !== times ||
        (!!row.identity && entry.identities.has(row.kind) && entry.identities.get(row.kind) !== row.identity));
      if (replaced) this.drop(entry);
      if (!entry || replaced) {
        entry = { path: row.path, times, identities: new Map() };
        this.entries.set(row.path, entry);
      }
      if (row.identity) entry.identities.set(row.kind, row.identity);
      entry.absenceCheck = undefined;
      if (!entry.shown) entry.repo = row.repo;
      entry.shown ||= row.shown;
      if (row.shown && !entry.attempted && this.config()?.auto_measure) this.enqueue(entry);
    }
    for (const entry of [...this.entries.values()]) {
      if (present.has(entry.path)) continue;
      // A row can be absent for a while (a status error, a hidden setting)
      // without the worktree being gone, so the result is kept.
      if (anchors && !anchors.has(entry.repo)) this.drop(entry);
      else if (!entry.absenceCheck) this.checkAbsent(entry);
    }
    this.pump();
  }

  async checkAbsent(entry) {
    const check = Symbol();
    entry.absenceCheck = check;
    try {
      const exists = await this.exists(entry.path);
      if (!exists && !this.disposed && entry.absenceCheck === check && this.entries.get(entry.path) === entry) {
        this.drop(entry);
      }
    } catch (error) {
      this.onStderr(`Gitpane disk usage: ${error.message}\n`);
    } finally {
      if (entry.absenceCheck === check) entry.absenceCheck = undefined;
    }
  }

  /** Queue a job unless one is already waiting or running for this worktree. */
  enqueue(entry) {
    if (entry.job) return true;
    if (this.holds.has(entry.path) || entry.removed || !this.usable()) return false;
    entry.job = { entry, repo: entry.repo, running: false, cancelled: false };
    this.queue.push(entry.job);
    return true;
  }

  pump() {
    let started = false;
    while (this.usable() && this.queue.length && this.active.size < this.config().max_concurrent) {
      const job = this.queue.shift();
      job.running = true;
      this.active.add(job);
      started = true;
      this.run(job).catch(error => this.onStderr(`Gitpane disk usage: ${error.message}\n`));
    }
    return started;
  }

  async run(job) {
    let client, snapshot, outcome;
    const stale = () => job.cancelled || this.disposed ||
      (!!snapshot && snapshot.generation !== this.backend.generation);
    try {
      snapshot = await this.backend.mutationSnapshot();
      if (stale()) return;
      client = this.backend.createClient(snapshot.executable,
        { serviceArgs: WORKER_ARGS, abortOnTimeout: true, onStderr: this.onStderr });
      job.client = client;
      const hello = await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
      if (stale()) return;
      client.timeoutMs = workerTimeout(hello, client.timeoutMs);
      // Input stays open until the reply: closing it cancels the scan.
      outcome = readUsage(await client.request('worktree_usage', { repo: job.repo, worktree: job.entry.path }));
    } catch (error) {
      outcome = error?.code === 'timeout' ? { state: 'not_responding' }
        : { state: 'unavailable', reason: 'error', message: error.message };
    } finally {
      const current = !stale() && !!outcome;
      if (job.entry.job === job) job.entry.job = undefined;
      if (current) {
        this.finish(job.entry, outcome);
        this.onChange();
      }
      try { await client?.shutdown({ immediate: true, closeStreams: true }); }
      finally {
        this.active.delete(job);
        if (this.pump()) this.onChange();
      }
    }
  }

  finish(entry, outcome) {
    entry.attempted = true;
    if (outcome.reason === 'cancelled') return;
    // A failed recalculation keeps the previous measurement.
    if (outcome.state !== 'measured' && entry.result?.state === 'measured') entry.failure = outcome;
    else {
      entry.result = outcome;
      entry.failure = undefined;
    }
  }

  /** Measure every shown worktree again. Returns how many are queued or running. */
  recalculate() {
    let count = 0;
    for (const entry of this.entries.values()) if (entry.shown && this.enqueue(entry)) count++;
    this.pump();
    this.onChange();
    return count;
  }

  view(path) {
    const entry = this.entries.get(path);
    return { pending: entry?.job ? (entry.job.running ? 'measuring' : 'waiting') : undefined,
      result: entry?.result, failure: entry?.failure };
  }

  cancel(job) {
    job.cancelled = true;
    this.queue = this.queue.filter(item => item !== job);
    job.client?.dispose({ immediate: true, closeStreams: true });
    if (job.entry.job === job) job.entry.job = undefined;
  }

  drop(entry) {
    if (entry.job) this.cancel(entry.job);
    this.entries.delete(entry.path);
  }

  /** Stop measuring a worktree that is about to be removed; call the result afterwards. */
  hold(path) {
    const entry = this.entries.get(path);
    if (entry?.job) this.cancel(entry.job);
    // Even a failed removal can delete some files. The next snapshot may
    // show the same registration with a different size.
    if (entry) {
      entry.attempted = false;
      entry.result = undefined;
      entry.failure = undefined;
    }
    const holds = this.holds.get(path) ?? new Set();
    const token = Symbol();
    holds.add(token);
    this.holds.set(path, holds);
    return async () => {
      if (!holds.has(token)) return;
      let exists = true;
      try {
        exists = await this.exists(path);
      } catch (error) {
        this.onStderr(`Gitpane disk usage: ${error.message}\n`);
      }
      if (!holds.delete(token) || holds.size || this.disposed) return;
      this.holds.delete(path);
      // The old snapshot can still contain a successfully removed checkout.
      const current = this.entries.get(path);
      if (current && (!entry || entry === current)) current.removed = !exists;
      this.onChange();
    };
  }

  cancelAll() {
    for (const entry of this.entries.values()) if (entry.job) this.cancel(entry.job);
  }

  dispose() {
    this.cancelAll();
    this.holds.clear();
    this.disposed = true;
  }
}

module.exports = { MAX_TIMER_MS, UsageScheduler, readUsage, workerTimeout };
