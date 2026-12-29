'use strict';

const { receiveViewMessage } = require('./view-messages');
const { t } = require('./i18n');

class WorkspaceViews {
  constructor(vscode, context, provider, graph, openGraph) {
    this.vscode = vscode;
    this.context = context;
    this.provider = provider;
    this.graph = graph;
    this.openGraph = openGraph;
    this.owners = new Map();
    this.pages = { repositories: new Set(), changes: new Set() };
    this.selectionEpoch = 0;
    this.selectedId = undefined;
    const remembered = context.workspaceState?.get('gitpane.selectedRepository');
    this.preferredPath = typeof remembered === 'string' ? remembered : undefined;
    this.fallbackSelection = false;
    this.changes = undefined;
    this.graphView = undefined;
    this.graphOwner = undefined;
    this.unifiedView = undefined;
    this.badge = undefined;
    this.onSelectionChange = undefined;
    this.onVisibilityChange = undefined;
    this.unifiedDisposables = [];
    this.resolvingUnified = false;
    this.graphDisposables = [];
    this.lastPayload = { repositories: undefined, changes: undefined };
    this.lastTheme = { repositories: undefined, changes: undefined };
    this.lastTitle = { changes: undefined, graph: undefined };
    this.publishing = false;
    this.disposed = false;
    provider.workspaceViews = this;
  }

  resetSurface(surface) {
    if (surface === 'repositories') {
      this.lastPayload.repositories = undefined;
      this.lastTheme.repositories = undefined;
    } else if (surface === 'changes') {
      this.lastPayload.changes = undefined;
      this.lastTheme.changes = undefined;
      this.lastTitle.changes = undefined;
    } else if (surface === 'graph') {
      this.lastTitle.graph = undefined;
    }
  }

  get visible() {
    return this.provider.view?.visible === true || this.changes?.view.visible === true || this.graphView?.visible === true;
  }

  setBadge(badge) {
    this.badge = badge;
    const target = this.unifiedView || this.provider.view;
    if (target) target.badge = badge;
  }

  updateOwners(snapshot) {
    const owners = new Map();
    const visit = (repo, rootId = repo.id) => {
      owners.set(repo.id, { owner: repo, kind: 'repo', rootId });
      for (const child of repo.submodules || []) visit(child, rootId);
      for (const worktree of repo.worktrees || []) {
        owners.set(worktree.id, { owner: worktree, kind: 'worktree', parent: repo.id, rootId });
        for (const child of worktree.submodules || []) visit(child, rootId);
      }
    };
    for (const repo of snapshot.repositories) visit(repo);
    this.owners = owners;
  }

  current(id) {
    const entry = this.owners.get(id);
    if (!entry) return undefined;
    if (this.provider.currentOwner(id)) return entry;
    if (entry.kind === 'worktree' && entry.owner.available === false && this.provider.currentRepository(entry.parent)) return entry;
    return undefined;
  }

  setSelection(id, remember = false) {
    const changed = this.selectedId !== id;
    if (changed) {
      if (this.selectedId) this.releaseChanges('changes', this.selectedId);
      this.selectedId = id;
      this.selectionEpoch++;
    }
    const repo = id && this.provider.currentOwner(id);
    const selectedPath = repo?.rootUri.fsPath || (id && this.current(id)?.kind === 'worktree' ? this.provider.worktrees.get(id)?.path : undefined);
    if (remember && selectedPath) {
      this.fallbackSelection = false;
      this.preferredPath = selectedPath;
      const saved = this.context.workspaceState?.update('gitpane.selectedRepository', this.preferredPath);
      saved?.catch(error => this.vscode.window.showErrorMessage(t('workspace.remember_failed', { message: error.message })));
    }
    if (changed) this.onSelectionChange?.();
  }

  select(id) {
    const entry = this.current(id);
    if (!entry) return this.publish();
    this.setSelection(id, true);
    if (this.changes?.ready && this.changes.view.visible && !entry.owner.external &&
        entry.owner.available !== false && !entry.owner.statusUnavailable && entry.owner.changesPage?.state === 'idle') {
      this.retainChanges('changes', id);
      return this.provider.loadChanges(id);
    }
    this.publish();
  }

