'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { createLimiter } = require('../src/shared');
const { BridgeError } = require('../src/bridge-client');
const { openPinValidationSession, readExternalStatus, validatePointerBatch } = require('../src/backend-workers');
const { openChangesSession } = require('../src/changes-session');
const { SubmoduleProvider } = require('../src/submodule-provider');
const { WorkspaceRepositories } = require('../src/workspace-repositories');

test('createLimiter prevents queued tasks from running if disposed between release and wake', async () => {
  const limiter = createLimiter(1);
  let releaseFirst, secondRan = false;
  const first = limiter.run(() => new Promise(resolve => { releaseFirst = resolve; }));
  const second = limiter.run(async () => { secondRan = true; return 'ran'; });
  await Promise.resolve();
  releaseFirst();
  await Promise.resolve();
  limiter.dispose(Object.assign(new Error('disposed'), { code: 'disposed' }));
  await first;
  await assert.rejects(second, error => error.code === 'disposed');
  assert.equal(secondRan, false);
});

test('worker cancellation maps disposed clients to workspace_changed or stale_target and survives shutdown errors', async () => {
  const root = path.resolve('/workspace');
  const repo = path.join(root, 'repo');
  let generation = 1;
  let pinEpoch = 0;
  let pointerEpoch = 0;
  const manager = {
    disposed: false,
    get generation() { return generation; },
    validationEpoch: 0,
    get pinValidationEpoch() { return pinEpoch; },
    pinValidationClient: undefined,
    pinValidationActive: false,
    get pointerEpoch() { return pointerEpoch; },
    pointerClients: new Set(),
    pointerChecks: new Map(),
    activePointerChecks: 0,
    verifyClients: new Set(),
    externalSelections: new Map(),
    externalStatusClients: new Set(),
    mutationSnapshot: async () => ({ executable: '/fake/gitpane', roots: [root], rootIdentities: ['a'.repeat(64)], rootSources: [root], generation }),
    isCurrentMutation: snapshot => snapshot.generation === generation && !manager.disposed,
    realpath: async value => value,
    createClient: undefined
  };

  // openPinValidationSession().validate() maps disposal on cancelPinValidation to workspace_changed
  manager.createClient = () => ({
    async initialize() { return { version: 1 }; },
    async validateSubmodulePin() {
      pinEpoch++;
      throw new BridgeError('disposed', 'Gitpane service has been disposed.');
    },
    async shutdown() {}
  });
  const pinSession = await openPinValidationSession(manager);
  await assert.rejects(
    pinSession.validate(repo, [{ path: 'child', parent_identity: '1'.repeat(64), child_identity: '2'.repeat(64) }]),
    error => error.code === 'workspace_changed'
  );
  await pinSession.close();
  assert.equal(manager.pinValidationActive, false);

  // validatePointerBatch maps disposal on cancel to workspace_changed and releases counter even on shutdown failure
  manager.createClient = () => ({
    async initialize() { return { version: 1 }; },
    async submodulePointerValidateBatch() {
      pointerEpoch++;
      throw new BridgeError('disposed', 'Gitpane service has been disposed.');
    },
    async shutdown() {}
  });
  await assert.rejects(
    validatePointerBatch(manager, repo, 'a'.repeat(64), [{ record: { path: 'sub' } }]),
    error => error.code === 'workspace_changed'
  );
  assert.equal(manager.activePointerChecks, 0);
  assert.equal(manager.pointerClients.size, 0);

  manager.createClient = () => ({
    async initialize() { return { version: 1 }; },
    async submodulePointerValidateBatch() { return { results: [{ valid: true }] }; },
    async shutdown() { throw new Error('shutdown failed'); }
  });
  await assert.rejects(
    validatePointerBatch(manager, repo, 'a'.repeat(64), [{ record: { path: 'sub' } }]),
    /shutdown failed/
  );
  assert.equal(manager.activePointerChecks, 0);
  assert.equal(manager.pointerClients.size, 0);

  // readExternalStatus maps disposal on reconfigure to stale_target
  const currentGen = generation;
  manager.createClient = () => ({
    async initialize() { return { version: 1 }; },
    async request() {
      generation++;
      throw new BridgeError('disposed', 'Gitpane service has been disposed.');
    },
    dispose() {}
  });
  await assert.rejects(
    readExternalStatus(manager, repo, { repo }, () => generation === currentGen),
    error => error.code === 'stale_target'
  );
  assert.equal(manager.externalStatusClients.size, 0);

  // openChangesSession maps disposal on reconfigure to workspace_changed
  manager.createClient = () => ({
    async initialize() { return { version: 1 }; },
    async beginChanges() {
      generation++;
      throw new BridgeError('disposed', 'Gitpane service has been disposed.');
    },
    dispose() {}
  });
  const changesSession = await openChangesSession(manager, repo);
  await assert.rejects(changesSession.begin(), error => error.code === 'workspace_changed');
  changesSession.close();
  assert.equal(manager.verifyClients.size, 0);
});

