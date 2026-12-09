'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { SessionLiveness } = require('../src/session-liveness');

async function waitFor(predicate) {
  const deadline = Date.now() + 5000;
  while (!predicate()) {
    if (Date.now() > deadline) throw new Error('Session liveness did not settle');
    await new Promise(resolve => setTimeout(resolve, 5));
  }
}

function fixture() {
  let targets = [{ path: '/workspace/main', references: ['main:1'] }, { path: '/workspace/topic', references: ['topic:1'] }];
  let request = async paths => ({ enabled: true, reason: null, repos: paths.map(repo => ({ repo, live: repo.endsWith('/topic') })) });
  let changes = 0, calls = 0, cancelled = 0;
  const tree = { sessionTargets: () => targets, changed: () => { changes++; controller.changed(); } };
  const backend = { generation: 1, sessionLiveness: paths => { calls++; return request(paths); },
    cancelSessionLiveness: () => { cancelled++; } };
  const controller = new SessionLiveness(tree, backend);
  return { controller, backend, get changes() { return changes; }, get calls() { return calls; }, get cancelled() { return cancelled; },
    targets(value) { targets = value; controller.changed(); }, request(value) { request = value; } };
}

test('visible session probes distinguish independent worktrees and honor disabled hosts', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  assert.equal(f.calls, 0);
  f.controller.setVisible(true);
  await waitFor(() => f.changes > 0);
  assert.equal(f.controller.live.get('/workspace/main'), false);
  assert.equal(f.controller.live.get('/workspace/topic'), true);
  assert.equal(f.controller.error, undefined);
  f.request(async () => ({ enabled: false, reason: 'unsupported', repos: [] }));
  f.targets([{ path: '/workspace/main', references: ['main:2'] }]);
  await waitFor(() => f.calls >= 2 && !f.controller.pending);
  assert.equal(f.controller.live.size, 0);
  assert.equal(f.controller.error, undefined);
  f.controller.setVisible(false);
  const count = f.calls;
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(f.calls, count);
  assert.ok(f.cancelled > 0);
});

test('stale workspace and hidden-view responses never publish session indicators', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  let release;
  f.request(() => new Promise(resolve => { release = resolve; }));
  f.controller.setVisible(true);
  await waitFor(() => !!release);
  f.targets([{ path: '/workspace/main', references: ['main:reopened'] }]);
  f.controller.setVisible(false);
  release({ enabled: true, reason: null, repos: [
    { repo: '/workspace/main', live: true }, { repo: '/workspace/topic', live: true }
  ] });
  await waitFor(() => !f.controller.pending);
  assert.equal(f.controller.live.size, 0);
  assert.equal(f.changes, 0);
  f.controller.dispose();
  f.controller.setVisible(true);
  assert.equal(f.calls, 1);
});

test('session probe errors remain visible and recover without changing repository status', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  f.request(async () => { throw new Error('tmux unavailable'); });
  f.controller.setVisible(true);
  await waitFor(() => !!f.controller.error);
  assert.match(f.controller.error, /tmux unavailable/);
  f.request(async paths => ({ enabled: true, reason: null, repos: paths.map(repo => ({ repo, live: true })) }));
  f.targets([{ path: '/workspace/main', references: ['main:2'] }]);
  await waitFor(() => f.controller.live.get('/workspace/main') === true);
  assert.equal(f.controller.error, undefined);
});

test('changing the session host waits for an in-flight probe and then refreshes', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  let release;
  f.request(() => new Promise(resolve => { release = resolve; }));
  f.controller.setVisible(true);
  await waitFor(() => !!release);
  f.request(async paths => ({ enabled: true, reason: null, repos: paths.map(repo => ({ repo, live: true })) }));
  f.controller.restart();
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(f.calls, 1, 'setting changes do not start another probe while the first is running');
  release({ enabled: true, reason: null, repos: [
    { repo: '/workspace/main', live: false }, { repo: '/workspace/topic', live: false }
  ] });
  await waitFor(() => f.calls === 2 && f.controller.live.get('/workspace/main') === true);
  assert.equal(f.controller.error, undefined);
});

test('optional agent status is stored alongside boolean live state and triggers updates on state transitions', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  f.request(async paths => ({
    enabled: true,
    reason: null,
    repos: paths.map(repo => repo.endsWith('/topic')
      ? { repo, live: true, agent_state: 'working', agent_app: 'claude-code', agent_message: 'Running tests' }
      : { repo, live: false })
  }));
  f.controller.setVisible(true);
  await waitFor(() => f.changes === 1);
  assert.equal(f.controller.live.get('/workspace/topic'), true);
  assert.deepEqual(f.controller.status.get('/workspace/topic'), {
    state: 'working',
    app: 'claude-code',
    message: 'Running tests'
  });
  assert.equal(f.controller.status.has('/workspace/main'), false);

  // Transitioning from working to blocked with live still true notifies the tree.
  f.request(async paths => ({
    enabled: true,
    reason: null,
    repos: paths.map(repo => repo.endsWith('/topic')
      ? { repo, live: true, agent_state: 'blocked', agent_app: 'claude-code', agent_message: 'Allow bash?' }
      : { repo, live: false })
  }));
  f.controller.restart();
  await waitFor(() => f.controller.status.get('/workspace/topic')?.state === 'blocked');
  assert.equal(f.controller.live.get('/workspace/topic'), true);
  assert.equal(f.controller.status.get('/workspace/topic')?.message, 'Allow bash?');

  // Invalid agent_state is rejected and clears cached status.
  f.request(async paths => ({
    enabled: true,
    reason: null,
    repos: paths.map(repo => ({ repo, live: true, agent_state: 'unknown-state' }))
  }));
  f.controller.restart();
  await waitFor(() => !!f.controller.error);
  assert.match(f.controller.error, /invalid session liveness/i);
  assert.equal(f.controller.status.size, 0);
});

test('discarded probes re-probe promptly when targets flip back to the same signature', async t => {
  const f = fixture();
  t.after(() => f.controller.dispose());
  let release;
  f.request(() => new Promise(resolve => { release = resolve; }));
  f.controller.setVisible(true);
  await waitFor(() => !!release);
  const originalTargets = [{ path: '/workspace/main', references: ['main:1'] }, { path: '/workspace/topic', references: ['topic:1'] }];
  f.targets([{ path: '/workspace/main', references: ['main:2'] }]);
  f.targets(originalTargets);
  f.request(async paths => ({ enabled: true, reason: null, repos: paths.map(repo => ({ repo, live: true })) }));
  release({ enabled: true, reason: null, repos: [
    { repo: '/workspace/main', live: false }, { repo: '/workspace/topic', live: false }
  ] });
  const start = Date.now();
  await waitFor(() => f.calls === 2 && f.controller.live.get('/workspace/main') === true);
  assert.ok(Date.now() - start < 1000, 'discarded probe must not stall for the 5s idle interval');
});
