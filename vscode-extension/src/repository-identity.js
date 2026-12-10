'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { isSha256Hex, sameOrInside } = require('./shared');

function directoryIdentity(value) {
  try {
    const real = fs.realpathSync.native(value);
    const stat = fs.statSync(real, { bigint: true });
    if (!stat.isDirectory()) return undefined;
    return { path: process.platform === 'win32' ? real.toLowerCase() : real, dev: stat.dev, ino: stat.ino };
  } catch { return undefined; }
}

function sameIdentity(a, b) {
  return !!a && !!b && a.path === b.path && a.dev === b.dev && a.ino === b.ino;
}

function identityKey(identity) {
  return identity && `${identity.path}\0${identity.dev}\0${identity.ino}`;
}

function compareWorktreeAnchors(a, b) {
  return Number(a.kind === 'worktree') - Number(b.kind === 'worktree') ||
    a.rootUri.fsPath.localeCompare(b.rootUri.fsPath);
}

function describeBackendStatusError(status) {
  const count = value => Number.isSafeInteger(value) && value >= 0;
  if (!status || typeof status !== 'object' || Array.isArray(status)) return 'status payload is not an object';
  if (typeof status.common_dir !== 'string' || !path.isAbsolute(status.common_dir)) return 'missing or invalid common_dir';
  if (typeof status.branch !== 'string') return 'missing or invalid branch';
  if (typeof status.is_dirty !== 'boolean') return 'missing or invalid is_dirty';
  if (!count(status.ahead) || !count(status.behind)) return 'missing or invalid ahead/behind counts';
  if (!Array.isArray(status.stashes)) return 'missing or invalid stashes';
  if (!Array.isArray(status.worktrees) ||
      !status.worktrees.every(item => item && typeof item.path === 'string' && path.isAbsolute(item.path))) {
    return 'invalid worktrees entry';
  }
  if (status.external_worktrees !== undefined) {
    if (!Array.isArray(status.external_worktrees)) return 'invalid external_worktrees list';
    for (const item of status.external_worktrees) {
      const validIdentity = isSha256Hex(item?.identity) ||
        (item?.identity === null && typeof item.status_error === 'string' && item.status_error.length > 0);
      const validError = item?.status_error === undefined ||
        (typeof item.status_error === 'string' && item.status_error.length > 0);
      const validPrunable = item?.prunable === undefined || typeof item.prunable === 'boolean';
      if (!item || typeof item.path !== 'string' || !path.isAbsolute(item.path) ||
          !validIdentity || !validError || !validPrunable) {
        return 'invalid external_worktrees entry';
      }
    }
  }
  if (typeof status.has_dirty_submodules !== 'boolean' || typeof status.has_unpushed_submodules !== 'boolean') {
    return 'missing or invalid submodule flags';
  }
  if (!Array.isArray(status.files)) return 'missing or invalid files';
  if (!Array.isArray(status.watched_errors)) return 'missing or invalid watched_errors';
  if (!count(status.file_count_lower_bound) || typeof status.files_truncated !== 'boolean') {
    return 'missing or invalid compact file summary';
  }
  return undefined;
}

function validBackendStatus(status) {
  return !describeBackendStatusError(status);
}

function buildWorkspaceView(tree) {
  const identities = new Map();
  const identify = value => {
    if (!identities.has(value)) identities.set(value, directoryIdentity(value));
    return identities.get(value);
  };
  const roots = [...tree.workspaceIdentities].flatMap(([source, identity]) =>
    sameIdentity(identity, identify(source)) ? [identity] : []);
  const insideWorkspace = identity => !!identity && roots.some(root => sameOrInside(root.path, identity.path));
  const records = [];
  const byIdentity = new Map();
  const recordsByKey = new Map();
  const groups = new Map();
  for (const repo of tree.git.repositories) {
    if (repo.rootUri.scheme !== 'file') continue;
    const key = repo.rootUri.toString();
    const identity = identify(repo.rootUri.fsPath);
    if (!sameIdentity(identity, tree.repositoryIdentities.get(key)) || !insideWorkspace(identity)) continue;
    const status = tree.backendStatuses.get(key);
    const common = typeof status?.common_dir === 'string' && path.isAbsolute(status.common_dir)
      ? identify(status.common_dir) : undefined;
    const explicit = roots.some(root => sameIdentity(root, identity));
    const record = { repo, key, identity, status, common, explicit };
    records.push(record);
    recordsByKey.set(key, record);
    if (!byIdentity.has(identityKey(identity))) byIdentity.set(identityKey(identity), record);
    if (common) {
      const groupKey = identityKey(common);
      if (!groups.has(groupKey)) groups.set(groupKey, []);
      groups.get(groupKey).push(record);
    }
  }
  for (const group of groups.values()) group.sort((a, b) => compareWorktreeAnchors(a.repo, b.repo));
  const worktrees = new Map();
  const children = new Map();
  const nested = new Set();
  for (const record of records) {
    if (!record.status?.worktrees.length || (record.common && groups.get(identityKey(record.common))[0] !== record)) continue;
    const seen = new Set();
    for (const item of record.status.worktrees) {
      const identity = identify(item.path);
      const key = identityKey(identity);
      if (!insideWorkspace(identity) || sameIdentity(identity, record.identity) || seen.has(key)) continue;
      seen.add(key);
      const candidate = byIdentity.get(key);
      const child = candidate && sameIdentity(record.common, candidate.common) ? candidate : undefined;
      if (child?.explicit) continue;
      if (!worktrees.has(record.key)) worktrees.set(record.key, []);
      worktrees.get(record.key).push(item);
      if (child) {
        if (!children.has(record.key)) children.set(record.key, new Map());
        children.get(record.key).set(item.path, child.repo);
        nested.add(child.key);
      }
    }
  }
  return { records, byIdentity, recordsByKey, identify, worktrees, children, nested };
}

