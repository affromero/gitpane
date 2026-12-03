'use strict';

const vscode = require('vscode');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { activatedProvider, publishResult } = require('./host');

exports.run = async () => {
  const results = [];
  const fixture = process.env.GITPANE_TEST_REPO;
  async function test(name, action) {
    try { await action(); results.push({ name, ok: true }); }
    catch (error) { results.push({ name, ok: false, error: error.stack || String(error) }); }
  }
  async function waitFor(condition, message, timeout = 20000) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 250));
    }
    const detail = typeof message === 'function' ? message() : message;
    assert.fail(`${detail}; window focused: ${vscode.window.state.focused}; git.autorefresh: ${vscode.workspace.getConfiguration('git').get('autorefresh')}`);
  }
  function samePath(first, second) {
    const left = fs.realpathSync(first);
    const right = fs.realpathSync(second);
    return process.platform === 'win32' ? left.toLowerCase() === right.toLowerCase() : left === right;
  }
  let api, tree, provider, nodes;
  const rootNode = target => tree.getChildren().find(item => item.type === 'repo' && samePath(item.repo.rootUri.fsPath, target));
  const snapshotRepo = target => provider.snapshot().repositories.find(item => item.name === path.basename(target));

  await test('show repositories in nested and multi-root workspaces', async () => {
    if (process.env.GITPANE_TEST_BINARY) {
      await vscode.workspace.getConfiguration('gitpane').update('backendPath', process.env.GITPANE_TEST_BINARY, vscode.ConfigurationTarget.Global);
    }
    api = (await vscode.extensions.getExtension('vscode.git').activate()).getAPI(1);
    provider = await activatedProvider(vscode, process.env.GITPANE_TEST_EXTENSION);
    tree = provider.tree;
    await vscode.commands.executeCommand('gitpane.repositories.focus');
    await waitFor(() => provider.view?.visible, 'Gitpane view was not visible');
    await waitFor(() => provider.ready && provider.workspaceViews?.changes?.ready && provider.workspaceViews?.graph?.ready,
      () => `unified webview sections did not become ready; repositories: ${!!provider.ready}, changes: ${!!provider.workspaceViews?.changes?.ready}, graph: ${!!provider.workspaceViews?.graph?.ready}`);
    await waitFor(() => [fixture, process.env.GITPANE_TEST_NESTED, process.env.GITPANE_TEST_SECOND]
      .every(target => rootNode(target)), () => `workspace repositories were not discovered; expected: ${JSON.stringify([fixture, process.env.GITPANE_TEST_NESTED, process.env.GITPANE_TEST_SECOND])}; VS Code repositories: ${JSON.stringify(api.repositories.map(item => item.rootUri.fsPath))}; tree: ${JSON.stringify(tree.getChildren().filter(item => item.type === 'repo').map(item => item.repo.rootUri.fsPath))}; workspace: ${JSON.stringify(vscode.workspace.workspaceFolders.map(folder => folder.uri.fsPath))}; repositoryScanMaxDepth: ${vscode.workspace.getConfiguration('git').get('repositoryScanMaxDepth')}`, 30000);
    await waitFor(() => snapshotRepo(fixture)?.dirty, 'repository changes were not loaded');
    await provider.loadChanges(snapshotRepo(fixture).id);
    await waitFor(() => snapshotRepo(fixture)?.changesPage.state === 'ready', 'repository changes page was not loaded');
    provider.snapshot();
    nodes = [...provider.changes.values()].filter(node => samePath(node.repo.rootUri.fsPath, fixture));
  });

  await test('ignore repositories outside the workspace', async () => {
    assert.ok(api && tree, 'repository tree was not available');
    const outside = await api.openRepository(vscode.Uri.file(process.env.GITPANE_TEST_OUTSIDE));
    assert.ok(outside, 'control repository must be open in VS Code');
    await waitFor(() => api.repositories.some(repo => samePath(repo.rootUri.fsPath, process.env.GITPANE_TEST_OUTSIDE)), 'control repository did not open');
    assert.ok(!rootNode(process.env.GITPANE_TEST_OUTSIDE), 'outside repository appeared in Gitpane');
  });

  const cases = [
    ['staged', 'index', 'staged.txt', 'original staged\n', 'staged value\n'],
    ['unstaged', 'working', 'working.txt', 'original working\n', 'working value\n'],
    ['partially staged index', 'index', 'partial.txt', 'original partial\n', 'index partial\n'],
    ['partially staged working file', 'working', 'partial.txt', 'index partial\n', 'working partial\n'],
    ['rename', 'index', 'renamed.txt', 'original original\n', 'original original\n'],
    ['delete', 'working', 'deleted.txt', 'original deleted\n', ''],
    ['untracked', 'untracked', 'untracked.txt', '', 'untracked value\n']
  ];
  for (const [name, group, filename, left, right] of cases) {
    await test(`open ${name} diff`, async () => {
      assert.ok(nodes, 'repository tree was not available');
      const node = nodes.find(item => item.group === group && path.basename(item.change.uri.fsPath) === filename);
      assert.ok(node, `missing ${group} ${filename}`);
      assert.ok(snapshotRepo(fixture).groups.some(item => item.id === group && item.files.some(file => file.name === filename)));
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      assert.equal(vscode.window.tabGroups.activeTabGroup.activeTab, undefined, 'previous editor must be closed');
      await vscode.commands.executeCommand('gitpane.openChange', node);
      const tab = vscode.window.tabGroups.activeTabGroup.activeTab;
      assert.ok(tab && tab.input instanceof vscode.TabInputTextDiff, `expected text diff for ${name}`);
      assert.equal((await vscode.workspace.openTextDocument(tab.input.original)).getText(), left);
      assert.equal((await vscode.workspace.openTextDocument(tab.input.modified)).getText(), right);
    });
  }

  await test('open the remaining diff after staging and unstaging without selecting the file again', async () => {
    const relative = 'working.txt';
    const file = path.join(fixture, relative);
    const git = (...args) => execFileSync('git', args, { cwd: fixture });
    const active = () => vscode.window.tabGroups.activeTabGroup.activeTab;
    const check = async (group, left, right) => {
      assert.ok(active()?.label.endsWith(`(${group})`), `unexpected diff tab: ${active()?.label}`);
      assert.equal((await vscode.workspace.openTextDocument(active().input.original)).getText(), left);
      assert.equal((await vscode.workspace.openTextDocument(active().input.modified)).getText(), right);
    };
    const choose = () => vscode.commands.executeCommand('gitpane.openRemainingChange');
    const waitForText = (uri, text) => waitFor(() => vscode.workspace.textDocuments.some(
      document => document.uri.toString() === uri.toString() && document.getText() === text), `missing ${text} in ${uri}`);
    await vscode.commands.executeCommand('workbench.action.closeAllEditors');
    await vscode.commands.executeCommand('gitpane.openChange', nodes.find(node => node.record.path === relative));
    await check('working', 'original working\n', 'working value\n');
    try {
      fs.writeFileSync(file, 'second edit\n');
      await waitForText(active().input.modified, 'second edit\n');
      git('add', '--', relative);
      await waitForText(active().input.original, 'second edit\n');
      await check('working', 'second edit\n', 'second edit\n');
      await choose();
      await check('index', 'original working\n', 'second edit\n');

      fs.writeFileSync(file, 'third edit\n');
      const staged = active();
      await choose();
      assert.equal(active(), staged, 'partially staged changes retain their comparison');
      git('add', '--', relative);
      await waitForText(active().input.modified, 'third edit\n');
      git('restore', '--staged', '--', relative);
      await waitForText(active().input.modified, 'original working\n');
      await check('index', 'original working\n', 'original working\n');
      await choose();
      await check('working', 'original working\n', 'third edit\n');
    } finally {
      git('restore', '--staged', '--', relative);
      fs.writeFileSync(file, 'working value\n');
    }
  });

  await test('workspace repository updates after a file is created', async () => {
    assert.ok(tree);
    fs.writeFileSync(path.join(fixture, 'later.txt'), 'later\n');
    await waitFor(() => {
      const repo = snapshotRepo(fixture);
      return repo && repo.groups.some(group => group.files.some(file => file.name === 'later.txt'));
    }, 'new file was not visible');
  });

  await test('adding and removing a workspace folder updates the tree automatically', async () => {
    assert.ok(tree);
    const added = vscode.Uri.file(process.env.GITPANE_TEST_ADDED);
    const index = vscode.workspace.workspaceFolders.length;
    assert.equal(vscode.workspace.updateWorkspaceFolders(index, 0, { uri: added }), true);
    try {
      await waitFor(() => rootNode(process.env.GITPANE_TEST_ADDED), 'added workspace repository did not appear', 30000);
    } finally {
      const position = (vscode.workspace.workspaceFolders || []).findIndex(folder => samePath(folder.uri.fsPath, added.fsPath));
      if (position >= 0) assert.equal(vscode.workspace.updateWorkspaceFolders(position, 1), true);
    }
    await waitFor(() => !rootNode(process.env.GITPANE_TEST_ADDED), 'removed workspace repository remained visible');
  });

  await test('combined view follows a linked worktree and detached submodule', async () => {
    const linked = process.env.GITPANE_TEST_LINKED;
    const child = process.env.GITPANE_TEST_LINKED_SUBMODULE;
    for (const target of [linked, child]) {
      if (!api.repositories.some(repo => samePath(repo.rootUri.fsPath, target))) {
        await api.openRepository(vscode.Uri.file(target));
      }
      await waitFor(() => api.repositories.some(repo => samePath(repo.rootUri.fsPath, target)),
        () => `repository ${target} did not open; available: ${api.repositories.map(repo => repo.rootUri.fsPath).join(', ')}`, 30000);
    }
    await provider.refresh();
    const owner = () => snapshotRepo(fixture);
    await waitFor(() => owner()?.worktrees?.some(item => item.name === path.basename(linked) &&
      item.submodules?.some(submodule => submodule.name === path.basename(child))),
    'linked worktree and submodule were not discovered', 30000);
    const sections = provider.workspaceViews;
    const webview = sections.unifiedView.webview;
    const send = webview.postMessage;
    const packets = [];
    webview.postMessage = function (packet) { packets.push(packet); return send.call(this, packet); };
    try {
      for (const [target, root, commit, branch] of [
        [owner(), fixture, 'fixture', undefined],
        [owner().worktrees.find(item => item.name === path.basename(linked)), linked, 'linked worktree fixture', 'fixture-worktree'],
        [owner().worktrees.find(item => item.name === path.basename(linked)).submodules.find(item => item.name === path.basename(child)),
          child, 'detached submodule fixture', 'detached HEAD']
      ]) {
        packets.length = 0;
        sections.select(target.id);
        await waitFor(() => sections.selectedId === target.id && sections.graph.currentRepo() &&
          samePath(sections.graph.currentRepo().rootUri.fsPath, root) &&
          sections.graph.displayedRows.some(row => row.message === commit), `graph did not load ${root}`, 30000);
        const title = surface => packets.filter(packet => packet.surface === surface && packet.message?.type === 'sectionTitle').at(-1)?.message.title;
        const displayedPath = provider.currentOwner(target.id)?.rootUri.fsPath;
        for (const surface of ['changes', 'graph']) {
          assert.ok(displayedPath && title(surface)?.includes(displayedPath),
            `${surface} heading must identify ${displayedPath}; received: ${title(surface)}`);
          if (branch) assert.ok(title(surface).includes(branch), `${surface} heading must identify ${branch}`);
        }
        const changes = packets.filter(packet => packet.surface === 'changes' && packet.message?.type === 'snapshot').at(-1);
        assert.equal(changes?.message.selectedOwnerId, target.id);
      }
      const worktree = owner().worktrees.find(item => item.name === path.basename(linked));
      sections.select(worktree.id);
      const receive = require('../../src/view-messages').receiveViewMessage;
      await receive(provider, vscode, { type: 'rowMenuRequest', kind: 'worktree', id: worktree.id, requestId: 17 });
      const menu = packets.findLast(packet => packet.surface === 'repositories' && packet.message?.type === 'rowMenu' &&
        packet.message.requestId === 17)?.message;
      assert.ok(menu?.choices.some(choice => choice.action === 'hideWorktree'), 'worktree menu must offer hide');
      await receive(provider, vscode, { type: 'rowMenuAction', kind: 'worktree', id: worktree.id,
        token: menu.token, action: 'hideWorktree' });
      await waitFor(() => !owner()?.worktrees?.some(item => item.id === worktree.id), 'worktree menu action did not hide the row');
    } finally { webview.postMessage = send; }
  });

  publishResult(process.env.GITPANE_TEST_RESULT, results);
  if (results.some(result => !result.ok)) throw new Error('Gitpane integration tests failed.');
};
