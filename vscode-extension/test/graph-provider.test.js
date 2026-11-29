'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const Module = require('node:module');
const path = require('node:path');
const fs = require('node:fs');
const os = require('node:os');
const { installGitSideFixture } = require('./git-side-fixture');

test('outside worktree graph stops when its inspection becomes stale', async () => {
  const load = Module._load;
  const uri = value => ({ fsPath: value, toString: () => value });
  let GraphProvider;
  try {
    Module._load = function(name, ...args) {
      return name === 'vscode' ? { Uri: { file: uri } } : load.call(this, name, ...args);
    };
    ({ GraphProvider } = require('../src/graph-provider'));
  } finally { Module._load = load; }
  const repo = { rootUri: uri('/outside-worktree'), externalToken: 'selected-worktree' };
  const tree = { git: { repositories: [] }, onDidChangeTreeData: () => ({ dispose() {} }) };
  const provider = new GraphProvider(tree, {}, {}, '/extension', undefined, undefined, { sidebar: true });
  let current = true;
  try {
    provider.open(repo, () => true, undefined, { current: () => current });
    assert.equal(provider.currentRepo(), repo);
    current = false;
    assert.equal(provider.currentRepo(), undefined);
  } finally {
    provider.dispose();
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('commit graph opens Unix filenames containing literal backslashes', { skip: process.platform === 'win32' }, async () => {
  const calls = [], messages = [];
  const uri = value => ({ fsPath: value, toString: () => value, with: change => ({ fsPath: value, ...change }) });
  const vscode = { Uri: { file: uri }, commands: { async executeCommand(...args) { calls.push(args); } } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : load.call(this, name, ...args); };
    const { GraphProvider } = require('../src/graph-provider');
    const root = path.resolve('workspace/repo');
    const repo = { rootUri: uri(root), async buffer(ref) { return Buffer.from(ref); } };
    const tree = { git: { get repositories() { return [{ ...repo }]; } }, isVisible: () => true,
      repositoryToken: () => 1, isCurrentRepository: (_repo, token) => token === 1,
      onDidChangeTreeData: () => ({ dispose() {} }) };
    const oid = 'a'.repeat(40), parent = 'b'.repeat(40);
    const oldPath = 'old\\..\\file.txt', newPath = 'new\\..\\file.txt';
    const backend = { async commitFiles() { return { repo_identity: 'e'.repeat(64), files: [{ status: 'R', path: newPath, old_path: oldPath }] }; },
      async repoBlobMetadata(_repo, _identity, ref) { return { oid: '1'.repeat(40), mode: 0o100644, size: 40, head_oid: ref }; } };
    installGitSideFixture(backend, () => repo);
    const git = { toGitUri: (value, ref) => ({ fsPath: value.fsPath, ref }) };
    const links = { async createLiveBinary(value, metadata, read, guard) {
      assert.equal(await guard(), true);
      const details = await metadata();
      return { scheme: 'gitpane-blob', fsPath: value.fsPath, ref: details.ref, guard, read: () => read(details) };
    } };
    const provider = new GraphProvider(tree, backend, git, '/extension', undefined, links);
    provider.repoKey = repo.rootUri.toString();
    provider.panel = { visible: true, webview: { postMessage: message => messages.push(message) }, dispose() {} };
    provider.rows.set(oid, { oid, parent_oids: [parent] });
    try {
      await provider.loadCommit(oid);
      const file = messages.at(-1).files[0];
      await provider.openCommitFile(file.id);
      assert.equal(calls.length, 1);
      assert.equal(calls[0][0], 'vscode.diff');
      assert.equal(calls[0][1].fsPath, path.join(root, oldPath));
      assert.equal(calls[0][1].ref, parent);
      assert.equal(calls[0][2].fsPath, path.join(root, newPath));
      assert.equal(calls[0][2].ref, oid);
    } finally { provider.dispose(); }
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('commit files open native diffs against the first parent and reject stale actions', async () => {
  const messages = [];
  const commands = [];
  const errors = [];
  let receive, onDispose, onTreeChange, panelOptions;
  const panel = {
    webview: {
      postMessage(message) { messages.push(message); },
      onDidReceiveMessage(handler) { receive = handler; }
    },
    onDidDispose(handler) { onDispose = handler; },
    dispose() { onDispose(); },
    reveal() {}
  };
  const uri = value => ({ fsPath: value, toString: () => value,
    with: change => ({ fsPath: value, ...change }) });
  const vscode = {
    Uri: { file: uri, joinPath: (...parts) => parts.join('/') },
    ViewColumn: { Active: 1 },
    window: { createWebviewPanel: (_type, _title, _column, options) => { panelOptions = options; return panel; }, showErrorMessage: message => { errors.push(message); } },
    commands: { async executeCommand(...args) { commands.push(args); } }
  };
  const load = Module._load;
  let GraphProvider;
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      return load.call(this, name, ...args);
    };
    ({ GraphProvider } = require('../src/graph-provider'));
  } finally { Module._load = load; }

  const root = path.resolve('workspace/repo');
  const repo = { rootUri: uri(root), async buffer(ref) { return Buffer.from(ref); } };
  let visible = true;
  let linked = true;
  let worktreeLinked = true;
  let incarnation = 1;
  const tree = {
    git: { get repositories() { return [{ ...repo }]; } },
    isVisible: () => visible,
    repositoryToken: () => incarnation,
    isCurrentRepository: (_, token) => visible && token === incarnation,
    onDidChangeTreeData(handler) { onTreeChange = handler; return { dispose() {} }; }
  };
  const rootOid = 'a'.repeat(40);
  const mergeOid = 'b'.repeat(40);
  const firstParent = 'c'.repeat(40);
  let labelMaxLen;
  const backend = {
    async repoBlobMetadata(_repo, _identity, ref) { return { oid: '1'.repeat(40), mode: 0o100644, size: 40, head_oid: ref }; },
    async graphRevision() { return { revision: 'a'.repeat(64) }; },
    async graph() { return { branches: [], label_max_len: labelMaxLen, rows: [
      { oid: rootOid, parent_oids: [] },
      { oid: mergeOid, parent_oids: [firstParent, 'd'.repeat(40)] }
    ] }; },
    async commitFiles(_repo, oid) {
      return { repo_identity: 'e'.repeat(64), message: oid === rootOid ? 'Initial commit' : 'Merge branch\n\nResolve overlapping edits.',
        parent_oid: oid === rootOid ? null : firstParent, files: [
        { status: oid === rootOid ? 'A' : 'M', path: 'src/file with spaces.rs' },
        { status: 'M', path: 'vendor/module', is_submodule: true,
          gitlink: { old: { kind: 'gitlink', oid: '1'.repeat(40), mode: 57344 }, new: { kind: 'gitlink', oid: '2'.repeat(40), mode: 57344 } } },
        { status: 'R', path: 'new/location.rs', old_path: 'old/location.rs' }
      ] };
    }
  };
  installGitSideFixture(backend, () => repo);
  const git = { toGitUri: (value, ref) => ({ fsPath: value.fsPath, ref }) };
  const links = { async validateStaticIdentity(_repo, _identity, guard) { return guard(); },
    async createStatic(_uri, content, guard) { assert.equal(await guard(), true); return { scheme: 'gitpane-link', content, guard }; },
    async createLiveBinary(value, metadata, read, guard) {
      assert.equal(await guard(), true);
      const details = await metadata();
      return { scheme: 'gitpane-blob', fsPath: value.fsPath, ref: details.ref, guard, read: () => read(details) };
    } };
  const provider = new GraphProvider(tree, backend, git, '/extension', undefined, links);
  try {
    Module._load = function(name, ...args) {
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    provider.open(repo, () => linked, undefined, { current: () => worktreeLinked, contextKey: 'parent-worktree' });
    assert.deepEqual(panelOptions.localResourceRoots, ['/extension/src']);
  } finally { Module._load = load; }

  try {
    await receive({ type: 'ready' });
    assert.equal(messages.at(-1).rows.length, 2);
    assert.equal(messages.at(-1).labelMaxLen, 24);
    labelMaxLen = 0;
    await receive({ type: 'refresh' });
    assert.equal(messages.at(-1).labelMaxLen, 0);
    labelMaxLen = 7;
    await receive({ type: 'refresh' });
    assert.equal(messages.at(-1).labelMaxLen, 7);
    provider.configureView({ refreshInterval: 17000, graphFirstParent: true, graphLabelMaxLength: 3 });
    await receive({ type: 'refresh' });
    assert.equal(messages.at(-1).labelMaxLen, 3);
    labelMaxLen = -1;
    await receive({ type: 'refresh' });
    assert.match(messages.at(-1).error, /invalid graph label length/i);
    labelMaxLen = undefined;
    provider.configureView({ refreshInterval: 5000, graphFirstParent: false, graphLabelMaxLength: undefined });
    await receive({ type: 'refresh' });
    await receive({ type: 'selectCommit', oid: rootOid });
    assert.equal(messages.at(-1).message, 'Initial commit');
    const rootFile = messages.at(-1).files[0];
    await receive({ type: 'openCommitFile', id: rootFile.id });
    assert.equal(commands[0][0], 'vscode.diff');
    assert.equal(commands[0][1].scheme, 'gitpane-empty');
    assert.equal(commands[0][2].ref, rootOid);

    await receive({ type: 'selectCommit', oid: mergeOid });
    assert.equal(messages.at(-1).message, 'Merge branch\n\nResolve overlapping edits.');
    const mergeFile = messages.at(-1).files[0];
    await receive({ type: 'openCommitFile', id: rootFile.id });
    assert.equal(commands.length, 1);
    await receive({ type: 'openCommitFile', id: mergeFile.id });
    assert.equal(commands[1][0], 'vscode.diff');
    assert.equal(commands[1][1].ref, firstParent);
    assert.equal(commands[1][2].ref, mergeOid);
    assert.equal(commands[1][2].fsPath, path.join(root, 'src/file with spaces.rs'));
    assert.equal(commands[1][3], `${path.join(root, 'src/file with spaces.rs')} (${mergeOid.slice(0, 8)})`);
    await receive({ type: 'openCommitFile', id: messages.at(-1).files[1].id });
    assert.equal(commands.length, 3);
    assert.equal(commands[2][1].content, `Subproject commit ${'1'.repeat(40)}\n`);
    assert.equal(commands[2][2].content, `Subproject commit ${'2'.repeat(40)}\n`);
    await receive({ type: 'openCommitFile', id: messages.at(-1).files[2].id });
    assert.equal(commands[3][1].fsPath, path.join(root, 'old/location.rs'));
    assert.equal(commands[3][1].ref, firstParent);
    assert.equal(commands[3][2].fsPath, path.join(root, 'new/location.rs'));
    assert.equal(commands[3][2].ref, mergeOid);

    await receive({ type: 'refresh' });
    assert.equal(messages.at(-1).type, 'commitFiles');
    assert.equal(messages.at(-1).oid, mergeOid);

    linked = false;
    assert.equal(await commands[1][1].guard(), true, 'an open diff survives a graph selection change');
    worktreeLinked = false;
    assert.equal(await commands[1][1].guard(), false, 'an open diff rejects a replaced worktree relationship');
    await receive({ type: 'openCommitFile', id: mergeFile.id });
    assert.equal(commands.length, 4);
    provider.open(repo);
    await receive({ type: 'ready' });
    await receive({ type: 'selectCommit', oid: mergeOid });
    const reopenedFile = messages.at(-1).files[0];
    await receive({ type: 'openCommitFile', id: reopenedFile.id });
    assert.equal(commands.length, 5);

    incarnation++;
    await receive({ type: 'openCommitFile', id: reopenedFile.id });
    assert.equal(commands.length, 5);
    provider.open(repo);
    await receive({ type: 'ready' });
    await receive({ type: 'selectCommit', oid: mergeOid });
    const newFile = messages.at(-1).files[0];
    await receive({ type: 'openCommitFile', id: newFile.id });
    assert.equal(commands.length, 6);

    visible = false;
    onTreeChange();
    await receive({ type: 'openCommitFile', id: mergeFile.id });
    assert.equal(commands.length, 6);
    assert.match(messages.at(-1).error, /workspace/);
  } finally { provider.dispose(); }
});

test('committed gitlinks use their tree endpoints and reject stale or unsupported selections', async () => {
  const commands = [], messages = [];
  const uri = value => ({ fsPath: value, toString: () => value, with: change => ({ fsPath: value, ...change }) });
  const vscode = { Uri: { file: uri }, commands: { async executeCommand(...args) { commands.push(args); } } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : load.call(this, name, ...args); };
    const { GraphProvider } = require('../src/graph-provider');
    const repo = { rootUri: uri(path.resolve('workspace/repo')), async buffer(ref) { return Buffer.from(ref); } };
    let current = true, hold = false, release;
    const tree = { git: { get repositories() { return [{ ...repo }]; } }, isVisible: () => current, repositoryToken: () => 1,
      isCurrentRepository: (_repo, token) => current && token === 1,
      onDidChangeTreeData: () => ({ dispose() {} }) };
    const oid = 'a'.repeat(40), parent = 'b'.repeat(40), before = '1'.repeat(40), after = '2'.repeat(40);
    let response;
    const backend = { async commitFiles() {
      const result = structuredClone(response);
      if (hold) await new Promise(resolve => { release = resolve; });
      return result;
    }, async submoduleHistoricalContent(repoPath, identity, commit, relative, blobOid, mode) {
      assert.equal(repoPath, repo.rootUri.fsPath);
      assert.equal(identity, 'f'.repeat(64));
      assert.equal(relative, 'child');
      assert.equal(blobOid, '3'.repeat(40));
      assert.equal(mode, 33188);
      assert.ok(commit === oid || commit === parent);
      return { size: 40 };
    } };
    const links = { async validateStaticIdentity(_repo, _identity, guard) { return guard(); },
      async createStatic(_uri, content, guard) { assert.equal(await guard(), true); return { content, guard }; },
      async createBinary(_uri, metadata, read, guard) { assert.equal(await guard(), true);
        assert.equal((await metadata()).size, 40); return { ref: (await read()).toString(), guard }; } };
    const provider = new GraphProvider(tree, backend, { toGitUri: (value, ref) => ({ fsPath: value.fsPath, ref }) }, '/extension', undefined, links);
    provider.repoKey = repo.rootUri.toString();
    provider.panel = { visible: true, webview: { postMessage: message => messages.push(message) }, dispose() {} };
    provider.ready = true;
    const pointer = value => ({ kind: 'gitlink', oid: value, mode: 57344 });
    const regular = { kind: 'file', oid: '3'.repeat(40), mode: 33188 };
    const cases = [
      { status: 'A', parent: null, old: null, new: pointer(after), left: 'empty', right: after },
      { status: 'D', parent, old: pointer(before), new: null, left: before, right: 'empty' },
      { status: 'T', parent, old: pointer(before), new: regular, left: before, right: oid },
      { status: 'T', parent, old: regular, new: pointer(after), left: parent, right: after },
      { status: 'R', parent, old: pointer(before), new: pointer(after), left: before, right: after, oldPath: 'old-child' }
    ];
    for (const item of cases) {
      response = { repo_identity: 'f'.repeat(64), parent_oid: item.parent, files: [{ path: 'child', status: item.status,
        ...(item.oldPath ? { old_path: item.oldPath } : {}), is_submodule: true, gitlink: { old: item.old, new: item.new } }] };
      provider.rows.set(oid, { oid, parent_oids: item.parent ? [item.parent] : [] });
      await provider.loadCommit(oid);
      const id = messages.at(-1).files[0].id;
      await provider.openCommitFile(id);
      const diff = commands.at(-1);
      const value = side => side.content ? side.content.match(/[a-f0-9]{40}/)[0] : side.ref || (side.scheme === 'gitpane-empty' ? 'empty' : undefined);
      assert.equal(value(diff[1]), item.left);
      assert.equal(value(diff[2]), item.right);
      assert.equal(diff[3], `${path.join(repo.rootUri.fsPath, 'child')} (${oid.slice(0, 8)})`);
    }
    const pointerDocument = commands.at(-1)[1];
    provider.selected = 'c'.repeat(40);
    assert.equal(await pointerDocument.guard(), true, 'changing the selected commit keeps the open pointer document readable');
    const panel = provider.panel;
    provider.panel = undefined;
    assert.equal(await pointerDocument.guard(), true, 'closing the graph keeps the open pointer document readable');
    provider.panel = panel;
    provider.selected = oid;
    response.files[0].gitlink.old = { kind: 'tree', oid: before, mode: 16384 };
    await provider.loadCommit(oid);
    await assert.rejects(provider.openCommitFile(messages.at(-1).files[0].id), /directory/i);
    response.files[0].gitlink.old = pointer(before);
    await provider.loadCommit(oid);
    const replacedId = messages.at(-1).files[0].id;
    response.repo_identity = 'e'.repeat(64);
    await assert.rejects(provider.openCommitFile(replacedId), /no longer available/i);
    response.repo_identity = 'f'.repeat(64);
    await provider.loadCommit(oid);
    const staleId = messages.at(-1).files[0].id;
    const count = commands.length;
    hold = true;
    const pending = provider.openCommitFile(staleId);
    while (!release) await new Promise(resolve => setImmediate(resolve));
    current = false;
    release();
    await assert.rejects(pending, /no longer available/i);
    assert.equal(commands.length, count);
    provider.dispose();
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('graph filters retain catalog choices, distinguish all and none, and reject stale picks', async () => {
  const messages = [];
  const calls = [];
  const queue = [];
  const panel = {
    webview: { postMessage: message => messages.push(message), onDidReceiveMessage() {} },
    onDidDispose(handler) { this.onDispose = handler; },
    dispose() { this.onDispose(); }, reveal() {}
  };
  const uri = value => ({ fsPath: value, toString: () => value });
  const vscode = {
    Uri: { file: uri, joinPath: (...parts) => parts.join('/') }, ViewColumn: { Active: 1 },
    window: {
      createWebviewPanel: () => panel,
      async showQuickPick(choices, options) {
        const choose = queue.shift();
        assert.ok(choose, 'unexpected filter picker');
        return choose(choices, options);
      },
      async showInformationMessage() {}, async showErrorMessage(message) { throw new Error(message); }
    }
  };
  const load = Module._load;
  let GraphProvider;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    ({ GraphProvider } = require('../src/graph-provider'));
    const root = path.resolve('workspace/repo');
    const repo = { rootUri: uri(root) };
    let visible = true;
    const tree = { git: { repositories: [repo] }, isVisible: () => visible,
      repositoryToken: () => 1, isCurrentRepository: (_, token) => visible && token === 1,
      onDidChangeTreeData() { return { dispose() {} }; } };
    const backend = {
      async graphRevision() { return { revision: 'a'.repeat(64) }; },
      async graph(_root, firstParent, filters) {
        calls.push({ firstParent, filters: structuredClone(filters) });
        const rows = [{ oid: 'a'.repeat(40), author: 'Ada' }, { oid: 'b'.repeat(40), author: 'Bob' }];
        return { branches: ['main', 'feature/a'], rows: filters.branches?.length === 0 ? [] :
          rows.filter(row => filters.authors === null || filters.authors.includes(row.author)) };
      }
    };
    const provider = new GraphProvider(tree, backend, {}, '/extension');
    provider.open(repo);
    try {
      await provider.receive({ type: 'ready' });
      assert.deepEqual(calls.at(-1).filters, { branches: null, authors: null,
        refs: { local: true, remote: true, tags: true, stashes: true } });
      queue.push(choices => choices.find(item => item.category === 'branches'));
      queue.push((choices, options) => { assert.equal(options.canPickMany, true); assert.equal(choices.length, 2); return []; });
      await provider.receive({ type: 'openFilters' });
      assert.deepEqual(calls.at(-1).filters.branches, []);
      assert.equal(messages.at(-1).rows.length, 0);

      queue.push(choices => choices.find(item => item.category === 'authors'));
      queue.push(choices => {
        assert.deepEqual(choices.map(item => item.value), ['Ada', 'Bob']);
        return choices.filter(item => item.value === 'Bob');
      });
      await provider.receive({ type: 'openFilters' });
      assert.deepEqual(calls.at(-1).filters.authors, ['Bob']);
      assert.deepEqual(calls.at(-1).filters.branches, []);

      queue.push(choices => choices.find(item => item.category === 'refs'));
      queue.push(choices => choices.filter(item => ['local', 'tags'].includes(item.value)));
      await provider.receive({ type: 'openFilters' });
      assert.deepEqual(calls.at(-1).filters.refs, { local: true, remote: false, tags: true, stashes: false });

      queue.push(choices => choices.find(item => item.category === 'branches'));
      queue.push(choices => choices);
      await provider.receive({ type: 'openFilters' });
      assert.equal(calls.at(-1).filters.branches, null);

      queue.push(choices => choices.find(item => item.category === 'reset'));
      await provider.receive({ type: 'openFilters' });
      assert.deepEqual(calls.at(-1).filters, { branches: null, authors: null,
        refs: { local: true, remote: true, tags: true, stashes: true } });

      const beforeCancel = calls.length;
      queue.push(() => undefined);
      await provider.receive({ type: 'openFilters' });
      assert.equal(calls.length, beforeCancel);

      let finish;
      queue.push(choices => choices.find(item => item.category === 'authors'));
      queue.push(choices => new Promise(resolve => { finish = () => resolve([choices[0]]); }));
      const pending = provider.receive({ type: 'openFilters' });
      await new Promise(resolve => setImmediate(resolve));
      visible = false;
      finish();
      await pending;
      assert.equal(calls.length, beforeCancel);
    } finally { provider.dispose(); }
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('graph collapses only visible side branches and does not open placeholder commits', async () => {
  const messages = [];
  const calls = [];
  const oid = 'a'.repeat(40);
  const trunk = 'b'.repeat(40);
  const panel = {
    webview: { postMessage: message => messages.push(message), onDidReceiveMessage() {} },
    onDidDispose(handler) { this.onDispose = handler; },
    dispose() { this.onDispose(); }, reveal() {}
  };
  const uri = value => ({ fsPath: value, toString: () => value });
  const vscode = {
    Uri: { joinPath: (...parts) => parts.join('/') }, ViewColumn: { Active: 1 },
    window: { createWebviewPanel: () => panel, showErrorMessage() {} }
  };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    const { GraphProvider } = require('../src/graph-provider');
    const root = path.resolve('workspace/repo');
    const repo = { rootUri: uri(root) };
    let visible = true;
    let detailCalls = 0;
    const tree = { git: { repositories: [repo] }, isVisible: () => visible,
      repositoryToken: () => 1, isCurrentRepository: (_, token) => visible && token === 1,
      onDidChangeTreeData() { return { dispose() {} }; } };
    const backend = {
      async graphRevision() { return { revision: 'a'.repeat(64) }; },
      async graph(_repo, firstParent, _filters, collapsed) {
        calls.push({ firstParent, collapsed: [...collapsed] });
        return { branches: [], rows: [
          { oid: trunk, segment_id: null, collapsed: null },
          { oid, segment_id: oid, collapsed: collapsed.includes(oid) ? { id: oid, count: 2 } : null }
        ] };
      },
      async commitFiles() { detailCalls++; return { files: [] }; }
    };
    const provider = new GraphProvider(tree, backend, {}, '/extension');
    provider.configureView({ refreshInterval: 5000, graphFirstParent: true, graphLabelMaxLength: undefined });
    provider.open(repo);
    try {
      await provider.receive({ type: 'ready' });
      assert.equal(calls.at(-1).firstParent, true);
      await provider.receive({ type: 'firstParent', value: false });
      provider.configureView({ refreshInterval: 17000, graphFirstParent: false, graphLabelMaxLength: undefined });
      await provider.receive({ type: 'refresh' });
      assert.equal(calls.at(-1).firstParent, false);
      provider.configureView({ refreshInterval: 17000, graphFirstParent: true, graphLabelMaxLength: undefined });
      await provider.receive({ type: 'refresh' });
      assert.equal(calls.at(-1).firstParent, false);
      assert.deepEqual(calls.at(-1).collapsed, []);
      await provider.receive({ type: 'toggleCollapse', id: 'c'.repeat(40) });
      assert.equal(calls.length, 4);
      await provider.receive({ type: 'toggleCollapse', id: oid });
      assert.deepEqual(calls.at(-1).collapsed, [oid]);
      assert.equal(messages.at(-1).collapsedCount, 1);
      assert.equal(messages.at(-1).rows[1].collapsed.count, 2);
      await provider.receive({ type: 'selectCommit', oid });
      assert.equal(detailCalls, 0);
      await provider.receive({ type: 'toggleCollapse', id: oid });
      assert.deepEqual(calls.at(-1).collapsed, []);
      await provider.receive({ type: 'selectCommit', oid });
      assert.equal(detailCalls, 1);
      await provider.receive({ type: 'toggleCollapse', id: oid });
      await provider.receive({ type: 'expandAll' });
      assert.deepEqual(calls.at(-1).collapsed, []);
      await provider.receive({ type: 'toggleCollapse', id: oid });
      await provider.receive({ type: 'firstParent', value: true });
      assert.deepEqual(calls.at(-1), { firstParent: true, collapsed: [] });
      const count = calls.length;
      visible = false;
      await provider.receive({ type: 'toggleCollapse', id: oid });
      assert.equal(calls.length, count);
    } finally { provider.dispose(); }
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('revisiting an unchanged graph restores its stats and reloads changed history or options', async () => {
  const repositories = ['alpha', 'bravo'].map(name => ({ rootUri: { fsPath: name, toString: () => name } }));
  const tree = { git: { repositories }, isVisible: () => true, repositoryToken: () => 1,
    isCurrentRepository: () => true, onDidChangeTreeData: () => ({ dispose() {} }) };
  let revision = 'a'.repeat(64), additions = 12, unavailable = false;
  const backend = { generation: 0, async graphRevision() { return { revision }; },
    async graph(name, firstParent) {
      if (unavailable) throw Error('Full history unavailable');
      return { rows: [{ oid: '1'.repeat(40), message: name, diff_stat: { additions }, firstParent }], branches: [] };
    } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  let provider, resolve;
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? {} : load.call(this, name, ...args); };
    const { GraphProvider } = require('../src/graph-provider');
    provider = new GraphProvider(tree, backend, {}, '/extension', undefined, undefined, { sidebar: true });
    provider.panel = { visible: true, dispose() {}, webview: { postMessage(message) {
      if (message.type === 'graph' && !message.loading) resolve(message);
    } } };
    provider.ready = true;
    async function visit(index) {
      const message = new Promise(done => { resolve = done; });
      provider.open(repositories[index]);
      return message;
    }
    await visit(0);
    await visit(1);
    unavailable = true;
    const restored = await visit(0);
    assert.equal(restored.rows[0].message, 'alpha');
    assert.equal(restored.rows[0].diff_stat.additions, 12);
    unavailable = false;
    additions = 24;
    revision = 'b'.repeat(64);
    assert.equal((await visit(0)).rows[0].diff_stat.additions, 24);
    provider.defaultFirstParent = true;
    assert.equal((await visit(0)).rows[0].firstParent, true);
    backend.generation++;
    additions = 36;
    assert.equal((await visit(0)).rows[0].diff_stat.additions, 36);
  } finally {
    provider?.dispose();
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('history stays interactive while counts load and switching owners cancels stale counts', async () => {
  const repositories = ['alpha', 'bravo'].map(name => ({ rootUri: { fsPath: name, toString: () => name } }));
  const tree = { git: { repositories }, isVisible: () => true, repositoryToken: () => 1,
    isCurrentRepository: () => true, onDidChangeTreeData: () => ({ dispose() {} }) };
  const oid = 'a'.repeat(40), requests = [], messages = [];
  const backend = { graphRevision: async () => ({ revision: '1'.repeat(64) }),
    graph: async () => ({ rows: [{ oid }], branches: [], stats_repo_identity: '2'.repeat(64) }),
    graphStats: (repo, identity, oids, signal) => new Promise(resolve => requests.push({ signal, resolve })),
    commitFiles: async () => ({ files: [] }) };
  const load = Module._load;
  let provider;
  try {
    delete require.cache[require.resolve('../src/graph-provider')];
    Module._load = function(name, ...args) { return name === 'vscode' ? {} : load.call(this, name, ...args); };
    const { GraphProvider } = require('../src/graph-provider');
    provider = new GraphProvider(tree, backend, {}, '/extension', undefined, undefined, { sidebar: true });
    provider.panel = { visible: true, dispose() {}, webview: { postMessage: message => messages.push(message) } };
    provider.ready = true;
    const tick = () => new Promise(resolve => setImmediate(resolve));
    provider.open(repositories[0]);
    await tick();
    await provider.receive({ type: 'selectCommit', oid });
    assert.ok(messages.some(m => m.type === 'commitFiles' && m.oid === oid && !m.loading && !m.error));
    provider.open(repositories[1]);
    await tick();
    assert.ok(requests[0].signal.aborted);
    requests[0].resolve({ [oid]: { additions: 17, deletions: 0 } });
    requests[1].resolve({ [oid]: { additions: 5, deletions: 2 } });
    await tick();
    assert.deepEqual(messages.filter(m => m.type === 'graphStats').map(m => m.stats[oid]), [{ additions: 5, deletions: 2 }]);
  } finally {
    provider?.dispose();
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('changing poll intervals preserves queued HEAD updates and stops while hidden', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const messages = [];
  let viewState, treeChanged;
  const panel = { visible: true, webview: { postMessage: value => messages.push(value), onDidReceiveMessage() {} },
    onDidChangeViewState(handler) { viewState = handler; }, onDidDispose() {}, dispose() {}, reveal() {} };
  const repo = { rootUri: { fsPath: '/repo', toString: () => '/repo' }, state: { HEAD: { commit: 'initial' } } };
  const tree = { git: { repositories: [repo] }, isVisible: () => true, repositoryToken: () => 1,
    isCurrentRepository: () => true, onDidChangeTreeData(handler) { treeChanged = handler; return { dispose() {} }; } };
  let revision = 'a'.repeat(64);
  const backend = { async graphRevision() { return { revision }; },
    async graph() { return { rows: [], branches: [repo.state.HEAD.commit] }; } };
  const vscode = { Uri: { joinPath: (...parts) => parts.join('/') }, ViewColumn: { Active: 1 },
    window: { createWebviewPanel: () => panel } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '' };
      return load.call(this, name, ...args);
    };
    const { GraphProvider } = require('../src/graph-provider');
    const provider = new GraphProvider(tree, backend, {}, '/extension');
    try {
      provider.open(repo);
      await provider.receive({ type: 'ready' });
      repo.state.HEAD.commit = 'updated';
      revision = 'b'.repeat(64);
      treeChanged();
      provider.configureView({ refreshInterval: 300000, graphFirstParent: false, graphLabelMaxLength: undefined });
      t.mock.timers.tick(0);
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(provider.branches, ['updated']);
      const count = messages.length;
      revision = 'c'.repeat(64);
      t.mock.timers.tick(299999);
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(messages.length, count);
      t.mock.timers.tick(1);
      await new Promise(resolve => setImmediate(resolve));
      assert.ok(messages.length > count);
      panel.visible = false;
      viewState();
      const hiddenCount = messages.length;
      provider.configureView({ refreshInterval: 1000, graphFirstParent: false, graphLabelMaxLength: undefined });
      t.mock.timers.tick(300000);
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(messages.length, hiddenCount);
      panel.visible = true;
      viewState();
      t.mock.timers.tick(0);
      await new Promise(resolve => setImmediate(resolve));
      assert.ok(messages.length > hiddenCount);
    } finally { provider.dispose(); }
  } finally { Module._load = load; delete require.cache[require.resolve('../src/graph-provider')]; }
});

test('visible graphs refresh when refs change, reject late polls, and recover from errors', async () => {
  const messages = [];
  const calls = [];
  const commands = [];
  let viewState;
  const panel = {
    visible: true,
    webview: { postMessage: message => messages.push(message), onDidReceiveMessage() {} },
    onDidChangeViewState(handler) { viewState = handler; },
    onDidDispose(handler) { this.onDispose = handler; },
    dispose() { this.onDispose(); }, reveal() {}
  };
  const uri = value => ({ fsPath: value, toString: () => value, with: change => ({ fsPath: value, ...change }) });
  const vscode = { Uri: { joinPath: (...parts) => parts.join('/'), file: uri }, ViewColumn: { Active: 1 },
    window: { createWebviewPanel: () => panel }, commands: { async executeCommand(...args) { commands.push(args); } } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    const { GraphProvider } = require('../src/graph-provider');
    const repo = { rootUri: uri(path.resolve('workspace/repo')), state: { HEAD: { commit: 'initial' } } };
    let incarnation = 1;
    let active = true;
    let onTreeChange;
    const tree = { git: { repositories: [repo] }, isVisible: () => true,
      repositoryToken: () => incarnation, isCurrentRepository: (_, token) => active && token === incarnation,
      onDidChangeTreeData(handler) { onTreeChange = handler; return { dispose() {} }; } };
    const oid = '1'.repeat(40);
    let revision = 'a'.repeat(64);
    let revisionError;
    let pendingRevision;
    let pendingGraph;
    let changeDuringGraph;
    const backend = {
      async graphRevision() {
        if (revisionError) throw new Error(revisionError);
        if (pendingRevision) return pendingRevision;
        return { revision };
      },
      async graph(_repo, firstParent, filters, collapsed) {
        calls.push({ firstParent, filters: structuredClone(filters), collapsed: [...collapsed] });
        if (changeDuringGraph) { revision = changeDuringGraph; changeDuringGraph = undefined; }
        if (pendingGraph) return pendingGraph;
        return { branches: ['main'], rows: [{ oid, parent_oids: [], segment_id: oid,
          collapsed: collapsed.includes(oid) ? { id: oid, count: 1 } : null }] };
      },
      async commitFiles() { return { files: [{ path: 'changed.txt', status: 'A', is_submodule: false }] }; }
    };
    const provider = new GraphProvider(tree, backend, { toGitUri: (value, ref) => ({ ...value, ref }) }, '/extension');
    provider.open(repo);
    try {
      await provider.receive({ type: 'ready' });
      await provider.receive({ type: 'selectCommit', oid });
      const oldFile = messages.at(-1).files[0].id;
      provider.filters.refs.tags = false;
      revision = 'b'.repeat(64);
      await provider.pollRevision();
      assert.equal(calls.length, 2);
      assert.equal(calls.at(-1).filters.refs.tags, false);
      assert.equal(messages.at(-1).type, 'commitFiles');
      assert.equal(messages.at(-1).oid, oid);
      await provider.receive({ type: 'openCommitFile', id: oldFile });
      assert.equal(commands.length, 0, 'old file actions are invalidated by refresh');
      await provider.pollRevision();
      assert.equal(calls.length, 2, 'unchanged revision does not reload graph');

      revisionError = 'fingerprint unavailable';
      await provider.pollRevision();
      assert.match(messages.at(-1).error, /fingerprint unavailable/);
      revisionError = undefined;
      await provider.pollRevision();
      assert.equal(calls.length, 3);
      assert.equal(messages.at(-1).oid, oid, 'selection survives recovery');

      let finish;
      pendingRevision = new Promise(resolve => { finish = resolve; });
      const pending = provider.pollRevision();
      await Promise.resolve();
      await provider.pollRevision();
      panel.visible = false;
      viewState();
      assert.equal(provider.revision, undefined, 'reveal must reload invalidated file actions even without ref changes');
      const messageCountWhileHidden = messages.length;
      repo.state.HEAD.commit = 'updated';
      onTreeChange();
      assert.equal(messages.length, messageCountWhileHidden, 'HEAD updates do not load hidden graphs');
      finish({ revision: 'c'.repeat(64) });
      await pending;
      pendingRevision = undefined;
      assert.equal(calls.length, 3, 'hidden panel ignores a late revision');
      assert.equal(provider.pollTimer, undefined);
      panel.visible = true;
      revision = 'c'.repeat(64);
      viewState();
      await provider.pollRevision();
      assert.equal(calls.length, 4, 'showing the panel checks immediately');

      revision = 'd'.repeat(64);
      changeDuringGraph = 'e'.repeat(64);
      await provider.pollRevision();
      assert.equal(calls.length, 5);
      assert.equal(provider.revision, undefined, 'mid-load ref changes are never accepted as current');
      await provider.pollRevision();
      assert.equal(calls.length, 6);
      assert.equal(provider.revision, 'e'.repeat(64));

      for (const next of ['f', 'a', 'b']) {
        changeDuringGraph = next.repeat(64);
        provider.revision = undefined;
        await provider.pollRevision();
      }
      assert.equal(calls.length, 9);
      await new Promise(resolve => setTimeout(resolve, 50));
      assert.equal(calls.length, 9, 'persistent changes stop immediate retries');
      await provider.pollRevision();
      assert.equal(calls.length, 10);
      assert.equal(provider.revision, 'b'.repeat(64), 'graph recovers when repository activity settles');

      pendingRevision = new Promise(resolve => { finish = resolve; });
      const stale = provider.pollRevision();
      await Promise.resolve();
      incarnation++;
      finish({ revision: 'd'.repeat(64) });
      await stale;
      assert.equal(calls.length, 10, 'a reopened repository rejects a prior incarnation response');

      pendingRevision = undefined;
      provider.open(repo);
      await provider.receive({ type: 'ready' });
      let fail;
      pendingRevision = new Promise((_, reject) => { fail = reject; });
      const staleLoad = provider.receive({ type: 'refresh' });
      const beforeFailure = messages.length;
      incarnation++;
      fail(new Error('stale backend error'));
      await staleLoad;
      assert.equal(messages.length, beforeFailure, 'a stale load error cannot update a replaced repository');

      pendingRevision = undefined;
      provider.open(repo);
      await provider.receive({ type: 'ready' });
      let finishGraph;
      pendingGraph = new Promise(resolve => { finishGraph = resolve; });
      const interruptedLoad = provider.receive({ type: 'refresh' });
      await new Promise(resolve => setImmediate(resolve));
      const callsDuringLoad = calls.length;
      for (const head of ['one', 'two', 'three']) {
        repo.state.HEAD.commit = head;
        onTreeChange();
      }
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(calls.length, callsDuringLoad, 'repeated HEAD events do not overlap a graph load');
      active = false;
      onTreeChange();
      assert.match(messages.at(-1).error, /no longer in the workspace/i);
      active = true;
      pendingGraph = undefined;
      onTreeChange();
      await provider.pollRevision();
      assert.equal(messages.at(-1).loading, false, 'graph reloads after the workspace guard recovers');
      const messageCount = messages.length;
      finishGraph({ branches: [], rows: [] });
      await interruptedLoad;
      assert.equal(messages.length, messageCount, 'an interrupted graph cannot overwrite the recovered graph');
    } finally { provider.dispose(); }
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});

test('backend and ancestor validation errors do not cause rapid graph retries', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-graph-backoff-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const messages = [], commands = [];
  const event = () => ({ dispose() {} });
  class EventEmitter {
    constructor() { this.listeners = new Set(); this.event = fn => { this.listeners.add(fn); return { dispose: () => this.listeners.delete(fn) }; }; }
    fire(value) { for (const fn of this.listeners) fn(value); }
    dispose() { this.listeners.clear(); }
  }
  const uri = value => ({ scheme: 'file', fsPath: value, toString: () => value,
    with: change => ({ fsPath: value, ...change }) });
  const panel = { visible: true, webview: { postMessage: message => messages.push(message), onDidReceiveMessage: event },
    onDidChangeViewState: event, onDidDispose(handler) { this.onDispose = handler; },
    dispose() { this.onDispose(); }, reveal() {} };
  const vscode = { EventEmitter, Uri: { file: uri, joinPath: (...parts) => parts.join('/') }, ViewColumn: { Active: 1 },
    workspace: { workspaceFolders: [{ uri: uri(root) }], onDidChangeWorkspaceFolders: event,
      onDidChangeConfiguration: event, getConfiguration: () => ({ get: name => name === 'sessionBackend' ? 'auto' : '' }) },
    window: { createWebviewPanel: () => panel }, commands: { async executeCommand(...args) { commands.push(args); } } };
  const load = Module._load;
  for (const name of ['../src/repository-tree', '../src/graph-provider']) delete require.cache[require.resolve(name)];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    const { RepositoryTree } = require('../src/repository-tree');
    const { BackendManager } = require('../src/backend-manager');
    const { GraphProvider } = require('../src/graph-provider');
    const repo = { rootUri: uri(root), state: { HEAD: { commit: 'head' }, onDidChange: event } };
    const git = { repositories: [repo], onDidOpenRepository: event, onDidCloseRepository: event };
    let failing = true;
    let revisions = 0, guardCalls = 0, guardFailure = false;
    const oid = 'a'.repeat(40);
    let initializedRoots = [];
    const manager = new BackendManager({ extensionPath: root }, { vscode,
      createClient: () => ({ async initialize(roots) { initializedRoots = roots; }, async workspaceRootIdentities() {
        return { roots: initializedRoots.map(path => ({ path, source: root, identity: 'a'.repeat(64) })) };
      }, dispose() {},
        async graphRevision() { revisions++; if (failing) throw new Error('offline'); return { revision: 'a'.repeat(64) }; },
        async graph() { return { branches: [], rows: [{ oid, parent_oids: [] }] }; },
        async commitFiles() { return { files: [{ path: 'file.txt', status: 'A', is_submodule: false }] }; },
        async branchReview() { guardCalls++; if (guardFailure) throw new Error('ancestor unavailable'); return {}; } }) });
    await manager.ready();
    const tree = new RepositoryTree(git, { appendLine() {} }, manager);
    const provider = new GraphProvider(tree, manager, git, '/extension');
    try {
      provider.open(repo);
      await provider.receive({ type: 'ready' });
      assert.match(messages.at(-1).error, /offline/);
      assert.equal(revisions, 1);
      await new Promise(resolve => setTimeout(resolve, 250));
      assert.equal(revisions, 1, 'delayed backend and tree notifications must respect retry backoff');
      failing = false;
      await provider.pollRevision();
      assert.equal(messages.at(-1).loading, false);
      assert.equal(messages.at(-1).error, undefined);
      assert.equal(manager.state.status, 'ready');

      provider.open(repo, () => true, async () => { await manager.branchReview(root); return true; });
      await provider.receive({ type: 'ready' });
      await provider.receive({ type: 'selectCommit', oid });
      const file = messages.at(-1).files[0];
      guardFailure = true;
      await provider.receive({ type: 'openCommitFile', id: file.id });
      assert.match(messages.at(-1).error, /ancestor unavailable/);
      assert.equal(commands.length, 0, 'failed validation prevents file actions');
      const attempts = guardCalls;
      await new Promise(resolve => setTimeout(resolve, 250));
      assert.equal(guardCalls, attempts, 'delayed error notifications must not trigger rapid validation retries');
      guardFailure = false;
      await provider.pollRevision();
      assert.equal(messages.at(-1).error, undefined);
      assert.equal(manager.state.status, 'ready');
    } finally { provider.dispose(); tree.dispose(); manager.dispose(); }
  } finally {
    Module._load = load;
    for (const name of ['../src/repository-tree', '../src/graph-provider']) delete require.cache[require.resolve(name)];
  }
});

test('visible submodule graphs revalidate ancestor guards without Explorer events', async () => {
  const messages = [], commands = [];
  let onViewState;
  const panel = { visible: true, webview: { postMessage: value => messages.push(value), onDidReceiveMessage() {} },
    onDidChangeViewState(handler) { onViewState = handler; }, onDidDispose(handler) { this.onDispose = handler; },
    dispose() { this.onDispose(); }, reveal() {} };
  const uri = value => ({ fsPath: value, toString: () => value, with: change => ({ fsPath: value, ...change }) });
  const vscode = { Uri: { file: uri, joinPath: (...parts) => parts.join('/') }, ViewColumn: { Active: 1 },
    window: { createWebviewPanel: () => panel }, commands: { async executeCommand(...args) { commands.push(args); } } };
  const load = Module._load;
  delete require.cache[require.resolve('../src/graph-provider')];
  try {
    Module._load = function(name, ...args) {
      if (name === 'vscode') return vscode;
      if (name === './graph/html') return { getHtml: () => '<html></html>' };
      return load.call(this, name, ...args);
    };
    const { GraphProvider } = require('../src/graph-provider');
    const repo = { rootUri: uri(path.resolve('workspace/child')) };
    const tree = { git: { repositories: [repo] }, isVisible: () => true, repositoryToken: () => 1,
      isCurrentRepository: (_, token) => token === 1, onDidChangeTreeData() { return { dispose() {} }; } };
    const oid = 'a'.repeat(40);
    const backend = { async graphRevision() { return { revision: 'a'.repeat(64) }; },
      async graph() { return { branches: [], rows: [{ oid, parent_oids: [] }] }; },
      async commitFiles() { return { files: [{ path: 'file.txt', status: 'A', is_submodule: false }] }; } };
    let valid = true, validations = 0, pause = false, finishValidation;
    const provider = new GraphProvider(tree, backend, { toGitUri: (value, ref) => ({ ...value, ref }) }, '/extension');
    provider.open(repo, () => true, async () => {
      validations++;
      if (pause) await new Promise(resolve => { finishValidation = resolve; });
      return valid;
    });
    try {
      await provider.receive({ type: 'ready' });
      pause = true;
      const before = validations;
      const poll = provider.pollRevision();
      const selection = provider.receive({ type: 'selectCommit', oid });
      await Promise.resolve();
      assert.equal(validations, before + 1, 'polling and user actions share one ancestor validation');
      pause = false;
      finishValidation();
      await Promise.all([poll, selection]);
      await provider.receive({ type: 'selectCommit', oid });
      const file = messages.at(-1).files[0];
      valid = false;
      await provider.pollRevision();
      assert.match(messages.at(-1).error, /parent submodule changed/i);
      await provider.receive({ type: 'openCommitFile', id: file.id });
      assert.equal(commands.length, 0, 'a stale ancestor cannot open a commit diff');
      panel.visible = false;
      onViewState();
      const previous = validations;
      await provider.pollRevision();
      assert.equal(validations, previous, 'hidden graphs do not poll ancestor guards');
    } finally { provider.dispose(); }
  } finally {
    Module._load = load;
    delete require.cache[require.resolve('../src/graph-provider')];
  }
});
