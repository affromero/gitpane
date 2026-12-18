'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { spawn } = require('node:child_process');
const { BackendManager } = require('../src/backend-manager');
const { BridgeClient } = require('../src/bridge-client');

const server = String.raw`
const readline = require('node:readline');
let roots = [];
let sources = [];
function send(value) { process.stdout.write(JSON.stringify(value) + '\n'); }
readline.createInterface({input: process.stdin}).on('line', line => {
  const request = JSON.parse(line);
  if (request.method === 'initialize') {
    roots = request.params.workspace_roots;
    sources = request.params.workspace_root_sources || roots;
    send({id: request.id, result: {version: 1, capabilities: {unique_changes_snapshots: true}}});
  } else if (request.method === 'workspace_root_identities') {
    send({id: request.id, result: {roots: roots.map((value, index) => ({path: value, source: sources[index], identity: 'a'.repeat(64)}))}});
  } else if (request.method === 'changes_begin') {
    send({id: request.id, result: {snapshot: 'snap-1', revision: 'a'.repeat(64), cursor: 0, previous_cursor: null, next_cursor: 1, changes: []}});
  } else if (request.method === 'changes_next') {
    send({id: request.id, result: {snapshot: request.params.snapshot, revision: 'a'.repeat(64), cursor: request.params.cursor, previous_cursor: 0, next_cursor: null, changes: []}});
  } else if (request.method === 'submodule_pin_validate') {
    send({id: request.id, result: {repos: [request.params.root, pathJoin(request.params.root, request.params.chain[0].path)]}});
  } else if (request.method === 'repo_fetch_preview') {
    send({id: request.id, result: {repo_identity: 'a'.repeat(64), fetch_token: 'b'.repeat(64)}});
  } else {
    send({id: request.id, result: {method: request.method, roots}});
  }
});
function pathJoin(a, b) { return require('node:path').join(a, b); }
`;

class EventEmitter {
  constructor() {
    this.listeners = new Set();
    this.event = listener => {
      this.listeners.add(listener);
      return { dispose: () => this.listeners.delete(listener) };
    };
  }
  fire(value) { for (const listener of this.listeners) listener(value); }
  dispose() { this.listeners.clear(); }
}

function workspacePath(value) {
  const absolute = path.resolve(value);
  return process.platform === 'win32' ? absolute.toLowerCase() : absolute;
}

function fixture() {
  const folders = new EventEmitter();
  const configuration = new EventEmitter();
  const root = workspacePath('workspace');
  const workspace = {
    workspaceFolders: [{ uri: { scheme: 'file', fsPath: root } }],
    getConfiguration: () => ({ get: name => name === 'sessionBackend' ? 'auto' : '' }),
    onDidChangeWorkspaceFolders: folders.event,
    onDidChangeConfiguration: configuration.event
  };
  const clients = [];
  const manager = new BackendManager({ extensionPath: path.resolve('extension') }, {
    vscode: { EventEmitter, workspace },
    realpath: async value => path.resolve(value),
    stat: async () => ({ isDirectory: () => true, dev: 1, ino: 1 }),
    createClient: (executable, callbacks) => {
      const client = new BridgeClient(executable, {
        ...callbacks,
        spawn: () => spawn(process.execPath, ['-e', server], { stdio: ['pipe', 'pipe', 'pipe'] })
      });
      clients.push(client);
      return client;
    }
  });
  return {
    manager, root, clients,
    setFolders(values) {
      workspace.workspaceFolders = values.map(value => ({ uri: { scheme: 'file', fsPath: value } }));
      folders.fire({});
    }
  };
}

test('reentrant onDidChange listener during reconfigure waits for client initialization instead of failing not_initialized', async t => {
  const { manager, root, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const nextRoot = workspacePath('next-workspace');
  let listenerRequest;
  const sub = manager.onDidChange(state => {
    if (state.status === 'initializing' && !listenerRequest) {
      listenerRequest = manager.status(path.join(nextRoot, 'repo'), false);
    }
  });
  t.after(() => sub.dispose());
  setFolders([nextRoot]);
  const result = await listenerRequest;
  assert.equal(result.method, 'status');
  assert.deepEqual(result.roots, [nextRoot]);
});

test('aborted main client rejects ready and subsequent requests with the real failure and recovers on retry', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  const dead = manager.client;
  const closed = dead.closed;
  dead.child.kill();
  await closed;
  assert.equal(manager.state.status, 'error');
  assert.equal(manager.state.error.code, 'service_exited');
  await assert.rejects(manager.ready(), error => error.code === 'service_exited');
  await assert.rejects(manager.inspectSubmodule(repo, 'child'), error => error.code === 'service_exited');
  assert.equal(manager.state.error.code, 'service_exited', 'subsequent requests must not overwrite the original failure with not_initialized');
  await manager.retry();
  assert.equal(manager.state.status, 'ready');
  assert.equal((await manager.inspectSubmodule(repo, 'child')).method, 'submodule_inspect');
});

test('main client abort during post-handshake workspace verification never marks backend ready', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const realWorkspaceRoots = manager.workspaceRoots.bind(manager);
  let calls = 0;
  manager.workspaceRoots = async generation => {
    calls++;
    if (calls === 2) {
      const closed = manager.client.closed;
      manager.client.child.kill();
      await closed;
    }
    return realWorkspaceRoots(generation);
  };
  await assert.rejects(manager.reconfigure(), error => error.code === 'service_exited');
  assert.equal(manager.state.status, 'error');
  assert.equal(manager.state.error.code, 'service_exited');
  await assert.rejects(manager.status(path.join(root, 'repo'), false), error => error.code === 'service_exited');
});

test('dedicated changes session surfaces service_exited instead of not_initialized when its worker exits between pages', async t => {
  const { manager, root, clients } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  const session = await manager.openChangesSession(repo);
  t.after(() => session.close());
  const sessionClient = clients.at(-1);
  const first = await session.begin();
  assert.equal(first.snapshot, 'snap-1');
  const closed = sessionClient.closed;
  sessionClient.child.kill();
  await closed;
  await assert.rejects(session.next(first.snapshot, 1), error => error.code === 'service_exited');
});

test('pin validation and preview fetch sessions surface service_exited instead of not_initialized after a mid-session exit', async t => {
  const { manager, root, clients } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');

  const pinSession = await manager.openPinValidationSession();
  t.after(() => pinSession.close());
  const pinClient = clients.at(-1);
  const pinClosed = pinClient.closed;
  pinClient.child.kill();
  await pinClosed;
  await assert.rejects(
    pinSession.validate(repo, [{ path: 'child', parent_identity: 'a'.repeat(64), child_identity: 'b'.repeat(64) }]),
    error => error.code === 'service_exited'
  );
  await pinSession.close();

  const fetchSession = await manager.openPreviewFetchSession();
  t.after(() => fetchSession.close());
  const fetchClient = clients.at(-1);
  const fetchClosed = fetchClient.closed;
  fetchClient.child.kill();
  await fetchClosed;
  await assert.rejects(fetchSession.preview(repo), error => error.code === 'service_exited');
  await fetchSession.close();
});
