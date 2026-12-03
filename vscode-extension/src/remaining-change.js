'use strict';

const { validRecord, validatePage } = require('./change-pager');

const groups = ['index', 'working', 'untracked', 'merge'];

function eligible(record) {
  return groups.includes(record.group) && record.group !== 'merge' &&
    !record.is_submodule && !record.original_path && record.kind !== 'untracked_directory';
}

class RemainingChange {
  constructor(vscode, backend, output) {
    this.vscode = vscode;
    this.backend = backend;
    this.output = output;
    this.diffs = new Map();
    this.request = 0;
    const tabs = vscode.window.tabGroups;
    this.subscriptions = [vscode.commands.registerCommand('gitpane.openRemainingChange', () => this.open())];
    if (tabs) {
      this.subscriptions.push(tabs.onDidChangeTabs(event => {
        for (const tab of event.closed) this.diffs.delete(this.key(tab.input));
        this.updateContext();
      }), tabs.onDidChangeTabGroups(() => this.updateContext()));
      this.updateContext();
    }
  }

  key(input) {
    if (!input || !(input instanceof this.vscode.TabInputTextDiff)) return undefined;
    return JSON.stringify([input.original.toString(), input.modified.toString()]);
  }

  active() { return this.vscode.window.tabGroups?.activeTabGroup.activeTab; }

  updateContext() {
    void this.vscode.commands.executeCommand('setContext', 'gitpane.canOpenRemainingChange',
      this.diffs.has(this.key(this.active()?.input)));
  }

  remember(left, right, node, current, render) {
    if (node.external || !eligible(node.record)) return;
    const key = JSON.stringify([left.toString(), right.toString()]);
    const hasTab = this.vscode.window.tabGroups?.all.some(group => group.tabs.some(tab => this.key(tab.input) === key));
    if (!hasTab) return;
    this.diffs.set(key, { node, current, render });
    this.updateContext();
  }

  async lookup(node) {
    const session = await this.backend.openChangesSession(node.repo.rootUri.fsPath);
    try {
      const { snapshot } = validatePage(await session.begin(), undefined, 0);
      const records = [];
      for (const group of groups) {
        const { change } = await session.find(snapshot, { path: node.record.path, group });
        if (change === null) continue;
        if (!validRecord(change) || change.path !== node.record.path || change.group !== group) {
          throw new Error('Gitpane returned an invalid file check.');
        }
        records.push(change);
      }
      if (records.length === 1 && records[0].group !== node.group && eligible(records[0])) return records[0];
      return undefined;
    } finally { session.close(); }
  }

  async open() {
    const tab = this.active();
    const entry = this.diffs.get(this.key(tab?.input));
    if (!entry) return;
    const { node, current, render } = entry;
    const request = ++this.request;
    const guard = () => request === this.request && this.active() === tab && current();
    try {
      if (!guard()) return;
      const record = await this.lookup(node);
      if (!guard()) return;
      if (!record) {
        void this.vscode.window.showInformationMessage('Gitpane found no single change in another group for this file.');
        return;
      }
      const replacement = { ...node, group: record.group, record };
      const dispatch = async (left, right, title) => {
        if (!guard() || JSON.stringify(await this.lookup(node)) !== JSON.stringify(record) || !guard()) return false;
        await this.vscode.commands.executeCommand('vscode.diff', left, right, title,
          { viewColumn: tab.group.viewColumn, preview: false });
        const replacementKey = JSON.stringify([left.toString(), right.toString()]);
        if (request === this.request && this.key(this.active()?.input) === replacementKey && !tab.isDirty) {
          await this.vscode.window.tabGroups.close(tab, true);
        }
        return true;
      };
      await render(replacement, guard, dispatch);
    } catch (error) {
      if (!guard()) return;
      this.output.appendLine(`Could not open remaining change: ${error.message}`);
      void this.vscode.window.showErrorMessage(`Gitpane could not open the remaining change: ${error.message}`);
    }
  }

  dispose() {
    this.request++;
    for (const subscription of this.subscriptions) subscription.dispose();
    this.diffs.clear();
  }
}

module.exports = { RemainingChange };
