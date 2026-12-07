'use strict';

const { BridgeError } = require('./bridge-client');

// Comparisons run in their own service so a large tree diff cannot block the
// main bridge. A newer selection cancels the previous request.
function sameArray(first, second) {
  if (first === second) return true;
  if (!Array.isArray(first) || !Array.isArray(second) || first.length !== second.length) return false;
  return first.every((value, index) => value === second[index]);
}

class ComparisonService {
  constructor(backend, options = {}) {
    this.backend = backend;
    this.idleTimeoutMs = options.idleTimeoutMs ?? 15000;
    this.generation = 0;
    this.client = undefined;
    this.clientScope = undefined;
    this.inFlight = false;
    this.idleTimer = undefined;
    this.backendSubscription = backend?.onDidChange?.(state => {
      if (state?.status === 'disposed' || (!this.inFlight && state?.status === 'initializing')) {
        this.dropClient();
      }
    });
  }

  clearIdleTimer() {
    if (this.idleTimer !== undefined) {
      clearTimeout(this.idleTimer);
      this.idleTimer = undefined;
    }
  }

  scheduleIdleDrop(client) {
    this.clearIdleTimer();
    if (!this.idleTimeoutMs || this.idleTimeoutMs <= 0) return;
    this.idleTimer = setTimeout(() => {
      this.idleTimer = undefined;
      if (!this.inFlight && this.client === client) this.dropClient();
    }, this.idleTimeoutMs);
    this.idleTimer.unref?.();
  }

  dropClient() {
    this.clearIdleTimer();
    this.client?.dispose({ immediate: true });
    this.client = undefined;
    this.clientScope = undefined;
  }

  cancel() {
    this.generation++;
    this.inFlight = false;
    this.dropClient();
  }

  sameScope(snapshot) {
    const scope = this.clientScope;
    return !!scope && scope.generation === snapshot.generation && scope.executable === snapshot.executable &&
      sameArray(scope.roots, snapshot.roots) &&
      sameArray(scope.rootIdentities, snapshot.rootIdentities) &&
      sameArray(scope.rootSources, snapshot.rootSources);
  }

  async request(method, repo, params, guard = () => true) {
    if (!['resolve_revision', 'compare_revisions', 'revision_refs'].includes(method)) {
      throw new BridgeError('invalid_request', 'Unsupported revision comparison request.');
    }
    const generation = ++this.generation;
    this.clearIdleTimer();
    if (this.inFlight) {
      this.inFlight = false;
      this.dropClient();
    }
    const snapshot = await this.backend.mutationSnapshot();
    const external = this.backend.externalSelections.get(repo);
    const current = () => generation === this.generation && guard() &&
      this.backend.vscode.workspace.isTrusted === true && snapshot.generation === this.backend.generation &&
      (external ? this.backend.externalSelections.get(repo) === external && external.guard() &&
        this.backend.isCurrentMutation(snapshot, external.selection.repo) :
        this.backend.isCurrentMutation(snapshot, repo));
    if (!current()) throw new BridgeError('stale_target', 'Repository is no longer available.');
    let client = this.client;
    let needsInit = false;
    const clientAlive = client && !client.disposed && (!('child' in client) || !!client.child);
    if (!clientAlive || !this.sameScope(snapshot)) {
      this.dropClient();
      client = this.backend.createClient(snapshot.executable, {
        onStderr: chunk => this.backend.output?.append(chunk),
        onFailure: () => {
          if (this.client === client) {
            this.clearIdleTimer();
            this.client = undefined;
            this.clientScope = undefined;
          }
        },
        timeoutMs: 30000
      });
      this.client = client;
      this.clientScope = {
        generation: snapshot.generation, executable: snapshot.executable,
        roots: Array.isArray(snapshot.roots) ? [...snapshot.roots] : snapshot.roots,
        rootIdentities: Array.isArray(snapshot.rootIdentities) ? [...snapshot.rootIdentities] : snapshot.rootIdentities,
        rootSources: Array.isArray(snapshot.rootSources) ? [...snapshot.rootSources] : snapshot.rootSources
      };
      needsInit = true;
    }
    this.inFlight = true;
    let keepAlive = false;
    try {
      if (needsInit) {
        await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
        if (!current()) throw new BridgeError('stale_target', 'Repository is no longer available.');
      }
      const request = { repo, ...params };
      const result = external ? await client.request('external_worktree_read', {
        selection: external.selection, method, params: request
      }) : await client.request(method, request);
      if (!current()) throw new BridgeError('stale_target', 'Repository is no longer available.');
      keepAlive = !client.disposed && (!('child' in client) || !!client.child);
      return result;
    } catch (error) {
      if (error?.code === 'invalid_request' && /unknown bridge method|unsupported external worktree operation/i.test(error.message)) {
        throw new BridgeError('unsupported_backend', 'The configured Gitpane backend does not support revision comparison. Update the backend and try again.');
      }
      throw error;
    } finally {
      if (generation === this.generation) this.inFlight = false;
      if (!keepAlive) {
        if (this.client === client) {
          this.clearIdleTimer();
          this.client = undefined;
          this.clientScope = undefined;
        }
        await client.shutdown({ immediate: true });
      } else if (this.client === client && !this.inFlight) {
        this.scheduleIdleDrop(client);
      }
    }
  }

  dispose() {
    this.backendSubscription?.dispose();
    this.backendSubscription = undefined;
    this.cancel();
  }
}

module.exports = { ComparisonService };
