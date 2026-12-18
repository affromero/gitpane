'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { PrInbox } = require('../src/pr-inbox');

function makeRepo(name) {
  const fsPath = `/workspace/${name}`;
  return { rootUri: { fsPath, toString: () => `file://${fsPath}` } };
}

function makeFixture(options = {}) {
  const alpha = makeRepo('alpha');
  const beta = makeRepo('beta');
  let repos = options.repos || [alpha, beta];
  let nowValue = 100_000;
  const contexts = [];
  const errors = [];
  const openedDocs = [];
  const externalUrls = [];
  const openedFolders = [];
  const quickPickQueue = [...(options.quickPicks || [])];
  const quickPickCalls = [];
  const rpcCalls = [];
  const clientsCreated = [];
  const treeListeners = new Set();
  const displayListeners = new Set();
  const backendListeners = new Set();
  let openCommand;
  let published = 0;

  const vscode = {
    Uri: {
      parse: value => ({ toString: () => value, raw: value }),
      file: value => ({ fsPath: value, toString: () => `file://${value}` })
    },
    commands: {
      registerCommand: (name, fn) => {
        if (name === 'gitpane.openInbox') openCommand = fn;
        return { dispose() {} };
      },
      executeCommand: async (name, ...args) => {
        if (name === 'setContext') contexts.push(args);
        if (name === 'vscode.openFolder') openedFolders.push(args);
      }
    },
    window: {
      showQuickPick: async (choices, opts) => {
        quickPickCalls.push({ choices, opts });
        const pick = quickPickQueue.shift();
        if (typeof pick === 'function') return pick(choices, opts);
        return pick;
      },
      showTextDocument: async doc => { openedDocs.push(doc); },
      showErrorMessage: async message => { errors.push(message); }
    },
    workspace: {
      openTextDocument: async doc => doc
    },
    env: {
      openExternal: async uri => { externalUrls.push(uri.toString()); }
    }
  };

  const worktreeDisplay = {
    githubEnabled: options.githubEnabled ?? true,
    githubInbox: options.githubInbox ?? 'selected',
    onDidChange: handler => { displayListeners.add(handler); return { dispose: () => displayListeners.delete(handler) }; },
    emit() { for (const handler of displayListeners) handler(); }
  };

  const tree = {
    git: { get repositories() { return repos; } },
    isVisible: () => true,
    getChildren: () => repos.map(repo => ({ type: 'repo', repo })),
    onDidChangeTreeData: handler => { treeListeners.add(handler); return { dispose: () => treeListeners.delete(handler) }; },
    emit() { for (const handler of treeListeners) handler(); }
  };

  const backend = {
    state: { status: options.backendStatus || 'ready' },
    onDidChange: handler => { backendListeners.add(handler); return { dispose: () => backendListeners.delete(handler) }; },
    mutationSnapshot: async () => ({ executable: '/bin/gitpane', roots: ['/workspace'] }),
    isCurrentMutation: () => true,
    emit(status) { this.state = { status }; for (const handler of backendListeners) handler(this.state); }
  };

  const owners = new Map([
    ['repo-alpha', { owner: { id: 'repo-alpha' }, kind: 'repo', rootId: 'repo-alpha' }],
    ['repo-beta', { owner: { id: 'repo-beta' }, kind: 'repo', rootId: 'repo-beta' }],
    ['sub-beta', { owner: { id: 'sub-beta' }, kind: 'repo', rootId: 'repo-beta' }]
  ]);

  const workspaceViews = {
    visible: options.visible ?? true,
    selectedId: 'repo-alpha',
    owners,
    badge: undefined,
    setBadge(value) { this.badge = value; }
  };

  const provider = {
    currentRepository: id => (id === 'repo-alpha' ? alpha : id === 'repo-beta' ? beta : undefined),
    publish: () => { published++; }
  };

  const responder = options.responder || (async (method, params) => {
    if (method === 'github_inbox_list') {
      if (params.scope === 'selected' && params.repo === '/workspace/alpha') {
        return { not_github: false, prs: [] };
      }
      return {
        not_github: false,
        prs: [
          { number: 14, title: 'Fix inbox', draft: false, repository: 'acme/beta', local_count: 1 },
          { number: 12, title: 'Bump deps', draft: true, repository: 'acme/beta', local_count: 1 }
        ]
      };
    }
    if (method === 'github_inbox_inspect') {
      return {
        repository: params.repository,
        number: params.number,
        title: 'Fix inbox',
        body: 'Body details',
        targets: ['/workspace/beta-wt']
      };
    }
    throw new Error(`unexpected method ${method}`);
  });

  const createClient = () => {
    const client = {
      disposed: false,
      initialize: async () => {},
      call: async (method, params) => {
        rpcCalls.push({ method, params });
        return responder(method, params);
      },
      dispose: () => { client.disposed = true; }
    };
    clientsCreated.push(client);
    return client;
  };

  const inbox = new PrInbox({
    vscode,
    tree,
    backend,
    provider,
    worktreeDisplay,
    workspaceViews,
    realpath: async p => p,
    createClient,
    now: () => nowValue,
    cooldownMs: 60_000,
    debounceMs: 5,
    pollIntervalMs: 0
  });

  const fixture = {
    alpha,
    beta,
    inbox,
    worktreeDisplay,
    workspaceViews,
    tree,
    backend,
    contexts,
    errors,
    openedDocs,
    externalUrls,
    openedFolders,
    quickPickCalls,
    rpcCalls,
    clientsCreated,
    openCommand,
    get published() { return published; },
    setRepos(next) { repos = next; tree.emit(); },
    advance(ms) { nowValue += ms; }
  };
  return fixture;
}

