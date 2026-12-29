'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { relativeFile } = require('./change-pager');
const { cleanQuickPickText: clean, isSha256Hex: token } = require('./shared');
const { t } = require('./i18n');

const STATE_KEY = 'gitpane.submodulePins';
const MAX_PINS = 128;
const canonical = value => {
  try { return fs.realpathSync.native(value); } catch { return undefined; }
};
const openingKey = (value, platform = process.platform) => platform === 'win32'
  ? path.win32.normalize(value.replace(/^\\\\\?\\UNC\\/i, '\\\\').replace(/^\\\\\?\\/, '')).toLowerCase() : value;

function validPin(pin) {
  return !!pin && Object.keys(pin).sort().join(',') === 'chain,root' && typeof pin.root === 'string' && path.isAbsolute(pin.root) && !pin.root.includes('\0') && pin.root.length <= 4096 &&
    Array.isArray(pin.chain) && pin.chain.length > 0 && pin.chain.length <= 32 && pin.chain.every(link =>
      link && Object.keys(link).sort().join(',') === 'child_identity,parent_identity,path' &&
      relativeFile(link.path) && link.path.length <= 4096 && token(link.parent_identity) && token(link.child_identity));
}

function readPins(value) {
  if (value === undefined) return [];
  if (!value || value.version !== 1 || !Array.isArray(value.pins) || value.pins.length > MAX_PINS ||
      !value.pins.every(validPin) || Buffer.byteLength(JSON.stringify(value)) > 1024 * 1024) {
    throw new Error(t('submodule.pins_invalid'));
  }
  const keys = value.pins.map(pin => JSON.stringify(pin));
  if (new Set(keys).size !== keys.length) throw new Error(t('submodule.pins_duplicate'));
  return structuredClone(value.pins);
}

class SubmodulePins {
  constructor(tree, backend, git, state, vscode, options = {}) {
    this.tree = tree;
    this.backend = backend;
    this.git = git;
    this.state = state;
    this.vscode = vscode;
    this.customRevalidateInterval = options.revalidateIntervalMs !== undefined;
    this.revalidateIntervalMs = options.revalidateIntervalMs ?? 5000;
    this.restoreDelayMs = options.restoreDelayMs ?? 50;
    this.openTimeoutMs = options.openTimeoutMs ?? 10000;
    this.openingPlatform = options.platform ?? process.platform;
    this.pins = [];
    this.active = new Map();
    this.openings = new Map();
    this.version = 0;
    this.pending = Promise.resolve();
    this.disposed = false;
    this.visible = false;
    this.visibilityEpoch = 0;
    this.restoreQueued = false;
    this.restoreAgain = false;
    this.restoreEpoch = 0;
    this.interactive = 0;
    this.error = undefined;
    this.timer = undefined;
    this.signature = undefined;
    try { this.rawState = state?.get(STATE_KEY); this.pins = readPins(this.rawState); }
    catch (error) { this.error = error.message; this.storageError = error.message; }
    this.subscription = tree.onDidChangeTreeData?.(() => this.scheduleRestore());
    this.scheduleRestore();
  }

  key(pin) { return JSON.stringify(pin); }

  isPinned(repo) {
    const root = canonical(repo?.rootUri?.fsPath);
    return !!root && [...this.active].some(([key, item]) => item.path === root &&
      this.pins.some(pin => this.key(pin) === key && this.root(pin)) && this.tree.isCurrentRepository(repo, item.token));
  }

  root(pin) {
    const root = canonical(pin.root);
    if (!root) return undefined;
    const repo = this.git.repositories.find(candidate => canonical(candidate.rootUri.fsPath) === root);
    const currentToken = repo && this.tree.repositoryToken(repo);
    return repo && this.tree.isCurrentRepository(repo, currentToken) ? { repo, token: currentToken, path: root } : undefined;
  }

