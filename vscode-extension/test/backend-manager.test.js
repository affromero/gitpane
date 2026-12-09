'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs/promises');
const fsSync = require('node:fs');
const os = require('node:os');
const { spawn, spawnSync } = require('node:child_process');
const { BackendManager, normalizeWorkspacePath } = require('../src/backend-manager');
const { BridgeClient } = require('../src/bridge-client');
const { ComparisonService } = require('../src/comparison-service');
const { isolatedGitEnv } = require('./integration/git-env');

test('Windows workspace identities compare ordinary and extended drive and UNC paths', () => {
  assert.equal(normalizeWorkspacePath(String.raw`\\?\C:\Work\Repo`, 'win32'), normalizeWorkspacePath(String.raw`c:\work\repo`, 'win32'));
  assert.equal(normalizeWorkspacePath(String.raw`\\?\UNC\Server\Share\Repo`, 'win32'), normalizeWorkspacePath(String.raw`\\server\share\repo`, 'win32'));
  assert.notEqual(normalizeWorkspacePath(String.raw`\\?\UNC\Server\Share\Repo`, 'win32'), normalizeWorkspacePath(String.raw`\\server\other\repo`, 'win32'));
});

test('restoring a diff with an older backend explains that an update is required', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  manager.gitApi = { git: { path: process.execPath, env: {} } };
  const session = await manager.gitSideSession(root);
  manager.gitContentWorkers.run = async () => { throw Object.assign(new Error('unknown field `regular_only`'), { code: 'invalid_request' }); };
  await assert.rejects(manager.gitSideOperation(session, 'a'.repeat(64),
    { kind: 'verified_content', ref: ':0', path: 'file', regular_only: true }),
  error => error.code === 'unsupported_backend' && /update.*backend/i.test(error.message));
});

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
    send({id: request.id, result: {version: 1, capabilities: {liveness_worker: true, unique_changes_snapshots: true,
      launcher_choices_worker: process.env.GITPANE_TEST_LAUNCHER_CAPABILITY !== '0'}}});
  } else if (request.method === 'workspace_root_identities') {
    send({id: request.id, result: {roots: roots.map((path, index) => ({path, source: sources[index], identity: 'a'.repeat(64)}))}});
  } else if (request.method === 'status' && request.params.repo.endsWith('slow')) {
    const snapshot = [...roots];
    setTimeout(() => send({id: request.id, result: {roots: snapshot}}), 100);
  } else if (request.method === 'status' && request.params.repo.endsWith('bad')) {
    send({id: request.id, error: {code: 'repository_error', message: 'Repository unavailable'}});
  } else if (request.method === 'status' && request.params.repo.endsWith('unsupported')) {
    send({id: request.id, error: {code: 'invalid_request', message: 'unknown field summary_only'}});
  } else if (request.method === 'graph' && request.params.repo.endsWith('bad')) {
    send({id: request.id, error: {code: 'repository_error', message: 'Graph unavailable'}});
  } else if (request.method === 'worktree_plan' && request.params.branch === 'bad branch') {
    send({id: request.id, error: {code: 'invalid_request', message: 'invalid branch name'}});
  } else if (request.method === 'worktree_plan' && request.params.branch === 'offline') {
    process.exit(1);
  } else if (request.method === 'submodule_inspect' && request.params.path === 'missing') {
    send({id: request.id, error: {code: 'repository_error', message: 'Submodule unavailable'}});
  } else if (request.method === 'submodule_inspect' && request.params.path === 'offline') {
    process.exit(1);
  } else if (request.method === 'submodule_pin_discover' && request.params.path === 'missing') {
    send({id: request.id, error: {code: 'repository_error', message: 'Submodule unavailable'}});
  } else if (request.method === 'submodule_pin_discover' && request.params.path === 'unsupported') {
    send({id: request.id, error: {code: 'invalid_request', message: 'unknown bridge method'}});
  } else if (request.method === 'repo_blob_metadata' && request.params.path === 'tree') {
    send({id: request.id, error: {code: 'unsupported_content', message: 'The selected object is not a blob'}});
  } else if (request.method === 'stash_files' && request.params.oid === '2'.repeat(40)) {
    send({id: request.id, error: {code: 'content_not_found', message: 'The saved stash is gone'}});
  } else if (request.method === 'stash_files' && request.params.oid === '4'.repeat(40)) {
    process.exit(1);
  } else if (request.method === 'stash_file_content' && request.params.oid === '5'.repeat(40)) {
    send({id: request.id, error: {code: 'unsupported_backend', message: 'Stash previews are unavailable'}});
  } else if (request.method === 'stash_file_content' && request.params.oid === '6'.repeat(40)) {
    send({id: request.id, error: {code: 'response_too_large', message: 'Response too large'}});
  } else if (request.method === 'stash_file_content' && request.params.oid === '2'.repeat(40)) {
    send({id: request.id, error: {code: 'stale_target', message: 'Repository changed'}});
  } else if (request.method === 'stash_files') {
    send({id: request.id, result: {oid: request.params.oid, message: 'WIP', parent_oid: 'a'.repeat(40),
      untracked_parent_oid: null, files: [], repo_identity: 'e'.repeat(64)}});
  } else if (request.method === 'resolve_revision') {
    if (request.params.revision === 'old') {
      process.stderr.write('comparison-request-started\n');
      setTimeout(() => send({id: request.id, result: {oid: 'old'}}), 5000);
    } else send({id: request.id, result: {oid: request.params.revision}});
  } else if (request.method === 'external_worktree_read') {
    process.stderr.write('external-worktree-started\n');
    if (request.params.selection.path.endsWith('blocked') && process.env.GITPANE_TEST_BLOCK_MARKER) {
      try {
        require('node:fs').closeSync(require('node:fs').openSync(process.env.GITPANE_TEST_BLOCK_MARKER, 'wx'));
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5000);
      } catch (error) { if (error.code !== 'EEXIST') throw error; }
    }
    setTimeout(() => send({id: request.id, result: {is_dirty: false}}), 100);
  } else if (request.method === 'changes_begin') {
    const result = {snapshot: 'sample', revision: 'a'.repeat(64), cursor: 0,
      previous_cursor: null, next_cursor: 1, changes: []};
    if (request.params.repo.endsWith('slow')) setTimeout(() => send({id: request.id, result}), 300);
    else send({id: request.id, result});
  } else if (request.method === 'changes_next') {
    send({id: request.id, result: {snapshot: request.params.snapshot, revision: 'a'.repeat(64),
      cursor: request.params.cursor, previous_cursor: 0, next_cursor: null, changes: []}});
  } else if (request.method === 'changes_find') {
    send({id: request.id, result: {change: {path: request.params.path, group: request.params.group}}});
  } else if (request.method === 'submodule_chain_validate') {
    const result = {valid: true};
    if (request.params.chain.some(link => link.path === 'slow')) setTimeout(() => send({id: request.id, result}), 300);
    else send({id: request.id, result});
  } else if (request.method === 'submodule_pin_validate') {
    const repos = [request.params.root];
    for (const link of request.params.chain) repos.push(require('node:path').join(repos[repos.length - 1], link.path));
    if (request.params.chain.some(link => link.path === 'slow')) setTimeout(() => send({id: request.id, result: {repos}}), 5000);
    else send({id: request.id, result: {repos}});
  } else if (request.method === 'submodule_pointer_validate_batch') {
    const result = {results: request.params.snapshots.map(() => ({valid: true}))};
    if (request.params.snapshots.some(snapshot => snapshot.record.path === 'slow')) setTimeout(() => send({id: request.id, result}), 300);
    else send({id: request.id, result});
  } else if (request.method === 'sessions_list') {
    send({id: request.id, result: {sessions: [request.params.backend + '-session']}});
  } else if (request.method === 'launcher_choices') {
    if (request.params.id === 'missing') send({id: request.id, error: {code: 'stale_launcher', message: 'Launcher changed'}});
    else {
      if (request.params.id === 'slow') {
        process.stderr.write('launcher-check-started\n');
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1500);
      }
      send({id: request.id, result: {repo_identity: 'b'.repeat(64), choices: [{id: 'configured', label: request.params.backend,
        context_token: 'c'.repeat(64)}], selected_id: request.params.id, fingerprint: request.params.fingerprint}});
    }
  } else if (request.method === 'session_liveness') {
    if (request.params.repos.some(repo => repo.endsWith('probe-error'))) {
      send({id: request.id, error: {code: 'session_error', message: 'host probe failed'}}); return;
    }
    const result = {enabled: true, reason: null, repos: request.params.repos.map(repo => ({repo, live: request.params.backend === 'herdr' || repo.endsWith('topic')}))};
    if (request.params.repos.some(repo => repo.endsWith('slow'))) setTimeout(() => send({id: request.id, result}), 300);
    else send({id: request.id, result});
  } else {
    send({id: request.id, result: {roots, method: request.method, include_worktrees: request.params.include_worktrees, summary_only: request.params.summary_only, watched_paths: request.params.watched_paths, first_parent: request.params.first_parent, filters: request.params.filters, collapsed_segments: request.params.collapsed_segments, oid: request.params.oid, path: request.params.path, group: request.params.group, original_path: request.params.original_path, operation: request.params.operation, branch: request.params.branch, expected_repo_identity: request.params.expected_repo_identity, commit_oid: request.params.commit_oid, expected_oid: request.params.expected_oid, expected_mode: request.params.expected_mode, ref: request.params.ref}});
  }
});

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