test('inbox scopes to selected repo, resolves submodules to parent repo, and updates view badge', async () => {
  const f = makeFixture();
  try {
    await f.inbox.refreshReviews(false);
    assert.equal(f.rpcCalls.length, 1);
    assert.equal(f.rpcCalls[0].params.scope, 'selected');
    assert.equal(f.rpcCalls[0].params.repo, '/workspace/alpha');
    assert.equal(f.workspaceViews.badge, undefined);

    // Selecting a submodule under beta resolves to beta's parent repository.
    f.workspaceViews.selectedId = 'sub-beta';
    await f.inbox.refreshReviews(false);
    assert.equal(f.rpcCalls.length, 2);
    assert.equal(f.rpcCalls[1].params.repo, '/workspace/beta');
    assert.deepEqual(f.workspaceViews.badge, {
      value: 2,
      tooltip: '2 pull requests awaiting review'
    });

    // Fresh cache prevents redundant calls until cooldown expires.
    await f.inbox.refreshReviews(false);
    assert.equal(f.rpcCalls.length, 2);
    f.advance(60_000);
    await f.inbox.refreshReviews(false);
    assert.equal(f.rpcCalls.length, 3);
  } finally { f.inbox.dispose(); }
});

test('opting out via setting or native config disables context key, badge, and polling', async () => {
  const f = makeFixture();
  try {
    f.workspaceViews.selectedId = 'repo-beta';
    await f.inbox.refreshReviews(false);
    assert.equal(f.workspaceViews.badge?.value, 2);
    assert.equal(f.inbox.enabled, true);

    // Explicit VS Code override to off immediately clears badge and disables inbox.
    f.inbox.configureView({ githubInbox: 'off' });
    assert.equal(f.inbox.enabled, false);
    assert.equal(f.workspaceViews.badge, undefined);
    assert.deepEqual(f.contexts.at(-1), ['gitpane.inboxDisabled', true]);
    await f.inbox.refreshReviews(true);
    await f.inbox.open();
    assert.equal(f.rpcCalls.length, 1);
    assert.equal(f.quickPickCalls.length, 0);

    // Native inheritance respects [github] enabled = false and [github] inbox = local.
    f.worktreeDisplay.githubEnabled = false;
    f.inbox.configureView({ githubInbox: 'native' });
    assert.equal(f.inbox.effectiveScope(), 'off');

    f.worktreeDisplay.githubEnabled = true;
    f.worktreeDisplay.githubInbox = 'local';
    f.worktreeDisplay.emit();
    assert.equal(f.inbox.effectiveScope(), 'local');
    assert.deepEqual(f.contexts.at(-1), ['gitpane.inboxDisabled', false]);
  } finally { f.inbox.dispose(); }
});

test('interactive QuickPick opens Review requests first, switches to My PRs, and previews worktrees', async () => {
  const f = makeFixture({
    quickPicks: [
      choices => choices.find(item => item.action === 'toggle'),
      choices => choices.find(item => item.action === 'toggle'),
      choices => choices.find(item => item.action === 'pr' && item.pr.number === 14),
      choices => choices.find(item => item.action === 'worktree'),
      () => undefined
    ]
  });
  try {
    f.workspaceViews.selectedId = 'repo-beta';
    await f.inbox.open();
    assert.equal(f.quickPickCalls[0].opts.placeHolder, 'PR inbox · beta · Review requests');
    assert.equal(f.quickPickCalls[1].opts.placeHolder, 'PR inbox · beta · My PRs');
    assert.equal(f.openedDocs.length, 1);
    assert.match(f.openedDocs[0].content, /acme\/beta #14: Fix inbox/);
    assert.equal(f.openedFolders.length, 1);
    assert.equal(f.openedFolders[0][0].fsPath, '/workspace/beta-wt');
    assert.equal(f.errors.length, 0);
  } finally { f.inbox.dispose(); }
});

test('background errors back off silently without wiping badge or alerting user', async () => {
  let fail = false;
  const f = makeFixture({
    responder: async () => {
      if (fail) throw new Error('offline');
      return {
        not_github: false,
        prs: [{ number: 14, title: 'Fix inbox', draft: false, repository: 'acme/beta', local_count: 1 }]
      };
    }
  });
  try {
    f.workspaceViews.selectedId = 'repo-beta';
    await f.inbox.refreshReviews(false);
    assert.equal(f.workspaceViews.badge?.value, 1);

    fail = true;
    f.advance(60_000);
    await f.inbox.refreshReviews(false);
    assert.equal(f.workspaceViews.badge?.value, 1);
    assert.equal(f.errors.length, 0);
    assert.equal(f.rpcCalls.length, 2);

    // Backoff prevents immediate retries until cooldown expires.
    await f.inbox.refreshReviews(false);
    assert.equal(f.rpcCalls.length, 2);
  } finally { f.inbox.dispose(); }
});
