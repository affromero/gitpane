'use strict';

const path = require('node:path');
const { randomUUID } = require('node:crypto');
const vscode = require('vscode');
const { openGitlinkDiff } = require('./gitlink-diff');
const { createLiveGitSide } = require('./git-side-documents');
const { relativeFile } = require('./change-pager');
const { DEFAULT_REFRESH_INTERVAL } = require('./settings');
const { ComparisonGraph } = require('./comparison-graph');
const { t } = require('./i18n');

const STATS_BATCH_SIZE = 50;

function defaultFilters() {
  return { branches: null, authors: null, refs: { local: true, remote: true, tags: true, stashes: true } };
}

function copyFilters(filters) {
  return { branches: filters.branches && [...filters.branches], authors: filters.authors && [...filters.authors],
    refs: { ...filters.refs } };
}

function selectionSummary(values) {
  return values === null ? t('graph.filter_all') : t('graph.filter_selected', { count: values.length });
}

class GraphProvider {
  constructor(tree, backend, git, extensionUri, theme, links, { sidebar = false, comparison = false } = {}) {
    this.tree = tree;
    this.backend = backend;
    this.git = git;
    this.extensionUri = extensionUri;
    this.theme = theme;
    this.links = links;
    this.sidebar = sidebar;
    this.comparisonMode = comparison;
    this.panelDisposables = [];
    this.emptyMessage = undefined;
    this.emptyError = false;
    this.themeSubscription = theme?.onDidChange(() => this.publishTheme());
    this.panel = undefined;
    this.repoKey = undefined;
    this.externalRepo = undefined;
    this.repoName = undefined;
    this.guard = () => true;
    this.validateGuard = undefined;
    this.ownerEpoch = 0;
    this.validationPending = undefined;
    this.rows = new Map();
    this.displayedRows = [];
    this.recentGraphs = new Map();
    this.segments = new Set();
    this.collapsedSegments = new Set();
    this.files = new Map();
    this.firstParent = false;
    this.filters = defaultFilters();
    this.branches = [];
    this.authors = new Set();
    this.graphGeneration = 0;
    this.detailGeneration = 0;
    this.selectionEpoch = 0;
    this.selected = undefined;
    this.lastHead = undefined;
    this.revision = undefined;
    this.pollTimer = undefined;
    this.pollImmediate = false;
    this.refreshInterval = DEFAULT_REFRESH_INTERVAL;
    this.defaultFirstParent = false;
    this.labelMaxLength = undefined;
    this.pollPending = false;
    this.pollAgain = false;
    this.pollEpoch = 0;
    this.ready = false;
    this.loading = false;
    this.interactive = false;
    this.unstableLoads = 0;
    this.retryBackoff = false;
    this.subscription = tree.onDidChangeTreeData(() => {
      if (!this.panel || (this.sidebar && !this.repoKey)) return;
      const repo = this.currentRepo();
      if (!repo) return this.invalidate(t('backend.repository_not_in_workspace'));
      this.comparison?.publish();
      const head = this.repositoryHead(repo);
      if (head !== this.lastHead) {
        this.lastHead = head;
        if (this.panel.visible === false) this.revision = undefined;
        else if (this.loading || this.pollPending) this.pollAgain = true;
        else if (this.retryBackoff || this.unstableLoads > 2) { if (!this.pollTimer) this.schedulePoll(); }
        else this.schedulePoll(0);
      } else if (this.revision === undefined && !this.loading && !this.pollPending) {
        if (this.retryBackoff || this.unstableLoads > 2) { if (!this.pollTimer) this.schedulePoll(); }
        else this.schedulePoll(0);
      }
    });
  }

  repositoryHead(repo) {
    const status = this.tree.backendStatuses?.get(repo.rootUri.toString());
    return status && 'head_oid' in status ? status.head_oid : repo.state?.HEAD?.commit;
  }

  currentRepo() {
    if (this.externalRepo) return this.guard() ? this.externalRepo : undefined;
    const repo = this.tree.git.repositories.find(item => item.rootUri.toString() === this.repoKey);
    return this.guard() && repo && this.tree.isVisible(repo) ? repo : undefined;
  }

  isCurrentRepo(repo) {
    return !!repo && this.currentRepo()?.rootUri.toString() === repo.rootUri.toString();
  }