function fixture(options = {}) {
  const folders = new EventEmitter();
  const configuration = new EventEmitter();
  let backendPath = '';
  let sessionBackend = 'auto';
  const root = workspacePath('workspace');
  const workspace = {
    workspaceFolders: [{ uri: { scheme: 'file', fsPath: root } }],
    getConfiguration: () => ({ get: name => name === 'sessionBackend' ? sessionBackend : backendPath }),
    onDidChangeWorkspaceFolders: folders.event,
    onDidChangeConfiguration: configuration.event
  };
  const executed = [];
  const blockMarker = options.blockExternalOnce ? path.join(os.tmpdir(), `gitpane-block-${require('node:crypto').randomUUID()}`) : '';
  const manager = new BackendManager({ extensionPath: path.resolve('extension') }, {
    vscode: { EventEmitter, workspace },
    output: options.output,
    realpath: async value => path.resolve(value),
    stat: async () => ({ isDirectory: () => true, dev: 1, ino: 1 }),
    createClient: (executable, callbacks) => {
      executed.push(executable);
      const client = new BridgeClient(executable, {
        ...callbacks,
        spawn: () => spawn(process.execPath, ['-e', server], { stdio: ['pipe', 'pipe', 'pipe'],
          env: { ...process.env, GITPANE_TEST_LAUNCHER_CAPABILITY: options.launcherCapability === false ? '0' : '1',
            GITPANE_TEST_BLOCK_MARKER: blockMarker } })
      });
      if (blockMarker) {
        const call = client.call.bind(client);
        client.call = (method, params) => {
          if (method !== 'external_worktree_read' || params.method !== 'status' ||
              !params.selection.path.endsWith('blocked') || fsSync.existsSync(blockMarker)) return call(method, params);
          const originalTimeout = client.timeoutMs;
          client.timeoutMs = 500;
          try { return call(method, params); }
          finally { client.timeoutMs = originalTimeout; }
        };
      }
      return client;
    }
  });
  return {
    manager, workspace, root, executed, blockMarker,
    setFolders(values) {
      workspace.workspaceFolders = values.map(value => ({ uri: { scheme: 'file', fsPath: value } }));
      folders.fire({});
    },
    setBackendPath(value) {
      backendPath = value;
      configuration.fire({ affectsConfiguration: name => name === 'gitpane.backendPath' });
    },
    setSessionBackend(value) {
      sessionBackend = value;
      configuration.fire({ affectsConfiguration: name => name === 'gitpane.sessionBackend' });
    }
  };
}