  accepts(message, surface) {
    if (!message || typeof message.type !== 'string') return false;
    if (surface === 'repositories') {
      if (this.changes?.view.visible === true && ['loadChanges', 'changesPage', 'searchChanges'].includes(message.type)) return false;
      return message.type === 'ready' || this.provider.view?.visible !== false;
    }
    if (!this.changes?.ready || this.changes.view.visible === false ||
        message.ownerId !== this.selectedId || message.selectionEpoch !== this.selectionEpoch) return false;
    if (message.type === 'refresh' || message.type === 'openInbox') return true;
    if (!this.current(this.selectedId)) return false;
    if (message.type === 'action') return ['inspectExternalWorktree', 'pruneWorktree'].includes(message.action) && message.id === this.selectedId;
    if (['loadChanges', 'releaseChanges', 'changesPage', 'searchChanges', 'shortcut'].includes(message.type) &&
        message.id !== this.selectedId) return false;
    if (message.type === 'openChange' || ['fileMenuRequest', 'fileMenuAction'].includes(message.type) ||
        (message.type === 'menu' && message.kind === 'file')) {
      return this.provider.changes.get(message.id)?.ownerId === this.selectedId;
    }
    return ['refresh', 'loadChanges', 'releaseChanges', 'changesPage', 'searchChanges', 'shortcut'].includes(message.type);
  }

  messageGuard(message, surface) {
    if (surface === 'repositories') {
      const view = this.provider.view;
      const epoch = this.selectionEpoch;
      const rowMenu = ['rowMenuRequest', 'rowMenuAction'].includes(message.type);
      return () => !this.disposed && this.provider.view === view && view?.visible !== false &&
        (!rowMenu || (this.selectionEpoch === epoch && this.selectedId === message.id));
    }
    const view = this.changes;
    return () => !this.disposed && this.changes === view && this.accepts(message, surface);
  }

  retainChanges(surface, id) { this.pages[surface].add(id); }

  releaseChanges(surface, id, options) {
    this.pages[surface].delete(id);
    if (!Object.values(this.pages).some(ids => ids.has(id))) {
      this.provider.searchRequests.delete(id);
      this.provider.pager.release(id, options);
    }
  }

  visibilityChanged() {
    if (this.disposed || this.resolvingUnified) return;
    const cancel = !this.visible;
    if (this.provider.view?.visible !== true || this.changes?.view.visible === true) {
      for (const id of [...this.pages.repositories]) this.releaseChanges('repositories', id, { cancel });
    }
    if (this.changes?.view.visible !== true) {
      for (const id of [...this.pages.changes]) this.releaseChanges('changes', id, { cancel });
    }
    this.provider.tree.setVisible(this.visible);
    if (!this.visible && this.provider.refreshChangesTimer !== undefined) {
      clearTimeout(this.provider.refreshChangesTimer);
      this.provider.refreshChangesTimer = undefined;
    }
    if (!this.unifiedView && this.provider.view) this.provider.view.badge = this.badge;
    this.publish();
    this.provider.scheduleChangesRefresh();
    this.onVisibilityChange?.();
  }