  open(repo, guard = () => true, validateGuard, persistent) {
    const token = repo?.externalToken || (repo && this.tree.repositoryToken(repo));
    const currentGuard = () => guard() && (repo?.externalToken ? persistent?.current() : this.tree.isCurrentRepository(repo, token));
    if (!repo || !currentGuard() || (!repo.externalToken && !this.tree.git.repositories.some(item => item.rootUri.toString() === repo.rootUri.toString()))) {
      throw new Error(t('backend.repository_not_in_workspace'));
    }
    const wasReady = this.ready;
    this.repoKey = repo.rootUri.toString();
    this.externalRepo = repo.externalToken ? repo : undefined;
    this.repoName = path.basename(repo.rootUri.fsPath);
    this.ownerEpoch++;
    this.guard = currentGuard;
    this.validateGuard = validateGuard;
    this.persistent = persistent;
    this.comparison?.dispose();
    const contentCurrent = () => repo.externalToken ? !!persistent?.current() :
      this.tree.isCurrentRepository(repo, token) && this.tree.git.repositories.some(item => item.rootUri.toString() === repo.rootUri.toString()) &&
      (!persistent || persistent.current());
    this.comparison = this.comparisonMode ? new ComparisonGraph(this, vscode, repo, token,
      contentCurrent, persistent) : undefined;
    this.lastHead = this.repositoryHead(repo);
    this.stopPolling();
    this.ready = false;
    this.revision = undefined;
    this.unstableLoads = 0;
    this.retryBackoff = false;
    this.firstParent = this.defaultFirstParent;
    this.filters = defaultFilters();
    this.branches = [];
    this.authors.clear();
    this.rows.clear();
    this.displayedRows = [];
    this.segments.clear();
    this.collapsedSegments.clear();
    this.files.clear();
    this.selected = undefined;
    this.interactive = false;
    this.graphGeneration++;
    this.detailGeneration++;
    if (this.panel) {
      this.panel.title = this.sidebar ? t('graph.sidebar_title', { name: path.basename(repo.rootUri.fsPath) }) :
        `Gitpane: ${path.basename(repo.rootUri.fsPath)}`;
      if (!this.sidebar) this.panel.reveal();
      this.ready = wasReady;
      if (this.ready) this.loadGraph(true);
      return;
    }
    if (this.sidebar) return;
    const panel = vscode.window.createWebviewPanel('gitpane.graph',
      `Gitpane: ${path.basename(repo.rootUri.fsPath)}`, vscode.ViewColumn.Active, {
        enableScripts: true,
        localResourceRoots: [vscode.Uri.joinPath(this.extensionUri, 'src')]
      });
    this.attachPanel(panel);
  }

  resolveWebviewView(view) {
    if (!this.sidebar) throw new Error('This graph is an editor view.');
    view.webview.options = { enableScripts: true,
      localResourceRoots: [vscode.Uri.joinPath(this.extensionUri, 'src')] };
    this.attachPanel(view);
  }

  attachPanel(panel) {
    for (const disposable of this.panelDisposables) disposable?.dispose();
    this.panelDisposables = [];
    this.panel = panel;
    this.ready = false;
    if (this.sidebar && this.repoName) panel.title = t('graph.sidebar_title', { name: this.repoName });
    panel.webview.html = require('./graph/html').getHtml(panel.webview, this.extensionUri, this.sidebar);
    this.panelDisposables.push(panel.webview.onDidReceiveMessage(message => this.receive(message)));
    const onVisibility = panel.onDidChangeViewState || panel.onDidChangeVisibility;
    const visibility = onVisibility?.call(panel, () => {
      if (this.panel !== panel || !this.ready) return;
      if (panel.visible === false) {
        this.comparison?.suspend();
        this.stopPolling();
        this.revision = undefined;
        this.graphGeneration++;
        this.detailGeneration++;
        this.files.clear();
        this.loading = false;
        this.interactive = false;
      } else { this.comparison?.publish(); this.schedulePoll(0); }
    });
    if (visibility) this.panelDisposables.push(visibility);
    this.panelDisposables.push(panel.onDidDispose(() => {
      if (this.panel !== panel) return;
      this.panel = undefined;
      this.stopPolling();
      this.ready = false;
      this.interactive = false;
      if (!this.sidebar) {
        this.repoKey = undefined;
        this.guard = () => true;
        this.validateGuard = undefined;
      }
      this.ownerEpoch++;
      this.graphGeneration++;
      this.detailGeneration++;
      this.rows.clear();
      this.segments.clear();
      this.collapsedSegments.clear();
      this.files.clear();
      this.comparison?.dispose();
      this.comparison = undefined;
    }));
  }

  // Editor panels reload here; the sidebar graph is reloaded by WorkspaceViews.
  relocalize() {
    if (this.panel && !this.sidebar) this.attachPanel(this.panel);
  }

  clearSelection(message, error = false) {
    this.repoKey = undefined;
    this.externalRepo = undefined;
    this.repoName = undefined;
    this.guard = () => false;
    this.validateGuard = undefined;
    this.persistent = undefined;
    this.emptyMessage = message;
    this.emptyError = error;
    this.ownerEpoch++;
    this.stopPolling();
    this.invalidate(message, false, !error);
  }

  post(message) {
    if (this.panel) this.panel.webview.postMessage(message);
  }

  publishTheme() {
    if (this.theme?.error) this.post({ type: 'themeError', error: this.theme.error });
    else if (this.theme?.value) this.post({ type: 'theme', theme: this.theme.payload() });
    else if (this.theme) this.post({ type: 'themeReset' });
  }

  stopPolling() {
    this.statsController?.abort();
    this.pollEpoch++;
    if (this.pollTimer) clearTimeout(this.pollTimer);
    this.pollTimer = undefined;
    this.pollImmediate = false;
    this.pollAgain = false;
  }

