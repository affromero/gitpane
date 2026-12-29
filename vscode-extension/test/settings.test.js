'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { ViewSettings, readPreferences } = require('../src/settings');

const configuration = values => ({ get: (key, fallback) => Object.hasOwn(values, key) ? values[key] : fallback });

test('unset preferences retain native values and remembered workspace sorting', () => {
  assert.deepEqual(readPreferences(configuration({}), 'dirty'), {
    fontSize: 0, statusAlignment: 'left', sortOrder: 'dirty', refreshInterval: 5000, fetchInterval: 30000, worktreeExpansion: undefined,
    showOutsideWorktrees: true, showCreationTime: false, showDiskUsage: false, autoDiscoverSubmodules: true, showSessionLiveness: true, githubInbox: 'native', graphFirstParent: false, graphLabelMaxLength: undefined
  });
  assert.equal(readPreferences(configuration({}), 'obsolete').sortOrder, 'workspace');
  assert.deepEqual(readPreferences(configuration({ fontSize: 18, statusAlignment: 'right', sortOrder: 'reverse', refreshInterval: 1, fetchInterval: 0,
    'worktrees.defaultVisibility': 'collapsed', 'worktrees.showOutsideWorkspace': false, 'worktrees.showCreationTime': true, 'worktrees.showDiskUsage': true,
    'submodules.autoDiscover': false, showSessionLiveness: false,
    githubInbox: 'off', 'graph.firstParent': true, 'graph.labelMaxLength': 0 }), 'dirty'), {
    fontSize: 18, statusAlignment: 'right', sortOrder: 'reverse', refreshInterval: 1000, fetchInterval: 0, worktreeExpansion: false,
    showOutsideWorktrees: false, showCreationTime: true, showDiskUsage: true, autoDiscoverSubmodules: false, showSessionLiveness: false, githubInbox: 'off', graphFirstParent: true, graphLabelMaxLength: 0
  });
});

test('invalid preferences fail visibly rather than substituting defaults', () => {
  for (const [key, values] of Object.entries({ fontSize: [-1, 1, 7, 41, 12.5], statusAlignment: ['center', null], sortOrder: ['invalid', null], refreshInterval: [0, 301, 1.5, '5'],
    fetchInterval: [-1, 3601, 1.5, '30'], 'worktrees.defaultVisibility': [true, 'invalid'], 'worktrees.showOutsideWorkspace': [0, 'true'], 'worktrees.showCreationTime': [0, 'true', null], 'worktrees.showDiskUsage': [1, 'false', null], 'submodules.autoDiscover': [0, 'true'], showSessionLiveness: [0, 'true'],
    githubInbox: ['workspace', true, null], 'graph.firstParent': [null, 1], 'graph.labelMaxLength': [-2, 121, 1.5] })) {
    for (const value of values) assert.throws(() => readPreferences(configuration({ [key]: value })),
      error => error.message.includes(`gitpane.${key}`));
  }
});

test('settings are discoverable in the manifest at their supported scopes', () => {
  const { contributes } = require('../package.json');
  const properties = contributes.configuration.properties;
  for (const key of ['fontSize', 'statusAlignment', 'sortOrder', 'worktrees.defaultVisibility', 'worktrees.showOutsideWorkspace', 'refreshInterval', 'fetchInterval', 'showSessionLiveness',
    'githubInbox', 'submodules.autoDiscover', 'graph.firstParent', 'graph.labelMaxLength', 'sessionBackend']) {
    assert.equal(properties[`gitpane.${key}`].scope, 'window');
  }
  assert.equal(properties['gitpane.githubInbox'].default, 'native');
  assert.deepEqual(properties['gitpane.githubInbox'].enum, ['native', 'selected', 'local', 'global', 'off']);
  assert.equal(properties['gitpane.backendPath'].scope, 'machine');
  assert.equal(properties['gitpane.worktrees.showOutsideWorkspace'].default, true);
  assert.equal(properties['gitpane.submodules.autoDiscover'].default, true);
  for (const key of ['gitpane.worktrees.showCreationTime', 'gitpane.worktrees.showDiskUsage']) {
    assert.equal(properties[key].scope, 'window');
    assert.equal(properties[key].type, 'boolean');
    assert.equal(properties[key].default, false);
  }
  for (const command of ['gitpane.worktreeDetails', 'gitpane.recalculateDiskUsage']) {
    assert.ok(contributes.commands.some(item => item.command === command));
  }
  assert.ok(contributes.menus['view/title'].some(item => item.command === 'gitpane.worktreeDetails' &&
    item.when === 'view == gitpane.repositories' && item.group === undefined));
  assert.ok(contributes.menus['view/title'].some(item => item.command === 'gitpane.recalculateDiskUsage' &&
    item.when === 'view == gitpane.repositories && config.gitpane.worktrees.showDiskUsage' && item.group === undefined));
  assert.equal(properties['gitpane.sessionBackend'].ignoreSync, true);
  assert.deepEqual(contributes.views.explorer.map(view => view.id), ['gitpane.repositories']);
  assert.ok(contributes.commands.some(item => item.command === 'gitpane.openSettings'));
  assert.ok(contributes.commands.some(item => item.command === 'gitpane.openInbox'));
  assert.ok(contributes.menus['view/title'].some(item => item.command === 'gitpane.openSettings' &&
    item.when === 'view == gitpane.repositories'));
  assert.ok(contributes.menus['view/title'].some(item => item.command === 'gitpane.openInbox' &&
    item.when === 'view == gitpane.repositories && !gitpane.inboxDisabled'));
});

test('open settings searches the running extension identity after a publisher migration', async () => {
  let openSettings;
  const requests = [];
  const disposable = { dispose() {} };
  const vscode = {
    workspace: { onDidChangeConfiguration: () => disposable,
      getConfiguration: () => configuration({}) },
    commands: {
      registerCommand(name, handler) {
        assert.equal(name, 'gitpane.openSettings');
        openSettings = handler;
        return disposable;
      },
      executeCommand: async (...args) => requests.push(args)
    }
  };
  const context = { extension: { id: 'affromero.gitpane-vscode' } };
  const tree = { configureView() {}, setSortOrder() {} };
  const view = { configureView() {} };
  const settings = new ViewSettings(vscode, context, tree, view, view);
  try {
    await openSettings();
    assert.deepEqual(requests, [['workbench.action.openSettings', '@ext:affromero.gitpane-vscode']]);
  } finally { settings.dispose(); }
});
