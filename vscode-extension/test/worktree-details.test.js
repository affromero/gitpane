'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const Module = require('node:module');
const { WorktreeDetails } = require('../src/worktree-details');
const { receiveViewMessage } = require('../src/view-messages');

const settle = async () => { for (let i = 0; i < 6; i++) await new Promise(resolve => setImmediate(resolve)); };
const event = () => ({ dispose() {} });

const measurement = (extra = {}) => ({ state: 'measured', metric: 'allocated', partial: false,
  working_bytes: 1932735283, admin_bytes: 2048, linked_elsewhere_bytes: 0, entries: 3,
  issues: { unreadable: 0, vanished: 0, changed: 0, path_too_long: 0, other: 0, time_limit: false, entry_limit: false },
  other_volume: 0, nested_worktrees: [], root_is_link: false, measured_at: 1_700_000_000, ...extra });

function detailsVscode({ values = {}, workspaceValues = {} } = {}) {
  const registered = new Map();
  const log = { updates: [], information: [], errors: [], picks: [] };
  let select = () => undefined;
  return { log, registered, pick(value) { select = value; },
    ConfigurationTarget: { Global: 1, Workspace: 2 },
    commands: { registerCommand(name, handler) { registered.set(name, handler); return { dispose: () => registered.delete(name) }; } },
    workspace: { getConfiguration: () => ({
      get: (key, fallback) => Object.hasOwn(values, key) ? values[key] : fallback,
      inspect: key => ({ workspaceValue: workspaceValues[key] }),
      async update(key, value, target) { log.updates.push([key, value, target]); }
    }) },
    window: {
      async showQuickPick(items, options) { log.picks.push({ items, options }); return select(items); },
      async showInformationMessage(message) { log.information.push(message); },
      async showErrorMessage(message) { log.errors.push(message); }
    } };
}

async function snapshotFixture(t, { usageWorker = true, created = true } = {}) {
  const temporary = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-details-')));
  t.after(() => fs.rmSync(temporary, { recursive: true, force: true }));
  const workspace = path.join(temporary, 'workspace');
  const root = path.join(workspace, 'main');
  const inside = path.join(workspace, 'inside');
  const outside = path.join(temporary, 'outside');
  const checkout = path.join(temporary, 'checkout');
  for (const directory of [path.join(root, '.git'), inside, outside, checkout]) fs.mkdirSync(directory, { recursive: true });
  const uri = value => ({ scheme: 'file', fsPath: value, toString: () => value });
  const repo = { rootUri: uri(root), state: { onDidChange: event, HEAD: { name: 'main' } }, async status() {} };
  const recorded = { state: 'recorded', at: 1_700_000_000, folder_at: null };
  const estimated = { state: 'estimated', at: 1_700_000_100, folder_at: 1_699_999_000 };
  const jobs = [];
  const backend = {
    state: { status: 'ready' }, generation: 1, usageWorker, onDidChange: event,
    async status() {
      return { common_dir: path.join(root, '.git'), repo_identity: 'a'.repeat(64), branch: 'main', is_dirty: false,
        ahead: 0, behind: 0, stashes: [],
        worktrees: [{ path: inside, branch: 'inside', repo_identity: 'a'.repeat(64), ...(created ? { created: recorded } : {}) }],
        external_worktrees: [{ path: outside, branch: 'outside', identity: 'b'.repeat(64), ...(created ? { created: estimated } : {}) },
          // The main checkout is listed too, and never has a creation time.
          { path: checkout, branch: 'main', identity: 'c'.repeat(64) }],
        has_dirty_submodules: false, has_unpushed_submodules: false, files: [], watched_errors: [],
        file_count_lower_bound: 0, files_truncated: false };
    },
    async mutationSnapshot() { return { executable: path.join(temporary, 'gitpane'), roots: [workspace], generation: 1 }; },
    createClient() {
      const job = {};
      const client = {
        timeoutMs: 1000,
        async initialize() { return { limits: { time_budget_ms: 1000, response_grace_ms: 1000 } }; },
        request(method, params) { job.params = params; return new Promise(resolve => { job.resolve = resolve; }); },
        dispose() { job.disposed = true; },
        async shutdown() {}
      };
      jobs.push(job);
      return client;
    }
  };
  const vscode = { EventEmitter: class { constructor() { this.event = event; } fire() {} dispose() {} },
    workspace: { workspaceFolders: [{ uri: uri(workspace) }], onDidChangeWorkspaceFolders: event } };
  const api = { repositories: [repo], onDidOpenRepository: event, onDidCloseRepository: event };
  const load = Module._load;
  let RepositoryTree, GitpaneViewProvider;
  delete require.cache[require.resolve('../src/extension')];
  delete require.cache[require.resolve('../src/repository-tree')];
  try {
    Module._load = function(name, ...args) { return name === 'vscode' ? vscode : load.call(this, name, ...args); };
    ({ RepositoryTree, GitpaneViewProvider } = require('../src/extension'));
  } finally { Module._load = load; }
  const tree = new RepositoryTree(api, { appendLine() {} }, backend);
  const provider = new GitpaneViewProvider(tree, '/extension');
  t.after(() => { provider.dispose(); tree.dispose(); });
  provider.configureView({ refreshInterval: 5000, showOutsideWorktrees: true });
  await tree.refresh();
  const display = { diskUsage: { auto_measure: true, max_concurrent: 4, invalid_key: null } };
  const host = detailsVscode();
  const before = provider.snapshot();
  const details = new WorktreeDetails(host, provider, backend, display);
  t.after(() => details.dispose());
  const rows = () => Object.fromEntries(provider.snapshot().repositories[0].worktrees.map(row => [row.name, row]));
  return { provider, details, display, host, jobs, rows, before, paths: { root, inside, outside }, recorded, estimated };
}

