'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { WorktreeDisplay } = require('../src/worktree-display');

const tick = () => new Promise(resolve => setImmediate(resolve));

function fixture() {
  const listeners = new Set();
  const requests = [];
  const backend = {
    generation: 1,
    state: { status: 'initializing' },
    onDidChange(handler) { listeners.add(handler); return { dispose: () => listeners.delete(handler) }; },
    uiConfig() { return new Promise((resolve, reject) => requests.push({ resolve, reject })); },
    emit(status, error) { this.state = error ? { status, error } : { status }; for (const listener of listeners) listener(this.state); }
  };
  const display = new WorktreeDisplay(backend);
  return { backend, display, requests };
}

test('worktree display loads native settings and ignores stale workspaces', async () => {
  const { backend, display, requests } = fixture();
  try {
    backend.emit('ready');
    assert.equal(requests.length, 1);
    backend.generation++;
    backend.emit('initializing');
    backend.emit('ready');
    requests[0].resolve({ expand_worktrees: true });
    await tick();
    assert.equal(display.value, undefined);
    requests[1].resolve({ expand_worktrees: false, launcher_keys: ['w', 'j'], review_configured: true, github_enabled: false, github_inbox: 'local' });
    await tick();
    assert.equal(display.value, false);
    assert.equal(display.error, undefined);
    assert.deepEqual(display.launcherKeys, ['w', 'j']);
    assert.equal(display.reviewConfigured, true);
    assert.equal(display.githubEnabled, false);
    assert.equal(display.githubInbox, 'local');
    backend.emit('initializing');
    assert.deepEqual(display.launcherKeys, []);
    assert.equal(display.reviewConfigured, false);
    assert.equal(display.githubEnabled, true);
    assert.equal(display.githubInbox, 'selected');
  } finally { display.dispose(); }
});

test('invalid worktree settings are visible and can be retried', async () => {
  const { backend, display, requests } = fixture();
  try {
    backend.emit('ready');
    requests[0].resolve({ expand_worktrees: 'yes' });
    await tick();
    assert.match(display.error, /invalid worktree display/i);
    assert.equal(display.value, undefined);
    const retry = display.retry();
    requests[1].resolve({ expand_worktrees: true });
    await retry;
    assert.equal(display.value, true);
    assert.equal(display.error, undefined);
  } finally { display.dispose(); }
});

test('disk usage settings load, clear with the workspace and are validated', async () => {
  const { backend, display, requests } = fixture();
  try {
    const disk = { auto_measure: true, max_concurrent: 2, invalid_key: null };
    backend.emit('ready');
    requests[0].resolve({ expand_worktrees: true, disk_usage: disk });
    await tick();
    assert.deepEqual(display.diskUsage, disk);
    backend.emit('initializing');
    assert.equal(display.diskUsage, undefined);
    for (const invalid of [null, { ...disk, max_concurrent: -1 }, { ...disk, auto_measure: 1 }, { ...disk, invalid_key: 7 }]) {
      backend.generation++;
      backend.emit('ready');
      requests.at(-1).resolve({ expand_worktrees: true, disk_usage: invalid });
      await tick();
      assert.match(display.error, /invalid disk usage settings/i);
      assert.equal(display.diskUsage, undefined);
    }
  } finally { display.dispose(); }
});

test('disposing ignores a late worktree settings response', async () => {
  const { backend, display, requests } = fixture();
  backend.emit('ready');
  display.dispose();
  requests[0].resolve({ expand_worktrees: true });
  await tick();
  assert.equal(display.value, undefined);
});

test('backend errors clear worktree settings without labeling them as worktree display errors', async () => {
  const { backend, display, requests } = fixture();
  try {
    backend.emit('ready');
    requests[0].resolve({ expand_worktrees: true });
    await tick();
    assert.equal(display.value, true);

    backend.emit('error', new Error('backend crashed'));
    assert.equal(display.value, undefined);
    assert.equal(display.error, undefined);

    const retry = display.retry();
    requests[1].reject(new Error('backend crashed'));
    await retry;
    assert.equal(display.error, undefined);

    backend.emit('ready');
    assert.equal(requests.length, 3);
    requests[2].resolve({ expand_worktrees: false });
    await tick();
    assert.equal(display.value, false);
    assert.equal(display.error, undefined);
  } finally { display.dispose(); }
});
