'use strict';

const { BridgeClient } = require('../bridge-client');
const { FILTERS, GLYPHS } = require('../tasks-provider');
const { isBackendId } = require('../session-backends');
const { t } = require('../i18n');

function nextAttention(owners, current) {
  const rows = [...owners];
  const start = rows.findIndex(([id]) => id === current);
  for (let offset = 1; offset <= rows.length; offset++) {
    const [id, { owner }] = rows[(start + offset) % rows.length];
    if (id !== current && !owner.external && (owner.taskGlyph === GLYPHS.closed ||
        ['blocked', 'error', 'done'].includes(owner.sessionStatus?.state))) return id;
  }
}

function link(owner) {
  return { branch: owner.branch || '', task: owner.boundTaskId };
}

class ActivityController {
  constructor(vscode, views, backend, tasks, create = executable =>
    new BridgeClient(executable, { killGraceMs: 2500, abortOnTimeout: true })) {
    this.vscode = vscode;
    this.views = views;
    this.backend = backend;
    this.tasks = tasks;
    this.create = create;
    this.seq = 0;
    this.badges = new Map();
    this.settings = vscode.workspace.onDidChangeConfiguration(event => {
      if (['gitpane.sessionBackend', 'gitpane.rexFollowBlock', 'gitpane.showSessionLiveness'].some(key => event.affectsConfiguration(key))) {
        this.stop();
        views.publish();
      }
      else if (event.affectsConfiguration('gitpane.language')) this.relocalize();
    });
  }

  // Resend the feed in the new language; the filter and forced view are kept.
  relocalize() {
    const run = this.run;
    if (!run) return;
    run.events?.dispose();
    Object.assign(run, { events: undefined, eventError: '', retryAt: undefined, frame: undefined });
    run.version++;
    this.schedule(run);
  }

  stop() {
    this.run?.client?.dispose();
    this.run?.events?.dispose();
    clearTimeout(this.run?.timer);
    this.run = undefined;
    this.badges.clear();
  }

  dispose() {
    this.disposed = true;
    this.settings.dispose();
    this.stop();
  }

  sync(selected) {
    const view = this.views.unifiedView;
    const parent = selected?.parent || this.views.selectedId;
    const repo = this.views.provider.currentRepository(parent);
    if (this.disposed || !view?.visible || !repo || !selected || this.vscode.workspace.isTrusted === false) {
      if (this.run) {
        this.stop();
        view?.webview.postMessage({ surface: 'activity', message: { type: 'clear' } });
      }
      return;
    }
    const epoch = this.views.selectionEpoch;
    if (this.run?.view !== view || this.run.generation !== this.backend.generation ||
        (this.run.epoch === epoch && this.run.repo !== repo)) this.stop();
    if (!this.run) {
      const config = this.vscode.workspace.getConfiguration('gitpane');
      this.run = { view, generation: this.backend.generation, backend: config.get('sessionBackend', 'auto'),
        live: config.get('showSessionLiveness', true), target: config.get('rexFollowBlock', '').trim(),
        filter: FILTERS[0], version: 0 };
    }
    const run = this.run;
    if (run.epoch !== epoch) {
      Object.assign(run, { repo, parent, epoch, filter: FILTERS[0], forced: undefined, frame: undefined, data: undefined });
      run.version++;
      run.view.webview.postMessage({ surface: 'activity', message: { type: 'clear' } });
      this.schedule(run, 300);
    }
    for (const [id, { owner }] of this.views.owners) {
      const badge = this.badges.get(id);
      if (badge && badge.branch === owner.branch && badge.binding === owner.boundTaskId) {
        owner.taskGlyph = GLYPHS[badge.readiness];
        owner.boundTaskId = badge.id;
      }
    }
  }

  valid(run) {
    return this.run === run && run.view.visible && run.epoch === this.views.selectionEpoch &&
      run.generation === this.backend.generation && this.views.provider.currentRepository(run.parent) === run.repo &&
      (!run.snapshot || this.backend.isCurrentMutation(run.snapshot, run.repo.rootUri.fsPath));
  }

  schedule(run, delay = 0) {
    if (this.run !== run) return;
    clearTimeout(run.timer);
    if (run.busy) { run.queued = true; return; }
    run.timer = setTimeout(() => this.update(run), delay);
  }

  async connect(run, key) {
    const snapshot = run.snapshot ||= await this.backend.mutationSnapshot();
    if (!this.valid(run)) throw new Error(t('activity.workspace_changed'));
    const client = this.create(snapshot.executable);
    run[key] = client;
    const ready = await client.initialize(snapshot.roots, snapshot.rootIdentities, snapshot.rootSources);
    if (!ready?.capabilities?.activity_tasks) throw new Error(t('activity.update_backend'));
    return client;
  }