  configureView({ refreshInterval, graphFirstParent, graphLabelMaxLength }) {
    const intervalChanged = this.refreshInterval !== refreshInterval;
    const labelsChanged = this.labelMaxLength !== graphLabelMaxLength;
    this.refreshInterval = refreshInterval;
    this.defaultFirstParent = graphFirstParent;
    this.labelMaxLength = graphLabelMaxLength;
    if (intervalChanged && this.pollTimer && !this.pollImmediate) {
      clearTimeout(this.pollTimer);
      this.pollTimer = undefined;
    }
    if (labelsChanged) {
      this.revision = undefined;
      if (this.ready && this.panel?.visible !== false) void this.loadGraph();
    } else if (intervalChanged && !this.pollImmediate && !this.loading && !this.pollPending) this.schedulePoll();
  }

  schedulePoll(delay = this.refreshInterval) {
    if (!this.ready || !this.panel || this.panel.visible === false) return;
    if (this.pollTimer) clearTimeout(this.pollTimer);
    this.pollImmediate = delay === 0;
    this.pollTimer = setTimeout(() => { this.pollTimer = undefined; this.pollImmediate = false; void this.pollRevision(); }, delay);
    this.pollTimer.unref?.();
  }

  async readRevision(repo) {
    const result = await this.backend.graphRevision(repo.rootUri.fsPath);
    if (!result || typeof result.revision !== 'string' || !/^[a-f0-9]{64}$/.test(result.revision)) {
      throw new Error('Gitpane returned an invalid graph revision.');
    }
    return result.revision;
  }

  async validateGraph(repo) {
    if (!this.validateGuard) return true;
    const panel = this.panel;
    const epoch = this.ownerEpoch;
    const guard = this.validateGuard;
    if (!panel || panel.visible === false || !this.isCurrentRepo(repo)) return false;
    if (this.validationPending?.epoch === epoch) return this.validationPending.promise;
    const current = () => this.panel === panel && panel.visible !== false && this.ownerEpoch === epoch &&
      this.validateGuard === guard && this.repoKey === repo.rootUri.toString();
    const pending = (async () => {
      try {
        const valid = await guard();
        if (!current()) return false;
        if (!valid || !this.currentRepo()) {
          this.invalidate(t('graph.parent_submodule_changed'));
          return false;
        }
        return true;
      } catch (error) {
        if (current()) {
          if (error?.code === 'workspace_changed') {
            this.revision = undefined;
            this.pollAgain = true;
            return false;
          }
          this.retryBackoff = true;
          this.invalidate(t('graph.parent_validation_failed', { error: error.message }), true);
        }
        return false;
      }
    })();
    this.validationPending = { epoch, promise: pending };
    try { return await pending; }
    finally { if (this.validationPending?.promise === pending) this.validationPending = undefined; }
  }

  async pollRevision() {
    if (!this.ready || !this.panel || this.panel.visible === false) return;
    if (this.pollPending || this.loading) { this.pollAgain = true; return; }
    const repo = this.currentRepo();
    if (!repo) {
      this.invalidate(t('backend.repository_not_in_workspace'));
      this.schedulePoll();
      return;
    }
    const panel = this.panel;
    const epoch = this.pollEpoch;
    const generation = this.graphGeneration;
    const backendGeneration = this.backend.generation;
    const current = () => this.panel === panel && panel.visible !== false && this.pollEpoch === epoch &&
      this.graphGeneration === generation && this.isCurrentRepo(repo);
    this.pollPending = true;
    try {
      if (!await this.validateGraph(repo) || !current()) return;
      const revision = await this.readRevision(repo);
      if (current() && repo.externalToken && this.comparison) await this.comparison.refreshExternalStatus();
      if (current()) {
        this.retryBackoff = false;
        if (revision !== this.revision) await this.loadGraph(false, revision);
      }
    } catch (error) {
      if (current()) {
        this.revision = undefined;
        if (error?.code === 'workspace_changed' || backendGeneration !== this.backend.generation) {
          this.pollAgain = true;
          return;
        }
        this.retryBackoff = true;
        this.invalidate(error.message, true);
      }
    } finally {
      this.pollPending = false;
      if (this.ready && this.panel && this.panel.visible !== false) {
        const delay = this.pollAgain ? 0 : this.refreshInterval;
        this.pollAgain = false;
        this.schedulePoll(delay);
      }
    }
  }

  invalidate(message, preserve = false, empty = false) {
    this.statsController?.abort();
    this.comparison?.suspend();
    this.comparison?.publish();
    const previousRows = preserve ? this.displayedRows : [];
    this.graphGeneration++;
    this.loading = false;
    this.interactive = false;
    this.revision = undefined;
    this.pollAgain = false;
    this.detailGeneration++;
    this.rows.clear();
    this.segments.clear();
    if (!preserve) this.collapsedSegments.clear();
    if (!preserve) this.displayedRows = [];
    if (!preserve) this.retryBackoff = false;
    this.files.clear();
    if (!preserve) this.selected = undefined;
    this.post({ type: 'graph', rows: previousRows, loading: false, ...(empty ? { emptyMessage: message } : { error: message }), firstParent: this.firstParent,
      filters: copyFilters(this.filters) });
  }