test('a stalled outside-worktree refresh times out without blocking other repositories or a retry', async t => {
  const f = fixture({ blockExternalOnce: true });
  t.after(() => { f.manager.dispose(); fsSync.rmSync(f.blockMarker, { force: true }); });
  await f.manager.ready();
  const blocked = path.resolve('private-blocked');
  const healthy = path.resolve('private-healthy');
  for (const repo of [blocked, healthy]) {
    f.manager.externalSelections.set(repo, { selection: { repo: path.join(f.root, 'repo'), path: repo }, guard: () => true });
  }
  const expired = assert.rejects(f.manager.externalStatus(blocked),
    error => error.code === 'timeout' && /status.*retry/i.test(error.message) && !error.message.includes(blocked));
  assert.equal((await f.manager.status(path.join(f.root, 'other'), false)).method, 'status');
  await expired;
  assert.ok(fsSync.existsSync(f.blockMarker), 'the worker reached the stalled status request');
  assert.equal((await f.manager.externalStatus(healthy)).is_dirty, false);
  assert.equal((await f.manager.externalStatus(blocked)).is_dirty, false);
});

test('a timed out changes scan replaces its worker for later scans', async t => {
  const f = fixture();
  t.after(() => f.manager.dispose());
  await f.manager.ready();
  const client = await f.manager.getChangesClient(f.manager.changesEpoch);
  client.timeoutMs = 100;
  await assert.rejects(f.manager.beginChanges(path.join(f.root, 'slow')), error => error.code === 'timeout');
  assert.equal((await f.manager.beginChanges(path.join(f.root, 'other'))).snapshot, 'sample');
});

test('cancelled outside-worktree authorization does not leave a usable selection', async t => {
  let entered, selected = true, output = '';
  const started = new Promise(resolve => { entered = resolve; });
  const f = fixture({ output: { append(chunk) { output += chunk; if (output.includes('external-worktree-started')) entered(); } } });
  t.after(() => f.manager.dispose());
  f.workspace.isTrusted = true;
  await f.manager.ready();
  const selection = { path: path.resolve('outside-worktree'), repo: path.join(f.root, 'repo') };
  const request = f.manager.inspectExternalWorktree(selection, () => true, () => selected);
  await started;
  selected = false;
  await assert.rejects(request, /no longer available/i);
  await assert.rejects(f.manager.externalStatus(selection.path), /no longer available/i);
  selected = true;
  await f.manager.inspectExternalWorktree(selection, () => true, () => selected);
  selected = false;
  assert.equal((await f.manager.externalStatus(selection.path)).is_dirty, false);
});

test('a newer comparison cancels an older request and keeps workspace scope', async t => {
  let entered, output = '';
  const started = new Promise(resolve => { entered = resolve; });
  const f = fixture({ output: { append(chunk) { output += chunk; if (output.includes('comparison-request-started')) entered(); } } });
  t.after(() => f.manager.dispose());
  f.workspace.isTrusted = true;
  await f.manager.ready();
  const service = new ComparisonService(f.manager);
  t.after(() => service.dispose());
  const repo = path.join(f.root, 'repo');
  const old = service.request('resolve_revision', repo, { revision: 'old' });
  const rejected = assert.rejects(old, /disposed|closed|cancel|exited/i);
  await started;
  const next = await service.request('resolve_revision', repo, { revision: 'new' });
  await rejected;
  assert.equal(next.oid, 'new');
  f.workspace.isTrusted = false;
  await assert.rejects(service.request('resolve_revision', repo, { revision: 'HEAD' }), /no longer available/i);
});