  current(root, generation) {
    return !this.disposed && this.backend.generation === generation &&
      this.tree.isCurrentRepository(root.repo, root.token) && canonical(root.repo.rootUri.fsPath) === root.path;
  }

  async validate(pin, root, generation, session) {
    if (!this.current(root, generation)) throw new Error(t('submodule.pin_root_missing'));
    const response = session ? await session.validate(pin.root, pin.chain) : await this.backend.validateSubmodulePin(pin.root, pin.chain);
    if (!this.current(root, generation)) throw new Error(t('submodule.pin_workspace_changed'));
    if (!response || !Array.isArray(response.repos) || response.repos.length !== pin.chain.length + 1 ||
      response.repos.some(value => typeof value !== 'string' || !path.isAbsolute(value))) {
      throw new Error('Gitpane returned invalid submodule pin details.');
    }
    const roots = response.repos.map(canonical);
    if (roots.some(value => !value || !this.tree.isPathInWorkspace(value)) || roots[0] !== root.path) {
      throw new Error(t('submodule.pin_outside'));
    }
    for (let index = 0; index < pin.chain.length; index++) {
      const child = canonical(path.join(roots[index], ...pin.chain[index].path.split('/')));
      if (!child || child !== roots[index + 1]) throw new Error(t('submodule.pin_path_changed'));
    }
    return roots;
  }

  async open(pin, guard = () => true, session) {
    const root = this.root(pin);
    const generation = this.backend.generation;
    if (!root || !guard()) throw new Error(t('submodule.pin_root_missing'));
    const before = await this.validate(pin, root, generation, session);
    const currentChain = () => this.current(root, generation) && guard() && before.every((value, index) => {
      const source = index ? path.join(before[index - 1], ...pin.chain[index - 1].path.split('/')) : pin.root;
      return canonical(source) === value && this.tree.isPathInWorkspace(value);
    });
    if (!currentChain()) throw new Error(t('submodule.selected_changed'));
    const target = before.at(-1);
    let repo = this.git.repositories.find(candidate => canonical(candidate.rootUri.fsPath) === target);
    const existingToken = repo && this.tree.repositoryToken(repo);
    const uri = this.vscode.Uri.file(target);
    const revision = this.tree.repositoryRevision(uri);
    if (!repo) {
      repo = await this.openTarget(target, uri, currentChain, this.key(pin));
    }
    if (!repo || canonical(repo.rootUri.fsPath) !== target || !currentChain()) {
      throw new Error(t('submodule.pin_open_failed'));
    }
    const found = this.git.repositories.find(candidate => candidate.rootUri.toString() === repo.rootUri.toString());
    const repoToken = found && this.tree.repositoryToken(found);
    if (!found || !this.tree.isCurrentRepository(found, repoToken) ||
      (existingToken !== undefined && existingToken !== repoToken) ||
      (existingToken === undefined && this.tree.repositoryRevision(uri) !== revision + 1)) {
      throw new Error(t('submodule.pin_changed_opening'));
    }
    if (existingToken === undefined) {
      const after = await this.validate(pin, root, generation, session);
      if (!guard() || before.some((value, index) => value !== after[index]) ||
          !this.tree.isCurrentRepository(found, repoToken)) throw new Error(t('submodule.pin_changed_opening'));
    }
    return { path: target, token: repoToken, repo: found };
  }

  hasOpening(target) {
    const normalized = openingKey(target, this.openingPlatform);
    return [...this.openings.values()].some(opening => openingKey(opening.target, this.openingPlatform) === normalized);
  }