  async watch(run) {
    let client;
    try {
      client = await this.connect(run, 'events');
      while (this.valid(run) && client === run.events) {
        const event = await client.call('activity_wait', { repo: run.repo.rootUri.fsPath, target: run.target });
        if (!this.valid(run) || client !== run.events) break;
        run.eventError = event.connected === false ? t('activity.rex_disconnected') : '';
        if (event.changed) {
          run.eventVersion++;
          this.schedule(run);
        }
      }
    } catch (error) {
      if (this.valid(run) && run.events && (!client || client === run.events)) {
        run.eventError = error.message;
        run.retryAt = Date.now() + 15000;
        run.events?.dispose();
        run.events = undefined;
        this.schedule(run);
      }
    }
  }

  async poll(run, id, filter, force) {
    const repo = this.views.provider.currentRepository(id);
    const rows = this.views.owners.get(id)?.owner.worktrees?.filter(row => !row.external) || [];
    if (!repo || (id !== run.parent && !rows.length)) return;
    const links = rows.map(row => ({ branch: row.branch || '', task: row.taskGlyph ? this.badges.get(row.id)?.binding : row.boundTaskId }));
    const data = await run.client.call('tasks_poll', { repo: repo.rootUri.fsPath, filter, force, links });
    if (!this.valid(run)) return;
    if (data.provider) this.tasks.validateList(data);
    let changed = false;
    rows.forEach((row, index) => {
      const badge = data.badges[index];
      const next = badge && { ...badge, branch: row.branch, binding: links[index].task };
      if (JSON.stringify(next) === JSON.stringify(this.badges.get(row.id))) return;
      if (next) this.badges.set(row.id, next);
      else this.badges.delete(row.id);
      changed = true;
    });
    if (changed) this.views.publish();
    data.items = data.items.map(item => ({
      ...item, glyph: GLYPHS[item.readiness],
      worktree: rows.find((row, i) => data.badges[i]?.id.toLowerCase() === item.id.toLowerCase())?.branch
    }));
    return data;
  }

  ownerPath(id) {
    const entry = this.views.owners.get(id);
    if (!entry || entry.owner.external) return;
    const repo = this.views.provider.currentOwner(id);
    if (repo) return repo.externalToken ? undefined : repo.rootUri.fsPath;
    // VS Code may not have opened a checkout that Git already registered.
    if (entry.parent && entry.owner.available === false) {
      const checkout = this.views.provider.resolveWorktree(id);
      if (checkout?.childRepoIdentity && !checkout.external) return checkout.path;
    }
  }

  owners() {
    const result = [];
    for (const [id, entry] of this.views.owners) {
      const path = this.ownerPath(id);
      if (path) result.push({ id, path, link:entry.parent ? link(entry.owner) : undefined });
    }
    return result;
  }

  async update(run) {
    if (this.run !== run || run.busy) return;
    run.busy = true;
    run.queued = false;
    const version = run.version;
    const current = () => this.valid(run) && version === run.version;
    let delay = 2500;
    try {
      if (!run.client) await this.connect(run, 'client');
      if (!current()) return;
      const force = !!run.force;
      run.force = false;
      const data = await this.poll(run, run.parent, run.filter, force);
      if (!current()) return;
      run.data = data;
      const owners = this.owners();
      let activity = { items: [] };
      const eventVersion = run.eventVersion;
      if (data.enabled && run.live && run.forced !== false) {
        try {
          activity = await run.client.call('activity_snapshot', {
            repo: run.repo.rootUri.fsPath, backend: run.backend, target: run.target || undefined,
            owners: owners.map(({ path, link }) => ({ path, link })), capture: true
          });
          if (!Array.isArray(activity.items) || (activity.backend && !isBackendId(activity.backend)) ||
              activity.items.some(item => !owners[item.owner] || typeof item.handle !== 'string')) {
            throw new Error('Invalid activity snapshot.');
          }
        } catch (error) {
          activity = { items: [], error: error.message };
        }
      }
      if (!current() || eventVersion !== run.eventVersion) return;
      if (run.target && activity.backend === 'rex') {
        if (!run.events && !(run.retryAt > Date.now())) {
          run.eventVersion = 0;
          void this.watch(run);
        }
        const focus = owners[activity.focus]?.id;
        if (focus !== run.lastFocus) {
          run.lastFocus = focus;
          if (focus && focus !== this.views.selectedId && !this.vscode.window.state.focused && !run.interacting) {
            this.select(focus);
            return;
          }
        }
      } else if (run.events) {
        run.events.dispose();
        run.events = undefined;
        run.eventError = '';
      }
      this.send(run, data, activity, owners);
      const others = [...this.views.owners].filter(([id, entry]) => id !== run.parent && entry.owner.worktrees?.length);
      if (others.length && data.enabled) {
        run.cursor = ((run.cursor ?? -1) + 1) % others.length;
        const [id, entry] = others[run.cursor];
        try {
          const extra = await this.poll(run, id, 'all', false);
          if (extra?.error) throw new Error(extra.error);
        } catch (error) {
          if (current()) this.views.provider.tree.output?.appendLine('Gitpane tasks for ' + entry.owner.name + ': ' + error.message);
        }
      }
    } catch (error) {
      if (current()) {
        this.send(run, { items: [], error: error.message }, { items: [] }, []);
        run.client?.dispose();
        run.client = undefined;
        delay = 15000;
      }
    } finally {
      run.busy = false;
      this.schedule(run, run.queued ? 0 : delay);
    }
  }