test('comparison Git reads use the selected object even when replacement refs exist', async t => {
  const probe = spawnSync('git', ['--version']);
  if (probe.error?.code === 'ENOENT') return t.skip('Git is not on PATH');
  assert.equal(probe.status, 0, probe.stderr?.toString());
  const directory = fsSync.mkdtempSync(path.join(os.tmpdir(), 'gitpane-comparison-'));
  t.after(() => fsSync.rmSync(directory, { recursive: true, force: true }));
  const env = isolatedGitEnv();
  delete env.GIT_NO_REPLACE_OBJECTS;
  delete env.GIT_REPLACE_REF_BASE;
  const git = (args, input, environment = env) => {
    const result = spawnSync('git', ['-C', directory, ...args], { env: environment, input, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git(['init', '-q']);
  const original = git(['hash-object', '-w', '--stdin'], 'original');
  const replacement = git(['hash-object', '-w', '--stdin'], 'replacement');
  git(['replace', original, replacement]);
  const f = fixture();
  t.after(() => f.manager.dispose());
  f.workspace.isTrusted = true;
  f.manager.gitApi = { git: { path: process.execPath, env } };
  await f.manager.ready();
  const session = await f.manager.gitSideSession(path.join(f.root, 'repo'), { literalObjects: true });
  assert.equal(git(['cat-file', 'blob', original]), 'replacement');
  assert.equal(git(['cat-file', 'blob', original], undefined, session.git.env), 'original');
  assert.equal(f.manager.gitSideCurrent(session), true);
});

test('backend initializes workspace roots and reads status and graph', async t => {
  const { manager, root, executed } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  assert.equal(manager.state.status, 'ready');
  assert.equal(executed[0], path.resolve('extension/bin', process.platform === 'win32' ? 'gitpane.exe' : 'gitpane'));
  assert.deepEqual((await manager.status(path.join(root, 'repo'))).roots, [root]);
  assert.equal((await manager.status(path.join(root, 'repo'), false)).include_worktrees, false);
  const compact = await manager.status(path.join(root, 'repo'), false, { summaryOnly: true, watchedPaths: ['link'] });
  assert.equal(compact.summary_only, true);
  assert.deepEqual(compact.watched_paths, ['link']);
  const graph = await manager.graph(path.join(root, 'repo'), true);
  assert.equal((await manager.graphRevision(path.join(root, 'repo'))).method, 'graph_revision');
  assert.equal((await manager.uiConfig()).method, 'ui_config');
  assert.equal((await manager.theme()).method, 'theme');
  assert.equal(graph.method, 'graph');
  assert.equal(graph.first_parent, true);
  const filters = { branches: ['topic'], authors: ['Alice'], refs: ['v1'] };
  assert.deepEqual((await manager.graph(path.join(root, 'repo'), false, filters)).filters, filters);
  assert.deepEqual((await manager.graph(path.join(root, 'repo'), false, filters, ['abc'])).collapsed_segments, ['abc']);
  const files = await manager.commitFiles(path.join(root, 'repo'), 'abc123');
  assert.equal(files.method, 'commit_files');
  assert.equal(files.oid, 'abc123');
  assert.deepEqual(await manager.submoduleHistoricalContent(path.join(root, 'repo'), 'e'.repeat(64), 'a'.repeat(40), 'nested', 'b'.repeat(40), 33188),
    { roots: [root], method: 'submodule_historical_content', expected_repo_identity: 'e'.repeat(64),
      commit_oid: 'a'.repeat(40), path: 'nested', expected_oid: 'b'.repeat(40), expected_mode: 33188 });
  assert.deepEqual(await manager.repoBlobMetadata(path.join(root, 'repo'), 'e'.repeat(64), ':3', 'blocked/file'),
    { roots: [root], method: 'repo_blob_metadata', expected_repo_identity: 'e'.repeat(64), ref: ':3', path: 'blocked/file' });
  await assert.rejects(manager.repoBlobMetadata(path.join(root, 'repo'), 'e'.repeat(64), 'HEAD', 'tree'),
    error => error.code === 'unsupported_content');
  assert.equal(manager.state.status, 'ready');
  assert.equal((await manager.status(path.join(root, 'repo'), false)).method, 'status');
  assert.equal((await manager.branchReview(path.join(root, 'repo'))).method, 'branch_review');
  const child = await manager.inspectSubmodule(path.join(root, 'repo'), 'child');
  assert.equal(child.path, 'child');
  assert.equal(child.summary_only, true);
  assert.equal((await manager.inspectSubmodule(path.join(root, 'repo'), 'child', 'index')).group, 'index');
  assert.equal((await manager.inspectSubmodule(path.join(root, 'repo'), 'child', 'index', 'old-child')).original_path, 'old-child');
  assert.deepEqual(await manager.fileActionPreview(path.join(root, 'repo'), 'file', 'discard'), {
    roots: [root], method: 'file_action_preview', path: 'file', operation: 'discard'
  });
  assert.deepEqual(await manager.previewFetch(path.join(root, 'repo')), { roots: [root], method: 'repo_fetch_preview' });
  assert.deepEqual(await manager.previewWorktreeRemoval(path.join(root, 'repo'), path.join(root, 'linked')), {
    roots: [root], method: 'worktree_remove_preview', path: path.join(root, 'linked')
  });
  assert.deepEqual(await manager.planWorktree(path.join(root, 'repo'), 'feature/a'), {
    roots: [root], method: 'worktree_plan', branch: 'feature/a'
  });
});

test('launcher choices and execution keep the selected repository identity and context', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo'), identity = 'b'.repeat(64), fingerprint = 'a'.repeat(64), token = 'c'.repeat(64);
  const choices = await manager.launcherChoices(repo, 'open', fingerprint, 'herdr');
  assert.equal(choices.selected_id, 'open');
  assert.equal(choices.fingerprint, fingerprint);
  assert.equal(choices.choices[0].label, 'herdr');
  await assert.rejects(manager.launcherChoices(repo, 'missing', fingerprint, 'tmux'), error => error.code === 'stale_launcher');
  assert.equal(manager.state.status, 'ready');
  const calls = [];
  manager.status = async () => ({ repo_identity: identity, common_dir: path.join(repo, '.git') });
  manager.sessionMutations.execute = async (...args) => { calls.push(args); assert.equal(args[2].validateTarget(), true); return { launched: true }; };
  assert.deepEqual(await manager.executeLauncher(repo, 'open', fingerprint, identity, 'herdr', 'configured', token, () => true), { launched: true });
  assert.deepEqual(calls[0][1], { repo, id: 'open', fingerprint, expected_repo_identity: identity,
    backend: 'herdr', choice: 'configured', context_token: token });
  assert.equal(calls[0][2].lockKey, path.join(repo, '.git'));
  manager.status = async () => ({ repo_identity: 'd'.repeat(64), common_dir: path.join(repo, '.git') });
  await assert.rejects(manager.executeLauncher(repo, 'open', fingerprint, identity, 'herdr', 'configured', token, () => true),
    error => error.code === 'stale_target');
  assert.equal(calls.length, 1);
});

test('a held launcher placement probe does not block status and is canceled on workspace change', async t => {
  let started;
  const probing = new Promise(resolve => { started = resolve; });
  const f = fixture({ output: { append: text => { if (text.includes('launcher-check-started')) started(); } } });
  t.after(() => f.manager.dispose());
  await f.manager.ready();
  const repo = path.join(f.root, 'repo');
  let finished = false;
  const pending = f.manager.launcherChoices(repo, 'slow', 'a'.repeat(64), 'tmux');
  const rejected = assert.rejects(pending, error => error.code === 'workspace_changed');
  pending.finally(() => { finished = true; }).catch(() => {});
  await probing;
  assert.deepEqual((await f.manager.status(repo)).roots, [f.root]);
  assert.equal(finished, false);
  f.setFolders([path.resolve('new-workspace')]);
  await rejected;
  assert.equal(f.manager.launcherClients.size, 0);
});

test('an older backend without cooperative launcher probes is rejected', async t => {
  const f = fixture({ launcherCapability: false });
  t.after(() => f.manager.dispose());
  await f.manager.ready();
  await assert.rejects(f.manager.launcherChoices(path.join(f.root, 'repo'), 'open', 'a'.repeat(64), 'tmux'),
    error => error.code === 'unsupported_backend');
  assert.equal(f.manager.state.status, 'ready');
});

test('display configuration errors do not mark the repository backend unavailable', async t => {
  const { manager } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  manager.client.theme = async () => { throw Object.assign(new Error('theme missing'), { code: 'theme_error' }); };
  await assert.rejects(manager.theme(), /theme missing/);
  assert.equal(manager.state.status, 'ready');
  manager.client.uiConfig = async () => { throw Object.assign(new Error('update backend'), { code: 'unsupported_backend' }); };
  await assert.rejects(manager.uiConfig(), /update backend/);
  assert.equal(manager.state.status, 'ready');
});

test('session liveness uses the selected host and invalidates stale workspace probes', async t => {
  const { manager, root, setFolders, setSessionBackend } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repos = [path.join(root, 'main'), path.join(root, 'topic')];
  assert.deepEqual(await manager.sessionLiveness(repos), { enabled: true, reason: null,
    repos: [{ repo: repos[0], live: false }, { repo: repos[1], live: true }] });
  setSessionBackend('herdr');
  assert.deepEqual(await manager.sessionLiveness([repos[0]]), { enabled: true, reason: null,
    repos: [{ repo: repos[0], live: true }] });
  setSessionBackend('tmux');
  await assert.rejects(manager.sessionLiveness([path.join(root, 'probe-error')]), error => error.code === 'session_error');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.sessionLiveness([path.resolve('outside')]), error => error.code === 'outside_workspace');
  const pending = manager.sessionLiveness([path.join(root, 'slow')]);
  await new Promise(resolve => setTimeout(resolve, 20));
  setFolders([path.resolve('other-workspace')]);
  await assert.rejects(pending, error => error.code === 'workspace_changed');
});

test('unresponsive liveness startup or probe times out, releases its worker, and recovers', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const original = manager.createClient;
  manager.livenessRequestTimeoutMs = 150;
  for (const mode of ['initialize', 'probe']) {
    let closed;
    let sawProbe = false;
    manager.livenessInitializationTimeoutMs = mode === 'initialize' ? 200 : 3000;
    manager.livenessRequestTimeoutMs = 150;
    const script = `const readline = require('node:readline');\nreadline.createInterface({input:process.stdin}).on('line', line => {\nconst request = JSON.parse(line);\nif (request.method === 'initialize' && ${JSON.stringify(mode)} === 'probe') process.stdout.write(JSON.stringify({id: request.id, result: {version:1,capabilities:{liveness_worker:true}}}) + '\\n');\nif (request.method === 'session_liveness') process.stderr.write('probe-started');\n});`;
    manager.createClient = (executable, options) => new BridgeClient(executable, { ...options,
      onStderr: value => { if (value.includes('probe-started')) sawProbe = true; }, spawn: () => {
      const child = spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'pipe', 'pipe'] });
      closed = new Promise(resolve => child.once('close', resolve));
      return child;
    } });
    await assert.rejects(manager.sessionLiveness([path.join(root, 'main')]), error => error.code === 'timeout');
    assert.equal(sawProbe, mode === 'probe', 'the timeout occurs at the intended boundary');
    assert.equal(manager.livenessClient, undefined);
    await closed;
    manager.createClient = original;
    manager.livenessInitializationTimeoutMs = 3000;
    manager.livenessRequestTimeoutMs = 3000;
    assert.equal((await manager.sessionLiveness([path.join(root, 'main')])).enabled, true);
  }
});