  async loadStats(repo, result, generation, backendGeneration) {
    const oids = result.rows.filter(row => !row.collapsed && !row.diff_stat).map(row => row.oid);
    if (!oids.length) {
      delete result.stats_repo_identity;
      return;
    }
    const controller = this.statsController = new AbortController();
    const current = () => !controller.signal.aborted && generation === this.graphGeneration &&
      backendGeneration === this.backend.generation && this.panel?.visible !== false && this.isCurrentRepo(repo);
    const rowByOid = new Map(result.rows.map(row => [row.oid, row]));
    try {
      for (let start = 0; start < oids.length; start += STATS_BATCH_SIZE) {
        if (!current()) return;
        const batch = oids.slice(start, start + STATS_BATCH_SIZE);
        const stats = await this.backend.graphStats(repo.rootUri.fsPath, result.stats_repo_identity, batch, controller.signal);
        if (!current() || !await this.validateGraph(repo) || !current()) return;
        const oidSet = new Set(batch);
        if (!stats || typeof stats !== 'object' || Array.isArray(stats) || Object.entries(stats).some(([oid, value]) =>
          !oidSet.has(oid) || !Number.isSafeInteger(value?.additions) || value.additions < 0 ||
          !Number.isSafeInteger(value?.deletions) || value.deletions < 0)) throw new Error('Invalid commit statistics.');
        for (const [oid, value] of Object.entries(stats)) {
          const row = rowByOid.get(oid);
          if (row) row.diff_stat = value;
        }
        this.post({ type: 'graphStats', generation, stats });
      }
      if (current()) delete result.stats_repo_identity;
    } catch (error) {
      if (current()) this.post({ type: 'graphStats', generation, error: error.message });
    } finally {
      if (this.statsController === controller) this.statsController = undefined;
    }
  }

  async loadGraph(revisit = false, knownRevision) {
    this.statsController?.abort();
    if (this.sidebar && !this.repoKey) return this.invalidate(this.emptyMessage ?? t('graph.select_repository'), false, !this.emptyError);
    const repo = this.currentRepo();
    if (!repo) {
      this.invalidate(t('backend.repository_not_in_workspace'));
      return;
    }
    if (!this.panel || this.panel.visible === false) {
      this.revision = undefined;
      return;
    }
    this.comparison?.suspend();
    this.comparison?.publish();
    const generation = ++this.graphGeneration;
    const panel = this.panel;
    const previousRows = this.displayedRows;
    const previousSelection = this.selected;
    this.loading = true;
    this.interactive = false;
    this.detailGeneration++;
    this.rows.clear();
    this.segments.clear();
    this.files.clear();
    const repoName = path.basename(repo.rootUri.fsPath);
    const repoKey = repo.rootUri.toString();
    const owner = repo.externalToken ?? this.tree.repositoryToken?.(repo);
    const backendGeneration = this.backend.generation;
    const options = JSON.stringify([this.firstParent, this.filters, [...this.collapsedSegments]]);
    const cached = revisit && this.recentGraphs.get(repoKey);
    const maybeCached = !!cached && cached.options === options &&
      cached.owner === owner && cached.backendGeneration === backendGeneration;
    const postLoading = () => this.post({ type: 'graph', repoName, rows: previousRows, loading: true, firstParent: this.firstParent,
      filters: copyFilters(this.filters), collapsedCount: this.collapsedSegments.size });
    if (!maybeCached) postLoading();
    try {
      if (!await this.validateGraph(repo) || generation !== this.graphGeneration) return;
      const before = knownRevision !== undefined ? knownRevision : await this.readRevision(repo);
      if (generation !== this.graphGeneration || this.panel !== panel || !this.isCurrentRepo(repo) || panel.visible === false) return;
      const hit = maybeCached && cached.revision === before;
      if (!hit && maybeCached) postLoading();
      const result = hit ? cached.result :
        await this.backend.graph(repo.rootUri.fsPath, this.firstParent, copyFilters(this.filters), [...this.collapsedSegments]);
      if (generation !== this.graphGeneration || this.panel !== panel || !this.isCurrentRepo(repo) || panel.visible === false) return;
      const after = hit ? before : await this.readRevision(repo);
      if (generation !== this.graphGeneration || this.panel !== panel || !this.isCurrentRepo(repo) || panel.visible === false) return;
      if (!await this.validateGraph(repo) || generation !== this.graphGeneration) return;
      if (before !== after || backendGeneration !== this.backend.generation) {
        this.revision = undefined;
        this.unstableLoads++;
        this.pollAgain = this.unstableLoads <= 2;
        return;
      }
      if (!Array.isArray(result?.rows) || !Array.isArray(result?.branches) ||
        result.branches.some(branch => typeof branch !== 'string')) throw new Error('Gitpane returned an invalid graph.');
      const nativeLabelMaxLen = result.label_max_len === undefined ? 24 : result.label_max_len;
      if (!Number.isSafeInteger(nativeLabelMaxLen) || nativeLabelMaxLen < 0) {
        throw new Error('Gitpane returned an invalid graph label length.');
      }
      const labelMaxLen = this.labelMaxLength ?? nativeLabelMaxLen;
      this.rows = new Map(result.rows.filter(row => typeof row?.oid === 'string' && /^[a-f0-9]{40,64}$/.test(row.oid)).map(row => [row.oid, row]));
      if (this.rows.size !== result.rows.length) throw new Error('Gitpane returned an invalid graph commit.');
      const segments = new Set();
      const collapsed = new Set();
      for (const row of result.rows) {
        if (row.segment_id !== undefined && row.segment_id !== null) {
          if (typeof row.segment_id !== 'string' || !/^[a-f0-9]{40,64}$/.test(row.segment_id)) throw new Error('Gitpane returned an invalid graph segment.');
          segments.add(row.segment_id);
        }
        if (row.collapsed !== undefined && row.collapsed !== null) {
          if (!row.collapsed || !segments.has(row.collapsed.id) || row.collapsed.id !== row.segment_id ||
            !Number.isSafeInteger(row.collapsed.count) || row.collapsed.count < 1) {
            throw new Error('Gitpane returned an invalid collapsed branch.');
          }
          collapsed.add(row.collapsed.id);
        }
      }
      this.segments = segments;
      this.collapsedSegments = collapsed;
      this.branches = [...new Set(result.branches)].sort();
      for (const row of result.rows) if (typeof row.author === 'string' && row.author) this.authors.add(row.author);
      this.revision = after;
      this.unstableLoads = 0;
      this.retryBackoff = false;
      this.displayedRows = result.rows;
      this.recentGraphs.delete(repoKey);
      this.recentGraphs.set(repoKey, { owner, options, backendGeneration, revision: after, result });
      if (this.recentGraphs.size > 32) this.recentGraphs.delete(this.recentGraphs.keys().next().value);
      this.selected = previousSelection && this.rows.has(previousSelection) && !this.rows.get(previousSelection).collapsed ? previousSelection : undefined;
      this.interactive = true;
      this.post({ type: 'graph', generation, repoName, rows: result.rows, limit: result.limit, loading: false,
        labelMaxLen, firstParent: this.firstParent, filters: copyFilters(this.filters), collapsedCount: collapsed.size });
      this.comparison?.checkRefs();
      if (result.stats_repo_identity) void this.loadStats(repo, result, generation, backendGeneration);
      if (this.selected) await this.loadCommit(this.selected);
    } catch (error) {
      if (generation !== this.graphGeneration || this.panel !== panel || panel.visible === false || !this.isCurrentRepo(repo)) return;
      if (error?.code === 'workspace_changed' || backendGeneration !== this.backend.generation) {
        this.revision = undefined;
        this.pollAgain = true;
        return;
      }
      this.rows.clear();
      this.interactive = false;
      this.segments.clear();
      this.revision = undefined;
      this.retryBackoff = true;
      this.selected = previousSelection;
      this.post({ type: 'graph', repoName, rows: previousRows, loading: false, error: error.message,
        firstParent: this.firstParent, filters: copyFilters(this.filters) });
    } finally {
      if (generation === this.graphGeneration) {
        this.loading = false;
        if (!this.pollPending) {
          const delay = this.pollAgain ? 0 : this.refreshInterval;
          this.pollAgain = false;
          this.schedulePoll(delay);
        }
      }
    }
  }

