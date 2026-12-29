'use strict';

const fs = require('node:fs/promises');
const { BridgeClient } = require('./bridge-client');
const { t } = require('./i18n');

function text(value) {
  return value.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, '');
}

const CHECK_LABELS = {
  success: () => t('github.checks_success'),
  failure: () => t('github.checks_failure'),
  pending: () => t('github.checks_pending')
};
const STATE_LABELS = {
  open: () => t('github.state_open'),
  all: () => t('github.state_all'),
  closed: () => t('github.state_closed')
};

function label(value) {
  return text(value).replace(/[\r\n\t]/g, ' ').replace(/\$\(/g, '＄(').slice(0, 400);
}

function validOwner(value) {
  return typeof value === 'string' && value.length <= 39 &&
    /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/i.test(value);
}

function validRepo(value) {
  return typeof value === 'string' && value.length <= 100 && value !== '.' && value !== '..' &&
    !value.startsWith('-') && /^[a-z0-9_.-]+$/i.test(value);
}

function validNumber(value) { return Number.isSafeInteger(value) && value > 0; }
function nullableText(value) { return value === null || typeof value === 'string'; }

class GithubProvider {
  constructor(tree, backend, options = {}) {
    this.tree = tree;
    this.backend = backend;
    this.vscode = options.vscode || require('vscode');
    this.realpath = options.realpath || fs.realpath;
    this.createClient = options.createClient || (executable => new BridgeClient(executable, { timeoutMs: 60000 }));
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
    if (!this.current(repo, generation, snapshot, repoPath, guard)) throw new Error(t('github.workspace_changed'));
    const client = this.createClient(snapshot.executable);
    this.clients.add(client);
    let dispatched = false;
    let timedOut = false;
    try {
      await client.initialize(snapshot.roots);
      if (!this.current(repo, generation, snapshot, repoPath, guard)) throw new Error(t('github.workspace_changed'));
      // call() sends synchronously after the final scope check. The service is
      // dedicated to this request, so status polling cannot queue behind gh.
      const pending = client.call(method, { repo: repoPath, ...params });
      dispatched = true;
      const value = await pending;
      if (await this.realpath(repo.rootUri.fsPath) !== repoPath || !this.current(repo, generation, snapshot, repoPath, guard)) {
        throw new Error(t('github.workspace_changed'));
      }
      return { value, snapshot, repoPath };
    } catch (error) {
      timedOut = dispatched && error?.code === 'timeout';
      throw error;
    } finally {
      if (timedOut && client.child) {
        // Let the service reap its own bounded gh subprocess before exiting.
        const child = client.child;
        child.once('close', () => { client.dispose(); this.clients.delete(client); });
        child.stdin.end();
      } else {
        client.dispose();
        this.clients.delete(client);
      }
    }
  }

  validateList(value) {
    if (!value || !validOwner(value.owner) || !validRepo(value.repo) || value.limit !== 50 ||
      !Array.isArray(value.issues) || !Array.isArray(value.prs) || value.issues.length > 50 || value.prs.length > 50 ||
      !nullableText(value.issues_error) || !nullableText(value.prs_error)) throw new Error('Gitpane returned an invalid GitHub list.');
    const choices = [];
    for (const [kind, items] of [['issue', value.issues], ['pr', value.prs]]) {
      for (const item of items) {
        if (!item || !validNumber(item.number) || typeof item.title !== 'string' || typeof item.state !== 'string' ||
          typeof item.author !== 'string' || typeof item.updated_at !== 'string' || typeof item.draft !== 'boolean' ||
          ![null, 'success', 'failure', 'pending'].includes(item.checks)) throw new Error('Gitpane returned an invalid GitHub item.');
        const details = [item.state, item.author && t('github.by_author', { author: item.author }), item.draft && t('github.draft'),
          item.checks && CHECK_LABELS[item.checks]()].filter(Boolean);
        choices.push({ action: 'item', kind, number: item.number,
          label: `${kind === 'pr' ? 'PR' : 'Issue'} #${item.number} ${label(item.title)}`,
          description: label(details.join(' · ')) });
      }
    }
    for (const [name, error] of [[t('github.issues_unavailable'), value.issues_error], [t('github.prs_unavailable'), value.prs_error]]) {
      if (error) choices.push({ action: 'info', label: name, description: label(error) });
    }
    if (!choices.length) choices.push({ action: 'info', label: t('github.empty') });
    return choices;
  }

  validateDetail(value, list, item) {
    if (!value || value.owner !== list.owner || value.repo !== list.repo || value.kind !== item.kind || value.number !== item.number ||
      typeof value.title !== 'string' || typeof value.author !== 'string' || typeof value.body !== 'string' ||
      !Array.isArray(value.comments) || !nullableText(value.diff) || !nullableText(value.diff_error) ||
      value.comments.some(comment => !comment || typeof comment.author !== 'string' || typeof comment.body !== 'string' || typeof comment.created_at !== 'string')) {
      throw new Error('Gitpane returned an invalid GitHub detail.');
    }
  }

  async detail(repo, generation, list, item, guard) {
    const result = await this.request(repo, generation, 'github_detail', { kind: item.kind, number: item.number }, guard);
    this.validateDetail(result.value, list, item);
    const detail = result.value;
    const lines = [item.kind === 'pr' ? t('github.pr_heading', { number: item.number, title: text(detail.title) }) :
      t('github.issue_heading', { number: item.number, title: text(detail.title) }),
      t('github.author', { author: text(detail.author) }), '', text(detail.body), '', t('github.comments')];
    for (const comment of detail.comments) lines.push('', `${text(comment.author)} · ${text(comment.created_at)}`, text(comment.body));
    if (!detail.comments.length) lines.push(t('github.no_comments'));
    if (detail.diff_error) lines.push('', t('github.diff_unavailable', { error: text(detail.diff_error) }));
    else if (detail.diff !== null) lines.push('', t('github.diff_heading'), text(detail.diff));
    if (!this.current(repo, generation, result.snapshot, result.repoPath, guard)) throw new Error(t('github.workspace_changed'));
    const document = await this.vscode.workspace.openTextDocument({ language: 'plaintext', content: lines.join('\n') });
    if (!this.current(repo, generation, result.snapshot, result.repoPath, guard)) return;
    await this.vscode.window.showTextDocument(document, { preview: false });
    if (!this.current(repo, generation, result.snapshot, result.repoPath, guard)) return;
    const choices = [{ label: t('github.open_on_github'), action: 'browser' }, { label: t('github.back'), action: 'back' }];
    const selected = await this.vscode.window.showQuickPick(choices, { placeHolder: t('github.item_actions') });
    if (!selected || !choices.includes(selected) || selected.action !== 'browser') return;
    if (await this.realpath(repo.rootUri.fsPath) !== result.repoPath || !this.current(repo, generation, result.snapshot, result.repoPath, guard)) {
      throw new Error(t('github.workspace_changed'));
    }
    const type = item.kind === 'pr' ? 'pull' : 'issues';
    const url = `https://github.com/${list.owner}/${list.repo}/${type}/${item.number}`;
    await this.vscode.env.openExternal(this.vscode.Uri.parse(url));
  }

  async open(repo, guard = () => true) {
    const generation = ++this.generation;
    const token = repo && this.tree.repositoryToken(repo);
    const currentGuard = () => guard() && this.tree.isCurrentRepository(repo, token);
    if (!this.current(repo, generation, undefined, undefined, currentGuard)) return;
    let state = 'open';
    let data;
    try {
      while (this.current(repo, generation, undefined, undefined, currentGuard)) {
        if (!data) data = await this.request(repo, generation, 'github_list', { state }, currentGuard);
        if (!this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
        const choices = [
          { label: t('github.refresh'), action: 'refresh' },
          { label: t('github.state_filter', { state: STATE_LABELS[state]() }), action: 'filter' },
          ...this.validateList(data.value)
        ];
        const selected = await this.vscode.window.showQuickPick(choices, {
          placeHolder: `${data.value.owner}/${data.value.repo} · GitHub`, matchOnDescription: true
        });
        if (!selected || !choices.includes(selected) || !this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
        if (selected.action === 'refresh') data = undefined;
        else if (selected.action === 'filter') {
          const filters = ['open', 'all', 'closed'].map(value => ({ label: STATE_LABELS[value](), value }));
          const filter = await this.vscode.window.showQuickPick(filters, { placeHolder: t('github.state_placeholder') });
          if (!filter || !filters.includes(filter) || !this.current(repo, generation, data.snapshot, data.repoPath, currentGuard)) return;
          state = filter.value;
          data = undefined;
        } else if (selected.action === 'item') {
          await this.detail(repo, generation, data.value, selected, currentGuard);
        }
      }
    } catch (error) {
      if (this.current(repo, generation, undefined, undefined, currentGuard)) await this.vscode.window.showErrorMessage(t('github.failed', { error: error.message }));
    }
  }

  dispose() {
    this.disposed = true;
    this.generation++;
    for (const client of this.clients) {
      try { client.child?.stdin?.end(); } catch {}
    }
  }
}

module.exports = { GithubProvider };