  async openTarget(target, uri, guard, key) {
    if (this.hasOpening(target)) {
      throw Object.assign(new Error(t('workspace.still_opening')), { code: 'open_pending' });
    }
    const opening = { target };
    opening.promise = Promise.resolve().then(() => {
      if (!guard()) throw new Error(t('workspace.changed_before_opening'));
      return this.git.openRepository(uri);
    }).then(value => ({ value }), error => ({ error })).finally(() => {
      if (this.openings.get(key) === opening) this.openings.delete(key);
    });
    this.openings.set(key, opening);
    let timer;
    const timeout = new Promise(resolve => { timer = setTimeout(() => resolve({ pending: true }), this.openTimeoutMs); timer.unref?.(); });
    const outcome = await Promise.race([opening.promise, timeout]);
    clearTimeout(timer);
    if (outcome.pending) throw Object.assign(new Error(t('workspace.still_opening')), { code: 'open_pending' });
    if (outcome.error) throw outcome.error;
    return outcome.value;
  }

  enqueue(operation) {
    const result = this.pending.then(operation);
    this.pending = result.catch(() => {});
    return result;
  }

  beginUserAction() {
    this.interactive++;
    this.restoreEpoch++;
    this.cancelSweep?.();
    this.restoreAgain = false;
    if (this.timer !== undefined) clearTimeout(this.timer);
    if (this.retryTimer !== undefined) clearTimeout(this.retryTimer);
    this.timer = undefined;
    this.retryTimer = undefined;
    this.backend.cancelPinValidation?.();
  }

  endUserAction() {
    this.interactive--;
    if (!this.interactive && !this.disposed && this.visible) {
      this.signature = undefined;
      this.scheduleRestore();
    }
  }

  async save(pins) {
    if (!this.state?.update) throw new Error(t('workspace.storage_unavailable'));
    const value = { version: 1, pins };
    if (Buffer.byteLength(JSON.stringify(value)) > 1024 * 1024) throw new Error(t('submodule.pin_storage_limit'));
    await this.state.update(STATE_KEY, value);
  }

  async waitForOpen(keys) {
    const pending = keys.some(key => {
      if (this.openings.has(key)) return true;
      const pin = this.pins.find(item => this.key(item) === key);
      const target = this.active.get(key)?.path || (pin && canonical(path.join(pin.root, ...pin.chain.flatMap(link => link.path.split('/')))));
      return !!target && this.hasOpening(target);
    });
    if (!pending) return;
    throw new Error(t('submodule.still_opening'));
  }

  async browse(repo, rootIdentity, guard = () => true) {
    this.beginUserAction();
    try { return await this.browseSelection(repo, rootIdentity, guard); }
    finally { this.endUserAction(); }
  }

  async browseSelection(repo, rootIdentity, guard) {
    const rootPath = canonical(repo?.rootUri?.fsPath);
    const rootToken = repo && this.tree.repositoryToken(repo);
    const generation = this.backend.generation;
    if (!rootPath || !token(rootIdentity)) throw new Error(t('submodule.status_unavailable'));
    const current = () => !this.disposed && guard() && generation === this.backend.generation &&
      this.tree.isCurrentRepository(repo, rootToken) && canonical(repo.rootUri.fsPath) === rootPath && this.tree.isPathInWorkspace(rootPath);
    const candidates = () => {
      const entries = repo.state?.submodules;
      if (!Array.isArray(entries)) return [];
      return [...new Set(entries.slice(0, 512).map(item => item?.path).filter(value => relativeFile(value) && value.length <= 4096))].sort();
    };
    if (!current()) throw new Error(t('submodule.picker_changed'));
    const choices = candidates().map(relative => ({ label: clean(relative), relative }));
    const limited = Array.isArray(repo.state?.submodules) && repo.state.submodules.length > 512;
    choices.push({ label: t('submodule.enter_path'), manual: true,
      ...(limited ? { detail: t('submodule.list_limited') } : {}) });
    const selected = await this.vscode.window.showQuickPick(choices, { placeHolder: limited ?
      t('submodule.list_limited_placeholder') : t('submodule.choose_to_pin') });
    if (!selected) return;
    if (!choices.includes(selected) || !current()) throw new Error(t('submodule.picker_selection_changed'));
    const relative = selected.manual ? await this.vscode.window.showInputBox({
      prompt: t('submodule.path_prompt')
    }) : selected.relative;
    if (relative === undefined) return;
    if (!relativeFile(relative) || relative.length > 4096) throw new Error(t('submodule.path_invalid'));
    const stillSelected = () => current() && (selected.manual || candidates().includes(relative));
    if (!stillSelected()) throw new Error(t('submodule.picker_selection_changed'));
    const result = await this.backend.inspectSubmodule(rootPath, relative);
    const target = canonical(path.join(rootPath, ...relative.split('/')));
    if (!stillSelected() || !result || result.parent_identity !== rootIdentity || !token(result.child_identity) ||
        typeof result.repo !== 'string' || !path.isAbsolute(result.repo) || !target || canonical(result.repo) !== target ||
        !this.tree.isPathInWorkspace(target)) {
      throw new Error(t('submodule.outside_or_changed'));
    }
    const link = { path: relative, parent_identity: rootIdentity, child_identity: result.child_identity };
    await this.pin(rootPath, [link], stillSelected);
  }

