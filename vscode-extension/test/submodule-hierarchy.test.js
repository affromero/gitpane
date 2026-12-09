'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const Module = require('node:module');

test('verified submodules follow their immediate visible parent and stale proofs do not hide repositories', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-hierarchy-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const paths = ['parent', 'parent/child', 'parent/child/grand', 'parent/unrelated', 'linked', 'linked/child', 'parent/zulu']
    .map(value => path.join(root, value));
  for (const value of paths) fs.mkdirSync(path.join(value, '.git'), { recursive: true });
  fs.rmdirSync(path.join(paths[1], '.git'));
  fs.writeFileSync(path.join(paths[1], '.git'), 'gitdir: ../.git/modules/child\n');
  const uri = value => ({ scheme: 'file', fsPath: value, toString: () => value });
  const canonical = value => {
    const resolved = fs.realpathSync.native(value);
    return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
  };
  const event = () => ({ dispose() {} });
  const repos = paths.map(value => ({ rootUri: uri(value), state: { onDidChange: event, submodules: [] } }));
  repos[0].state.submodules = [{ path: 'zulu' }, { path: 'child' }, { path: 'unrelated' }];
  repos[1].state.submodules = [{ path: 'grand' }];
  repos[4].kind = 'worktree';
  repos[4].state.submodules = [{ path: 'child' }];
  const vscode = { EventEmitter: class { constructor() { this.event = event; } fire() {} dispose() {} },
    workspace: { workspaceFolders: [{ uri: uri(root) }], onDidChangeWorkspaceFolders: event } };
  const api = { repositories: repos, onDidOpenRepository: event, onDidCloseRepository: event };
  const backend = { state: { status: 'ready' }, onDidChange: event, async validateSubmodulePin(parent, chain) {
    const child = path.join(parent, chain[0].path);
    if (child === canonical(paths[3])) throw Object.assign(new Error('Not registered'), { code: 'stale_target' });
    return { repos: [parent, child] };
  } };
  const original = Module._load;
  let RepositoryTree;
  delete require.cache[require.resolve('../src/repository-tree')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : original.call(this, name, ...args); };
    ({ RepositoryTree } = require('../src/repository-tree'));
  } finally { Module._load = original; }
  const tree = new RepositoryTree(api, { appendLine() {} }, backend);
  t.after(() => tree.dispose());
  repos.forEach((repo, index) => tree.backendStatuses.set(paths[index], {
    repo_identity: String(index + 1).repeat(64), common_dir: path.join(index === 4 ? paths[0] : paths[index], '.git'),
    worktrees: index === 0 ? [{ path: paths[4], branch: 'linked' }] : []
  }));
  await tree.submoduleHierarchy.refresh();
  let view = tree.presentationView();
  for (const order of ['workspace', 'alphabetical', 'reverse', 'dirty']) {
    tree.setSortOrder(order);
    tree.sortRanks = new Map((order === 'reverse' ? [paths[1], paths[6]] : [paths[6], paths[1]])
      .map((key, rank) => [key, rank]));
    assert.deepEqual(tree.presentationView().submodules.get(paths[0]),
      order === 'reverse' ? [paths[6], paths[1]] : [paths[1], paths[6]]);
  }
  assert.deepEqual(view.submodules.get(paths[1]), [paths[2]]);
  assert.deepEqual(view.submodules.get(paths[4]), [paths[5]]);
  assert.equal(view.nested.has(paths[3]), false, 'a nested repository without a gitlink stays at the root');
  assert.equal(view.nested.has(paths[4]), true, 'the linked worktree remains under its anchor');
  const validate = backend.validateSubmodulePin;
  let release;
  backend.validateSubmodulePin = async (...args) => {
    if (!release) await new Promise(resolve => { release = resolve; });
    return validate(...args);
  };
  const refreshing = tree.submoduleHierarchy.refresh();
  assert.equal(tree.presentationView().nested.has(paths[1]), true, 'a refresh retains the previous verified relationship');
  release();
  await refreshing;
  backend.validateSubmodulePin = validate;
  tree.contentRevisions.set(paths[3], 1);
  assert.equal(tree.presentationView().nested.has(paths[1]), true, 'unrelated repository updates do not flatten the hierarchy');
  tree.hiddenRepositories = { isHidden: identity => identity?.path === canonical(paths[0]) };
  view = tree.presentationView();
  assert.equal(view.nested.has(paths[1]), false, 'a child remains visible when its parent is hidden');
  assert.deepEqual(view.submodules.get(paths[1]), [paths[2]]);
  tree.hiddenRepositories = undefined;
  tree.contentRevisions.set(paths[1], 1);
  view = tree.presentationView();
  assert.equal(view.nested.has(paths[1]), true, 'a state change retains the relationship until it can be rechecked');
  repos[0].state.submodules = [];
  await tree.submoduleHierarchy.refresh();
  assert.equal(tree.presentationView().nested.has(paths[1]), false, 'a removed registration no longer groups the child');
  vscode.workspace.workspaceFolders.push({ uri: uri(paths[1]) });
  tree.updateWorkspacePaths();
  await tree.submoduleHierarchy.refresh();
  view = tree.presentationView();
  assert.equal(view.nested.has(paths[1]), false, 'an explicit workspace folder remains a root');
  assert.deepEqual(view.submodules.get(paths[1]), [paths[2]], 'an explicit root retains its own children');
});

