'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { spawn } = require('node:child_process');
const { BridgeClient, BridgeError } = require('../src/bridge-client');
const { MAX_TIMER_MS, UsageScheduler, readUsage, workerTimeout } = require('../src/worktree-usage');

const tick = () => new Promise(resolve => setImmediate(resolve));
const settle = async () => { for (let i = 0; i < 4; i++) await tick(); };

const measurement = (working_bytes = 4096) => ({ state: 'measured', metric: 'allocated', partial: false,
  working_bytes, admin_bytes: 10, linked_elsewhere_bytes: 0, entries: 1, issues: {}, other_volume: 0,
  nested_worktrees: [], root_is_link: false, measured_at: 1_700_000_000 });

const row = (name, extra = {}) => ({ path: path.resolve(name), repo: path.resolve('anchor'), kind: 'internal',
  identity: 'a'.repeat(64), created: { state: 'recorded', at: 100, folder_at: 90 }, shown: true, ...extra });

function fixture({ config = {}, enabled = true, usageWorker = true } = {}) {
  const jobs = [];
  const gone = new Set();
  const state = { enabled, config: { auto_measure: true, max_concurrent: 2, invalid_key: null, ...config }, changes: 0 };
  const backend = {
    generation: 1,
    usageWorker,
    async mutationSnapshot() {
      return { executable: path.resolve('gitpane'), roots: [path.resolve('.')], generation: this.generation };
    },
    createClient(executable, options) {
      const job = { executable, options, disposed: false, closed: false };
      const client = {
        timeoutMs: 30000,
        async initialize(roots) {
          job.roots = roots;
          return { version: 1, limits: { time_budget_ms: 500, response_grace_ms: 250 } };
        },
        request(method, params) {
          Object.assign(job, { method, params, timeoutMs: client.timeoutMs });
          return new Promise((resolve, reject) => Object.assign(job, { resolve, reject }));
        },
        dispose() {
          job.disposed = true;
          job.reject?.(new BridgeError('disposed', 'disposed'));
        },
        async shutdown() { job.closed = true; }
      };
      jobs.push(job);
      return client;
    }
  };
  const scheduler = new UsageScheduler(backend, { config: () => state.config, enabled: () => state.enabled,
    onChange: () => state.changes++, exists: value => !gone.has(value) });
  return { scheduler, backend, jobs, gone, state };
}

test('a job starts one worker process with the reported time limits', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  assert.equal(f.scheduler.view(one.path).pending, 'measuring');
  await settle();
  assert.equal(f.jobs.length, 1);
  assert.deepEqual(f.jobs[0].options.serviceArgs, ['serve', '--usage-worker']);
  assert.equal(f.jobs[0].options.abortOnTimeout, true);
  assert.equal(f.jobs[0].method, 'worktree_usage');
  assert.deepEqual(f.jobs[0].params, { repo: one.repo, worktree: one.path });
  assert.equal(f.jobs[0].timeoutMs, 750);
  f.jobs[0].resolve(measurement());
  await settle();
  assert.equal(f.scheduler.view(one.path).pending, undefined);
  assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 4096);
  assert.equal(f.jobs[0].closed, true);
  assert.equal(f.state.changes, 1);
});

test('worktrees are measured once, at most max_concurrent at a time, and never on refresh', async () => {
  const f = fixture();
  const rows = [row('one'), row('two'), row('three'), row('hidden', { shown: false })];
  f.scheduler.sync(rows);
  f.scheduler.sync(rows);
  await settle();
  assert.equal(f.jobs.length, 2);
  assert.equal(f.scheduler.view(rows[2].path).pending, 'waiting');
  assert.equal(f.scheduler.view(rows[3].path).pending, undefined);
  f.jobs[0].resolve(measurement());
  await settle();
  assert.equal(f.jobs.length, 3);
  f.jobs[1].resolve(measurement());
  f.jobs[2].resolve({ state: 'unavailable', reason: 'missing' });
  await settle();
  f.scheduler.sync(rows);
  await settle();
  assert.equal(f.jobs.length, 3, 'neither a measurement nor a failure is repeated by a refresh');
  assert.deepEqual(f.scheduler.view(rows[2].path).result, { state: 'unavailable', reason: 'missing' });
  f.scheduler.dispose();
});

test('a row absent from one snapshot keeps its result until the directory is gone', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  await settle();
  f.jobs[0].resolve(measurement());
  await settle();
  f.scheduler.sync([]);
  f.scheduler.sync([one]);
  await settle();
  assert.equal(f.jobs.length, 1);
  f.gone.add(one.path);
  f.scheduler.sync([]);
  await settle();
  assert.equal(f.scheduler.view(one.path).result, undefined);
});

test('an old directory check cannot discard a row that reappeared', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  await settle();
  f.jobs[0].resolve(measurement(12));
  await settle();
  let answer;
  f.scheduler.exists = () => new Promise(resolve => { answer = resolve; });
  f.scheduler.sync([]);
  f.scheduler.sync([one]);
  answer(false);
  await settle();
  assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 12);
});

