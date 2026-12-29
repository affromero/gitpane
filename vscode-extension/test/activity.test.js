'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { ActivityController, nextAttention } = require('../src/activity/controller');
const { TasksProvider } = require('../src/tasks-provider');

function fixture(t, target = '') {
  const messages = [], selected = [], jumps = [];
  const repo = { rootUri:{ fsPath:'/ws/demo-web' } };
  const linked = { rootUri:{ fsPath:'/ws/demo-cli' } };
  const child = { id:'work', branch:'task/T-1', boundTaskId:'T-1' };
  const owners = new Map([
    ['main', { owner:{ worktrees:[child] } }],
    ['work', { owner:child, parent:'main' }]
  ]);
  const provider = {
    currentRepository: id => id === 'main' ? repo : undefined,
    currentOwner: id => id === 'work' ? linked : repo
  };
  const views = { provider, owners, current:id => owners.get(id), selectedId:'work', selectionEpoch:1,
    select:id => selected.push(id), publish() {},
    unifiedView:{ visible:true, webview:{ postMessage:envelope => messages.push(envelope.message) } } };
  const backend = {
    generation:2, mutationSnapshot:async () => ({}), isCurrentMutation:() => true,
    gotoSession: async (path,backend,handle,current) => { if (current()) jumps.push({ path,backend,handle }); }
  };
  let changed;
  const configurationChanged = name => changed({ affectsConfiguration:key => key === name });
  const vscode = { window:{ state:{ focused:false } }, workspace:{
    onDidChangeConfiguration:listener => { changed = listener; return {dispose() {}}; },
    getConfiguration:() => ({get:(key, fallback) => key === 'rexFollowBlock' ? target : fallback})
  } };
  const tasks = new TasksProvider({}, backend, undefined, {vscode});
  const client = {
    initialize: async () => ({capabilities:{activity_tasks:true}}),
    dispose() {},
    async call(method, request) {
      assert.equal(request.repo, repo.rootUri.fsPath);
      if (method === 'tasks_poll') return { enabled:true, active:1, provider:'markdown', filter:request.filter,
        items:[{id:'T-1', title:'Compile', status:'ready', readiness:'ready', blocked_by:[]}],
        badges:[{id:'T-1',readiness:'ready'}] };
      if (method === 'activity_snapshot') return {backend:'rex',focus:this.focus ?? 0,items:[{owner:1,handle:'block:1'}]};
      if (method === 'activity_wait') return new Promise(() => {});
      throw new Error('Unexpected request');
    }
  };
  const controller = new ActivityController(vscode, views, backend, tasks, () => client);
  t.after(() => controller.dispose());
  controller.sync(owners.get('work'));
  return {controller, views, client, messages, selected, jumps, vscode, configurationChanged};
}

test('linked checkouts read the parent store and jump to the pane on the linked checkout', async t => {
  const {controller, messages, jumps, views} = fixture(t);
  await controller.update(controller.run);
  const frame = messages.at(-1);
  assert.equal(frame.showTasks, true);
  assert.equal(frame.tasks[0].worktree, 'task/T-1');
  const action = {...frame, type:'goto', id:'block:1'};
  await controller.receive(action);
  views.selectionEpoch++;
  await controller.receive(action);
  assert.deepEqual(jumps, [{ path:'/ws/demo-cli',backend:'rex',handle:'block:1' }]);
});

test('registered worktrees can jump before VS Code opens them, until their registration disappears', async t => {
  const {controller, views, messages, jumps} = fixture(t);
  views.current('work').owner.available = false;
  views.provider.currentOwner = id => views.provider.currentRepository(id);
  views.provider.resolveWorktree = () => ({path:'/ws/demo-cli', childRepoIdentity:'a'.repeat(64)});
  await controller.update(controller.run);
  const action = {...messages.at(-1), type:'goto', id:'block:1'};
  await controller.receive(action);
  views.provider.resolveWorktree = () => undefined;
  await controller.receive(action);
  assert.deepEqual(jumps, [{ path:'/ws/demo-cli',backend:'rex',handle:'block:1' }]);
});

test('hiding the Explorer discards a pending refresh and clears output', async t => {
  const {controller, client, messages, views} = fixture(t);
  const pending = Promise.withResolvers();
  const started = Promise.withResolvers();
  client.call = () => { started.resolve(); return pending.promise; };
  const update = controller.update(controller.run);
  await started.promise;
  views.unifiedView.visible = false;
  controller.sync(views.current('work'));
  pending.resolve({items:[], badges:[], active:0});
  await update;
  assert.deepEqual(messages.at(-1), {type:'clear'});
  assert.equal(controller.run, undefined);
});

test('Rex focus follows a different owner only when configured and the editor is idle', async t => {
  const manual = fixture(t);
  await manual.controller.update(manual.controller.run);
  assert.deepEqual(manual.selected, []);
  const {controller, selected, vscode, client} = fixture(t, 'block:1');
  vscode.window.state.focused = true;
  await controller.update(controller.run);
  assert.deepEqual(selected, []);
  vscode.window.state.focused = false;
  client.focus = 1;
  await controller.update(controller.run);
  client.focus = 0;
  await controller.update(controller.run);
  assert.deepEqual(selected, ['main']);
});

test('attention wraps, includes closed bindings and skips external worktrees', () => {
  const rows = new Map([['demo', {owner:{sessionStatus:{state:'blocked'}}}],
    ['external', {owner:{external:true,taskGlyph:'✓'}}], ['child',{owner:{taskGlyph:'✓'}}]]);
  assert.equal(nextAttention(rows,'demo'), 'child');
  assert.equal(nextAttention(rows,'child'), 'demo');
});

test('a language change resends the feed and keeps the filter and forced view', async t => {
  const { controller, messages, configurationChanged } = fixture(t);
  await controller.update(controller.run);
  const run = controller.run;
  Object.assign(run, { filter: 'all', forced: true });
  run.version++;
  await controller.update(run);
  const sent = messages.length;
  configurationChanged('gitpane.language');
  assert.equal(controller.run, run);
  await controller.update(run);
  assert.equal(messages.length, sent + 1);
  assert.equal(messages.at(-1).filter, 'all');
  assert.equal(run.forced, true);
});
