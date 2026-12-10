'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { EventEmitter, getEventListeners } = require('node:events');
const { PassThrough } = require('node:stream');
const { GitContentWorkers, captureGitEnvironment } = require('../src/git-content-worker');

function workerScript(source, options = {}) {
  return new GitContentWorkers({ ...options, spawn: (_executable, _args, childOptions) =>
    spawn(process.execPath, ['-e', source], childOptions) });
}

const request = operation => ({ version: 1, operation });

test('content worker preserves binary stdout and rejects structured worker errors', async t => {
  const success = workerScript("process.stdin.once('data', () => { process.stdout.write(Buffer.from([0, 255, 10])); process.exitCode = 0; process.stdin.destroy(); });");
  t.after(() => success.dispose());
  assert.deepEqual(await success.run('unused', process.env, request({ kind: 'verified_content' })), Buffer.from([0, 255, 10]));
  const failure = workerScript("process.stdin.once('data', () => { process.stdout.write('partial content'); process.stderr.write(JSON.stringify({code:'stale_target',message:'Owner changed'})); process.exitCode = 1; process.stdin.destroy(); });");
  t.after(() => failure.dispose());
  await assert.rejects(failure.run('unused', process.env, request({ kind: 'verified_content' })),
    error => error.code === 'stale_target' && /owner changed/i.test(error.message));
});

test('content worker parses structured errors even after leading dynamic linker warnings', async t => {
  const warning = "bin/gitpane: /lib64/libc.so.6: weak version `GLIBC_2.39' not found (required by bin/gitpane)";
  const payload = JSON.stringify({ code: 'worker_cancelled', message: 'Git content worker was cancelled or timed out.' });
  const stderrLogged = [];
  const prefixed = workerScript(
    `process.stdin.once('data', () => { process.stderr.write(${JSON.stringify(`${warning}\r\n${warning}\n\n${payload}\r\n\n`)}); process.exitCode = 1; process.stdin.destroy(); });`,
    { onStderr: text => stderrLogged.push(text) }
  );
  t.after(() => prefixed.dispose());
  await assert.rejects(prefixed.run('unused', process.env, request({ kind: 'graph_stats' })),
    error => error.code === 'worker_cancelled' && /cancelled or timed out/i.test(error.message));
  assert.deepEqual(stderrLogged, []);

  const unstructured = workerScript(
    "process.stdin.once('data', () => { process.stderr.write('bin/gitpane: error while loading shared libraries'); process.exitCode = 127; process.stdin.destroy(); });",
    { onStderr: text => stderrLogged.push(text) }
  );
  t.after(() => unstructured.dispose());
  await assert.rejects(unstructured.run('unused', process.env, request({ kind: 'graph_stats' })),
    error => error.code === 'protocol_error' && /code 127/i.test(error.message));
  assert.equal(stderrLogged.join(''), 'bin/gitpane: error while loading shared libraries\n');
});

test('aborting a content request closes its liveness pipe', async t => {
  const worker = workerScript("process.stdin.resume(); process.stdin.on('end', () => process.exit(7));");
  t.after(() => worker.dispose());
  const controller = new AbortController();
  const reading = worker.run('unused', process.env, request({ kind: 'verified_content' }), controller.signal);
  controller.abort();
  await assert.rejects(reading, error => error.code === 'cancelled');
});

test('cancellation during worker spawn is not missed', async t => {
  const controller = new AbortController();
  const worker = new GitContentWorkers({ spawn: (_executable, _args, options) => {
    const child = spawn(process.execPath, ['-e', "process.stdin.resume(); process.stdin.on('end', () => process.exit(7));"], options);
    controller.abort();
    return child;
  } });
  t.after(() => worker.dispose());
  await assert.rejects(worker.run('unused', process.env, request({ kind: 'verified_content' }), controller.signal),
    error => error.code === 'cancelled');
});

test('a signal-terminated worker rejects the request and removes its abort listener', { skip: process.platform === 'win32' }, async t => {
  const worker = workerScript("process.stdin.once('data', () => process.kill(process.pid, 'SIGTERM'));");
  t.after(() => worker.dispose());
  const controller = new AbortController();
  await assert.rejects(worker.run('unused', process.env, request({ kind: 'verified_content' }), controller.signal),
    error => error.code === 'protocol_error' && /signal SIGTERM/i.test(error.message));
  assert.equal(getEventListeners(controller.signal, 'abort').length, 0);
});

test('cancellation does not signal a supervisor after it exits while its pipes remain open', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const child = new EventEmitter();
  child.pid = 12345;
  child.stdin = new PassThrough();
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  let signals = 0;
  child.kill = () => { signals++; };
  const worker = new GitContentWorkers({ spawn: () => child, killGroup: () => { signals++; } });
  t.after(() => worker.dispose());
  const controller = new AbortController();
  const reading = worker.run('unused', process.env, request({ kind: 'verified_content' }), controller.signal);
  const rejected = assert.rejects(reading, error => error.code === 'cancelled');
  controller.abort();
  child.emit('exit', 0, null);
  t.mock.timers.tick(1000);
  assert.equal(signals, 0);
  child.emit('close', 0, null);
  await rejected;
});

test('selected Git environment removes repository routing variables', () => {
  const git = { git: { path: process.execPath, env: { GIT_DIR: '/wrong', GIT_INDEX_FILE: '/wrong-index', GIT_CONFIG_GLOBAL: '/config' } } };
  const captured = captureGitEnvironment(git);
  assert.equal(captured.executable, process.execPath);
  assert.equal(captured.env.GIT_DIR, undefined);
  assert.equal(captured.env.GIT_INDEX_FILE, undefined);
  assert.equal(captured.env.GIT_CONFIG_GLOBAL, '/config');
  assert.equal(captured.key, captureGitEnvironment(git).key);
  git.git.env.GIT_CONFIG_GLOBAL = '/different';
  assert.notEqual(captured.key, captureGitEnvironment(git).key);
});

test('a Git executable selected by name resolves through PATH', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-git-path-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const executable = path.join(dir, process.platform === 'win32' ? 'git.exe' : 'git');
  fs.writeFileSync(executable, '', { mode: 0o755 });
  const api = { git: { path: 'git', env: { PATH: dir } } };
  const resolved = captureGitEnvironment(api).executable;
  assert.equal(process.platform === 'win32' ? resolved.toLowerCase() : resolved,
    process.platform === 'win32' ? executable.toLowerCase() : executable);
  api.git.path = 'missing-git';
  assert.throws(() => captureGitEnvironment(api), error =>
    error.code === 'unsupported_git' && /missing-git/.test(error.message));
});
