'use strict';

const { BridgeError } = require('./bridge-client');
const { t } = require('./i18n');

async function openChangesSession(manager, repo) {
  const snapshot = await manager.mutationSnapshot();
  const external = manager.externalSelections.get(repo);
  const repoPath = await manager.realpath(repo);
  const anchor = external ? await manager.realpath(external.selection.repo) : repoPath;
  const valid = () => manager.isCurrentMutation(snapshot, anchor) &&
    (!external || (manager.externalSelections.get(repo) === external && external.guard()));
  if (!valid()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_before'));
  if (manager.verifyClients.size >= 4) throw new BridgeError('busy', t('change.check_busy'));
  let failure;
  const client = manager.createClient(snapshot.executable, {
    onStderr: chunk => manager.output?.append(chunk),
    onFailure: error => { failure ||= error; }
  });
  manager.verifyClients.add(client);
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    manager.verifyClients.delete(client);
    client.dispose({ immediate: true });
  };
  const current = async () => {
    if (closed || !valid()) return false;
    const resolved = await manager.realpath(repo);
    const currentAnchor = external ? await manager.realpath(external.selection.repo) : resolved;
    return !closed && valid() && resolved === repoPath && currentAnchor === anchor;
  };
  const run = async operation => {
    if (!await current()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_before'));
    if (failure) throw failure;
    let result;
    try { result = await operation(); }
    catch (error) {
      if (manager.disposed || closed || !valid()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_while'));
      throw error;
    }
    if (!await current()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_while'));
    return result;
  };
  try {
    await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
    if (!await current()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_before'));
    if (failure) throw failure;
    const externalRead = (method, params) => client.request('external_worktree_read',
      { selection: external.selection, method, params: { repo, ...params } });
    return {
      begin: () => run(() => external ? externalRead('changes_begin', {}) : client.beginChanges(repoPath)),
      next: (id, cursor) => run(() => external ? externalRead('changes_next', { snapshot: id, cursor }) : client.nextChanges(repoPath, id, cursor)),
      find: (id, record) => run(() => external ? externalRead('changes_find', { snapshot: id, path: record.path, group: record.group }) :
        client.findChange(repoPath, id, record.path, record.group)),
      close
    };
  } catch (error) {
    close();
    if (manager.disposed || !valid()) throw new BridgeError('workspace_changed', t('change.check_workspace_changed_before'));
    throw error;
  }
}

module.exports = { openChangesSession };