test('SubmoduleProvider graph watch and WorkspaceRepositories suppress workspace_changed during reconfigure', async t => {
  const errors = [];
  const vscode = {
    Uri: { file: value => ({ scheme: 'file', fsPath: value, toString: () => value }) },
    window: { async showErrorMessage(message) { errors.push(message); } }
  };
  const tree = { onDidChangeTreeData: () => ({ dispose() {} }), changed() {}, backendGeneration: 1 };
  const provider = new SubmoduleProvider(tree, {}, { repositories: [] }, {
    vscode,
    openGraph: async (_child, _current, validate) => {
      await assert.rejects(validate(), error => error.code === 'workspace_changed');
    }
  });
  t.after(() => provider.clearGraphWatch());
  await provider.openGuardedGraph({}, { record: { path: 'sub', group: 'working' } }, () => true, async () => {
    throw Object.assign(new Error('Submodule validation was cancelled.'), { code: 'workspace_changed' });
  });
  provider.graphWatch.retryAt = 0;
  provider.scheduleGraphCheck();
  await new Promise(resolve => setTimeout(resolve, 560));
  assert.deepEqual(errors, [], 'workspace_changed in scheduleGraphCheck must not pop an error toast');

  const backend = { generation: 1 };
  const repoPath = path.resolve('/tmp');
  const saved = { version: 1, repositories: [{ source: repoPath, path: repoPath, dev: '1', ino: '2', repo_identity: '1'.repeat(64) }] };
  const repoTree = {
    backendGeneration: 1,
    onDidChangeTreeData: () => ({ dispose() {} }),
    changed() {},
    repositoryToken: () => 1,
    isCurrentRepository: () => true,
    isPathInWorkspace: () => true
  };
  const wsRepos = new WorkspaceRepositories(
    repoTree, backend, { repositories: [], async openRepository() {} },
    { get: () => saved, async update() {} }, vscode,
    { hasOpening: () => false },
    { restoreDelayMs: 0, retryDelayMs: 5000 }
  );
  t.after(() => wsRepos.dispose());
  let openCalls = 0;
  wsRepos.open = async () => {
    openCalls++;
    backend.generation++;
    throw Object.assign(new Error('Workspace changed'), { code: 'workspace_changed' });
  };
  wsRepos.setVisible(true);
  const deadline = Date.now() + 2000;
  while (openCalls < 1) {
    if (Date.now() > deadline) throw new Error('WorkspaceRepositories restore did not run');
    await new Promise(resolve => setTimeout(resolve, 10));
  }
  await new Promise(resolve => setTimeout(resolve, 25));
  assert.equal(wsRepos.error, undefined, 'workspace_changed during restore must not set a sidebar error');
});

test('GraphProvider treats workspace_changed during pollRevision and validateGraph as a transient retry', async () => {
  const Module = require('node:module');
  const event = () => ({ dispose() {} });
  const vscode = {
    ViewColumn: { Active: 1 },
    Uri: { file: value => ({ scheme: 'file', fsPath: value, toString: () => value }), joinPath: (...parts) => parts.join('/') },
    window: { createWebviewPanel() {}, showErrorMessage() {} },
    workspace: { getConfiguration: () => ({ get: (_k, d) => d }), onDidChangeConfiguration: event }
  };
  const original = Module._load;
  let GraphProvider;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : original.call(this, name, ...args); };
    ({ GraphProvider } = require('../src/graph-provider'));
  } finally { Module._load = original; }
  const repo = { rootUri: { scheme: 'file', fsPath: '/workspace/repo', toString: () => 'file:/workspace/repo' } };
  const posted = [];
  const backend = {
    generation: 1,
    async graphRevision() { throw Object.assign(new Error('Workspace changed'), { code: 'workspace_changed' }); }
  };
  const git = { repositories: [repo] };
  const tree = {
    backend,
    isCurrentRepository: () => true,
    isVisible: () => true,
    repositoryToken: () => 1,
    git,
    onDidChangeTreeData: event
  };
  const graph = new GraphProvider(tree, backend, git, '/extension');
  graph.ready = true;
  graph.repo = repo;
  graph.repoKey = repo.rootUri.toString();
  graph.repoToken = 1;
  graph.revision = 'rev-1';
  graph.panel = { visible: true, webview: { postMessage: msg => posted.push(msg) } };
  graph.schedulePoll = () => {};
  await graph.pollRevision();
  assert.equal(graph.retryBackoff, false, 'workspace_changed must not enter retry backoff');
  assert.equal(posted.some(msg => msg.error), false, 'workspace_changed must not post a graph error banner');
});
