'use strict';

const path = require('node:path');
const { BridgeError } = require('./bridge-client');
const { isSha256Hex } = require('./shared');
const { t } = require('./i18n');

async function openPinValidationSession(manager) {
  if (manager.pinValidationActive || manager.pinValidationClient) {
    throw new BridgeError('busy', t('backend.pin_check_running'));
  }
  manager.pinValidationActive = true;
  const epoch = manager.validationEpoch;
  const pinEpoch = manager.pinValidationEpoch;
  let client;
  let closing;
  const close = () => {
    if (closing) return closing;
    closing = (async () => {
      try {
        if (client) await client.shutdown({ immediate: true, closeStreams: true });
      } finally {
        if (client && manager.pinValidationClient === client) manager.pinValidationClient = undefined;
        manager.pinValidationActive = false;
      }
    })();
    return closing;
  };
  try {
    const snapshot = await manager.mutationSnapshot();
    if (manager.disposed || epoch !== manager.validationEpoch || pinEpoch !== manager.pinValidationEpoch) {
      throw new BridgeError('workspace_changed', t('backend.pin_cancelled'));
    }
    if (manager.pinValidationClient) throw new BridgeError('busy', t('backend.pin_check_running'));
    let failure;
    client = manager.createClient(snapshot.executable, {
      onStderr: chunk => manager.output?.append(chunk),
      onFailure: error => { failure ||= error; },
      timeoutMs: 30000
    });
    manager.pinValidationClient = client;
    await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
    const current = () => !closing && !manager.disposed && epoch === manager.validationEpoch && pinEpoch === manager.pinValidationEpoch &&
      client === manager.pinValidationClient && snapshot.generation === manager.generation;
    if (!current()) throw new BridgeError('workspace_changed', t('backend.pin_cancelled'));
    if (failure) throw failure;
    return {
      close,
      validate: async (root, chain) => {
        if (typeof root !== 'string' || !path.isAbsolute(root) || !Array.isArray(chain) || !chain.length || chain.length > 32) {
          throw new BridgeError('invalid_request', 'Invalid submodule pin.');
        }
        const resolved = await manager.realpath(root);
        if (!current() || !manager.isCurrentMutation(snapshot, resolved)) {
          throw new BridgeError('workspace_changed', t('backend.changed_before_pin'));
        }
        if (failure) throw failure;
        let result;
        try { result = await client.validateSubmodulePin(root, chain); }
        catch (error) {
          if (!current()) throw new BridgeError('workspace_changed', t('backend.pin_cancelled'));
          throw error;
        }
        const after = await manager.realpath(root);
        if (!current() || !manager.isCurrentMutation(snapshot, resolved) || after !== resolved) {
          throw new BridgeError('workspace_changed', t('backend.changed_while_pin'));
        }
        return result;
      }
    };
  } catch (error) {
    await close();
    if (manager.disposed || epoch !== manager.validationEpoch || pinEpoch !== manager.pinValidationEpoch) {
      throw new BridgeError('workspace_changed', t('backend.pin_cancelled'));
    }
    throw error;
  }
}

