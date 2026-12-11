'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const Module = require('node:module');

function oidFor(index) {
  return index.toString(16).padStart(40, '0');
}

function withGraphProvider(fn) {
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  Module._load = function(name, ...args) { return name === 'vscode' ? {} : load.call(this, name, ...args); };
  const { GraphProvider } = require('../src/graph-provider');
  return Promise.resolve()
    .then(() => fn(GraphProvider))
    .finally(() => {
      Module._load = load;
      delete require.cache[require.resolve('../src/graph-provider')];
    });
}

const flush = () => new Promise(resolve => setImmediate(resolve));

test('graph statistics load in progressive batches and skip completed rows on revisit', async () => {
  await withGraphProvider(async GraphProvider => {
    const repo = { rootUri: { fsPath: '/repo', toString: () => '/repo' } };
    const tree = { git: { repositories: [repo] }, isVisible: () => true, repositoryToken: () => 1,
      isCurrentRepository: () => true, onDidChangeTreeData: () => ({ dispose() {} }) };
    const rows = Array.from({ length: 120 }, (_, index) => ({ oid: oidFor(index + 1) }));
    const batches = [], messages = [];
    const backend = {
      generation: 1,
      graphRevision: async () => ({ revision: '1'.repeat(64) }),
      graph: async () => ({ rows, branches: [], stats_repo_identity: '2'.repeat(64) }),
      graphStats: async (_repo, _identity, oids) => {
        batches.push([...oids]);
        return Object.fromEntries(oids.map((oid, i) => [oid, { additions: i + 1, deletions: 0 }]));
      }
    };
    const provider = new GraphProvider(tree, backend, {}, '/extension', undefined, undefined, { sidebar: true });
    try {
      provider.panel = { visible: true, dispose() {}, webview: { postMessage: message => messages.push(message) } };
      provider.ready = true;
      provider.open(repo);
      for (let i = 0; i < 6; i++) await flush();
      assert.deepEqual(batches.map(batch => batch.length), [50, 50, 20]);
      const statMessages = messages.filter(message => message.type === 'graphStats');
      assert.equal(statMessages.length, 3);
      assert.equal(Object.keys(statMessages[0].stats).length, 50);
      assert.equal(Object.keys(statMessages[2].stats).length, 20);
      assert.equal(rows[0].diff_stat.additions, 1);
      assert.equal(rows[119].diff_stat.additions, 20);

      // Revisiting the cached graph does not re-request completed statistics.
      const before = batches.length;
      provider.open(repo);
      for (let i = 0; i < 4; i++) await flush();
      assert.equal(batches.length, before);
    } finally { provider.dispose(); }
  });
});