test('a backend without cooperative worker capability cannot run a liveness probe', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  for (const capabilities of [undefined, { liveness_worker: 'true' }]) {
    let sawProbe = false;
    const handshake = JSON.stringify({ version: 1, ...(capabilities ? { capabilities } : {}) });
    const script = `const readline = require('node:readline');\nreadline.createInterface({input:process.stdin}).on('line', line => {\nconst request = JSON.parse(line);\nif (request.method === 'initialize') process.stdout.write(JSON.stringify({id:request.id,result:${handshake}}) + '\\n');\nelse if (request.method === 'session_liveness') process.stderr.write('probe-started');\n});`;
    manager.createClient = (executable, options) => new BridgeClient(executable, { ...options,
      onStderr: value => { if (value.includes('probe-started')) sawProbe = true; },
      spawn: () => spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'pipe', 'pipe'] }) });
    await assert.rejects(manager.sessionLiveness([path.join(root, 'main')]), error =>
      error.code === 'unsupported_backend' && /update.*backend/i.test(error.message));
    assert.equal(sawProbe, false);
    assert.equal(manager.livenessClient, undefined);
  }
});

test('disposing while a liveness response is held drains the bounded worker', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  manager.livenessRequestTimeoutMs = 100;
  let enterProbe;
  const probeStarted = new Promise(resolve => { enterProbe = resolve; });
  let closed;
  const script = String.raw`const readline = require('node:readline');
readline.createInterface({input:process.stdin}).on('line', line => {
  const request = JSON.parse(line);
  if (request.method === 'initialize') process.stdout.write(JSON.stringify({id:request.id,result:{version:1,capabilities:{liveness_worker:true}}}) + '\n');
  else if (request.method === 'session_liveness') process.stderr.write('probe-started');
});`;
  manager.createClient = (executable, options) => new BridgeClient(executable, { ...options,
    onStderr: value => { if (value.includes('probe-started')) enterProbe(); }, spawn: () => {
      const child = spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'pipe', 'pipe'] });
      closed = new Promise(resolve => child.once('close', resolve));
      return child;
    } });
  const pending = manager.sessionLiveness([path.join(root, 'main')]);
  await probeStarted;
  manager.dispose();
  await assert.rejects(pending, error => error.code === 'workspace_changed');
  await closed;
  assert.equal(manager.livenessClient, undefined);
});

test('liveness keeps its lease until a timed-out worker finishes signal cleanup', { skip: process.platform === 'win32' }, async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  manager.livenessRequestTimeoutMs = 100;
  let term;
  const signaled = new Promise(resolve => { term = resolve; });
  const script = String.raw`const readline = require('node:readline');
process.on('SIGTERM', () => { process.stderr.write('cleanup-started'); setTimeout(() => process.exit(0), 250); });
readline.createInterface({input:process.stdin}).on('line', line => {
  const request = JSON.parse(line);
  if (request.method === 'initialize') process.stdout.write(JSON.stringify({id:request.id,result:{version:1,capabilities:{liveness_worker:true}}}) + '\n');
});`;
  manager.createClient = (executable, options) => new BridgeClient(executable, { ...options,
    onStderr: value => { if (value.includes('cleanup-started')) term(); },
    spawn: () => spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'pipe', 'pipe'] }) });
  const pending = manager.sessionLiveness([path.join(root, 'main')]);
  await signaled;
  assert.ok(manager.livenessClient, 'the lease remains held during cleanup');
  await assert.rejects(manager.sessionLiveness([path.join(root, 'main')]), error => error.code === 'busy');
  await assert.rejects(pending, error => error.code === 'timeout');
  assert.equal(manager.livenessClient, undefined);
});