function buildPresentationView(tree) {
  const view = buildWorkspaceView(tree);
  if (!tree.hiddenRepositories) return tree.withSubmodules(view);
  const verifiedToken = value => isSha256Hex(value) ? value : undefined;
  const identities = new Map();
  for (const items of view.worktrees.values()) for (const item of items) {
    const identity = view.identify(item.path);
    const token = verifiedToken(item.repo_identity);
    if (identity && token) identities.set(identityKey(identity), token);
  }
  let pendingHidden = false;
  const records = view.records.filter(record => {
    const token = verifiedToken(record.status?.repo_identity) || identities.get(identityKey(record.identity));
    const hidden = tree.hiddenRepositories.isHidden(record.identity, token);
    if (hidden && token === undefined) pendingHidden = true;
    return !hidden;
  });
  const recordsByKey = new Map(records.map(record => [record.key, record]));
  const worktrees = new Map();
  const nested = new Set();
  for (const record of records) {
    const items = (view.worktrees.get(record.key) || []).filter(item => {
      const token = verifiedToken(item.repo_identity);
      const hidden = tree.hiddenRepositories.isHidden(view.identify(item.path), token);
      if (hidden && token === undefined) pendingHidden = true;
      return !hidden;
    });
    worktrees.set(record.key, items);
    for (const item of items) {
      const child = view.children.get(record.key)?.get(item.path);
      if (child && recordsByKey.has(child.rootUri.toString())) nested.add(child.rootUri.toString());
    }
  }
  return tree.withSubmodules({ ...view, records, recordsByKey, worktrees, nested, pendingHidden });
}

function buildSessionTargets(tree, view) {
  const identify = view.identify || directoryIdentity;
  const entries = new Map();
  const add = (identity, reference) => {
    if (!identity) return;
    if (!entries.has(identity.path)) entries.set(identity.path, []);
    entries.get(identity.path).push(reference);
  };
  for (const record of view.records) {
    add(record.identity, ['repo', record.key, tree.repositoryToken(record.repo), identityKey(record.identity)]);
    for (const worktree of view.worktrees.get(record.key) || []) {
      const identity = identify(worktree.path);
      add(identity, ['worktree', record.key, tree.repositoryToken(record.repo), worktree.path, worktree.branch, identityKey(identity)]);
    }
  }
  return [...entries].sort(([a], [b]) => a.localeCompare(b)).map(([target, references]) => ({
    path: target, references: references.map(value => JSON.stringify(value)).sort()
  }));
}

function buildFetchTargets(tree, view) {
  const identify = view.identify || directoryIdentity;
  const entries = new Map();
  for (const record of view.records) {
    const commonDir = record.status?.common_dir;
    const key = identityKey(record.identity);
    entries.set(key, { path: record.identity.path, commonDir, repoIdentity: record.status?.repo_identity,
      commonIdentity: identityKey(record.common),
      guard: JSON.stringify(['repo', record.key, tree.repositoryToken(record.repo), key,
        identityKey(record.common), record.status?.repo_identity, record.status?.branch]) });
  }
  for (const record of view.records) {
    for (const worktree of view.worktrees.get(record.key) || []) {
      const identity = identify(worktree.path);
      const key = identityKey(identity);
      if (!identity || entries.has(key)) continue;
      entries.set(key, { path: identity.path, commonDir: record.status?.common_dir, repoIdentity: worktree.repo_identity,
        commonIdentity: identityKey(record.common),
        guard: JSON.stringify(['worktree', record.key, tree.repositoryToken(record.repo), key,
          identityKey(record.common), worktree.repo_identity, worktree.path, worktree.branch]) });
    }
  }
  return [...entries.values()].sort((a, b) => a.path.localeCompare(b.path));
}

function isFetchTargetCurrent(tree, target) {
  let parsed;
  try { parsed = JSON.parse(target.guard); } catch { return false; }
  if (!Array.isArray(parsed)) return false;
  const [kind, recordKey] = parsed;
  const repo = tree.git.repositories.find(item => item.rootUri.toString() === recordKey);
  if (!repo || repo.rootUri.scheme !== 'file') return false;
  const identity = directoryIdentity(repo.rootUri.fsPath);
  if (!sameIdentity(identity, tree.repositoryIdentities.get(recordKey)) || !tree.containsIdentity(identity)) return false;
  const status = tree.backendStatuses.get(recordKey);
  const common = typeof status?.common_dir === 'string' && path.isAbsolute(status.common_dir)
    ? directoryIdentity(status.common_dir) : undefined;
  const commonId = identityKey(common);
  if (kind === 'repo') {
    const key = identityKey(identity);
    const guard = JSON.stringify(['repo', recordKey, tree.repositoryToken(repo), key,
      commonId, status?.repo_identity, status?.branch]);
    return identity.path === target.path && status?.common_dir === target.commonDir &&
      status?.repo_identity === target.repoIdentity && commonId === target.commonIdentity && guard === target.guard;
  }
  if (kind === 'worktree') {
    return tree.fetchTargets().some(item => item.path === target.path && item.guard === target.guard &&
      item.commonIdentity === target.commonIdentity && item.commonDir === target.commonDir && item.repoIdentity === target.repoIdentity);
  }
  return false;
}

module.exports = {
  buildFetchTargets,
  buildPresentationView,
  buildSessionTargets,
  buildWorkspaceView,
  compareWorktreeAnchors,
  describeBackendStatusError,
  directoryIdentity,
  identityKey,
  isFetchTargetCurrent,
  sameIdentity,
  validBackendStatus
};