  pin(root, frames, guard, verifySelection = async () => true) {
    const pin = { root, chain: frames.map(frame => ({ path: frame.path, parent_identity: frame.parent_identity, child_identity: frame.child_identity })) };
    if (!validPin(pin)) return Promise.reject(new Error('Invalid submodule pin.'));
    this.beginUserAction();
    return this.enqueue(async () => {
      if (this.storageError) throw new Error(this.storageError);
      const key = this.key(pin);
      if (!guard()) throw new Error(t('submodule.selected_changed'));
      if (this.pins.some(item => this.key(item) === key)) return;
      if (this.pins.length >= MAX_PINS) throw new Error(t('submodule.pin_limit'));
      if (!await verifySelection() || !guard()) throw new Error(t('submodule.selected_changed'));
      const opened = await this.open(pin, guard);
      if (!await verifySelection() || !guard()) throw new Error(t('submodule.selected_changed'));
      if ([...this.active.values()].some(item => item.path === opened.path && this.tree.isCurrentRepository(item.repo, item.token))) return;
      const next = [...this.pins, pin];
      await this.save(next);
      try {
        const root = this.root(pin);
        if (!root || !guard()) throw new Error(t('submodule.changed_saving_pin'));
        const after = await this.validate(pin, root, this.backend.generation);
        if (!await verifySelection() || !guard() || after.at(-1) !== opened.path || !this.tree.isCurrentRepository(opened.repo, opened.token)) {
          throw new Error(t('submodule.changed_saving_pin'));
        }
      } catch (error) {
        await this.save(this.pins);
        throw error;
      }
      this.pins = next;
      this.version++;
      this.active.set(key, opened);
      this.tree.changed();
    }).finally(() => this.endUserAction());
  }

  unpin(repo, guard = () => true) {
    this.beginUserAction();
    return this.enqueue(async () => {
      const target = canonical(repo?.rootUri?.fsPath);
      if (!target || !guard()) throw new Error(t('submodule.repository_unavailable'));
      const keys = [...this.active].filter(([, value]) => value.path === target).map(([key]) => key);
      if (!keys.length) throw new Error(t('submodule.not_pinned'));
      await this.waitForOpen(keys);
      if (!guard()) throw new Error(t('submodule.changed_removing_pin'));
      const next = this.pins.filter(pin => !keys.includes(this.key(pin)));
      await this.save(next);
      if (!guard()) {
        await this.save(this.pins);
        throw new Error(t('submodule.changed_removing_pin'));
      }
      this.pins = next;
      this.version++;
      for (const key of keys) this.active.delete(key);
      this.tree.changed();
    }).finally(() => this.endUserAction());
  }

  async manage() {
    this.beginUserAction();
    try { return await this.manageSelection(); }
    finally { this.endUserAction(); }
  }