  async openFilters() {
    const repo = this.currentRepo();
    if (!repo || !this.panel) return;
    const generation = this.graphGeneration;
    const panel = this.panel;
    const stillCurrent = () => this.panel === panel && this.currentRepo()?.rootUri.toString() === repo.rootUri.toString() &&
      this.graphGeneration === generation;
    const hiddenRefs = Object.values(this.filters.refs).filter(value => !value).length;
    const categories = [
      { label: t('graph.filter_branches'), description: selectionSummary(this.filters.branches), category: 'branches' },
      { label: t('graph.filter_authors'), description: selectionSummary(this.filters.authors), category: 'authors' },
      { label: t('graph.filter_references'), description: hiddenRefs ? t('graph.filter_hidden', { count: hiddenRefs }) : t('graph.filter_all'), category: 'refs' },
      { label: t('graph.filter_reset'), category: 'reset' }
    ];
    const category = await vscode.window.showQuickPick(categories, { placeHolder: t('graph.choose_filter') });
    if (!category || !categories.includes(category) || !stillCurrent()) return;
    if (category.category === 'reset') {
      this.filters = defaultFilters();
      this.collapsedSegments.clear();
      await this.loadGraph();
      return;
    }
    let choices;
    if (category.category === 'refs') {
      choices = [
        ['local', t('graph.ref_local')], ['remote', t('graph.ref_remote')], ['tags', t('graph.ref_tags')], ['stashes', t('graph.ref_stashes')]
      ].map(([value, label]) => ({ value, label, picked: this.filters.refs[value] }));
    } else {
      const selected = this.filters[category.category];
      const catalog = category.category === 'branches' ? this.branches : [...this.authors];
      const values = [...new Set([...catalog, ...(selected || [])])].sort();
      if (!values.length) {
        await vscode.window.showInformationMessage(category.category === 'branches' ? t('graph.no_branches') : t('graph.no_authors'));
        return;
      }
      choices = values.map(value => ({ value, label: value, picked: selected === null || selected.includes(value) }));
    }
    const picked = await vscode.window.showQuickPick(choices, { canPickMany: true, placeHolder: category.category === 'branches' ? t('graph.pick_branches') :
      category.category === 'authors' ? t('graph.pick_authors') : t('graph.pick_references') });
    if (!picked || !Array.isArray(picked) || picked.some(item => !choices.includes(item)) || !stillCurrent()) return;
    if (category.category === 'refs') {
      const values = new Set(picked.map(item => item.value));
      this.filters.refs = { local: values.has('local'), remote: values.has('remote'),
        tags: values.has('tags'), stashes: values.has('stashes') };
    } else {
      this.filters[category.category] = picked.length === choices.length ? null : picked.map(item => item.value);
    }
    this.collapsedSegments.clear();
    await this.loadGraph();
  }