test('a re-created worktree drops the old result and cancels its old job', async () => {
  for (const change of [{ created: { state: 'recorded', at: 200, folder_at: 190 } },
    { created: { ...row('one').created, registration: '100123456789' } }, { identity: 'b'.repeat(64) }]) {
    const f = fixture();
    const one = row('one');
    f.scheduler.sync([one]);
    await settle();
    f.scheduler.sync([{ ...one, ...change }]);
    await settle();
    assert.equal(f.jobs[0].disposed, true);
    assert.equal(f.jobs.length, 2);
    f.jobs[1].resolve(measurement(1));
    await settle();
    assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 1);
    f.scheduler.dispose();
  }
});

test('removing the last workspace anchor forgets results even when the directory survives', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  await settle();
  f.jobs[0].resolve(measurement());
  await settle();
  f.scheduler.sync([], new Set());
  assert.equal(f.scheduler.view(one.path).result, undefined);
});

test('a hidden duplicate row does not hide a visible worktree from recalculate', async () => {
  const f = fixture({ config: { auto_measure: false } });
  const one = row('one');
  f.scheduler.sync([one, { ...one, shown: false, repo: path.resolve('second') }]);
  assert.equal(f.scheduler.recalculate(), 1);
  await settle();
  assert.equal(f.jobs[0].params.repo, one.repo);
  f.scheduler.dispose();
});

test('concurrent removals hold a worktree even before the first measurement', async () => {
  const f = fixture();
  const one = row('one');
  const releases = [f.scheduler.hold(one.path), f.scheduler.hold(one.path)];
  for (const release of releases) {
    f.scheduler.sync([one]);
    assert.equal(f.scheduler.recalculate(), 0);
    await release();
  }
  f.scheduler.sync([one]);
  await settle();
  assert.equal(f.jobs.length, 1);
  f.scheduler.dispose();
});

test('an identity of another row kind does not count as a re-created worktree', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  await settle();
  f.jobs[0].resolve(measurement());
  await settle();
  f.scheduler.sync([{ ...one, kind: 'external', identity: 'b'.repeat(64) }]);
  await settle();
  assert.equal(f.jobs.length, 1);
});

test('without auto_measure only recalculate measures, and a failure keeps the previous value', async () => {
  const f = fixture({ config: { auto_measure: false } });
  const one = row('one');
  f.scheduler.sync([one, row('hidden', { shown: false })]);
  await settle();
  assert.equal(f.jobs.length, 0);
  assert.equal(f.scheduler.recalculate(), 1);
  assert.equal(f.scheduler.recalculate(), 1, 'a queued or running job is joined');
  await settle();
  assert.equal(f.jobs.length, 1);
  f.jobs[0].resolve(measurement(7));
  await settle();
  const failures = [
    [job => job.resolve({ state: 'unavailable', reason: 'unreadable' }), { state: 'unavailable', reason: 'unreadable' }],
    [job => job.reject(new BridgeError('timeout', 'slow')), { state: 'not_responding' }],
    [job => job.reject(new BridgeError('service_exited', 'gone')), { state: 'unavailable', reason: 'error', message: 'gone' }],
    [job => job.resolve({ state: 'measured' }), { state: 'unavailable', reason: 'error',
      message: 'Gitpane returned an invalid disk usage result.' }]
  ];
  for (const [fail, expected] of failures) {
    f.scheduler.recalculate();
    assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 7);
    await settle();
    fail(f.jobs.at(-1));
    await settle();
    assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 7);
    assert.deepEqual(f.scheduler.view(one.path).failure, expected);
  }
  f.scheduler.recalculate();
  await settle();
  f.jobs.at(-1).resolve({ state: 'unavailable', reason: 'cancelled' });
  await settle();
  assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 7);
  f.scheduler.recalculate();
  await settle();
  f.jobs.at(-1).resolve(measurement(9));
  await settle();
  assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 9);
  assert.equal(f.scheduler.view(one.path).failure, undefined);
});

test('switching off, a removal hold and dispose kill running workers and start no more', async () => {
  const stops = {
    'switch off': f => { f.state.enabled = false; f.scheduler.cancelAll(); },
    'removal': f => { f.release = f.scheduler.hold(path.resolve('one')); },
    'dispose': f => f.scheduler.dispose()
  };
  for (const [name, stop] of Object.entries(stops)) {
    const f = fixture();
    const one = row('one');
    f.scheduler.sync([one]);
    await settle();
    stop(f);
    await settle();
    assert.equal(f.jobs[0].disposed, true, name);
    assert.equal(f.scheduler.view(one.path).pending, undefined, name);
    assert.equal(f.scheduler.view(one.path).result, undefined, name);
    f.scheduler.sync([one]);
    await settle();
    assert.equal(f.jobs.length, 1, name);
  }
});