  publish() {
    if (this.disposed || this.provider.disposed || this.publishing) return;
    this.publishing = true;
    try {
      const snapshot = this.provider.snapshot();
      this.updateOwners(snapshot);
      if (!this.current(this.selectedId) || this.fallbackSelection) {
        const preferred = this.preferredPath && [...this.owners.keys()].find(id =>
          this.provider.currentOwner(id)?.rootUri.fsPath === this.preferredPath);
        if (preferred || !this.current(this.selectedId)) {
          this.setSelection(preferred || snapshot.repositories.find(repo => this.current(repo.id))?.id);
          this.fallbackSelection = !!this.preferredPath && !preferred;
        }
      }
      const selected = this.current(this.selectedId);
      this.activity?.sync(selected);
      const ownerPath = selected && (this.provider.currentOwner(this.selectedId)?.rootUri.fsPath ||
        this.provider.worktrees?.get(this.selectedId)?.path || selected.owner.path);
      const ownerLabel = selected && [ownerPath || selected.owner.name || selected.owner.branch,
        selected.owner.branch === 'HEAD' ? t('workspace.detached_head') : selected.owner.branch].filter(Boolean).join(' · ');
      const stripGroups = repo => ({
        ...repo,
        groups: [],
        worktrees: Array.isArray(repo.worktrees) ? repo.worktrees.map(wt => ({
          ...wt,
          groups: [],
          submodules: Array.isArray(wt.submodules) ? wt.submodules.map(stripGroups) : wt.submodules
        })) : repo.worktrees,
        submodules: Array.isArray(repo.submodules) ? repo.submodules.map(stripGroups) : repo.submodules
      });
      const trimSelectedOwner = owner => {
        if (!owner) return undefined;
        const { submodules: _s, worktrees: _w, stashes: _st, incompleteSubmodules: _i, incompleteSubmodulesOmitted: _io, ...rest } = owner;
        return rest;
      };
      const { theme, themeClear, ...snapshotWithoutTheme } = snapshot;
      const themeSignature = theme ? JSON.stringify(theme) : themeClear ? 'clear' : '';
      const common = { ...snapshotWithoutTheme, selectedOwnerId: this.selectedId, selectionEpoch: this.selectionEpoch };
      const postIfChanged = (surface, view, basePayload) => {
        const dedupeKey = `${themeSignature}\0${JSON.stringify(basePayload)}`;
        if (dedupeKey === this.lastPayload[surface]) return;
        const payload = themeSignature && this.lastTheme[surface] === themeSignature
          ? basePayload
          : { ...basePayload, ...(theme !== undefined ? { theme } : {}), ...(themeClear !== undefined ? { themeClear } : {}) };
        this.lastPayload[surface] = dedupeKey;
        this.lastTheme[surface] = themeSignature;
        view?.webview.postMessage(payload);
      };
      if (this.provider.ready && this.provider.view?.visible !== false) {
        const separateChanges = this.changes?.view.visible === true;
        postIfChanged('repositories', this.provider.view, {
          ...common,
          repositories: separateChanges ? common.repositories.map(stripGroups) : common.repositories,
          separateChanges
        });
      }
      if (this.changes?.ready && this.changes.view.visible !== false) {
        this.changes.view.title = ownerLabel ? t('workspace.changes_title_owner', { owner: ownerLabel }) : t('workspace.changes_title');
        postIfChanged('changes', this.changes.view, {
          ...common,
          repositories: [],
          selectedOwner: trimSelectedOwner(selected?.owner),
          selectedKind: selected?.kind
        });
      }
      const blocked = !selected || selected.owner.available === false || selected.owner.statusUnavailable;
      const blockedMessage = blocked && selected
        ? (selected.kind === 'worktree' && selected.owner.statusError) || t('workspace.status_unavailable')
        : selected ? t('workspace.waiting_graph') : t('workspace.select_repository');
      const graphOwner = `${this.selectionEpoch}:${blocked ? blockedMessage : ''}`;
      if (this.graphOwner !== graphOwner) {
        this.graphOwner = graphOwner;
        const epoch = this.selectionEpoch;
        const ownerId = this.selectedId;
        this.graph.clearSelection(blockedMessage, !!selected && blocked);
        if (!blocked) {
          Promise.resolve().then(() => this.openGraph(ownerId, selected.kind, () =>
            !this.disposed && this.selectionEpoch === epoch && this.selectedId === ownerId && !!this.current(ownerId)))
            .catch(error => {
              if (this.selectionEpoch === epoch) this.graph.invalidate(error.message);
            });
        }
      }
      if (this.unifiedView) {
        const owner = { owner: ownerLabel };
        for (const [surface, fullTitle] of [
          ['changes', ownerLabel ? t('workspace.changes_title_owner', owner) : t('workspace.changes_title')],
          ['graph', ownerLabel ? t('workspace.graph_title_owner', owner) : t('workspace.graph_title')]]) {
          if (this.lastTitle[surface] !== fullTitle) {
            this.lastTitle[surface] = fullTitle;
            this.unifiedView.webview.postMessage({ surface, message: { type: 'sectionTitle', title: fullTitle } });
          }
        }
      }
    } finally { this.publishing = false; }
  }