  send(run, data, activity, owners) {
    const visible = data.enabled !== false && (run.forced ?? !!(data.active || data.error || activity.items.length || activity.error || run.eventError));
    const message = { type: 'snapshot', ownerId: this.views.selectedId, epoch: run.epoch,
      showActivity: visible && run.live && !!(run.forced || activity.items.length || activity.error || run.eventError),
      showTasks: visible && !!(run.forced || data.active || data.error || run.filter !== 'active'),
      filter: run.filter, provider: data.provider, tasks: data.items, cards: activity.items,
      activityError: activity.error || run.eventError, taskError: data.error, omitted: activity.omitted };
    const key = JSON.stringify([message, activity.backend, owners]);
    if (run.frame?.key === key) return;
    message.seq = ++this.seq;
    run.frame = { key, message, activity, owners };
    run.view.webview.postMessage({ surface: 'activity', message });
  }

  toggle() {
    const run = this.run;
    if (!run) return;
    if (run.data?.enabled === false) return this.vscode.window.showInformationMessage(t('activity.tasks_disabled'));
    const shown = run.frame?.message;
    run.forced = !(shown?.showActivity || shown?.showTasks);
    run.version++;
    if (!run.forced) this.send(run, { items: [] }, { items: [] }, []);
    this.schedule(run);
  }

  select(id) {
    if (!this.views.current(id)) return;
    this.views.select(id);
    this.views.provider.view?.webview.postMessage({ type: 'revealOwner', id });
  }

  nextAttention() {
    const id = nextAttention(this.views.owners, this.views.selectedId);
    if (id) this.select(id);
    else this.vscode.window.showInformationMessage(t('activity.no_attention'));
  }

  async receive(message) {
    const run = this.run;
    if (!run || !this.valid(run)) return;
    if (message.type === 'activityReady') {
      if (run.frame) run.view.webview.postMessage({ surface: 'activity', message: run.frame.message });
      return;
    }
    if (message.type === 'toggle') return this.toggle();
    if (message.type === 'attention') return this.nextAttention();
    const frame = run.frame;
    if (!frame || message.seq !== frame.message.seq || message.epoch !== run.epoch ||
        message.ownerId !== this.views.selectedId || run.interacting) return;
    if (message.type === 'filter' || message.type === 'refresh') {
      if (message.type === 'filter') run.filter = FILTERS[(FILTERS.indexOf(run.filter) + 1) % FILTERS.length];
      run.forced = true;
      run.force = true;
      run.version++;
      run.frame = undefined;
      this.schedule(run);
      return;
    }
    const epoch = run.epoch;
    const current = () => this.valid(run) && run.epoch === epoch;
    const repo = run.repo;
    run.interacting = true;
    try {
      if (message.type === 'goto') {
        const card = frame.activity.items.find(item => item.handle === message.id);
        const target = card && frame.owners[card.owner];
        if (target) await this.backend.gotoSession(target.path, frame.activity.backend, card.handle,
          () => current() && this.ownerPath(target.id) === target.path);
        return;
      }
      const item = frame.message.tasks.find(task => task.id === message.id);
      if (!item || !['detail', 'work'].includes(message.type)) return;
      const generation = ++this.tasks.generation;
      if (message.type === 'detail') await this.tasks.openDetail(repo, generation, item, current);
      else if (item.readiness !== 'closed' && !frame.message.taskError) {
        await this.tasks.startWork(repo, generation, { repoPath:repo.rootUri.fsPath, snapshot:run.snapshot }, item, current);
      }
    } catch (error) {
      this.vscode.window.showErrorMessage('Gitpane: ' + error.message);
    } finally {
      run.interacting = false;
      if (message.type === 'work') {
        run.force = true;
        this.schedule(run);
      }
    }
  }
}

module.exports = { ActivityController, nextAttention };