  async loadCommit(oid) {
    const repo = this.currentRepo();
    const row = this.rows.get(oid);
    if (!repo || !row || row.collapsed) return;
    const selection = this.selectionEpoch;
    if (!await this.validateGraph(repo) || this.selectionEpoch !== selection ||
        this.rows.get(oid) !== row || !this.isCurrentRepo(repo)) return;
    const generation = ++this.detailGeneration;
    this.selected = oid;
    this.files.clear();
    this.post({ type: 'commitFiles', oid, files: [], loading: true });
    try {
      const result = await this.backend.commitFiles(repo.rootUri.fsPath, oid);
      if (generation !== this.detailGeneration || !this.currentRepo() || !this.panel) return;
      if (!Array.isArray(result?.files)) throw new Error('Gitpane returned invalid commit files.');
      const files = result.files.map(file => {
        if (!file || !relativeFile(file.path) || typeof file.status !== 'string' ||
          (file.status === 'R' && !relativeFile(file.old_path))) {
          throw new Error('Gitpane returned an invalid commit path.');
        }
        const id = randomUUID();
        this.files.set(id, { path: file.path, oldPath: file.old_path, status: file.status, isSubmodule: file.is_submodule,
          gitlink: file.gitlink, repoIdentity: result.repo_identity, parentOid: result.parent_oid, oid, parent: row.parent_oids?.[0] });
        return { id, path: file.path, status: file.status };
      });
      this.post({ type: 'commitFiles', oid, message: result.message, files, loading: false });
    } catch (error) {
      if (generation !== this.detailGeneration || !this.panel) return;
      this.files.clear();
      this.post({ type: 'commitFiles', oid, files: [], loading: false, error: error.message });
    }
  }

  async openCommitFile(id) {
    const repo = this.currentRepo();
    const file = this.files.get(id);
    if (!repo || !file || file.oid !== this.selected) return;
    if (!await this.validateGraph(repo) || this.files.get(id) !== file || !this.isCurrentRepo(repo)) return;
    if (file.isSubmodule && repo.externalToken) throw new Error(t('graph.external_submodule_diff'));
    if (file.isSubmodule) return this.openCommitGitlink(repo, file, id);
    const uri = vscode.Uri.file(path.join(repo.rootUri.fsPath, file.path));
    const empty = uri.with({ scheme: 'gitpane-empty', query: '' });
    const repoToken = repo.externalToken || this.tree.repositoryToken(repo);
    const persistent = this.persistent;
    const current = () => repo.externalToken ? !!persistent?.current() :
      this.tree.isCurrentRepository(repo, repoToken) &&
      this.tree.git.repositories.some(item => item.rootUri.toString() === repo.rootUri.toString()) &&
      (!persistent || persistent.current());
    const makeSide = (relative, ref) => createLiveGitSide({ vscode, links: this.links, backend: this.backend,
      repo, repoIdentity: file.repoIdentity, repoToken, side: { gitPath: relative, ref }, current,
      revision: () => this.tree.contentRevision?.(repo), verifyAncestors: persistent?.verifyAncestors,
      ancestorKey: persistent?.ancestorKey, contextKey: persistent?.contextKey });
    const [left, right] = await Promise.all([
      file.status === 'A' || !file.parent ? empty : makeSide(file.status === 'R' ? file.oldPath : file.path, file.parent),
      file.status === 'D' ? empty : makeSide(file.path, file.oid)
    ]);
    if (!await this.validateGraph(repo) || this.files.get(id) !== file || !this.isCurrentRepo(repo)) return;
    await vscode.commands.executeCommand('vscode.diff', left, right, `${uri.fsPath} (${file.oid.slice(0, 8)})`);
  }

  async openCommitGitlink(repo, file, id) {
    if (file.parentOid !== (file.parent || null)) {
      throw new Error(t('backend.no_submodule_pointer_details'));
    }
    const panel = this.panel, detail = this.detailGeneration, graph = this.graphGeneration;
    const repoToken = this.tree.repositoryToken(repo);
    const current = () => this.panel === panel && panel?.visible !== false && this.detailGeneration === detail &&
      this.graphGeneration === graph && this.isCurrentRepo(repo) && this.selected === file.oid && this.files.get(id) === file;
    const verify = async () => {
      if (!current() || !await this.validateGraph(repo) || !current()) return false;
      const latest = await this.backend.commitFiles(repo.rootUri.fsPath, file.oid);
      if (!current() || latest?.repo_identity !== file.repoIdentity || latest.parent_oid !== file.parentOid || !Array.isArray(latest.files)) return false;
      return latest.files.some(item => item.path === file.path && item.status === file.status &&
        item.old_path === file.oldPath && item.is_submodule === true && JSON.stringify(item.gitlink) === JSON.stringify(file.gitlink));
    };
    const graphContext = this.persistent;
    const persistent = () => this.tree.git.repositories.some(item => item.rootUri.toString() === repo.rootUri.toString()) &&
      this.tree.isCurrentRepository(repo, repoToken) && (!graphContext || graphContext.current());
    await openGitlinkDiff({ vscode, links: this.links, repo, repoIdentity: file.repoIdentity, repoToken,
      file, oldRef: file.parent, newRef: file.oid, current: persistent, verify,
      readHistorical: (commit, relative, oid, mode) => this.backend.submoduleHistoricalContent(repo.rootUri.fsPath,
        file.repoIdentity, commit, relative, oid, mode),
      verifyAncestors: graphContext?.verifyAncestors, ancestorKey: graphContext?.ancestorKey, contextKey: graphContext?.contextKey,
      title: `${path.join(repo.rootUri.fsPath, file.path)} (${file.oid.slice(0, 8)})` });
  }