test('missing workspace folders do not block remaining roots and do not widen scope', async t => {
  const { manager, root, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const removed = workspacePath('removed-workspace');
  let missing = false;
  let replaced = false;
  const realpath = manager.realpath;
  manager.realpath = async value => {
    if (value === removed && missing) throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    if (value === removed && replaced) return path.resolve('outside-workspace');
    return realpath(value);
  };
  setFolders([root, removed]);
  await manager.ready();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root, removed]);
  missing = true;
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root]);
  assert.deepEqual((await manager.status(path.join(root, 'repo'))).roots, [root]);
  missing = false;
  replaced = true;
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root]);
  replaced = false;
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root, removed], 'original identity restores its scope');
  missing = true;
  setFolders([root, removed]);
  await manager.ready();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root]);
  assert.equal(manager.state.status, 'ready');
});

test('workspace identity survives temporary disappearance and rejects replacement until re-added', async t => {
  const { manager, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'gitpane-roots-'));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  const root = path.join(dir, 'root');
  const missing = path.join(dir, 'missing');
  const saved = path.join(dir, 'saved');
  await fs.mkdir(root);
  manager.realpath = fs.realpath;
  manager.stat = fs.stat;
  setFolders([root, missing]);
  await manager.ready();
  const canonical = workspacePath(await fs.realpath(root));
  assert.deepEqual((await manager.mutationSnapshot()).roots, [canonical]);
  await fs.mkdir(missing);
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [canonical], 'folder missing at startup needs re-adding');
  await fs.rename(root, saved);
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, []);
  await fs.rename(saved, root);
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [canonical], 'renamed-back original is restored');
  await fs.rename(root, saved);
  await fs.mkdir(root);
  await manager.syncWorkspaceRoots();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [], 'replacement directory remains unauthorized');
  setFolders([missing]);
  await manager.ready();
  setFolders([root, missing]);
  await manager.ready();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [canonical], 're-adding explicitly authorizes replacement');
});

test('duplicate workspace aliases remain bound to their sources after one is retargeted', { skip: process.platform === 'win32' }, async t => {
  const { manager, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'gitpane-aliases-'));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  const target = path.join(dir, 'target');
  const outside = path.join(dir, 'outside');
  const first = path.join(dir, 'first');
  const second = path.join(dir, 'second');
  await fs.mkdir(target);
  await fs.mkdir(outside);
  await fs.symlink(target, first);
  await fs.symlink(target, second);
  manager.realpath = fs.realpath;
  manager.stat = fs.stat;
  setFolders([first, second]);
  await manager.ready();
  const canonical = await fs.realpath(target);
  const initial = await manager.mutationSnapshot();
  assert.deepEqual(initial.roots, [canonical, canonical]);
  assert.deepEqual(initial.rootSources, [first, second]);
  await fs.unlink(first);
  await fs.symlink(outside, first);
  await manager.syncWorkspaceRoots();
  const current = await manager.mutationSnapshot();
  assert.deepEqual(current.roots, [canonical]);
  assert.deepEqual(current.rootSources, [second]);
  assert.equal(manager.isCurrentMutation(initial, path.join(canonical, 'repo')), false);
  assert.equal(manager.isCurrentMutation(current, path.join(canonical, 'repo')), true);
});

