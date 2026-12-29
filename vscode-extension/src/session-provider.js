'use strict';

const { backendItems } = require('./session-backends');
const { t } = require('./i18n');

function label(value) {
  const text = value.replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, ' ')
    .replace(/\$\(/g, '＄(').trim();
  return text || t('session.fallback_label');
}

class SessionProvider {
  constructor(tree, backend, options = {}) {
    this.tree = tree;
    this.backend = backend;
    this.vscode = options.vscode || require('vscode');
    this.generation = 0;
    this.disposed = false;
  }

  current(repo, generation, guard = () => true) {
    if (!guard() || !repo?.rootUri || this.disposed || generation !== this.generation) return false;
    const key = repo.rootUri.toString();
    const current = this.tree.git.repositories.find(item => item.rootUri.toString() === key);
    return !!current && this.tree.isVisible(current);
  }

  requireCurrent(repo, generation, guard) {
    if (!this.current(repo, generation, guard)) throw new Error(t('session.workspace_changed'));
  }

  async open(repo, guard = () => true) {
    const generation = ++this.generation;
    const token = repo && this.tree.repositoryToken(repo);
    const currentGuard = () => guard() && this.tree.isCurrentRepository(repo, token);
    try {
      this.requireCurrent(repo, generation, currentGuard);
      const backends = backendItems();
      const selectedBackend = await this.vscode.window.showQuickPick(backends, { placeHolder: t('session.choose_type') });
      this.requireCurrent(repo, generation, currentGuard);
      if (!selectedBackend || !backends.includes(selectedBackend)) return;

      const result = await this.backend.listSessions(repo.rootUri.fsPath, selectedBackend.kind);
      this.requireCurrent(repo, generation, currentGuard);
      if (!result || !Array.isArray(result.sessions) ||
        result.sessions.some(session => typeof session !== 'string' || !session || session.includes('\0'))) {
        throw new Error('Gitpane returned an invalid session list.');
      }
      if (result.items !== undefined && (!Array.isArray(result.items) ||
        result.items.length !== result.sessions.length ||
        result.items.some((item, index) => !item || typeof item !== 'object' ||
          item.id !== result.sessions[index] || typeof item.label !== 'string' || !item.label))) {
        throw new Error('Gitpane returned an invalid session list.');
      }
      if (!result.sessions.length) {
        await this.vscode.window.showInformationMessage(t('session.none_found', { backend: selectedBackend.label }));
        return;
      }
      const choices = result.items
        ? result.items.map(item => ({ label: label(item.label), session: item.id }))
        : result.sessions.map(session => ({ label: label(session), session }));
      const selected = await this.vscode.window.showQuickPick(choices, { placeHolder: t('session.choose_session') });
      this.requireCurrent(repo, generation, currentGuard);
      if (!selected || !choices.includes(selected)) return;
      await this.backend.gotoSession(repo.rootUri.fsPath, selectedBackend.kind, selected.session,
        () => this.current(repo, generation, currentGuard));
    } catch (error) {
      await this.vscode.window.showErrorMessage(t('session.failed', { error: error?.message || String(error) }));
    }
  }

  dispose() {
    this.disposed = true;
    this.generation++;
  }
}

module.exports = { SessionProvider };