function validatePointerBatch(manager, repo, identity, snapshots) {
  if (typeof repo !== 'string' || !path.isAbsolute(repo) || !isSha256Hex(identity) ||
      !Array.isArray(snapshots) || !snapshots.length || snapshots.length > 128) {
    return Promise.reject(new BridgeError('invalid_request', 'Invalid submodule pointer batch.'));
  }
  const key = JSON.stringify([repo, identity, snapshots, manager.pointerEpoch]);
  const existing = manager.pointerChecks.get(key);
  if (existing) return existing;
  if (manager.activePointerChecks >= 2) {
    return Promise.reject(new BridgeError('busy', t('backend.too_many_pointer_checks')));
  }
  manager.activePointerChecks++;
  const epoch = manager.pointerEpoch;
  const pending = (async () => {
    let client;
    try {
      const snapshot = await manager.mutationSnapshot();
      const resolved = await manager.realpath(repo);
      if (manager.disposed || epoch !== manager.pointerEpoch || !manager.isCurrentMutation(snapshot, resolved)) {
        throw new BridgeError('workspace_changed', t('backend.changed_before_pointers'));
      }
      client = manager.createClient(snapshot.executable, { onStderr: chunk => manager.output?.append(chunk), timeoutMs: 30000 });
      manager.pointerClients.add(client);
      await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
      if (manager.disposed || epoch !== manager.pointerEpoch || !manager.isCurrentMutation(snapshot, resolved)) {
        throw new BridgeError('workspace_changed', t('backend.changed_before_pointers'));
      }
      const result = await client.submodulePointerValidateBatch(repo, identity, snapshots);
      if (manager.disposed || epoch !== manager.pointerEpoch || !manager.isCurrentMutation(snapshot, resolved) ||
          await manager.realpath(repo) !== resolved || !manager.isCurrentMutation(snapshot, resolved)) {
        throw new BridgeError('workspace_changed', t('backend.changed_while_pointers'));
      }
      if (!result || !Array.isArray(result.results) || result.results.length !== snapshots.length ||
          result.results.some(item => !item || typeof item.valid !== 'boolean' ||
            (!item.valid && (typeof item.code !== 'string' || typeof item.message !== 'string')))) {
        throw new BridgeError('protocol_error', 'Gitpane returned invalid submodule pointer checks.');
      }
      return result;
    } catch (error) {
      if (manager.disposed || epoch !== manager.pointerEpoch) {
        throw new BridgeError('workspace_changed', t('backend.pointer_cancelled'));
      }
      throw error;
    } finally {
      try {
        if (client) await client.shutdown({ immediate: true, closeStreams: true });
      } finally {
        if (client) manager.pointerClients.delete(client);
        manager.activePointerChecks--;
      }
    }
  })();
  manager.pointerChecks.set(key, pending);
  pending.finally(() => { if (manager.pointerChecks.get(key) === pending) manager.pointerChecks.delete(key); }).catch(() => {});
  return pending;
}

async function openPreviewFetchSession(manager) {
  const snapshot = await manager.mutationSnapshot();
  let failure;
  const client = manager.createClient(snapshot.executable, {
    onStderr: chunk => manager.output?.append(chunk),
    onFailure: error => { failure ||= error; },
    timeoutMs: 45000
  });
  manager.fetchClients.add(client);
  let closing;
  const close = () => {
    if (closing) return closing;
    closing = (async () => {
      try { await client.shutdown(); }
      finally { manager.fetchClients.delete(client); }
    })();
    return closing;
  };
  try {
    await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
    if (manager.disposed || snapshot.generation !== manager.generation) {
      throw new BridgeError('workspace_changed', t('backend.changed_before_fetch'));
    }
    if (failure) throw failure;
    return {
      close,
      preview: async repo => {
        const repoPath = await manager.realpath(repo);
        if (closing || !manager.isCurrentMutation(snapshot, repoPath)) {
          throw new BridgeError('workspace_changed', t('backend.changed_before_fetch'));
        }
        if (failure) throw failure;
        const result = await client.previewFetch(repoPath);
        const currentPath = await manager.realpath(repo);
        if (closing || !manager.isCurrentMutation(snapshot, repoPath) || currentPath !== repoPath) {
          throw new BridgeError('workspace_changed', t('backend.changed_while_fetch'));
        }
        return result;
      }
    };
  } catch (error) {
    await close();
    throw error;
  }
}

async function readExternalStatus(manager, repo, selection, current) {
  const snapshot = await manager.mutationSnapshot();
  if (manager.externalStatusClients.size >= 4) throw new BridgeError('busy', t('backend.too_many_worktree_checks'));
  const client = manager.createClient(snapshot.executable, { onStderr: chunk => manager.output?.append(chunk), abortOnTimeout: true });
  manager.externalStatusClients.add(client);
  try {
    await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
    if (snapshot.generation !== manager.generation || !current()) {
      throw new BridgeError('stale_target', t('backend.worktree_unavailable'));
    }
    const result = await client.request('external_worktree_read', { selection, method: 'status',
      params: { repo, include_worktrees: false, summary_only: true, watched_paths: [] } });
    if (snapshot.generation !== manager.generation || !current()) {
      throw new BridgeError('stale_target', t('backend.worktree_unavailable'));
    }
    return result;
  } catch (error) {
    if (manager.disposed || snapshot.generation !== manager.generation || !current()) {
      throw new BridgeError('stale_target', t('backend.worktree_unavailable'));
    }
    throw error;
  } finally {
    manager.externalStatusClients.delete(client);
    client.dispose({ immediate: true });
  }
}

module.exports = {
  openPinValidationSession,
  openPreviewFetchSession,
  readExternalStatus,
  validatePointerBatch
};