test('with both switches off the snapshot is unchanged', async t => {
  const f = await snapshotFixture(t);
  f.details.configure({ showCreationTime: false, showDiskUsage: false });
  assert.deepEqual(f.provider.snapshot(), f.before);
  assert.equal(f.jobs.length, 0);
});

test('creation times reach internal and outside rows, but not the main checkout', async t => {
  const f = await snapshotFixture(t);
  f.details.configure({ showCreationTime: true, showDiskUsage: false });
  const rows = f.rows();
  assert.deepEqual(rows.inside.details, { created: f.recorded });
  assert.deepEqual(rows.outside.details, { created: f.estimated });
  assert.equal(rows.checkout.details, undefined);
  assert.equal(f.provider.snapshot().reportShownWorktrees, undefined);
  assert.equal(f.jobs.length, 0);
});

test('an older backend is named for both details and nothing is measured', async t => {
  const f = await snapshotFixture(t, { usageWorker: false, created: false });
  f.details.configure({ showCreationTime: true, showDiskUsage: true });
  const rows = f.rows();
  for (const name of ['inside', 'outside']) {
    assert.deepEqual(rows[name].details, { created: { state: 'backend_update' }, disk: { state: 'backend_update' } });
  }
  await receiveViewMessage(f.provider, f.host, { type: 'shownWorktrees', ids: [rows.inside.id] });
  f.rows();
  await f.host.registered.get('gitpane.recalculateDiskUsage')();
  await settle();
  assert.equal(f.jobs.length, 0);
  assert.match(f.host.log.errors[0], /Update the backend/);
});

test('only rows the view reports are measured and their values reach the snapshot', async t => {
  const f = await snapshotFixture(t);
  f.details.configure({ showCreationTime: false, showDiskUsage: true });
  let rows = f.rows();
  assert.equal(f.provider.snapshot().reportShownWorktrees, true);
  assert.deepEqual(rows.inside.details, { disk: { state: 'not_measured' } });
  await settle();
  assert.equal(f.jobs.length, 0);
  await receiveViewMessage(f.provider, f.host, { type: 'shownWorktrees', ids: [rows.outside.id, rows.inside.id] });
  await receiveViewMessage(f.provider, f.host, { type: 'shownWorktrees', ids: 'forged' });
  rows = f.rows();
  assert.deepEqual(rows.inside.details.disk, { state: 'measuring' });
  await settle();
  assert.deepEqual(f.jobs.map(job => job.params.worktree).sort(), [f.paths.inside, f.paths.outside].sort());
  assert.ok(f.jobs.every(job => job.params.repo === f.paths.root), 'the anchor inside the workspace is named');
  for (const job of f.jobs) job.resolve(measurement());
  await settle();
  rows = f.rows();
  assert.deepEqual(rows.inside.details.disk, { state: 'measured', value: measurement() });
  assert.deepEqual(rows.outside.details.disk, { state: 'measured', value: measurement() });

  await f.host.registered.get('gitpane.recalculateDiskUsage')();
  rows = f.rows();
  assert.deepEqual(rows.inside.details.disk, { state: 'measuring', previous: measurement() });
  await settle();
  f.details.configure({ showCreationTime: false, showDiskUsage: false });
  assert.ok(f.jobs.slice(2).every(job => job.disposed), 'switching off cancels running scans');
});

test('rows listed before the switch went off are not measured when it returns', async t => {
  const f = await snapshotFixture(t);
  f.details.configure({ showCreationTime: false, showDiskUsage: true });
  const rows = f.rows();
  f.details.shown([rows.inside.id, rows.outside.id]);
  f.rows();
  await settle();
  f.details.configure({ showCreationTime: false, showDiskUsage: false });
  const before = f.jobs.length;

  f.details.configure({ showCreationTime: false, showDiskUsage: true });
  assert.deepEqual(f.rows().inside.details.disk, { state: 'not_measured' });
  await settle();
  assert.equal(f.jobs.length, before, 'nothing starts until the view lists rows again');
});