  async manageSelection() {
    if (this.storageError) {
      const version = this.version;
      const generation = this.backend.generation;
      const reset = t('submodule.pins_reset_button');
      const choice = await this.vscode.window.showWarningMessage(
        t('submodule.pins_reset_confirm'), { modal: true }, reset);
      if (choice !== reset) return;
      return await this.enqueue(async () => {
        if (this.disposed || this.version !== version || this.backend.generation !== generation) {
          throw new Error(t('submodule.pins_changed'));
        }
        await this.save([]);
        if (this.disposed || this.version !== version || this.backend.generation !== generation) {
          await this.state.update(STATE_KEY, this.rawState);
          throw new Error(t('submodule.pins_changed'));
        }
        this.pins = [];
        this.active.clear();
        this.storageError = undefined;
        this.error = undefined;
        this.rawState = { version: 1, pins: [] };
        this.version++;
        this.tree.changed();
      });
    }
    if (!this.pins.length) {
      await this.vscode.window.showInformationMessage(t('submodule.no_pins'));
      return;
    }
    const version = this.version;
    const generation = this.backend.generation;
    const choices = this.pins.map(pin => ({ key: this.key(pin), label: clean(path.basename(pin.chain.at(-1).path)),
      description: clean(`${pin.root} / ${pin.chain.map(link => link.path).join(' / ')}`),
      detail: this.active.has(this.key(pin)) ? t('submodule.remove_pin_detail') : t('submodule.unavailable_pin_detail') }));
    const selected = await this.vscode.window.showQuickPick(choices, { placeHolder: t('submodule.choose_pin_remove'), matchOnDescription: true });
    if (!selected || !choices.includes(selected)) return;
    return await this.enqueue(async () => {
      await this.waitForOpen([selected.key]);
      if (this.disposed || this.version !== version || this.backend.generation !== generation) {
        throw new Error(t('submodule.pins_changed'));
      }
      const next = this.pins.filter(pin => this.key(pin) !== selected.key);
      if (next.length === this.pins.length) throw new Error(t('submodule.pin_gone'));
      await this.save(next);
      if (this.disposed || this.version !== version || this.backend.generation !== generation) {
        await this.save(this.pins);
        throw new Error(t('submodule.pins_changed'));
      }
      this.pins = next;
      this.version++;
      this.active.delete(selected.key);
      this.error = undefined;
      this.signature = undefined;
      this.tree.changed();
    });
  }

  configureView({ refreshInterval }) {
    if (this.disposed || this.customRevalidateInterval || !Number.isSafeInteger(refreshInterval) || refreshInterval <= 0 ||
        this.revalidateIntervalMs === refreshInterval) return;
    this.revalidateIntervalMs = refreshInterval;
    if (this.retryTimer !== undefined) {
      clearTimeout(this.retryTimer);
      this.retryTimer = setTimeout(() => {
        this.retryTimer = undefined;
        this.signature = undefined;
        this.scheduleRestore();
      }, this.revalidateIntervalMs);
    }
  }

  setVisible(visible) {
    if (this.disposed || this.visible === visible) return;
    this.visible = visible;
    this.visibilityEpoch++;
    if (!visible) {
      this.restoreEpoch++;
      this.restoreAgain = false;
      this.cancelSweep?.();
      this.backend.cancelPinValidation?.();
      if (this.timer !== undefined) clearTimeout(this.timer);
      if (this.retryTimer !== undefined) clearTimeout(this.retryTimer);
      this.timer = undefined;
      this.retryTimer = undefined;
      return;
    }
    this.signature = undefined;
    this.scheduleRestore();
  }