test('submodule hierarchy serializes validations across overlapping refreshes and retries transient busy', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-hierarchy-busy-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const parent = path.join(root, 'parent');
  fs.mkdirSync(path.join(parent, '.git'), { recursive: true });
  const children = Array.from({ length: 5 }, (_, index) => {
    const child = path.join(parent, `sub${index + 1}`);
    fs.mkdirSync(child, { recursive: true });
    fs.writeFileSync(path.join(child, '.git'), `gitdir: ../.git/modules/sub${index + 1}\n`);
    return child;
  });
  const uri = value => ({ scheme: 'file', fsPath: value, toString: () => value });
  const event = () => ({ dispose() {} });
  const repos = [parent, ...children].map(value => ({
    rootUri: uri(value),
    state: { onDidChange: event, submodules: value === parent ? children.map((_, i) => ({ path: `sub${i + 1}` })) : [] }
  }));
  const vscode = { EventEmitter: class { constructor() { this.event = event; } fire() {} dispose() {} },
    workspace: { workspaceFolders: [{ uri: uri(root) }], onDidChangeWorkspaceFolders: event } };
  const api = { repositories: repos, onDidOpenRepository: event, onDidCloseRepository: event };
  let active = 0, maxConcurrent = 0, mode = 'ok';
  const backend = {
    state: { status: 'ready' },
    onDidChange: event,
    async validateSubmodulePin(parentPath, chain) {
      active++;
      maxConcurrent = Math.max(maxConcurrent, active);
      try {
        await new Promise(resolve => setTimeout(resolve, 10));
        if (mode === 'transient-busy') {
          mode = 'ok';
          throw Object.assign(new Error('Too many submodule checks are running. Try again.'), { code: 'busy' });
        }
        if (mode === 'workspace-changed') {
          throw Object.assign(new Error('Workspace changed while validating the submodule pin.'), { code: 'workspace_changed' });
        }
        if (mode === 'persistent-busy') {
          throw Object.assign(new Error('Too many submodule checks are running. Try again.'), { code: 'busy' });
        }
        return { repos: [parentPath, path.join(parentPath, chain[0].path)] };
      } finally { active--; }
    }
  };
  const original = Module._load;
  let RepositoryTree;
  delete require.cache[require.resolve('../src/repository-tree')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : original.call(this, name, ...args); };
    ({ RepositoryTree } = require('../src/repository-tree'));
  } finally { Module._load = original; }
  const tree = new RepositoryTree(api, { appendLine() {} }, backend);
  t.after(() => tree.dispose());
  repos.forEach((repo, index) => tree.backendStatuses.set(repo.rootUri.toString(), {
    repo_identity: String(index + 1).repeat(64), common_dir: path.join(repo.rootUri.fsPath, '.git'), worktrees: []
  }));

  await Promise.all([
    tree.submoduleHierarchy.refresh(),
    tree.submoduleHierarchy.refresh(),
    tree.submoduleHierarchy.refresh()
  ]);
  assert.equal(maxConcurrent, 1, 'overlapping refreshes must serialize validation calls');
  assert.equal(tree.submoduleHierarchy.error, undefined);
  assert.equal(tree.presentationView().submodules.get(parent)?.length, 5);

  mode = 'workspace-changed';
  await tree.submoduleHierarchy.refresh();
  assert.equal(tree.submoduleHierarchy.error, undefined, 'workspace_changed does not surface a hierarchy error');
  assert.equal(tree.presentationView().submodules.get(parent)?.length, 5, 'workspace_changed preserves verified edges');

  mode = 'transient-busy';
  const sub6 = path.join(parent, 'sub6');
  fs.mkdirSync(sub6, { recursive: true });
  fs.writeFileSync(path.join(sub6, '.git'), 'gitdir: ../.git/modules/sub6\n');
  const sub6Repo = { rootUri: uri(sub6), state: { onDidChange: event, submodules: [] } };
  repos.push(sub6Repo);
  repos[0].state.submodules.push({ path: 'sub6' });
  tree.observe(sub6Repo);
  tree.backendStatuses.set(sub6, {
    repo_identity: '6'.repeat(64), common_dir: path.join(sub6, '.git'), worktrees: []
  });
  await tree.submoduleHierarchy.refresh();
  assert.equal(tree.submoduleHierarchy.error, undefined, 'transient busy does not immediately surface an error');
  assert.equal(tree.presentationView().submodules.get(parent)?.length, 5, 'transient busy preserves previously verified edges');
  const deadline = Date.now() + 2000;
  while (tree.presentationView().submodules.get(parent)?.length !== 6) {
    if (Date.now() > deadline) throw new Error('Timed out waiting for busy retry to commit the new submodule edge');
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  assert.equal(tree.submoduleHierarchy.error, undefined);
  assert.equal(tree.presentationView().submodules.get(parent)?.length, 6, 'retry commits updated hierarchy edges');

  mode = 'persistent-busy';
  await tree.submoduleHierarchy.refresh();
  const errorDeadline = Date.now() + 3000;
  while (!tree.submoduleHierarchy.error) {
    if (Date.now() > errorDeadline) throw new Error('Persistent busy error was not reported after retries');
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  assert.match(tree.submoduleHierarchy.error, /Too many submodule checks are running/);
});
