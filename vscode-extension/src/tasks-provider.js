'use strict';

const fs = require('node:fs/promises');
const { BridgeClient } = require('./bridge-client');

const FILTERS = ['active', 'ready', 'all', 'closed'];
const READINESS = new Set(['ready', 'in_progress', 'blocked', 'deferred', 'closed', 'open']);
const GLYPHS = {
  ready: '●',
  in_progress: '◐',
  blocked: '⊘',
  deferred: '◌',
  closed: '✓',
  open: '·'
};

function text(value) {
  return value.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, '');
}

function label(value) {
  return text(value).replace(/[\r\n\t]/g, ' ').replace(/\$\(/g, '＄(').slice(0, 400);
}

function formatTaskDetail(detail) {
  const meta = [`${GLYPHS[detail.readiness] || '·'} ${detail.readiness}`];
  if (Number.isInteger(detail.priority)) meta.push(`P${detail.priority}`);
  if (detail.issue_type) meta.push(text(detail.issue_type));
  if (detail.assignee) meta.push(`@${text(detail.assignee)}`);
  const lines = [`${text(detail.id)}: ${text(detail.title)}`, meta.join(' · ')];
  for (const [name, value] of [
    ['Status', detail.status], ['Created by', detail.created_by], ['Owner', detail.owner],
    ['Created', detail.created_at], ['Started', detail.started_at], ['Updated', detail.updated_at],
    ['Closed', detail.closed_at], ['Reference', detail.external_ref], ['Parent', detail.parent]
  ]) {
    if (value) lines.push(`${name}: ${text(value)}`);
  }
  if (detail.labels.length) lines.push(`Labels: ${detail.labels.map(text).join(', ')}`);
  if (detail.dependencies.length) {
    lines.push('', 'Depends on');
    for (const dep of detail.dependencies) {
      const parts = [text(dep.id), `(${text(dep.relation_type)})`, dep.status && `[${text(dep.status)}]`, dep.title && text(dep.title)].filter(Boolean);
      lines.push(`  ${parts.join(' ')}`);
    }
  }
  if (detail.dependents.length) {
    lines.push('', 'Blocks');
    for (const dep of detail.dependents) {
      const parts = [text(dep.id), `(${text(dep.relation_type)})`, dep.status && `[${text(dep.status)}]`, dep.title && text(dep.title)].filter(Boolean);
      lines.push(`  ${parts.join(' ')}`);
    }
  }
  for (const [heading, body] of [
    ['Description', detail.description],
    ['Design', detail.design],
    ['Acceptance criteria', detail.acceptance_criteria],
    ['Notes', detail.notes],
    ['Close reason', detail.close_reason]
  ]) {
    if (body && body.trim()) lines.push('', heading, text(body));
  }
  if (detail.comments.length) {
    lines.push('', 'Comments');
    for (const comment of detail.comments) {
      lines.push('', `${text(comment.author || 'unknown')} · ${text(comment.created_at || '')}`, text(comment.body));
    }
  }
  return lines.join('\n');
}

class TasksProvider {
  constructor(tree, backend, mutations, options = {}) {
    this.tree = tree;
    this.backend = backend;
    this.mutations = mutations;
    this.launchers = options.launchers;
    this.vscode = options.vscode || require('vscode');
    this.realpath = options.realpath || fs.realpath;
    this.createClient = options.createClient || (executable => new BridgeClient(executable, { timeoutMs: 30000 }));
    this.generation = 0;
    this.disposed = false;
    this.clients = new Set();
  }

  current(repo, generation, snapshot, repoPath, guard = () => true) {
    const current = repo && this.tree.git.repositories.find(item => item.rootUri.toString() === repo.rootUri.toString());
    return guard() && !this.disposed && generation === this.generation && !!current && this.tree.isVisible(current) &&
      (!snapshot || this.backend.isCurrentMutation(snapshot, repoPath));
  }

  async request(repo, generation, method, params, guard) {
    const snapshot = await this.backend.mutationSnapshot();
    const repoPath = await this.realpath(repo.rootUri.fsPath);
    if (!this.current(repo, generation, snapshot, repoPath, guard)) throw new Error('Repository or workspace changed; reopen Tasks view.');
    const client = this.createClient(snapshot.executable);
    this.clients.add(client);
    try {
      await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
      if (!this.current(repo, generation, snapshot, repoPath, guard)) throw new Error('Repository or workspace changed; reopen Tasks view.');
      const value = await client.call(method, { repo: repoPath, ...params });
      if (await this.realpath(repo.rootUri.fsPath) !== repoPath || !this.current(repo, generation, snapshot, repoPath, guard)) {
        throw new Error('Repository or workspace changed; reopen Tasks view.');
      }
      return { value, snapshot, repoPath };
    } finally {
      client.dispose();
      this.clients.delete(client);
    }
  }

  validateList(value) {
    if (!value || typeof value.provider !== 'string' || !FILTERS.includes(value.filter) || !Array.isArray(value.items)) {
      throw new Error('Gitpane returned an invalid tasks list.');
    }
    const choices = [];
    for (const item of value.items) {
      if (!item || typeof item.id !== 'string' || typeof item.title !== 'string' ||
        typeof item.status !== 'string' || !READINESS.has(item.readiness) || !Array.isArray(item.blocked_by)) {
        throw new Error('Gitpane returned an invalid task item.');
      }
      const glyph = GLYPHS[item.readiness] || '·';
      const prio = Number.isInteger(item.priority) ? `P${item.priority} ` : '';
      const details = [
        item.readiness,
        item.issue_type && text(item.issue_type),
        item.assignee && `@${text(item.assignee)}`,
        item.blocked_by.length ? `← ${item.blocked_by.map(text).join(',')}` : ''
      ].filter(Boolean);
      choices.push({
        action: 'item',
        item,
        label: `${glyph} ${prio}${label(item.id)} ${label(item.title)}`,
        description: label(details.join(' · '))
      });
    }
    if (!choices.length) choices.push({ action: 'info', label: 'No matching tasks' });
    return choices;
  }

  validateDetail(value, expectedId) {
    if (!value || value.id !== expectedId || typeof value.title !== 'string' ||
      !READINESS.has(value.readiness) || !Array.isArray(value.labels) ||
      !Array.isArray(value.dependencies) || !Array.isArray(value.dependents) || !Array.isArray(value.comments)) {
      throw new Error('Gitpane returned an invalid task detail.');
    }
  }

  async startWork(repo, generation, data, item, guard) {
    if (!this.mutations) throw new Error('Task worktree launch is unavailable.');
    const status = this.tree.backendStatuses.get(repo.rootUri.toString());
    const lockKey = status?.common_dir || data.repoPath;
    const result = await this.mutations.execute('task_work_start', {
      repo: data.repoPath,
      id: item.id,
      title: item.title,
      readiness: item.readiness
    }, {
      lockKey,
      validateTarget: () => this.current(repo, generation, data.snapshot, data.repoPath, guard)
    });
    await this.tree.refreshTargets([repo], guard);
    const branch = typeof result?.branch === 'string' ? result.branch : item.id;
    const description = `${result?.reused ? 'Reused' : 'Created'} worktree '${text(branch)}' for ${text(item.id)}.`;
    try {
      const current = () => this.current(repo, generation, data.snapshot, data.repoPath, guard) &&
        result?.task_id === item.id && this.backend.isCurrentMutation(data.snapshot, result.path);
      if (!current()) throw new Error('Workspace or task changed.');
      await this.launchers.launchTask(result, current);
    } catch (error) {
      throw new Error(`${description} Launcher: ${error.message}`);
    }
    this.vscode.window.showInformationMessage(description);
  }

  async openDetail(repo, generation, item, guard) {
    const result = await this.request(repo, generation, 'tasks_detail', { id: item.id }, guard);
    this.validateDetail(result.value, item.id);
    if (!this.current(repo, generation, result.snapshot, result.repoPath, guard)) {
      throw new Error('Repository or workspace changed; reopen Tasks view.');
    }
    const document = await this.vscode.workspace.openTextDocument({
      language: 'plaintext',
      content: formatTaskDetail(result.value)
    });
    if (!this.current(repo, generation, result.snapshot, result.repoPath, guard)) return;
    await this.vscode.window.showTextDocument(document, { preview: false });
  }

  async open(repo, guard = () => true) {
    const generation = ++this.generation;
    const token = repo && this.tree.repositoryToken(repo);
    const currentGuard = () => guard() && this.tree.isCurrentRepository(repo, token);
    if (!this.current(repo, generation, undefined, undefined, currentGuard)) return;
    let filter = 'active';
    let data;
    try {
      while (this.current(repo, generation, undefined, undefined, currentGuard)) {
        if (!data) data = await this.request(repo, generation, 'tasks_list', { filter }, currentGuard);
        if (!this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
        const choices = [
          { label: 'Refresh', action: 'refresh' },
          { label: `Filter: ${filter}`, action: 'filter' },
          ...this.validateList(data.value)
        ];
        const selected = await this.vscode.window.showQuickPick(choices, {
          placeHolder: `${label(data.value.provider)} · Tasks (${filter})`,
          matchOnDescription: true
        });
        if (!selected || !choices.includes(selected) || !this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
        if (selected.action === 'refresh') {
          data = undefined;
        } else if (selected.action === 'filter') {
          filter = FILTERS[(FILTERS.indexOf(filter) + 1) % FILTERS.length];
          data = undefined;
        } else if (selected.action === 'item') {
          const item = selected.item;
          const actions = [
            ...(item.readiness !== 'closed' ? [{ label: `Start or Resume Work (${label(item.id)})`, action: 'work' }] : []),
            { label: 'View Task Details', action: 'detail' },
            { label: 'Back to Tasks', action: 'back' }
          ];
          const chosen = await this.vscode.window.showQuickPick(actions, {
            placeHolder: `${label(item.id)}: ${label(item.title)}`
          });
          if (!chosen || !actions.includes(chosen) || !this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
          if (chosen.action === 'work') {
            await this.startWork(repo, generation, data, item, currentGuard);
            data = undefined;
          } else if (chosen.action === 'detail') {
            await this.openDetail(repo, generation, item, currentGuard);
          }
        }
      }
    } catch (error) {
      if (this.current(repo, generation, undefined, undefined, currentGuard)) {
        await this.vscode.window.showErrorMessage(`Gitpane Tasks failed: ${error?.message || String(error)}`);
      }
    }
  }

  dispose() {
    this.disposed = true;
    this.generation++;
    for (const client of this.clients) client.dispose();
    this.clients.clear();
  }
}

module.exports = { TasksProvider, formatTaskDetail, FILTERS, GLYPHS };
