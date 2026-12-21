'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { TasksProvider, formatTaskDetail } = require('../src/tasks-provider');

function createHarness(picks, rpcHandlers) {
  const openedDocs = [];
  const infoMessages = [];
  const errors = [];
  const mutationCalls = [];
  const repo = { rootUri: { fsPath: '/ws/repo', toString: () => 'file:///ws/repo' } };
  const tree = {
    git: { repositories: [repo] },
    isVisible: () => true,
    repositoryToken: () => 'tok-1',
    isCurrentRepository: (_repo, token) => token === 'tok-1',
    backendStatuses: new Map([['file:///ws/repo', { common_dir: '/ws/repo/.git' }]]),
    refreshTargets: async () => {}
  };
  const backend = {
    mutationSnapshot: async () => ({ executable: '/bin/gitpane', roots: ['/ws'] }),
    isCurrentMutation: () => true
  };
  const mutations = {
    execute: async (method, params, opts) => {
      mutationCalls.push({ method, params, lockKey: opts.lockKey });
      return { task_id: params.id, branch: `${params.id}-work`, path: `/ws/repo-${params.id}` };
    }
  };
  let pickIndex = 0;
  const vscode = {
    workspace: {
      openTextDocument: async doc => {
        openedDocs.push(doc);
        return doc;
      }
    },
    window: {
      showTextDocument: async () => {},
      showQuickPick: async choices => {
        const selector = picks[pickIndex++];
        return selector ? selector(choices) : undefined;
      },
      showInformationMessage: async msg => { infoMessages.push(msg); },
      showErrorMessage: async msg => { errors.push(msg); }
    }
  };
  const provider = new TasksProvider(tree, backend, mutations, {
    vscode,
    launchers: { launchTask: async (result, current) => {
      assert.ok(current());
      assert.equal(result.path, '/ws/repo-bd-42');
    } },
    realpath: async value => value,
    createClient: () => ({
      initialize: async () => {},
      call: async (method, params) => rpcHandlers(method, params),
      dispose: () => {}
    })
  });
  return { provider, repo, openedDocs, infoMessages, errors, mutationCalls };
}

test('formatTaskDetail renders dependencies, sections, and comments', () => {
  const text = formatTaskDetail({
    id: 'bd-1',
    title: 'Wire tasks',
    owner: 'team', created_by: 'alice', started_at: '2026-12-17', parent: 'bd-9', external_ref: 'R-5',
    readiness: 'blocked',
    priority: 1,
    issue_type: 'feature',
    assignee: 'alice',
    labels: ['tui'],
    dependencies: [{ id: 'bd-0', title: 'Base', status: 'open', relation_type: 'blocks' }],
    dependents: [{ id: 'bd-2', title: 'Docs', status: 'open', relation_type: 'blocks' }],
    description: 'Connect backend.',
    design: '',
    acceptance_criteria: 'Tests pass.',
    notes: '',
    close_reason: '',
    comments: [{ author: 'bob', body: 'LGTM', created_at: '2026-12-17' }]
  });
  assert.match(text, /bd-1: Wire tasks/);
  assert.match(text, /Created by: alice\nOwner: team\nStarted: 2026-12-17\nReference: R-5\nParent: bd-9/);
  assert.match(text, /⊘ blocked · P1 · feature · @alice/);
  assert.match(text, /Depends on[\s\S]*bd-0 \(blocks\) \[open\] Base/);
  assert.match(text, /Blocks[\s\S]*bd-2 \(blocks\) \[open\] Docs/);
  assert.match(text, /Connect backend\./);
  assert.match(text, /bob · 2026-12-17\nLGTM/);
});

test('TasksProvider opens detail preview and executes instant task_work_start mutation', async () => {
  const seenCalls = [];
  const { provider, repo, openedDocs, infoMessages, errors, mutationCalls } = createHarness(
    [
      choices => choices.find(c => c.action === 'item'),
      choices => choices.find(c => c.action === 'detail'),
      choices => choices.find(c => c.action === 'item'),
      choices => choices.find(c => c.action === 'work'),
      () => undefined
    ],
    (method, params) => {
      seenCalls.push({ method, params });
      if (method === 'tasks_list') {
        return {
          provider: 'beads',
          filter: params.filter,
          items: [{
            id: 'bd-42',
            title: 'Ship launchpad',
            status: 'open',
            readiness: 'ready',
            priority: 1,
            issue_type: 'feature',
            assignee: null,
            updated_at: '2026-12-17',
            blocked_by: [],
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0
          }]
        };
      }
      if (method === 'tasks_detail') {
        return {
          provider: 'beads',
          id: 'bd-42',
          title: 'Ship launchpad',
          status: 'open',
          readiness: 'ready',
          priority: 1,
          issue_type: 'feature',
          assignee: null,
          labels: [],
          description: 'Full description',
          design: '',
          acceptance_criteria: '',
          notes: '',
          close_reason: '',
          dependencies: [],
          dependents: [],
          comments: []
        };
      }
      throw new Error(`unexpected method ${method}`);
    }
  );

  await provider.open(repo);
  assert.deepEqual(errors, []);
  assert.equal(openedDocs.length, 1);
  assert.match(openedDocs[0].content, /Full description/);
  assert.equal(mutationCalls.length, 1);
  assert.equal(mutationCalls[0].method, 'task_work_start');
  assert.equal(mutationCalls[0].params.id, 'bd-42');
  assert.equal(mutationCalls[0].lockKey, '/ws/repo/.git');
  assert.equal(infoMessages.length, 1);
  assert.match(infoMessages[0], /Created worktree 'bd-42-work' for bd-42/);
  assert.ok(seenCalls.some(c => c.method === 'tasks_list'));
  assert.ok(seenCalls.some(c => c.method === 'tasks_detail'));
});