test('overlapping mutation snapshots wait for workspace scope reinitialization', async t => {
  const { manager, root, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const removed = workspacePath('removed-workspace');
  setFolders([root, removed]);
  await manager.ready();
  const realpath = manager.realpath;
  manager.realpath = async value => {
    if (value === removed) throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    return realpath(value);
  };
  let release, entered;
  const initialized = new Promise(resolve => { entered = resolve; });
  const gate = new Promise(resolve => { release = resolve; });
  const initialize = manager.client.initialize.bind(manager.client);
  manager.client.initialize = async (...args) => { entered(); await gate; return initialize(...args); };
  const first = manager.mutationSnapshot();
  const second = manager.mutationSnapshot();
  await initialized;
  release();
  const snapshots = await Promise.all([first, second]);
  assert.deepEqual(snapshots.map(snapshot => snapshot.roots), [[root], [root]]);
  assert.equal(snapshots[0].generation, snapshots[1].generation);
});

test('workspace removal during initialization is retried with the remaining scope', async t => {
  const { manager, root, workspace } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const removed = workspacePath('removed-workspace');
  let missing = false;
  const realpath = manager.realpath;
  manager.realpath = async value => {
    if (value === removed && missing) throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    return realpath(value);
  };
  const initialize = manager.client.initialize.bind(manager.client);
  manager.client.initialize = async (...args) => {
    if (args[0].includes(removed)) {
      missing = true;
      throw Object.assign(new Error('invalid workspace root'), { code: 'invalid_request' });
    }
    return initialize(...args);
  };
  workspace.workspaceFolders = [root, removed].map(fsPath => ({ uri: { scheme: 'file', fsPath } }));
  await manager.reconfigure();
  assert.deepEqual((await manager.mutationSnapshot()).roots, [root]);
  assert.equal(manager.state.status, 'ready');
});

test('submodule validation uses a bounded reusable worker isolated from paging and workspace changes', async t => {
  const { manager, root, executed, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const link = { repo: path.join(root, 'repo'), child_repo: path.join(root, 'repo', 'child'), path: 'child' };
  await manager.beginChanges(link.repo);
  assert.equal(executed.length, 2, 'paging gets a separate worker');
  assert.deepEqual(await manager.validateSubmoduleChain([link]), { valid: true });
  assert.deepEqual(await manager.validateSubmoduleChain([link]), { valid: true });
  assert.deepEqual(await manager.validateSubmodulePin(link.repo, [{ path: 'child', parent_identity: '1'.repeat(64), child_identity: '2'.repeat(64) }]),
    { repos: [link.repo, link.child_repo] });
  assert.equal(executed.length, 3, 'repeated validation reuses its own worker');
  assert.equal((await manager.nextChanges(link.repo, 'sample', 1)).snapshot, 'sample');
  await assert.rejects(manager.validateSubmoduleChain(Array(33).fill(link)), error => error.code === 'invalid_request');
  const realpath = manager.realpath;
  manager.realpath = async value => {
    if (value.endsWith(`${path.sep}missing`)) throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    return realpath(value);
  };
  assert.deepEqual(await manager.validateSubmoduleChain([{ ...link, child_repo: path.join(root, 'missing') }]), { valid: false });
  const slow = { ...link, path: 'slow' };
  const pending = Array.from({ length: 4 }, () => manager.validateSubmoduleChain([slow]));
  await assert.rejects(manager.validateSubmoduleChain([slow]), error => error.code === 'busy');
  const results = Promise.all(pending.map(promise => assert.rejects(promise, error => error.code === 'workspace_changed')));
  await new Promise(resolve => setTimeout(resolve, 30));
  const nextRoot = path.resolve('next-workspace');
  setFolders([nextRoot]);
  await results;
  const next = { ...link, repo: path.join(nextRoot, 'repo'), child_repo: path.join(nextRoot, 'repo', 'child') };
  assert.deepEqual(await manager.validateSubmoduleChain([next]), { valid: true });
  assert.equal(executed.length, 5, 'reconfiguration starts fresh main and scoped validation workers');
  const interrupted = manager.validateSubmoduleChain([{ ...next, path: 'slow' }]);
  const rejected = assert.rejects(interrupted, error => error.code === 'workspace_changed');
  await new Promise(resolve => setTimeout(resolve, 30));
  manager.dispose();
  await rejected;
  assert.equal(manager.validationClient, undefined);
});

test('pointer batch checks share an isolated worker and cancel on workspace changes', async t => {
  const { manager, root, executed, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo'), item = { record: { path: 'slow' }, head_oid: null, sides: {} };
  const first = manager.validatePointerBatch(repo, 'a'.repeat(64), [item]);
  const second = manager.validatePointerBatch(repo, 'a'.repeat(64), [item]);
  await new Promise(resolve => setTimeout(resolve, 30));
  assert.equal((await manager.status(repo)).method, 'status', 'batch worker does not block status');
  assert.deepEqual(await first, { results: [{ valid: true }] });
  assert.deepEqual(await second, { results: [{ valid: true }] });
  assert.equal(executed.length, 2, 'identical in-flight batches share one worker');
  const pending = manager.validatePointerBatch(repo, 'a'.repeat(64), [item]);
  const rejected = assert.rejects(pending, error => ['disposed', 'workspace_changed'].includes(error.code));
  await new Promise(resolve => setTimeout(resolve, 30));
  setFolders([path.resolve('another-workspace')]);
  await rejected;
  assert.equal(manager.pointerClients.size, 0);
});

test('background pin validation cannot block interactive validation and can be cancelled', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  const link = name => ({ path: name, parent_identity: '1'.repeat(64), child_identity: '2'.repeat(64) });
  const session = await manager.openPinValidationSession();
  await assert.rejects(manager.openPinValidationSession(), error => error.code === 'busy');
  const slowChain = { repo, child_repo: path.join(repo, 'child'), path: 'slow' };
  const fourActive = Array.from({ length: 4 }, () => manager.validateSubmoduleChain([slowChain]));
  await assert.rejects(manager.validateSubmoduleChain([slowChain]), error => error.code === 'busy');
  manager.cancelValidation();
  await Promise.all(fourActive.map(promise => assert.rejects(promise, error => error.code === 'workspace_changed')));
  await session.close();
  assert.equal(manager.pinValidationClient, undefined);
  assert.equal(manager.pinValidationActive, false);
  const nextSession = await manager.openPinValidationSession();
  const pending = nextSession.validate(repo, [link('slow')]);
  const rejected = assert.rejects(pending);
  const deadline = Date.now() + 5000;
  while (!manager.pinValidationClient) {
    if (Date.now() > deadline) throw new Error('Background pin worker did not start');
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  assert.deepEqual(await manager.validateSubmodulePin(repo, [link('child')]), { repos: [repo, path.join(repo, 'child')] });
  const interruptedPin = manager.validateSubmodulePin(repo, [link('slow')]);
  const pinRejected = assert.rejects(interruptedPin, error => error.code === 'workspace_changed');
  manager.cancelValidation();
  await rejected;
  await pinRejected;
  await nextSession.close();
  assert.equal(manager.pinValidationClient, undefined);
  assert.equal(manager.pinValidationActive, false);
  const brokenShutdown = await manager.openPinValidationSession();
  const originalShutdown = manager.pinValidationClient.shutdown.bind(manager.pinValidationClient);
  manager.pinValidationClient.shutdown = async () => {
    await originalShutdown({ immediate: true, closeStreams: true });
    throw new Error('shutdown failure');
  };
  await assert.rejects(brokenShutdown.close(), /shutdown failure/);
  assert.equal(manager.pinValidationActive, false, 'failed shutdown still releases the pin session lease');
  const recovered = await manager.openPinValidationSession();
  await recovered.close();
});

test('session discovery is limited to current workspace repositories', async t => {
  const { manager, root, setFolders } = fixture();
  t.after(() => manager.dispose());
  const repo = path.join(root, 'repo');
  assert.deepEqual(await manager.listSessions(repo, 'tmux'), { sessions: ['tmux-session'] });
  await assert.rejects(manager.listSessions(path.resolve('outside'), 'tmux'), error => error.code === 'workspace_changed');
  await assert.rejects(manager.listSessions(repo, 'unknown'), error => error.code === 'invalid_request');
  setFolders([path.resolve('other-workspace')]);
  await assert.rejects(manager.listSessions(repo, 'herdr'), error => error.code === 'workspace_changed');
});

test('workspace changes reject stale reads and authorize the new roots', async t => {
  const { manager, root, setFolders } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const stale = manager.status(path.join(root, 'slow'));
  const queued = manager.status(path.join(root, 'also-slow'));
  const rejected = Promise.all([
    assert.rejects(stale, error => error.code === 'workspace_changed'),
    assert.rejects(queued, error => error.code === 'workspace_changed')
  ]);
  await new Promise(resolve => setTimeout(resolve, 20));
  const nextRoot = workspacePath('other-workspace');
  setFolders([nextRoot]);
  await rejected;
  assert.deepEqual((await manager.status(path.join(nextRoot, 'repo'))).roots, [nextRoot]);
});

test('mutation snapshots track configured executable and current workspace scope', async t => {
  const { manager, root, setFolders, setBackendPath } = fixture();
  t.after(() => manager.dispose());
  const first = await manager.mutationSnapshot();
  assert.deepEqual(first.roots, [root]);
  assert.equal(manager.isCurrentMutation(first, path.join(root, 'repo')), true);
  assert.equal(manager.isCurrentMutation(first, path.resolve('elsewhere')), false);
  first.roots.push(path.resolve('forged'));
  assert.equal(manager.isCurrentMutation(first, path.join(root, 'repo')), false);
  first.roots.pop();
  setFolders([path.resolve('other-workspace')]);
  assert.equal(manager.isCurrentMutation(first, path.join(root, 'repo')), false);
  const second = await manager.mutationSnapshot();
  assert.deepEqual(second.roots, [workspacePath('other-workspace')]);
  setBackendPath('relative');
  await assert.rejects(manager.mutationSnapshot(), error => error.code === 'invalid_backend_path');
  assert.equal(manager.isCurrentMutation(second, path.join(second.roots[0], 'repo')), false);
});

test('invalid explicit backend path surfaces error without using bundled service', async t => {
  const { manager, executed, setBackendPath } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  setBackendPath('relative-service');
  await assert.rejects(manager.ready(), error => error.code === 'invalid_backend_path');
  assert.equal(manager.state.status, 'error');
  assert.equal(executed.length, 1);
  const custom = path.resolve('custom-service');
  setBackendPath(custom);
  await manager.ready();
  assert.equal(manager.state.status, 'ready');
  assert.equal(executed.at(-1), custom);
});

test('per-repository status and graph errors keep the backend ready', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const changes = [];
  const listener = manager.onDidChange(state => changes.push(state.status));
  t.after(() => listener.dispose());
  await assert.rejects(manager.status(path.join(root, 'bad')), error => error.code === 'repository_error');
  await assert.rejects(manager.graph(path.join(root, 'bad'), false), error => error.code === 'repository_error');
  assert.equal(manager.state.status, 'ready');
  assert.deepEqual(changes, []);
  assert.equal((await manager.status(path.join(root, 'good'))).method, 'status');
});

test('backend errors are observable and a later successful request clears the error', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const changes = [];
  const listener = manager.onDidChange(state => changes.push(state.status));
  t.after(() => listener.dispose());
  await assert.rejects(
    manager.status(path.join(root, 'unsupported'), false, { summaryOnly: true, watchedPaths: [] }),
    error => error.code === 'unsupported_backend'
  );
  assert.equal(manager.state.status, 'error');
  assert.equal((await manager.status(path.join(root, 'good'))).method, 'status');
  assert.equal(manager.state.status, 'ready');
  assert.deepEqual(changes, ['error', 'ready']);
});

test('invalid worktree branches remain action errors while backend failures stay visible', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  await assert.rejects(manager.planWorktree(repo, 'bad branch'),
    error => error.code === 'invalid_request' && /invalid branch/i.test(error.message));
  assert.equal(manager.state.status, 'ready');
  assert.equal((await manager.status(repo)).method, 'status');
  await assert.rejects(manager.planWorktree(repo, 'offline'), error => error.code === 'service_exited');
  assert.equal(manager.state.status, 'error');
  assert.equal(manager.state.error.code, 'service_exited');
});