  scheduleRestore() {
    if (this.disposed || !this.visible || this.interactive || this.storageError || !this.pins.length) return;
    const signature = JSON.stringify([this.backend.generation, this.pins.map(pin => {
      const root = this.root(pin);
      return [this.key(pin), root?.token, root?.path];
    })]);
    if (signature === this.signature) return;
    this.signature = signature;
    if (this.restoreQueued) { this.restoreAgain = true; return; }
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.restoreQueued = true;
      const epoch = this.visibilityEpoch;
      const restoreEpoch = this.restoreEpoch;
      const version = this.version;
      const backendGeneration = this.backend.generation;
      let cancelSweep;
      const cancelled = new Promise(resolve => { cancelSweep = () => resolve({ cancelled: true }); });
      this.cancelSweep = cancelSweep;
      const current = () => !this.disposed && this.visible && !this.interactive && this.visibilityEpoch === epoch &&
        this.restoreEpoch === restoreEpoch && this.version === version && this.backend.generation === backendGeneration;
      (async () => {
        const previousError = this.error;
        const previousActive = new Map([...this.active].map(([key, item]) => [key, `${item.path}\0${item.token}`]));
        const errors = [];
        let session;
        let pendingClose;
        try {
          for (const pin of [...this.pins]) {
            if (!current()) return;
            const key = this.key(pin);
            try {
              if (!this.root(pin)) throw Object.assign(new Error(t('submodule.pin_repo_unavailable', { path: pin.root })), { code: 'stale_target' });
              if (!session) {
                const pending = this.backend.openPinValidationSession().then(value => ({ value }), error => ({ error }));
                const opened = await Promise.race([pending, cancelled]);
                if (opened.cancelled) {
                  pendingClose = pending.then(result => result.value?.close());
                  return;
                }
                if (opened.error) throw opened.error;
                session = opened.value;
              }
              if (!current()) return;
              const pending = this.open(pin, current, session).then(value => ({ value }), error => ({ error }));
              const result = await Promise.race([pending, cancelled]);
              if (result.cancelled) return;
              if (result.error) throw result.error;
              const opened = result.value;
              if (!current()) return;
              this.active.set(key, opened);
            } catch (error) {
              if (!current() || error?.code === 'workspace_changed') return;
              this.active.delete(key);
              errors.push(error?.message || String(error));
              if (!['stale_target', 'outside_workspace', 'repository_error', 'invalid_request', 'open_pending'].includes(error?.code)) {
                this.active.clear();
                break;
              }
            }
          }
        } finally {
          if (session) await session.close();
          else if (pendingClose) {
            try { await pendingClose; }
            catch (error) {
              if (this.visible && !this.disposed) {
                this.error = t('submodule.pin_close_failed', { message: error.message });
                this.tree.changed();
              }
            }
          }
        }
        if (!current()) return;
        this.error = errors.length ? t('submodule.pin_restore_failed', { message: errors.join('; ') }) : undefined;
        const activeChanged = this.active.size !== previousActive.size ||
          [...this.active].some(([key, item]) => previousActive.get(key) !== `${item.path}\0${item.token}`);
        if (this.error !== previousError || activeChanged) this.tree.changed();
      })().catch(error => {
        if (current()) { this.error = t('submodule.pin_restore_failed', { message: error.message }); this.tree.changed(); }
      }).finally(() => {
        if (this.cancelSweep === cancelSweep) this.cancelSweep = undefined;
        this.restoreQueued = false;
        if (this.disposed || !this.visible || this.interactive) return;
        if (this.restoreAgain) {
          this.restoreAgain = false;
          this.signature = undefined;
          this.scheduleRestore();
        } else if (this.pins.length && this.retryTimer === undefined) {
          this.retryTimer = setTimeout(() => {
            this.retryTimer = undefined;
            this.signature = undefined;
            this.scheduleRestore();
          }, this.revalidateIntervalMs);
        }
      });
    }, this.restoreDelayMs);
  }

  dispose() {
    this.disposed = true;
    this.restoreEpoch++;
    this.restoreAgain = false;
    this.cancelSweep?.();
    this.backend.cancelPinValidation?.();
    if (this.timer !== undefined) clearTimeout(this.timer);
    if (this.retryTimer !== undefined) clearTimeout(this.retryTimer);
    this.timer = undefined;
    this.retryTimer = undefined;
    this.subscription?.dispose();
  }
}

module.exports = { SubmodulePins, readPins, validPin, openingKey };