test('a removal hold cancels the scan of that worktree only', async t => {
  const f = await snapshotFixture(t);
  f.details.configure({ showCreationTime: false, showDiskUsage: true });
  const rows = f.rows();
  f.details.shown([rows.inside.id, rows.outside.id]);
  f.rows();
  await settle();
  f.details.hold(f.paths.inside);
  assert.deepEqual(f.jobs.map(job => job.disposed === true), f.jobs.map(job => job.params.worktree === f.paths.inside));
});

test('invalid disk settings name the key on the row and in the command', async t => {
  const f = await snapshotFixture(t);
  f.display.diskUsage = { auto_measure: true, max_concurrent: 4, invalid_key: 'disk_usage.max_entries' };
  f.details.configure({ showCreationTime: false, showDiskUsage: true });
  const rows = f.rows();
  assert.deepEqual(rows.inside.details.disk, { state: 'invalid_config', key: 'disk_usage.max_entries' });
  await f.host.registered.get('gitpane.recalculateDiskUsage')();
  assert.match(f.host.log.errors[0], /disk_usage\.max_entries/);
  assert.equal(f.jobs.length, 0);
});

function commandFixture(options) {
  const host = detailsVscode(options);
  const provider = { publish() {} };
  const details = new WorktreeDetails(host, provider, { onDidChange: event, usageWorker: true }, {});
  return { host, details };
}

test('the details command saves each changed switch where its value already lives', async () => {
  const { host } = commandFixture({ values: { 'worktrees.showCreationTime': true },
    workspaceValues: { 'worktrees.showCreationTime': true } });
  const choose = host.registered.get('gitpane.worktreeDetails');
  await choose();
  assert.equal(host.log.picks[0].options.canPickMany, true);
  assert.deepEqual(host.log.picks[0].items.map(item => [item.setting, item.picked]),
    [['worktrees.showCreationTime', true], ['worktrees.showDiskUsage', false]]);
  assert.deepEqual(host.log.updates, [], 'a dismissed picker saves nothing');
  host.pick(items => items.filter(item => item.setting === 'worktrees.showDiskUsage'));
  await choose();
  assert.deepEqual(host.log.updates, [['worktrees.showCreationTime', false, 2], ['worktrees.showDiskUsage', true, 1]]);
});

test('recalculate explains why there is nothing to do', async () => {
  const { host, details } = commandFixture();
  const recalculate = host.registered.get('gitpane.recalculateDiskUsage');
  await recalculate();
  assert.match(host.log.information[0], /Turn on disk usage/);
  details.configure({ showCreationTime: false, showDiskUsage: true });
  await recalculate();
  assert.match(host.log.information[1], /No worktree rows are shown/);
  details.dispose();
  assert.equal(host.registered.size, 0);
});

const i18n = require('../src/i18n');
const { createTranslator } = require('../src/i18n/runtime');

function wording() {
  const data = i18n.viewMessagesTag().match(/>(.*)<\/script>/)[1];
  const { language, messages } = JSON.parse(data);
  const window = { GitpaneI18n: createTranslator(language, [messages]) };
  const source = fs.readFileSync(path.join(__dirname, '../src/webview/worktree-details.js'), 'utf8');
  new Function('window', source)(window);
  return window.GitpaneWorktreeDetails;
}

test('worktree commands and fresh webviews follow the language without translating Git paths', async t => {
  const { host, details } = commandFixture();
  t.after(() => {
    i18n.setLanguage('en');
    details.dispose();
  });
  const choose = host.registered.get('gitpane.worktreeDetails');
  await choose();
  assert.equal(host.log.picks[0].items[0].label, 'Creation time');
  i18n.setLanguage('zh-TW');
  await choose();
  assert.deepEqual(host.log.picks[1].items.map(item => item.label), ['建立時間', '磁碟用量']);
  const { describe } = wording();
  const [created, size] = describe({
    created: { state: 'estimated', at: 1_700_000_000, folder_at: null },
    disk: { state: 'measured', value: measurement({ partial: true, nested_worktrees: ['/demo/feature'],
      issues: { unreadable: 3, time_limit: true } }) }
  }, { timeZone: 'UTC', locale: 'zh-TW', now: 1_700_000_000 + 2 * 86400 });
  assert.match(created.text, /^建立於 ≈/);
  assert.match(created.title, /資料夾建立時間：不明/);
  assert.equal(size.text, '磁碟 1.8 GiB（部分）');
  assert.match(size.title, /測量不完整：3 項無法讀取，已達時間上限/);
  assert.match(size.title, /包含另一個工作目錄 \/demo\/feature/);
  assert.match(size.title, /實際釋出的空間可能少於估計用量/);
});