test('recoverable stash read errors keep the backend ready while transport failures stay visible', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo'), identity = 'e'.repeat(64);
  assert.equal((await manager.stashFiles(repo, '1'.repeat(40))).message, 'WIP');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.stashFiles(repo, '2'.repeat(40)), error => error.code === 'content_not_found');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.stashFileContent(repo, '5'.repeat(40), identity, 'tracked', 'src/file.txt'),
    error => error.code === 'unsupported_backend');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.stashFileContent(repo, '2'.repeat(40), identity, 'saved_untracked', 'notes.txt'),
    error => error.code === 'stale_target');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.stashFileContent(repo, '6'.repeat(40), identity, 'tracked', 'large.txt'),
    error => error.code === 'response_too_large');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.stashFiles(repo, '4'.repeat(40)), error => error.code === 'service_exited');
  assert.equal(manager.state.status, 'error');
  assert.equal(manager.state.error.code, 'service_exited');
});

test('unavailable submodules do not hide repository status while transport failures remain visible', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  await assert.rejects(manager.inspectSubmodule(repo, 'missing'), error => error.code === 'repository_error');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.discoverSubmodule(repo, 'missing', 'a'.repeat(64)), error => error.code === 'repository_error');
  assert.equal(manager.state.status, 'ready');
  await assert.rejects(manager.discoverSubmodule(repo, 'unsupported', 'a'.repeat(64)), error => error.code === 'unsupported_backend');
  assert.equal(manager.state.status, 'ready');
  assert.equal((await manager.status(repo)).method, 'status');
  await assert.rejects(manager.inspectSubmodule(repo, 'offline'), error => error.code === 'service_exited');
  assert.equal(manager.state.status, 'error');
});

test('detailed change scans do not block status and file checks preserve the visible snapshot', async t => {
  const { manager, root } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'slow');
  let completed = false;
  const pending = manager.beginChanges(repo).then(value => { completed = true; return value; });
  assert.equal((await manager.status(path.join(root, 'repo'))).method, 'status');
  assert.equal(completed, false);
  const first = await pending;
  const verification = await manager.verifyChanges(repo, {path: 'one', group: 'untracked'});
  assert.equal(verification.page.revision, first.revision);
  assert.deepEqual(verification.change, {path: 'one', group: 'untracked'});
  const next = await manager.nextChanges(repo, first.snapshot, 1);
  assert.equal(next.snapshot, first.snapshot);
  assert.equal(next.cursor, 1);
});

test('cancelling a pending change scan does not start a worker and allows a later scan', async t => {
  const { manager, root, executed } = fixture();
  t.after(() => manager.dispose());
  await manager.ready();
  const repo = path.join(root, 'repo');
  const pending = manager.beginChanges(repo);
  manager.cancelChanges();
  await assert.rejects(pending, error => error.code === 'workspace_changed');
  assert.equal(executed.length, 1);
  assert.equal((await manager.beginChanges(repo)).snapshot, 'sample');
  assert.equal(executed.length, 2);
});

test('disposal rejects pending requests and prevents further reads', async () => {
  const { manager, root } = fixture();
  await manager.ready();
  const pending = manager.status(path.join(root, 'slow'));
  await new Promise(resolve => setTimeout(resolve, 20));
  manager.dispose();
  await assert.rejects(pending, error => error.code === 'disposed');
  await assert.rejects(manager.status(path.join(root, 'repo')), error => error.code === 'disposed');
  assert.equal(manager.state.status, 'disposed');
});