  async copyCommit(oid, summary = false) {
    const repo = this.currentRepo();
    const row = this.rows.get(oid);
    const panel = this.panel;
    if (!repo || !row || row.collapsed || !panel || panel.visible === false || !this.interactive || this.selected !== oid) return;
    const graph = this.graphGeneration, owner = this.ownerEpoch, selection = this.selectionEpoch;
    const current = () => this.panel === panel && panel.visible !== false && this.ownerEpoch === owner &&
      this.graphGeneration === graph && this.selectionEpoch === selection && this.interactive &&
      this.selected === oid && this.rows.get(oid) === row && this.isCurrentRepo(repo);
    if (!await this.validateGraph(repo) || !current()) return;
    if (typeof row.short_id !== 'string' || !row.short_id || !oid.startsWith(row.short_id) ||
        typeof row.message !== 'string') throw new Error('Gitpane returned invalid commit details.');
    let value = `${row.short_id} ${row.message}`;
    if (!summary) {
      const choices = [
        { label: t('graph.copy_full_hash'), value: oid },
        { label: t('graph.copy_short_hash'), value: row.short_id },
        { label: t('graph.copy_subject'), value: row.message }
      ];
      const selected = await vscode.window.showQuickPick(choices, { placeHolder: t('graph.choose_commit_action') });
      if (!selected || !choices.includes(selected) || !current()) return;
      if (!await this.validateGraph(repo) || !current()) return;
      value = selected.value;
    }
    if (!current()) return;
    await vscode.env.clipboard.writeText(value);
  }

  async commitMenu(oid, labelIndex) {
    const request = this.commitMenuGeneration = (this.commitMenuGeneration || 0) + 1;
    this.pendingCommitMenu = undefined;
    const repo = this.currentRepo(), row = this.rows.get(oid), panel = this.panel;
    if (!repo || !row || row.collapsed || !panel || panel.visible === false || !this.interactive || this.selected !== oid) return;
    if (labelIndex !== undefined && (!this.comparison || !Number.isSafeInteger(labelIndex) ||
        labelIndex < 0 || !row.labels?.[labelIndex] || row.labels[labelIndex].is_stash)) return;
    const graph = this.graphGeneration, owner = this.ownerEpoch, selection = this.selectionEpoch;
    const current = () => this.panel === panel && panel.visible !== false && this.ownerEpoch === owner &&
      this.graphGeneration === graph && this.selectionEpoch === selection && this.interactive &&
      this.selected === oid && this.rows.get(oid) === row && this.isCurrentRepo(repo);
    if (!await this.validateGraph(repo) || !current() || request !== this.commitMenuGeneration) return;
    if (typeof row.short_id !== 'string' || !row.short_id || !oid.startsWith(row.short_id) || typeof row.message !== 'string') {
      throw new Error('Gitpane returned invalid commit details.');
    }
    const choices = [{ label: t('graph.copy_full_hash'), action: 'full', value: oid },
      { label: t('graph.copy_short_hash'), action: 'short', value: row.short_id },
      { label: t('graph.copy_subject'), action: 'subject', value: row.message }];
    if (this.comparison) choices.push({ label: t('graph.set_as_from'), action: 'comparisonFrom' },
      { label: t('graph.set_as_to'), action: 'comparisonTo' });
    const token = randomUUID();
    this.pendingCommitMenu = { token, oid, choices, current, repo, labelIndex };
    return { token, choices: choices.map(({ label, action }) => ({ label, action })) };
  }

  async commitMenuAction(oid, token, action) {
    this.commitMenuGeneration = (this.commitMenuGeneration || 0) + 1;
    const pending = this.pendingCommitMenu;
    this.pendingCommitMenu = undefined;
    const choice = pending?.choices.find(item => item.action === action);
    if (!pending || pending.oid !== oid || pending.token !== token || !choice || !pending.current()) return;
    if (!await this.validateGraph(pending.repo) || !pending.current()) return;
    if (choice.action === 'comparisonFrom' || choice.action === 'comparisonTo') {
      await this.comparison?.setRow(choice.action === 'comparisonFrom' ? 'from' : 'to', oid, pending.labelIndex, pending.current);
      return;
    }
    await vscode.env.clipboard.writeText(choice.value);
  }