  resolveUnifiedView(view) {
    for (const disposable of this.unifiedDisposables) disposable.dispose();
    this.unifiedDisposables = [];
    this.unifiedView = view;
    view.badge = this.badge;
    this.resetSurface('repositories');
    this.resetSurface('changes');
    this.resetSurface('graph');
    view.webview.options = { enableScripts: true,
      localResourceRoots: [this.vscode.Uri.joinPath(this.context.extensionUri, 'src')] };
    view.webview.html = require('./unified/html').getHtml(view.webview, this.context.extensionUri);
    const messageListeners = new Map();
    const visibilityListeners = [];
    const disposeListeners = [];
    const addListener = (list, listener) => {
      list.push(listener);
      return { dispose: () => { const index = list.indexOf(listener); if (index >= 0) list.splice(index, 1); } };
    };
    this.unifiedDisposables.push(
      view.webview.onDidReceiveMessage(envelope => {
        if (!envelope || typeof envelope.surface !== 'string' || !envelope.message || typeof envelope.message !== 'object') return;
        if (envelope.surface === 'activity' && view === this.unifiedView) {
          this.activity?.receive(envelope.message);
          return;
        }
        const listeners = messageListeners.get(envelope.surface);
        if (!listeners) return;
        for (const listener of [...listeners]) listener(envelope.message);
        if (envelope.surface === 'graph' && envelope.message.type === 'ready') {
          this.resetSurface('graph');
          this.publish();
        }
      }),
      view.onDidChangeVisibility(() => {
        const previous = this.resolvingUnified;
        this.resolvingUnified = true;
        try { for (const listener of [...visibilityListeners]) listener(); }
        finally { this.resolvingUnified = previous; }
        this.visibilityChanged();
      }),
      view.onDidDispose(() => {
        if (this.unifiedView === view) this.unifiedView = undefined;
        const previous = this.resolvingUnified;
        this.resolvingUnified = true;
        try { for (const listener of [...disposeListeners]) listener(); }
        finally { this.resolvingUnified = previous; }
        this.visibilityChanged();
      })
    );
    const section = surface => {
      const listeners = [];
      messageListeners.set(surface, listeners);
      const webview = {
        get cspSource() { return view.webview.cspSource; },
        asWebviewUri: uri => view.webview.asWebviewUri(uri),
        postMessage: message => view.webview.postMessage({ surface, message }),
        onDidReceiveMessage: listener => addListener(listeners, listener),
        set html(_value) {},
        set options(_value) {}
      };
      return {
        webview,
        get visible() { return view.visible; },
        set title(_value) {},
        onDidChangeVisibility: listener => addListener(visibilityListeners, listener),
        onDidDispose: listener => addListener(disposeListeners, listener)
      };
    };
    this.resolvingUnified = true;
    try {
      this.provider.resolveRepositoryView(section('repositories'));
      this.resolveChangesView(section('changes'));
      this.resolveGraphView(section('graph'));
    } finally { this.resolvingUnified = false; }
    this.visibilityChanged();
  }

  // Reload the open views after the language setting changes.
  relocalize() {
    if (this.disposed) return;
    if (this.unifiedView) return this.resolveUnifiedView(this.unifiedView);
    if (this.provider.view) this.provider.resolveRepositoryView(this.provider.view);
    if (this.changes) this.resolveChangesView(this.changes.view);
    if (this.graphView) this.resolveGraphView(this.graphView);
  }

  resolveChangesView(view) {
    const previous = this.changes;
    if (previous) for (const disposable of previous.disposables) disposable.dispose();
    const state = { view, ready: false, disposables: [] };
    this.changes = state;
    this.resetSurface('changes');
    view.webview.options = { enableScripts: true,
      localResourceRoots: [this.vscode.Uri.joinPath(this.context.extensionUri, 'src')] };
    view.webview.html = require('./webview/html').getHtml(view.webview, this.context.extensionUri, 'changes');
    state.disposables.push(view.webview.onDidReceiveMessage(message => {
      if (this.changes !== state) return;
      if (message?.type === 'ready') {
        state.ready = true;
        this.resetSurface('changes');
        this.publish();
      } else return receiveViewMessage(this.provider, this.vscode, message, 'changes');
    }), view.onDidChangeVisibility(() => this.visibilityChanged()), view.onDidDispose(() => {
      if (this.changes !== state) return;
      for (const disposable of state.disposables) disposable.dispose();
      this.changes = undefined;
      this.resetSurface('changes');
      this.visibilityChanged();
    }));
    this.visibilityChanged();
  }

  resolveGraphView(view) {
    for (const disposable of this.graphDisposables) disposable.dispose();
    this.graphView = view;
    this.graph.resolveWebviewView(view);
    this.graphDisposables = [view.onDidChangeVisibility(() => this.visibilityChanged()), view.onDidDispose(() => {
      if (this.graphView !== view) return;
      this.graphView = undefined;
      this.visibilityChanged();
    })];
    this.visibilityChanged();
  }

  dispose() {
    this.disposed = true;
    for (const disposable of this.unifiedDisposables) disposable.dispose();
    this.unifiedDisposables = [];
    for (const disposable of this.changes?.disposables || []) disposable.dispose();
    for (const disposable of this.graphDisposables) disposable.dispose();
    this.graph.dispose();
    this.changes = undefined;
    this.graphView = undefined;
    this.provider.workspaceViews = undefined;
    this.owners.clear();
  }
}

module.exports = { WorkspaceViews };