test('sizes use the binary units of the terminal interface', () => {
  const { bytes } = wording();
  for (const [count, text] of [[0, '0 B'], [1023, '1023 B'], [1024, '1.0 KiB'], [1280, '1.2 KiB'], [10240, '10 KiB'],
    [10752, '10 KiB'], [1048575, '1.0 MiB'], [1932735283, '1.8 GiB']]) {
    assert.equal(bytes(count), text);
  }
});

const options = { locale: 'en-GB', timeZone: 'Asia/Taipei', now: 1_700_000_000 + 2 * 86400 };

test('creation wording keeps estimates, doubt and the folder time apart', () => {
  const { describe } = wording();
  const created = value => describe({ created: value }, options)[0];
  const recorded = created({ state: 'recorded', at: 1_700_000_000, folder_at: 1_699_000_000 });
  assert.match(recorded.text, /^created 15 Nov 2023.*06:13/);
  assert.match(recorded.title, /Created: 15 Nov 2023.*\(UTC\+08:00\)/);
  assert.match(recorded.title, /Git's record/);
  assert.match(recorded.title, /Age: 2 days ago/);
  assert.match(recorded.title, /Folder created: 3 Nov 2023/);
  const estimated = created({ state: 'estimated', at: 1_700_000_000, folder_at: null });
  assert.match(estimated.text, /^created ≈15 Nov 2023/);
  assert.match(estimated.title, /Age: ≈ 2 days ago/);
  assert.match(estimated.title, /copy or restore can make it later/);
  assert.match(estimated.title, /Folder created: unknown/);
  const uncertain = created({ state: 'uncertain', log_at: 1_700_000_000, file_at: 1_690_000_000, folder_at: null });
  assert.equal(uncertain.text, 'created uncertain');
  assert.match(uncertain.title, /Git log starts 15 Nov 2023[\s\S]*Worktree files 22 Jul 2023/);
  assert.equal(created({ state: 'unknown', folder_at: null }).text, 'created unknown');
  assert.equal(created({ state: 'backend_update' }).text, 'created: update backend');
});

test('disk wording never shows a failure as a size', () => {
  const { describe } = wording();
  const disk = value => describe({ disk: value }, options)[0];
  const measured = disk({ state: 'measured', value: measurement() });
  assert.equal(measured.text, 'disk 1.8 GiB');
  for (const expected of [/Plus 2\.0 KiB private Git data/, /may free less space than shown/,
    /file clones, hard links and snapshots/, /Not counted: shared Git data, link targets/,
    /Measured 2 days ago, 15 Nov 2023/]) {
    assert.match(measured.title, expected);
  }
  assert.doesNotMatch(measured.title, /reclaim|Partial|hard-linked from|Warning/i);
  const partial = disk({ state: 'measured', value: measurement({ partial: true, admin_bytes: null,
    linked_elsewhere_bytes: 1024, other_volume: 2, nested_worktrees: ['/nested'], root_is_link: true,
    issues: { unreadable: 3, time_limit: true } }) });
  assert.equal(partial.text, 'disk 1.8 GiB partial');
  for (const expected of [/Partial: 3 unreadable, time limit reached/, /Private Git data: unavailable/,
    /1\.0 KiB hard-linked, other names not found/, /2 on other volumes/, /contains another checkout, \/nested/,
    /This path is a link/]) {
    assert.match(partial.title, expected);
  }
  assert.equal(disk({ state: 'measured', value: measurement({ metric: 'file_length' }) }).text, 'files 1.8 GiB');
  assert.equal(disk({ state: 'measuring', previous: measurement({ metric: 'file_length' }) }).text, 'files measuring…');
  const failed = disk({ state: 'measured', value: measurement(), failure: { state: 'unavailable', reason: 'missing' } });
  assert.equal(failed.text, 'disk 1.8 GiB, recalculation failed');
  assert.match(failed.title, /Last recalculation failed: the directory is missing\nPrevious measurement:/);
  assert.deepEqual([{ state: 'waiting' }, { state: 'measuring' }, { state: 'not_responding' },
    { state: 'unavailable', reason: 'unreadable' }, { state: 'not_measured' }, { state: 'backend_update' },
    { state: 'invalid_config', key: 'k' }, { state: 'unavailable', reason: 'invalid_config', key: 'k' }]
    .map(value => disk(value).text),
  ['disk waiting…', 'disk measuring…', 'disk not responding', 'disk unavailable', 'disk not measured',
    'disk: update backend', 'disk: invalid k', 'disk: invalid k']);
});