  async copyCommitFile(id) {
    const repo = this.currentRepo();
    const file = this.files.get(id);
    const panel = this.panel;
    if (!repo || !file || !panel || panel.visible === false || !this.interactive || file.oid !== this.selected) return;
    const graph = this.graphGeneration, owner = this.ownerEpoch, detail = this.detailGeneration, selection = this.selectionEpoch;
    const current = () => this.panel === panel && panel.visible !== false && this.ownerEpoch === owner &&
      this.graphGeneration === graph && this.detailGeneration === detail && this.selectionEpoch === selection &&
      this.interactive && this.selected === file.oid && this.files.get(id) === file && this.isCurrentRepo(repo);
    if (!await this.validateGraph(repo) || !current()) return;
    await vscode.env.clipboard.writeText(file.path);
  }

  async receive(message) {
    if (!message || typeof message.type !== 'string') return;
    if (this.comparison && (message.type.startsWith('comparison') || message.type === 'openComparisonFile')) {
      await this.comparison.receive(message); return;
    }
    if (message.type === 'ready') {
      this.ready = true;
      this.publishTheme();
      this.comparison?.publish();
      if (this.sidebar && !this.repoKey) return this.invalidate(this.emptyMessage ?? t('graph.select_repository'), false, !this.emptyError);
      return this.loadGraph();
    }
    if (message.type === 'refresh') return this.loadGraph();
    if (message.type === 'openFilters') {
      try { return await this.openFilters(); }
      catch (error) { return vscode.window.showErrorMessage(t('graph.filter_failed', { error: error.message })); }
    }
    if (message.type === 'firstParent' && typeof message.value === 'boolean') {
      if (this.firstParent !== message.value) this.collapsedSegments.clear();
      this.firstParent = message.value;
      return this.loadGraph();
    }
    if (message.type === 'toggleCollapse' && typeof message.id === 'string') {
      if (!this.currentRepo() || !this.panel || !this.segments.has(message.id)) return;
      if (this.collapsedSegments.has(message.id)) this.collapsedSegments.delete(message.id);
      else this.collapsedSegments.add(message.id);
      return this.loadGraph();
    }
    if (message.type === 'expandAll') {
      if (!this.currentRepo() || !this.panel || !this.collapsedSegments.size) return;
      this.collapsedSegments.clear();
      return this.loadGraph();
    }
    if (message.type === 'selectCommit' && typeof message.oid === 'string') {
      const row = this.rows.get(message.oid);
      if (!row || row.collapsed || !this.currentRepo() || !this.panel || this.panel.visible === false || !this.interactive) return;
      this.selectionEpoch++;
      this.detailGeneration++;
      this.selected = undefined;
      this.files.clear();
      const pending = { oid: message.oid, selection: this.selectionEpoch, promise: this.loadCommit(message.oid) };
      this.pendingSelection = pending;
      try { return await pending.promise; }
      finally { if (this.pendingSelection === pending) this.pendingSelection = undefined; }
    }
    if (message.type === 'selectCollapsed' && typeof message.oid === 'string' && this.interactive && this.rows.get(message.oid)?.collapsed) {
      this.selectionEpoch++;
      this.detailGeneration++;
      this.selected = undefined;
      this.files.clear();
      return;
    }
    if (message.type === 'commitMenuRequest' && typeof message.id === 'string' && Number.isSafeInteger(message.requestId)) {
      try {
        const menu = await this.commitMenu(message.id, message.labelIndex);
        if (menu) this.post({ type: 'commitMenu', id: message.id, requestId: message.requestId, ...menu });
      } catch (error) { await vscode.window.showErrorMessage(t('graph.commit_actions_failed', { error: error.message })); }
      return;
    }
    if (message.type === 'commitMenuAction' && typeof message.id === 'string' && typeof message.token === 'string' && typeof message.action === 'string') {
      try { await this.commitMenuAction(message.id, message.token, message.action); }
      catch (error) { await vscode.window.showErrorMessage(t('graph.copy_commit_failed', { error: error.message })); }
      return;
    }
    if ((message.type === 'commitActions' || message.type === 'copyCommitSummary') && typeof message.oid === 'string') {
      try { await this.copyCommit(message.oid, message.type === 'copyCommitSummary'); }
      catch (error) { await vscode.window.showErrorMessage(t('graph.copy_commit_failed', { error: error.message })); }
      return;
    }
    if (message.type === 'copyCommitFile' && typeof message.id === 'string') {
      try { await this.copyCommitFile(message.id); }
      catch (error) { await vscode.window.showErrorMessage(t('graph.copy_path_failed', { error: error.message })); }
      return;
    }
    if (message.type === 'openCommitFile' && typeof message.id === 'string') {
      try { await this.openCommitFile(message.id); }
      catch (error) { vscode.window.showErrorMessage(t('graph.open_diff_failed', { error: error.message })); }
    }
  }

  dispose() {
    this.comparison?.dispose();
    this.themeSubscription?.dispose();
    this.ready = false;
    this.stopPolling();
    this.subscription.dispose();
    for (const disposable of this.panelDisposables) disposable?.dispose();
    this.panelDisposables = [];
    this.panel?.dispose?.();
    this.panel = undefined;
    this.rows.clear();
    this.segments.clear();
    this.collapsedSegments.clear();
    this.files.clear();
  }
}

module.exports = { GraphProvider };