test('cancelling between statistics batches retains completed rows and retries only missing rows on revisit', async () => {
  await withGraphProvider(async GraphProvider => {
    const repositories = ['/alpha', '/bravo'].map(name => ({ rootUri: { fsPath: name, toString: () => name } }));
    const tree = { git: { repositories }, isVisible: () => true, repositoryToken: () => 1,
      isCurrentRepository: () => true, onDidChangeTreeData: () => ({ dispose() {} }) };
    const alphaRows = Array.from({ length: 75 }, (_, index) => ({ oid: oidFor(index + 1) }));
    const bravoRows = [{ oid: oidFor(999) }];
    const pending = [], requested = [], messages = [];
    const backend = {
      generation: 1,
      graphRevision: async () => ({ revision: 'a'.repeat(64) }),
      graph: async repoPath => ({
        rows: repoPath === '/alpha' ? alphaRows : bravoRows,
        branches: [],
        stats_repo_identity: 'b'.repeat(64)
      }),
      graphStats: (repoPath, _identity, oids, signal) => {
        requested.push({ repoPath, count: oids.length });
        return new Promise((resolve, reject) => pending.push({ repoPath, oids, signal, resolve, reject }));
      }
    };
    const provider = new GraphProvider(tree, backend, {}, '/extension', undefined, undefined, { sidebar: true });
    try {
      provider.panel = { visible: true, dispose() {}, webview: { postMessage: message => messages.push(message) } };
      provider.ready = true;
      provider.open(repositories[0]);
      for (let i = 0; i < 4; i++) await flush();
      assert.deepEqual(requested, [{ repoPath: '/alpha', count: 50 }]);

      // Complete batch 1, leaving batch 2 in flight.
      pending[0].resolve(Object.fromEntries(pending[0].oids.map(oid => [oid, { additions: 3, deletions: 1 }])));
      for (let i = 0; i < 4; i++) await flush();
      assert.deepEqual(requested, [{ repoPath: '/alpha', count: 50 }, { repoPath: '/alpha', count: 25 }]);
      assert.deepEqual(alphaRows[0].diff_stat, { additions: 3, deletions: 1 });
      assert.equal(alphaRows[50].diff_stat, undefined);

      // Switch to bravo while alpha batch 2 is pending.
      provider.open(repositories[1]);
      for (let i = 0; i < 4; i++) await flush();
      assert.ok(pending[1].signal.aborted);
      pending[2].resolve({ [bravoRows[0].oid]: { additions: 1, deletions: 0 } });
      for (let i = 0; i < 4; i++) await flush();

      // Revisit alpha: only the remaining 25 rows should be requested.
      provider.open(repositories[0]);
      for (let i = 0; i < 4; i++) await flush();
      assert.deepEqual(requested.at(-1), { repoPath: '/alpha', count: 25 });
      pending[3].resolve(Object.fromEntries(pending[3].oids.map(oid => [oid, { additions: 7, deletions: 2 }])));
      for (let i = 0; i < 4; i++) await flush();
      assert.deepEqual(alphaRows[74].diff_stat, { additions: 7, deletions: 2 });
    } finally { provider.dispose(); }
  });
});

test('failing a later statistics batch preserves earlier batch stats and retries missing rows on revisit', async () => {
  await withGraphProvider(async GraphProvider => {
    const repo = { rootUri: { fsPath: '/repo', toString: () => '/repo' } };
    const tree = { git: { repositories: [repo] }, isVisible: () => true, repositoryToken: () => 1,
      isCurrentRepository: () => true, onDidChangeTreeData: () => ({ dispose() {} }) };
    const rows = Array.from({ length: 70 }, (_, index) => ({ oid: oidFor(index + 1) }));
    const batches = [], messages = [];
    let failSecond = true;
    const backend = {
      generation: 1,
      graphRevision: async () => ({ revision: 'c'.repeat(64) }),
      graph: async () => ({ rows, branches: [], stats_repo_identity: 'd'.repeat(64) }),
      graphStats: async (_repo, _identity, oids) => {
        batches.push([...oids]);
        if (batches.length === 2 && failSecond) {
          failSecond = false;
          throw new Error('Git content worker timed out.');
        }
        return Object.fromEntries(oids.map(oid => [oid, { additions: 2, deletions: 1 }]));
      }
    };
    const provider = new GraphProvider(tree, backend, {}, '/extension', undefined, undefined, { sidebar: true });
    try {
      provider.panel = { visible: true, dispose() {}, webview: { postMessage: message => messages.push(message) } };
      provider.ready = true;
      provider.open(repo);
      for (let i = 0; i < 6; i++) await flush();
      const errors = messages.filter(message => message.type === 'graphStats' && message.error);
      assert.equal(errors.length, 1);
      assert.equal(errors[0].error, 'Git content worker timed out.');
      assert.deepEqual(rows[0].diff_stat, { additions: 2, deletions: 1 });
      assert.equal(rows[50].diff_stat, undefined);

      // Revisit retries only the 20 failed rows.
      provider.open(repo);
      for (let i = 0; i < 6; i++) await flush();
      assert.deepEqual(batches.map(batch => batch.length), [50, 20, 20]);
      assert.deepEqual(rows[69].diff_stat, { additions: 2, deletions: 1 });
    } finally { provider.dispose(); }
  });
});