test('a removal hold ends with a new measurement only if the worktree survived', async () => {
  for (const [removed, completed] of [[false, false], [true, false], [false, true], [true, true]]) {
    const f = fixture();
    const one = row('one');
    f.scheduler.sync([one]);
    await settle();
    if (completed) {
      f.jobs[0].resolve(measurement());
      await settle();
      assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 4096);
    }
    const release = f.scheduler.hold(one.path);
    if (removed) f.gone.add(one.path);
    await release();
    f.scheduler.sync([one]);
    await settle();
    assert.equal(f.jobs.length, removed ? 1 : 2);
    assert.equal(f.scheduler.view(one.path).result, undefined);
    if (!removed) {
      f.jobs[1].resolve(measurement(8192));
      await settle();
      assert.equal(f.scheduler.view(one.path).result.value.working_bytes, 8192);
    }
    f.scheduler.dispose();
  }
});

test('a reply from before a backend or workspace change is ignored', async () => {
  const f = fixture();
  const one = row('one');
  f.scheduler.sync([one]);
  await settle();
  f.backend.generation++;
  f.jobs[0].resolve(measurement());
  await settle();
  assert.equal(f.scheduler.view(one.path).result, undefined);
  assert.equal(f.jobs[0].closed, true);
});

test('no worker starts without the capability, valid settings or the switch', async () => {
  for (const options of [{ usageWorker: false }, { config: { invalid_key: 'disk_usage.max_entries' } },
    { config: { max_concurrent: 0 } }, { enabled: false }]) {
    const f = fixture(options);
    f.scheduler.sync([row('one')]);
    assert.equal(f.scheduler.recalculate(), 0);
    await settle();
    assert.equal(f.jobs.length, 0, JSON.stringify(options));
  }
});

test('worker limits and replies are validated', () => {
  assert.equal(workerTimeout({ limits: { time_budget_ms: 1000, response_grace_ms: 500 } }, 30000), 1500);
  assert.equal(workerTimeout({ limits: { time_budget_ms: 0, response_grace_ms: 0 } }, 30000), 30000);
  assert.equal(workerTimeout({ limits: { time_budget_ms: Number.MAX_SAFE_INTEGER, response_grace_ms: 1 } }, 1), MAX_TIMER_MS);
  assert.throws(() => workerTimeout({ version: 1 }, 30000), /time limits/);
  assert.deepEqual(readUsage({ state: 'unavailable', reason: 'invalid_config', key: 'k' }),
    { state: 'unavailable', reason: 'invalid_config', key: 'k' });
  for (const value of [undefined, {}, { ...measurement(), working_bytes: -1 }, { ...measurement(), metric: 'other' },
    { ...measurement(), admin_bytes: undefined }]) {
    assert.throws(() => readUsage(value), /invalid disk usage result/);
  }
});

// A real child process stands in for the worker, so the timeout, the process
// kill and the open input are exercised through BridgeClient.
const worker = String.raw`
const readline = require('node:readline');
const send = value => process.stdout.write(JSON.stringify(value) + '\n');
let open = true;
process.stdin.on('end', () => { open = false; });
readline.createInterface({ input: process.stdin }).on('line', line => {
  const request = JSON.parse(line);
  if (request.method === 'initialize') {
    send({ id: request.id, result: { version: 1, limits: { time_budget_ms: Number(process.env.BUDGET), response_grace_ms: 20 } } });
  } else if (process.env.MODE === 'reply') {
    setTimeout(() => {
      send({ id: request.id, result: open ? JSON.parse(process.env.RESULT) : { state: 'unavailable', reason: 'cancelled' } });
      process.exit(0);
    }, 30);
  }
});
if (process.env.MODE === 'hang') setInterval(() => {}, 1000);
`;

function processFixture(mode, budget) {
  const children = [];
  const backend = {
    generation: 1,
    usageWorker: true,
    async mutationSnapshot() { return { executable: path.resolve('gitpane'), roots: [path.resolve('.')], generation: 1 }; },
    createClient(executable, options) {
      return new BridgeClient(executable, { ...options, killGraceMs: 20, spawn: () => {
        const child = spawn(process.execPath, ['-e', worker], { stdio: ['pipe', 'pipe', 'pipe'],
          env: { ...process.env, MODE: mode, BUDGET: String(budget), RESULT: JSON.stringify(measurement()) } });
        children.push({ child, exit: new Promise(resolve => child.once('close', resolve)) });
        return child;
      } });
    }
  };
  let done;
  const finished = new Promise(resolve => { done = resolve; });
  const scheduler = new UsageScheduler(backend, { enabled: () => true,
    config: () => ({ auto_measure: true, max_concurrent: 1, invalid_key: null }), onChange: () => done() });
  return { scheduler, children, finished };
}

test('a worker is answered on open input and leaves afterwards', async t => {
  const f = processFixture('reply', 20000);
  t.after(() => f.scheduler.dispose());
  const one = row('one');
  f.scheduler.sync([one]);
  await f.finished;
  assert.equal(f.scheduler.view(one.path).result.state, 'measured');
  await f.children[0].exit;
});

test('a silent worker is reported as not responding and killed', async t => {
  const f = processFixture('hang', 20);
  t.after(() => f.scheduler.dispose());
  const one = row('one');
  f.scheduler.sync([one]);
  await f.finished;
  assert.deepEqual(f.scheduler.view(one.path).result, { state: 'not_responding' });
  await f.children[0].exit;
  assert.ok(f.children[0].child.exitCode !== null || f.children[0].child.signalCode !== null);
});
